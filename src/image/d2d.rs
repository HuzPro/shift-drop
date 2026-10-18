//! Direct2D drawing into a WIC bitmap: software rendering, so it runs the same with or without a
//! GPU. Images larger than Direct2D's bitmap limit are processed in overlapping tiles.

use std::sync::OnceLock;

use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Imaging::*;
use windows::core::{BOOL, GUID, Interface, Result as WinResult, w};
use windows_numerics::{Matrix3x2, Vector2};

use super::px::Img;
use super::wic;
use crate::ops::OpResult;
use crate::tools::{Color, EditImage, Mark};

fn factory() -> WinResult<ID2D1Factory1> {
    wic::com();
    unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None) }
}

const PIXEL: D2D1_PIXEL_FORMAT = D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED };

/// The render target for one tile, with the tile's pixels already uploaded as `src`.
pub struct Canvas {
    pub factory: ID2D1Factory1,
    pub dc: ID2D1DeviceContext,
    pub src: ID2D1Bitmap1,
    /// Where this tile sits in the whole image.
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

fn upload(dc: &ID2D1DeviceContext, img: &Img) -> WinResult<ID2D1Bitmap1> {
    let mut pm = Img { w: img.w, h: img.h, px: img.px.clone() };
    pm.premultiply();
    let props = D2D1_BITMAP_PROPERTIES1 { pixelFormat: PIXEL, dpiX: 96.0, dpiY: 96.0, ..Default::default() };
    unsafe { dc.CreateBitmap(D2D_SIZE_U { width: img.w, height: img.h }, Some(pm.px.as_ptr() as _), img.w * 4, &props) }
}

impl Canvas {
    pub fn bitmap(&self, img: &Img) -> WinResult<ID2D1Bitmap1> {
        upload(&self.dc, img)
    }

    pub fn brush(&self, c: Color) -> WinResult<ID2D1SolidColorBrush> {
        unsafe { self.dc.CreateSolidColorBrush(&colour(c), None) }
    }

    /// Draw in whole-image coordinates from here on.
    pub fn image_space(&self) {
        unsafe { self.dc.SetTransform(&Matrix3x2::translation(-self.x, -self.y)) };
    }
}

fn colour(c: Color) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: c.r as f32 / 255.0, g: c.g as f32 / 255.0, b: c.b as f32 / 255.0, a: c.a as f32 / 255.0 }
}

fn target(wf: &IWICImagingFactory, f: &ID2D1Factory1, w: u32, h: u32) -> WinResult<(IWICBitmap, ID2D1DeviceContext)> {
    let bmp = unsafe { wf.CreateBitmap(w, h, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad)? };
    let props = D2D1_RENDER_TARGET_PROPERTIES {
        r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
        pixelFormat: PIXEL,
        dpiX: 96.0,
        dpiY: 96.0,
        usage: D2D1_RENDER_TARGET_USAGE_NONE,
        minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
    };
    let rt = unsafe { f.CreateWicBitmapRenderTarget(&bmp, &props)? };
    Ok((bmp, rt.cast()?))
}

/// Largest bitmap side Direct2D takes here.
pub fn max_side() -> u32 {
    static M: OnceLock<u32> = OnceLock::new();
    *M.get_or_init(|| {
        (|| -> WinResult<u32> {
            let (_, dc) = target(&wic::factory()?, &factory()?, 1, 1)?;
            Ok(unsafe { dc.GetMaximumBitmapSize() })
        })()
        .unwrap_or(4096)
        .clamp(1024, 16384)
    })
}

