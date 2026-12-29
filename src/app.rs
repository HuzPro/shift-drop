//! The resident app: a hidden host window for raw keyboard input, the tray icon, the hotkey and
//! messages from second instances; it opens the wheel and runs what gets chosen.

use std::cell::RefCell;
use std::path::PathBuf;
use std::sync::Arc;

use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};
use windows::Win32::System::Ole::OleInitialize;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Input::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCSTR, PCWSTR, Result, w};

use crate::catalog::{ActionId, Caps, WedgeId, WheelKind, kind_of, opens_editor};
use crate::jobs::{Job, Ledger, Work};
use crate::settings::Settings;
use crate::trigger::Keyboard;
use crate::wheel::{self, Choice, Mode};
use crate::{card, shell, theme};

const WM_TRAY: u32 = WM_APP + 1;
pub const WM_SETTINGS_CHANGED: u32 = WM_APP + 2;
const TIMER_BATCH: usize = 7;
const HOTKEY_ID: i32 = 1;
const ID_SETTINGS: usize = 100;
const ID_PAUSE: usize = 101;
const ID_UNDO: usize = 102;
const ID_QUIT: usize = 103;
const ID_ABOUT: usize = 104;

struct App {
    host: HWND,
    settings: Settings,
    caps: Caps,
    keyboard: Keyboard,
    ledger: Ledger,
    batch: Vec<PathBuf>,
    taskbar_created: u32,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|a| a.try_borrow_mut().ok().and_then(|mut a| a.as_mut().map(f)))
}

pub fn host() -> HWND {
    with(|a| a.host).unwrap_or_default()
}

pub fn settings() -> Settings {
    with(|a| a.settings.clone()).unwrap_or_default()
}

/// Sends our command line to the running instance. Returns true if there was one.
fn forward_to_running(args: &[String]) -> bool {
    unsafe {
        let Ok(h) = FindWindowW(w!("ShiftDropHost"), None) else { return false };
        if h.is_invalid() {
            return false;
        }
        let _ = AllowSetForegroundWindow(ASFW_ANY);
        let payload = serde_json::to_vec(args).unwrap_or_default();
        let cds = COPYDATASTRUCT { dwData: 0x5D, cbData: payload.len() as u32, lpData: payload.as_ptr() as *mut _ };
        SendMessageW(h, WM_COPYDATA, Some(WPARAM(0)), Some(LPARAM(&cds as *const _ as isize)));
        true
    }
}

/// Asks a running ShiftDrop to exit and waits up to five seconds for it to go.
pub fn quit_running() {
    if forward_to_running(&["shiftdrop".into(), "--quit".into()]) {
        for _ in 0..50 {
            std::thread::sleep(std::time::Duration::from_millis(100));
            if unsafe { FindWindowW(w!("ShiftDropHost"), None) }.map(|h| h.is_invalid()).unwrap_or(true) {
                break;
            }
        }
    }
}

/// Lets native menus follow dark mode (uxtheme's undocumented SetPreferredAppMode).
fn allow_dark_menus() {
    unsafe {
        if let Ok(ux) = LoadLibraryW(w!("uxtheme.dll")) {
            if let Some(f) = GetProcAddress(ux, PCSTR(135 as *const u8)) {
                let set: extern "system" fn(i32) -> i32 = std::mem::transmute(f);
                set(1);
            }
            if let Some(f) = GetProcAddress(ux, PCSTR(136 as *const u8)) {
                let flush: extern "system" fn() = std::mem::transmute(f);
                flush();
            }
        }
    }
}

pub fn run(args: Vec<String>) -> Result<()> {
    unsafe {
        let _mutex = CreateMutexW(None, true, w!("Local\\ShiftDrop.Instance"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            forward_to_running(&args);
            return Ok(());
        }
        OleInitialize(None)?;
        allow_dark_menus();
        let inst = GetModuleHandleW(None)?;
        let wc = WNDCLASSW { lpfnWndProc: Some(host_proc), hInstance: inst.into(), lpszClassName: w!("ShiftDropHost"), ..Default::default() };
        RegisterClassW(&wc);
        let host = CreateWindowExW(WINDOW_EX_STYLE(0), w!("ShiftDropHost"), w!("ShiftDrop"), WS_POPUP, 0, 0, 0, 0, None, None, Some(inst.into()), None)?;

        let rid = RAWINPUTDEVICE { usUsagePage: 1, usUsage: 6, dwFlags: RIDEV_INPUTSINK, hwndTarget: host };
        RegisterRawInputDevices(&[rid], std::mem::size_of::<RAWINPUTDEVICE>() as u32)?;

        let mut settings = Settings::load();
        let first_run = !settings.welcomed;
        if first_run {
            settings.welcomed = true;
        }
        let caps = crate::run::caps();
        APP.with(|a| {
            *a.borrow_mut() = Some(App {
                host,
                settings: settings.clone(),
                caps,
                keyboard: Keyboard::default(),
                ledger: Ledger { jobs: vec![] },
                batch: vec![],
                taskbar_created: RegisterWindowMessageW(w!("TaskbarCreated")),
            })
        });
        if first_run {
            let _ = settings.save();
        }
        apply_settings(&settings);
        add_tray(host);
        wheel::init(on_choose)?;
        card::init()?;
        crate::float::init()?;

        handle_args(&args, first_run);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).into() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        remove_tray(host);
        Ok(())
    }
}

