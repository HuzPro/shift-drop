//! PDFs through the bundled PDFium (rendering, text, page copies) and lopdf (rewrites that must
//! not leave old objects behind: compress, metadata, redaction).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock, PoisonError};

use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{DynamicImage, ExtendedColorType, GrayImage, ImageEncoder, RgbImage};
use lopdf::content::Content;
use lopdf::{Dictionary, Object, ObjectId, Stream};
use pdfium_render::prelude::*;

use crate::catalog::{Format, ToolId};
use crate::naming::{Pending, PendingDir, converted, folder_for, stem_ext, suffixed};
use crate::ops::{Ctx, OpError, OpResult, Outputs};
use crate::tools::{self, Color, Level, PageRef, Params, Rect, Squeeze};
use crate::{archive, deps};

const DAMAGED: &str = "This file looks damaged or isn't really a PDF.";
const LOCKED: &str = "This PDF is password-protected.";
const MAX_PX: f32 = 10_000.0;

fn bad(s: impl Into<String>) -> OpError {
    OpError::BadInput(s.into())
}

fn failed(e: impl std::fmt::Debug) -> OpError {
    OpError::Failed(format!("PDFium failed: {e:?}"))
}

fn lib() -> OpResult<&'static Pdfium> {
    static LIB: OnceLock<Result<Pdfium, String>> = OnceLock::new();
    LIB.get_or_init(|| {
        let path = deps::pdfium().ok_or("PDF support is missing (pdfium.dll wasn't found).")?;
        match Pdfium::bind_to_library(&path) {
            Ok(b) => Ok(Pdfium::new(b)),
            Err(PdfiumError::PdfiumLibraryBindingsAlreadyInitialized) => Ok(Pdfium::default()),
            Err(e) => Err(format!("PDF support couldn't start: {e:?}")),
        }
    })
    .as_ref()
    .map_err(|e| OpError::Unsupported(e.clone()))
}

/// Runs `f` with the shared PDFium binding, one caller at a time. PDFium crashes when two
/// documents are used from different threads at once (even with pdfium-render's per-call lock),
/// so everything in the app that touches PDFium goes through here.
// ponytail: one lock for all PDF work, so a preview waits behind a long job; per-document
// workers if that ever matters
pub fn with_pdfium<T>(f: impl FnOnce(&Pdfium) -> OpResult<T>) -> OpResult<T> {
    static LOCK: Mutex<()> = Mutex::new(());
    let _held = LOCK.lock().unwrap_or_else(PoisonError::into_inner);
    f(lib()?)
}

fn load_err(e: PdfiumError) -> OpError {
    match e {
        PdfiumError::PdfiumLibraryInternalError(PdfiumInternalError::PasswordError) => bad(LOCKED),
        PdfiumError::IoError(e) => OpError::Io(e),
        _ => bad(DAMAGED),
    }
}

fn open<'a>(lib: &'a Pdfium, input: &Path) -> OpResult<PdfDocument<'a>> {
    if fs::metadata(input)?.len() == 0 {
        return Err(bad(DAMAGED));
    }
    let doc = lib.load_pdf_from_file(input, None).map_err(load_err)?;
    if doc.pages().is_empty() {
        return Err(bad("This PDF has no pages."));
    }
    Ok(doc)
}

fn get_page<'a>(doc: &PdfDocument<'a>, page: u32) -> OpResult<PdfPage<'a>> {
    if page >= doc.pages().len() as u32 {
        return Err(bad(format!("This PDF has no page {}.", page + 1)));
    }
    doc.pages().get(page as PdfPageIndex).map_err(|_| bad(DAMAGED))
}

pub fn convert(input: &Path, to: Format, ctx: &Ctx) -> OpResult<Outputs> {
    with_pdfium(|lib| match to {
        Format::Jpg | Format::Png | Format::Webp => to_images(lib, input, to, ctx),
        Format::Txt | Format::Md => to_text(lib, input, to, ctx),
        _ => Err(OpError::Unsupported(format!("PDF to {} isn't available.", to.label()))),
    })
}

pub fn tool(tool: ToolId, inputs: &[PathBuf], params: &Params, ctx: &Ctx) -> OpResult<Outputs> {
    let first = inputs.first().ok_or_else(|| bad("No files"))?;
    let need_editor = || bad("Open this tool in its window to choose what to change.");
    with_pdfium(|lib| match (tool, params) {
        (ToolId::Compress, Params::Compress(c)) => compress(lib, first, c, ctx),
        (ToolId::Compress, _) => {
            let c = tools::Compress { squeeze: Squeeze::Level { level: ctx.prefs.compress_level }, ..Default::default() };
            compress(lib, first, &c, ctx)
        }
        (ToolId::Split, Params::Split(s)) => split(lib, first, s, ctx),
        (ToolId::Split, _) => split(lib, first, &tools::Split::EachPage, ctx),
        (ToolId::Organize, Params::Organize(o)) => organize(lib, first, &o.pages, ctx),
        (ToolId::Merge, Params::Merge(m)) if !m.order.is_empty() => merge(lib, &m.order, ctx),
        (ToolId::Merge, _) => merge(lib, inputs, ctx),
        (ToolId::Redact, Params::RedactPdf(r)) => redact(lib, first, r, ctx),
        (ToolId::Metadata, Params::Metadata(m)) => metadata(lib, first, m, ctx),
        (ToolId::Organize | ToolId::Redact | ToolId::Metadata, _) => Err(need_editor()),
        _ => Err(OpError::Unsupported(format!("{tool:?} isn't available for PDFs."))),
    })
}

pub fn page_count(input: &Path) -> OpResult<u32> {
    with_pdfium(|lib| Ok(open(lib, input)?.pages().len() as u32))
}

/// Page size in points (1/72 inch), after the page's own rotation.
pub fn page_size(input: &Path, page: u32) -> OpResult<(f64, f64)> {
    with_pdfium(|lib| {
        let doc = open(lib, input)?;
        if page >= doc.pages().len() as u32 {
            return Err(bad(format!("This PDF has no page {}.", page + 1)));
        }
        let r = doc.pages().page_size(page as PdfPageIndex).map_err(|_| bad(DAMAGED))?;
        Ok((r.width().value as f64, r.height().value as f64))
    })
}

