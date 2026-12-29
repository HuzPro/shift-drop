//! The radial menu: a glass ring of petals under the pointer that is itself the drop target.

use std::cell::RefCell;
use std::path::PathBuf;
use std::time::Instant;

use windows::Win32::Foundation::{GlobalFree, HWND, LPARAM, LRESULT, POINT, POINTL, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dwm::DwmFlush;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint};
use windows::Win32::System::Com::*;
use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::*;
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, Interface, PCWSTR, Ref, Result, implement, w};
use windows_numerics::Matrix3x2;

use crate::catalog::{Caps, Wedge, WedgeId, WheelKind, empty_message, wedges};
use crate::gfx::{self, Gfx, Surface, rgba, v2, with_alpha};
use crate::settings::{Modifier, Settings};
use crate::theme::{self, Palette};
use crate::wheel_layout::{self as lay, Hit};

const WM_FRAME: u32 = WM_APP + 10;
const TIMER_DRAG_END: usize = 1;
const OPEN_MS: f32 = 300.0;
const CLOSE_MS: f32 = 170.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    /// Opened by a key tap during a drag; the drop chooses.
    Drag,
    /// Opened by the hotkey or the context menu; a click or Enter chooses.
    Click,
}

pub struct Choice {
    pub id: WedgeId,
    pub files: Vec<PathBuf>,
    /// Wheel centre on screen, physical pixels, for placing the progress card.
    pub anchor: POINT,
}

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    /// Shown but invisible, waiting for the drag source to tell us what is being dragged.
    Probing,
    Open,
    /// Esc during a drag: invisible but still under the pointer, so the drop is swallowed.
    Swallow,
    Closing { chosen: Option<usize> },
}

struct Wheel {
    hwnd: HWND,
    surface: Surface,
    phase: Option<Phase>,
    mode: Mode,
    kind: WheelKind,
    files: Vec<PathBuf>,
    wedges: Vec<Wedge>,
    hot: Option<usize>,
    hot_amt: Vec<f32>,
    opened: Instant,
    closed: Instant,
    last: Instant,
    pos: POINT,
    centre: (f32, f32),
    scale: f32,
    size_px: u32,
    glass: Option<ID2D1Bitmap1>,
    shadow: Option<ID2D1Bitmap1>,
    petals: Vec<ID2D1Geometry>,
    petals_gen: u64,
    palette: Palette,
    settings: Settings,
    caps: Caps,
    data: Option<IDataObject>,
    summary: (String, String),
}

thread_local! {
    static WHEEL: RefCell<Option<Wheel>> = const { RefCell::new(None) };
    static CHOOSE: RefCell<Option<Box<dyn Fn(Choice)>>> = RefCell::new(None);
    static HELPER: RefCell<Option<IDropTargetHelper>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut Wheel) -> R) -> Option<R> {
    WHEEL.with(|w| w.try_borrow_mut().ok().and_then(|mut w| w.as_mut().map(f)))
}

fn helper() -> Option<IDropTargetHelper> {
    HELPER.with(|h| h.borrow().clone())
}

pub fn init(on_choose: impl Fn(Choice) + 'static) -> Result<()> {
    unsafe {
        let inst = windows::Win32::System::LibraryLoader::GetModuleHandleW(None)?;
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: inst.into(),
            lpszClassName: w!("ShiftDropWheel"),
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            ..Default::default()
        };
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            w!("ShiftDropWheel"),
            w!("ShiftDrop"),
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
        let target: IDropTarget = Target.into();
        RegisterDragDrop(hwnd, &target)?;
        if let Ok(h) = CoCreateInstance::<_, IDropTargetHelper>(&CLSID_DragDropHelper, None, CLSCTX_INPROC_SERVER) {
            HELPER.with(|x| *x.borrow_mut() = Some(h));
        }
        CHOOSE.with(|c| *c.borrow_mut() = Some(Box::new(on_choose)));
        let now = Instant::now();
        WHEEL.with(|w| {
            *w.borrow_mut() = Some(Wheel {
                hwnd,
                surface: Surface::new(hwnd),
                phase: None,
                mode: Mode::Drag,
                kind: WheelKind::Convert,
                files: vec![],
                wedges: vec![],
                hot: None,
                hot_amt: vec![],
                opened: now,
                closed: now,
                last: now,
                pos: POINT::default(),
                centre: (lay::SIZE / 2.0, lay::SIZE / 2.0),
                scale: 1.0,
                size_px: 1,
                glass: None,
                shadow: None,
                petals: vec![],
                petals_gen: 0,
                palette: theme::palette(&Settings::default()),
                settings: Settings::default(),
                caps: Caps::default(),
                data: None,
                summary: (String::new(), String::new()),
            })
        });
        Ok(())
    }
}

pub fn is_open() -> bool {
    with(|w| matches!(w.phase, Some(Phase::Probing | Phase::Open | Phase::Swallow))).unwrap_or(false)
}

pub fn mode() -> Option<Mode> {
    with(|w| w.phase.map(|_| w.mode)).flatten()
}