fn handle_args(args: &[String], first_run: bool) {
    let mut it = args.iter().skip(1).peekable();
    let mut files = vec![];
    let mut wheel_cmd = false;
    let mut background = false;
    while let Some(a) = it.next() {
        match a.as_str() {
            "--wheel" => wheel_cmd = true,
            "--background" => background = true,
            "--settings" => crate::webui::open_settings(),
            "--quit" => unsafe { PostQuitMessage(0) },
            f => files.push(PathBuf::from(f)),
        }
    }
    if wheel_cmd && !files.is_empty() {
        with(|a| {
            a.batch.extend(files);
            unsafe { SetTimer(Some(a.host), TIMER_BATCH, 220, None) };
        });
    } else if first_run && !background {
        crate::webui::open_welcome();
    }
}

fn apply_settings(s: &Settings) {
    let host = host();
    unsafe {
        let _ = UnregisterHotKey(Some(host), HOTKEY_ID);
        if let Some((mods, vk)) = parse_hotkey(&s.hotkey) {
            let _ = RegisterHotKey(Some(host), HOTKEY_ID, mods | MOD_NOREPEAT, vk);
        }
    }
}

/// "Ctrl+Alt+Space" -> (MOD_CONTROL | MOD_ALT, VK_SPACE)
pub fn parse_hotkey(s: &str) -> Option<(HOT_KEY_MODIFIERS, u32)> {
    let mut mods = HOT_KEY_MODIFIERS(0);
    let mut key = None;
    for part in s.split('+').map(|p| p.trim().to_ascii_lowercase()) {
        match part.as_str() {
            "ctrl" | "control" => mods |= MOD_CONTROL,
            "alt" => mods |= MOD_ALT,
            "shift" => mods |= MOD_SHIFT,
            "win" => mods |= MOD_WIN,
            "space" => key = Some(VK_SPACE.0 as u32),
            "enter" => key = Some(VK_RETURN.0 as u32),
            "tab" => key = Some(VK_TAB.0 as u32),
            p if p.len() == 1 && p.chars().all(|c| c.is_ascii_alphanumeric()) => key = Some(p.to_ascii_uppercase().as_bytes()[0] as u32),
            p if p.starts_with('f') && p[1..].parse::<u32>().is_ok_and(|n| (1..=24).contains(&n)) => {
                key = Some(VK_F1.0 as u32 + p[1..].parse::<u32>().unwrap() - 1)
            }
            "" => {}
            _ => return None,
        }
    }
    key.filter(|_| mods.0 != 0).map(|k| (mods, k))
}

fn tray_data(host: HWND) -> NOTIFYICONDATAW {
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: host,
        uID: 1,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP | NIF_SHOWTIP,
        uCallbackMessage: WM_TRAY,
        ..Default::default()
    };
    unsafe {
        let inst = GetModuleHandleW(None).unwrap_or_default();
        nid.hIcon = LoadImageW(Some(inst.into()), PCWSTR(1 as *const u16), IMAGE_ICON, GetSystemMetrics(SM_CXSMICON), GetSystemMetrics(SM_CYSMICON), LR_DEFAULTCOLOR | LR_SHARED)
            .map(|h| HICON(h.0))
            .unwrap_or_default();
    }
    let paused = with(|a| a.settings.paused).unwrap_or(false);
    let tip = if paused { "ShiftDrop (paused)" } else { "ShiftDrop: drag files, then tap Shift" };
    for (i, c) in tip.encode_utf16().take(127).enumerate() {
        nid.szTip[i] = c;
    }
    nid.Anonymous.uVersion = NOTIFYICON_VERSION_4;
    nid
}

