//! Windows Imaging Component: decoding, encoding, scaling and copying metadata between formats.

use windows::Win32::Foundation::{E_OUTOFMEMORY, VARIANT_FALSE, VARIANT_TRUE};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::StructuredStorage::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Memory::{GlobalLock, GlobalUnlock};
use windows::Win32::System::Variant::*;
use windows::Win32::UI::Shell::SHCreateMemStream;
use windows::core::{GUID, HSTRING, Interface, PWSTR, Result as WinResult};

use super::px::{Img, alloc};
use crate::ops::{Ctx, OpError, OpResult};

struct Com(bool);

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() };
        }
    }
}

thread_local! {
    static COM: Com = Com(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok());
}

/// Joins this thread to the multithreaded apartment once (or uses whatever apartment it already has).
pub fn com() {
    COM.with(|_| {});
}

pub fn factory() -> WinResult<IWICImagingFactory> {
    com();
    unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
}

/// A PROPVARIANT that frees itself.
#[derive(Default)]
pub struct Pv(pub PROPVARIANT);

impl Drop for Pv {
    fn drop(&mut self) {
        unsafe {
            let _ = PropVariantClear(&mut self.0);
        }
    }
}

impl Pv {
    pub fn vt(&self) -> VARENUM {
        unsafe { self.0.Anonymous.Anonymous.vt }
    }

    pub fn u16(v: u16) -> Pv {
        let mut p = Pv::default();
        unsafe {
            let inner = &mut *p.0.Anonymous.Anonymous;
            inner.vt = VT_UI2;
            inner.Anonymous.uiVal = v;
        }
        p
    }

    pub fn as_u32(&self) -> Option<u32> {
        let u = unsafe { &self.0.Anonymous.Anonymous.Anonymous };
        unsafe {
            match self.vt() {
                VT_UI1 => Some(u.bVal as u32),
                VT_UI2 => Some(u.uiVal as u32),
                VT_UI4 | VT_UINT => Some(u.ulVal),
                VT_I2 => u32::try_from(u.iVal).ok(),
                VT_I4 | VT_INT => u32::try_from(u.lVal).ok(),
                _ => None,
            }
        }
    }
}

pub fn query(q: &IWICMetadataQueryReader, name: &str) -> Option<Pv> {
    let mut pv = Pv::default();
    unsafe { q.GetMetadataByName(&HSTRING::from(name), &mut pv.0) }.ok()?;
    (pv.vt() != VT_EMPTY).then_some(pv)
}

/// The first frame of a decoded file (the largest one for icons), not yet turned into pixels.
pub struct Frame {
    pub frame: IWICBitmapFrameDecode,
    pub container: GUID,
    pub w: u32,
    pub h: u32,
    pub orientation: u16,
}

pub fn open(bytes: &[u8]) -> WinResult<Frame> {
    let f = factory()?;
    let stream = unsafe { SHCreateMemStream(Some(bytes)) }.ok_or_else(|| windows::core::Error::from(E_OUTOFMEMORY))?;
    let decoder = unsafe { f.CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)? };
    let container = unsafe { decoder.GetContainerFormat()? };
    let mut frame = unsafe { decoder.GetFrame(0)? };
    let (mut w, mut h) = (0, 0);
    unsafe { frame.GetSize(&mut w, &mut h)? };
    if container == GUID_ContainerFormatIco {
        for i in 1..unsafe { decoder.GetFrameCount()? } {
            let other = unsafe { decoder.GetFrame(i)? };
            let (mut ow, mut oh) = (0, 0);
            unsafe { other.GetSize(&mut ow, &mut oh)? };
            if ow as u64 * oh as u64 > w as u64 * h as u64 {
                (frame, w, h) = (other, ow, oh);
            }
        }
    }
    let orientation = orientation(&frame, &container);
    Ok(Frame { frame, container, w, h, orientation })
}