/// Opens the wheel at the pointer. In drag mode `files` is empty: they arrive with DragEnter.
pub fn open(kind: WheelKind, mode: Mode, files: Vec<PathBuf>, settings: &Settings, caps: Caps) {
    let hwnd = with(|w| {
        if matches!(w.phase, Some(Phase::Probing | Phase::Open)) {
            return None;
        }
        w.kind = kind;
        w.mode = mode;
        w.settings = settings.clone();
        w.caps = caps;
        w.palette = theme::palette(settings);
        w.hot = None;
        w.data = None;
        w.place();
        if let Err(e) = w.build_glass() {
            log::warn(&format!("glass: {e}"));
            w.glass = None;
            w.shadow = None;
        }
        w.set_files(files);
        w.phase = Some(if mode == Mode::Drag && w.files.is_empty() { Phase::Probing } else { Phase::Open });
        w.opened = Instant::now();
        w.last = w.opened;
        Some(w.hwnd)
    })
    .flatten();
    let Some(hwnd) = hwnd else { return };
    unsafe {
        let _ = SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
        render();
        if mode == Mode::Drag {
            SetTimer(Some(hwnd), TIMER_DRAG_END, 60, None);
            crate::trigger::nudge_pointer();
        } else {
            let _ = SetForegroundWindow(hwnd);
            SetCapture(hwnd);
        }
        let _ = PostMessageW(Some(hwnd), WM_FRAME, WPARAM(0), LPARAM(0));
    }
}

/// Another trigger key while open: swap the petals in place.
pub fn swap(kind: WheelKind) {
    let swapped = with(|w| {
        if w.kind == kind || !matches!(w.phase, Some(Phase::Open | Phase::Probing)) {
            return None;
        }
        w.kind = kind;
        w.hot = None;
        let files = std::mem::take(&mut w.files);
        w.set_files(files);
        let mut p = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut p);
        }
        w.hot = match w.hit(p) {
            Hit::Petal(i) => Some(i),
            _ => None,
        };
        w.opened = Instant::now() - std::time::Duration::from_millis(90);
        let label = w.hot.and_then(|i| w.wedges.get(i)).map(|x| x.title.clone());
        Some((w.hwnd, w.data.clone(), label))
    })
    .flatten();
    if let Some((h, data, label)) = swapped {
        if let Some(d) = &data {
            describe(d, label.as_deref());
        }
        unsafe {
            let _ = PostMessageW(Some(h), WM_FRAME, WPARAM(0), LPARAM(0));
        }
    }
}

pub fn cancel() {
    close(None);
}

/// Esc while dragging. Explorer often never sees the key (the Windows 11 drag tray has focus), so
/// the wheel fades and keeps catching the drop until the drag ends.
pub fn escape() {
    let hwnd = with(|w| {
        if w.mode != Mode::Drag || !matches!(w.phase, Some(Phase::Probing | Phase::Open)) {
            return None;
        }
        w.phase = Some(Phase::Swallow);
        w.hot = None;
        if let Some(d) = &w.data {
            describe(d, None);
        }
        Some(w.hwnd)
    })
    .flatten();
    if let Some(h) = hwnd {
        unsafe {
            let _ = PostMessageW(Some(h), WM_FRAME, WPARAM(0), LPARAM(0));
        }
    }
}

fn close(chosen: Option<usize>) {
    let hwnd = with(|w| {
        if !matches!(w.phase, Some(Phase::Probing | Phase::Open | Phase::Swallow)) {
            return None;
        }
        w.phase = Some(if w.wedges.is_empty() && w.phase == Some(Phase::Probing) {
            Phase::Closing { chosen: None }
        } else {
            Phase::Closing { chosen }
        });
        w.closed = Instant::now();
        unsafe {
            let _ = KillTimer(Some(w.hwnd), TIMER_DRAG_END);
            if GetCapture() == w.hwnd {
                let _ = ReleaseCapture();
            }
        }
        Some(w.hwnd)
    })
    .flatten();
    if let Some(h) = hwnd {
        unsafe {
            let _ = PostMessageW(Some(h), WM_FRAME, WPARAM(0), LPARAM(0));
        }
    }
}

fn choose(i: usize) {
    let choice = with(|w| {
        let id = w.wedges.get(i)?.id;
        Some(Choice {
            id,
            files: w.files.clone(),
            anchor: POINT {
                x: w.pos.x + (w.centre.0 * w.scale) as i32,
                y: w.pos.y + (w.centre.1 * w.scale) as i32,
            },
        })
    })
    .flatten();
    close(Some(i));
    if let Some(c) = choice {
        CHOOSE.with(|f| {
            if let Some(f) = f.borrow().as_ref() {
                f(c)
            }
        });
    }
}

