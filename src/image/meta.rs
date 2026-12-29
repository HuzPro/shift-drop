//! Photo metadata: read and edited through the Windows property system, stripped losslessly by
//! rewriting JPEG segments, PNG chunks and EXIF GPS directories ourselves.

use std::collections::BTreeMap;
use std::path::Path;

use windows::Win32::Foundation::{FILETIME, PROPERTYKEY, SYSTEMTIME};
use windows::Win32::Storage::EnhancedStorage::*;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Com::StructuredStorage::*;
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime, TzSpecificLocalTimeToSystemTime};
use windows::Win32::System::Variant::{PSTF_UTC, VT_EMPTY};
use windows::Win32::UI::Shell::PropertiesSystem::*;
use windows::core::HSTRING;

use super::wic::{self, Pv};
use crate::ops::{OpError, OpResult};

/// Tags shown and edited as plain text, by the name `read` gives them.
const TEXT: &[(&str, PROPERTYKEY)] = &[
    ("Lens", PKEY_Photo_LensModel),
    ("Software", PKEY_ApplicationName),
    ("Author", PKEY_Author),
    ("Copyright", PKEY_Copyright),
    ("Title", PKEY_Title),
    ("Subject", PKEY_Subject),
    ("Description", PKEY_Comment),
    ("Keywords", PKEY_Keywords),
];

/// Tags that hold lists; edited as "a; b; c".
const LISTS: &[&str] = &["Author", "Keywords"];

fn store(path: &Path, flags: GETPROPERTYSTOREFLAGS) -> windows::core::Result<IPropertyStore> {
    wic::com();
    unsafe { SHGetPropertyStoreFromParsingName(&HSTRING::from(path.as_os_str()), None, flags) }
}

fn get(s: &IPropertyStore, key: &PROPERTYKEY) -> Option<Pv> {
    let v = Pv(unsafe { s.GetValue(key) }.ok()?);
    (v.vt() != VT_EMPTY).then_some(v)
}

fn text(v: &Pv) -> Option<String> {
    let p = unsafe { PropVariantToStringAlloc(&v.0) }.ok()?;
    let s = unsafe { p.to_string() }.ok();
    unsafe { CoTaskMemFree(Some(p.0 as _)) };
    s.map(|s| s.trim_matches(['\0', ' ']).to_string()).filter(|s| !s.is_empty())
}

fn number(v: &Pv) -> Option<f64> {
    unsafe { PropVariantToDouble(&v.0) }.ok()
}

fn numbers(v: &Pv) -> Vec<f64> {
    let mut buf = [0f64; 8];
    let mut n = 0;
    match unsafe { PropVariantToDoubleVector(&v.0, &mut buf, &mut n) } {
        Ok(()) => buf[..n as usize].to_vec(),
        Err(_) => vec![],
    }
}

