//! HTML to PDF through a WebView2 that is never shown, on its own STA thread with its own message
//! loop. Scripts are off and nothing is fetched from the network.

use std::fs;
use std::path::Path;
use std::sync::{Mutex, mpsc};
use std::time::{Duration, Instant};

use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    CreateCoreWebView2ControllerCompletedHandler, CreateCoreWebView2EnvironmentCompletedHandler,
    NavigationCompletedEventHandler, PrintToPdfCompletedHandler, WebResourceRequestedEventHandler,
};
use windows::Win32::Foundation::{E_POINTER, HWND, RECT};
use windows::Win32::Globalization::{GetLocaleInfoEx, LOCALE_IMEASURE};
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyWindow, DispatchMessageW, MSG, MsgWaitForMultipleObjects, PM_REMOVE, PeekMessageW, QS_ALLINPUT,
    TranslateMessage, WS_EX_TOOLWINDOW, WS_POPUP, CreateWindowExW,
};
use windows::core::{BOOL, HSTRING, Interface, PCWSTR, PWSTR, w};

use super::file_url;
use crate::office::{Scratch, local_dir, on_sta};
use crate::ops::{Ctx, OpError, OpResult};

pub enum Page<'a> {
    /// An HTML file; relative links and images resolve from its folder.
    File(&'a Path),
    /// A complete HTML document.
    Markup(&'a str),
}

/// Prints `page` to the PDF `out` (Letter or A4 by the user's locale).
pub fn html_to_pdf(page: Page, out: &Path, ctx: &Ctx) -> OpResult<()> {
    static PRINT_LOCK: Mutex<()> = Mutex::new(());
    runtime_installed()?;
    let _guard = PRINT_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    ctx.check()?;
    let scratch = Scratch::new()?;
    let file = match page {
        Page::File(p) => std::path::absolute(p)?,
        Page::Markup(html) => {
            let p = scratch.path().join("page.html");
            fs::write(&p, html)?;
            p
        }
    };
    let pdf = scratch.path().join("out.pdf");
    let url = file_url(&file);
    std::thread::scope(|s| s.spawn(|| on_sta(|| render(&url, &pdf, ctx))).join())
        .unwrap_or_else(|_| Err(OpError::Failed("The PDF renderer crashed.".into())))?;
    fs::copy(&pdf, out)?;
    Ok(())
}

fn runtime_installed() -> OpResult<()> {
    let mut version = PWSTR::null();
    let found = unsafe { GetAvailableCoreWebView2BrowserVersionString(PCWSTR::null(), &mut version) }.is_ok()
        && !version.is_null();
    if !version.is_null() {
        unsafe { CoTaskMemFree(Some(version.0 as _)) };
    }
    if found {
        Ok(())
    } else {
        Err(OpError::Unsupported("Saving as PDF needs the Microsoft Edge WebView2 Runtime, which isn't installed.".into()))
    }
}

struct Window(HWND);

impl Drop for Window {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.0);
        }
    }
}

struct Controller(ICoreWebView2Controller);

impl Drop for Controller {
    fn drop(&mut self) {
        unsafe {
            let _ = self.0.Close();
        }
    }
}

