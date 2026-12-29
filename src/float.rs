//! The Float shelf: a glass tray on the edge of the screen that holds files so you can drag them
//! into another app later. Drop files onto it to add more; drag a tile (or "All") back out.

use std::cell::RefCell;
use std::path::PathBuf;
use std::time::Instant;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, POINTL, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::{DeleteObject, GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, IDataObject};
use windows::Win32::System::Ole::*;
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{HSTRING, Ref, Result, implement, w};
use windows_numerics::Matrix3x2;

use crate::gfx::{self, Gfx, Surface, rgba, v2, with_alpha};
use crate::theme::Palette;

const W: f32 = 112.0;
const TILE: f32 = 88.0;
const HEAD: f32 = 36.0;
const FOOT: f32 = 44.0;
const M: f32 = 22.0;
const MAX: usize = 7;
const WM_FRAME: u32 = WM_APP + 12;

struct Item {
    path: PathBuf,
    name: String,
    icon: Option<ID2D1Bitmap1>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Spot {
    Tile(usize),
    Remove(usize),
    All,
    Close,
    Grip,
}

struct Shelf {
    hwnd: HWND,
    surface: Surface,
    items: Vec<Item>,
    shown: Option<Instant>,
    pos: POINT,
    scale: f32,
    glass: Option<ID2D1Bitmap1>,
    shadow: Option<ID2D1Bitmap1>,
    hover: Option<Spot>,
    palette: Palette,
    press: Option<(Spot, POINT)>,
    drop_hot: bool,
}

thread_local! {
    static SHELF: RefCell<Option<Shelf>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut Shelf) -> R) -> Option<R> {
    SHELF.with(|c| c.try_borrow_mut().ok().and_then(|mut c| c.as_mut().map(f)))
}

pub fn init() -> Result<()> {
    unsafe {
        let inst = windows::Win32::System::LibraryLoader::GetModuleHandleW(None)?;
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: inst.into(),
            lpszClassName: w!("ShiftDropShelf"),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        };
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("ShiftDropShelf"),
            w!("ShiftDrop shelf"),
            WS_POPUP,
            0,
            0,
            1,
            1,
            None,
            None,
            Some(inst.into()),
            None,
        )?;
        let target: IDropTarget = ShelfTarget.into();
        RegisterDragDrop(hwnd, &target)?;
        SHELF.with(|c| {
            *c.borrow_mut() = Some(Shelf {
                hwnd,
                surface: Surface::new(hwnd),
                items: vec![],
                shown: None,
                pos: POINT::default(),
                scale: 1.0,
                glass: None,
                shadow: None,
                hover: None,
                palette: crate::theme::palette(&Default::default()),
                press: None,
                drop_hot: false,
            })
        });
        Ok(())
    }
}

fn icon_for(path: &std::path::Path, px: i32) -> Option<ID2D1Bitmap1> {
    unsafe {
        let item: IShellItemImageFactory = SHCreateItemFromParsingName(&HSTRING::from(path.as_os_str()), None).ok()?;
        let hbmp = item.GetImage(SIZE { cx: px, cy: px }, SIIGBF_BIGGERSIZEOK).ok()?;
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
        let bmp = wic.CreateBitmapFromHBITMAP(hbmp, windows::Win32::Graphics::Gdi::HPALETTE::default(), WICBitmapUsePremultipliedAlpha).ok();
        let _ = DeleteObject(hbmp.into());
        let conv = wic.CreateFormatConverter().ok()?;
        conv.Initialize(&bmp?, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom).ok()?;
        Gfx::get().ok()?.dc.CreateBitmapFromWicBitmap(&conv, None).ok()
    }
}

fn height(n: usize) -> f32 {
    HEAD + TILE * n.clamp(1, MAX) as f32 + FOOT
}

fn scale_at(p: POINT) -> (f32, RECT) {
    unsafe {
        let mon = MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST);
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(mon, &mut mi);
        (dx as f32 / 96.0, mi.rcWork)
    }
}

/// Refreshes the shelf's theme and backdrop when appearance settings or Windows theme change.
pub fn refresh_theme() {
    let palette = crate::theme::palette(&crate::app::settings());
    let hwnd = with(|s| {
        s.palette = palette;
        if s.shown.is_some() {
            refresh_glass(s);
            Some(s.hwnd)
        } else {
            None
        }
    })
    .flatten();
    if let Some(h) = hwnd {
        unsafe {
            let _ = PostMessageW(Some(h), WM_FRAME, WPARAM(0), LPARAM(0));
        }
    }
}