fn add_tray(host: HWND) {
    unsafe {
        let nid = tray_data(host);
        let _ = Shell_NotifyIconW(NIM_ADD, &nid);
        let _ = Shell_NotifyIconW(NIM_SETVERSION, &nid);
    }
}

fn update_tray(host: HWND) {
    unsafe {
        let nid = tray_data(host);
        let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
    }
}

fn remove_tray(host: HWND) {
    unsafe {
        let nid = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: host,
            uID: 1,
            ..Default::default()
        };
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
    }
}

fn tray_menu(host: HWND) {
    unsafe {
        let Ok(m) = CreatePopupMenu() else { return };
        let paused = with(|a| a.settings.paused).unwrap_or(false);
        let undo = with(|a| a.ledger.latest().map(|j| j.snapshot()).filter(|s| s.finished && !s.undone && !s.outputs.is_empty())).flatten();
        let add = |id: usize, text: &str, flags: MENU_ITEM_FLAGS| {
            let t: Vec<u16> = text.encode_utf16().chain(Some(0)).collect();
            let _ = AppendMenuW(m, flags, id, PCWSTR(t.as_ptr()));
        };
        add(ID_SETTINGS, "Settings", MF_STRING);
        add(ID_PAUSE, if paused { "Resume" } else { "Pause" }, MF_STRING);
        if let Some(s) = undo {
            let what = match s.outputs.len() {
                1 => s.outputs[0].file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
                n => format!("{n} files"),
            };
            add(ID_UNDO, &format!("Undo: {what}"), MF_STRING);
        }
        add(0, "", MF_SEPARATOR);
        add(ID_ABOUT, "How to use", MF_STRING);
        add(ID_QUIT, "Quit ShiftDrop", MF_STRING);
        let mut p = POINT::default();
        let _ = GetCursorPos(&mut p);
        let _ = SetForegroundWindow(host);
        let cmd = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN, p.x, p.y, None, host, None);
        let _ = PostMessageW(Some(host), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(m);
        match cmd.0 as usize {
            ID_SETTINGS => crate::webui::open_settings(),
            ID_ABOUT => crate::webui::open_welcome(),
            ID_PAUSE => {
                let s = with(|a| {
                    a.settings.paused = !a.settings.paused;
                    a.settings.clone()
                });
                if let Some(s) = s {
                    let _ = s.save();
                }
                update_tray(host);
            }
            ID_UNDO => {
                if let Some(j) = with(|a| a.ledger.latest().cloned()).flatten() {
                    if shell::recycle(&j.snapshot().outputs) {
                        j.mark_undone();
                    }
                }
            }
            ID_QUIT => PostQuitMessage(0),
            _ => {}
        }
    }
}

fn on_key(vk: u16, pressed: bool) {
    if vk == VK_ESCAPE.0 && pressed && wheel::mode() == Some(Mode::Drag) {
        wheel::escape();
        return;
    }
    // A click-mode wheel reads its own keys. Raw input can also arrive after the hotkey that opened
    // it (posted messages are retrieved before input), so the shortcut's Ctrl/Alt must not swap wheels.
    if wheel::mode() == Some(Mode::Click) {
        return;
    }
    let r = with(|a| {
        if a.settings.paused {
            return None;
        }
        let keys = a.settings.keys.clone();
        let open = wheel::is_open();
        let kind = a.keyboard.key(vk, pressed, &keys, || open || crate::trigger::drag_in_progress())?;
        Some((kind, open, a.settings.clone(), a.caps))
    })
    .flatten();
    if let Some((kind, open, s, caps)) = r {
        if open {
            wheel::swap(kind);
        } else {
            wheel::open(kind, Mode::Drag, vec![], &s, caps);
        }
    }
}

fn open_click_wheel(files: Vec<PathBuf>) {
    if files.is_empty() {
        return;
    }
    if let Some((s, caps)) = with(|a| (a.settings.clone(), a.caps)) {
        let kind = [WheelKind::Convert, WheelKind::Tools, WheelKind::Actions]
            .into_iter()
            .find(|&k| crate::catalog::wedges(k, &files, &caps).iter().any(|w| !s.hidden.contains(&w.id)))
            .unwrap_or(WheelKind::Convert);
        wheel::open(kind, Mode::Click, files, &s, caps);
    }
}