fn trim(x: f64) -> String {
    let s = format!("{x:.2}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

/// Signed decimal degrees from a degrees/minutes/seconds vector and its N/S or E/W reference.
fn degrees(s: &IPropertyStore, dms: &PROPERTYKEY, reference: &PROPERTYKEY, negative: char) -> Option<f64> {
    let parts = numbers(&get(s, dms)?);
    let d = parts.first()? + parts.get(1).unwrap_or(&0.0) / 60.0 + parts.get(2).unwrap_or(&0.0) / 3600.0;
    let r = get(s, reference).and_then(|r| text(&r)).unwrap_or_default();
    Some(if r.trim().starts_with(negative) { -d } else { d })
}

fn local_date(v: &Pv) -> Option<String> {
    let ft = unsafe { PropVariantToFileTime(&v.0, PSTF_UTC) }.ok()?;
    let (mut utc, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    unsafe {
        FileTimeToSystemTime(&ft, &mut utc).ok()?;
        SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).ok()?;
    }
    Some(format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        local.wYear, local.wMonth, local.wDay, local.wHour, local.wMinute, local.wSecond
    ))
}

/// "2024-05-01 12:34:56" (local time; seconds optional) as a UTC FILETIME.
fn parse_date(s: &str) -> Option<FILETIME> {
    let n: Vec<u16> = s.split(|c: char| !c.is_ascii_digit()).filter(|p| !p.is_empty()).map(|p| p.parse().ok()).collect::<Option<_>>()?;
    if n.len() < 3 {
        return None;
    }
    let local = SYSTEMTIME {
        wYear: n[0],
        wMonth: n[1],
        wDay: n[2],
        wHour: *n.get(3).unwrap_or(&0),
        wMinute: *n.get(4).unwrap_or(&0),
        wSecond: *n.get(5).unwrap_or(&0),
        ..Default::default()
    };
    let (mut utc, mut ft) = (SYSTEMTIME::default(), FILETIME::default());
    unsafe {
        TzSpecificLocalTimeToSystemTime(None, &local, &mut utc).ok()?;
        SystemTimeToFileTime(&utc, &mut ft).ok()?;
    }
    Some(ft)
}

/// Human-friendly tags. Missing tags are left out; a format Windows can't read gives just the
/// dimensions.
pub fn read(path: &Path, dims: Option<(u32, u32)>) -> BTreeMap<String, String> {
    let mut m = BTreeMap::new();
    if let Some((w, h)) = dims {
        m.insert("Dimensions".into(), format!("{w} × {h}"));
    }
    let Ok(s) = store(path, GPS_DEFAULT | GPS_BESTEFFORT) else { return m };
    let make = get(&s, &PKEY_Photo_CameraManufacturer).and_then(|v| text(&v)).unwrap_or_default();
    let model = get(&s, &PKEY_Photo_CameraModel).and_then(|v| text(&v)).unwrap_or_default();
    let camera = if model.to_lowercase().starts_with(&make.to_lowercase()) { model } else { format!("{make} {model}") };
    if !camera.trim().is_empty() {
        m.insert("Camera".into(), camera.trim().to_string());
    }
    for (name, key) in TEXT {
        if let Some(t) = get(&s, key).and_then(|v| text(&v)) {
            m.insert((*name).into(), t);
        }
    }
    if let Some(d) = get(&s, &PKEY_Photo_DateTaken).and_then(|v| local_date(&v)) {
        m.insert("Date taken".into(), d);
    }
    if let Some(t) = get(&s, &PKEY_Photo_ExposureTime).and_then(|v| number(&v)).filter(|t| *t > 0.0) {
        let e = if t < 1.0 { format!("1/{} s", (1.0 / t).round()) } else { format!("{} s", trim(t)) };
        m.insert("Exposure".into(), e);
    }
    if let Some(f) = get(&s, &PKEY_Photo_FNumber).and_then(|v| number(&v)).filter(|f| *f > 0.0) {
        m.insert("Aperture".into(), format!("f/{}", trim(f)));
    }
    if let Some(iso) = get(&s, &PKEY_Photo_ISOSpeed).and_then(|v| number(&v)).filter(|i| *i > 0.0) {
        m.insert("ISO".into(), format!("{iso}"));
    }
    if let Some(f) = get(&s, &PKEY_Photo_FocalLength).and_then(|v| number(&v)).filter(|f| *f > 0.0) {
        m.insert("Focal length".into(), format!("{} mm", trim(f)));
    }
    if let Some(lat) = degrees(&s, &PKEY_GPS_Latitude, &PKEY_GPS_LatitudeRef, 'S') {
        m.insert("GPS latitude".into(), format!("{lat:.6}"));
    }
    if let Some(lon) = degrees(&s, &PKEY_GPS_Longitude, &PKEY_GPS_LongitudeRef, 'W') {
        m.insert("GPS longitude".into(), format!("{lon:.6}"));
    }
    if let Some(a) = get(&s, &PKEY_GPS_Altitude).and_then(|v| number(&v)) {
        m.insert("GPS altitude".into(), format!("{} m", trim(a)));
    }
    m
}

fn value(name: &str, v: &str) -> windows::core::Result<Pv> {
    let v = v.trim();
    if v.is_empty() {
        return Ok(Pv::default());
    }
    Ok(Pv(if LISTS.contains(&name) {
        let parts: Vec<String> = v.split(';').map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect();
        let joined = parts.join(";");
        unsafe { InitPropVariantFromStringAsVector(&HSTRING::from(joined))? }
    } else {
        let mut pv = PROPVARIANT::default();
        let wide = HSTRING::from(v);
        unsafe {
            let p = windows::Win32::System::Com::CoTaskMemAlloc((wide.len() + 1) * 2) as *mut u16;
            std::ptr::copy_nonoverlapping(wide.as_ptr(), p, wide.len());
            *p.add(wide.len()) = 0;
            let inner = &mut *pv.Anonymous.Anonymous;
            inner.vt = windows::Win32::System::Variant::VT_LPWSTR;
            inner.Anonymous.pwszVal = windows::core::PWSTR(p);
        }
        pv
    }))
}

/// Decimal degrees as EXIF-style degrees/minutes/seconds rationals plus the N/S or E/W letter.
fn gps(d: f64, positive: &str, negative: &str) -> windows::core::Result<[Pv; 3]> {
    let a = d.abs();
    let (deg, min) = (a.trunc(), (a.fract() * 60.0).trunc());
    let sec = ((a * 3600.0 - deg * 3600.0 - min * 60.0) * 1000.0).round().max(0.0);
    let num = Pv(unsafe { InitPropVariantFromUInt32Vector(Some(&[deg as u32, min as u32, sec as u32]))? });
    let den = Pv(unsafe { InitPropVariantFromUInt32Vector(Some(&[1, 1, 1000]))? });
    Ok([num, den, value("", if d < 0.0 { negative } else { positive })?])
}

/// Writes tags into the file at `path` through its Windows property handler. An empty value
/// removes the tag; names `read` never returns, or that are worked out (Dimensions, Exposure...),
/// are refused.
pub fn set(path: &Path, tags: &BTreeMap<String, String>, label: &str) -> OpResult<()> {
    let refuse = |what: &str| OpError::Unsupported(format!("Windows can't change {what} in {label} files."));
    let s = store(path, GPS_READWRITE).map_err(|_| refuse("details"))?;
    for (name, v) in tags {
        let mut writes: Vec<(PROPERTYKEY, Pv)> = vec![];
        match name.as_str() {
            "Camera" => {
                writes.push((PKEY_Photo_CameraManufacturer, Pv::default()));
                writes.push((PKEY_Photo_CameraModel, value(name, v)?));
            }
            "Date taken" => {
                let pv = if v.trim().is_empty() {
                    Pv::default()
                } else {
                    let ft = parse_date(v).ok_or_else(|| OpError::BadInput(format!("“{v}” isn't a date like 2024-05-01 12:30.")))?;
                    Pv(unsafe { InitPropVariantFromFileTime(&ft)? })
                };
                writes.push((PKEY_Photo_DateTaken, pv));
            }
            "GPS latitude" | "GPS longitude" => {
                let lat = name == "GPS latitude";
                let keys = if lat {
                    [PKEY_GPS_LatitudeNumerator, PKEY_GPS_LatitudeDenominator, PKEY_GPS_LatitudeRef]
                } else {
                    [PKEY_GPS_LongitudeNumerator, PKEY_GPS_LongitudeDenominator, PKEY_GPS_LongitudeRef]
                };
                let values = if v.trim().is_empty() {
                    [Pv::default(), Pv::default(), Pv::default()]
                } else {
                    let limit = if lat { 90.0 } else { 180.0 };
                    let d = v.trim().parse::<f64>().ok().filter(|d| d.abs() <= limit);
                    let d = d.ok_or_else(|| OpError::BadInput(format!("“{v}” isn't a valid {}.", name.to_lowercase())))?;
                    if lat { gps(d, "N", "S")? } else { gps(d, "E", "W")? }
                };
                writes.extend(keys.into_iter().zip(values));
            }
            n => match TEXT.iter().find(|(t, _)| *t == n) {
                Some((_, key)) => writes.push((*key, value(n, v)?)),
                None => return Err(refuse(&format!("“{n}”"))),
            },
        }
        for (key, pv) in writes {
            unsafe { s.SetValue(&key, &pv.0) }.map_err(|_| refuse(&format!("“{name}”")))?;
        }
    }
    unsafe { s.Commit() }.map_err(|_| refuse("details"))?;
    Ok(())
}

/// Index just past the end-of-image marker, walking segments and scan data. None when the
/// file is cut off or isn't a JPEG.
pub fn jpeg_end(b: &[u8]) -> Option<usize> {
    if !b.starts_with(&[0xFF, 0xD8]) {
        return None;
    }
    let mut i = 2usize;
    loop {
        while b.get(i) == Some(&0xFF) && b.get(i + 1) == Some(&0xFF) {
            i += 1;
        }
        let (0xFF, m) = (*b.get(i)?, *b.get(i + 1)?) else { return None };
        match m {
            0xD9 => return Some(i + 2),
            0x01 | 0xD0..=0xD8 => {
                i += 2;
                continue;
            }
            _ => {}
        }
        let len = u16::from_be_bytes([*b.get(i + 2)?, *b.get(i + 3)?]) as usize;
        i += 2 + len;
        if i > b.len() {
            return None;
        }
        if m == 0xDA {
            // entropy-coded data runs to the next marker that isn't a stuffed zero or a restart
            loop {
                i += b[i..].iter().position(|&x| x == 0xFF)?;
                match b.get(i + 1)? {
                    0x00 | 0xD0..=0xD7 => i += 2,
                    _ => break,
                }
            }
        }
    }
}

/// A JPEG keeping only JFIF, the ICC profile and Adobe colour info ahead of the image data:
/// EXIF, XMP, IPTC, comments, maker segments and any pictures tacked on after the end (phone
/// previews, depth maps) are gone. The image data is copied untouched. When the photo was stored
/// rotated, a tiny EXIF block with just the orientation goes back in so it still shows upright.
pub fn strip_jpeg(b: &[u8], orientation: u16) -> Option<Vec<u8>> {
    let end = jpeg_end(b)?;
    let mut out = vec![0xFF, 0xD8];
    let mut i = 2;
    let mut placed = orientation <= 1;
    loop {
        while b.get(i) == Some(&0xFF) && b.get(i + 1) == Some(&0xFF) {
            i += 1;
        }
        let (0xFF, m) = (*b.get(i)?, *b.get(i + 1)?) else { return None };
        if !placed && m != 0xE0 {
            out.extend(orientation_segment(orientation));
            placed = true;
        }
        if m == 0xDA || m == 0xD9 {
            out.extend(b.get(i..end)?);
            return Some(out);
        }
        if matches!(m, 0x01 | 0xD0..=0xD7) {
            i += 2;
            continue;
        }
        let len = u16::from_be_bytes([*b.get(i + 2)?, *b.get(i + 3)?]) as usize;
        let seg = b.get(i..i + 2 + len)?;
        let keep = match m {
            0xE0 | 0xEE => true,
            0xE2 => seg.get(4..).is_some_and(|p| p.starts_with(b"ICC_PROFILE\0")),
            0xE1 | 0xE3..=0xED | 0xEF | 0xFE => false,
            _ => true,
        };
        if keep {
            out.extend(seg);
        }
        i += 2 + len;
    }
}

fn orientation_segment(o: u16) -> Vec<u8> {
    let mut tiff = b"MM\0\x2A\0\0\0\x08\0\x01".to_vec();
    tiff.extend([0x01, 0x12, 0x00, 0x03, 0, 0, 0, 1]);
    tiff.extend(o.to_be_bytes());
    tiff.extend([0, 0, 0, 0, 0, 0]);
    let mut seg = vec![0xFF, 0xE1];
    seg.extend(((2 + 6 + tiff.len()) as u16).to_be_bytes());
    seg.extend(b"Exif\0\0");
    seg.extend(tiff);
    seg
}

const PNG_TEXT: [&[u8; 4]; 5] = [b"tEXt", b"zTXt", b"iTXt", b"eXIf", b"tIME"];

/// A PNG without text, XMP, EXIF and timestamp chunks; pixels and colour chunks untouched.
pub fn strip_png(b: &[u8]) -> Option<Vec<u8>> {
    let mut out = b.get(..8)?.to_vec();
    let mut i = 8;
    while i + 12 <= b.len() {
        let len = u32::from_be_bytes(b[i..i + 4].try_into().ok()?) as usize;
        let end = i.checked_add(12 + len)?;
        let chunk = b.get(i..end)?;
        if !PNG_TEXT.iter().any(|t| &chunk[4..8] == *t) {
            out.extend(chunk);
        }
        if &chunk[4..8] == b"IEND" {
            return Some(out);
        }
        i = end;
    }
    None
}

fn crc32(data: &[u8]) -> u32 {
    let mut c = 0xFFFF_FFFFu32;
    for &x in data {
        c ^= x as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
        }
    }
    !c
}