/// Draws over a copy of `img` and returns the result. `margin` is how far an effect reaches, so
/// tiles overlap by that much and their seams don't show.
pub fn render(img: &Img, margin: u32, draw: &mut dyn FnMut(&Canvas) -> WinResult<()>) -> OpResult<Img> {
    let max = max_side();
    if img.w <= max && img.h <= max {
        return Ok(render_tile(img, 0, 0, draw)?);
    }
    let margin = margin.min(max / 4);
    let core = max - 2 * margin;
    let mut out = Img::new(img.w, img.h)?;
    for ty in (0..img.h).step_by(core as usize) {
        for tx in (0..img.w).step_by(core as usize) {
            let (x0, y0) = (tx.saturating_sub(margin), ty.saturating_sub(margin));
            let (x1, y1) = ((tx + core + margin).min(img.w), (ty + core + margin).min(img.h));
            let tile = render_tile(&img.crop(x0, y0, x1 - x0, y1 - y0)?, x0, y0, draw)?;
            let (cw, ch) = (core.min(img.w - tx), core.min(img.h - ty));
            out.paste(&tile.crop(tx - x0, ty - y0, cw, ch)?, tx, ty);
        }
    }
    Ok(out)
}

fn render_tile(img: &Img, x: u32, y: u32, draw: &mut dyn FnMut(&Canvas) -> WinResult<()>) -> WinResult<Img> {
    let wf = wic::factory()?;
    let f = factory()?;
    let (bmp, dc) = target(&wf, &f, img.w, img.h)?;
    let controls = unsafe { dc.GetRenderingControls() };
    unsafe { dc.SetRenderingControls(&D2D1_RENDERING_CONTROLS { bufferPrecision: D2D1_BUFFER_PRECISION_16BPC_FLOAT, ..controls }) };
    unsafe { dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE) };
    let src = upload(&dc, img)?;
    let canvas = Canvas { factory: f, dc, src, x: x as f32, y: y as f32, w: img.w as f32, h: img.h as f32 };
    unsafe {
        canvas.dc.BeginDraw();
        canvas.dc.Clear(Some(&D2D1_COLOR_F::default()));
    }
    let drawn = draw(&canvas);
    unsafe { canvas.dc.SetTransform(&Matrix3x2::identity()) };
    let ended = unsafe { canvas.dc.EndDraw(None, None) };
    drawn?;
    ended?;
    drop(canvas);
    let mut out = Img { w: img.w, h: img.h, px: vec![0; img.px.len()] };
    unsafe { bmp.CopyPixels(std::ptr::null(), img.w * 4, &mut out.px)? };
    out.unpremultiply();
    Ok(out)
}

fn set(e: &ID2D1Effect, prop: i32, ty: D2D1_PROPERTY_TYPE, data: &[u8]) -> WinResult<()> {
    unsafe { e.SetValue(prop as u32, ty, data) }
}

fn set_f(e: &ID2D1Effect, prop: i32, v: f32) -> WinResult<()> {
    set(e, prop, D2D1_PROPERTY_TYPE_FLOAT, &v.to_le_bytes())
}

fn set_enum(e: &ID2D1Effect, prop: i32, v: i32) -> WinResult<()> {
    set(e, prop, D2D1_PROPERTY_TYPE_ENUM, &(v as u32).to_le_bytes())
}

/// A chain of effects; each step takes the previous step's output.
struct Chain<'a> {
    dc: &'a ID2D1DeviceContext,
    out: ID2D1Image,
}

