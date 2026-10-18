//! Images: JPG, PNG, WebP, AVIF, HEIC, TIFF, BMP, ICO, camera RAW and SVG.

mod px;
mod svg;
mod wic;
mod write;

use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use windows::Win32::Graphics::Imaging::*;

use crate::catalog::{Format, Kind, ToolId, kind_of_ext};
use crate::deps;
use crate::naming::{self, Pending, stem_ext};
use crate::ops::{Ctx, OpError, OpResult, Outputs};
use crate::settings::Prefs;
use crate::tools::{Params, Rect};
use px::Img;
use write::{Modern, PdfImage};

/// Formats this module writes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Out {
    Jpg,
    Png,
    Webp,
    Avif,
    Heic,
    Tiff,
    Bmp,
    Ico,
    Pdf,
    Jxr,
}

impl Out {
    fn from_format(f: Format) -> OpResult<Out> {
        Ok(match f {
            Format::Jpg => Out::Jpg,
            Format::Png => Out::Png,
            Format::Webp => Out::Webp,
            Format::Avif => Out::Avif,
            Format::Heic if heic_encoder_available() => Out::Heic,
            Format::Heic => {
                return Err(OpError::Unsupported(
                    "This PC can't write HEIC. Install HEIF Image Extensions and HEVC Video Extensions from the Microsoft Store.".into(),
                ));
            }
            Format::Tiff => Out::Tiff,
            Format::Bmp => Out::Bmp,
            Format::Ico => Out::Ico,
            Format::Pdf => Out::Pdf,
            f => return Err(OpError::Unsupported(format!("Images can't be converted to {}.", f.label()))),
        })
    }

    /// The format a tool writes when it keeps the input's format.
    fn same_as(ext: &str) -> Out {
        match ext {
            "jpg" | "jpeg" | "jpe" | "jfif" => Out::Jpg,
            "webp" => Out::Webp,
            "avif" => Out::Avif,
            "heic" | "heif" | "hif" if heic_encoder_available() => Out::Heic,
            "tif" | "tiff" => Out::Tiff,
            "bmp" | "dib" => Out::Bmp,
            "ico" => Out::Ico,
            "jxr" | "wdp" => Out::Jxr,
            "png" | "svg" => Out::Png,
            _ => Out::Jpg,
        }
    }

    fn ext(self) -> &'static str {
        match self {
            Out::Jpg => "jpg",
            Out::Png => "png",
            Out::Webp => "webp",
            Out::Avif => "avif",
            Out::Heic => "heic",
            Out::Tiff => "tiff",
            Out::Bmp => "bmp",
            Out::Ico => "ico",
            Out::Pdf => "pdf",
            Out::Jxr => "jxr",
        }
    }

    /// The extension to write: the input's own spelling when the format is unchanged.
    fn ext_for(self, input_ext: &str) -> String {
        if Out::same_as(input_ext) == self && !matches!(input_ext, "svg") && kind_of_ext(input_ext) == Kind::Image && !is_raw(input_ext) {
            input_ext.to_string()
        } else {
            self.ext().to_string()
        }
    }

    fn lossy(self) -> bool {
        matches!(self, Out::Jpg | Out::Webp | Out::Avif | Out::Heic | Out::Jxr | Out::Pdf)
    }

    fn quality(self, p: &Prefs) -> u8 {
        match self {
            Out::Webp => p.webp_quality,
            Out::Avif => p.avif_quality,
            Out::Heic => p.heic_quality,
            _ => p.jpg_quality,
        }
    }
}

fn is_raw(ext: &str) -> bool {
    kind_of_ext(ext) == Kind::Image
        && !matches!(
            ext,
            "jpg" | "jpeg" | "jpe" | "jfif" | "png" | "webp" | "heic" | "heif" | "hif" | "avif" | "tif" | "tiff" | "bmp" | "dib" | "ico" | "jxr" | "wdp"
        )
}

fn label(ext: &str) -> String {
    match ext {
        "jpg" | "jpeg" | "jpe" | "jfif" => "a JPEG".into(),
        "heic" | "heif" | "hif" => "a HEIC".into(),
        "tif" | "tiff" => "a TIFF".into(),
        "webp" => "a WebP".into(),
        "avif" | "ico" | "svg" => format!("an {}", ext.to_uppercase()),
        e if is_raw(e) => "a camera RAW file".into(),
        e => format!("a {}", e.to_uppercase()),
    }
}

