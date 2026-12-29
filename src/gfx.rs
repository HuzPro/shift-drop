//! Direct2D on a D3D11 device, drawing into per-pixel-alpha layered windows, plus the pieces of
//! the glass look: a frosted, refracted copy of whatever is behind a window.

use std::cell::{Cell, RefCell};
use std::ffi::c_void;

use windows::Win32::Foundation::{COLORREF, HMODULE, HWND, POINT, RECT, SIZE};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP};
use windows::Win32::Graphics::Direct3D11::{D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11CreateDevice, ID3D11Device};
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::{ULW_ALPHA, UpdateLayeredWindow};
use windows::core::{Interface, PCWSTR, Result};
use windows_numerics::{Matrix3x2, Vector2};

pub struct Gfx {
    pub factory: ID2D1Factory1,
    pub dwrite: IDWriteFactory,
    pub dc: ID2D1DeviceContext,
}

thread_local! {
    static GFX: RefCell<Option<std::rc::Rc<Gfx>>> = const { RefCell::new(None) };
    static GFX_GEN: Cell<u64> = const { Cell::new(0) };
}

impl Gfx {
    fn create() -> Result<Gfx> {
        unsafe {
            let mut d3d: Option<ID3D11Device> = None;
            let mut last = Ok(());
            for driver in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
                last = D3D11CreateDevice(
                    None,
                    driver,
                    HMODULE::default(),
                    D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                    None,
                    D3D11_SDK_VERSION,
                    Some(&mut d3d),
                    None,
                    None,
                );
                if last.is_ok() {
                    break;
                }
            }
            last?;
            let dxgi: IDXGIDevice = d3d.unwrap().cast()?;
            let factory: ID2D1Factory1 = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let device = factory.CreateDevice(&dxgi)?;
            let dc = device.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            dc.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            let dwrite = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            Ok(Gfx { factory, dwrite, dc })
        }
    }

    /// The UI thread's renderer, created on first use and recreated after a device loss.
    pub fn get() -> Result<std::rc::Rc<Gfx>> {
        GFX.with(|g| {
            let mut g = g.borrow_mut();
            if g.is_none() {
                *g = Some(std::rc::Rc::new(Gfx::create()?));
            }
            Ok(g.as_ref().unwrap().clone())
        })
    }

    pub fn lost() {
        GFX.with(|g| *g.borrow_mut() = None);
        GFX_GEN.with(|n| n.set(n.get().wrapping_add(1)));
    }

    pub fn generation() -> u64 {
        GFX_GEN.with(Cell::get)
    }

    pub fn solid(&self, c: D2D1_COLOR_F) -> Result<ID2D1SolidColorBrush> {
        unsafe { self.dc.CreateSolidColorBrush(&c, None) }
    }

    pub fn linear(&self, from: Vector2, to: Vector2, stops: &[(f32, D2D1_COLOR_F)]) -> Result<ID2D1LinearGradientBrush> {
        unsafe {
            let stops: Vec<D2D1_GRADIENT_STOP> = stops.iter().map(|&(position, color)| D2D1_GRADIENT_STOP { position, color }).collect();
            let rt: &ID2D1RenderTarget = &self.dc;
            let coll = rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)?;
            self.dc.CreateLinearGradientBrush(
                &D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: from, endPoint: to },
                None,
                &coll,
            )
        }
    }

    pub fn radial(&self, center: Vector2, r: f32, stops: &[(f32, D2D1_COLOR_F)]) -> Result<ID2D1RadialGradientBrush> {
        unsafe {
            let stops: Vec<D2D1_GRADIENT_STOP> = stops.iter().map(|&(position, color)| D2D1_GRADIENT_STOP { position, color }).collect();
            let rt: &ID2D1RenderTarget = &self.dc;
            let coll = rt.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)?;
            self.dc.CreateRadialGradientBrush(
                &D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                    center,
                    gradientOriginOffset: Vector2 { X: 0.0, Y: 0.0 },
                    radiusX: r,
                    radiusY: r,
                },
                None,
                &coll,
            )
        }
    }

    pub fn round_stroke(&self) -> Result<ID2D1StrokeStyle> {
        unsafe {
            let props = D2D1_STROKE_STYLE_PROPERTIES {
                startCap: D2D1_CAP_STYLE_ROUND,
                endCap: D2D1_CAP_STYLE_ROUND,
                dashCap: D2D1_CAP_STYLE_ROUND,
                lineJoin: D2D1_LINE_JOIN_ROUND,
                miterLimit: 10.0,
                dashStyle: D2D1_DASH_STYLE_SOLID,
                dashOffset: 0.0,
            };
            let f: &ID2D1Factory = &self.factory;
            f.CreateStrokeStyle(&props, None)
        }
    }

    /// A text format; `family` falls back to Segoe UI when it isn't installed.
    pub fn font(&self, family: &str, size: f32, weight: DWRITE_FONT_WEIGHT) -> Result<IDWriteTextFormat> {
        unsafe {
            let fam: Vec<u16> = family.encode_utf16().chain(Some(0)).collect();
            let fmt = self.dwrite.CreateTextFormat(
                PCWSTR(fam.as_ptr()),
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size,
                windows::core::w!("en-us"),
            )?;
            fmt.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER)?;
            fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            fmt.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            Ok(fmt)
        }
    }

    /// Lays out `text` centred in a `w`x`h` box, optionally tracked out (letter spacing in DIPs).
    pub fn layout(&self, text: &str, fmt: &IDWriteTextFormat, w: f32, h: f32, tracking: f32) -> Result<IDWriteTextLayout> {
        unsafe {
            let t: Vec<u16> = text.encode_utf16().collect();
            let l = self.dwrite.CreateTextLayout(&t, fmt, w, h)?;
            if tracking != 0.0 {
                if let Ok(l1) = l.cast::<IDWriteTextLayout1>() {
                    let range = DWRITE_TEXT_RANGE { startPosition: 0, length: t.len() as u32 };
                    l1.SetCharacterSpacing(tracking / 2.0, tracking / 2.0, 0.0, range)?;
                }
            }
            if text.contains('\u{2026}') || w < 1e6 {
                let trim = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 };
                let sign = self.dwrite.CreateEllipsisTrimmingSign(fmt)?;
                l.SetTrimming(&trim, &sign)?;
            }
            Ok(l)
        }
    }

    pub fn text_width(&self, layout: &IDWriteTextLayout) -> f32 {
        unsafe {
            let mut m = DWRITE_TEXT_METRICS::default();
            let _ = layout.GetMetrics(&mut m);
            m.width
        }
    }

    pub fn effect(&self, id: &windows::core::GUID) -> Result<ID2D1Effect> {
        unsafe { self.dc.CreateEffect(id) }
    }

    /// A blank premultiplied BGRA bitmap the device context can draw into.
    pub fn target_bitmap(&self, w: u32, h: u32, gdi: bool) -> Result<ID2D1Bitmap1> {
        unsafe {
            let mut opts = D2D1_BITMAP_OPTIONS_TARGET;
            if gdi {
                opts |= D2D1_BITMAP_OPTIONS_GDI_COMPATIBLE;
            }
            self.dc.CreateBitmap(
                D2D_SIZE_U { width: w.max(1), height: h.max(1) },
                None,
                0,
                &D2D1_BITMAP_PROPERTIES1 {
                    pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                    dpiX: 96.0,
                    dpiY: 96.0,
                    bitmapOptions: opts,
                    colorContext: std::mem::ManuallyDrop::new(None),
                },
            )
        }
    }

    pub fn bitmap_from_rgba(&self, w: u32, h: u32, rgba: &[u8]) -> Result<ID2D1Bitmap1> {
        unsafe {
            self.dc.CreateBitmap(
                D2D_SIZE_U { width: w, height: h },
                Some(rgba.as_ptr() as *const c_void),
                w * 4,
                &D2D1_BITMAP_PROPERTIES1 {
                    pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_R8G8B8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                    dpiX: 96.0,
                    dpiY: 96.0,
                    bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
                    colorContext: std::mem::ManuallyDrop::new(None),
                },
            )
        }
    }

    /// Renders `draw` into a new bitmap of `w`x`h` pixels (identity transform, 96 DPI).
    pub fn render_to_bitmap(&self, w: u32, h: u32, draw: impl FnOnce(&ID2D1DeviceContext) -> Result<()>) -> Result<ID2D1Bitmap1> {
        unsafe {
            let bmp = self.target_bitmap(w, h, false)?;
            let old = self.dc.GetTarget().ok();
            let (mut dx, mut dy) = (0.0, 0.0);
            self.dc.GetDpi(&mut dx, &mut dy);
            self.dc.SetTarget(&bmp);
            self.dc.SetDpi(96.0, 96.0);
            self.dc.BeginDraw();
            self.dc.SetTransform(&Matrix3x2::identity());
            self.dc.Clear(Some(&rgba(0, 0, 0, 0.0)));
            let r = draw(&self.dc);
            let e = self.dc.EndDraw(None, None);
            self.dc.SetTarget(old.as_ref());
            self.dc.SetDpi(dx, dy);
            r?;
            e?;
            Ok(bmp)
        }
    }
}