fn orientation(frame: &IWICBitmapFrameDecode, container: &GUID) -> u16 {
    let v = if *container == GUID_ContainerFormatHeif {
        // the HEIF decoder applies irot/imir itself (tested) and reports any turn still owed in
        // WICHeifOrientation; the EXIF orientation inside a HEIC is only informational
        heif_orientation(frame)
    } else {
        unsafe { frame.GetMetadataQueryReader() }.ok().and_then(|q| {
            ["System.Photo.Orientation", "/app1/ifd/{ushort=274}", "/ifd/{ushort=274}"]
                .iter()
                .find_map(|n| query(&q, n).and_then(|v| v.as_u32()))
        })
    };
    match v {
        Some(v @ 1..=8) => v as u16,
        _ => 1,
    }
}

fn heif_orientation(frame: &IWICBitmapFrameDecode) -> Option<u32> {
    let blocks: IWICMetadataBlockReader = frame.cast().ok()?;
    for i in 0..unsafe { blocks.GetCount() }.ok()? {
        let r = unsafe { blocks.GetReaderByIndex(i) }.ok()?;
        if unsafe { r.GetMetadataFormat() }.ok()? == GUID_MetadataFormatHeif {
            let mut v = Pv::default();
            unsafe { r.GetValue(std::ptr::null(), &Pv::u16(1).0, &mut v.0) }.ok()?;
            return v.as_u32();
        }
    }
    None
}

impl Frame {
    /// Width and height once the orientation is applied.
    pub fn upright_size(&self) -> (u32, u32) {
        if self.orientation >= 5 { (self.h, self.w) } else { (self.w, self.h) }
    }

    pub fn pixel_format(&self) -> GUID {
        unsafe { self.frame.GetPixelFormat() }.unwrap_or_default()
    }

    pub fn meta(&self) -> Option<IWICMetadataQueryReader> {
        unsafe { self.frame.GetMetadataQueryReader() }.ok()
    }

    pub fn carry(&self) -> Carry {
        Carry { meta: self.meta(), profile: self.rgb_profile() }
    }

    /// The embedded RGB colour profile (e.g. Display P3 from a phone), so copies keep their colours.
    fn rgb_profile(&self) -> Option<IWICColorContext> {
        let f = factory().ok()?;
        // decoders only fill the slots they're given, so offer a few rather than asking for a count
        let mut slots: Vec<Option<IWICColorContext>> = (0..4).map(|_| unsafe { f.CreateColorContext() }.ok()).collect();
        let mut n = 0;
        unsafe { self.frame.GetColorContexts(&mut slots, &mut n) }.ok()?;
        slots.truncate(n as usize);
        slots.into_iter().flatten().find(|c| {
            if unsafe { c.GetType() }.ok() != Some(WICColorContextProfile) {
                return false;
            }
            let mut buf = vec![0u8; 1 << 16];
            let mut len = 0;
            if unsafe { c.GetProfileBytes(&mut buf, &mut len) }.is_err() {
                buf = vec![0u8; len as usize];
                if unsafe { c.GetProfileBytes(&mut buf, &mut len) }.is_err() {
                    return false;
                }
            }
            buf.get(16..20) == Some(b"RGB ")
        })
    }

    /// Upright BGRA pixels. `fit` scales the stored image down to that size first; `bad` turns
    /// a decoder failure into the message for the user.
    pub fn pixels(&self, fit: Option<(u32, u32)>, ctx: Option<&Ctx>, bad: &dyn Fn(&windows::core::Error) -> OpError) -> OpResult<Img> {
        let f = factory()?;
        let src = self.source(&f, fit).map_err(|e| bad(&e))?;
        let (w, h) = fit.filter(|&(fw, fh)| fw < self.w || fh < self.h).map_or((self.w, self.h), |(fw, fh)| (fw.max(1), fh.max(1)));
        let stride = w as usize * 4;
        let mut px = alloc(stride * h as usize)?;
        let rows = ((16 << 20) / stride).max(1) as u32;
        let mut y = 0;
        while y < h {
            let n = rows.min(h - y);
            let rect = WICRect { X: 0, Y: y as i32, Width: w as i32, Height: n as i32 };
            let (a, b) = (y as usize * stride, (y + n) as usize * stride);
            unsafe { src.CopyPixels(&rect, stride as u32, &mut px[a..b]) }.map_err(|e| bad(&e))?;
            y += n;
            if let Some(ctx) = ctx {
                ctx.check()?;
                ctx.progress.set(0.4 * y as f32 / h as f32);
            }
        }
        Img { w, h, px }.oriented(self.orientation)
    }