/// Adds files and shows the shelf on the right edge of the screen near `anchor`.
pub fn add(files: Vec<PathBuf>, anchor: POINT) {
    let palette = crate::theme::palette(&crate::app::settings());
    let hwnd = with(|s| {
        s.palette = palette;
        if s.shown.is_none() {
            s.scale = scale_at(anchor).0;
        }
        for f in files {
            if s.items.iter().any(|i| i.path.to_string_lossy().eq_ignore_ascii_case(&f.to_string_lossy())) {
                continue;
            }
            let name = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let icon = icon_for(&f, (48.0 * s.scale.max(1.0)) as i32);
            s.items.push(Item { path: f, name, icon });
        }
        while s.items.len() > MAX {
            s.items.remove(0);
        }
        if s.shown.is_none() {
            place(s, anchor);
        } else {
            resize(s);
        }
        s.hwnd
    });
    if let Some(h) = hwnd {
        unsafe {
            let _ = SetWindowPos(h, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
            let _ = PostMessageW(Some(h), WM_FRAME, WPARAM(0), LPARAM(0));
        }
    }
}

fn place(s: &mut Shelf, anchor: POINT) {
    let (scale, work) = scale_at(anchor);
    s.scale = scale;
    let wpx = ((W + 2.0 * M) * s.scale) as i32;
    let hpx = ((height(s.items.len()) + 2.0 * M) * s.scale) as i32;
    s.pos = POINT { x: work.right - wpx + (6.0 * s.scale) as i32, y: work.top + (work.bottom - work.top - hpx) / 2 };
    s.shown = Some(Instant::now());
    refresh_glass(s);
}

fn resize(s: &mut Shelf) {
    let (w0, h0) = size_px(s);
    let mid = POINT { x: s.pos.x + w0 as i32 / 2, y: s.pos.y + h0 as i32 / 2 };
    let (scale, work) = scale_at(mid);
    if (scale - s.scale).abs() > 0.01 {
        s.scale = scale;
        let px = (48.0 * s.scale.max(1.0)) as i32;
        for it in &mut s.items {
            it.icon = icon_for(&it.path, px);
        }
    }
    let (wpx, hpx) = size_px(s);
    let max_x = (work.right - wpx as i32 + (6.0 * s.scale) as i32).max(work.left);
    let max_y = (work.bottom - hpx as i32).max(work.top);
    s.pos.x = s.pos.x.clamp(work.left - (6.0 * s.scale) as i32, max_x);
    s.pos.y = s.pos.y.clamp(work.top, max_y);
    refresh_glass(s);
}

fn size_px(s: &Shelf) -> (u32, u32) {
    (((W + 2.0 * M) * s.scale).ceil() as u32, ((height(s.items.len()) + 2.0 * M) * s.scale).ceil() as u32)
}

/// Re-grabs the backdrop (the shelf hides for a moment so it doesn't capture itself).
fn refresh_glass(s: &mut Shelf) {
    let (w, h) = size_px(s);
    unsafe {
        let visible = IsWindowVisible(s.hwnd).as_bool();
        if visible {
            let _ = ShowWindow(s.hwnd, SW_HIDE);
            let _ = DwmFlush();
        }
        let r = RECT { left: s.pos.x, top: s.pos.y, right: s.pos.x + w as i32, bottom: s.pos.y + h as i32 };
        s.glass = gfx::capture_screen(r).and_then(|bg| gfx::frost(&bg, None, 0.0, 16.0 * s.scale, 1.6)).ok();
        if visible {
            let _ = ShowWindow(s.hwnd, SW_SHOWNA);
        }
    }
    let sc = s.scale;
    let ht = height(s.items.len());
    s.shadow = gfx::shadow(w, h, 14.0 * sc, 6.0 * sc, s.palette.shadow, |dc| unsafe {
        let white = dc.CreateSolidColorBrush(&rgba(255, 255, 255, 1.0), None)?;
        let rr = D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: M * sc, top: M * sc, right: (M + W) * sc, bottom: (M + ht) * sc }, radiusX: 22.0 * sc, radiusY: 22.0 * sc };
        dc.FillRoundedRectangle(&rr, &white);
        Ok(())
    })
    .ok();
}