pub fn rgba(r: u8, g: u8, b: u8, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: r as f32 / 255.0, g: g as f32 / 255.0, b: b as f32 / 255.0, a }
}

pub fn with_alpha(c: D2D1_COLOR_F, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { a: c.a * a, ..c }
}

pub fn v2(x: f32, y: f32) -> Vector2 {
    Vector2 { X: x, Y: y }
}

/// A topmost layered window we fully redraw every frame and hand to the compositor with
/// UpdateLayeredWindow. Fully transparent pixels let clicks and drops fall through.
pub struct Surface {
    pub hwnd: HWND,
    target: Option<(ID2D1Bitmap1, u32, u32)>,
}

impl Surface {
    pub fn new(hwnd: HWND) -> Surface {
        Surface { hwnd, target: None }
    }

    /// Draw a frame of `w`x`h` pixels at screen position `pos`. `scale` is the monitor's DPI / 96;
    /// `draw` works in DIPs.
    pub fn present(&mut self, pos: POINT, w: u32, h: u32, scale: f32, draw: impl FnOnce(&Gfx) -> Result<()>) -> Result<()> {
        let g = Gfx::get()?;
        let r = self.present_with(&g, pos, w, h, scale, draw);
        if let Err(e) = &r {
            if e.code() == windows::core::HRESULT(0x8899_000C_u32 as i32) {
                Gfx::lost();
                self.target = None;
            }
        }
        r
    }