/// A PNG of one page in the temp folder, no larger than `max_side`.
pub fn render_page(input: &Path, page: u32, max_side: u32) -> OpResult<PathBuf> {
    let meta = fs::metadata(input)?;
    let mut h = DefaultHasher::new();
    (fs::canonicalize(input)?, meta.len(), meta.modified().ok(), page, max_side).hash(&mut h);
    let key = h.finish();
    let dir = std::env::temp_dir().join("ShiftDrop").join("previews");
    let out = dir.join(format!("{key:016x}.png"));
    if out.is_file() {
        return Ok(out);
    }
    let img = with_pdfium(|lib| {
        let doc = open(lib, input)?;
        let p = get_page(&doc, page)?;
        let long = p.width().value.max(p.height().value).max(1.0);
        render(&p, max_side.max(1) as f32 / long)
    })?;
    fs::create_dir_all(&dir)?;
    let tmp = dir.join(format!("{key:016x}.{}.{:?}.tmp", std::process::id(), std::thread::current().id()));
    let written = write_png(&img, &tmp, CompressionType::Fast).and_then(|_| Ok(fs::rename(&tmp, &out)?));
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
        if out.is_file() {
            return Ok(out);
        }
    }
    written.map(|_| out)
}

/// Every case-insensitive match of `term`: (0-based page, rectangle in points from top-left).
pub fn find_text(input: &Path, term: &str) -> OpResult<Vec<(u32, Rect)>> {
    with_pdfium(|lib| find_in(&open(lib, input)?, term))
}

/// Title, Author, Subject, Keywords, Creator, Producer, Created, Modified (the editable ones)
/// plus Pages, Page size, PDF version and Encrypted.
pub fn read_metadata(input: &Path) -> OpResult<BTreeMap<String, String>> {
    with_pdfium(|lib| {
        let doc = open(lib, input)?;
        // lopdf reads the Info dictionary: pdfium-render asks PDFium for "ModificationDate"
        // instead of "ModDate" and never finds it.
        let info = lopdf::Document::load_metadata(input).ok();
        let get = |f: fn(&lopdf::PdfMetadata) -> &Option<String>| {
            info.as_ref().and_then(|i| f(i).as_deref()).unwrap_or_default().trim().to_string()
        };
        let mut m = BTreeMap::new();
        m.insert("Title".to_string(), get(|i| &i.title));
        m.insert("Author".to_string(), get(|i| &i.author));
        m.insert("Subject".to_string(), get(|i| &i.subject));
        m.insert("Keywords".to_string(), get(|i| &i.keywords));
        m.insert("Creator".to_string(), get(|i| &i.creator));
        m.insert("Producer".to_string(), get(|i| &i.producer));
        m.insert("Created".to_string(), show_date(&get(|i| &i.creation_date)));
        m.insert("Modified".to_string(), show_date(&get(|i| &i.modification_date)));
        let pages = doc.pages();
        m.insert("Pages".into(), pages.len().to_string());
        if let Ok(sizes) = pages.page_sizes() {
            let (w, h) = (sizes[0].width().value, sizes[0].height().value);
            let mixed = sizes.iter().any(|s| (s.width().value - w).abs() > 1.0 || (s.height().value - h).abs() > 1.0);
            m.insert("Page size".into(), paper(w, h) + if mixed { ", mixed sizes" } else { "" });
        }
        m.insert("PDF version".into(), header_version(input).unwrap_or_default());
        let locked = !matches!(doc.permissions().security_handler_revision(), Ok(PdfSecurityHandlerRevision::Unprotected));
        m.insert("Encrypted".into(), if locked { "Yes" } else { "No" }.into());
        Ok(m)
    })
}

fn info_key(name: &str) -> Option<&'static str> {
    Some(match name {
        "Title" => "Title",
        "Author" => "Author",
        "Subject" => "Subject",
        "Keywords" => "Keywords",
        "Creator" => "Creator",
        "Producer" => "Producer",
        "Created" => "CreationDate",
        "Modified" => "ModDate",
        _ => return None,
    })
}

fn paper(w: f32, h: f32) -> String {
    const NAMED: [(&str, f32, f32); 5] =
        [("A3", 842.0, 1191.0), ("A4", 595.0, 842.0), ("A5", 420.0, 595.0), ("Letter", 612.0, 792.0), ("Legal", 612.0, 1008.0)];
    let (s, l) = (w.min(h), w.max(h));
    let name = NAMED.iter().find(|(_, a, b)| (s - a).abs() < 2.0 && (l - b).abs() < 2.0).map(|n| n.0);
    let base = format!("{} × {} pt", w.round(), h.round());
    match name {
        Some(n) => format!("{base} ({n})"),
        None => base,
    }
}

fn header_version(input: &Path) -> Option<String> {
    let mut head = vec![0u8; 1024];
    let n = std::io::Read::read(&mut File::open(input).ok()?, &mut head).ok()?;
    let at = head[..n].windows(5).position(|w| w == b"%PDF-")? + 5;
    let v: String = head[at..n].iter().take_while(|b| b.is_ascii_digit() || **b == b'.').map(|&b| b as char).collect();
    (!v.is_empty()).then_some(v)
}

/// `D:20240531143000+02'00'` -> `2024-05-31 14:30:00 +02:00`. Anything else is shown as-is.
fn show_date(raw: &str) -> String {
    let s = raw.strip_prefix("D:").unwrap_or(raw);
    let digits: String = s.chars().take_while(char::is_ascii_digit).collect();
    if digits.len() < 4 {
        return raw.to_string();
    }
    let part = |i: usize, default: &str| digits.get(i..i + 2).unwrap_or(default).to_string();
    let mut out = format!("{}-{}-{} {}:{}:{}", &digits[..4], part(4, "01"), part(6, "01"), part(8, "00"), part(10, "00"), part(12, "00"));
    let tz: String = s[digits.len()..].chars().filter(|c| !matches!(c, '\'')).collect();
    match tz.chars().next() {
        Some('Z') => out.push_str(" UTC"),
        Some(sign @ ('+' | '-')) if tz.len() >= 3 => {
            let rest = &tz[1..];
            out.push_str(&format!(" {sign}{}:{}", &rest[..2], rest.get(2..4).unwrap_or("00")));
        }
        _ => {}
    }
    out
}