    fn source(&self, f: &IWICImagingFactory, fit: Option<(u32, u32)>) -> WinResult<IWICBitmapSource> {
        let mut src: IWICBitmapSource = self.frame.cast()?;
        if let Some((fw, fh)) = fit.filter(|&(fw, fh)| fw < self.w || fh < self.h) {
            let pm = unsafe { f.CreateFormatConverter()? };
            unsafe { pm.Initialize(&src, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeMedianCut)? };
            let s = unsafe { f.CreateBitmapScaler()? };
            unsafe { s.Initialize(&pm, fw.max(1), fh.max(1), WICBitmapInterpolationModeHighQualityCubic)? };
            src = s.cast()?;
        }
        let conv = unsafe { f.CreateFormatConverter()? };
        unsafe { conv.Initialize(&src, &GUID_WICPixelFormat32bppBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeMedianCut)? };
        conv.cast()
    }
}

/// Is there a decoder on this PC for files with this extension?
pub fn has_decoder(ext: &str) -> bool {
    let want = format!(".{ext}");
    let Ok(f) = factory() else { return false };
    let Ok(list) = (unsafe { f.CreateComponentEnumerator(WICDecoder.0 as u32, WICComponentEnumerateDefault.0 as u32) }) else {
        return false;
    };
    loop {
        let mut item = [None];
        let mut n = 0;
        if unsafe { list.Next(&mut item, Some(&mut n)) }.is_err() || n == 0 {
            return false;
        }
        let Some(info) = item[0].take().and_then(|u| u.cast::<IWICBitmapCodecInfo>().ok()) else { continue };
        let mut len = 0;
        let _ = unsafe { info.GetFileExtensions(&mut [], &mut len) };
        let mut buf = vec![0u16; len as usize + 1];
        if unsafe { info.GetFileExtensions(&mut buf, &mut len) }.is_ok() {
            let exts = String::from_utf16_lossy(&buf[..(len as usize).saturating_sub(1)]);
            if exts.split(',').any(|e| e.trim().eq_ignore_ascii_case(&want)) {
                return true;
            }
        }
    }
}

/// What a re-encoded copy takes from its source: tags and the colour profile.
pub struct Carry {
    pub meta: Option<IWICMetadataQueryReader>,
    pub profile: Option<IWICColorContext>,
}

/// Pixels handed to an encoder or scaler.
pub struct Raw<'a> {
    pub fmt: GUID,
    pub w: u32,
    pub h: u32,
    pub stride: u32,
    pub data: &'a [u8],
}

impl<'a> Raw<'a> {
    pub fn bgra(img: &'a Img) -> Raw<'a> {
        Raw { fmt: GUID_WICPixelFormat32bppBGRA, w: img.w, h: img.h, stride: img.w * 4, data: &img.px }
    }

    pub fn bgr(w: u32, h: u32, data: &'a [u8]) -> Raw<'a> {
        Raw { fmt: GUID_WICPixelFormat24bppBGR, w, h, stride: w * 3, data }
    }

    fn bitmap(&self, f: &IWICImagingFactory) -> WinResult<IWICBitmap> {
        unsafe { f.CreateBitmapFromMemory(self.w, self.h, &self.fmt, self.stride, self.data) }
    }
}

pub enum Prop {
    F32(f32),
    U8(u8),
    Bool(bool),
}

fn variant(p: &Prop) -> VARIANT {
    let mut v = VARIANT::default();
    unsafe {
        let inner = &mut *v.Anonymous.Anonymous;
        match *p {
            Prop::F32(x) => {
                inner.vt = VT_R4;
                inner.Anonymous.fltVal = x;
            }
            Prop::U8(x) => {
                inner.vt = VT_UI1;
                inner.Anonymous.bVal = x;
            }
            Prop::Bool(b) => {
                inner.vt = VT_BOOL;
                inner.Anonymous.boolVal = if b { VARIANT_TRUE } else { VARIANT_FALSE };
            }
        }
    }
    v
}

pub struct Encode<'a> {
    pub container: GUID,
    /// Pixel format to ask the encoder for; the encoder may pick a close one instead.
    pub want: GUID,
    pub props: &'a [(&'a str, Prop)],
    pub palette: Option<&'a IWICPalette>,
    pub dither: WICBitmapDitherType,
    pub meta: Option<&'a Carry>,
}

