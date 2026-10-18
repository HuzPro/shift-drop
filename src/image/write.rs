//! Formats WIC can't write: ICO, PDF, and WebP/AVIF through the bundled ffmpeg.

use std::ffi::OsString;
use std::io::{Read, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

use flate2::Compression;
use flate2::write::ZlibEncoder;

use super::px::Img;
use super::wic;
use crate::deps;
use crate::ops::{Ctx, OpError, OpResult};

const ICO_SIZES: [u32; 7] = [16, 24, 32, 48, 64, 128, 256];

/// Square-padded, every size from 16 to 256 px, each entry a PNG.
pub fn ico(img: &Img) -> OpResult<Vec<u8>> {
    let side = img.w.max(img.h);
    let (w, h) = (
        ((img.w as f64 * 256.0 / side as f64).round() as u32).max(1),
        ((img.h as f64 * 256.0 / side as f64).round() as u32).max(1),
    );
    let fitted = wic::resize(img, w, h)?;
    let mut square = Img::new(256, 256)?;
    square.paste(&fitted, (256 - w) / 2, (256 - h) / 2);
    let mut entries = vec![];
    for s in ICO_SIZES {
        let one = if s == 256 { Img { w: 256, h: 256, px: square.px.clone() } } else { wic::resize(&square, s, s)? };
        entries.push((s, super::png(&one)?));
    }
    let mut out = vec![0, 0, 1, 0];
    out.extend((entries.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * entries.len() as u32;
    for (s, data) in &entries {
        let b = if *s == 256 { 0 } else { *s as u8 };
        out.extend([b, b, 0, 0]);
        out.extend(1u16.to_le_bytes());
        out.extend(32u16.to_le_bytes());
        out.extend((data.len() as u32).to_le_bytes());
        out.extend(offset.to_le_bytes());
        offset += data.len() as u32;
    }
    for (_, data) in entries {
        out.extend(data);
    }
    Ok(out)
}

pub enum PdfImage {
    /// Baseline or progressive JPEG bytes, used as-is.
    Jpeg { data: Vec<u8>, w: u32, h: u32, gray: bool },
    /// Zlib-compressed RGB plus an optional zlib-compressed alpha mask.
    Flate { rgb: Vec<u8>, alpha: Option<Vec<u8>>, w: u32, h: u32 },
}

impl PdfImage {
    fn size(&self) -> (u32, u32) {
        match self {
            PdfImage::Jpeg { w, h, .. } | PdfImage::Flate { w, h, .. } => (*w, *h),
        }
    }

    /// JPEG when the image is opaque, lossless with a soft mask when it isn't.
    pub fn from_img(img: &Img, quality: u8) -> OpResult<PdfImage> {
        if img.has_alpha() {
            let mut rgb = Vec::with_capacity(img.w as usize * img.h as usize * 3);
            let mut alpha = Vec::with_capacity(img.w as usize * img.h as usize);
            for p in img.px.chunks_exact(4) {
                rgb.extend([p[2], p[1], p[0]]);
                alpha.push(p[3]);
            }
            Ok(PdfImage::Flate { rgb: zlib(&rgb)?, alpha: Some(zlib(&alpha)?), w: img.w, h: img.h })
        } else {
            Ok(PdfImage::Jpeg { data: super::jpeg(img, quality, None)?, w: img.w, h: img.h, gray: false })
        }
    }
}

fn zlib(data: &[u8]) -> OpResult<Vec<u8>> {
    let mut z = ZlibEncoder::new(Vec::new(), Compression::default());
    z.write_all(data)?;
    Ok(z.finish()?)
}

/// One page per image, each page the image's size at 96 DPI.
pub fn pdf(pages: &[PdfImage]) -> Vec<u8> {
    let mut out: Vec<u8> = b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n".to_vec();
    let mut offsets: Vec<usize> = vec![];
    let n = pages.len();
    // objects: 1 catalog, 2 pages, then per page: page, contents, image, mask
    let first = |i: usize| 3 + i * 4;
    let mut obj = |out: &mut Vec<u8>, id: usize, dict: &str, stream: Option<&[u8]>| {
        if offsets.len() < id {
            offsets.resize(id, 0);
        }
        offsets[id - 1] = out.len();
        out.extend(format!("{id} 0 obj\n{dict}").as_bytes());
        if let Some(s) = stream {
            out.extend(b"\nstream\n");
            out.extend(s);
            out.extend(b"\nendstream");
        }
        out.extend(b"\nendobj\n");
    };
    obj(&mut out, 1, "<< /Type /Catalog /Pages 2 0 R >>", None);
    let kids: Vec<String> = (0..n).map(|i| format!("{} 0 R", first(i))).collect();
    obj(&mut out, 2, &format!("<< /Type /Pages /Kids [{}] /Count {n} >>", kids.join(" ")), None);
    for (i, img) in pages.iter().enumerate() {
        let (page, contents, image, mask) = (first(i), first(i) + 1, first(i) + 2, first(i) + 3);
        let (w, h) = img.size();
        let (pw, ph) = (w as f64 * 0.75, h as f64 * 0.75);
        obj(
            &mut out,
            page,
            &format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {pw:.2} {ph:.2}] /Resources << /XObject << /Im0 {image} 0 R >> >> /Contents {contents} 0 R >>"
            ),
            None,
        );
        let draw = format!("q {pw:.2} 0 0 {ph:.2} 0 0 cm /Im0 Do Q");
        obj(&mut out, contents, &format!("<< /Length {} >>", draw.len()), Some(draw.as_bytes()));
        match img {
            PdfImage::Jpeg { data, gray, .. } => {
                let cs = if *gray { "/DeviceGray" } else { "/DeviceRGB" };
                let d = format!(
                    "<< /Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace {cs} /BitsPerComponent 8 /Filter /DCTDecode /Length {} >>",
                    data.len()
                );
                obj(&mut out, image, &d, Some(data));
                obj(&mut out, mask, "null", None);
            }
            PdfImage::Flate { rgb, alpha, .. } => {
                let smask = if alpha.is_some() { format!(" /SMask {mask} 0 R") } else { String::new() };
                let d = format!(
                    "<< /Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /FlateDecode{smask} /Length {} >>",
                    rgb.len()
                );
                obj(&mut out, image, &d, Some(rgb));
                match alpha {
                    Some(a) => {
                        let d = format!(
                            "<< /Type /XObject /Subtype /Image /Width {w} /Height {h} /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /FlateDecode /Length {} >>",
                            a.len()
                        );
                        obj(&mut out, mask, &d, Some(a));
                    }
                    None => obj(&mut out, mask, "null", None),
                }
            }
        }
    }
    let xref = out.len();
    let count = offsets.len() + 1;
    out.extend(format!("xref\n0 {count}\n0000000000 65535 f \n").as_bytes());
    for o in &offsets {
        out.extend(format!("{o:010} 00000 n \n").as_bytes());
    }
    out.extend(format!("trailer\n<< /Size {count} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n").as_bytes());
    out
}

/// A scratch folder under %TEMP%\ShiftDrop, removed with everything in it on drop.
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn new() -> OpResult<Scratch> {
        static N: AtomicU32 = AtomicU32::new(0);
        let d = std::env::temp_dir()
            .join("ShiftDrop")
            .join("work")
            .join(format!("i{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d)?;
        Ok(Scratch(d))
    }

    pub fn path(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Modern {
    Webp,
    Avif,
}

/// WebP or AVIF through ffmpeg, alpha kept. `quality` is 1..=100.
pub fn modern(img: &Img, kind: Modern, quality: u8, ctx: Option<&Ctx>) -> OpResult<Vec<u8>> {
    let ff = deps::ffmpeg()
        .ok_or_else(|| OpError::Unsupported("ShiftDrop's ffmpeg helper is missing, so WebP and AVIF can't be written. Reinstall ShiftDrop.".into()))?;
    let work = Scratch::new()?;
    let input = work.path("in.png");
    std::fs::write(&input, super::png(img)?)?;
    let q = quality.clamp(1, 100) as u32;
    let mut args: Vec<OsString> =
        ["-hide_banner", "-nostdin", "-loglevel", "error", "-y", "-i"].iter().map(OsString::from).collect();
    args.push(input.into());
    let out = match kind {
        Modern::Webp => {
            args.extend(["-frames:v", "1", "-c:v", "libwebp", "-compression_level", "4", "-quality"].map(OsString::from));
            args.push(q.to_string().into());
            work.path("out.webp")
        }
        Modern::Avif => {
            // the alpha plane goes in a second, grey stream; it must not keep the PNG's RGB
            // colour matrix, which libaom only accepts for 4:4:4
            let colour = "format=yuv420p,setparams=colorspace=bt470bg:range=tv";
            if img.has_alpha() {
                let graph = format!("[0:v]format=rgba,split[c][a];[c]{colour}[c2];[a]alphaextract,setparams=colorspace=bt470bg:range=pc[a2]");
                args.extend(["-filter_complex".into(), graph.into(), "-map".into(), "[c2]".into(), "-map".into(), "[a2]".into()]);
            } else {
                args.extend(["-vf".into(), OsString::from(colour)]);
            }
            let crf = (100 - q) * 63 / 100;
            args.extend(
                ["-frames:v", "1", "-c:v", "libaom-av1", "-still-picture", "1", "-cpu-used", "6", "-row-mt", "1", "-b:v", "0", "-crf"]
                    .map(OsString::from),
            );
            args.push(crf.to_string().into());
            work.path("out.avif")
        }
    };
    args.push(out.clone().into());
    if let Some(c) = ctx {
        c.check()?;
        c.progress.set(0.5);
    }
    run(&ff, &args, ctx)?;
    Ok(std::fs::read(&out)?)
}

/// The alpha plane of an AVIF as one byte per pixel, read by ffmpeg because Windows' AVIF
/// decoder drops it. None when there's no ffmpeg or the plane isn't `w` x `h`.
pub fn avif_alpha(bytes: &[u8], w: u32, h: u32, ctx: Option<&Ctx>) -> Option<Vec<u8>> {
    let ff = deps::ffmpeg()?;
    let work = Scratch::new().ok()?;
    let input = work.path("in.avif");
    std::fs::write(&input, bytes).ok()?;
    let out = work.path("alpha.gray");
    let mut args: Vec<OsString> = ["-hide_banner", "-nostdin", "-loglevel", "error", "-y", "-i"].map(OsString::from).to_vec();
    args.push(input.into());
    args.extend(["-map", "0:v:1", "-frames:v", "1", "-f", "rawvideo", "-pix_fmt", "gray"].map(OsString::from));
    args.push(out.clone().into());
    run(&ff, &args, ctx).ok()?;
    std::fs::read(&out).ok().filter(|a| a.len() == w as usize * h as usize)
}

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Runs a helper with no console window, killing it if the job is cancelled.
pub fn run(exe: &Path, args: &[OsString], ctx: Option<&Ctx>) -> OpResult<()> {
    let mut child = Command::new(exe)
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| OpError::Failed(format!("ffmpeg didn't start: {e}")))?;
    let mut err = child.stderr.take();
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(e) = err.as_mut() {
            let _ = e.read_to_string(&mut s);
        }
        s
    });
    loop {
        if let Some(status) = child.try_wait()? {
            let log = reader.join().unwrap_or_default();
            if status.success() {
                return Ok(());
            }
            let tail = log.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("no details").trim().to_string();
            return Err(OpError::Failed(format!("ffmpeg couldn't write the image: {tail}")));
        }
        if ctx.is_some_and(|c| c.progress.cancelled()) {
            let _ = child.kill();
            let _ = child.wait();
            return Err(OpError::Cancelled);
        }
        std::thread::sleep(std::time::Duration::from_millis(30));
    }
}