/// The editor's `2024-05-31 14:30[:00][ +02:00| UTC]` (or a raw `D:` date) back to PDF form.
fn pdf_date(shown: &str) -> Option<String> {
    let s = shown.trim();
    if s.starts_with("D:") {
        return Some(s.to_string());
    }
    let (main, tz) = match s.find(['+', 'Z', 'U']).or_else(|| s.get(10..).and_then(|t| t.find('-').map(|i| i + 10))) {
        Some(i) => (&s[..i], s[i..].trim()),
        None => (s, ""),
    };
    let digits: String = main.chars().filter(char::is_ascii_digit).collect();
    if !matches!(digits.len(), 8 | 12 | 14) {
        return None;
    }
    let digits = format!("{digits:0<14}");
    let (mo, d, hh, mi, ss) = (&digits[4..6], &digits[6..8], &digits[8..10], &digits[10..12], &digits[12..14]);
    let ok = |v: &str, lo: u32, hi: u32| v.parse::<u32>().is_ok_and(|n| (lo..=hi).contains(&n));
    if !(ok(mo, 1, 12) && ok(d, 1, 31) && ok(hh, 0, 23) && ok(mi, 0, 59) && ok(ss, 0, 59)) {
        return None;
    }
    let tz = match tz {
        "" => String::new(),
        "Z" | "UTC" => "Z".into(),
        t => {
            let sign = t.chars().next().filter(|c| matches!(c, '+' | '-'))?;
            let n: String = t.chars().filter(char::is_ascii_digit).collect();
            if n.len() != 4 {
                return None;
            }
            format!("{sign}{}'{}'", &n[..2], &n[2..])
        }
    };
    Some(format!("D:{digits}{tz}"))
}

/// Maps PDF user space (bottom-left origin, unrotated) to the page as shown (top-left, rotated).
struct View {
    l: f64,
    b: f64,
    r: f64,
    t: f64,
    rot: u8,
}

impl View {
    fn of(page: &PdfPage) -> View {
        let bb = page.boundaries().bounding().map(|b| b.bounds).unwrap_or_else(|_| page.page_size());
        let rot = match page.rotation() {
            Ok(PdfPageRenderRotation::Degrees90) => 1,
            Ok(PdfPageRenderRotation::Degrees180) => 2,
            Ok(PdfPageRenderRotation::Degrees270) => 3,
            _ => 0,
        };
        let v = |p: PdfPoints| p.value as f64;
        View { l: v(bb.left()), b: v(bb.bottom()), r: v(bb.right()), t: v(bb.top()), rot }
    }

    fn point(&self, x: f64, y: f64) -> (f64, f64) {
        match self.rot {
            1 => (y - self.b, x - self.l),
            2 => (self.r - x, y - self.b),
            3 => (self.t - y, self.r - x),
            _ => (x - self.l, self.t - y),
        }
    }

    fn rect(&self, r: PdfRect) -> Rect {
        let (x0, y0) = self.point(r.left().value as f64, r.bottom().value as f64);
        let (x1, y1) = self.point(r.right().value as f64, r.top().value as f64);
        Rect { x: x0.min(x1), y: y0.min(y1), w: (x1 - x0).abs(), h: (y1 - y0).abs() }
    }
}

fn union(a: Option<Rect>, b: Rect) -> Rect {
    match a {
        None => b,
        Some(a) => {
            let (x, y) = (a.x.min(b.x), a.y.min(b.y));
            Rect { x, y, w: (a.x + a.w).max(b.x + b.w) - x, h: (a.y + a.h).max(b.y + b.h) - y }
        }
    }
}

fn find_in(doc: &PdfDocument, term: &str) -> OpResult<Vec<(u32, Rect)>> {
    let term = term.trim();
    if term.is_empty() {
        return Ok(vec![]);
    }
    let mut out = vec![];
    for (i, page) in doc.pages().iter().enumerate() {
        let view = View::of(&page);
        let text = page.text().map_err(failed)?;
        let search = text.search(term, &PdfSearchOptions::new()).map_err(failed)?;
        while let Some(segments) = search.find_next() {
            let hit = segments.iter().fold(None, |acc, s| Some(union(acc, view.rect(s.bounds()))));
            if let Some(r) = hit {
                out.push((i as u32, r));
            }
        }
    }
    Ok(out)
}

fn render(page: &PdfPage, scale: f32) -> OpResult<RgbImage> {
    let bmp = page.render_with_config(&PdfRenderConfig::new().scale_page_by_factor(scale)).map_err(failed)?;
    Ok(bmp.as_image().map_err(failed)?.into_rgb8())
}

fn dpi_scale(page: &PdfPage, dpi: f32) -> f32 {
    let long = page.width().value.max(page.height().value).max(1.0);
    (dpi / 72.0).min(MAX_PX / long)
}

fn write_png(img: &RgbImage, path: &Path, level: CompressionType) -> OpResult<()> {
    let mut f = BufWriter::new(File::create(path)?);
    PngEncoder::new_with_quality(&mut f, level, FilterType::Adaptive)
        .write_image(img.as_raw(), img.width(), img.height(), ExtendedColorType::Rgb8)
        .map_err(|e| OpError::Failed(format!("Couldn't write the PNG: {e}")))?;
    Ok(f.flush()?)
}

fn jpeg_bytes(img: &DynamicImage, quality: u8) -> OpResult<Vec<u8>> {
    let mut buf = vec![];
    JpegEncoder::new_with_quality(&mut buf, quality.clamp(1, 100))
        .encode_image(img)
        .map_err(|e| OpError::Failed(format!("Couldn't write the JPG: {e}")))?;
    Ok(buf)
}

fn write_image(img: RgbImage, to: Format, path: &Path, ctx: &Ctx) -> OpResult<()> {
    match to {
        Format::Png => write_png(&img, path, CompressionType::Default),
        Format::Webp => {
            let ffmpeg = deps::ffmpeg().ok_or_else(|| OpError::Unsupported("Saving WEBP needs ffmpeg, which wasn't found.".into()))?;
            let png = path.with_extension("png");
            let done = write_png(&img, &png, CompressionType::Fast).and_then(|_| {
                let mut cmd = Command::new(ffmpeg);
                cmd.args(["-nostdin", "-hide_banner", "-loglevel", "error", "-y", "-i"]).arg(&png);
                cmd.args(["-frames:v", "1", "-c:v", "libwebp", "-quality", &ctx.prefs.webp_quality.to_string(), "-f", "webp"]);
                let ran = archive::run_hidden(cmd.arg(path), ctx, 0)?;
                match ran.ok {
                    true => Ok(()),
                    false => Err(OpError::Failed(format!("ffmpeg couldn't write the WEBP: {}", ran.stderr.lines().last().unwrap_or("")))),
                }
            });
            let _ = fs::remove_file(&png);
            done
        }
        _ => Ok(fs::write(path, jpeg_bytes(&DynamicImage::ImageRgb8(img), ctx.prefs.jpg_quality)?)?),
    }
}

