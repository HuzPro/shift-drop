//! Settings, welcome, details and tool-editor windows: WebView2 pages on Windows 11's acrylic glass.
//! Pages talk to us with `postMessage` JSON (see ui/bridge.js).

use std::cell::RefCell;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    CreateCoreWebView2ControllerCompletedHandler, CreateCoreWebView2EnvironmentCompletedHandler, NavigationCompletedEventHandler,
    WebMessageReceivedEventHandler, take_pwstr,
};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint};
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, HSTRING, PCWSTR, w};

use crate::catalog::{Kind, ToolId, kind_of};
use crate::settings::{Colourway, Settings};

mod assets {
    include!(concat!(env!("OUT_DIR"), "/ui_assets.rs"));
}

const WM_RESULT: u32 = WM_APP + 30;

#[derive(Clone)]
enum Page {
    Settings,
    Welcome,
    Details { title: String, text: String },
    Editor { tool: ToolId, files: Vec<PathBuf>, anchor: POINT },
}

struct Web {
    hwnd: HWND,
    page: Page,
    controller: Option<ICoreWebView2Controller>,
    webview: Option<ICoreWebView2>,
}

thread_local! {
    static ENV: RefCell<Option<ICoreWebView2Environment>> = const { RefCell::new(None) };
    static PENDING: RefCell<Vec<HWND>> = const { RefCell::new(vec![]) };
    static WINDOWS: RefCell<Vec<Web>> = const { RefCell::new(vec![]) };
    static ENV_STARTED: RefCell<bool> = const { RefCell::new(false) };
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn local_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("ShiftDrop")
}

pub fn previews_dir() -> PathBuf {
    let d = std::env::temp_dir().join("ShiftDrop").join("previews");
    let _ = std::fs::create_dir_all(&d);
    d
}

/// Writes the embedded pages to disk once per build so WebView2 can serve them from a folder.
fn ui_dir() -> PathBuf {
    let mut h: u64 = 0xcbf29ce484222325;
    for (name, bytes) in assets::ASSETS {
        for b in name.bytes().chain(bytes.iter().copied()) {
            h = (h ^ b as u64).wrapping_mul(0x100000001b3);
        }
    }
    let dir = local_dir().join("ui").join(format!("{h:016x}"));
    if !dir.join(".complete").exists() {
        for (name, bytes) in assets::ASSETS {
            let p = dir.join(name);
            let _ = std::fs::create_dir_all(p.parent().unwrap());
            let _ = std::fs::write(&p, bytes);
        }
        let _ = std::fs::write(dir.join(".complete"), b"");
        if let Ok(rd) = std::fs::read_dir(local_dir().join("ui")) {
            for e in rd.flatten() {
                if e.path() != dir {
                    let _ = std::fs::remove_dir_all(e.path());
                }
            }
        }
    }
    dir
}

fn theme_msg(s: &Settings) -> Value {
    let (a, b) = crate::theme::accent_rgb(s.colourway);
    let hex = |c: (u8, u8, u8)| format!("#{:02x}{:02x}{:02x}", c.0, c.1, c.2);
    let pal = crate::theme::palette(s);
    json!({ "t": "theme", "dark": pal.dark, "solid": !transparency_on(), "accent1": hex(a), "accent2": hex(b) })
}

fn transparency_on() -> bool {
    use windows::Win32::System::Registry::*;
    let mut v: u32 = 1;
    let mut n = 4u32;
    unsafe {
        let _ = RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("EnableTransparency"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut v as *mut u32 as *mut _),
            Some(&mut n),
        );
    }
    v != 0
}

fn page_file(p: &Page) -> &'static str {
    match p {
        Page::Settings => "settings.html",
        Page::Welcome => "welcome.html",
        Page::Details { .. } => "details.html",
        Page::Editor { .. } => "editor.html",
    }
}