fn hide() {
    with(|s| {
        s.items.clear();
        s.shown = None;
        s.glass = None;
        s.shadow = None;
        unsafe {
            let _ = ShowWindow(s.hwnd, SW_HIDE);
        }
    });
}

fn tile_rect(i: usize) -> D2D_RECT_F {
    let top = M + HEAD + TILE * i as f32;
    D2D_RECT_F { left: M + 10.0, top: top + 2.0, right: M + W - 10.0, bottom: top + TILE - 4.0 }
}

fn spot_at(s: &Shelf, screen: POINT) -> Option<Spot> {
    let x = (screen.x - s.pos.x) as f32 / s.scale;
    let y = (screen.y - s.pos.y) as f32 / s.scale;
    let inside = |r: D2D_RECT_F| x >= r.left && x <= r.right && y >= r.top && y <= r.bottom;
    if inside(D2D_RECT_F { left: M + W - 32.0, top: M + 6.0, right: M + W - 8.0, bottom: M + 30.0 }) {
        return Some(Spot::Close);
    }
    if inside(D2D_RECT_F { left: M, top: M, right: M + W, bottom: M + HEAD }) {
        return Some(Spot::Grip);
    }
    for i in 0..s.items.len() {
        let r = tile_rect(i);
        if inside(D2D_RECT_F { left: r.right - 22.0, top: r.top, right: r.right, bottom: r.top + 22.0 }) {
            return Some(Spot::Remove(i));
        }
        if inside(r) {
            return Some(Spot::Tile(i));
        }
    }
    let foot = M + HEAD + TILE * s.items.len().clamp(1, MAX) as f32;
    if inside(D2D_RECT_F { left: M + 10.0, top: foot + 4.0, right: M + W - 10.0, bottom: foot + FOOT - 8.0 }) {
        return Some(Spot::All);
    }
    None
}

fn render() {
    SHELF.with(|cell| {
        let Ok(mut b) = cell.try_borrow_mut() else { return };
        let Some(s) = b.as_mut() else { return };
        if s.shown.is_none() {
            return;
        }
        let before = s.items.len();
        s.items.retain(|i| i.path.exists());
        if s.items.is_empty() {
            s.shown = None;
            s.glass = None;
            s.shadow = None;
            unsafe {
                let _ = ShowWindow(s.hwnd, SW_HIDE);
            }
            return;
        }
        if s.items.len() != before {
            resize(s);
        }
        let (w, h) = size_px(s);
        let (pos, scale) = (s.pos, s.scale);
        let mut surface = std::mem::replace(&mut s.surface, Surface::new(s.hwnd));
        let r = surface.present(pos, w, h, scale, |g| draw(g, s));
        s.surface = surface;
        if let Err(e) = r {
            crate::log::write(&format!("shelf frame: {e}"));
        }
    });
}

