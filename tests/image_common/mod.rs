//! Fixtures for the image tests: our own PNG writer, a WIC-based JPEG writer that can add EXIF
//! tags, a WIC decoder to check results, and per-test scratch folders.
#![allow(dead_code)]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use shiftdrop::ops::{Ctx, Tracker};
use shiftdrop::settings::Prefs;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PropVariantClear};
use windows::Win32::System::Com::*;
use windows::Win32::System::Variant::*;
use windows::Win32::UI::Shell::SHCreateMemStream;
use windows::core::HSTRING;

pub struct Img {
    pub w: u32,
    pub h: u32,
    /// BGRA
    pub px: Vec<u8>,
}

impl Img {
    pub fn at(&self, x: u32, y: u32) -> [u8; 4] {
        let i = (y * self.w + x) as usize * 4;
        self.px[i..i + 4].try_into().unwrap()
    }
}

/// A fresh folder for one test, with a unicode name so every path in the test has one.
pub fn scratch(name: &str) -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let d = std::env::temp_dir()
        .join("sd-img-tests")
        .join(format!("{name} ü {}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

pub fn with_ctx<T>(f: impl FnOnce(&Ctx) -> T) -> T {
    let t = Tracker::default();
    let p = Prefs::default();
    f(&Ctx { progress: &t, prefs: &p })
}

pub fn files_in(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    v.sort();
    v
}

fn crc32(data: &[u8]) -> u32 {
    let mut c = 0xFFFF_FFFFu32;
    for &b in data {
        c ^= b as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
        }
    }
    !c
}

/// RGBA PNG from a pixel function returning [r, g, b, a].
pub fn png_bytes(w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
    let mut raw = Vec::with_capacity((w as usize * 4 + 1) * h as usize);
    for y in 0..h {
        raw.push(0);
        for x in 0..w {
            raw.extend(f(x, y));
        }
    }
    let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    z.write_all(&raw).unwrap();
    let idat = z.finish().unwrap();
    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut chunk = |kind: &[u8], data: &[u8]| {
        out.extend((data.len() as u32).to_be_bytes());
        let mut c = kind.to_vec();
        c.extend(data);
        out.extend(&c);
        out.extend(crc32(&c).to_be_bytes());
    };
    let mut ihdr = vec![];
    ihdr.extend(w.to_be_bytes());
    ihdr.extend(h.to_be_bytes());
    ihdr.extend([8, 6, 0, 0, 0]);
    chunk(b"IHDR", &ihdr);
    chunk(b"IDAT", &idat);
    chunk(b"IEND", &[]);
    out
}

/// A PNG with extra chunks (e.g. tEXt) placed before the image data.
pub fn png_with_chunks(w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 4], extra: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
    let plain = png_bytes(w, h, f);
    let ihdr_end = 8 + 25;
    let mut out = plain[..ihdr_end].to_vec();
    for (kind, data) in extra {
        out.extend((data.len() as u32).to_be_bytes());
        let mut c = kind.to_vec();
        c.extend(*data);
        out.extend(&c);
        out.extend(crc32(&c).to_be_bytes());
    }
    out.extend(&plain[ihdr_end..]);
    out
}

pub fn with_prefs<T>(set: impl FnOnce(&mut Prefs), f: impl FnOnce(&Ctx) -> T) -> T {
    let t = Tracker::default();
    let mut p = Prefs::default();
    set(&mut p);
    f(&Ctx { progress: &t, prefs: &p })
}

pub fn write_png(path: &Path, w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 4]) -> PathBuf {
    std::fs::write(path, png_bytes(w, h, f)).unwrap();
    path.to_path_buf()
}

/// A photo-like gradient with some structure, opaque.
pub fn photo(x: u32, y: u32) -> [u8; 4] {
    let r = (x * 255 / 640) as u8;
    let g = (y * 255 / 480) as u8;
    let b = (((x / 7) ^ (y / 5)) % 255) as u8;
    [r, g, b, 255]
}

fn com() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
}

fn factory() -> IWICImagingFactory {
    com();
    unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).unwrap() }
}

/// Decodes with WIC as stored (no orientation applied). None when WIC can't read it.
pub fn decode(path: &Path) -> Option<Img> {
    let bytes = std::fs::read(path).ok()?;
    let f = factory();
    let stream = unsafe { SHCreateMemStream(Some(&bytes)) }?;
    let dec = unsafe { f.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand) }.ok()?;
    let frame = unsafe { dec.GetFrame(0) }.ok()?;
    let conv = unsafe { f.CreateFormatConverter() }.ok()?;
    unsafe { conv.Initialize(&frame, &GUID_WICPixelFormat32bppBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeMedianCut) }.ok()?;
    let (mut w, mut h) = (0, 0);
    unsafe { conv.GetSize(&mut w, &mut h) }.ok()?;
    let mut px = vec![0u8; (w * h * 4) as usize];
    unsafe { conv.CopyPixels(std::ptr::null(), w * 4, &mut px) }.ok()?;
    Some(Img { w, h, px })
}