/// Which editor page a tool uses for this kind of file.
pub fn editor_key(tool: ToolId, kind: Kind) -> String {
    let fam = match kind {
        Kind::Image | Kind::Svg => "image",
        Kind::Video | Kind::Gif => "video",
        Kind::Audio => "audio",
        Kind::Pdf => "pdf",
        _ => "file",
    };
    let t = format!("{tool:?}").to_lowercase();
    match tool {
        ToolId::Metadata | ToolId::Join | ToolId::Merge | ToolId::Collage | ToolId::Organize | ToolId::Speed | ToolId::Snapshot
        | ToolId::Normalize | ToolId::Channels | ToolId::Visualize | ToolId::Bleep => t,
        ToolId::Trim => "trim_media".into(),
        ToolId::Compress => format!("compress_{}", if matches!(fam, "video" | "audio") { "media" } else { fam }),
        _ => format!("{t}_{fam}"),
    }
}

fn existing(pred: impl Fn(&Page) -> bool) -> Option<HWND> {
    WINDOWS.with(|w| w.borrow().iter().find(|x| pred(&x.page)).map(|x| x.hwnd))
}

pub fn open_settings() {
    if let Some(h) = existing(|p| matches!(p, Page::Settings)) {
        focus(h);
        return;
    }
    open(Page::Settings, 880.0, 640.0, None);
}

pub fn open_welcome() {
    if let Some(h) = existing(|p| matches!(p, Page::Welcome)) {
        focus(h);
        return;
    }
    open(Page::Welcome, 860.0, 600.0, None);
}

pub fn open_details(title: &str, text: &str) {
    open(Page::Details { title: title.into(), text: text.into() }, 560.0, 440.0, None);
}

pub fn open_editor(tool: ToolId, files: Vec<PathBuf>, anchor: POINT) {
    let wide_tool = matches!(tool, ToolId::Organize | ToolId::Merge | ToolId::Join | ToolId::Collage);
    let (w, h) = if wide_tool { (1100.0, 740.0) } else { (1060.0, 720.0) };
    open(Page::Editor { tool, files, anchor }, w, h, Some(anchor));
}

fn focus(h: HWND) {
    unsafe {
        let _ = ShowWindow(h, SW_RESTORE);
        let _ = SetForegroundWindow(h);
    }
}

fn open(page: Page, w_dip: f32, h_dip: f32, near: Option<POINT>) {
    crate::log::write(&format!("webview: open {}", page_file(&page)));
    let hwnd = match create_window(&page, w_dip, h_dip, near) {
        Ok(h) => h,
        Err(e) => {
            crate::log::write(&format!("web window: {e}"));
            return;
        }
    };
    WINDOWS.with(|w| w.borrow_mut().push(Web { hwnd, page, controller: None, webview: None }));
    let ready = ENV.with(|e| e.borrow().clone());
    match ready {
        Some(env) => attach(&env, hwnd),
        None => {
            PENDING.with(|p| p.borrow_mut().push(hwnd));
            start_env();
        }
    }
}

fn start_env() {
    if ENV_STARTED.with(|s| std::mem::replace(&mut *s.borrow_mut(), true)) {
        return;
    }
    let data = local_dir().join("WebView2");
    let data_w = HSTRING::from(data.as_os_str());
    crate::log::write(&format!("webview: creating environment in {}", data.display()));
    let handler = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(move |res, env| {
        crate::log::write(&format!("webview: environment {res:?}"));
        ENV_STARTED.with(|s| *s.borrow_mut() = false);
        match (res, env) {
            (Ok(()), Some(env)) => {
                ENV.with(|e| *e.borrow_mut() = Some(env.clone()));
                for h in PENDING.with(|p| std::mem::take(&mut *p.borrow_mut())) {
                    attach(&env, h);
                }
            }
            (r, _) => {
                crate::log::write(&format!("WebView2 unavailable: {r:?}"));
                for h in PENDING.with(|p| std::mem::take(&mut *p.borrow_mut())) {
                    unsafe {
                        let _ = DestroyWindow(h);
                    }
                }
                unsafe {
                    MessageBoxW(
                        None,
                        w!("ShiftDrop needs the Microsoft Edge WebView2 Runtime for this window. Install it from microsoft.com/edge/webview2 and try again."),
                        w!("ShiftDrop"),
                        MB_ICONWARNING,
                    );
                }
            }
        }
        Ok(())
    }));
    unsafe {
        let r = CreateCoreWebView2EnvironmentWithOptions(PCWSTR::null(), &data_w, None::<&ICoreWebView2EnvironmentOptions>, &handler);
        if let Err(e) = r {
            crate::log::write(&format!("WebView2 environment: {e}"));
            ENV_STARTED.with(|s| *s.borrow_mut() = false);
            for h in PENDING.with(|p| std::mem::take(&mut *p.borrow_mut())) {
                let _ = DestroyWindow(h);
            }
            MessageBoxW(
                None,
                w!("ShiftDrop needs the Microsoft Edge WebView2 Runtime for this window. Install it from microsoft.com/edge/webview2 and try again."),
                w!("ShiftDrop"),
                MB_ICONWARNING,
            );
        }
    }
}