fn damaged(ext: &str) -> OpError {
    OpError::BadInput(format!("This file looks damaged or isn't really {}.", label(ext)))
}

/// What to install when this PC has no decoder for the format.
fn store_extension(ext: &str) -> Option<&'static str> {
    match ext {
        "heic" | "heif" | "hif" => Some("HEIC photos need the free HEIF Image Extensions and HEVC Video Extensions from the Microsoft Store."),
        "avif" => Some("AVIF images need the free AV1 Video Extension from the Microsoft Store."),
        "webp" => Some("WebP images need the free Webp Image Extensions from the Microsoft Store."),
        e if is_raw(e) => Some("Camera RAW files need the free Raw Image Extension from the Microsoft Store."),
        _ => None,
    }
}

fn decode_error(ext: &str, e: &windows::core::Error) -> OpError {
    if let Some(m) = store_extension(ext) {
        // MF_E_TOPO_CODEC_NOT_FOUND: the image codec is there but the HEVC/AV1 decoder behind it isn't
        if e.code().0 as u32 == 0xC00D_5212 || !wic::has_decoder(ext) {
            return OpError::Unsupported(m.into());
        }
    }
    damaged(ext)
}

/// Pixel count above which an image is refused rather than risking running out of memory.
const MAX_PIXELS: u64 = 1 << 29;

/// A decoded input, upright, as 8-bit BGRA.
struct Src {
    img: Img,
    ext: String,
    bytes: Vec<u8>,
    /// None for SVG.
    frame: Option<wic::Frame>,
}

impl Src {
    fn meta(&self) -> Option<IWICMetadataQueryReader> {
        self.frame.as_ref().and_then(|f| f.meta())
    }
}

fn read(path: &Path) -> OpResult<Vec<u8>> {
    let b = std::fs::read(path).map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => OpError::BadInput("This file has been moved or deleted.".into()),
        _ => OpError::Io(e),
    })?;
    if b.is_empty() {
        return Err(OpError::BadInput("This file is empty.".into()));
    }
    Ok(b)
}

fn load(path: &Path, fit: Option<u32>, ctx: Option<&Ctx>) -> OpResult<Src> {
    let ext = stem_ext(path).1;
    let bytes = read(path)?;
    load_bytes(bytes, ext, fit, ctx)
}

fn load_bytes(bytes: Vec<u8>, ext: String, fit: Option<u32>, ctx: Option<&Ctx>) -> OpResult<Src> {
    if ext == "svg" {
        let img = svg::render(&bytes, fit)?;
        return Ok(Src { img, ext, bytes, frame: None });
    }
    let frame = wic::open(&bytes).map_err(|e| decode_error(&ext, &e))?;
    if frame.w == 0 || frame.h == 0 || !complete(&bytes, &frame.container) {
        return Err(damaged(&ext));
    }
    if frame.w as u64 * frame.h as u64 > MAX_PIXELS {
        return Err(OpError::Unsupported(format!(
            "This image is too large to open ({} megapixels).",
            frame.w as u64 * frame.h as u64 / 1_000_000
        )));
    }
    let scale = fit.and_then(|m| {
        let long = frame.w.max(frame.h);
        (long > m).then(|| {
            let k = m as f64 / long as f64;
            ((frame.w as f64 * k).round() as u32, (frame.h as f64 * k).round() as u32)
        })
    });
    let img = frame.pixels(scale, ctx, &|e| decode_error(&ext, e))?;
    Ok(Src { img, ext, bytes, frame: Some(frame) })
}

/// WIC paints the missing part of a cut-off PNG, JPEG or icon grey instead of failing.
fn complete(b: &[u8], container: &windows::core::GUID) -> bool {
    if *container == GUID_ContainerFormatPng {
        png_complete(b)
    } else if *container == GUID_ContainerFormatJpeg {
        jpeg_complete(b)
    } else if *container == GUID_ContainerFormatIco {
        let n = b.get(4..6).map_or(0, |c| u16::from_le_bytes([c[0], c[1]]) as usize);
        (0..n).all(|i| {
            let e = 6 + i * 16;
            b.get(e..e + 16).is_some_and(|e| {
                let len = u32::from_le_bytes(e[8..12].try_into().unwrap()) as usize;
                let off = u32::from_le_bytes(e[12..16].try_into().unwrap()) as usize;
                off.checked_add(len).is_some_and(|end| end <= b.len() && (!b[off..].starts_with(b"\x89PNG") || png_complete(&b[off..end])))
            })
        })
    } else {
        true
    }
}