    fn present_with(&mut self, g: &Gfx, pos: POINT, w: u32, h: u32, scale: f32, draw: impl FnOnce(&Gfx) -> Result<()>) -> Result<()> {
        unsafe {
            if !matches!(&self.target, Some((_, tw, th)) if *tw == w && *th == h) {
                self.target = Some((g.target_bitmap(w, h, true)?, w, h));
            }
            let bmp = &self.target.as_ref().unwrap().0;
            let dc = &g.dc;
            dc.SetTarget(bmp);
            dc.SetDpi(96.0 * scale, 96.0 * scale);
            dc.BeginDraw();
            dc.SetTransform(&Matrix3x2::identity());
            dc.Clear(Some(&rgba(0, 0, 0, 0.0)));
            let drawn = draw(g);
            let interop: ID2D1GdiInteropRenderTarget = dc.cast()?;
            let shown = match interop.GetDC(D2D1_DC_INITIALIZE_MODE_COPY) {
                Ok(hdc) => {
                    let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
                    let size = SIZE { cx: w as i32, cy: h as i32 };
                    let src = POINT { x: 0, y: 0 };
                    let r = UpdateLayeredWindow(self.hwnd, None, Some(&pos), Some(&size), Some(hdc), Some(&src), COLORREF(0), Some(&blend), ULW_ALPHA);
                    let _ = interop.ReleaseDC(None);
                    r
                }
                Err(e) => Err(e),
            };
            let ended = dc.EndDraw(None, None);
            dc.SetTarget(None);
            drawn?;
            ended?;
            shown
        }
    }
}