fn create_window(page: &Page, w_dip: f32, h_dip: f32, near: Option<POINT>) -> windows::core::Result<HWND> {
    unsafe {
        let inst = windows::Win32::System::LibraryLoader::GetModuleHandleW(None)?;
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            let icon = LoadIconW(Some(inst.into()), PCWSTR(1 as *const u16)).unwrap_or_default();
            let wc = WNDCLASSW {
                lpfnWndProc: Some(wndproc),
                hInstance: inst.into(),
                lpszClassName: w!("ShiftDropWeb"),
                hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
                hIcon: icon,
                ..Default::default()
            };
            RegisterClassW(&wc);
        });
        let mut p = near.unwrap_or_default();
        if near.is_none() {
            let _ = GetCursorPos(&mut p);
        }
        let mon = MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST);
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let s = dx as f32 / 96.0;
        let mut mi = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() };
        let _ = GetMonitorInfoW(mon, &mut mi);
        let work = mi.rcWork;
        let (w, h) = (((w_dip * s) as i32).min(work.right - work.left), ((h_dip * s) as i32).min(work.bottom - work.top));
        let x = work.left + (work.right - work.left - w) / 2;
        let y = work.top + (work.bottom - work.top - h) / 2;
        let title = match page {
            Page::Settings => "ShiftDrop settings".to_string(),
            Page::Welcome => "Welcome to ShiftDrop".to_string(),
            Page::Details { title, .. } => title.clone(),
            Page::Editor { tool, .. } => crate::catalog::tool_label(*tool).2.to_string(),
        };
        let t = wide(&title);
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("ShiftDropWeb"),
            PCWSTR(t.as_ptr()),
            WS_OVERLAPPEDWINDOW,
            x,
            y,
            w,
            h,
            None,
            None,
            Some(inst.into()),
            None,
        )?;
        style_glass(hwnd, &crate::app::settings());
        Ok(hwnd)
    }
}

/// Dark or light caption plus Windows 11 acrylic behind the whole window.
fn style_glass(hwnd: HWND, s: &Settings) {
    let dark = crate::theme::palette(s).dark;
    unsafe {
        let d = BOOL::from(dark);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &d as *const _ as _, 4);
        let backdrop = DWMSBT_TRANSIENTWINDOW;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_SYSTEMBACKDROP_TYPE, &backdrop as *const _ as _, 4);
        let round = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE, &round as *const _ as _, 4);
        let m = MARGINS { cxLeftWidth: -1, cxRightWidth: -1, cyTopHeight: -1, cyBottomHeight: -1 };
        let _ = DwmExtendFrameIntoClientArea(hwnd, &m);
    }
}