impl<'a> Chain<'a> {
    /// Starts from `c.src` with its edges extended outwards, so blurs don't darken the borders.
    fn new(c: &'a Canvas) -> WinResult<Chain<'a>> {
        let mut ch = Chain { dc: &c.dc, out: c.src.cast()? };
        ch.then(&CLSID_D2D1Border, |e| {
            set_enum(e, D2D1_BORDER_PROP_EDGE_MODE_X.0, D2D1_BORDER_EDGE_MODE_CLAMP.0)?;
            set_enum(e, D2D1_BORDER_PROP_EDGE_MODE_Y.0, D2D1_BORDER_EDGE_MODE_CLAMP.0)
        })?;
        Ok(ch)
    }

    fn effect(&self, id: &GUID, input: &ID2D1Image, setup: impl FnOnce(&ID2D1Effect) -> WinResult<()>) -> WinResult<ID2D1Image> {
        let e = unsafe { self.dc.CreateEffect(id)? };
        unsafe { e.SetInput(0, input, true) };
        setup(&e)?;
        unsafe { e.GetOutput() }
    }

    fn then(&mut self, id: &GUID, setup: impl FnOnce(&ID2D1Effect) -> WinResult<()>) -> WinResult<()> {
        self.out = self.effect(id, &self.out, setup)?;
        Ok(())
    }

    fn blurred(&self, sigma: f32) -> WinResult<ID2D1Image> {
        self.effect(&CLSID_D2D1GaussianBlur, &self.out, |e| {
            set_f(e, D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0, sigma.clamp(0.1, 250.0))?;
            set_enum(e, D2D1_GAUSSIANBLUR_PROP_OPTIMIZATION.0, D2D1_GAUSSIANBLUR_OPTIMIZATION_QUALITY.0)?;
            set_enum(e, D2D1_GAUSSIANBLUR_PROP_BORDER_MODE.0, D2D1_BORDER_MODE_HARD.0)
        })
    }

    /// out = keep * out + take * other
    fn mix(&mut self, other: &ID2D1Image, keep: f32, take: f32) -> WinResult<()> {
        let e = unsafe { self.dc.CreateEffect(&CLSID_D2D1ArithmeticComposite)? };
        unsafe {
            e.SetInput(0, &self.out, true);
            e.SetInput(1, other, true);
        }
        let mut k = vec![];
        for v in [0.0f32, keep, take, 0.0] {
            k.extend(v.to_le_bytes());
        }
        set(&e, D2D1_ARITHMETICCOMPOSITE_PROP_COEFFICIENTS.0, D2D1_PROPERTY_TYPE_VECTOR4, &k)?;
        set(&e, D2D1_ARITHMETICCOMPOSITE_PROP_CLAMP_OUTPUT.0, D2D1_PROPERTY_TYPE_BOOL, &BOOL(1).0.to_le_bytes())?;
        self.out = unsafe { e.GetOutput()? };
        Ok(())
    }

    fn draw(&self, c: &Canvas) {
        let rect = D2D_RECT_F { left: 0.0, top: 0.0, right: c.w, bottom: c.h };
        unsafe { c.dc.DrawImage(&self.out, None, Some(&rect), D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_COPY) };
    }
}

/// Heavy Gaussian blur, edges clamped (for redaction).
pub fn blur(img: &Img, sigma: f32) -> OpResult<Img> {
    render(img, (sigma * 3.0) as u32, &mut |c| {
        let mut ch = Chain::new(c)?;
        ch.out = ch.blurred(sigma)?;
        ch.draw(c);
        Ok(())
    })
}

/// Photo adjustments at full resolution. Vibrance, vignette and grain are done afterwards on
/// the pixels (they don't depend on neighbours and a vignette must span the whole image).
pub fn edit(img: &Img, p: &EditImage) -> OpResult<Img> {
    let n = |v: f32| (v / 100.0).clamp(-1.0, 1.0);
    let haze = n(p.dehaze);
    let exposure = (n(p.exposure) * 2.0 - haze * 0.2).clamp(-2.0, 2.0);
    let contrast = (n(p.contrast) + haze * 0.3).clamp(-1.0, 1.0);
    let saturation = (1.0 + n(p.saturation) + haze * 0.2).clamp(0.0, 2.0);
    let clarity = (n(p.clarity) + haze * 0.4).clamp(-1.0, 1.4);
    let (highlights, shadows) = (n(p.highlights), n(p.shadows));
    let (temperature, tint) = (n(p.temperature), n(p.tint));
    let sharp = n(p.sharpness);
    let noise = n(p.noise_reduction).max(0.0);
    let long = img.w.max(img.h) as f32;
    let clarity_sigma = (long / 120.0).clamp(4.0, 80.0);
    let margin = (clarity_sigma * 3.0 + 16.0) as u32;
    let mut out = render(img, margin, &mut |c| {
        let mut ch = Chain::new(c)?;
        if exposure != 0.0 {
            ch.then(&CLSID_D2D1Exposure, |e| set_f(e, D2D1_EXPOSURE_PROP_EXPOSURE_VALUE.0, exposure))?;
        }
        if temperature != 0.0 || tint != 0.0 {
            ch.then(&CLSID_D2D1TemperatureTint, |e| {
                set_f(e, D2D1_TEMPERATUREANDTINT_PROP_TEMPERATURE.0, temperature)?;
                set_f(e, D2D1_TEMPERATUREANDTINT_PROP_TINT.0, tint)
            })?;
        }
        if highlights != 0.0 || shadows != 0.0 {
            ch.then(&CLSID_D2D1HighlightsShadows, |e| {
                set_f(e, D2D1_HIGHLIGHTSANDSHADOWS_PROP_HIGHLIGHTS.0, highlights)?;
                set_f(e, D2D1_HIGHLIGHTSANDSHADOWS_PROP_SHADOWS.0, shadows)?;
                set_enum(e, D2D1_HIGHLIGHTSANDSHADOWS_PROP_INPUT_GAMMA.0, D2D1_HIGHLIGHTSANDSHADOWS_INPUT_GAMMA_SRGB.0)
            })?;
        }
        if contrast != 0.0 {
            ch.then(&CLSID_D2D1Contrast, |e| set_f(e, D2D1_CONTRAST_PROP_CONTRAST.0, contrast))?;
        }
        if saturation != 1.0 {
            ch.then(&CLSID_D2D1Saturation, |e| set_f(e, D2D1_SATURATION_PROP_SATURATION.0, saturation))?;
        }
        if clarity != 0.0 {
            let b = ch.blurred(clarity_sigma)?;
            ch.mix(&b, 1.0 + clarity * 0.6, -clarity * 0.6)?;
        }
        if noise > 0.0 {
            let b = ch.blurred(0.6 + noise * 1.4)?;
            ch.mix(&b, 1.0 - noise * 0.8, noise * 0.8)?;
        }
        if sharp > 0.0 {
            ch.then(&CLSID_D2D1Sharpen, |e| set_f(e, D2D1_SHARPEN_PROP_SHARPNESS.0, sharp * 5.0))?;
        } else if sharp < 0.0 {
            ch.out = ch.blurred(-sharp * 3.0)?;
        }
        ch.draw(c);
        Ok(())
    })?;
    // adjustments change colour, never transparency
    for (o, i) in out.px.chunks_exact_mut(4).zip(img.px.chunks_exact(4)) {
        o[3] = i[3];
    }
    super::px::finish(&mut out, n(p.vibrance), n(p.vignette), (p.grain / 100.0).clamp(0.0, 1.0));
    Ok(out)
}

fn v(p: (f64, f64)) -> Vector2 {
    Vector2 { X: p.0 as f32, Y: p.1 as f32 }
}

fn rect(r: &crate::tools::Rect) -> D2D_RECT_F {
    D2D_RECT_F { left: r.x as f32, top: r.y as f32, right: (r.x + r.w) as f32, bottom: (r.y + r.h) as f32 }
}

fn round_stroke(f: &ID2D1Factory1) -> WinResult<ID2D1StrokeStyle> {
    let p = D2D1_STROKE_STYLE_PROPERTIES {
        startCap: D2D1_CAP_STYLE_ROUND,
        endCap: D2D1_CAP_STYLE_ROUND,
        dashCap: D2D1_CAP_STYLE_ROUND,
        lineJoin: D2D1_LINE_JOIN_ROUND,
        miterLimit: 10.0,
        dashStyle: D2D1_DASH_STYLE_SOLID,
        dashOffset: 0.0,
    };
    unsafe { (**f).CreateStrokeStyle(&p, None) }
}

fn path(f: &ID2D1Factory1, build: impl FnOnce(&ID2D1GeometrySink)) -> WinResult<ID2D1PathGeometry> {
    let g = unsafe { f.CreatePathGeometry()? };
    let sink = unsafe { g.Open()? };
    build(&sink);
    unsafe { sink.Close()? };
    Ok(g.cast()?)
}

fn text_layout(dw: &IDWriteFactory, text: &str, size: f32, bold: bool) -> WinResult<IDWriteTextLayout> {
    let weight = if bold { DWRITE_FONT_WEIGHT_BOLD } else { DWRITE_FONT_WEIGHT_SEMI_BOLD };
    let format = unsafe { dw.CreateTextFormat(w!("Segoe UI"), None, weight, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size.max(1.0), w!("en-us"))? };
    let wide: Vec<u16> = text.encode_utf16().collect();
    unsafe { dw.CreateTextLayout(&wide, &format, 100_000.0, 100_000.0) }
}

fn metrics(l: &IDWriteTextLayout) -> WinResult<DWRITE_TEXT_METRICS> {
    let mut m = DWRITE_TEXT_METRICS::default();
    unsafe { l.GetMetrics(&mut m)? };
    Ok(m)
}

/// Black or white, whichever reads better on `c`.
fn ink_on(c: Color) -> Color {
    let l = 0.299 * c.r as f32 + 0.587 * c.g as f32 + 0.114 * c.b as f32;
    if l > 165.0 { Color { r: 0, g: 0, b: 0, a: 255 } } else { Color { r: 255, g: 255, b: 255, a: 255 } }
}

/// Every mark drawn over the image at full resolution, anti-aliased.
pub fn annotate(img: &Img, marks: &[Mark]) -> OpResult<Img> {
    wic::com();
    let dw: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };
    // magnifier sources come from the whole image, not the tile being drawn
    let mut lenses = vec![];
    for m in marks {
        if let Mark::Magnify { source, radius, zoom, .. } = m {
            let r = (radius / zoom.max(1.0)).max(1.0);
            let x0 = (source.0 - r).floor().clamp(0.0, img.w as f64 - 1.0) as u32;
            let y0 = (source.1 - r).floor().clamp(0.0, img.h as f64 - 1.0) as u32;
            let x1 = ((source.0 + r).ceil() as u32).clamp(x0 + 1, img.w);
            let y1 = ((source.1 + r).ceil() as u32).clamp(y0 + 1, img.h);
            lenses.push(Some((img.crop(x0, y0, x1 - x0, y1 - y0)?, x0 as f64, y0 as f64)));
        } else {
            lenses.push(None);
        }
    }
    render(img, 0, &mut |c| {
        unsafe { c.dc.DrawBitmap(&c.src, None, 1.0, D2D1_INTERPOLATION_MODE_LINEAR, None, None) };
        c.image_space();
        let stroke = round_stroke(&c.factory)?;
        for (m, lens) in marks.iter().zip(&lenses) {
            draw_mark(c, &dw, &stroke, m, lens.as_ref())?;
        }
        Ok(())
    })
}