fn to_images(lib: &Pdfium, input: &Path, to: Format, ctx: &Ctx) -> OpResult<Outputs> {
    let doc = open(lib, input)?;
    let n = doc.pages().len() as usize;
    let dpi = ctx.prefs.pdf_dpi.clamp(36, 1200) as f32;
    if n == 1 {
        let page = get_page(&doc, 0)?;
        let img = render(&page, dpi_scale(&page, dpi))?;
        let out = Pending::new(ctx.dest(converted(input, to.ext())))?;
        write_image(img, to, out.tmp(), ctx)?;
        ctx.check()?;
        return Ok(vec![out.commit()?]);
    }
    let stem = stem_ext(input).0;
    let digits = n.to_string().len().max(2);
    let dir = PendingDir::claim(&ctx.dest(folder_for(input, "Pages")))?;
    for (i, page) in doc.pages().iter().enumerate() {
        ctx.check()?;
        let img = render(&page, dpi_scale(&page, dpi))?;
        write_image(img, to, &dir.path().join(format!("{stem} {:0digits$}.{}", i + 1, to.ext())), ctx)?;
        ctx.progress.set((i + 1) as f32 / n as f32);
    }
    ctx.check()?;
    Ok(vec![dir.keep()])
}

fn page_text(page: &PdfPage) -> OpResult<String> {
    let bb = page.boundaries().bounding().map(|b| b.bounds).unwrap_or_else(|_| page.page_size());
    let raw = page.text().map_err(failed)?.inside_rect(bb);
    let text = raw.replace("\r\n", "\n").replace('\r', "\n").replace('\u{a0}', " ");
    Ok(text.chars().filter(|c| !c.is_control() || matches!(c, '\n' | '\t')).collect())
}

fn to_text(lib: &Pdfium, input: &Path, to: Format, ctx: &Ctx) -> OpResult<Outputs> {
    let doc = open(lib, input)?;
    let n = doc.pages().len() as usize;
    let mut pages = Vec::with_capacity(n);
    for (i, page) in doc.pages().iter().enumerate() {
        ctx.check()?;
        pages.push(page_text(&page)?.trim_end().to_string());
        ctx.progress.set((i + 1) as f32 / n as f32);
    }
    if pages.iter().all(|p| p.trim().is_empty()) {
        return Err(bad("This PDF has no text layer."));
    }
    let body = if to == Format::Md { markdown(&pages) } else { pages.join("\n\u{c}\n").replace('\n', "\r\n") + "\r\n" };
    let out = Pending::new(ctx.dest(converted(input, to.ext())))?;
    fs::write(out.tmp(), body)?;
    Ok(vec![out.commit()?])
}

/// Lines become paragraphs (a blank or noticeably short line ends one), bullets become list
/// items, pages are separated by `---`.
fn markdown(pages: &[String]) -> String {
    let mut out = String::new();
    for (i, page) in pages.iter().enumerate() {
        if i > 0 {
            out.push_str("---\n\n");
        }
        let longest = page.lines().map(|l| l.trim().chars().count()).max().unwrap_or(0);
        let mut para = String::new();
        let flush = |para: &mut String, out: &mut String| {
            if !para.is_empty() {
                out.push_str(para);
                out.push_str("\n\n");
                para.clear();
            }
        };
        for line in page.lines() {
            let t = line.trim();
            if t.is_empty() {
                flush(&mut para, &mut out);
                continue;
            }
            if let Some(item) = t.strip_prefix(['•', '●', '▪', '◦', '‣', '·']) {
                flush(&mut para, &mut out);
                para.push_str("- ");
                para.push_str(item.trim_start());
            } else if !para.is_empty() {
                para.push(' ');
                para.push_str(t);
            } else if let Some((n, rest)) = t.split_once(". ").filter(|(n, _)| n.parse::<u32>().is_ok()) {
                para.push_str(&format!("{n}\\. {rest}"));
            } else {
                if t.starts_with(['#', '>', '-', '*', '+', '|']) {
                    para.push('\\');
                }
                para.push_str(t);
            }
            if t.chars().count() * 10 < longest * 7 {
                flush(&mut para, &mut out);
            }
        }
        flush(&mut para, &mut out);
    }
    out.trim_end().to_string() + "\n"
}

fn split(lib: &Pdfium, input: &Path, how: &tools::Split, ctx: &Ctx) -> OpResult<Outputs> {
    let doc = open(lib, input)?;
    let n = doc.pages().len() as u32;
    let mut starts: Vec<u32> = match how {
        tools::Split::EachPage => (0..n).collect(),
        tools::Split::At { points } => {
            let mut s: Vec<u32> = points.iter().filter(|p| p.is_finite()).map(|p| p.round() as i64).filter(|p| (2..=n as i64).contains(p)).map(|p| p as u32 - 1).collect();
            s.push(0);
            s
        }
        tools::Split::Equal { parts } => {
            let k = (*parts).clamp(1, n);
            let (base, extra) = (n / k, n % k);
            (0..k).map(|i| i * base + i.min(extra)).collect()
        }
    };
    starts.sort_unstable();
    starts.dedup();
    if starts.len() < 2 {
        return Err(bad(if n == 1 { "This PDF has only one page." } else { "Pick where to split the PDF." }));
    }
    let stem = stem_ext(input).0;
    let digits = starts.len().to_string().len().max(2);
    let dir = PendingDir::claim(&ctx.dest(folder_for(input, "Pages")))?;
    for (i, &from) in starts.iter().enumerate() {
        ctx.check()?;
        let to = starts.get(i + 1).copied().unwrap_or(n) - 1;
        let mut part = lib.create_new_pdf().map_err(failed)?;
        part.pages_mut().copy_page_range_from_document(&doc, from as PdfPageIndex..=to as PdfPageIndex, 0).map_err(failed)?;
        part.save_to_file(&dir.path().join(format!("{stem} {:0digits$}.pdf", i + 1))).map_err(failed)?;
        ctx.progress.set((i + 1) as f32 / starts.len() as f32);
    }
    Ok(vec![dir.keep()])
}