struct Tiff<'a> {
    b: &'a mut [u8],
    base: usize,
    big: bool,
}

impl Tiff<'_> {
    fn u16(&self, at: usize) -> Option<u16> {
        let s = self.b.get(self.base + at..self.base + at + 2)?;
        Some(if self.big { u16::from_be_bytes([s[0], s[1]]) } else { u16::from_le_bytes([s[0], s[1]]) })
    }

    fn u32(&self, at: usize) -> Option<u32> {
        let s = self.b.get(self.base + at..self.base + at + 4)?;
        let a = [s[0], s[1], s[2], s[3]];
        Some(if self.big { u32::from_be_bytes(a) } else { u32::from_le_bytes(a) })
    }

    fn zero(&mut self, at: usize, len: usize) -> Option<()> {
        self.b.get_mut(self.base + at..self.base + at + len)?.fill(0);
        Some(())
    }

    /// Empties the GPS directory in place: every entry and its data zeroed, entry count 0.
    fn clear_gps(&mut self) -> Option<bool> {
        let ifd0 = self.u32(4)? as usize;
        let n = self.u16(ifd0)? as usize;
        let gps = (0..n).find(|k| self.u16(ifd0 + 2 + k * 12) == Some(0x8825))?;
        let at = self.u32(ifd0 + 2 + gps * 12 + 8)? as usize;
        let count = self.u16(at)? as usize;
        if count > 1000 {
            return None;
        }
        for k in 0..count {
            let e = at + 2 + k * 12;
            let size = match self.u16(e + 2)? {
                1 | 2 | 6 | 7 => 1,
                3 | 8 => 2,
                4 | 9 | 11 => 4,
                5 | 10 | 12 => 8,
                _ => 0,
            } * self.u32(e + 4)? as usize;
            if size > 4 {
                let off = self.u32(e + 8)? as usize;
                let _ = self.zero(off, size);
            }
            self.zero(e, 12)?;
        }
        self.zero(at, 2)?;
        Some(true)
    }
}