fn ease_out_cubic(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

fn ease_out_back(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    let c1 = 1.45;
    let c3 = c1 + 1.0;
    1.0 + c3 * (t - 1.0).powi(3) + c1 * (t - 1.0).powi(2)
}

fn human_size(b: u64) -> String {
    const U: [&str; 5] = ["bytes", "KB", "MB", "GB", "TB"];
    let mut v = b as f64;
    let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 { format!("{b} bytes") } else if v < 10.0 { format!("{v:.1} {}", U[i]) } else { format!("{v:.0} {}", U[i]) }
}

impl Wheel {
    fn place(&mut self) {
        unsafe {
            let mut p = POINT::default();
            let _ = GetCursorPos(&mut p);
            let mon = MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST);
            let (mut dx, mut dy) = (96u32, 96u32);
            let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
            self.scale = dx as f32 / 96.0;
            self.size_px = (lay::SIZE * self.scale).ceil() as u32;
            let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(mon, &mut mi);
            let work = mi.rcWork;
            let r = (lay::RING * self.scale) as i32 + 4;
            let r_bottom = ((lay::RING + 38.0) * self.scale) as i32;
            let cx = p.x.clamp(work.left + r, (work.right - r).max(work.left + r));
            let cy = p.y.clamp(work.top + r, (work.bottom - r_bottom).max(work.top + r));
            let half = (self.size_px / 2) as i32;
            self.pos = POINT { x: cx - half, y: cy - half };
            self.centre = (lay::SIZE / 2.0, lay::SIZE / 2.0);
        }
    }

    /// Frosted, lens-bent copy of what's behind the wheel, and its shadow.
    fn build_glass(&mut self) -> Result<()> {
        let n = self.size_px;
        let r = RECT { left: self.pos.x, top: self.pos.y, right: self.pos.x + n as i32, bottom: self.pos.y + n as i32 };
        let drag_image = unsafe { FindWindowW(w!("SysDragImage"), None).ok().filter(|h| IsWindowVisible(*h).as_bool()) };
        if let Some(h) = drag_image {
            unsafe {
                let _ = ShowWindow(h, SW_HIDE);
            }
        }
        let bg = gfx::capture_screen(r);
        if let Some(h) = drag_image {
            unsafe {
                let _ = ShowWindow(h, SW_SHOWNA);
            }
        }
        let bg = bg?;
        let s = self.scale;
        let lens = gfx::lens_map(n, lay::RING * s, 0.0, 26.0 * s)?;
        self.glass = Some(gfx::frost(&bg, Some(&lens), 14.0 * s, 11.0 * s, 1.7)?);
        let c = n as f32 / 2.0;
        let shadow_color = self.palette.shadow;
        self.shadow = Some(gfx::shadow(n, n, 16.0 * s, 9.0 * s, shadow_color, |dc| unsafe {
            let white = dc.CreateSolidColorBrush(&rgba(255, 255, 255, 1.0), None)?;
            let rr = lay::RING * s;
            dc.FillEllipse(&D2D1_ELLIPSE { point: v2(c, c), radiusX: rr, radiusY: rr }, &white);
            Ok(())
        })?);
        Ok(())
    }

    fn set_files(&mut self, files: Vec<PathBuf>) {
        self.files = files;
        let mut ws = wedges(self.kind, &self.files, &self.caps);
        ws.retain(|w| !self.settings.hidden.contains(&w.id));
        self.wedges = ws;
        self.hot_amt = vec![0.0; self.wedges.len()];
        self.petals = petal_geometries(self.wedges.len()).unwrap_or_default();
        self.petals_gen = Gfx::generation();
        self.summary = match self.files.len() {
            0 => (String::new(), String::new()),
            1 => {
                let p = &self.files[0];
                let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let size = if p.is_dir() { "Folder".to_string() } else { std::fs::metadata(p).map(|m| human_size(m.len())).unwrap_or_default() };
                (name, size)
            }
            n => {
                let total: u64 = self.files.iter().filter_map(|p| std::fs::metadata(p).ok()).filter(|m| m.is_file()).map(|m| m.len()).sum();
                (format!("{n} files"), human_size(total))
            }
        };
    }

    fn local(&self, screen: POINT) -> (f32, f32) {
        (
            (screen.x - self.pos.x) as f32 / self.scale - self.centre.0,
            (screen.y - self.pos.y) as f32 / self.scale - self.centre.1,
        )
    }

    fn hit(&self, screen: POINT) -> Hit {
        let (x, y) = self.local(screen);
        lay::hit(x, y, self.wedges.len())
    }

    fn set_hot(&mut self, h: Option<usize>) {
        if self.hot != h {
            self.hot = h;
            if h.is_some() && self.settings.sound {
                crate::sound::play_tick();
            }
            unsafe {
                let _ = PostMessageW(Some(self.hwnd), WM_FRAME, WPARAM(0), LPARAM(0));
            }
        }
    }

    fn animating(&self, now: Instant) -> bool {
        match self.phase {
            None => false,
            Some(Phase::Closing { .. }) => true,
            Some(Phase::Probing | Phase::Swallow) => false,
            Some(Phase::Open) => {
                now.duration_since(self.opened).as_secs_f32() * 1000.0 < OPEN_MS + 40.0 * self.wedges.len() as f32
                    || self.hot_amt.iter().enumerate().any(|(i, a)| {
                        let target = if self.hot == Some(i) { 1.0 } else { 0.0 };
                        (a - target).abs() > 0.004
                    })
            }
        }
    }
}

fn petal_geometries(n: usize) -> Result<Vec<ID2D1Geometry>> {
    let g = Gfx::get()?;
    let pen = g.round_stroke()?;
    (0..n)
        .map(|i| unsafe {
            let c = lay::petal_core(i, n);
            let path = g.factory.CreatePathGeometry()?;
            let sink = path.Open()?;
            let p = |r: f32, a: f32| {
                let (x, y) = lay::polar(r, a);
                v2(x, y)
            };
            sink.BeginFigure(p(c.ro, c.outer.0), D2D1_FIGURE_BEGIN_FILLED);
            sink.AddArc(&D2D1_ARC_SEGMENT {
                point: p(c.ro, c.outer.1),
                size: D2D_SIZE_F { width: c.ro, height: c.ro },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_CLOCKWISE,
                arcSize: D2D1_ARC_SIZE_SMALL,
            });
            sink.AddLine(p(c.ri, c.inner.1));
            sink.AddArc(&D2D1_ARC_SEGMENT {
                point: p(c.ri, c.inner.0),
                size: D2D_SIZE_F { width: c.ri, height: c.ri },
                rotationAngle: 0.0,
                sweepDirection: D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE,
                arcSize: D2D1_ARC_SIZE_SMALL,
            });
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close()?;
            let widened = g.factory.CreatePathGeometry()?;
            let ws = widened.Open()?;
            path.Widen(lay::ROUND * 2.0, &pen, None, 0.05, &ws)?;
            ws.Close()?;
            let rounded = g.factory.CreatePathGeometry()?;
            let rs = rounded.Open()?;
            path.CombineWithGeometry(&widened, D2D1_COMBINE_MODE_UNION, None, 0.05, &rs)?;
            rs.Close()?;
            Ok(rounded.cast::<ID2D1Geometry>()?)
        })
        .collect()
}