fn draw(g: &Gfx, s: &Shelf) -> Result<()> {
    let dc = &g.dc;
    let p = &s.palette;
    let ht = height(s.items.len());
    unsafe {
        let full = D2D_RECT_F { left: 0.0, top: 0.0, right: W + 2.0 * M, bottom: ht + 2.0 * M };
        if let Some(sh) = &s.shadow {
            dc.DrawBitmap(sh, Some(&full), 1.0, D2D1_INTERPOLATION_MODE_LINEAR, None, None);
        }
        let body = D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: M, top: M, right: M + W, bottom: M + ht }, radiusX: 22.0, radiusY: 22.0 };
        let geo = g.factory.CreateRoundedRectangleGeometry(&body)?;
        let layer = D2D1_LAYER_PARAMETERS1 {
            contentBounds: full,
            geometricMask: std::mem::ManuallyDrop::new(Some(geo.into())),
            maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            maskTransform: Matrix3x2::identity(),
            opacity: 1.0,
            opacityBrush: std::mem::ManuallyDrop::new(None),
            layerOptions: D2D1_LAYER_OPTIONS1_NONE,
        };
        dc.PushLayer(&layer, None);
        match &s.glass {
            Some(gl) => dc.DrawBitmap(gl, Some(&full), 1.0, D2D1_INTERPOLATION_MODE_LINEAR, None, None),
            None => dc.FillRectangle(&full, &g.solid(if p.dark { rgba(30, 30, 34, 0.94) } else { rgba(246, 244, 242, 0.96) })?),
        }
        let tint = if p.dark { rgba(22, 22, 26, 0.62) } else { rgba(255, 255, 255, 0.62) };
        dc.FillRectangle(&full, &g.solid(tint)?);
        if s.drop_hot {
            dc.FillRectangle(&full, &g.solid(with_alpha(p.accent.1, 0.18))?);
        }
        dc.PopLayer();
        let rim = g.linear(v2(M, M), v2(M + W, M + ht), &[(0.0, p.rim_bright), (0.5, p.rim_dim), (1.0, with_alpha(p.rim_bright, 0.5))])?;
        dc.DrawRoundedRectangle(&body, &rim, 1.0, None);

        // header: grip dots and close
        let dim = g.solid(p.label_dim)?;
        for k in 0..3 {
            let x = M + 18.0 + k as f32 * 7.0;
            dc.FillEllipse(&D2D1_ELLIPSE { point: v2(x, M + 18.0), radiusX: 1.8, radiusY: 1.8 }, &dim);
        }
        let icons = g.font("Segoe Fluent Icons", 11.0, DWRITE_FONT_WEIGHT_NORMAL)?;
        if s.hover == Some(Spot::Close) {
            let c = D2D1_ELLIPSE { point: v2(M + W - 20.0, M + 18.0), radiusX: 11.0, radiusY: 11.0 };
            dc.FillEllipse(&c, &g.solid(if p.dark { rgba(255, 255, 255, 0.14) } else { rgba(0, 0, 0, 0.07) })?);
        }
        let x = g.layout("\u{E711}", &icons, 22.0, 22.0, 0.0)?;
        dc.DrawTextLayout(v2(M + W - 31.0, M + 7.0), &x, &g.solid(p.label)?, D2D1_DRAW_TEXT_OPTIONS_NONE);

        let name_fmt = g.font("Segoe UI Variable Small", 10.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
        let label = g.solid(p.label)?;
        for (i, it) in s.items.iter().enumerate() {
            let r = tile_rect(i);
            let hot = matches!(s.hover, Some(Spot::Tile(j)) | Some(Spot::Remove(j)) if j == i);
            if hot {
                let rr = D2D1_ROUNDED_RECT { rect: r, radiusX: 14.0, radiusY: 14.0 };
                dc.FillRoundedRectangle(&rr, &g.solid(if p.dark { rgba(255, 255, 255, 0.10) } else { rgba(255, 255, 255, 0.7) })?);
            }
            let cx = (r.left + r.right) / 2.0;
            if let Some(icon) = &it.icon {
                let ir = D2D_RECT_F { left: cx - 24.0, top: r.top + 8.0, right: cx + 24.0, bottom: r.top + 56.0 };
                dc.DrawBitmap(icon, Some(&ir), 1.0, D2D1_INTERPOLATION_MODE_HIGH_QUALITY_CUBIC, None, None);
            }
            let l = g.layout(&it.name, &name_fmt, r.right - r.left - 6.0, 14.0, 0.0)?;
            dc.DrawTextLayout(v2(r.left + 3.0, r.top + 61.0), &l, &label, D2D1_DRAW_TEXT_OPTIONS_NONE);
            if hot {
                let c = D2D1_ELLIPSE { point: v2(r.right - 11.0, r.top + 11.0), radiusX: 9.0, radiusY: 9.0 };
                let bg = if s.hover == Some(Spot::Remove(i)) { g.solid(p.danger)? } else { g.solid(if p.dark { rgba(60, 60, 66, 0.95) } else { rgba(255, 255, 255, 0.95) })? };
                dc.FillEllipse(&c, &bg);
                let small = g.font("Segoe Fluent Icons", 8.0, DWRITE_FONT_WEIGHT_NORMAL)?;
                let xl = g.layout("\u{E711}", &small, 18.0, 18.0, 0.0)?;
                let col = if s.hover == Some(Spot::Remove(i)) { rgba(255, 255, 255, 1.0) } else { p.label };
                dc.DrawTextLayout(v2(r.right - 20.0, r.top + 2.0), &xl, &g.solid(col)?, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
        }

        // "All" pill: drag every file at once
        let foot = M + HEAD + TILE * s.items.len().clamp(1, MAX) as f32;
        let pill = D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: M + 12.0, top: foot + 6.0, right: M + W - 12.0, bottom: foot + FOOT - 10.0 }, radiusX: 14.0, radiusY: 14.0 };
        let fill = g.linear(v2(0.0, foot), v2(0.0, foot + FOOT), &[(0.0, p.accent.0), (1.0, p.accent.1)])?;
        dc.FillRoundedRectangle(&pill, &fill);
        let af = g.font("Segoe UI Variable Small", 11.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
        let text = if s.items.len() == 1 { "Drag".to_string() } else { format!("Drag all {}", s.items.len()) };
        let al = g.layout(&text, &af, W - 24.0, FOOT - 16.0, 0.2)?;
        dc.DrawTextLayout(v2(M + 12.0, foot + 6.0), &al, &g.solid(p.on_accent)?, D2D1_DRAW_TEXT_OPTIONS_NONE);
    }
    Ok(())
}