fn png_complete(b: &[u8]) -> bool {
    let mut i = 8usize;
    while i + 8 <= b.len() {
        if &b[i + 4..i + 8] == b"IEND" {
            return true;
        }
        let len = u32::from_be_bytes(b[i..i + 4].try_into().unwrap()) as usize;
        i = i.saturating_add(12).saturating_add(len);
    }
    false
}

/// Walks the segments to the end-of-image marker.
fn jpeg_complete(b: &[u8]) -> bool {
    let mut i = 2usize;
    loop {
        while b.get(i) == Some(&0xFF) && b.get(i + 1) == Some(&0xFF) {
            i += 1;
        }
        let (Some(&0xFF), Some(&m)) = (b.get(i), b.get(i + 1)) else { return false };
        match m {
            0xD9 => return true,
            0x01 | 0xD0..=0xD8 => {
                i += 2;
                continue;
            }
            _ => {}
        }
        let Some(len) = b.get(i + 2..i + 4).map(|l| u16::from_be_bytes([l[0], l[1]]) as usize) else { return false };
        let end = i + 2 + len;
        if end > b.len() {
            return false;
        }
        i = end;
        if m == 0xDA {
            // entropy-coded data runs to the next marker that isn't a stuffed zero or a restart
            loop {
                let Some(k) = b[i..].iter().position(|&x| x == 0xFF) else { return false };
                i += k;
                match b.get(i + 1) {
                    None => return false,
                    Some(0x00 | 0xD0..=0xD7) => i += 2,
                    Some(_) => break,
                }
            }
        }
    }
}

fn png_raw(img: &Img, meta: Option<&IWICMetadataQueryReader>) -> OpResult<Vec<u8>> {
    let props = [("FilterOption", wic::Prop::U8(WICPngFilterAdaptive.0 as u8))];
    if img.has_alpha() {
        let e = wic::Encode { props: &props, meta, ..wic::Encode::new(GUID_ContainerFormatPng, GUID_WICPixelFormat32bppBGRA) };
        wic::encode(&wic::Raw::bgra(img), &e, None)
    } else {
        let bgr = img.bgr_on([255; 3])?;
        let e = wic::Encode { props: &props, meta, ..wic::Encode::new(GUID_ContainerFormatPng, GUID_WICPixelFormat24bppBGR) };
        wic::encode(&wic::Raw::bgr(img.w, img.h, &bgr), &e, None)
    }
}

fn png(img: &Img) -> OpResult<Vec<u8>> {
    png_raw(img, None)
}

/// 8-bit palette PNG: exact when the image has 256 colours or fewer, dithered median cut otherwise.
fn png_indexed(img: &Img) -> OpResult<Vec<u8>> {
    let raw = wic::Raw::bgra(img);
    let (palette, dither) = match img.colours(256) {
        Some(c) => (wic::palette_exact(&c)?, WICBitmapDitherTypeNone),
        None => (wic::palette_median(&raw, img.has_alpha())?, WICBitmapDitherTypeErrorDiffusion),
    };
    let e = wic::Encode { palette: Some(&palette), dither, ..wic::Encode::new(GUID_ContainerFormatPng, GUID_WICPixelFormat8bppIndexed) };
    wic::encode(&raw, &e, None)
}

/// JPEG with transparency flattened onto white.
fn jpeg(img: &Img, quality: u8, meta: Option<&IWICMetadataQueryReader>) -> OpResult<Vec<u8>> {
    let bgr = img.bgr_on([255; 3])?;
    let props = [("ImageQuality", wic::Prop::F32(quality.clamp(1, 100) as f32 / 100.0))];
    let e = wic::Encode { props: &props, meta, ..wic::Encode::new(GUID_ContainerFormatJpeg, GUID_WICPixelFormat24bppBGR) };
    wic::encode(&wic::Raw::bgr(img.w, img.h, &bgr), &e, None)
}