/// Copies the screen pixels in `r` (physical, virtual-screen coordinates) into a bitmap.
pub fn capture_screen(r: RECT) -> Result<ID2D1Bitmap1> {
    let g = Gfx::get()?;
    let (w, h) = ((r.right - r.left).max(1), (r.bottom - r.top).max(1));
    unsafe {
        let screen = GetDC(None);
        let mem = CreateCompatibleDC(Some(screen));
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let dib = CreateDIBSection(Some(screen), &bmi, DIB_RGB_COLORS, &mut bits, None, 0)?;
        let old = SelectObject(mem, dib.into());
        let blit = BitBlt(mem, 0, 0, w, h, Some(screen), r.left, r.top, SRCCOPY | CAPTUREBLT);
        let px = std::slice::from_raw_parts_mut(bits as *mut u8, (w * h * 4) as usize);
        for p in px.chunks_exact_mut(4) {
            p[3] = 255;
        }
        let bmp = g.dc.CreateBitmap(
            D2D_SIZE_U { width: w as u32, height: h as u32 },
            Some(bits),
            (w * 4) as u32,
            &D2D1_BITMAP_PROPERTIES1 {
                pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
                dpiX: 96.0,
                dpiY: 96.0,
                bitmapOptions: D2D1_BITMAP_OPTIONS_NONE,
                colorContext: std::mem::ManuallyDrop::new(None),
            },
        );
        SelectObject(mem, old);
        let _ = DeleteObject(dib.into());
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
        blit?;
        bmp
    }
}

fn set_f32(e: &ID2D1Effect, idx: u32, v: f32) -> Result<()> {
    unsafe { e.SetValue(idx, D2D1_PROPERTY_TYPE_FLOAT, &v.to_le_bytes()) }
}

fn set_u32(e: &ID2D1Effect, idx: u32, v: u32) -> Result<()> {
    unsafe { e.SetValue(idx, D2D1_PROPERTY_TYPE_ENUM, &v.to_le_bytes()) }
}

/// Frosted glass: `bg` bent by `displacement` (a lens map, see `lens_map`), blurred and
/// saturated, rendered once into a bitmap the size of `bg`.
pub fn frost(bg: &ID2D1Bitmap1, displacement: Option<&ID2D1Bitmap1>, lens_px: f32, blur_px: f32, saturation: f32) -> Result<ID2D1Bitmap1> {
    let g = Gfx::get()?;
    unsafe {
        let size = bg.GetPixelSize();
        let mut img: ID2D1Image = bg.cast()?;
        if let Some(d) = displacement {
            let e = g.effect(&CLSID_D2D1DisplacementMap)?;
            e.SetInput(0, &img, true);
            e.SetInput(1, &d.cast::<ID2D1Image>()?, true);
            set_f32(&e, D2D1_DISPLACEMENTMAP_PROP_SCALE.0 as u32, lens_px * 2.0)?;
            set_u32(&e, D2D1_DISPLACEMENTMAP_PROP_X_CHANNEL_SELECT.0 as u32, D2D1_CHANNEL_SELECTOR_R.0 as u32)?;
            set_u32(&e, D2D1_DISPLACEMENTMAP_PROP_Y_CHANNEL_SELECT.0 as u32, D2D1_CHANNEL_SELECTOR_G.0 as u32)?;
            img = e.GetOutput()?;
        }
        let blur = g.effect(&CLSID_D2D1GaussianBlur)?;
        blur.SetInput(0, &img, true);
        set_f32(&blur, D2D1_GAUSSIANBLUR_PROP_STANDARD_DEVIATION.0 as u32, blur_px)?;
        set_u32(&blur, D2D1_GAUSSIANBLUR_PROP_BORDER_MODE.0 as u32, D2D1_BORDER_MODE_HARD.0 as u32)?;
        set_u32(&blur, D2D1_GAUSSIANBLUR_PROP_OPTIMIZATION.0 as u32, D2D1_GAUSSIANBLUR_OPTIMIZATION_QUALITY.0 as u32)?;
        let sat = g.effect(&CLSID_D2D1Saturation)?;
        sat.SetInput(0, &blur.GetOutput()?, true);
        set_f32(&sat, D2D1_SATURATION_PROP_SATURATION.0 as u32, saturation)?;
        let out = sat.GetOutput()?;
        g.render_to_bitmap(size.width, size.height, |dc| {
            dc.DrawImage(&out, None, None, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER);
            Ok(())
        })
    }
}