fn render() {
    let frame = WHEEL.with(|cell| {
        let Ok(mut b) = cell.try_borrow_mut() else { return None };
        let w = b.as_mut()?;
        let now = Instant::now();
        let dt = now.duration_since(w.last).as_secs_f32().min(0.05);
        w.last = now;
        let k = 1.0 - (-dt / 0.055).exp();
        for (i, a) in w.hot_amt.iter_mut().enumerate() {
            let target = if w.hot == Some(i) { 1.0 } else { 0.0 };
            *a += (target - *a) * k;
        }
        if let Some(Phase::Closing { .. }) = w.phase {
            if now.duration_since(w.closed).as_secs_f32() * 1000.0 >= CLOSE_MS {
                w.phase = None;
                w.glass = None;
                w.shadow = None;
                w.data = None;
                unsafe {
                    let _ = ShowWindow(w.hwnd, SW_HIDE);
                }
                return None;
            }
        }
        let pos = w.pos;
        let n = w.size_px;
        let scale = w.scale;
        let r = w.surface_present(now);
        if let Err(e) = r {
            log::warn(&format!("wheel frame: {e}"));
        }
        let _ = (pos, n, scale);
        Some((w.hwnd, w.animating(now)))
    });
    if let Some((hwnd, true)) = frame {
        unsafe {
            let _ = DwmFlush();
            let _ = PostMessageW(Some(hwnd), WM_FRAME, WPARAM(0), LPARAM(0));
        }
    }
}

impl Wheel {
    fn surface_present(&mut self, now: Instant) -> Result<()> {
        if self.petals_gen != Gfx::generation() && !self.wedges.is_empty() {
            self.petals = petal_geometries(self.wedges.len()).unwrap_or_default();
            self.petals_gen = Gfx::generation();
        }
        let pos = self.pos;
        let n = self.size_px;
        let scale = self.scale;
        let mut surface = std::mem::replace(&mut self.surface, Surface::new(self.hwnd));
        let r = surface.present(pos, n, n, scale, |g| draw(g, self, now));
        self.surface = surface;
        r
    }
}

struct Fonts {
    label: IDWriteTextFormat,
    label_dense: IDWriteTextFormat,
    icon: IDWriteTextFormat,
    caption: IDWriteTextFormat,
    title: IDWriteTextFormat,
    name: IDWriteTextFormat,
    sub: IDWriteTextFormat,
    hint: IDWriteTextFormat,
    message: IDWriteTextFormat,
}