fn rotation(quarter_turns: u16) -> PdfPageRenderRotation {
    match quarter_turns % 4 {
        1 => PdfPageRenderRotation::Degrees90,
        2 => PdfPageRenderRotation::Degrees180,
        3 => PdfPageRenderRotation::Degrees270,
        _ => PdfPageRenderRotation::None,
    }
}

fn quarter_turns(r: Result<PdfPageRenderRotation, PdfiumError>) -> u16 {
    match r {
        Ok(PdfPageRenderRotation::Degrees90) => 1,
        Ok(PdfPageRenderRotation::Degrees180) => 2,
        Ok(PdfPageRenderRotation::Degrees270) => 3,
        _ => 0,
    }
}

fn organize(lib: &Pdfium, input: &Path, pages: &[PageRef], ctx: &Ctx) -> OpResult<Outputs> {
    let doc = open(lib, input)?;
    let n = doc.pages().len() as u32;
    if pages.is_empty() {
        return Err(bad("Keep at least one page."));
    }
    if let Some(p) = pages.iter().find(|p| p.page >= n) {
        return Err(bad(format!("This PDF has no page {}.", p.page + 1)));
    }
    if pages.iter().any(|p| p.rotate % 90 != 0) {
        return Err(bad("Pages can only be turned in steps of 90 degrees."));
    }
    let list: Vec<String> = pages.iter().map(|p| (p.page + 1).to_string()).collect();
    let mut out = lib.create_new_pdf().map_err(failed)?;
    out.pages_mut().copy_pages_from_document(&doc, &list.join(","), 0).map_err(failed)?;
    if out.pages().len() as usize != pages.len() {
        return Err(OpError::Failed("PDFium didn't copy every page.".into()));
    }
    for (i, p) in pages.iter().enumerate() {
        ctx.check()?;
        if p.rotate % 360 != 0 {
            let mut page = out.pages().get(i as PdfPageIndex).map_err(failed)?;
            let turns = quarter_turns(page.rotation()) + p.rotate / 90;
            page.set_rotation(rotation(turns));
        }
    }
    let pending = Pending::new(ctx.dest(suffixed(input, "Organized", "pdf")))?;
    out.save_to_file(pending.tmp()).map_err(failed)?;
    Ok(vec![pending.commit()?])
}

fn merge(lib: &Pdfium, files: &[PathBuf], ctx: &Ctx) -> OpResult<Outputs> {
    if files.len() < 2 {
        return Err(bad("Pick at least two PDFs to merge."));
    }
    let mut out = lib.create_new_pdf().map_err(failed)?;
    for (i, f) in files.iter().enumerate() {
        ctx.check()?;
        let name = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let src = open(lib, f).map_err(|e| match e {
            OpError::BadInput(m) => bad(format!("{name}: {m}")),
            e => e,
        })?;
        out.pages_mut().append(&src).map_err(failed)?;
        ctx.progress.set((i + 1) as f32 / (files.len() + 1) as f32);
    }
    let pending = Pending::new(ctx.dest(suffixed(&files[0], "Merged", "pdf")))?;
    out.save_to_file(pending.tmp()).map_err(failed)?;
    Ok(vec![pending.commit()?])
}

/// lopdf's view of the same document. Files lopdf can't read (or reads differently from
/// PDFium) are first rewritten by PDFium, which repairs broken cross-reference tables.
fn structure(doc: &PdfDocument, bytes: &[u8]) -> OpResult<lopdf::Document> {
    let n = doc.pages().len() as usize;
    if let Ok(d) = lopdf::Document::load_mem(bytes)
        && d.get_pages().len() == n
    {
        return Ok(d);
    }
    let fixed = doc.save_to_bytes().map_err(|_| bad(DAMAGED))?;
    lopdf::Document::load_mem(&fixed).ok().filter(|d| d.get_pages().len() == n).ok_or_else(|| bad(DAMAGED))
}

/// Writes a rewritten PDF to `want`, refusing to keep it unless PDFium opens it with `pages` pages.
fn commit_checked(lib: &Pdfium, bytes: &[u8], pages: usize, want: PathBuf) -> OpResult<PathBuf> {
    let pending = Pending::new(want)?;
    fs::write(pending.tmp(), bytes)?;
    let ok = lib.load_pdf_from_file(pending.tmp(), None).is_ok_and(|d| d.pages().len() as usize == pages);
    if !ok {
        return Err(OpError::Failed("The new PDF came out damaged, so nothing was saved.".into()));
    }
    Ok(pending.commit()?)
}

fn save_checked(lib: &Pdfium, mut doc: lopdf::Document, want: PathBuf) -> OpResult<PathBuf> {
    let mut buf = vec![];
    doc.save_to(&mut buf)?;
    commit_checked(lib, &buf, doc.get_pages().len(), want)
}

fn metadata(lib: &Pdfium, input: &Path, m: &tools::Metadata, ctx: &Ctx) -> OpResult<Outputs> {
    let pdoc = open(lib, input)?;
    let mut doc = structure(&pdoc, &fs::read(input)?)?;
    drop(pdoc);
    ctx.check()?;
    let suffix = if m.strip_all {
        doc.trailer.remove(b"Info");
        for obj in doc.objects.values_mut() {
            match obj {
                Object::Dictionary(d) => drop(d.remove(b"Metadata")),
                Object::Stream(s) => drop(s.dict.remove(b"Metadata")),
                _ => {}
            }
        }
        "No Metadata"
    } else {
        if m.set.is_empty() {
            return Err(bad("There's nothing to change."));
        }
        let mut edits = vec![];
        for (name, value) in &m.set {
            let key = info_key(name).ok_or_else(|| bad(format!("{name} can't be changed in a PDF.")))?;
            let value = value.trim();
            let obj = match key {
                _ if value.is_empty() => None,
                "CreationDate" | "ModDate" => Some(Object::string_literal(
                    pdf_date(value).ok_or_else(|| bad(format!("“{value}” isn't a date like 2024-05-31 14:30.")))?,
                )),
                _ => Some(lopdf::text_string(value)),
            };
            edits.push((key, obj));
        }
        let info = match doc.trailer.get(b"Info") {
            Ok(Object::Reference(id)) if doc.get_dictionary(*id).is_ok() => *id,
            Ok(Object::Dictionary(d)) => {
                let d = d.clone();
                doc.add_object(d)
            }
            _ => doc.add_object(Dictionary::new()),
        };
        doc.trailer.set("Info", info);
        let dict = doc.get_dictionary_mut(info).map_err(|_| bad(DAMAGED))?;
        for (key, obj) in edits {
            match obj {
                Some(o) => dict.set(key, o),
                None => drop(dict.remove(key.as_bytes())),
            }
        }
        // Readers prefer XMP over the Info dictionary, so a stale copy would hide the edit.
        if let Ok(cat) = doc.catalog_mut() {
            cat.remove(b"Metadata");
        }
        "Edited"
    };
    doc.prune_objects();
    Ok(vec![save_checked(lib, doc, ctx.dest(suffixed(input, suffix, "pdf")))?])
}