impl Encode<'_> {
    pub fn new(container: GUID, want: GUID) -> Encode<'static> {
        Encode { container, want, props: &[], palette: None, dither: WICBitmapDitherTypeNone, meta: None }
    }
}

/// Tags worth carrying from one format to another. Orientation is left out on purpose: pixels
/// are always written upright.
const KEEP: &[&str] = &[
    "System.Photo.DateTaken",
    "System.Photo.CameraManufacturer",
    "System.Photo.CameraModel",
    "System.Photo.LensModel",
    "System.Photo.ExposureTime",
    "System.Photo.FNumber",
    "System.Photo.ISOSpeed",
    "System.Photo.FocalLength",
    "System.GPS.Latitude",
    "System.GPS.LatitudeRef",
    "System.GPS.Longitude",
    "System.GPS.LongitudeRef",
    "System.GPS.Altitude",
    "System.GPS.AltitudeRef",
    "System.Author",
    "System.Copyright",
    "System.Title",
    "System.Subject",
    "System.Comment",
    "System.Keywords",
    "System.Rating",
    "System.ApplicationName",
];

pub fn encode(raw: &Raw, e: &Encode, ctx: Option<&Ctx>) -> OpResult<Vec<u8>> {
    let f = factory()?;
    let stream = unsafe { CreateStreamOnHGlobal(Default::default(), true)? };
    let encoder = unsafe { f.CreateEncoder(&e.container, std::ptr::null())? };
    unsafe { encoder.Initialize(&stream, WICBitmapEncoderNoCache)? };
    let (mut frame, mut bag) = (None, None);
    unsafe { encoder.CreateNewFrame(&mut frame, &mut bag)? };
    let frame = frame.ok_or_else(|| OpError::Failed("The image encoder didn't start.".into()))?;
    if let Some(bag) = &bag {
        for (name, value) in e.props {
            let mut wname: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
            let pb = PROPBAG2 { pstrName: PWSTR(wname.as_mut_ptr()), ..Default::default() };
            let _ = unsafe { bag.Write(1, &pb, &variant(value)) };
        }
    }
    unsafe { frame.Initialize(bag.as_ref())? };
    unsafe { frame.SetSize(raw.w, raw.h)? };
    let mut fmt = e.want;
    unsafe { frame.SetPixelFormat(&mut fmt)? };
    if let Some(p) = e.palette {
        unsafe { frame.SetPalette(p)? };
    }
    if let Some(c) = e.meta.and_then(|c| c.profile.clone()) {
        let _ = unsafe { frame.SetColorContexts(&[Some(c)]) };
    }
    if let Some(q) = e.meta.and_then(|c| c.meta.as_ref())
        && let Ok(w) = unsafe { frame.GetMetadataQueryWriter() }
    {
        for name in KEEP {
            if let Some(v) = query(q, name) {
                let _ = unsafe { w.SetMetadataByName(&HSTRING::from(*name), &v.0) };
            }
        }
        // WIC has no policy name for the coordinates themselves, so the GPS directory is copied
        // tag by tag (PNG has nowhere to put it)
        let to = if e.container == GUID_ContainerFormatJpeg { "/app1/ifd/gps" } else { "/ifd/gps" };
        for id in 0..32 {
            let v = ["/app1/ifd/gps", "/ifd/gps"].iter().find_map(|from| query(q, &format!("{from}/{{ushort={id}}}")));
            if let Some(v) = v {
                let _ = unsafe { w.SetMetadataByName(&HSTRING::from(format!("{to}/{{ushort={id}}}")), &v.0) };
            }
        }
    }
    if fmt == raw.fmt {
        let rows = ((16 << 20) / raw.stride.max(1)).max(1);
        let mut y = 0;
        while y < raw.h {
            let n = rows.min(raw.h - y);
            let (a, b) = ((y * raw.stride) as usize, ((y + n) * raw.stride) as usize);
            unsafe { frame.WritePixels(n, raw.stride, &raw.data[a..b])? };
            y += n;
            if let Some(ctx) = ctx {
                ctx.check()?;
            }
        }
    } else {
        let conv = unsafe { f.CreateFormatConverter()? };
        unsafe { conv.Initialize(&raw.bitmap(&f)?, &fmt, e.dither, e.palette, 50.0, WICBitmapPaletteTypeCustom)? };
        unsafe { frame.WriteSource(&conv, std::ptr::null())? };
    }
    unsafe { frame.Commit()? };
    unsafe { encoder.Commit()? };
    stream_bytes(&stream)
}