fn tiff_at(b: &mut [u8], base: usize) -> bool {
    let big = match b.get(base..base + 4) {
        Some(b"MM\0\x2A") => true,
        Some(b"II\x2A\0") => false,
        _ => return false,
    };
    Tiff { b, base, big }.clear_gps().unwrap_or(false)
}

/// XMP GPS properties (`exif:GPS...`) overwritten with spaces, which keeps the packet's length.
fn blank_xmp_gps(b: &mut [u8]) -> bool {
    let mut changed = false;
    let pat = b"exif:GPS";
    let mut i = 0;
    while let Some(k) = b[i..].windows(pat.len()).position(|w| w == pat) {
        let start = i + k;
        let name_end = start + b[start..].iter().position(|c| !(c.is_ascii_alphanumeric() || *c == b':')).unwrap_or(0);
        let end = if b.get(name_end) == Some(&b'=') && matches!(b.get(name_end + 1), Some(b'"' | b'\'')) {
            // attribute: exif:GPSLatitude="51,30.1N"
            let q = b[name_end + 1];
            b[name_end + 2..].iter().position(|c| *c == q).map(|p| name_end + 3 + p)
        } else if start > 0 && b[start - 1] == b'<' {
            // element: <exif:GPSLatitude>...</exif:GPSLatitude>
            let close = [b"</".as_slice(), &b[start..name_end], b">"].concat();
            b[name_end..].windows(close.len()).position(|w| w == close.as_slice()).map(|p| name_end + p + close.len())
        } else {
            None
        };
        match end {
            Some(end) => {
                let from = if start > 0 && b[start - 1] == b'<' { start - 1 } else { start };
                b[from..end].fill(b' ');
                changed = true;
                i = end;
            }
            None => i = start + pat.len(),
        }
    }
    changed
}