fn attach(env: &ICoreWebView2Environment, hwnd: HWND) {
    let handler = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |res, controller| {
        crate::log::write(&format!("webview: controller {res:?}"));
        let Some(controller) = controller.filter(|_| res.is_ok()) else {
            crate::log::write(&format!("WebView2 controller: {res:?}"));
            return Ok(());
        };
        unsafe {
            let mut r = RECT::default();
            let _ = GetClientRect(hwnd, &mut r);
            let _ = controller.SetBounds(r);
            if let Ok(c2) = controller.cast::<ICoreWebView2Controller2>() {
                let _ = c2.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR { A: 0, R: 0, G: 0, B: 0 });
            }
            let webview = controller.CoreWebView2()?;
            let settings = webview.Settings()?;
            let _ = settings.SetAreDevToolsEnabled(cfg!(debug_assertions));
            let _ = settings.SetIsStatusBarEnabled(false);
            let _ = settings.SetIsZoomControlEnabled(false);
            let _ = settings.SetAreDefaultContextMenusEnabled(cfg!(debug_assertions));
            if let Ok(s3) = settings.cast::<ICoreWebView2Settings3>() {
                let _ = s3.SetAreBrowserAcceleratorKeysEnabled(false);
            }
            let wv3: ICoreWebView2_3 = webview.cast()?;
            let ui = HSTRING::from(ui_dir().as_os_str());
            wv3.SetVirtualHostNameToFolderMapping(w!("app.shiftdrop"), &ui, COREWEBVIEW2_HOST_RESOURCE_ACCESS_KIND_ALLOW)?;
            let prev = HSTRING::from(previews_dir().as_os_str());
            wv3.SetVirtualHostNameToFolderMapping(w!("previews.shiftdrop"), &prev, COREWEBVIEW2_HOST_RESOURCE_ACCESS_KIND_ALLOW)?;
            let page = WINDOWS.with(|ws| ws.borrow().iter().find(|x| x.hwnd == hwnd).map(|x| x.page.clone()));
            let Some(page) = page else { return Ok(()) };
            if let Page::Editor { files, .. } = &page {
                if let Some(dir) = files.first().and_then(|f| f.parent()) {
                    let d = HSTRING::from(dir.as_os_str());
                    let _ = wv3.SetVirtualHostNameToFolderMapping(w!("media.shiftdrop"), &d, COREWEBVIEW2_HOST_RESOURCE_ACCESS_KIND_ALLOW);
                }
            }
            let mut token = 0i64;
            webview.add_WebMessageReceived(
                &WebMessageReceivedEventHandler::create(Box::new(move |_, args| {
                    if let Some(args) = args {
                        let mut p = windows::core::PWSTR::null();
                        if args.TryGetWebMessageAsString(&mut p).is_ok() {
                            let s = take_pwstr(p);
                            if let Ok(v) = serde_json::from_str::<Value>(&s) {
                                on_message(hwnd, v);
                            }
                        }
                    }
                    Ok(())
                })),
                &mut token,
            )?;
            webview.add_NavigationCompleted(
                &NavigationCompletedEventHandler::create(Box::new(move |_, _| {
                    crate::log::write("webview: navigation completed");
                    let _ = ShowWindow(hwnd, SW_SHOW);
                    if let Some(c) = WINDOWS.with(|ws| ws.borrow().iter().find(|x| x.hwnd == hwnd).and_then(|x| x.controller.clone())) {
                        let _ = c.SetIsVisible(true);
                        let mut r = RECT::default();
                        let _ = GetClientRect(hwnd, &mut r);
                        let _ = c.SetBounds(r);
                    }
                    let _ = SetForegroundWindow(hwnd);
                    Ok(())
                })),
                &mut token,
            )?;
            let url = HSTRING::from(format!("https://app.shiftdrop/{}", page_file(&page)));
            webview.Navigate(&url)?;
            WINDOWS.with(|ws| {
                if let Some(x) = ws.borrow_mut().iter_mut().find(|x| x.hwnd == hwnd) {
                    x.controller = Some(controller.clone());
                    x.webview = Some(webview.clone());
                }
            });
        }
        Ok(())
    }));
    unsafe {
        if let Err(e) = env.CreateCoreWebView2Controller(hwnd, &handler) {
            crate::log::write(&format!("WebView2 controller: {e}"));
        }
    }
}

use windows::core::Interface;

fn send(hwnd: HWND, v: &Value) {
    let wv = WINDOWS.with(|ws| ws.borrow().iter().find(|x| x.hwnd == hwnd).and_then(|x| x.webview.clone()));
    if let Some(wv) = wv {
        let s = HSTRING::from(v.to_string());
        unsafe {
            let _ = wv.PostWebMessageAsJson(&s);
        }
    }
}

fn close(hwnd: HWND) {
    unsafe {
        let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
}

fn file_info(p: &Path) -> Value {
    let size = std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
    json!({ "path": p, "name": p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), "size": size, "kind": format!("{:?}", kind_of(p)) })
}