fn draw_mark(c: &Canvas, dw: &IDWriteFactory, stroke: &ID2D1StrokeStyle, m: &Mark, lens: Option<&(Img, f64, f64)>) -> WinResult<()> {
    let dc = &c.dc;
    match m {
        Mark::Line { from, to, color, width } => unsafe {
            dc.DrawLine(v(*from), v(*to), &c.brush(*color)?, *width as f32, stroke);
        },
        Mark::Arrow { from, to, color, width } => {
            let (dx, dy) = (to.0 - from.0, to.1 - from.1);
            let len = (dx * dx + dy * dy).sqrt();
            if len < 0.5 {
                return Ok(());
            }
            let (ux, uy) = (dx / len, dy / len);
            let head = (width * 4.0).max(10.0).min(len * 0.6);
            let half = head * 0.55;
            let base = (to.0 - ux * head, to.1 - uy * head);
            let brush = c.brush(*color)?;
            unsafe { dc.DrawLine(v(*from), v((base.0 + ux, base.1 + uy)), &brush, *width as f32, stroke) };
            let g = path(&c.factory, |s| unsafe {
                s.BeginFigure(v(*to), D2D1_FIGURE_BEGIN_FILLED);
                s.AddLine(v((base.0 - uy * half, base.1 + ux * half)));
                s.AddLine(v((base.0 + uy * half, base.1 - ux * half)));
                s.EndFigure(D2D1_FIGURE_END_CLOSED);
            })?;
            unsafe {
                dc.FillGeometry(&g, &brush, None);
                dc.DrawGeometry(&g, &brush, (*width as f32 * 0.5).max(1.0), stroke);
            }
        }
        Mark::Rect { rect: r, color, width, fill, radius } => {
            let rr = D2D1_ROUNDED_RECT { rect: rect(r), radiusX: *radius as f32, radiusY: *radius as f32 };
            unsafe {
                if let Some(f) = fill {
                    dc.FillRoundedRectangle(&rr, &c.brush(*f)?);
                }
                if *width > 0.0 {
                    dc.DrawRoundedRectangle(&rr, &c.brush(*color)?, *width as f32, stroke);
                }
            }
        }
        Mark::Ellipse { rect: r, color, width, fill } => {
            let e = D2D1_ELLIPSE { point: v((r.x + r.w / 2.0, r.y + r.h / 2.0)), radiusX: (r.w / 2.0) as f32, radiusY: (r.h / 2.0) as f32 };
            unsafe {
                if let Some(f) = fill {
                    dc.FillEllipse(&e, &c.brush(*f)?);
                }
                if *width > 0.0 {
                    dc.DrawEllipse(&e, &c.brush(*color)?, *width as f32, stroke);
                }
            }
        }
        Mark::Pen { points, color, width } => {
            let brush = c.brush(*color)?;
            match points.as_slice() {
                [] => {}
                [p] => unsafe {
                    let r = (*width as f32 / 2.0).max(0.5);
                    dc.FillEllipse(&D2D1_ELLIPSE { point: v(*p), radiusX: r, radiusY: r }, &brush);
                },
                pts => {
                    // quadratic curves through the midpoints smooth out the jitter of a mouse
                    let g = path(&c.factory, |s| unsafe {
                        s.BeginFigure(v(pts[0]), D2D1_FIGURE_BEGIN_HOLLOW);
                        for i in 1..pts.len() - 1 {
                            let mid = ((pts[i].0 + pts[i + 1].0) / 2.0, (pts[i].1 + pts[i + 1].1) / 2.0);
                            s.AddQuadraticBezier(&D2D1_QUADRATIC_BEZIER_SEGMENT { point1: v(pts[i]), point2: v(mid) });
                        }
                        s.AddLine(v(pts[pts.len() - 1]));
                        s.EndFigure(D2D1_FIGURE_END_OPEN);
                    })?;
                    unsafe { dc.DrawGeometry(&g, &brush, *width as f32, stroke) };
                }
            }
        }
        Mark::Highlight { rect: r, color } => {
            let a = if color.a == 255 { 100 } else { color.a };
            unsafe { dc.FillRectangle(&rect(r), &c.brush(Color { a, ..*color })?) };
        }
        Mark::Text { at, text, size, color, background } => {
            let layout = text_layout(dw, text, *size as f32, false)?;
            let m = metrics(&layout)?;
            if let Some(bg) = background {
                let (px, py) = (*size as f32 * 0.4, *size as f32 * 0.2);
                let r = D2D_RECT_F {
                    left: at.0 as f32 - px,
                    top: at.1 as f32 - py,
                    right: at.0 as f32 + m.width + px,
                    bottom: at.1 as f32 + m.height + py,
                };
                let radius = ((m.height + 2.0 * py) / 2.0).min(*size as f32);
                unsafe { dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: radius, radiusY: radius }, &c.brush(*bg)?) };
            }
            unsafe { dc.DrawTextLayout(v(*at), &layout, &c.brush(*color)?, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT) };
        }
        Mark::Callout { at, number, color, size } => {
            let r = (*size as f32 / 2.0).max(4.0);
            let e = D2D1_ELLIPSE { point: v(*at), radiusX: r, radiusY: r };
            let ink = ink_on(*color);
            unsafe {
                dc.FillEllipse(&e, &c.brush(*color)?);
                dc.DrawEllipse(&e, &c.brush(Color { r: 255, g: 255, b: 255, a: 230 })?, (r * 0.12).max(1.0), None);
            }
            let layout = text_layout(dw, &number.to_string(), r * 1.1, true)?;
            unsafe {
                layout.SetMaxWidth(r * 2.0)?;
                layout.SetMaxHeight(r * 2.0)?;
                layout.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
                layout.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
                dc.DrawTextLayout(v((at.0 - r as f64, at.1 - r as f64)), &layout, &c.brush(ink)?, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
        }
        Mark::Magnify { at, source, radius, zoom } => {
            let Some((crop, x0, y0)) = lens else { return Ok(()) };
            let zoom = zoom.max(1.0) as f32;
            let bmp = c.bitmap(crop)?;
            let props = D2D1_BITMAP_BRUSH_PROPERTIES1 {
                extendModeX: D2D1_EXTEND_MODE_CLAMP,
                extendModeY: D2D1_EXTEND_MODE_CLAMP,
                interpolationMode: D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC,
            };
            let brush = unsafe { dc.CreateBitmapBrush(&bmp, Some(&props), None)? };
            let tx = at.0 as f32 + (*x0 as f32 - source.0 as f32) * zoom;
            let ty = at.1 as f32 + (*y0 as f32 - source.1 as f32) * zoom;
            let r = *radius as f32;
            unsafe {
                brush.SetTransform(&Matrix3x2 { M11: zoom, M12: 0.0, M21: 0.0, M22: zoom, M31: tx, M32: ty });
                let e = D2D1_ELLIPSE { point: v(*at), radiusX: r, radiusY: r };
                dc.FillEllipse(&e, &brush);
                let ring = (r * 0.04).max(2.0);
                dc.DrawEllipse(&e, &c.brush(Color { r: 255, g: 255, b: 255, a: 255 })?, ring, None);
                let outer = D2D1_ELLIPSE { point: v(*at), radiusX: r + ring / 2.0, radiusY: r + ring / 2.0 };
                dc.DrawEllipse(&outer, &c.brush(Color { r: 0, g: 0, b: 0, a: 90 })?, 1.0, None);
            }
        }
    }
    Ok(())
}