fn start_job(title: String, work: Work, files: Vec<PathBuf>, anchor: POINT) -> Option<Arc<Job>> {
    let (mut prefs, palette) = with(|a| {
        let mut p = a.settings.prefs.clone();
        p.output_dir = a.settings.output_dir.clone();
        (p, theme::palette(&a.settings))
    })?;
    let _ = &mut prefs;
    let job = crate::jobs::start(title, work, files, prefs);
    with(|a| a.ledger.push(job.clone()));
    card::show(job.clone(), anchor, palette);
    Some(job)
}

pub fn run_tool_with(tool: crate::catalog::ToolId, params: crate::tools::Params, files: Vec<PathBuf>, anchor: POINT) {
    let title = crate::catalog::tool_label(tool).2.to_string();
    if let Some(job) = start_job(title, Work::Tool(tool, params), files.clone(), anchor) {
        watch_reveal(job, files);
    }
}

fn watch_reveal(job: Arc<Job>, _files: Vec<PathBuf>) {
    if !with(|a| a.settings.reveal).unwrap_or(false) {
        return;
    }
    std::thread::spawn(move || {
        loop {
            std::thread::sleep(std::time::Duration::from_millis(200));
            let s = job.snapshot();
            if s.finished {
                if !s.outputs.is_empty() && !s.cancelled {
                    let outs = s.outputs.clone();
                    let _com = crate::com::Com::sta();
                    shell::reveal(&outs);
                }
                break;
            }
        }
    });
}

fn on_choose(c: Choice) {
    if c.files.is_empty() {
        return;
    }
    let host = host();
    match c.id {
        WedgeId::To(f) => {
            let title = format!("Converting to {}", f.label());
            if let Some(job) = start_job(title, Work::Convert(f), c.files.clone(), c.anchor) {
                watch_reveal(job, c.files);
            }
        }
        WedgeId::Tool(t) => {
            let kind = kind_of(&c.files[0]);
            if opens_editor(t, kind) {
                crate::webui::open_editor(t, c.files, c.anchor);
            } else {
                let params = default_params(t);
                run_tool_with(t, params, c.files, c.anchor);
            }
        }
        WedgeId::Action(a) => match a {
            ActionId::Copy => {
                shell::copy_files(&c.files, host);
            }
            ActionId::CopyPath => {
                let text = c.files.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join("\r\n");
                shell::copy_text(&text, host);
            }
            ActionId::Terminal => {
                let dir = if c.files[0].is_dir() { c.files[0].clone() } else { c.files[0].parent().map(|p| p.to_path_buf()).unwrap_or_default() };
                shell::terminal(&dir);
            }
            ActionId::Move => {
                if let Some(dest) = shell::pick_folder(host, "Move to") {
                    shell::move_to(&c.files, &dest, host);
                }
            }
            ActionId::Share => {
                shell::share(&c.files, host);
            }
            ActionId::Float => crate::float::add(c.files, c.anchor),
            ActionId::Zip => {
                if let Some(job) = start_job("Compressing to ZIP".into(), Work::Zip, c.files.clone(), c.anchor) {
                    watch_reveal(job, c.files);
                }
            }
        },
    }
}

/// Parameters for tools run straight from the wheel without a window.
pub fn default_params(t: crate::catalog::ToolId) -> crate::tools::Params {
    use crate::catalog::ToolId::*;
    use crate::tools::*;
    let prefs = settings().prefs;
    match t {
        Compress => Params::Compress(crate::tools::Compress { squeeze: Squeeze::Level { level: prefs.compress_level }, ..Default::default() }),
        CutOut => Params::CutOut,
        Metadata => Params::Metadata(crate::tools::Metadata { strip_all: true, ..Default::default() }),
        CreatePdf => Params::CreatePdf,
        Mute => Params::Mute,
        Split => Params::Split(crate::tools::Split::EachPage),
        Extract => Params::Extract,
        Normalize => Params::Normalize(Default::default()),
        Snapshot => Params::Snapshot(Default::default()),
        Speed => Params::Speed(Default::default()),
        _ => Params::Extract,
    }
}

pub fn show_details(title: &str, text: &str) {
    crate::webui::open_details(title, text);
}

/// Called by the settings window after it saved.
pub fn settings_changed() {
    let s = Settings::load();
    let old = with(|a| {
        let old = a.settings.clone();
        a.settings = s.clone();
        a.caps = crate::run::caps();
        old
    });
    if let Some(old) = old {
        if old.context_menu != s.context_menu {
            shell::set_context_menu(s.context_menu);
        }
    }
    apply_settings(&s);
    update_tray(host());
    crate::float::refresh_theme();
}

