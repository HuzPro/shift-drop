//! The glass progress card that replaces the wheel after a drop: progress, then Show / Undo.

use std::cell::RefCell;
use std::sync::Arc;
use std::time::Instant;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Interface, Result, w};
use windows_numerics::Matrix3x2;

use crate::gfx::{self, Gfx, Surface, rgba, v2, with_alpha};
use crate::jobs::{Job, Snapshot};
use crate::theme::Palette;

const W: f32 = 344.0;
const H: f32 = 74.0;
const M: f32 = 30.0;
const R: f32 = 22.0;
const WM_FRAME: u32 = WM_APP + 11;
const TIMER_POLL: usize = 1;
const TIMER_SHOW: usize = 2;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Button {
    Cancel,
    Show,
    Undo,
    Details,
    Close,
}

struct Card {
    hwnd: HWND,
    surface: Surface,
    job: Option<Arc<Job>>,
    snap: Snapshot,
    shown: Option<Instant>,
    hiding: Option<Instant>,
    finished_at: Option<Instant>,
    pos: POINT,
    scale: f32,
    size_px: (u32, u32),
    glass: Option<ID2D1Bitmap1>,
    shadow: Option<ID2D1Bitmap1>,
    hover: Option<Button>,
    mouse_inside: bool,
    shown_fraction: f32,
    palette: Palette,
    note: Option<String>,
    last: Instant,
    pending: Option<(Arc<Job>, POINT, Palette)>,
}

thread_local! {
    static CARD: RefCell<Option<Card>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut Card) -> R) -> Option<R> {
    CARD.with(|c| c.try_borrow_mut().ok().and_then(|mut c| c.as_mut().map(f)))
}

pub fn init() -> Result<()> {
    unsafe {
        let inst = windows::Win32::System::LibraryLoader::GetModuleHandleW(None)?;
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: inst.into(),
            lpszClassName: w!("ShiftDropCard"),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        };
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("ShiftDropCard"),
            w!("ShiftDrop progress"),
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
        let now = Instant::now();
        CARD.with(|c| {
            *c.borrow_mut() = Some(Card {
                hwnd,
                surface: Surface::new(hwnd),
                job: None,
                snap: Snapshot::default(),
                shown: None,
                hiding: None,
                finished_at: None,
                pos: POINT::default(),
                scale: 1.0,
                size_px: (1, 1),
                glass: None,
                shadow: None,
                hover: None,
                mouse_inside: false,
                shown_fraction: 0.0,
                palette: crate::theme::palette(&Default::default()),
                note: None,
                last: now,
                pending: None,
            })
        });
        Ok(())
    }
}

/// Shows the card for `job`, centred on `anchor` (screen pixels), once the wheel has faded out so
/// the frosted backdrop doesn't capture it.
pub fn show(job: Arc<Job>, anchor: POINT, palette: Palette) {
    with(|c| {
        c.pending = Some((job, anchor, palette));
        unsafe { SetTimer(Some(c.hwnd), TIMER_SHOW, 200, None) };
    });
}

fn show_now(job: Arc<Job>, anchor: POINT, palette: Palette) {
    let hwnd = with(|c| {
        c.job = Some(job);
        c.snap = Snapshot::default();
        c.palette = palette;
        c.hover = None;
        c.mouse_inside = false;
        c.note = None;
        c.shown_fraction = 0.0;
        c.finished_at = None;
        c.hiding = None;
        unsafe {
            let mon = MonitorFromPoint(anchor, MONITOR_DEFAULTTONEAREST);
            let (mut dx, mut dy) = (96u32, 96u32);
            let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
            c.scale = dx as f32 / 96.0;
            let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(mon, &mut mi);
            let wpx = ((W + 2.0 * M) * c.scale).ceil() as i32;
            let hpx = ((H + 2.0 * M) * c.scale).ceil() as i32;
            let work = mi.rcWork;
            let x = (anchor.x - wpx / 2).clamp(work.left, (work.right - wpx).max(work.left));
            let y = (anchor.y - hpx / 2).clamp(work.top, (work.bottom - hpx).max(work.top));
            c.pos = POINT { x, y };
            c.size_px = (wpx as u32, hpx as u32);
            let r = RECT { left: x, top: y, right: x + wpx, bottom: y + hpx };
            if IsWindowVisible(c.hwnd).as_bool() {
                let _ = ShowWindow(c.hwnd, SW_HIDE);
                let _ = DwmFlush();
            }
            c.glass = gfx::capture_screen(r).and_then(|bg| gfx::frost(&bg, None, 0.0, 14.0 * c.scale, 1.7)).ok();
            let s = c.scale;
            let shadow_color = c.palette.shadow;
            c.shadow = gfx::shadow(wpx as u32, hpx as u32, 14.0 * s, 8.0 * s, shadow_color, |dc| {
                let white = dc.CreateSolidColorBrush(&rgba(255, 255, 255, 1.0), None)?;
                let rr = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F { left: M * s, top: M * s, right: (M + W) * s, bottom: (M + H) * s },
                    radiusX: R * s,
                    radiusY: R * s,
                };
                dc.FillRoundedRectangle(&rr, &white);
                Ok(())
            })
            .ok();
        }
        c.shown = Some(Instant::now());
        c.last = Instant::now();
        c.hwnd
    });
    if let Some(h) = hwnd {
        unsafe {
            let _ = SetWindowPos(h, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
            SetTimer(Some(h), TIMER_POLL, 80, None);
            let _ = PostMessageW(Some(h), WM_FRAME, WPARAM(0), LPARAM(0));
        }
    }
}