/// Starts a real file drag of `paths` from the shelf; the shell supplies the drag image.
fn drag_out(paths: Vec<PathBuf>) {
    let hwnd = with(|s| s.hwnd).unwrap_or_default();
    unsafe {
        let pidls: Vec<*mut windows::Win32::UI::Shell::Common::ITEMIDLIST> =
            paths.iter().map(|p| ILCreateFromPathW(&HSTRING::from(p.as_os_str()))).filter(|p| !p.is_null()).collect();
        let consts: Vec<*const _> = pidls.iter().map(|p| *p as *const _).collect();
        let arr = SHCreateShellItemArrayFromIDLists(&consts);
        for p in pidls {
            ILFree(Some(p));
        }
        let Ok(arr) = arr else { return };
        let Ok(data) = arr.BindToHandler::<_, IDataObject>(None, &BHID_DataObject) else { return };
        let r = SHDoDragDrop(Some(hwnd), &data, None, DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK);
        // a move elsewhere takes the file off the shelf (render drops missing paths)
        let _ = r;
        let _ = PostMessageW(Some(hwnd), WM_FRAME, WPARAM(0), LPARAM(0));
    }
}

fn files_of(data: &IDataObject) -> Vec<PathBuf> {
    unsafe {
        let fmt = windows::Win32::System::Com::FORMATETC {
            cfFormat: CF_HDROP.0,
            ptd: std::ptr::null_mut(),
            dwAspect: windows::Win32::System::Com::DVASPECT_CONTENT.0,
            lindex: -1,
            tymed: windows::Win32::System::Com::TYMED_HGLOBAL.0 as u32,
        };
        let Ok(mut med) = data.GetData(&fmt) else { return vec![] };
        let p = windows::Win32::System::Memory::GlobalLock(med.u.hGlobal);
        let mut out = vec![];
        if !p.is_null() {
            let drop = HDROP(p);
            for i in 0..DragQueryFileW(drop, u32::MAX, None) {
                let len = DragQueryFileW(drop, i, None) as usize;
                let mut buf = vec![0u16; len + 1];
                DragQueryFileW(drop, i, Some(&mut buf));
                out.push(PathBuf::from(String::from_utf16_lossy(&buf[..len])));
            }
            let _ = windows::Win32::System::Memory::GlobalUnlock(med.u.hGlobal);
        }
        ReleaseStgMedium(&mut med);
        out
    }
}

#[implement(IDropTarget)]
struct ShelfTarget;