/// A soft drop shadow of `shape` (drawn by `draw_shape` in white), as a bitmap the size of the
/// window, already offset and coloured.
pub fn shadow(w: u32, h: u32, blur_px: f32, dy: f32, color: D2D1_COLOR_F, draw_shape: impl FnOnce(&ID2D1DeviceContext) -> Result<()>) -> Result<ID2D1Bitmap1> {
    let g = Gfx::get()?;
    let mask = g.render_to_bitmap(w, h, draw_shape)?;
    unsafe {
        let e = g.effect(&CLSID_D2D1Shadow)?;
        e.SetInput(0, &mask.cast::<ID2D1Image>()?, true);
        set_f32(&e, D2D1_SHADOW_PROP_BLUR_STANDARD_DEVIATION.0 as u32, blur_px)?;
        let c = [color.r, color.g, color.b, color.a];
        let bytes: Vec<u8> = c.iter().flat_map(|f| f.to_le_bytes()).collect();
        e.SetValue(D2D1_SHADOW_PROP_COLOR.0 as u32, D2D1_PROPERTY_TYPE_VECTOR4, &bytes)?;
        let out = e.GetOutput()?;
        g.render_to_bitmap(w, h, |dc| {
            dc.DrawImage(&out, Some(&v2(0.0, dy)), None, D2D1_INTERPOLATION_MODE_LINEAR, D2D1_COMPOSITE_MODE_SOURCE_OVER);
            Ok(())
        })
    }
}

/// Builds a displacement map for a ring of glass centred in a `size`x`size` bitmap: pixels within
/// `band` of the outer radius `ro` or the inner radius `ri` sample from further inside the glass,
/// so the background bulges at the rims like a thick lens. All values in pixels.
pub fn lens_map(size: u32, ro: f32, ri: f32, band: f32) -> Result<ID2D1Bitmap1> {
    let c = size as f32 / 2.0;
    let mut px = vec![0u8; (size * size * 4) as usize];
    for y in 0..size {
        for x in 0..size {
            let (dx, dy) = (x as f32 + 0.5 - c, y as f32 + 0.5 - c);
            let r = (dx * dx + dy * dy).sqrt().max(1e-3);
            let (ux, uy) = (dx / r, dy / r);
            let mut sx = 0.0;
            let mut sy = 0.0;
            if r <= ro && r >= ri {
                let d_out = ro - r;
                let d_in = r - ri;
                if d_out < band {
                    let t = 1.0 - d_out / band;
                    let m = t * t;
                    sx -= ux * m;
                    sy -= uy * m;
                }
                if ri > 0.0 && d_in < band {
                    let t = 1.0 - d_in / band;
                    let m = t * t;
                    sx += ux * m;
                    sy += uy * m;
                }
            }
            let i = ((y * size + x) * 4) as usize;
            px[i] = ((0.5 + sx * 0.5).clamp(0.0, 1.0) * 255.0) as u8;
            px[i + 1] = ((0.5 + sy * 0.5).clamp(0.0, 1.0) * 255.0) as u8;
            px[i + 2] = 128;
            px[i + 3] = 255;
        }
    }
    Gfx::get()?.bitmap_from_rgba(size, size, &px)
}