fn fonts(g: &Gfx) -> Result<std::rc::Rc<Fonts>> {
    thread_local! { static F: RefCell<Option<std::rc::Rc<Fonts>>> = const { RefCell::new(None) }; }
    if let Some(f) = F.with(|f| f.borrow().clone()) {
        return Ok(f);
    }
    let disp = "Segoe UI Variable Display";
    let small = "Segoe UI Variable Small";
    let f = std::rc::Rc::new(Fonts {
        label: g.font(disp, 16.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
        label_dense: g.font(disp, 14.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
        icon: g.font("Segoe Fluent Icons", 19.0, DWRITE_FONT_WEIGHT_NORMAL)?,
        caption: g.font(small, 9.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
        title: {
            let f = g.font(disp, 12.5, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
            unsafe { f.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)? };
            f
        },
        name: g.font(small, 11.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
        sub: g.font(small, 10.0, DWRITE_FONT_WEIGHT_NORMAL)?,
        hint: g.font(small, 10.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?,
        message: {
            let f = g.font(disp, 13.0, DWRITE_FONT_WEIGHT_SEMI_BOLD)?;
            unsafe { f.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)? };
            f
        },
    });
    F.with(|x| *x.borrow_mut() = Some(f.clone()));
    Ok(f)
}

fn lerp_color(a: D2D1_COLOR_F, b: D2D1_COLOR_F, t: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r: a.r + (b.r - a.r) * t, g: a.g + (b.g - a.g) * t, b: a.b + (b.b - a.b) * t, a: a.a + (b.a - a.a) * t }
}

fn draw(g: &Gfx, w: &Wheel, now: Instant) -> Result<()> {
    let Some(phase) = w.phase else { return Ok(()) };
    let dc = &g.dc;
    let size = lay::SIZE;
    let (cx, cy) = w.centre;
    let p = &w.palette;
    unsafe {
        if matches!(phase, Phase::Probing | Phase::Swallow) {
            // invisible, but every pixel of the disc is hit-testable so the drag finds us
            let b = g.solid(rgba(0, 0, 0, 1.0 / 255.0))?;
            let r = lay::R_OUT + lay::OVERSHOOT;
            dc.FillEllipse(&D2D1_ELLIPSE { point: v2(cx, cy), radiusX: r, radiusY: r }, &b);
            return Ok(());
        }
        let t_open = now.duration_since(w.opened).as_secs_f32() * 1000.0 / OPEN_MS;
        let (mut s, mut alpha) = (0.66 + 0.34 * ease_out_back(t_open), ease_out_cubic(t_open * 1.7));
        let mut chosen = None;
        if let Phase::Closing { chosen: c } = phase {
            let t = now.duration_since(w.closed).as_secs_f32() * 1000.0 / CLOSE_MS;
            chosen = c;
            alpha *= 1.0 - ease_out_cubic(t);
            s *= 1.0 - 0.07 * ease_out_cubic(t);
        }
        let m = Matrix3x2::scale_around(s, s, v2(cx, cy));
        let layer = D2D1_LAYER_PARAMETERS1 {
            contentBounds: D2D_RECT_F { left: 0.0, top: 0.0, right: size, bottom: size },
            geometricMask: std::mem::ManuallyDrop::new(None),
            maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            maskTransform: Matrix3x2::identity(),
            opacity: alpha,
            opacityBrush: std::mem::ManuallyDrop::new(None),
            layerOptions: D2D1_LAYER_OPTIONS1_NONE,
        };
        dc.PushLayer(&layer, None);

        // invisible hit area past the rim, so overshooting a petal still counts
        let hit = g.solid(rgba(0, 0, 0, 1.0 / 255.0))?;
        let hr = lay::R_OUT + lay::OVERSHOOT;
        dc.FillEllipse(&D2D1_ELLIPSE { point: v2(cx, cy), radiusX: hr, radiusY: hr }, &hit);

        let full = D2D_RECT_F { left: 0.0, top: 0.0, right: size, bottom: size };
        if let Some(sh) = &w.shadow {
            dc.SetTransform(&m);
            dc.DrawBitmap(sh, Some(&full), 1.0, D2D1_INTERPOLATION_MODE_LINEAR, None, None);
            dc.SetTransform(&Matrix3x2::identity());
        }

        // the glass ring: frosted backdrop clipped to a disc
        let ring = g.factory.CreateEllipseGeometry(&D2D1_ELLIPSE { point: v2(cx, cy), radiusX: lay::RING, radiusY: lay::RING })?;
        glass_fill(g, w, &ring.cast()?, &m, p.glass_tint)?;

        let n = w.wedges.len();
        let light = g.linear(
            v2(cx - lay::RING, cy - lay::RING),
            v2(cx + lay::RING, cy + lay::RING),
            &[(0.0, p.rim_bright), (0.48, p.rim_dim), (1.0, with_alpha(p.rim_bright, 0.55))],
        )?;
        let fonts = fonts(g)?;
        let dense = n > 6;
        for (i, geo) in w.petals.iter().enumerate() {
            let appear = ease_out_cubic(((t_open * OPEN_MS) - 45.0 - i as f32 * 22.0) / 210.0);
            let mut hot = w.hot_amt.get(i).copied().unwrap_or(0.0);
            if let Some(c) = chosen {
                hot = if c == i { 1.0 } else { hot * 0.3 };
            }
            let (dx, dy) = lay::direction(i, n);
            let push = 4.0 * hot;
            let ps = (0.86 + 0.14 * appear) * (1.0 + 0.035 * hot);
            let pm = Matrix3x2::scale(ps, ps) * Matrix3x2::translation(cx + dx * push, cy + dy * push) * m;
            dc.SetTransform(&pm);
            let pa = appear;
            let base = g.linear(
                v2(0.0, -lay::R_OUT),
                v2(0.0, lay::R_OUT),
                &[(0.0, with_alpha(p.petal_top, pa)), (1.0, with_alpha(p.petal_bottom, pa))],
            )?;
            dc.FillGeometry(geo, &base, None);
            if hot > 0.01 {
                let acc = g.linear(
                    v2(0.0, -lay::R_OUT),
                    v2(0.0, lay::R_OUT),
                    &[(0.0, with_alpha(p.accent.0, hot * pa)), (1.0, with_alpha(p.accent.1, hot * pa))],
                )?;
                dc.FillGeometry(geo, &acc, None);
            }
            let rim = g.linear(
                v2(-lay::R_OUT, -lay::R_OUT),
                v2(lay::R_OUT, lay::R_OUT),
                &[(0.0, with_alpha(p.rim_bright, pa)), (0.5, with_alpha(p.rim_dim, pa)), (1.0, with_alpha(p.rim_bright, 0.5 * pa))],
            )?;
            dc.DrawGeometry(geo, &rim, 1.0, None);

            // label: format name, or icon over a small caps caption
            let wedge = &w.wedges[i];
            let rl = (lay::R_IN + lay::R_OUT) / 2.0 + 2.0;
            let (lx, ly) = (dx * rl, dy * rl);
            let col = lerp_color(p.label, p.on_accent, hot);
            let brush = g.solid(with_alpha(col, pa))?;
            if wedge.icon == '\0' {
                let fmt = if dense { &fonts.label_dense } else { &fonts.label };
                let l = g.layout(wedge.label, fmt, 80.0, 24.0, 0.4)?;
                dc.DrawTextLayout(v2(lx - 40.0, ly - 12.0), &l, &brush, D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
            } else {
                let icon = g.layout(&wedge.icon.to_string(), &fonts.icon, 40.0, 24.0, 0.0)?;
                dc.DrawTextLayout(v2(lx - 20.0, ly - 19.0), &icon, &brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
                let cap = g.layout(wedge.label, &fonts.caption, 76.0, 14.0, 0.7)?;
                dc.DrawTextLayout(v2(lx - 38.0, ly + 6.0), &cap, &brush, D2D1_DRAW_TEXT_OPTIONS_NONE);
            }
        }
        dc.SetTransform(&m);
        dc.DrawEllipse(&D2D1_ELLIPSE { point: v2(cx, cy), radiusX: lay::RING, radiusY: lay::RING }, &light, 1.2, None);

        // the core: a smaller glass lens with the file or the highlighted action
        let core = g.factory.CreateEllipseGeometry(&D2D1_ELLIPSE { point: v2(cx, cy), radiusX: lay::CORE, radiusY: lay::CORE })?;
        glass_fill(g, w, &core.cast()?, &m, p.core)?;
        dc.SetTransform(&m);
        dc.DrawEllipse(&D2D1_ELLIPSE { point: v2(cx, cy), radiusX: lay::CORE, radiusY: lay::CORE }, &light, 1.0, None);
        let label = g.solid(p.label)?;
        let dim = g.solid(p.label_dim)?;
        let hot_title = w.hot.or(chosen).and_then(|i| w.wedges.get(i)).map(|x| x.title.clone());
        if n == 0 {
            let msg = if w.files.is_empty() { "Drag files from your PC to convert them." } else { empty_message(w.kind) };
            let l = g.layout(msg, &fonts.message, 2.0 * lay::R_OUT - 50.0, 120.0, 0.0)?;
            let _ = l.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
            dc.DrawTextLayout(v2(cx - lay::R_OUT + 25.0, cy + lay::CORE - 4.0), &l, &label, D2D1_DRAW_TEXT_OPTIONS_NONE);
        }
        let inner = 2.0 * lay::CORE - 16.0;
        if let Some(t) = hot_title {
            let l = g.layout(&t, &fonts.title, inner, 2.0 * lay::CORE - 20.0, 0.0)?;
            let _ = l.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP);
            dc.DrawTextLayout(v2(cx - inner / 2.0, cy - lay::CORE + 10.0), &l, &label, D2D1_DRAW_TEXT_OPTIONS_NONE);
        } else {
            let a = g.layout(&w.summary.0, &fonts.name, inner, 16.0, 0.0)?;
            dc.DrawTextLayout(v2(cx - inner / 2.0, cy - 13.0), &a, &label, D2D1_DRAW_TEXT_OPTIONS_NONE);
            let b = g.layout(&w.summary.1, &fonts.sub, inner, 14.0, 0.0)?;
            dc.DrawTextLayout(v2(cx - inner / 2.0, cy + 3.0), &b, &dim, D2D1_DRAW_TEXT_OPTIONS_NONE);
        }

        // which key opens which wheel, under the ring
        dc.SetTransform(&Matrix3x2::identity());
        let keys = &w.settings.keys;
        let parts: Vec<(String, bool)> = [(keys.convert, WheelKind::Convert, "Convert"), (keys.tools, WheelKind::Tools, "Tools"), (keys.actions, WheelKind::Actions, "Actions")]
            .iter()
            .filter(|(m, _, _)| *m != Modifier::Off)
            .map(|(m, k, name)| (format!("{} {name}", key_name(*m)), *k == w.kind))
            .collect();
        if !parts.is_empty() {
            let mut x = 0.0;
            let layouts: Vec<_> = parts
                .iter()
                .map(|(t, on)| {
                    let l = g.layout(t, &fonts.hint, 200.0, 16.0, 0.3).unwrap();
                    let wdt = g.text_width(&l);
                    (l, wdt, *on)
                })
                .collect();
            let total: f32 = layouts.iter().map(|(_, wd, _)| wd + 18.0).sum::<f32>() - 18.0;
            let y = cy + lay::RING + 12.0;
            let capsule = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F { left: cx - total / 2.0 - 12.0, top: y - 5.0, right: cx + total / 2.0 + 12.0, bottom: y + 21.0 },
                radiusX: 13.0,
                radiusY: 13.0,
            };
            let cg = g.factory.CreateRoundedRectangleGeometry(&capsule)?;
            glass_fill(g, w, &cg.cast()?, &Matrix3x2::identity(), if p.dark { rgba(16, 16, 20, 0.55) } else { rgba(255, 255, 255, 0.55) })?;
            dc.SetTransform(&Matrix3x2::identity());
            dc.DrawRoundedRectangle(&capsule, &g.solid(with_alpha(p.rim_bright, 0.5))?, 0.8, None);
            for (l, wd, on) in layouts {
                let b = if on { g.solid(p.label)? } else { g.solid(p.label_dim)? };
                let pill_w = wd + 14.0;
                let left = cx - total / 2.0 + x - 7.0;
                if on {
                    let pill = D2D1_ROUNDED_RECT { rect: D2D_RECT_F { left, top: y - 1.0, right: left + pill_w, bottom: y + 17.0 }, radiusX: 9.0, radiusY: 9.0 };
                    let pb = g.solid(if p.dark { rgba(255, 255, 255, 0.16) } else { rgba(255, 255, 255, 0.85) })?;
                    dc.FillRoundedRectangle(&pill, &pb);
                }
                dc.DrawTextLayout(v2(left + 7.0 + wd / 2.0 - 100.0, y), &l, &b, D2D1_DRAW_TEXT_OPTIONS_NONE);
                x += wd + 18.0;
            }
        }
        dc.PopLayer();
    }
    Ok(())
}

fn key_name(m: Modifier) -> &'static str {
    match m {
        Modifier::Shift => "Shift",
        Modifier::Ctrl => "Ctrl",
        Modifier::Alt => "Alt",
        Modifier::Off => "",
    }
}

/// Fills `geo` (DIPs, transformed by `m`) with the frosted backdrop, then a tint.
fn glass_fill(g: &Gfx, w: &Wheel, geo: &ID2D1Geometry, m: &Matrix3x2, tint: D2D1_COLOR_F) -> Result<()> {
    unsafe {
        let dc = &g.dc;
        let size = lay::SIZE;
        let full = D2D_RECT_F { left: 0.0, top: 0.0, right: size, bottom: size };
        dc.SetTransform(&Matrix3x2::identity());
        let layer = D2D1_LAYER_PARAMETERS1 {
            contentBounds: full,
            geometricMask: std::mem::ManuallyDrop::new(Some(geo.clone())),
            maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            maskTransform: *m,
            opacity: 1.0,
            opacityBrush: std::mem::ManuallyDrop::new(None),
            layerOptions: D2D1_LAYER_OPTIONS1_NONE,
        };
        dc.PushLayer(&layer, None);
        if let Some(glass) = &w.glass {
            dc.DrawBitmap(glass, Some(&full), 1.0, D2D1_INTERPOLATION_MODE_LINEAR, None, None);
        } else {
            dc.FillRectangle(&full, &g.solid(if w.palette.dark { rgba(30, 30, 34, 0.92) } else { rgba(246, 244, 242, 0.94) })?);
        }
        dc.FillRectangle(&full, &g.solid(tint)?);
        dc.PopLayer();
    }
    Ok(())
}

// ---- drag and drop ----

fn files_of(data: &IDataObject) -> Vec<PathBuf> {
    unsafe {
        let fmt = FORMATETC { cfFormat: CF_HDROP.0, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 };
        let Ok(mut med) = data.GetData(&fmt) else { return vec![] };
        let hg = med.u.hGlobal;
        let p = GlobalLock(hg);
        let mut out = vec![];
        if !p.is_null() {
            let drop = HDROP(p);
            let n = DragQueryFileW(drop, u32::MAX, None);
            for i in 0..n {
                let len = DragQueryFileW(drop, i, None) as usize;
                let mut buf = vec![0u16; len + 1];
                DragQueryFileW(drop, i, Some(&mut buf));
                out.push(PathBuf::from(String::from_utf16_lossy(&buf[..len])));
            }
            let _ = GlobalUnlock(hg);
        }
        ReleaseStgMedium(&mut med);
        out
    }
}

/// The text Explorer's drag image shows beside the pointer ("Convert to JPG").
fn describe(data: &IDataObject, text: Option<&str>) {
    unsafe {
        let cf = RegisterClipboardFormatW(w!("DropDescription"));
        let Ok(h) = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, std::mem::size_of::<DROPDESCRIPTION>()) else { return };
        let d = GlobalLock(h) as *mut DROPDESCRIPTION;
        if d.is_null() {
            let _ = GlobalFree(Some(h));
            return;
        }
        match text {
            Some(t) => {
                (*d).r#type = DROPIMAGE_COPY;
                for (i, c) in t.encode_utf16().take(259).enumerate() {
                    (*d).szMessage[i] = c;
                }
            }
            None => (*d).r#type = DROPIMAGE_INVALID,
        }
        let _ = GlobalUnlock(h);
        let fmt = FORMATETC { cfFormat: cf as u16, ptd: std::ptr::null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 };
        let med = STGMEDIUM { tymed: TYMED_HGLOBAL.0 as u32, u: STGMEDIUM_0 { hGlobal: h }, pUnkForRelease: std::mem::ManuallyDrop::new(None) };
        if data.SetData(&fmt, &med, true).is_err() {
            let _ = GlobalFree(Some(h));
        }
    }
}

#[implement(IDropTarget)]
struct Target;

fn pt(p: &POINTL) -> POINT {
    POINT { x: p.x, y: p.y }
}

impl IDropTarget_Impl for Target_Impl {
    fn DragEnter(&self, data: Ref<IDataObject>, _keys: MODIFIERKEYS_FLAGS, p: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        let data = data.cloned();
        let hwnd = with(|w| {
            if let Some(d) = &data {
                if w.phase == Some(Phase::Probing) {
                    let files = files_of(d);
                    w.set_files(files);
                    w.phase = Some(Phase::Open);
                    w.opened = Instant::now();
                }
                w.data = Some(d.clone());
            }
            let h = w.hit(pt(p));
            w.set_hot(match h {
                Hit::Petal(i) => Some(i),
                _ => None,
            });
            w.hwnd
        });
        let label = with(|w| w.hot.and_then(|i| w.wedges.get(i)).map(|x| x.title.clone())).flatten();
        unsafe {
            *effect = if label.is_some() { DROPEFFECT_COPY } else { DROPEFFECT_NONE };
            if let (Some(hwnd), Some(d), Some(h)) = (hwnd, &data, helper()) {
                describe(d, label.as_deref());
                let _ = h.DragEnter(hwnd, d, &pt(p), *effect);
            }
            if let Some(hwnd) = hwnd {
                let _ = PostMessageW(Some(hwnd), WM_FRAME, WPARAM(0), LPARAM(0));
            }
        }
        Ok(())
    }

    fn DragOver(&self, _keys: MODIFIERKEYS_FLAGS, p: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        if with(|w| w.phase == Some(Phase::Swallow)).unwrap_or(false) {
            unsafe {
                *effect = DROPEFFECT_NONE;
                if let Some(h) = helper() {
                    let _ = h.DragOver(&pt(p), DROPEFFECT_NONE);
                }
            }
            return Ok(());
        }
        let before = with(|w| w.hot).flatten();
        let (label, data) = with(|w| {
            let h = w.hit(pt(p));
            w.set_hot(match h {
                Hit::Petal(i) => Some(i),
                _ => None,
            });
            (w.hot.and_then(|i| w.wedges.get(i)).map(|x| x.title.clone()), w.data.clone())
        })
        .unwrap_or((None, None));
        let after = with(|w| w.hot).flatten();
        unsafe {
            *effect = if label.is_some() { DROPEFFECT_COPY } else { DROPEFFECT_NONE };
            if let Some(d) = &data {
                if before != after {
                    describe(d, label.as_deref());
                }
            }
            if let Some(h) = helper() {
                let _ = h.DragOver(&pt(p), *effect);
            }
        }
        Ok(())
    }

    fn DragLeave(&self) -> Result<()> {
        with(|w| w.set_hot(None));
        if let Some(h) = helper() {
            unsafe {
                let _ = h.DragLeave();
            }
        }
        Ok(())
    }

    fn Drop(&self, data: Ref<IDataObject>, _keys: MODIFIERKEYS_FLAGS, p: &POINTL, effect: *mut DROPEFFECT) -> Result<()> {
        let data = data.cloned();
        let target = with(|w| {
            if w.phase == Some(Phase::Swallow) {
                return None;
            }
            if w.files.is_empty() {
                if let Some(d) = &data {
                    let f = files_of(d);
                    w.set_files(f);
                }
            }
            match w.hit(pt(p)) {
                Hit::Petal(i) if !w.files.is_empty() => Some(i),
                _ => None,
            }
        })
        .flatten();
        unsafe {
            // Always copy: Shift means "move" to Explorer, and a move target is expected to delete the source.
            *effect = if target.is_some() { DROPEFFECT_COPY } else { DROPEFFECT_NONE };
            if let (Some(h), Some(d)) = (helper(), &data) {
                let _ = h.Drop(d, &pt(p), *effect);
            }
        }
        match target {
            Some(i) => choose(i),
            None => close(None),
        }
        Ok(())
    }
}

// ---- window ----

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_FRAME => {
                render();
                LRESULT(0)
            }
            WM_TIMER if wp.0 == TIMER_DRAG_END => {
                if mode() == Some(Mode::Drag) && is_open() && !crate::trigger::drag_in_progress() {
                    close(None);
                }
                LRESULT(0)
            }
            WM_MOUSEMOVE if mode() == Some(Mode::Click) => {
                let mut p = POINT::default();
                let _ = GetCursorPos(&mut p);
                with(|w| {
                    let h = w.hit(p);
                    w.set_hot(match h {
                        Hit::Petal(i) => Some(i),
                        _ => None,
                    })
                });
                LRESULT(0)
            }
            WM_LBUTTONUP | WM_RBUTTONUP if mode() == Some(Mode::Click) => {
                let mut p = POINT::default();
                let _ = GetCursorPos(&mut p);
                match with(|w| w.hit(p)) {
                    Some(Hit::Petal(i)) => choose(i),
                    _ => close(None),
                }
                LRESULT(0)
            }
            WM_KEYDOWN | WM_SYSKEYDOWN if mode() == Some(Mode::Click) => {
                let vk = wp.0 as u16;
                let n = with(|w| w.wedges.len()).unwrap_or(0);
                let hot = with(|w| w.hot).flatten();
                match VIRTUAL_KEY(vk) {
                    VK_ESCAPE => close(None),
                    VK_RETURN | VK_SPACE => match hot {
                        Some(i) => choose(i),
                        None => close(None),
                    },
                    VK_TAB if n > 0 => {
                        let back = GetKeyState(VK_SHIFT.0 as i32) < 0;
                        let next = if back { hot.map(|i| (i + n - 1) % n).unwrap_or(n - 1) } else { hot.map(|i| (i + 1) % n).unwrap_or(0) };
                        with(|w| w.set_hot(Some(next)));
                    }
                    VK_RIGHT | VK_DOWN if n > 0 => {
                        with(|w| w.set_hot(Some(hot.map(|i| (i + 1) % n).unwrap_or(0))));
                    }
                    VK_LEFT | VK_UP if n > 0 => {
                        with(|w| w.set_hot(Some(hot.map(|i| (i + n - 1) % n).unwrap_or(n - 1))));
                    }
                    k if (0x31..=0x39).contains(&k.0) && ((k.0 - 0x31) as usize) < n => choose((k.0 - 0x31) as usize),
                    // keys still held from the shortcut that opened us, or auto-repeat, don't swap wheels
                    _ if (lp.0 >> 30) & 1 == 1 || with(|w| w.opened.elapsed().as_millis() < 400).unwrap_or(true) => {}
                    k => {
                        if let Some(kind) = crate::trigger::modifier_of_vk(k.0)
                            .and_then(|m| with(|w| crate::trigger::wheel_for(m, &w.settings.keys)).flatten())
                        {
                            swap(kind);
                        }
                    }
                }
                LRESULT(0)
            }
            WM_ACTIVATE if wp.0 & 0xFFFF == 0 && mode() == Some(Mode::Click) => {
                close(None);
                LRESULT(0)
            }
            WM_MOUSEACTIVATE if mode() != Some(Mode::Click) => LRESULT(MA_NOACTIVATE as isize),
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

#[allow(dead_code)]
fn _unused(_: BOOL, _: PCWSTR, _: D2D1_COLOR_F) {}

mod log {
    pub fn warn(s: &str) {
        crate::log::write(s);
    }
}