/// Runs this thread's message loop until `rx` has a value, the job is cancelled or time runs out.
fn pump<T>(rx: &mpsc::Receiver<T>, ctx: &Ctx, deadline: Instant) -> OpResult<T> {
    loop {
        if let Ok(v) = rx.try_recv() {
            return Ok(v);
        }
        ctx.check()?;
        if Instant::now() > deadline {
            return Err(OpError::Failed("Making the PDF took too long, so ShiftDrop stopped.".into()));
        }
        unsafe {
            MsgWaitForMultipleObjects(None, false, 50, QS_ALLINPUT);
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}

/// Inches. A4 unless the user's locale measures in inches.
fn paper() -> (f64, f64) {
    let mut buf = [0u16; 4];
    let n = unsafe { GetLocaleInfoEx(PCWSTR::null(), LOCALE_IMEASURE, Some(&mut buf)) };
    if n > 0 && buf[0] == u16::from(b'1') { (8.5, 11.0) } else { (8.27, 11.69) }
}

fn render(url: &str, pdf: &Path, ctx: &Ctx) -> OpResult<()> {
    let deadline = Instant::now() + Duration::from_secs(90);
    let failed = |what: &str| OpError::Failed(format!("The PDF renderer couldn't {what}."));
    unsafe {
        let hwnd = CreateWindowExW(WS_EX_TOOLWINDOW, w!("STATIC"), w!(""), WS_POPUP, 0, 0, 1024, 768, None, None, None, None)?;
        let _window = Window(hwnd);

        let (tx, rx) = mpsc::channel();
        let created = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(move |hr, env| {
            let _ = tx.send(hr.and_then(|_| env.ok_or_else(|| E_POINTER.into())));
            Ok(())
        }));
        let profile = HSTRING::from(local_dir().join("WebView2-Print").as_os_str());
        CreateCoreWebView2EnvironmentWithOptions(PCWSTR::null(), &profile, None, &created)?;
        let env = pump(&rx, ctx, deadline)?.map_err(|_| failed("start"))?;

        let (tx, rx) = mpsc::channel();
        let created = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |hr, c| {
            let _ = tx.send(hr.and_then(|_| c.ok_or_else(|| E_POINTER.into())));
            Ok(())
        }));
        env.CreateCoreWebView2Controller(hwnd, &created)?;
        let controller = Controller(pump(&rx, ctx, deadline)?.map_err(|_| failed("start"))?);
        controller.0.SetBounds(RECT { left: 0, top: 0, right: 1024, bottom: 768 })?;
        let view = controller.0.CoreWebView2()?;

        let settings = view.Settings()?;
        settings.SetIsScriptEnabled(false)?;
        settings.SetAreDefaultScriptDialogsEnabled(false)?;
        settings.SetAreDevToolsEnabled(false)?;
        settings.SetAreDefaultContextMenusEnabled(false)?;

        let mut token = 0i64;
        view.AddWebResourceRequestedFilter(w!("http*"), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)?;
        let blocker_env = env.clone();
        view.add_WebResourceRequested(
            &WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    let no = blocker_env.CreateWebResourceResponse(None, 403, w!("Blocked"), w!(""))?;
                    args.SetResponse(&no)?;
                }
                Ok(())
            })),
            &mut token,
        )?;

        let (tx, rx) = mpsc::channel();
        view.add_NavigationCompleted(
            &NavigationCompletedEventHandler::create(Box::new(move |_, args| {
                let mut ok = BOOL(0);
                if let Some(args) = args {
                    let _ = args.IsSuccess(&mut ok);
                }
                let _ = tx.send(ok.as_bool());
                Ok(())
            })),
            &mut token,
        )?;
        view.Navigate(&HSTRING::from(url))?;
        if !pump(&rx, ctx, deadline)? {
            return Err(OpError::BadInput("This page couldn't be opened for printing.".into()));
        }

        let settings = env.cast::<ICoreWebView2Environment6>()?.CreatePrintSettings()?;
        let (w, h) = paper();
        settings.SetPageWidth(w)?;
        settings.SetPageHeight(h)?;
        for set in [
            ICoreWebView2PrintSettings::SetMarginTop,
            ICoreWebView2PrintSettings::SetMarginBottom,
            ICoreWebView2PrintSettings::SetMarginLeft,
            ICoreWebView2PrintSettings::SetMarginRight,
        ] {
            set(&settings, 0.6)?;
        }
        settings.SetShouldPrintBackgrounds(true)?;
        settings.SetShouldPrintHeaderAndFooter(false)?;

        let (tx, rx) = mpsc::channel();
        let done = PrintToPdfCompletedHandler::create(Box::new(move |hr, ok| {
            let _ = tx.send(hr.is_ok() && ok);
            Ok(())
        }));
        view.cast::<ICoreWebView2_7>()?.PrintToPdf(&HSTRING::from(pdf.as_os_str()), &settings, &done)?;
        if !pump(&rx, ctx, deadline)? {
            return Err(failed("save the PDF"));
        }
    }
    Ok(())
}