impl IDropTarget_Impl for ShelfTarget_Impl {
    fn DragEnter(&self, data: Ref<IDataObject>, _k: MODIFIERKEYS_FLAGS, _p: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        let ok = data.as_ref().map(|d| !files_of(d).is_empty()).unwrap_or(false);
        unsafe { *effect = if ok { DROPEFFECT_LINK } else { DROPEFFECT_NONE } };
        with(|s| s.drop_hot = ok);
        render();
        Ok(())
    }
    fn DragOver(&self, _k: MODIFIERKEYS_FLAGS, _p: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        let ok = with(|s| s.drop_hot).unwrap_or(false);
        unsafe { *effect = if ok { DROPEFFECT_LINK } else { DROPEFFECT_NONE } };
        Ok(())
    }
    fn DragLeave(&self) -> Result<()> {
        with(|s| s.drop_hot = false);
        render();
        Ok(())
    }
    fn Drop(&self, data: Ref<IDataObject>, _k: MODIFIERKEYS_FLAGS, p: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        let files = data.as_ref().map(files_of).unwrap_or_default();
        unsafe { *effect = if files.is_empty() { DROPEFFECT_NONE } else { DROPEFFECT_LINK } };
        with(|s| s.drop_hot = false);
        if !files.is_empty() {
            add(files, POINT { x: p.x, y: p.y });
        }
        Ok(())
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_FRAME => {
                render();
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let mut pt = POINT::default();
                let _ = GetCursorPos(&mut pt);
                let start = with(|s| {
                    let h = spot_at(s, pt);
                    let changed = s.hover != h;
                    s.hover = h;
                    // a press that has moved a few pixels becomes a drag
                    let drag = match s.press {
                        Some((spot, at)) if (pt.x - at.x).abs() + (pt.y - at.y).abs() > 6 => {
                            s.press = None;
                            match spot {
                                Spot::Tile(i) => s.items.get(i).map(|it| vec![it.path.clone()]),
                                Spot::All => Some(s.items.iter().map(|it| it.path.clone()).collect()),
                                _ => None,
                            }
                        }
                        _ => None,
                    };
                    (changed, drag)
                });
                let mut tme = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                let _ = TrackMouseEvent(&mut tme);
                match start {
                    Some((_, Some(paths))) => {
                        if GetCapture() == hwnd {
                            let _ = ReleaseCapture();
                        }
                        drag_out(paths);
                    }
                    Some((true, None)) => render(),
                    _ => {}
                }
                LRESULT(0)
            }
            0x02A3 => {
                with(|s| s.hover = None);
                render();
                LRESULT(0)
            }
            WM_CAPTURECHANGED => {
                with(|s| s.press = None);
                LRESULT(0)
            }
            WM_LBUTTONDOWN => {
                let mut pt = POINT::default();
                let _ = GetCursorPos(&mut pt);
                let spot = with(|s| spot_at(s, pt)).flatten();
                match spot {
                    Some(Spot::Grip) => {
                        let _ = ReleaseCapture();
                        SendMessageW(hwnd, WM_NCLBUTTONDOWN, Some(WPARAM(HTCAPTION as usize)), Some(LPARAM(0)));
                    }
                    Some(sp @ (Spot::Tile(_) | Spot::All)) => {
                        with(|s| s.press = Some((sp, pt)));
                        SetCapture(hwnd);
                    }
                    _ => {}
                }
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                if GetCapture() == hwnd {
                    let _ = ReleaseCapture();
                }
                let mut pt = POINT::default();
                let _ = GetCursorPos(&mut pt);
                let spot = with(|s| {
                    s.press = None;
                    spot_at(s, pt)
                })
                .flatten();
                match spot {
                    Some(Spot::Close) => hide(),
                    Some(Spot::Remove(i)) => {
                        with(|s| {
                            if i < s.items.len() {
                                s.items.remove(i);
                            }
                            resize(s);
                        });
                        render();
                    }
                    Some(Spot::Tile(i)) => {
                        if let Some(p) = with(|s| s.items.get(i).map(|it| it.path.clone())).flatten() {
                            crate::shell::reveal(&[p]);
                        }
                    }
                    _ => {}
                }
                LRESULT(0)
            }
            WM_WINDOWPOSCHANGED => {
                // moved by the grip: remember where, and re-frost the backdrop
                let wpos = &*(lp.0 as *const WINDOWPOS);
                if wpos.flags & SWP_NOMOVE == SET_WINDOW_POS_FLAGS(0) {
                    let moved = with(|s| {
                        let moved = s.pos.x != wpos.x || s.pos.y != wpos.y;
                        s.pos = POINT { x: wpos.x, y: wpos.y };
                        moved
                    })
                    .unwrap_or(false);
                    if moved {
                        let _ = SetTimer(Some(hwnd), 1, 250, None);
                    }
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_TIMER => {
                let _ = KillTimer(Some(hwnd), 1);
                with(resize);
                render();
                LRESULT(0)
            }
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}