/// Removes GPS position from EXIF (JPEG, TIFF and TIFF-based RAW, PNG, WebP, HEIC, AVIF) and
/// from XMP, editing the bytes in place so nothing else changes.
pub fn strip_gps(b: &mut [u8]) {
    if b.starts_with(b"\x89PNG") {
        let mut i = 8;
        while i + 12 <= b.len() {
            let len = u32::from_be_bytes(b[i..i + 4].try_into().unwrap()) as usize;
            let Some(end) = i.checked_add(12 + len).filter(|e| *e <= b.len()) else { break };
            let kind = [b[i + 4], b[i + 5], b[i + 6], b[i + 7]];
            let data = i + 8..end - 4;
            let changed = match &kind {
                b"eXIf" => tiff_at(&mut b[data.start..data.end], 0),
                b"iTXt" => blank_xmp_gps(&mut b[data.start..data.end]),
                _ => false,
            };
            if changed {
                let crc = crc32(&b[i + 4..end - 4]);
                b[end - 4..end].copy_from_slice(&crc.to_be_bytes());
            }
            i = end;
        }
        return;
    }
    tiff_at(b, 0);
    let mut i = 0;
    while let Some(k) = b[i..].windows(6).position(|w| w == b"Exif\0\0") {
        tiff_at(b, i + k + 6);
        i += k + 6;
    }
    if b.get(4..8) == Some(b"ftyp") {
        // HEIF/AVIF Exif items: a 4-byte offset to the TIFF header, often 0 with no "Exif" prefix
        let starts: Vec<usize> = (4..b.len().saturating_sub(4))
            .filter(|&p| matches!(&b[p..p + 4], b"II\x2A\0" | b"MM\0\x2A") && b[p - 4..p] == [0, 0, 0, 0])
            .collect();
        for p in starts {
            tiff_at(b, p);
        }
    }
    if b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WEBP") {
        let mut i = 12;
        while i + 8 <= b.len() {
            let len = u32::from_le_bytes(b[i + 4..i + 8].try_into().unwrap()) as usize;
            if &b[i..i + 4] == b"EXIF" {
                tiff_at(b, i + 8);
            }
            i += 8 + len + (len & 1);
        }
    }
    blank_xmp_gps(b);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xmp_gps_attributes_and_elements_become_spaces_of_the_same_length() {
        let xmp = br#"<rdf:Description exif:GPSLatitude="51,30.1N" exif:GPSLongitude='0,7.5W' tiff:Make="X"><exif:GPSAltitude>12/1</exif:GPSAltitude></rdf:Description>"#;
        let mut b = xmp.to_vec();
        assert!(blank_xmp_gps(&mut b));
        assert_eq!(b.len(), xmp.len());
        let s = String::from_utf8(b).unwrap();
        assert!(!s.contains("GPS") && !s.contains("51,30") && s.contains(r#"tiff:Make="X""#));
    }

    #[test]
    fn xmp_gps_at_offset_zero_does_not_underflow() {
        let mut b = br#"exif:GPSLatitude="51,30.1N""#.to_vec();
        assert!(blank_xmp_gps(&mut b));
        assert!(b.iter().all(|&c| c == b' '));
    }

    #[test]
    fn a_png_without_an_end_chunk_is_not_stripped() {
        assert!(strip_png(b"\x89PNG\r\n\x1a\n\0\0\0\x04tEXtabcd1234").is_none());
    }
}
