//! Faces and text for the redact window, through Windows.Media.FaceAnalysis and Windows.Media.Ocr.
//! Both are optional OS features; when they're missing the lists are just empty.

use windows::Graphics::Imaging::{BitmapAlphaMode, BitmapPixelFormat, SoftwareBitmap};
use windows::Media::FaceAnalysis::FaceDetector;
use windows::Media::Ocr::OcrEngine;
use windows::Storage::Streams::DataWriter;
use windows::core::Result as WinResult;

use super::px::Img;
use super::wic;
use crate::tools::Rect;

/// Longest side handed to the face detector; small faces survive, speed stays reasonable.
const FACE_SIDE: u32 = 1600;

fn bitmap(data: &[u8], w: u32, h: u32, format: BitmapPixelFormat) -> WinResult<SoftwareBitmap> {
    let wr = DataWriter::new()?;
    wr.WriteBytes(data)?;
    let buf = wr.DetachBuffer()?;
    SoftwareBitmap::CreateCopyWithAlphaFromBuffer(&buf, format, w as i32, h as i32, BitmapAlphaMode::Ignore)
}

fn scaled(img: &Img, max: u32) -> (Option<Img>, f64) {
    let long = img.w.max(img.h);
    if long <= max {
        return (None, 1.0);
    }
    let k = max as f64 / long as f64;
    let w = ((img.w as f64 * k).round() as u32).max(1);
    let h = ((img.h as f64 * k).round() as u32).max(1);
    match wic::resize(img, w, h) {
        Ok(s) => (Some(s), img.w as f64 / w as f64),
        Err(_) => (None, 1.0),
    }
}

pub fn faces(img: &Img) -> Vec<Rect> {
    (|| -> WinResult<Vec<Rect>> {
        wic::com();
        if !FaceDetector::IsSupported()? {
            return Ok(vec![]);
        }
        let (small, k) = scaled(img, FACE_SIDE);
        let src = small.as_ref().unwrap_or(img);
        let gray: Vec<u8> = src.px.chunks_exact(4).map(|p| ((p[0] as u32 * 29 + p[1] as u32 * 150 + p[2] as u32 * 77) >> 8) as u8).collect();
        let bmp = bitmap(&gray, src.w, src.h, BitmapPixelFormat::Gray8)?;
        let detector = FaceDetector::CreateAsync()?.join()?;
        let found = detector.DetectFacesAsync(&bmp)?.join()?;
        let mut out = vec![];
        for i in 0..found.Size()? {
            let b = found.GetAt(i)?.FaceBox()?;
            out.push(Rect { x: b.X as f64 * k, y: b.Y as f64 * k, w: b.Width as f64 * k, h: b.Height as f64 * k });
        }
        Ok(out)
    })()
    .unwrap_or_default()
}

pub fn words(img: &Img) -> Vec<(String, Rect)> {
    (|| -> WinResult<Vec<(String, Rect)>> {
        wic::com();
        let engine = OcrEngine::TryCreateFromUserProfileLanguages()?;
        let (small, k) = scaled(img, OcrEngine::MaxImageDimension()?);
        let src = small.as_ref().unwrap_or(img);
        let bmp = bitmap(&src.px, src.w, src.h, BitmapPixelFormat::Bgra8)?;
        let result = engine.RecognizeAsync(&bmp)?.join()?;
        let mut out = vec![];
        let lines = result.Lines()?;
        for i in 0..lines.Size()? {
            let words = lines.GetAt(i)?.Words()?;
            for j in 0..words.Size()? {
                let w = words.GetAt(j)?;
                let r = w.BoundingRect()?;
                let rect = Rect { x: r.X as f64 * k, y: r.Y as f64 * k, w: r.Width as f64 * k, h: r.Height as f64 * k };
                out.push((w.Text()?.to_string(), rect));
            }
        }
        Ok(out)
    })()
    .unwrap_or_default()
}