const LADDER: [(f64, u8); 4] = [(200.0, 85), (150.0, 70), (100.0, 50), (72.0, 40)];

fn compress(lib: &Pdfium, input: &Path, c: &tools::Compress, ctx: &Ctx) -> OpResult<Outputs> {
    let bytes = fs::read(input)?;
    let pdoc = open(lib, input)?;
    let base = structure(&pdoc, &bytes)?;
    drop(pdoc);
    let size = bytes.len() as u64;
    let level = |l: Level| LADDER[match l {
        Level::Light => 0,
        Level::Medium => 1,
        Level::Strong => 2,
    }];
    let (tries, target): (Vec<(f64, u8)>, Option<u64>) = match c.squeeze {
        Squeeze::Level { level: l } => (vec![level(l)], None),
        Squeeze::Quality { quality } => (vec![(150.0, quality)], None),
        Squeeze::Percent { percent } => (LADDER.to_vec(), Some(size * percent.clamp(1, 100) as u64 / 100)),
        Squeeze::TargetKb { kb } => (LADDER.to_vec(), Some(kb.max(1) * 1024)),
    };
    let mut best = vec![];
    for (i, &(dpi, quality)) in tries.iter().enumerate() {
        let span = (i as f32 / tries.len() as f32, (i + 1) as f32 / tries.len() as f32);
        best = squeeze(base.clone(), dpi, quality, c.max_side, span, ctx)?;
        if target.is_none_or(|t| best.len() as u64 <= t) {
            break;
        }
    }
    if best.len() as f64 > size as f64 * 0.98 {
        return Err(bad("This PDF is already as small as it gets."));
    }
    Ok(vec![commit_checked(lib, &best, base.get_pages().len(), ctx.dest(suffixed(input, "Compressed", "pdf")))?])
}

type Matrix = [f64; 6];
const IDENTITY: Matrix = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

fn mul(m: Matrix, n: Matrix) -> Matrix {
    [
        m[0] * n[0] + m[1] * n[2],
        m[0] * n[1] + m[1] * n[3],
        m[2] * n[0] + m[3] * n[2],
        m[2] * n[1] + m[3] * n[3],
        m[4] * n[0] + m[5] * n[2] + n[4],
        m[4] * n[1] + m[5] * n[3] + n[5],
    ]
}

fn matrix(ops: &[Object]) -> Option<Matrix> {
    let v: Vec<f64> = ops.iter().filter_map(|o| o.as_float().ok()).map(f64::from).collect();
    <[f64; 6]>::try_from(v).ok()
}

fn deref<'a>(doc: &'a lopdf::Document, o: &'a Object) -> Option<&'a Object> {
    doc.dereference(o).ok().map(|(_, o)| o)
}

fn find_xobject(doc: &lopdf::Document, res: &[&Dictionary], name: &[u8]) -> Option<ObjectId> {
    res.iter().find_map(|r| deref(doc, r.get(b"XObject").ok()?)?.as_dict().ok()?.get(name).ok()?.as_reference().ok())
}