fn all_wedges() -> Value {
    use crate::catalog::*;
    let caps = Caps { heic_encode: true, word: true, excel: true, powerpoint: true, cutout_model: true };
    let samples = ["a.jpg", "a.svg", "a.gif", "a.mp3", "a.mp4", "a.pdf", "a.docx", "a.xlsx", "a.csv", "a.pptx", "a.md", "a.srt", "a.zip"];
    let mut seen: Vec<WedgeId> = vec![];
    let mut groups = json!({ "convert": [], "tools": [], "actions": [] });
    for (wheel, key) in [(WheelKind::Convert, "convert"), (WheelKind::Tools, "tools"), (WheelKind::Actions, "actions")] {
        for s in samples {
            for many in [1usize, 2] {
                let files: Vec<PathBuf> = (0..many).map(|i| PathBuf::from(format!("{i}{s}"))).collect();
                for w in wedges(wheel, &files, &caps) {
                    if !seen.contains(&w.id) {
                        seen.push(w.id);
                        groups[key].as_array_mut().unwrap().push(json!({ "id": w.id, "label": w.label }));
                    }
                }
            }
        }
    }
    groups
}

fn init_payload(page: &Page) -> Value {
    let s = crate::app::settings();
    match page {
        Page::Settings | Page::Welcome => {
            let colourways: Vec<Value> = [
                (Colourway::Apricot, "Apricot"),
                (Colourway::Accent, "Windows accent"),
                (Colourway::Mint, "Mint"),
                (Colourway::Lavender, "Lavender"),
                (Colourway::Rose, "Rose"),
                (Colourway::Graphite, "Graphite"),
            ]
            .iter()
            .map(|(c, label)| {
                let (a, b) = crate::theme::accent_rgb(*c);
                json!({ "name": c, "label": label, "a1": format!("#{:02x}{:02x}{:02x}", a.0, a.1, a.2), "a2": format!("#{:02x}{:02x}{:02x}", b.0, b.1, b.2) })
            })
            .collect();
            json!({ "t": "init", "settings": s, "startup": crate::shell::starts_with_windows(), "version": env!("CARGO_PKG_VERSION"),
                    "colourways": colourways, "wedges": all_wedges() })
        }
        Page::Details { title, text } => json!({ "t": "init", "title": title, "text": text }),
        Page::Editor { tool, files, .. } => {
            let kind = kind_of(&files[0]);
            let mut hosts = json!({ "previews.shiftdrop": previews_dir() });
            if let Some(dir) = files[0].parent() {
                hosts["media.shiftdrop"] = json!(dir);
            }
            json!({ "t": "init", "editor": editor_key(*tool, kind), "tool": tool, "kind": kind,
                    "title": crate::catalog::tool_label(*tool).2, "files": files.iter().map(|f| file_info(f)).collect::<Vec<_>>(),
                    "hosts": hosts, "prefs": s.prefs })
        }
    }
}