fn encode(img: &Img, out: Out, quality: u8, meta: Option<&IWICMetadataQueryReader>, ctx: Option<&Ctx>) -> OpResult<Vec<u8>> {
    let alpha = img.has_alpha();
    let wic_with_alpha = |container, props: &[(&str, wic::Prop)]| {
        if alpha {
            let e = wic::Encode { props, meta, ..wic::Encode::new(container, GUID_WICPixelFormat32bppBGRA) };
            wic::encode(&wic::Raw::bgra(img), &e, ctx)
        } else {
            let bgr = img.bgr_on([255; 3])?;
            let e = wic::Encode { props, meta, ..wic::Encode::new(container, GUID_WICPixelFormat24bppBGR) };
            wic::encode(&wic::Raw::bgr(img.w, img.h, &bgr), &e, ctx)
        }
    };
    match out {
        Out::Jpg => jpeg(img, quality, meta),
        Out::Png => png_raw(img, meta),
        Out::Webp => write::modern(img, Modern::Webp, quality, ctx),
        Out::Avif => write::modern(img, Modern::Avif, quality, ctx),
        Out::Heic => {
            let bgr = img.bgr_on([255; 3])?;
            let props = [("ImageQuality", wic::Prop::F32(quality.clamp(1, 100) as f32 / 100.0))];
            let e = wic::Encode { props: &props, meta, ..wic::Encode::new(GUID_ContainerFormatHeif, GUID_WICPixelFormat24bppBGR) };
            wic::encode(&wic::Raw::bgr(img.w, img.h, &bgr), &e, ctx)
        }
        Out::Tiff => wic_with_alpha(GUID_ContainerFormatTiff, &[("TiffCompressionMethod", wic::Prop::U8(WICTiffCompressionLZW.0 as u8))]),
        Out::Bmp => wic_with_alpha(GUID_ContainerFormatBmp, &[("EnableV5Header32bppBGRA", wic::Prop::Bool(true))]),
        Out::Jxr => wic_with_alpha(GUID_ContainerFormatWmp, &[("ImageQuality", wic::Prop::F32(quality.clamp(1, 100) as f32 / 100.0))]),
        Out::Ico => write::ico(img),
        Out::Pdf => Ok(write::pdf(&[PdfImage::from_img(img, quality)?])),
    }
}

/// The PDF page for a source: an untouched upright RGB or grey JPEG goes in as-is.
fn pdf_page(src: &Src, quality: u8) -> OpResult<PdfImage> {
    if let Some(f) = &src.frame
        && f.container == GUID_ContainerFormatJpeg
        && f.orientation == 1
    {
        let pf = f.pixel_format();
        if pf == GUID_WICPixelFormat24bppBGR || pf == GUID_WICPixelFormat8bppGray {
            return Ok(PdfImage::Jpeg { data: src.bytes.clone(), w: f.w, h: f.h, gray: pf == GUID_WICPixelFormat8bppGray });
        }
    }
    PdfImage::from_img(&src.img, quality)
}

/// Shortens the stem so the output, its temp name and any " (n)" stay inside Windows' 255-char
/// name and 260-char path limits. The last `keep` characters (a tool's suffix) survive.
fn fit_name(want: PathBuf, keep: usize) -> PathBuf {
    let (stem, ext) = stem_ext(&want);
    let dir = want.parent().map(Path::to_path_buf).unwrap_or_default();
    let dir_len = dir.as_os_str().encode_wide().count() + 1;
    let ext_len = if ext.is_empty() { 0 } else { ext.encode_utf16().count() + 1 };
    let budget = 240usize.saturating_sub(dir_len).min(230).saturating_sub(ext_len);
    let chars: Vec<char> = stem.chars().collect();
    if stem.encode_utf16().count() <= budget || chars.len() <= keep {
        return want;
    }
    let tail: String = chars[chars.len() - keep..].iter().collect();
    let room = budget.saturating_sub(tail.encode_utf16().count());
    let mut head = String::new();
    for c in &chars[..chars.len() - keep] {
        if head.encode_utf16().count() + c.len_utf16() > room {
            break;
        }
        head.push(*c);
    }
    let head = head.trim_end_matches(['.', ' ']);
    if head.is_empty() {
        return want;
    }
    let name = format!("{head}{tail}");
    dir.join(if ext.is_empty() { name } else { format!("{name}.{ext}") })
}