/// Largest size, in points, each image XObject is drawn at, following forms and `cm`.
fn drawn_sizes(doc: &lopdf::Document) -> HashMap<ObjectId, (f64, f64)> {
    fn walk(doc: &lopdf::Document, content: &[u8], res: &[&Dictionary], base: Matrix, depth: u8, out: &mut HashMap<ObjectId, (f64, f64)>) {
        let Ok(content) = Content::decode(content) else { return };
        let (mut ctm, mut stack) = (base, vec![]);
        for op in &content.operations {
            match op.operator.as_str() {
                "q" => stack.push(ctm),
                "Q" => ctm = stack.pop().unwrap_or(base),
                "cm" => ctm = matrix(&op.operands).map_or(ctm, |m| mul(m, ctm)),
                "Do" => {
                    let Some(id) = op.operands.first().and_then(|o| o.as_name().ok()).and_then(|n| find_xobject(doc, res, n)) else { continue };
                    let Ok(Object::Stream(s)) = doc.get_object(id) else { continue };
                    match s.dict.get(b"Subtype").and_then(Object::as_name) {
                        Ok(b"Image") => {
                            let e = out.entry(id).or_insert((0.0, 0.0));
                            e.0 = e.0.max(ctm[0].hypot(ctm[1]));
                            e.1 = e.1.max(ctm[2].hypot(ctm[3]));
                        }
                        Ok(b"Form") if depth < 8 => {
                            let m = s.dict.get(b"Matrix").ok().and_then(|o| matrix(o.as_array().ok()?)).unwrap_or(IDENTITY);
                            let inner = s.get_plain_content().unwrap_or_default();
                            let own = s.dict.get(b"Resources").ok().and_then(|o| deref(doc, o)?.as_dict().ok());
                            let res: Vec<&Dictionary> = own.map_or_else(|| res.to_vec(), |d| vec![d]);
                            walk(doc, &inner, &res, mul(m, ctm), depth + 1, out);
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
        }
    }
    let mut out = HashMap::new();
    for page in doc.page_iter() {
        let Ok((own, ids)) = doc.get_page_resources(page) else { continue };
        let res: Vec<&Dictionary> = own.into_iter().chain(ids.iter().filter_map(|id| doc.get_dictionary(*id).ok())).collect();
        walk(doc, &doc.get_page_content(page), &res, IDENTITY, 0, &mut out);
    }
    out
}

fn components(doc: &lopdf::Document, cs: &Object) -> Option<u8> {
    match deref(doc, cs)? {
        Object::Name(n) => match n.as_slice() {
            b"DeviceGray" | b"CalGray" => Some(1),
            b"DeviceRGB" | b"CalRGB" => Some(3),
            _ => None,
        },
        Object::Array(a) => match a.first()?.as_name().ok()? {
            b"CalGray" => Some(1),
            b"CalRGB" => Some(3),
            b"ICCBased" => match deref(doc, a.get(1)?)?.as_stream().ok()?.dict.get(b"N").ok()?.as_i64().ok()? {
                1 => Some(1),
                3 => Some(3),
                _ => None,
            },
            _ => None,
        },
        _ => None,
    }
}

/// A smaller JPEG for one image XObject, or None to keep it as it is.
fn shrink(doc: &lopdf::Document, s: &Stream, drawn: Option<(f64, f64)>, dpi: f64, quality: u8, max_side: Option<u32>) -> Option<(Vec<u8>, u32, u32)> {
    let d = &s.dict;
    let int = |k: &[u8]| d.get(k).ok().and_then(|o| o.as_i64().ok());
    if d.get(b"ImageMask").and_then(Object::as_bool).unwrap_or(false) || int(b"BitsPerComponent") != Some(8) {
        return None;
    }
    if matches!(d.get(b"Mask"), Ok(Object::Array(_))) {
        return None;
    }
    let comps = components(doc, d.get(b"ColorSpace").ok()?)?;
    let (w, h) = (u32::try_from(int(b"Width")?).ok()?, u32::try_from(int(b"Height")?).ok()?);
    if w < 64 || h < 64 || s.content.len() < 4096 {
        return None;
    }
    let filters = s.filters().unwrap_or_default();
    let img = if filters == [b"DCTDecode".as_slice()] {
        image::load_from_memory_with_format(&s.content, image::ImageFormat::Jpeg).ok()?
    } else if filters.iter().all(|f| matches!(*f, b"FlateDecode" | b"LZWDecode" | b"RunLengthDecode" | b"ASCII85Decode" | b"ASCIIHexDecode")) {
        let need = w as usize * h as usize * comps as usize;
        let mut raw = s.get_plain_content_with_limit(need + (1 << 20)).ok()?;
        if raw.len() < need {
            return None;
        }
        raw.truncate(need);
        if comps == 1 { DynamicImage::ImageLuma8(GrayImage::from_raw(w, h, raw)?) } else { DynamicImage::ImageRgb8(RgbImage::from_raw(w, h, raw)?) }
    } else {
        return None;
    };
    if (img.width(), img.height()) != (w, h) {
        return None;
    }
    let mut scale = drawn.map_or(1.0, |(dw, dh)| (dw / 72.0 * dpi / w as f64).max(dh / 72.0 * dpi / h as f64).min(1.0));
    if let Some(m) = max_side {
        scale = scale.min(m.max(1) as f64 / w.max(h) as f64);
    }
    let img = if scale < 0.9 {
        let (nw, nh) = (((w as f64 * scale).round() as u32).max(1), ((h as f64 * scale).round() as u32).max(1));
        img.resize_exact(nw, nh, image::imageops::FilterType::Triangle)
    } else {
        img
    };
    let img = if comps == 1 { DynamicImage::ImageLuma8(img.to_luma8()) } else { DynamicImage::ImageRgb8(img.to_rgb8()) };
    let jpeg = jpeg_bytes(&img, quality).ok()?;
    (jpeg.len() * 10 < s.content.len() * 9).then(|| (jpeg, img.width(), img.height()))
}

fn squeeze(mut doc: lopdf::Document, dpi: f64, quality: u8, max_side: Option<u32>, span: (f32, f32), ctx: &Ctx) -> OpResult<Vec<u8>> {
    let drawn = drawn_sizes(&doc);
    let mut masks = HashSet::new();
    let mut images = vec![];
    for (id, obj) in &doc.objects {
        if let Object::Stream(s) = obj
            && s.dict.get(b"Subtype").and_then(Object::as_name).is_ok_and(|n| n == b"Image")
        {
            images.push(*id);
            for k in [b"SMask".as_slice(), b"Mask"] {
                if let Ok(r) = s.dict.get(k).and_then(Object::as_reference) {
                    masks.insert(r);
                }
            }
        }
    }
    images.retain(|id| !masks.contains(id));
    for (i, id) in images.iter().enumerate() {
        ctx.check()?;
        let Ok(Object::Stream(s)) = doc.get_object(*id) else { continue };
        if let Some((jpeg, w, h)) = shrink(&doc, s, drawn.get(id).copied(), dpi, quality, max_side)
            && let Ok(Object::Stream(s)) = doc.get_object_mut(*id)
        {
            s.dict.set("Filter", "DCTDecode");
            s.dict.remove(b"DecodeParms");
            s.dict.set("Width", w as i64);
            s.dict.set("Height", h as i64);
            s.set_content(jpeg);
        }
        ctx.progress.set(span.0 + (span.1 - span.0) * 0.9 * (i + 1) as f32 / images.len() as f32);
    }
    doc.prune_objects();
    doc.compress();
    doc.renumber_objects();
    let mut buf = vec![];
    doc.save_modern(&mut buf)?;
    ctx.progress.set(span.1);
    Ok(buf)
}

/// Every page with something to hide is replaced by a picture of itself with the boxes painted
/// in, so nothing underneath survives; the other pages are left untouched.
fn redact(lib: &Pdfium, input: &Path, r: &tools::RedactPdf, ctx: &Ctx) -> OpResult<Outputs> {
    let bytes = fs::read(input)?;
    let pdoc = open(lib, input)?;
    let n = pdoc.pages().len() as u32;
    let mut boxes: BTreeMap<u32, Vec<Rect>> = BTreeMap::new();
    for (p, rect) in &r.areas {
        if *p >= n {
            return Err(bad(format!("This PDF has no page {}.", p + 1)));
        }
        if rect.w > 0.0 && rect.h > 0.0 {
            boxes.entry(*p).or_default().push(*rect);
        }
    }
    let terms: HashSet<String> = r.terms.iter().map(|t| t.trim().to_lowercase()).filter(|t| !t.is_empty()).collect();
    for term in &terms {
        for (p, hit) in find_in(&pdoc, term)? {
            let pad = 1.0;
            boxes.entry(p).or_default().push(Rect { x: hit.x - pad, y: hit.y - pad, w: hit.w + 2.0 * pad, h: hit.h + 2.0 * pad });
        }
    }
    if boxes.is_empty() {
        return Err(bad(if terms.is_empty() { "Mark at least one area to redact." } else { "None of those words appear in this PDF." }));
    }
    let dpi = ctx.prefs.pdf_dpi.clamp(200, 300) as f32;
    let mut pictures = vec![];
    for (i, (p, rects)) in boxes.iter().enumerate() {
        ctx.check()?;
        let page = get_page(&pdoc, *p)?;
        let scale = dpi_scale(&page, dpi);
        let (w, h) = (page.width().value, page.height().value);
        let mut img = render(&page, scale)?;
        paint(&mut img, rects, scale as f64, r.color);
        pictures.push((*p, w, h, page_picture(img)?));
        ctx.progress.set(0.8 * (i + 1) as f32 / boxes.len() as f32);
    }
    let mut doc = structure(&pdoc, &bytes)?;
    drop(pdoc);
    let page_ids = doc.get_pages();
    let mut gone_annots = HashSet::new();
    for (p, w, h, picture) in pictures {
        let page_id = page_ids[&(p + 1)];
        let old = doc.get_dictionary(page_id).map_err(|_| bad(DAMAGED))?;
        let parent = old.get(b"Parent").ok().cloned();
        if let Some(Object::Array(a)) = old.get(b"Annots").ok().and_then(|o| deref(&doc, o)) {
            gone_annots.extend(a.iter().filter_map(|o| o.as_reference().ok()));
        }
        let image_id = doc.add_object(picture);
        let content_id = doc.add_object(Stream::new(Dictionary::new(), format!("q {w} 0 0 {h} 0 0 cm /Im0 Do Q").into_bytes()));
        let bx = || Object::Array(vec![0.into(), 0.into(), Object::Real(w), Object::Real(h)]);
        let mut page = Dictionary::new();
        page.set("Type", "Page");
        if let Some(parent) = parent {
            page.set("Parent", parent);
        }
        page.set("MediaBox", bx());
        page.set("CropBox", bx());
        page.set("Rotate", 0);
        page.set("Resources", Dictionary::from_iter([("XObject", Object::Dictionary(Dictionary::from_iter([("Im0", Object::Reference(image_id))])))]));
        page.set("Contents", content_id);
        doc.objects.insert(page_id, Object::Dictionary(page));
    }
    drop_fields(&mut doc, &gone_annots);
    if let Ok(cat) = doc.catalog_mut() {
        cat.remove(b"StructTreeRoot");
        cat.remove(b"MarkInfo");
    }
    doc.prune_objects();
    ctx.check()?;
    let out = save_checked(lib, doc, ctx.dest(suffixed(input, "Redacted", "pdf")))?;
    ctx.progress.set(1.0);
    Ok(vec![out])
}

fn paint(img: &mut RgbImage, rects: &[Rect], scale: f64, color: Color) {
    let (iw, ih) = (img.width() as f64, img.height() as f64);
    for r in rects {
        let x0 = (r.x * scale).floor().clamp(0.0, iw) as u32;
        let y0 = (r.y * scale).floor().clamp(0.0, ih) as u32;
        let x1 = ((r.x + r.w) * scale).ceil().clamp(0.0, iw) as u32;
        let y1 = ((r.y + r.h) * scale).ceil().clamp(0.0, ih) as u32;
        for y in y0..y1 {
            for x in x0..x1 {
                img.put_pixel(x, y, image::Rgb([color.r, color.g, color.b]));
            }
        }
    }
}

/// An image XObject of the page: lossless unless a JPEG is less than half the size (photos).
fn page_picture(img: RgbImage) -> OpResult<Stream> {
    let (w, h) = img.dimensions();
    let mut z = flate2::write::ZlibEncoder::new(vec![], flate2::Compression::default());
    z.write_all(img.as_raw())?;
    let flate = z.finish()?;
    let jpeg = jpeg_bytes(&DynamicImage::ImageRgb8(img), 90)?;
    let (data, filter) = if jpeg.len() * 2 < flate.len() { (jpeg, "DCTDecode") } else { (flate, "FlateDecode") };
    let mut d = Dictionary::new();
    d.set("Type", "XObject");
    d.set("Subtype", "Image");
    d.set("Width", w as i64);
    d.set("Height", h as i64);
    d.set("ColorSpace", "DeviceRGB");
    d.set("BitsPerComponent", 8);
    d.set("Filter", filter);
    Ok(Stream::new(d, data))
}

/// Removes form fields whose widgets sat on a redacted page, so their values go too.
fn drop_fields(doc: &mut lopdf::Document, widgets: &HashSet<ObjectId>) {
    if widgets.is_empty() {
        return;
    }
    let Some(form) = doc.catalog().ok().and_then(|c| deref(doc, c.get(b"AcroForm").ok()?)?.as_dict().ok()) else { return };
    let Some(Object::Array(top)) = form.get(b"Fields").ok().and_then(|o| deref(doc, o)) else { return };
    let mut kids: Vec<(ObjectId, Vec<ObjectId>)> = vec![];
    let mut todo: Vec<ObjectId> = top.iter().filter_map(|o| o.as_reference().ok()).collect();
    let mut seen = HashSet::new();
    while let Some(id) = todo.pop() {
        if !seen.insert(id) {
            continue;
        }
        let k: Vec<ObjectId> = doc
            .get_dictionary(id)
            .ok()
            .and_then(|d| deref(doc, d.get(b"Kids").ok()?)?.as_array().ok())
            .map(|a| a.iter().filter_map(|o| o.as_reference().ok()).collect())
            .unwrap_or_default();
        todo.extend(&k);
        kids.push((id, k));
    }
    let mut dead = widgets.clone();
    loop {
        let before = dead.len();
        for (id, k) in &kids {
            if !k.is_empty() && k.iter().all(|c| dead.contains(c)) {
                dead.insert(*id);
            }
        }
        if dead.len() == before {
            break;
        }
    }
    for id in dead {
        doc.delete_object(id);
    }
}