fn on_message(hwnd: HWND, m: Value) {
    let t = m["t"].as_str().unwrap_or("").to_string();
    let page = WINDOWS.with(|ws| ws.borrow().iter().find(|x| x.hwnd == hwnd).map(|x| x.page.clone()));
    let Some(page) = page else { return };
    match t.as_str() {
        "ready" => {
            send(hwnd, &theme_msg(&crate::app::settings()));
            send(hwnd, &init_payload(&page));
        }
        "close" => close(hwnd),
        "save" => {
            if let Ok(s) = serde_json::from_value::<Settings>(m["settings"].clone()) {
                if s.save().is_ok() {
                    crate::app::settings_changed();
                    for h in WINDOWS.with(|ws| ws.borrow().iter().map(|x| x.hwnd).collect::<Vec<_>>()) {
                        style_glass(h, &s);
                        send(h, &theme_msg(&s));
                    }
                }
            }
        }
        "preview_theme" => {
            if let Ok(s) = serde_json::from_value::<Settings>(m["settings"].clone()) {
                style_glass(hwnd, &s);
                send(hwnd, &theme_msg(&s));
            }
        }
        "startup" => crate::shell::set_start_with_windows(m["on"].as_bool().unwrap_or(false)),
        "open_logs" => {
            let dir = crate::settings::data_dir();
            let _ = std::process::Command::new("explorer.exe").arg(dir).spawn();
        }
        "tour" => open_welcome(),
        "open_settings" => open_settings(),
        "copy_text" => {
            if let Some(text) = m["text"].as_str() {
                crate::shell::copy_text(text, hwnd);
            }
        }
        "welcome_done" => {
            crate::shell::set_start_with_windows(m["startup"].as_bool().unwrap_or(true));
            let mut s = crate::app::settings();
            s.context_menu = m["context_menu"].as_bool().unwrap_or(true);
            let _ = s.save();
            crate::app::settings_changed();
            crate::shell::set_context_menu(s.context_menu);
            close(hwnd);
        }
        "apply" => {
            if let Page::Editor { tool, files, anchor } = page {
                match serde_json::from_value::<crate::tools::Params>(m["params"].clone()) {
                    Ok(p) => {
                        close(hwnd);
                        crate::app::run_tool_with(tool, p, files, anchor);
                    }
                    Err(e) => crate::log::write(&format!("editor params: {e}: {}", m["params"])),
                }
            }
        }
        "call" => {
            let id = m["id"].clone();
            let f = m["fn"].as_str().unwrap_or("").to_string();
            let args = m["args"].as_array().cloned().unwrap_or_default();
            if f == "pick_folder" {
                let r = crate::shell::pick_folder(hwnd, "Save results to").map(|p| json!(p)).unwrap_or(Value::Null);
                send(hwnd, &json!({ "t": "result", "id": id, "ok": true, "value": r }));
                return;
            }
            let h = hwnd.0 as isize;
            std::thread::spawn(move || {
                let _com = crate::com::Com::mta();
                let r = crate::editor_rpc::call(&f, &args);
                let msg = match r {
                    Ok(v) => json!({ "t": "result", "id": id, "ok": true, "value": v }),
                    Err(e) => json!({ "t": "result", "id": id, "ok": false, "error": e }),
                };
                let boxed = Box::into_raw(Box::new(msg.to_string()));
                unsafe {
                    if PostMessageW(Some(HWND(h as _)), WM_RESULT, WPARAM(0), LPARAM(boxed as isize)).is_err() {
                        drop(Box::from_raw(boxed));
                    }
                }
            });
        }
        _ => {}
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_SIZE => {
                let c = WINDOWS.with(|ws| ws.borrow().iter().find(|x| x.hwnd == hwnd).and_then(|x| x.controller.clone()));
                if let Some(c) = c {
                    let mut r = RECT::default();
                    let _ = GetClientRect(hwnd, &mut r);
                    let _ = c.SetBounds(r);
                }
                LRESULT(0)
            }
            WM_RESULT => {
                let s = Box::from_raw(lp.0 as *mut String);
                let wv = WINDOWS.with(|ws| ws.borrow().iter().find(|x| x.hwnd == hwnd).and_then(|x| x.webview.clone()));
                if let Some(wv) = wv {
                    let _ = wv.PostWebMessageAsJson(&HSTRING::from(s.as_str()));
                }
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_ACTIVATE if wp.0 & 0xFFFF != 0 => {
                // hand focus to the page so the click that activated the window also reaches it
                let c = WINDOWS.with(|ws| ws.borrow().iter().find(|x| x.hwnd == hwnd).and_then(|x| x.controller.clone()));
                if let Some(c) = c {
                    let _ = c.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC);
                }
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_SETTINGCHANGE => {
                let s = crate::app::settings();
                style_glass(hwnd, &s);
                send(hwnd, &theme_msg(&s));
                DefWindowProcW(hwnd, msg, wp, lp)
            }
            WM_GETMINMAXINFO => {
                let mmi = &mut *(lp.0 as *mut MINMAXINFO);
                mmi.ptMinTrackSize = POINT { x: 640, y: 460 };
                LRESULT(0)
            }
            WM_DESTROY => {
                let gone = WINDOWS.with(|ws| {
                    let mut ws = ws.borrow_mut();
                    let i = ws.iter().position(|x| x.hwnd == hwnd)?;
                    Some(ws.remove(i))
                });
                if let Some(Web { controller: Some(c), .. }) = gone {
                    let _ = c.Close();
                }
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
}