fn min_keyboard_raw_input_size() -> usize {
    std::mem::size_of::<RAWINPUTHEADER>() + std::mem::size_of::<RAWKEYBOARD>()
}

fn raw_key(lp: LPARAM) -> Option<(u16, bool)> {
    unsafe {
        let mut size = 0u32;
        let hdr = std::mem::size_of::<RAWINPUTHEADER>() as u32;
        GetRawInputData(HRAWINPUT(lp.0 as _), RID_INPUT, None, &mut size, hdr);
        if (size as usize) < min_keyboard_raw_input_size() {
            return None;
        }
        let mut buf = vec![0u8; (size as usize).max(std::mem::size_of::<RAWINPUT>())];
        if GetRawInputData(HRAWINPUT(lp.0 as _), RID_INPUT, Some(buf.as_mut_ptr() as _), &mut size, hdr) != size {
            return None;
        }
        let ri = &*(buf.as_ptr() as *const RAWINPUT);
        if ri.header.dwType != RIM_TYPEKEYBOARD.0 {
            return None;
        }
        let kb = ri.data.keyboard;
        Some((kb.VKey, kb.Flags & RI_KEY_BREAK as u16 == 0))
    }
}

unsafe extern "system" fn host_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_INPUT => {
                if let Some((vk, down)) = raw_key(lp) {
                    on_key(vk, down);
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_TRAY => {
                let ev = (lp.0 & 0xFFFF) as u32;
                if ev == WM_RBUTTONUP || ev == WM_CONTEXTMENU {
                    tray_menu(hwnd);
                } else if ev == WM_LBUTTONUP || ev == NIN_SELECT {
                    crate::webui::open_settings();
                }
                LRESULT(0)
            }
            WM_HOTKEY if wp.0 as i32 == HOTKEY_ID => {
                if !with(|a| a.settings.paused).unwrap_or(true) {
                    open_click_wheel(shell::explorer_selection());
                }
                LRESULT(0)
            }
            WM_COPYDATA => {
                let cds = &*(lp.0 as *const COPYDATASTRUCT);
                if cds.dwData == 0x5D {
                    let bytes = std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize);
                    if let Ok(args) = serde_json::from_slice::<Vec<String>>(bytes) {
                        handle_args(&args, false);
                    }
                }
                LRESULT(1)
            }
            WM_TIMER if wp.0 == TIMER_BATCH => {
                let _ = KillTimer(Some(hwnd), TIMER_BATCH);
                let files = with(|a| std::mem::take(&mut a.batch)).unwrap_or_default();
                let mut uniq: Vec<PathBuf> = vec![];
                for f in files {
                    if !uniq.contains(&f) {
                        uniq.push(f);
                    }
                }
                open_click_wheel(uniq);
                LRESULT(0)
            }
            WM_SETTINGS_CHANGED => {
                settings_changed();
                LRESULT(0)
            }
            WM_SETTINGCHANGE => {
                crate::float::refresh_theme();
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            m if m == with(|a| a.taskbar_created).unwrap_or(u32::MAX) => {
                add_tray(hwnd);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hotkeys_parse_with_any_spacing_and_case() {
        assert_eq!(parse_hotkey("Ctrl+Alt+Space"), Some((MOD_CONTROL | MOD_ALT, VK_SPACE.0 as u32)));
        assert_eq!(parse_hotkey(" ctrl + shift + d "), Some((MOD_CONTROL | MOD_SHIFT, b'D' as u32)));
        assert_eq!(parse_hotkey("Win+F12"), Some((MOD_WIN, VK_F12.0 as u32)));
    }

    #[test]
    fn a_hotkey_without_a_modifier_or_with_junk_is_refused() {
        assert_eq!(parse_hotkey("Space"), None);
        assert_eq!(parse_hotkey("Ctrl+Banana"), None);
        assert_eq!(parse_hotkey(""), None);
    }

    #[test]
    fn raw_keyboard_packet_size_is_not_larger_than_union() {
        // On x64 Windows, RAWINPUT is 48 bytes (sized for RAWMOUSE) while keyboard packets are 40 bytes.
        assert_eq!(min_keyboard_raw_input_size(), std::mem::size_of::<RAWINPUTHEADER>() + std::mem::size_of::<RAWKEYBOARD>());
        assert!(min_keyboard_raw_input_size() <= std::mem::size_of::<RAWINPUT>());
    }
}