/// Reads one metadata query from the first frame, as text.
pub fn tag(path: &Path, query: &str) -> Option<String> {
    let bytes = std::fs::read(path).ok()?;
    let f = factory();
    let stream = unsafe { SHCreateMemStream(Some(&bytes)) }?;
    let dec = unsafe { f.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand) }.ok()?;
    let q = unsafe { dec.GetFrame(0).ok()?.GetMetadataQueryReader() }.ok()?;
    let mut v = PROPVARIANT::default();
    unsafe { q.GetMetadataByName(&HSTRING::from(query), &mut v) }.ok()?;
    let s = unsafe { windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc(&v) }.ok().map(|p| unsafe {
        let s = p.to_string().unwrap_or_default();
        CoTaskMemFree(Some(p.0 as _));
        s
    });
    unsafe {
        let _ = PropVariantClear(&mut v);
    }
    s
}

pub enum Tag {
    U16(&'static str, u16),
    Str(&'static str, &'static str),
    /// EXIF RATIONALs as (numerator, denominator).
    Rationals(&'static str, Vec<(u32, u32)>),
}

/// A JPEG written by WIC with the given EXIF tags (metadata query paths).
pub fn write_jpeg(path: &Path, w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 4], tags: &[Tag]) -> PathBuf {
    write_jpeg_q(path, w, h, f, tags, 0.92)
}

pub fn write_jpeg_q(path: &Path, w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 4], tags: &[Tag], quality: f32) -> PathBuf {
    let fac = factory();
    let mut bgr = Vec::with_capacity((w * h * 3) as usize);
    for y in 0..h {
        for x in 0..w {
            let [r, g, b, _] = f(x, y);
            bgr.extend([b, g, r]);
        }
    }
    unsafe {
        let stream = windows::Win32::System::Com::StructuredStorage::CreateStreamOnHGlobal(Default::default(), true).unwrap();
        let enc = fac.CreateEncoder(&GUID_ContainerFormatJpeg, std::ptr::null()).unwrap();
        enc.Initialize(&stream, WICBitmapEncoderNoCache).unwrap();
        let (mut frame, mut bag) = (None, None);
        enc.CreateNewFrame(&mut frame, &mut bag).unwrap();
        let frame = frame.unwrap();
        if let Some(bag) = &bag {
            let mut name: Vec<u16> = "ImageQuality".encode_utf16().chain(Some(0)).collect();
            let pb = windows::Win32::System::Com::StructuredStorage::PROPBAG2 { pstrName: windows::core::PWSTR(name.as_mut_ptr()), ..Default::default() };
            let mut var = VARIANT::default();
            (*var.Anonymous.Anonymous).vt = VT_R4;
            (*var.Anonymous.Anonymous).Anonymous.fltVal = quality;
            bag.Write(1, &pb, &var).unwrap();
        }
        frame.Initialize(bag.as_ref()).unwrap();
        frame.SetSize(w, h).unwrap();
        let mut fmt = GUID_WICPixelFormat24bppBGR;
        frame.SetPixelFormat(&mut fmt).unwrap();
        let qw = frame.GetMetadataQueryWriter().unwrap();
        for t in tags {
            let mut v = PROPVARIANT::default();
            let inner = &mut *v.Anonymous.Anonymous;
            let name = match t {
                Tag::U16(n, x) => {
                    inner.vt = VT_UI2;
                    inner.Anonymous.uiVal = *x;
                    n
                }
                Tag::Rationals(n, r) => {
                    inner.vt = VARENUM(VT_VECTOR.0 | VT_UI8.0);
                    let m = CoTaskMemAlloc(r.len() * 8) as *mut u64;
                    for (i, (num, den)) in r.iter().enumerate() {
                        *m.add(i) = (*den as u64) << 32 | *num as u64;
                    }
                    inner.Anonymous.cauh = windows::Win32::System::Com::StructuredStorage::CAUH { cElems: r.len() as u32, pElems: m };
                    n
                }
                Tag::Str(n, s) => {
                    inner.vt = VT_LPSTR;
                    let m = CoTaskMemAlloc(s.len() + 1) as *mut u8;
                    std::ptr::copy_nonoverlapping(s.as_ptr(), m, s.len());
                    *m.add(s.len()) = 0;
                    inner.Anonymous.pszVal = windows::core::PSTR(m);
                    n
                }
            };
            qw.SetMetadataByName(&HSTRING::from(*name), &v).unwrap();
            let _ = PropVariantClear(&mut v);
        }
        frame.WritePixels(h, w * 3, &bgr).unwrap();
        frame.Commit().unwrap();
        enc.Commit().unwrap();
        let mut st = windows::Win32::System::Com::STATSTG::default();
        stream.Stat(&mut st, STATFLAG_NONAME).unwrap();
        stream.Seek(0, STREAM_SEEK_SET, None).unwrap();
        let mut buf = vec![0u8; st.cbSize as usize];
        let mut read = 0;
        let _ = stream.Read(buf.as_mut_ptr() as _, buf.len() as u32, Some(&mut read));
        buf.truncate(read as usize);
        std::fs::write(path, buf).unwrap();
    }
    path.to_path_buf()
}

pub fn is_png(p: &Path) -> bool {
    std::fs::read(p).unwrap().starts_with(b"\x89PNG")
}

pub fn is_jpeg(p: &Path) -> bool {
    std::fs::read(p).unwrap().starts_with(&[0xFF, 0xD8])
}

/// Mean absolute difference per channel between two same-size images.
pub fn diff(a: &Img, b: &Img) -> f64 {
    assert_eq!((a.w, a.h), (b.w, b.h));
    let s: u64 = a.px.iter().zip(&b.px).map(|(x, y)| (*x as i32 - *y as i32).unsigned_abs() as u64).sum();
    s as f64 / a.px.len() as f64
}