/// One picture placed in a collage, already scaled and cropped to its cell.
pub struct Cell {
    pub img: Img,
    pub x: f32,
    pub y: f32,
}

pub fn collage(background: &Img, cells: &[Cell], radius: f32) -> OpResult<Img> {
    render(background, 0, &mut |c| {
        unsafe { c.dc.DrawBitmap(&c.src, None, 1.0, D2D1_INTERPOLATION_MODE_LINEAR, None, None) };
        c.image_space();
        for cell in cells {
            let (w, h) = (cell.img.w as f32, cell.img.h as f32);
            // skip cells that don't touch this tile
            if cell.x > c.x + c.w || cell.y > c.y + c.h || cell.x + w < c.x || cell.y + h < c.y {
                continue;
            }
            let bmp = c.bitmap(&cell.img)?;
            let r = D2D_RECT_F { left: cell.x, top: cell.y, right: cell.x + w, bottom: cell.y + h };
            unsafe {
                if radius > 0.0 {
                    let props = D2D1_BITMAP_BRUSH_PROPERTIES1 {
                        extendModeX: D2D1_EXTEND_MODE_CLAMP,
                        extendModeY: D2D1_EXTEND_MODE_CLAMP,
                        interpolationMode: D2D1_INTERPOLATION_MODE_LINEAR,
                    };
                    let brush = c.dc.CreateBitmapBrush(&bmp, Some(&props), None)?;
                    brush.SetTransform(&Matrix3x2::translation(cell.x, cell.y));
                    let rad = radius.min(w / 2.0).min(h / 2.0);
                    c.dc.FillRoundedRectangle(&D2D1_ROUNDED_RECT { rect: r, radiusX: rad, radiusY: rad }, &brush);
                } else {
                    c.dc.DrawBitmap(&bmp, Some(&r), 1.0, D2D1_INTERPOLATION_MODE_LINEAR, None, None);
                }
            }
        }
        Ok(())
    })
}
