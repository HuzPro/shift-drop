//! Images: JPG, PNG, WebP, AVIF, HEIC, TIFF, BMP, ICO, camera RAW and SVG.

mod cutout;
mod d2d;
mod detect;
mod meta;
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
use crate::tools::{self, CollageLayout, Cover, CropImage, Level, Params, Rect, RedactImage, Squeeze};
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
        let same = match self {
            Out::Jpg => matches!(input_ext, "jpg" | "jpeg" | "jpe" | "jfif"),
            Out::Tiff => matches!(input_ext, "tif" | "tiff"),
            Out::Heic => matches!(input_ext, "heic" | "heif" | "hif"),
            Out::Bmp => matches!(input_ext, "bmp" | "dib"),
            Out::Jxr => matches!(input_ext, "jxr" | "wdp"),
            o => o.ext() == input_ext,
        };
        if same { input_ext.to_string() } else { self.ext().to_string() }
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

/// "JPEG", "camera RAW", "WebP"...
fn kind_name(ext: &str) -> String {
    match ext {
        "jpg" | "jpeg" | "jpe" | "jfif" => "JPEG".into(),
        "heic" | "heif" | "hif" => "HEIC".into(),
        "tif" | "tiff" => "TIFF".into(),
        "webp" => "WebP".into(),
        e if is_raw(e) => "camera RAW".into(),
        e => e.to_uppercase(),
    }
}