fn hide() {
    with(|c| {
        if c.hiding.is_none() && c.shown.is_some() {
            c.hiding = Some(Instant::now());
            unsafe {
                let _ = PostMessageW(Some(c.hwnd), WM_FRAME, WPARAM(0), LPARAM(0));
            }
        }
    });
}

fn ease(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

fn buttons(s: &Snapshot) -> Vec<(Button, &'static str)> {
    if !s.finished {
        return vec![(Button::Cancel, "\u{E711}")];
    }
    let mut v = vec![];
    if !s.failed.is_empty() {
        v.push((Button::Details, "Details"));
    }
    if !s.outputs.is_empty() && !s.undone {
        v.push((Button::Show, "Show"));
        v.push((Button::Undo, "Undo"));
    }
    if v.is_empty() {
        v.push((Button::Close, "\u{E711}"));
    }
    v
}

/// Button rectangles in DIPs, right-aligned.
fn button_rects(s: &Snapshot) -> Vec<(Button, &'static str, D2D_RECT_F)> {
    let mut x = M + W - 14.0;
    let cy = M + H / 2.0;
    buttons(s)
        .into_iter()
        .rev()
        .map(|(b, t)| {
            let w = if t.chars().count() == 1 { 30.0 } else { 14.0 + t.len() as f32 * 7.2 };
            let r = D2D_RECT_F { left: x - w, top: cy - 15.0, right: x, bottom: cy + 15.0 };
            x -= w + 8.0;
            (b, t, r)
        })
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect()
}

fn texts(s: &Snapshot) -> (String, String) {
    let n = s.total;
    let ok = s.done;
    let bad = s.failed.len();
    if !s.finished {
        let sub = if n <= 1 { "Working…".to_string() } else { format!("{ok} of {n} saved") };
        return (s.title.clone(), sub);
    }
    if s.undone {
        return ("Undone".into(), "The new files are in the Recycle Bin.".into());
    }
    if s.cancelled {
        return ("Cancelled".into(), if ok > 0 { format!("{ok} of {n} saved before stopping") } else { "Nothing was saved".into() });
    }
    if bad > 0 && ok == 0 {
        let reason = s.failed[0].1.clone();
        return (if n == 1 { "Couldn't do that".into() } else { format!("All {n} failed") }, reason);
    }
    if bad > 0 {
        return (format!("{ok} saved, {bad} failed"), s.failed[0].1.clone());
    }
    let name = match s.outputs.len() {
        1 => s.outputs[0].file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        k => format!("{k} files"),
    };
    let sub = if s.relocated { format!("Saved {name} to Downloads\\ShiftDrop") } else { format!("Saved {name}") };
    ("Done".into(), sub)
}

fn render() {
    let again = CARD.with(|cell| {
        let Ok(mut b) = cell.try_borrow_mut() else { return None };
        let c = b.as_mut()?;
        let now = Instant::now();
        let dt = now.duration_since(c.last).as_secs_f32().min(0.05);
        c.last = now;
        if let Some(j) = &c.job {
            c.snap = j.snapshot();
        }
        if c.snap.finished && c.finished_at.is_none() {
            c.finished_at = Some(now);
        }
        let target = if c.snap.finished { 1.0 } else { c.snap.fraction };
        c.shown_fraction += (target - c.shown_fraction) * (1.0 - (-dt / 0.12).exp());
        if let Some(h) = c.hiding {
            if now.duration_since(h).as_secs_f32() > 0.2 {
                c.shown = None;
                c.hiding = None;
                c.glass = None;
                c.shadow = None;
                unsafe {
                    let _ = KillTimer(Some(c.hwnd), TIMER_POLL);
                    let _ = ShowWindow(c.hwnd, SW_HIDE);
                }
                return None;
            }
        }
        if let (Some(f), false, None) = (c.finished_at, c.mouse_inside, c.hiding) {
            let linger = if c.snap.failed.is_empty() { 3.2 } else { 7.0 };
            if now.duration_since(f).as_secs_f32() > linger {
                c.hiding = Some(now);
            }
        }
        let (pos, (w, h), scale) = (c.pos, c.size_px, c.scale);
        let mut surface = std::mem::replace(&mut c.surface, Surface::new(c.hwnd));
        let r = surface.present(pos, w, h, scale, |g| draw(g, c, now));
        c.surface = surface;
        if let Err(e) = r {
            crate::log::write(&format!("card frame: {e}"));
        }
        let anim = c.shown.map(|s| now.duration_since(s).as_secs_f32() < 0.35).unwrap_or(false)
            || c.hiding.is_some()
            || (c.shown_fraction - target).abs() > 0.002;
        Some((c.hwnd, anim))
    });
    if let Some((h, true)) = again {
        unsafe {
            let _ = DwmFlush();
            let _ = PostMessageW(Some(h), WM_FRAME, WPARAM(0), LPARAM(0));
        }
    }
}

fn draw(g: &Gfx, c: &Card, now: Instant) -> Result<()> {
    let dc = &g.dc;
    let p = &c.palette;
    let Some(shown) = c.shown else { return Ok(()) };
    unsafe {
        let t = ease(now.duration_since(shown).as_secs_f32() / 0.3);
        let mut alpha = t;
        let mut s = 0.94 + 0.06 * t;
        if let Some(h) = c.hiding {
            let k = ease(now.duration_since(h).as_secs_f32() / 0.2);
            alpha *= 1.0 - k;
            s *= 1.0 - 0.04 * k;
        }
        let (tw, th) = (W + 2.0 * M, H + 2.0 * M);
        let centre = v2(tw / 2.0, th / 2.0);
        let m = Matrix3x2::scale_around(s, s, centre);
        let full = D2D_RECT_F { left: 0.0, top: 0.0, right: tw, bottom: th };
        let layer = D2D1_LAYER_PARAMETERS1 {
            contentBounds: full,
            geometricMask: std::mem::ManuallyDrop::new(None),
            maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            maskTransform: Matrix3x2::identity(),
            opacity: alpha,
            opacityBrush: std::mem::ManuallyDrop::new(None),
            layerOptions: D2D1_LAYER_OPTIONS1_NONE,
        };
        dc.PushLayer(&layer, None);
        if let Some(sh) = &c.shadow {
            dc.SetTransform(&m);
            dc.DrawBitmap(sh, Some(&full), 1.0, D2D1_INTERPOLATION_MODE_LINEAR, None, None);
        }
        let body = D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left: M, top: M, right: M + W, bottom: M + H }, radiusX: R, radiusY: R };
        let geo = g.factory.CreateRoundedRectangleGeometry(&body)?;
        dc.SetTransform(&Matrix3x2::identity());
        let mask = D2D1_LAYER_PARAMETERS1 {
            contentBounds: full,
            geometricMask: std::mem::ManuallyDrop::new(Some(geo.clone().into())),
            maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            maskTransform: m,
            opacity: 1.0,
            opacityBrush: std::mem::ManuallyDrop::new(None),
            layerOptions: D2D1_LAYER_OPTIONS1_NONE,
        };
        dc.PushLayer(&mask, None);
        match &c.glass {
            Some(gl) => dc.DrawBitmap(gl, Some(&full), 1.0, D2D1_INTERPOLATION_MODE_LINEAR, None, None),
            None => dc.FillRectangle(&full, &g.solid(if p.dark { rgba(30, 30, 34, 0.94) } else { rgba(246, 244, 242, 0.96) })?),
        }
        dc.FillRectangle(&full, &g.solid(if p.dark { rgba(22, 22, 26, 0.5) } else { rgba(255, 255, 255, 0.5) })?);
        dc.PopLayer();

        dc.SetTransform(&m);
        let rim = g.linear(v2(M, M), v2(M + W, M + H), &[(0.0, p.rim_bright), (0.5, p.rim_dim), (1.0, with_alpha(p.rim_bright, 0.5))])?;
        dc.DrawRoundedRectangle(&body, &rim, 1.0, None);

        // progress ring / result badge
        let (rx, ry, rr) = (M + 37.0, M + H / 2.0, 17.0);
        let track = g.solid(with_alpha(p.label, 0.12))?;
        let sn = &c.snap;
        let ok = sn.finished && sn.failed.is_empty() && !sn.cancelled;
        let bad = sn.finished && (!sn.failed.is_empty() || sn.cancelled);
        let icons = g.font("Segoe Fluent Icons", 16.0, DWRITE_FONT_WEIGHT_NORMAL)?;
        if sn.finished {
            let fill = if ok {
                g.linear(v2(rx, ry - rr), v2(rx, ry + rr), &[(0.0, p.accent.0), (1.0, p.accent.1)])?.cast::<ID2D1Brush>()?
            } else {
                g.solid(p.danger)?.cast::<ID2D1Brush>()?
            };
            dc.FillEllipse(&D2D1_ELLIPSE { point: v2(rx, ry), radiusX: rr, radiusY: rr }, &fill);
            let glyph = if ok || sn.undone { "\u{E73E}" } else if bad && sn.cancelled { "\u{E711}" } else { "\u{E7BA}" };
            let l = g.layout(glyph, &icons, 34.0, 34.0, 0.0)?;
            dc.DrawTextLayout(v2(rx - 17.0, ry - 17.0), &l, &g.solid(p.on_accent)?, D2D1_DRAW_TEXT_OPTIONS_NONE);
        } else {
            dc.DrawEllipse(&D2D1_ELLIPSE { point: v2(rx, ry), radiusX: rr, radiusY: rr }, &track, 3.5, None);
            let f = c.shown_fraction.max(0.02);
            let path = g.factory.CreatePathGeometry()?;
            let sink = path.Open()?;
            let a0 = -std::f32::consts::FRAC_PI_2;
            let a1 = a0 + f * std::f32::consts::TAU * 0.9999;
            sink.BeginFigure(v2(rx + rr * a0.cos(), ry + rr * a0.sin()), D2D1_FIGURE_BEGIN_HOLLOW);
            sink.AddArc(&D2D1_ARC_SEGMENT {
                point: v2(rx + rr * a1.cos(), ry + rr * a1.sin()),
                size: D2D_SIZE_F { width: rr, height: rr },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                arcSize: if f > 0.5 { D2D1_ARC_SIZE_LARGE } else { D2D1_ARC_SIZE_SMALL },
            });
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            sink.Close()?;
            let arc = g.linear(v2(rx, ry - rr), v2(rx, ry + rr), &[(0.0, p.accent.0), (1.0, p.accent.1)])?;
            dc.DrawGeometry(&path, &arc, 3.5, &g.round_stroke()?);
            let pct = g.font("Segoe UI Variable Small", 9.5, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
            let pc = (c.shown_fraction * 100.0).round() as u32;
            if pc > 0 {
                let l = g.layout(&format!("{pc}%"), &pct, 34.0, 34.0, 0.0)?;
                dc.DrawTextLayout(v2(rx - 17.0, ry - 17.0), &l, &g.solid(p.label_dim)?, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
        }

        // text
        let btns = button_rects(sn);
        let text_right = btns.first().map(|b| b.2.left - 10.0).unwrap_or(M + W - 14.0);
        let tx = M + 66.0;
        let tw2 = (text_right - tx).max(40.0);
        let (title, sub) = match &c.note {
            Some(n) => (n.clone(), String::new()),
            None => texts(sn),
        };
        let tf = g.font("Segoe UI Variable Display", 14.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
        tf.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING)?;
        let sf = g.font("Segoe UI Variable Small", 11.0, DWRITE_FONT_WEIGHT_NORMAL)?;
        sf.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING)?;
        let tl = g.layout(&title, &tf, tw2, 20.0, 0.0)?;
        let sl = g.layout(&sub, &sf, tw2, 16.0, 0.0)?;
        dc.DrawTextLayout(v2(tx, M + 16.0), &tl, &g.solid(p.label)?, D2D1_DRAW_TEXT_OPTIONS_NONE);
        dc.DrawTextLayout(v2(tx, M + 39.0), &sl, &g.solid(p.label_dim)?, D2D1_DRAW_TEXT_OPTIONS_NONE);

        // buttons
        let bf = g.font("Segoe UI Variable Small", 11.5, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
        let bi = g.font("Segoe Fluent Icons", 11.0, DWRITE_FONT_WEIGHT_NORMAL)?;
        for (b, label, r) in &btns {
            let hot = c.hover == Some(*b);
            let primary = *b == Button::Show;
            let rr = D2D1_ROUNDED_RECT { rect: *r, radiusX: 15.0, radiusY: 15.0 };
            let fill = if primary {
                g.linear(v2(0.0, r.top), v2(0.0, r.bottom), &[(0.0, with_alpha(p.accent.0, if hot { 1.0 } else { 0.92 })), (1.0, p.accent.1)])?
                    .cast::<ID2D1Brush>()?
            } else {
                let a = if hot { 0.3 } else { 0.16 };
                g.solid(if p.dark { rgba(255, 255, 255, a) } else { rgba(255, 255, 255, a * 3.0) })?.cast::<ID2D1Brush>()?
            };
            dc.FillRoundedRectangle(&rr, &fill);
            dc.DrawRoundedRectangle(&rr, &g.solid(with_alpha(p.rim_bright, 0.6))?, 0.8, None);
            let fmt = if label.chars().count() == 1 { &bi } else { &bf };
            let l = g.layout(label, fmt, r.right - r.left, r.bottom - r.top, 0.0)?;
            let col = if primary { p.on_accent } else { p.label };
            dc.DrawTextLayout(v2(r.left, r.top), &l, &g.solid(col)?, D2D1_DRAW_TEXT_OPTIONS_NONE);
        }
        dc.SetTransform(&Matrix3x2::identity());
        dc.PopLayer();
    }
    Ok(())
}

fn button_at(c: &Card, screen: POINT) -> Option<Button> {
    let x = (screen.x - c.pos.x) as f32 / c.scale;
    let y = (screen.y - c.pos.y) as f32 / c.scale;
    button_rects(&c.snap).into_iter().find(|(_, _, r)| x >= r.left && x <= r.right && y >= r.top && y <= r.bottom).map(|b| b.0)
}

fn press(b: Button) {
    let Some((job, outputs, failed)) = with(|c| (c.job.clone(), c.snap.outputs.clone(), c.snap.failed.clone())) else { return };
    match b {
        Button::Cancel => {
            if let Some(j) = job {
                j.cancel();
            }
        }
        Button::Show => {
            crate::shell::reveal(&outputs);
            hide();
        }
        Button::Undo => {
            if crate::shell::recycle(&outputs) {
                if let Some(j) = job {
                    j.mark_undone();
                }
                with(|c| c.finished_at = Some(Instant::now()));
            }
        }
        Button::Details => {
            let text: String = failed.iter().map(|(f, e)| format!("{f}\n    {e}\n")).collect();
            crate::app::show_details("Some files couldn't be processed", &text);
            hide();
        }
        Button::Close => hide(),
    }
    with(|c| unsafe {
        let _ = PostMessageW(Some(c.hwnd), WM_FRAME, WPARAM(0), LPARAM(0));
    });
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_FRAME => {
                render();
                LRESULT(0)
            }
            WM_TIMER if wp.0 == TIMER_SHOW => {
                let _ = KillTimer(Some(hwnd), TIMER_SHOW);
                if let Some((j, a, p)) = with(|c| c.pending.take()).flatten() {
                    show_now(j, a, p);
                }
                LRESULT(0)
            }
            WM_TIMER if wp.0 == TIMER_POLL => {
                render();
                LRESULT(0)
            }
            WM_MOUSEMOVE => {
                let mut p = POINT::default();
                let _ = GetCursorPos(&mut p);
                let changed = with(|c| {
                    let h = button_at(c, p);
                    let changed = c.hover != h;
                    c.hover = h;
                    c.mouse_inside = true;
                    c.finished_at = c.finished_at.map(|_| Instant::now());
                    changed
                })
                .unwrap_or(false);
                let mut tme = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                let _ = TrackMouseEvent(&mut tme);
                if changed {
                    render();
                }
                LRESULT(0)
            }
            0x02A3 => {
                // WM_MOUSELEAVE
                with(|c| {
                    c.hover = None;
                    c.mouse_inside = false;
                    c.finished_at = c.finished_at.map(|_| Instant::now());
                });
                render();
                LRESULT(0)
            }
            WM_LBUTTONUP => {
                let mut p = POINT::default();
                let _ = GetCursorPos(&mut p);
                if let Some(b) = with(|c| button_at(c, p)).flatten() {
                    press(b);
                }
                LRESULT(0)
            }
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}