fn stream_bytes(s: &IStream) -> OpResult<Vec<u8>> {
    let mut st = STATSTG::default();
    unsafe { s.Stat(&mut st, STATFLAG_NONAME)? };
    let hg = unsafe { GetHGlobalFromStream(s)? };
    let p = unsafe { GlobalLock(hg) } as *const u8;
    if p.is_null() {
        return Err(OpError::Failed("The encoded image couldn't be read back.".into()));
    }
    let v = unsafe { std::slice::from_raw_parts(p, st.cbSize as usize) }.to_vec();
    unsafe {
        let _ = GlobalUnlock(hg);
    }
    Ok(v)
}

pub fn palette_exact(colours: &[u32]) -> OpResult<IWICPalette> {
    let p = unsafe { factory()?.CreatePalette()? };
    unsafe { p.InitializeCustom(colours)? };
    Ok(p)
}

pub fn palette_median(raw: &Raw, transparent: bool) -> OpResult<IWICPalette> {
    let f = factory()?;
    let p = unsafe { f.CreatePalette()? };
    unsafe { p.InitializeFromBitmap(&raw.bitmap(&f)?, 256, transparent)? };
    Ok(p)
}

/// High-quality cubic resample of any WIC pixel format with `bpp` bytes per pixel.
pub fn scale(raw: &Raw, bpp: u32, w: u32, h: u32) -> OpResult<Vec<u8>> {
    let f = factory()?;
    let s = unsafe { f.CreateBitmapScaler()? };
    unsafe { s.Initialize(&raw.bitmap(&f)?, w, h, WICBitmapInterpolationModeHighQualityCubic)? };
    let mut out = alloc(w as usize * h as usize * bpp as usize)?;
    unsafe { s.CopyPixels(std::ptr::null(), w * bpp, &mut out)? };
    Ok(out)
}

pub fn resize(img: &Img, w: u32, h: u32) -> OpResult<Img> {
    let (w, h) = (w.max(1), h.max(1));
    if (w, h) == (img.w, img.h) {
        return Ok(Img { w, h, px: img.px.clone() });
    }
    let alpha = img.has_alpha();
    let mut pm;
    let src = if alpha {
        pm = Img { w: img.w, h: img.h, px: img.px.clone() };
        pm.premultiply();
        &pm
    } else {
        img
    };
    let mut out = Img { w, h, px: scale(&Raw::bgra(src), 4, w, h)? };
    if alpha {
        out.unpremultiply();
    }
    Ok(out)
}

/// Scales down (never up) so the longer side is at most `max`.
pub fn fit_within(img: Img, max: u32) -> OpResult<Img> {
    let long = img.w.max(img.h);
    if long <= max {
        return Ok(img);
    }
    let k = max as f64 / long as f64;
    resize(&img, (img.w as f64 * k).round() as u32, (img.h as f64 * k).round() as u32)
}