fn label(ext: &str) -> String {
    let name = kind_name(ext);
    match ext {
        "avif" | "ico" | "svg" => format!("an {name}"),
        e if is_raw(e) => format!("a {name} file"),
        _ => format!("a {name}"),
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

/// The auxiliary-image type an AVIF alpha plane is tagged with.
const AVIF_ALPHA: &[u8] = b"urn:mpeg:mpegB:cicp:systems:auxiliary:alpha";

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
    fn carry(&self) -> Option<wic::Carry> {
        self.frame.as_ref().map(|f| f.carry())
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
    let mut img = frame.pixels(scale, ctx, &|e| decode_error(&ext, e))?;
    // Windows' AVIF decoder drops the alpha plane, so ffmpeg reads it
    if frame.container == GUID_ContainerFormatHeif
        && bytes.windows(AVIF_ALPHA.len()).any(|w| w == AVIF_ALPHA)
        && !img.has_alpha()
        && let Some(a) = write::avif_alpha(&bytes, frame.w, frame.h, ctx)
    {
        let a = if (img.w, img.h) == (frame.w, frame.h) {
            a
        } else {
            let raw = wic::Raw { fmt: GUID_WICPixelFormat8bppGray, w: frame.w, h: frame.h, stride: frame.w, data: &a };
            wic::scale(&raw, 1, img.w, img.h)?
        };
        for (p, a) in img.px.chunks_exact_mut(4).zip(a) {
            p[3] = a;
        }
    }
    Ok(Src { img, ext, bytes, frame: Some(frame) })
}

/// WIC paints the missing part of a cut-off PNG, JPEG or icon grey instead of failing.
fn complete(b: &[u8], container: &windows::core::GUID) -> bool {
    if *container == GUID_ContainerFormatPng {
        png_complete(b)
    } else if *container == GUID_ContainerFormatJpeg {
        meta::jpeg_end(b).is_some()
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

fn png_raw(img: &Img, meta: Option<&wic::Carry>) -> OpResult<Vec<u8>> {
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

/// 8-bit palette PNG: exact when `colours` lists every colour, dithered median cut otherwise.
fn png_indexed(img: &Img, colours: Option<Vec<u32>>) -> OpResult<Vec<u8>> {
    let raw = wic::Raw::bgra(img);
    let (palette, dither) = match colours {
        Some(c) => (wic::palette_exact(&c)?, WICBitmapDitherTypeNone),
        None => (wic::palette_median(&raw, img.has_alpha())?, WICBitmapDitherTypeErrorDiffusion),
    };
    // unfiltered rows compress best for palette images
    let props = [("FilterOption", wic::Prop::U8(WICPngFilterNone.0 as u8))];
    let e = wic::Encode { palette: Some(&palette), dither, props: &props, ..wic::Encode::new(GUID_ContainerFormatPng, GUID_WICPixelFormat8bppIndexed) };
    wic::encode(&raw, &e, None)
}

/// JPEG with transparency flattened onto white.
fn jpeg(img: &Img, quality: u8, meta: Option<&wic::Carry>) -> OpResult<Vec<u8>> {
    let bgr = img.bgr_on([255; 3])?;
    let props = [("ImageQuality", wic::Prop::F32(quality.clamp(1, 100) as f32 / 100.0))];
    let e = wic::Encode { props: &props, meta, ..wic::Encode::new(GUID_ContainerFormatJpeg, GUID_WICPixelFormat24bppBGR) };
    wic::encode(&wic::Raw::bgr(img.w, img.h, &bgr), &e, None)
}

fn encode(img: &Img, out: Out, quality: u8, meta: Option<&wic::Carry>, ctx: Option<&Ctx>) -> OpResult<Vec<u8>> {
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
            // up to the end marker: pictures phones tack on after it (previews, depth maps) stay out
            let end = meta::jpeg_end(&src.bytes).unwrap_or(src.bytes.len());
            return Ok(PdfImage::Jpeg { data: src.bytes[..end].to_vec(), w: f.w, h: f.h, gray: pf == GUID_WICPixelFormat8bppGray });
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
    let bytes = if out == Out::Pdf { write::pdf(&[pdf_page(&src, q)?]) } else { encode(&src.img, out, q, src.carry().as_ref(), Some(ctx))? };
    ctx.check()?;
    ctx.progress.set(0.95);
    Ok(vec![save(&bytes, out_path(input, None, out.ext()))?])
}

pub fn tool(tool: ToolId, inputs: &[PathBuf], params: &Params, ctx: &Ctx) -> OpResult<Outputs> {
    if inputs.is_empty() {
        return Err(OpError::BadInput("No files".into()));
    }
    match (tool, params) {
        (ToolId::CreatePdf, _) => Ok(vec![create_pdf(inputs, ctx)?]),
        (ToolId::Collage, Params::Collage(p)) => Ok(vec![collage(inputs, p, ctx)?]),
        (ToolId::Collage, _) => Ok(vec![collage(inputs, &tools::Collage::default(), ctx)?]),
        (ToolId::Compress, Params::Compress(p)) => each(inputs, |i| compress(i, p, ctx)),
        (ToolId::Compress, _) => {
            let p = tools::Compress { squeeze: Squeeze::Level { level: ctx.prefs.compress_level }, ..Default::default() };
            each(inputs, |i| compress(i, &p, ctx))
        }
        (ToolId::Crop, Params::CropImage(p)) => each(inputs, |i| crop(i, p, ctx)),
        (ToolId::Edit, Params::EditImage(p)) => each(inputs, |i| restyle(i, "Edited", None, ctx, |img| d2d::edit(&img, p))),
        (ToolId::Annotate, Params::Annotate(p)) => each(inputs, |i| restyle(i, "Annotated", Some(Out::Png), ctx, |img| d2d::annotate(&img, &p.marks))),
        (ToolId::Redact, Params::RedactImage(p)) => each(inputs, |i| restyle(i, "Redacted", None, ctx, |img| redact(img, p))),
        (ToolId::CutOut, _) => each(inputs, |i| {
            restyle(i, "Cutout", Some(Out::Png), ctx, |mut img| {
                cutout::cut_out(&mut img, ctx)?;
                Ok(img)
            })
        }),
        (ToolId::Metadata, Params::Metadata(p)) => each(inputs, |i| metadata(i, p, ctx)),
        (ToolId::Metadata, _) => each(inputs, |i| metadata(i, &tools::Metadata::default(), ctx)),
        (t, _) if matches!(t, ToolId::Crop | ToolId::Edit | ToolId::Annotate | ToolId::Redact) => {
            Err(OpError::BadInput(format!("{t:?} needs its editor settings.")))
        }
        (t, _) => Err(OpError::Unsupported(format!("{t:?} isn't available for images."))),
    }
}

/// Runs a per-file tool over every input; if one fails, the outputs already made are removed.
fn each(inputs: &[PathBuf], f: impl Fn(&Path) -> OpResult<PathBuf>) -> OpResult<Outputs> {
    let mut done = vec![];
    for input in inputs {
        match f(input) {
            Ok(p) => done.push(p),
            Err(e) => {
                for p in &done {
                    let _ = std::fs::remove_file(p);
                }
                return Err(e);
            }
        }
    }
    Ok(done)
}

/// Decode, change the pixels, write beside the original with `suffix` (same format unless `out`).
fn restyle(input: &Path, suffix: &str, out: Option<Out>, ctx: &Ctx, f: impl FnOnce(Img) -> OpResult<Img>) -> OpResult<PathBuf> {
    let Src { img, ext, frame, .. } = load(input, None, Some(ctx))?;
    ctx.check()?;
    let img = f(img)?;
    ctx.check()?;
    ctx.progress.set(0.85);
    let out = out.unwrap_or_else(|| Out::same_as(&ext));
    let meta = frame.as_ref().map(|f| f.carry());
    let bytes = encode(&img, out, out.quality(ctx.prefs), meta.as_ref(), Some(ctx))?;
    save(&bytes, out_path(input, Some(suffix), &out.ext_for(&ext)))
}

fn crop(input: &Path, p: &CropImage, ctx: &Ctx) -> OpResult<PathBuf> {
    restyle(input, "Cropped", None, ctx, |img| {
        let mut img = match (p.rotate as u32 + 45) / 90 % 4 {
            1 => img.rotated90()?,
            2 => img.flipped_h().flipped_v(),
            3 => img.rotated90()?.flipped_h().flipped_v(),
            _ => img,
        };
        if p.flip_h {
            img = img.flipped_h();
        }
        if p.flip_v {
            img = img.flipped_v();
        }
        match p.rect {
            Some(r) => {
                let (x, y, w, h) = clamp_rect(&r, &img).ok_or_else(|| OpError::BadInput("The crop area is outside the picture.".into()))?;
                img.crop(x, y, w, h)
            }
            None => Ok(img),
        }
    })
}

/// The part of `r` inside the image, in whole pixels; None when nothing is left.
fn clamp_rect(r: &Rect, img: &Img) -> Option<(u32, u32, u32, u32)> {
    if !(r.x.is_finite() && r.y.is_finite() && r.w.is_finite() && r.h.is_finite()) {
        return None;
    }
    let x0 = r.x.min(r.x + r.w).round().clamp(0.0, img.w as f64) as u32;
    let y0 = r.y.min(r.y + r.h).round().clamp(0.0, img.h as f64) as u32;
    let x1 = r.x.max(r.x + r.w).round().clamp(0.0, img.w as f64) as u32;
    let y1 = r.y.max(r.y + r.h).round().clamp(0.0, img.h as f64) as u32;
    (x1 > x0 && y1 > y0).then_some((x0, y0, x1 - x0, y1 - y0))
}

fn redact(mut img: Img, p: &RedactImage) -> OpResult<Img> {
    for r in &p.areas {
        let Some((x, y, w, h)) = clamp_rect(r, &img) else { continue };
        match p.cover {
            Cover::Solid => px::fill(&mut img, x, y, w, h, [p.color.b, p.color.g, p.color.r, 255]),
            Cover::Pixelate => px::pixelate(&mut img, x, y, w, h, (w.max(h) / 8).clamp(6, 96)),
            Cover::Blur => {
                // pixelate first so nothing of the original survives, then blur the blocks smooth
                let block = (w.min(h) / 4).clamp(4, 64);
                px::pixelate(&mut img, x, y, w, h, block);
                let blurred = d2d::blur(&img.crop(x, y, w, h)?, (block as f32 * 0.8).max(3.0))?;
                img.paste(&blurred, x, y);
            }
        }
    }
    Ok(img)
}

fn level_quality(l: Level) -> u8 {
    match l {
        Level::Light => 85,
        Level::Medium => 72,
        Level::Strong => 55,
    }
}

fn compress(input: &Path, p: &tools::Compress, ctx: &Ctx) -> OpResult<PathBuf> {
    let Src { img, ext, bytes, frame } = load(input, None, Some(ctx))?;
    let budget = bytes.len() as u64;
    drop(bytes);
    let out = match p.format {
        Some(f) => Out::from_format(f)?,
        None if matches!(ext.as_str(), "bmp" | "dib") => Out::Png,
        None => Out::same_as(&ext),
    };
    let strong = matches!(p.squeeze, Squeeze::Level { level: Level::Strong });
    let img = match p.max_side.or(strong.then_some(2560)) {
        Some(m) => wic::fit_within(img, m.max(1))?,
        None => img,
    };
    ctx.check()?;
    ctx.progress.set(0.5);
    let meta = frame.as_ref().map(|f| f.carry());
    let meta = meta.as_ref();
    let best = match p.squeeze {
        Squeeze::Level { level } => attempt(&img, out, level_quality(level), strong, meta, ctx)?,
        Squeeze::Quality { quality } => attempt(&img, out, quality.clamp(1, 100), quality < 60, meta, ctx)?,
        Squeeze::Percent { percent } => to_size(img, out, budget * percent.clamp(1, 100) as u64 / 100, meta, ctx)?,
        Squeeze::TargetKb { kb } => to_size(img, out, kb.max(1) * 1024, meta, ctx)?,
    };
    if best.len() as u64 >= budget {
        return Err(OpError::BadInput("This image is already as small as it gets.".into()));
    }
    save(&best, out_path(input, Some("Compressed"), &out.ext_for(&ext)))
}

/// One encode at `quality`. PNG instead tries lossless, then an exact palette when the image
/// has 256 colours or fewer, or a dithered one when `strong`, and keeps the smallest.
fn attempt(img: &Img, out: Out, quality: u8, strong: bool, meta: Option<&wic::Carry>, ctx: &Ctx) -> OpResult<Vec<u8>> {
    ctx.check()?;
    if out != Out::Png {
        return encode(img, out, quality, meta, Some(ctx));
    }
    let mut best = png_raw(img, meta)?;
    let few = img.colours(256);
    if few.is_some() || (strong && img.alpha_is_binary()) {
        let indexed = png_indexed(img, few)?;
        if indexed.len() < best.len() {
            best = indexed;
        }
    }
    Ok(best)
}

/// The best quality that fits in `target` bytes, shrinking the picture when even the lowest
/// quality is too big. Returns the smallest try when nothing fits.
fn to_size(mut img: Img, out: Out, target: u64, meta: Option<&wic::Carry>, ctx: &Ctx) -> OpResult<Vec<u8>> {
    let mut smallest: Option<Vec<u8>> = None;
    for _ in 0..8 {
        let got = if out.lossy() {
            let low = attempt(&img, out, 5, true, meta, ctx)?;
            if low.len() as u64 <= target {
                // highest quality that still fits, by bisection; `lo` always fits
                let (mut lo, mut hi, mut fit) = (5u8, 95u8, low);
                while lo < hi {
                    let mid = (lo + hi).div_ceil(2);
                    let b = attempt(&img, out, mid, true, meta, ctx)?;
                    if b.len() as u64 <= target {
                        (lo, fit) = (mid, b);
                    } else {
                        hi = mid - 1;
                    }
                }
                return Ok(fit);
            }
            low
        } else {
            let b = attempt(&img, out, 90, true, meta, ctx)?;
            if b.len() as u64 <= target {
                return Ok(b);
            }
            b
        };
        let k = ((target as f64 / got.len() as f64).sqrt() * 0.95).clamp(0.3, 0.95);
        if smallest.as_ref().is_none_or(|s| got.len() < s.len()) {
            smallest = Some(got);
        }
        let (w, h) = ((img.w as f64 * k).round() as u32, (img.h as f64 * k).round() as u32);
        if w.max(h) < 16 {
            break;
        }
        img = wic::resize(&img, w.max(1), h.max(1))?;
    }
    smallest.ok_or_else(|| OpError::Failed("Compression produced nothing.".into()))
}

/// "IMG_3.png: This file looks damaged..." so a bad file in a batch can be found.
fn named(input: &Path, e: OpError) -> OpError {
    let name = input.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    match e {
        OpError::BadInput(m) => OpError::BadInput(format!("{name}: {m}")),
        OpError::Unsupported(m) => OpError::Unsupported(format!("{name}: {m}")),
        e => e,
    }
}

fn create_pdf(inputs: &[PathBuf], ctx: &Ctx) -> OpResult<PathBuf> {
    let mut pages = vec![];
    for (i, input) in inputs.iter().enumerate() {
        ctx.check()?;
        let src = load(input, None, None).map_err(|e| named(input, e))?;
        pages.push(pdf_page(&src, ctx.prefs.jpg_quality)?);
        ctx.progress.set(0.95 * (i + 1) as f32 / inputs.len() as f32);
    }
    save(&write::pdf(&pages), out_path(&inputs[0], None, "pdf"))
}

/// Biggest collage side; beyond this everything is scaled down to fit.
const COLLAGE_MAX: f64 = 16384.0;

/// Cell rectangles (x, y, w, h) for `aspects` in order, plus the canvas size.
fn layout(kind: CollageLayout, aspects: &[f64], width: u32, gap: f64) -> (f64, f64, Vec<[f64; 4]>) {
    let n = aspects.len().max(1) as f64;
    let grid = |w: f64, count: usize, cols: usize, top: f64, aspect: f64, cells: &mut Vec<[f64; 4]>| -> f64 {
        let cols = cols.max(1);
        let cw = ((w - gap * (cols as f64 + 1.0)) / cols as f64).max(1.0);
        let ch = (cw / aspect).max(1.0);
        for i in 0..count {
            let (c, r) = ((i % cols) as f64, (i / cols) as f64);
            cells.push([gap + c * (cw + gap), top + r * (ch + gap), cw, ch]);
        }
        let rows = count.div_ceil(cols) as f64;
        top + rows * (ch + gap)
    };
    let mean_aspect = (aspects.iter().sum::<f64>() / n).clamp(0.5, 2.0);
    let mut cells = vec![];
    match kind {
        CollageLayout::Row => {
            let sum: f64 = aspects.iter().sum();
            let w = if width > 0 { width as f64 } else { (sum * 800.0 + gap * (n + 1.0)).clamp(800.0, 12000.0) };
            let h = ((w - gap * (n + 1.0)) / sum).max(1.0);
            let mut x = gap;
            for a in aspects {
                cells.push([x, gap, a * h, h]);
                x += a * h + gap;
            }
            (w, h + 2.0 * gap, cells)
        }
        CollageLayout::Column => {
            let w = if width > 0 { width as f64 } else { 1200.0 };
            let cw = (w - 2.0 * gap).max(1.0);
            let mut y = gap;
            for a in aspects {
                cells.push([gap, y, cw, cw / a]);
                y += cw / a + gap;
            }
            (w, y, cells)
        }
        CollageLayout::Grid => {
            let cols = (n.sqrt().ceil() as usize).max(1);
            let w = if width > 0 { width as f64 } else { (cols as f64 * 700.0).clamp(700.0, 8000.0) };
            let h = grid(w, aspects.len(), cols, gap, mean_aspect, &mut cells);
            (w, h, cells)
        }
        CollageLayout::Featured => {
            let w = if width > 0 { width as f64 } else { 2400.0 };
            let fw = (w - 2.0 * gap).max(1.0);
            let fh = fw / aspects.first().copied().unwrap_or(1.5).clamp(0.75, 2.5);
            cells.push([gap, gap, fw, fh]);
            let rest = aspects.len().saturating_sub(1);
            let h = if rest == 0 { fh + 2.0 * gap } else { grid(w, rest, rest.min(4), fh + 2.0 * gap, mean_aspect, &mut cells) };
            (w, h, cells)
        }
    }
}

fn collage(inputs: &[PathBuf], p: &tools::Collage, ctx: &Ctx) -> OpResult<PathBuf> {
    let files: &[PathBuf] = if p.order.is_empty() { inputs } else { &p.order };
    let mut aspects = vec![];
    for f in files {
        let (w, h) = dimensions(f).map_err(|e| named(f, e))?;
        aspects.push(w as f64 / h.max(1) as f64);
    }
    let mut width = p.width;
    let mut gap = p.spacing as f64;
    let (mut cw, mut ch, mut cells) = layout(p.layout, &aspects, width, gap);
    for _ in 0..3 {
        let k = COLLAGE_MAX / cw.max(ch);
        if k >= 1.0 {
            break;
        }
        width = (cw * k).floor() as u32;
        gap = (gap * k).floor();
        (cw, ch, cells) = layout(p.layout, &aspects, width, gap);
    }
    let (cw, ch) = ((cw.round() as u32).clamp(1, COLLAGE_MAX as u32), (ch.round() as u32).clamp(1, COLLAGE_MAX as u32));
    let bg = p.background;
    let background = Img::filled(cw, ch, [bg.b, bg.g, bg.r, bg.a])?;
    let mut placed = vec![];
    for (i, (f, c)) in files.iter().zip(&cells).enumerate() {
        ctx.check()?;
        let (x, y) = (c[0].round(), c[1].round());
        let (w, h) = (((c[0] + c[2]).round() - x).max(1.0) as u32, ((c[1] + c[3]).round() - y).max(1.0) as u32);
        // decode just big enough to cover the cell, then crop the middle
        let k = (w as f64 / aspects[i]).max(h as f64);
        let long = (k * aspects[i].max(1.0)).ceil() as u32;
        let src = load(f, Some(long.max(1)), None).map_err(|e| named(f, e))?.img;
        let s = (w as f64 / src.w as f64).max(h as f64 / src.h as f64);
        let (sw, sh) = (((src.w as f64 * s).ceil() as u32).max(w), ((src.h as f64 * s).ceil() as u32).max(h));
        let scaled = wic::resize(&src, sw, sh)?;
        let img = scaled.crop((sw - w) / 2, (sh - h) / 2, w, h)?;
        placed.push(d2d::Cell { img, x: x as f32, y: y as f32 });
        ctx.progress.set(0.8 * (i + 1) as f32 / files.len() as f32);
    }
    let out = d2d::collage(&background, &placed, p.radius as f32)?;
    ctx.check()?;
    let bytes = jpeg(&out, ctx.prefs.jpg_quality, None)?;
    save(&bytes, out_path(&files[0], Some("Collage"), "jpg"))
}

fn metadata(input: &Path, p: &tools::Metadata, ctx: &Ctx) -> OpResult<PathBuf> {
    let ext = stem_ext(input).1;
    let bytes = read(input)?;
    let frame = if ext == "svg" { None } else { Some(wic::open(&bytes).map_err(|e| decode_error(&ext, &e))?) };
    if let Some(f) = &frame
        && !complete(&bytes, &f.container)
    {
        return Err(damaged(&ext));
    }
    if p.strip_all {
        let container = frame.as_ref().map(|f| f.container);
        let lossless = match container {
            Some(c) if c == GUID_ContainerFormatJpeg => meta::strip_jpeg(&bytes, frame.as_ref().map_or(1, |f| f.orientation)),
            Some(c) if c == GUID_ContainerFormatPng => meta::strip_png(&bytes),
            _ => None,
        };
        let (data, out_ext) = match lossless {
            Some(d) => (d, ext.clone()),
            None => {
                let src = load_bytes(bytes, ext.clone(), None, Some(ctx))?;
                let out = Out::same_as(&ext);
                // the colour profile isn't metadata: without it the colours would shift
                let colour = src.frame.as_ref().map(|f| wic::Carry { meta: None, ..f.carry() });
                (encode(&src.img, out, 95, colour.as_ref(), Some(ctx))?, out.ext_for(&ext))
            }
        };
        return save(&data, out_path(input, Some("No Metadata"), &out_ext));
    }
    let mut data = bytes;
    if p.strip_location {
        meta::strip_gps(&mut data);
    }
    ctx.check()?;
    let pending = Pending::new(out_path(input, Some("Edited"), &ext))?;
    std::fs::write(pending.tmp(), &data)?;
    if !p.set.is_empty() {
        meta::set(pending.tmp(), &p.set, &kind_name(&ext))?;
    }
    Ok(pending.commit()?)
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

pub fn read_metadata(input: &Path) -> OpResult<BTreeMap<String, String>> {
    let dims = dimensions(input)?;
    // the shell can't open paths past MAX_PATH, so very long names are read from a short copy
    if input.as_os_str().encode_wide().count() > 250 {
        let work = write::Scratch::new()?;
        let copy = work.path(&format!("x.{}", stem_ext(input).1));
        std::fs::copy(input, &copy)?;
        return Ok(meta::read(&copy, Some(dims)));
    }
    Ok(meta::read(input, Some(dims)))
}

/// Faces, in source pixels, for the redact window.
pub fn detect_faces(input: &Path) -> OpResult<Vec<Rect>> {
    Ok(detect::faces(&load(input, None, None)?.img))
}

/// Words found by OCR, in source pixels, for the redact window.
pub fn detect_text(input: &Path) -> OpResult<Vec<(String, Rect)>> {
    Ok(detect::words(&load(input, None, None)?.img))
}