fn out_path(input: &Path, suffix: Option<&str>, ext: &str) -> PathBuf {
    match suffix {
        Some(s) => fit_name(naming::suffixed(input, s, ext), s.chars().count() + 1),
        None => fit_name(naming::converted(input, ext), 0),
    }
}

fn save(bytes: &[u8], want: PathBuf) -> OpResult<PathBuf> {
    let p = Pending::new(want)?;
    std::fs::write(p.tmp(), bytes)?;
    Ok(p.commit()?)
}

pub fn heic_encoder_available() -> bool {
    static OK: OnceLock<bool> = OnceLock::new();
    *OK.get_or_init(|| {
        let img = Img { w: 16, h: 16, px: vec![128; 16 * 16 * 4] };
        encode(&img, Out::Heic, 80, None, None).is_ok_and(|b| !b.is_empty())
    })
}

pub fn cutout_available() -> bool {
    deps::onnxruntime().is_some() && deps::cutout_model().is_some()
}

pub fn convert(input: &Path, to: Format, ctx: &Ctx) -> OpResult<Outputs> {
    let out = Out::from_format(to)?;
    let src = load(input, None, Some(ctx))?;
    ctx.check()?;
    let q = out.quality(ctx.prefs);
    let bytes = if out == Out::Pdf { write::pdf(&[pdf_page(&src, q)?]) } else { encode(&src.img, out, q, src.meta().as_ref(), Some(ctx))? };
    ctx.check()?;
    ctx.progress.set(0.95);
    Ok(vec![save(&bytes, out_path(input, None, out.ext()))?])
}

pub fn tool(tool: ToolId, _inputs: &[PathBuf], _params: &Params, _ctx: &Ctx) -> OpResult<Outputs> {
    Err(OpError::Unsupported(format!("{tool:?} for images isn't built yet")))
}

/// A PNG or JPG copy no larger than `max_side`, for editor windows (handles HEIC, RAW, SVG).
pub fn preview(input: &Path, max_side: u32) -> OpResult<PathBuf> {
    let meta = std::fs::metadata(input).map_err(|_| OpError::BadInput("This file has been moved or deleted.".into()))?;
    let mtime = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos());
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (input, max_side, mtime, meta.len()).hash(&mut h);
    let key = format!("{:016x}", h.finish());
    let dir = std::env::temp_dir().join("ShiftDrop").join("previews");
    for ext in ["jpg", "png"] {
        let p = dir.join(format!("{key}.{ext}"));
        if p.is_file() {
            return Ok(p);
        }
    }
    std::fs::create_dir_all(&dir)?;
    let src = load(input, (max_side > 0).then_some(max_side), None)?;
    let (bytes, ext) = if src.img.has_alpha() { (png(&src.img)?, "png") } else { (jpeg(&src.img, 85, None)?, "jpg") };
    let p = dir.join(format!("{key}.{ext}"));
    let tmp = dir.join(format!("{key}.{}.{:?}.tmp", std::process::id(), std::thread::current().id()));
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, &p)?;
    Ok(p)
}

/// Width and height in pixels after EXIF orientation.
pub fn dimensions(input: &Path) -> OpResult<(u32, u32)> {
    let ext = stem_ext(input).1;
    let bytes = read(input)?;
    if ext == "svg" {
        return svg::size(&bytes);
    }
    Ok(wic::open(&bytes).map_err(|e| decode_error(&ext, &e))?.upright_size())
}

pub fn read_metadata(_input: &Path) -> OpResult<BTreeMap<String, String>> {
    Ok(BTreeMap::new())
}

/// Faces, in source pixels, for the redact window.
pub fn detect_faces(_input: &Path) -> OpResult<Vec<Rect>> {
    Ok(vec![])
}

/// Words found by OCR, in source pixels, for the redact window.
pub fn detect_text(_input: &Path) -> OpResult<Vec<(String, Rect)>> {
    Ok(vec![])
}
