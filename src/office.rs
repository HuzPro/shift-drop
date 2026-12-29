//! Word, Excel and PowerPoint documents through the installed Office (or LibreOffice).
//!
//! Every Office job runs on its own STA thread against an Office instance it started itself.
//! PowerPoint is single-instance, so that one may be the user's: then only our presentation is
//! touched and PowerPoint is left running. The input is copied into a private temp folder and
//! Office writes there too, so nothing half-written ever lands beside the original.

mod com;

use std::collections::HashSet;
use std::fs;
use std::io::{self, Read, Seek};
use std::mem::ManuallyDrop;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, mpsc};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{CloseHandle, WAIT_TIMEOUT};
use windows::Win32::System::Com::{
    CLSCTX_LOCAL_SERVER, CLSIDFromProgID, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
    IDispatch, SAFEARRAYBOUND,
};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Ole::{SafeArrayCreate, SafeArrayPutElement};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_DWORD, RRF_RT_REG_DWORD, RegCloseKey, RegDeleteKeyValueW,
    RegDeleteValueW, RegEnumValueW, RegGetValueW, RegOpenKeyExW, RegSetKeyValueW,
};
use windows::Win32::System::Threading::{
    CREATE_NO_WINDOW, OpenProcess, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, TerminateProcess, WaitForSingleObject,
};
use windows::Win32::System::Variant::{VARENUM, VARIANT, VARIANT_0, VARIANT_0_0, VARIANT_0_0_0, VT_ARRAY, VT_VARIANT};
use windows::core::{HSTRING, PCWSTR, PWSTR, w};

use self::com::{ComError, Disp};
use crate::catalog::{Format, Kind, kind_of_ext};
use crate::naming::{Pending, PendingDir, converted, folder_for, stem_ext};
use crate::ops::{Ctx, OpError, OpResult, Outputs};
use crate::text::{self, decode, file_url, parse_delimited, write_delimited};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum App {
    Word,
    Excel,
    PowerPoint,
}

impl App {
    fn prog_id(self) -> &'static str {
        match self {
            App::Word => "Word.Application",
            App::Excel => "Excel.Application",
            App::PowerPoint => "PowerPoint.Application",
        }
    }

    fn exe(self) -> &'static str {
        match self {
            App::Word => "WINWORD.EXE",
            App::Excel => "EXCEL.EXE",
            App::PowerPoint => "POWERPNT.EXE",
        }
    }

    fn name(self) -> &'static str {
        match self {
            App::Word => "Word",
            App::Excel => "Excel",
            App::PowerPoint => "PowerPoint",
        }
    }
}

/// Office registered for automation, or LibreOffice installed. Checked once, without starting either.
pub fn available(app: App) -> bool {
    static ALL: OnceLock<[bool; 3]> = OnceLock::new();
    let lo = || soffice().is_some();
    ALL.get_or_init(|| [App::Word, App::Excel, App::PowerPoint].map(|a| registered(a) || lo()))[app as usize]
}

fn registered(app: App) -> bool {
    unsafe { CLSIDFromProgID(&HSTRING::from(app.prog_id())) }.is_ok()
}

fn soffice() -> Option<PathBuf> {
    static P: OnceLock<Option<PathBuf>> = OnceLock::new();
    P.get_or_init(|| {
        let mut dirs: Vec<PathBuf> = ["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)"]
            .into_iter()
            .filter_map(std::env::var_os)
            .map(|p| PathBuf::from(p).join("LibreOffice").join("program"))
            .collect();
        if let Some(path) = std::env::var_os("PATH") {
            dirs.extend(std::env::split_paths(&path));
        }
        dirs.into_iter().map(|d| d.join("soffice.exe")).find(|p| p.is_file())
    })
    .clone()
}

/// `%LOCALAPPDATA%\ShiftDrop`, for caches and helper profiles.
pub(crate) fn local_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join("ShiftDrop")
}

/// A private folder under %TEMP%, deleted with everything in it on drop.
pub(crate) struct Scratch(PathBuf);

impl Scratch {
    pub fn new() -> io::Result<Scratch> {
        static N: AtomicU32 = AtomicU32::new(0);
        let root = std::env::temp_dir().join("ShiftDrop");
        fs::create_dir_all(&root)?;
        loop {
            let p = root.join(format!("{:x}-{:x}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
            match fs::create_dir(&p) {
                Ok(()) => return Ok(Scratch(p)),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

pub(crate) fn on_sta<T>(f: impl FnOnce() -> OpResult<T>) -> OpResult<T> {
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
    let r = f();
    unsafe { CoUninitialize() };
    r
}

fn unsupported(app: App, to: Format) -> OpError {
    OpError::Unsupported(format!("{} can't save this as {}.", app.name(), to.label()))
}

fn needs(app: App) -> OpError {
    OpError::Unsupported(format!("This needs Microsoft {} or LibreOffice, and neither is installed.", app.name()))
}

pub fn convert(input: &Path, to: Format, ctx: &Ctx) -> OpResult<Outputs> {
    use Format::*;
    let (stem, ext) = stem_ext(input);
    let kind = kind_of_ext(&ext);
    let (app, ok) = match kind {
        Kind::Word => (App::Word, matches!(to, Pdf | Docx | Odt | Rtf | Txt | Html | Md)),
        Kind::Pdf => (App::Word, to == Docx),
        Kind::Sheet => (App::Excel, matches!(to, Xlsx | Ods | Csv | Tsv | Pdf)),
        Kind::Slides => (App::PowerPoint, matches!(to, Pdf | Pptx | Png | Jpg)),
        _ => return Err(OpError::Unsupported(format!("Office can't open .{ext} files."))),
    };
    if !ok {
        return Err(unsupported(app, to));
    }
    sniff(input, &ext)?;

    let scratch = Scratch::new()?;
    let (src_dir, out) = (scratch.path().join("in"), scratch.path().join("out"));
    fs::create_dir(&src_dir)?;
    fs::create_dir(&out)?;
    let short: String = stem.chars().map(|c| if c == '[' || c == ']' { '_' } else { c }).take(80).collect();
    let src = src_dir.join(format!("{short}.{ext}"));
    fs::copy(input, &src)?;
    ctx.progress.set(0.1);

    let files = if registered(app) {
        let out = out.clone();
        run(app, ctx, move |s| match app {
            App::Word => word(s, &src, to, &out),
            App::Excel => excel(s, &src, to, &out),
            App::PowerPoint => slides(s, &src, to, &out, &stem),
        })?
    } else if let Some(exe) = soffice() {
        libre(&exe, &src, kind, to, &out, ctx)?
    } else {
        return Err(needs(app));
    };
    ctx.check()?;
    let files = tidy(to, files)?;
    let outs = place(input, to, if kind == Kind::Sheet { "Sheets" } else { "Slides" }, files, ctx)?;
    ctx.progress.set(1.0);
    Ok(outs)
}

/// Cheap checks before Office sees the file, so wrong or protected files fail fast and clearly.
fn sniff(input: &Path, ext: &str) -> OpResult<()> {
    let mut f = fs::File::open(input)?;
    let len = f.metadata()?.len();
    if len == 0 {
        return Err(OpError::BadInput("This file is empty.".into()));
    }
    let mut head = vec![0u8; len.min(64 * 1024) as usize];
    f.read_exact(&mut head)?;
    let zip = head.starts_with(b"PK\x03\x04");
    let ole = head.starts_with(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]);
    let not_real = || OpError::BadInput(format!("This isn't a real .{ext} file, or it's damaged."));
    match ext {
        "docx" | "docm" | "dotx" | "xlsx" | "xlsm" | "pptx" | "pptm" if ole => {
            Err(OpError::BadInput("This document is password-protected.".into()))
        }
        "docx" | "docm" | "dotx" | "xlsx" | "xlsm" | "pptx" | "pptm" | "odt" | "ods" | "odp" if !zip => Err(not_real()),
        "rtf" if !head.starts_with(b"{\\rtf") => Err(not_real()),
        "doc" if !ole && !head.starts_with(b"{\\rtf") && !head.trim_ascii_start().starts_with(b"<") => Err(not_real()),
        "ppt" if !ole => Err(not_real()),
        "pdf" => {
            if !head.windows(5).take(1024).any(|w| w == b"%PDF-") {
                return Err(not_real());
            }
            f.seek(io::SeekFrom::Start(len.saturating_sub(1024 * 1024)))?;
            let mut tail = vec![];
            f.read_to_end(&mut tail)?;
            if !tail[tail.len().saturating_sub(2048)..].windows(5).any(|w| w == b"%%EOF") {
                return Err(not_real());
            }
            if [&head[..], &tail[..]].iter().any(|b| b.windows(8).any(|w| w == b"/Encrypt")) {
                return Err(OpError::BadInput("This PDF is password-protected, so Word can't convert it.".into()));
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// Moves finished files out of the temp folder: one file sits beside the input (or in the user's
/// output folder), several go in a new `<stem> <suffix>` folder.
fn place(input: &Path, to: Format, suffix: &str, files: Vec<(String, PathBuf)>, ctx: &Ctx) -> OpResult<Outputs> {
    match &files[..] {
        [] => Err(OpError::Failed("Office finished but didn't produce a file.".into())),
        [(_, f)] => {
            let p = Pending::new(ctx.dest(converted(input, to.ext())))?;
            fs::copy(f, p.tmp())?;
            Ok(vec![p.commit()?])
        }
        many => {
            let dir = PendingDir::claim(&ctx.dest(folder_for(input, suffix)))?;
            for (name, f) in many {
                fs::copy(f, dir.path().join(name))?;
            }
            Ok(vec![dir.keep()])
        }
    }
}

/// Last steps that don't need Office: sheets become our own CSV/TSV, HTML gets its pictures
/// inlined, Markdown comes from the HTML, text loses its BOM.
fn tidy(to: Format, files: Vec<(String, PathBuf)>) -> OpResult<Vec<(String, PathBuf)>> {
    let first = || files.first().map(|f| f.1.clone()).ok_or_else(|| OpError::Failed("Office didn't produce a file.".into()));
    match to {
        Format::Csv | Format::Tsv => {
            let mut taken = HashSet::new();
            files
                .into_iter()
                .map(|(sheet, f)| {
                    let rows = parse_delimited(&decode(&fs::read(&f)?), '\t');
                    let out = f.with_extension(format!("{}.out", to.ext()));
                    fs::write(&out, write_delimited(&rows, to))?;
                    Ok((unique_name(&mut taken, &safe_file_name(&sheet), to.ext()), out))
                })
                .collect()
        }
        Format::Html => {
            inline_images(&first()?)?;
            Ok(files)
        }
        Format::Md => {
            let html = first()?;
            let md = word_lists(&text::html_to_markdown(&first_rows_as_headers(&decode(&fs::read(&html)?))));
            let out = html.with_extension("md");
            fs::write(&out, md)?;
            Ok(vec![(String::new(), out)])
        }
        Format::Txt => {
            let f = first()?;
            fs::write(&f, decode(&fs::read(&f)?))?;
            Ok(files)
        }
        _ => Ok(files),
    }
}

/// Word's HTML has no `<th>`, which Markdown tables need: promote each table's first row.
fn first_rows_as_headers(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut rest = html;
    while let Some(t) = rest.find("<table") {
        let Some((start, end)) = rest[t..].find("<tr").zip(rest[t..].find("</tr>")) else { break };
        let (start, end) = (t + start, t + end + 5);
        if start > end {
            break;
        }
        out.push_str(&rest[..start]);
        out.push_str(&rest[start..end].replace("<td", "<th").replace("</td>", "</th>"));
        rest = &rest[end..];
    }
    out.push_str(rest);
    out
}

/// Word writes list items as paragraphs that start with a bullet glyph or a number and padding;
/// make them a tight Markdown list.
fn word_lists(md: &str) -> String {
    let padded = |s: &str| s.starts_with(['\u{a0}', ' ']) && s.trim_start_matches(['\u{a0}', ' ']).len() + 2 < s.len();
    let lines: Vec<String> = md
        .lines()
        .map(|l| {
            let t = l.trim_start();
            let digits = t.bytes().take_while(u8::is_ascii_digit).count();
            let after = &t[digits..];
            if let Some(rest) = t.strip_prefix(['·', '•', '\u{f0b7}', '§', '\u{f0a7}', 'o']).filter(|r| padded(r)) {
                format!("- {}", rest.trim_start_matches(['\u{a0}', ' ']))
            } else if let Some(rest) = after.strip_prefix("\\.").or(after.strip_prefix('.')).filter(|r| digits > 0 && padded(r)) {
                format!("{}. {}", &t[..digits], rest.trim_start_matches(['\u{a0}', ' ']))
            } else {
                l.replace('\u{a0}', " ")
            }
        })
        .collect();
    let item = |l: &str| {
        l.starts_with("- ") || l.split_once(". ").is_some_and(|(n, _)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
    };
    let mut out = String::new();
    for (i, l) in lines.iter().enumerate() {
        let between_items = l.trim().is_empty() && i > 0 && item(&lines[i - 1]) && lines.get(i + 1).is_some_and(|n| item(n));
        if !between_items {
            out.push_str(l);
            out.push('\n');
        }
    }
    out
}

fn safe_file_name(name: &str) -> String {
    let s: String = name.chars().map(|c| if c.is_control() || r#"\/:*?"<>|"#.contains(c) { '_' } else { c }).collect();
    let mut s = s.trim().trim_end_matches(['.', ' ']).to_string();
    if s.is_empty() {
        s = "Sheet".into();
    }
    let base = s.split('.').next().unwrap_or("").to_ascii_uppercase();
    let reserved = matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (base.len() == 4 && (base.starts_with("COM") || base.starts_with("LPT")) && base.as_bytes()[3].is_ascii_digit());
    if reserved {
        s.push('_');
    }
    s
}

fn unique_name(taken: &mut HashSet<String>, base: &str, ext: &str) -> String {
    (1..)
        .map(|n| if n == 1 { format!("{base}.{ext}") } else { format!("{base} ({n}).{ext}") })
        .find(|name| taken.insert(name.to_lowercase()))
        .unwrap_or_default()
}

fn base64(bytes: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = u32::from(c[0]) << 16 | u32::from(*c.get(1).unwrap_or(&0)) << 8 | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            s.push(if i <= c.len() { T[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    s
}

/// Replaces `src="pictures/x.png"` references to files next to `html` with data URLs, so the
/// page is one self-contained file.
fn inline_images(html: &Path) -> OpResult<()> {
    let dir = html.parent().unwrap_or(Path::new("."));
    let text = decode(&fs::read(html)?);
    let mut out = String::with_capacity(text.len());
    let mut rest = text.as_str();
    while let Some(i) = rest.find("src=\"") {
        out.push_str(&rest[..i + 5]);
        rest = &rest[i + 5..];
        let end = rest.find('"').unwrap_or(rest.len());
        let src = &rest[..end];
        let file = dir.join(text::percent_decode(src));
        let mime = match stem_ext(&file).1.as_str() {
            "png" => "image/png",
            "jpg" | "jpeg" => "image/jpeg",
            "gif" => "image/gif",
            "bmp" => "image/bmp",
            "svg" => "image/svg+xml",
            _ => "application/octet-stream",
        };
        match fs::read(&file) {
            Ok(bytes) if !src.contains(':') => out.push_str(&format!("data:{mime};base64,{}", base64(&bytes))),
            _ => out.push_str(src),
        }
        rest = &rest[end..];
    }
    out.push_str(rest);
    Ok(fs::write(html, out)?)
}

// ---------------------------------------------------------------- running Office

const TIMEOUT: Duration = Duration::from_secs(120);
/// Passed as the password so a protected file fails to open instead of showing a prompt. Excel
/// refuses passwords over 15 characters even for files that have none.
const NO_PASSWORD: &str = "ShiftDropNoPw";

#[derive(Default)]
struct Shared {
    cancel: AtomicBool,
    milli: AtomicU32,
    /// Our Office process, 0 when we can't be sure which one is ours.
    pid: AtomicU32,
}

struct Session {
    app: Disp,
    shared: Arc<Shared>,
}

impl Session {
    fn step(&self, fraction: f32) -> OpResult<()> {
        self.shared.milli.store((fraction * 1000.0) as u32, Ordering::Relaxed);
        if self.shared.cancel.load(Ordering::Relaxed) { Err(OpError::Cancelled) } else { Ok(()) }
    }
}

static LAUNCH: Mutex<()> = Mutex::new(());
/// PowerPoint jobs in flight, and the PowerPoint process we started (if we did).
static POWERPOINT: Mutex<(usize, Option<u32>)> = Mutex::new((0, None));

fn pids(exe: &str) -> Vec<u32> {
    let mut out = vec![];
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return out };
        let mut e = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snap, &mut e).is_ok();
        while more {
            let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
            if String::from_utf16_lossy(&e.szExeFile[..len]).eq_ignore_ascii_case(exe) {
                out.push(e.th32ProcessID);
            }
            more = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    out
}

fn kill(pid: u32) {
    if pid == 0 {
        return;
    }
    unsafe {
        if let Ok(h) = OpenProcess(PROCESS_TERMINATE, false, pid) {
            let _ = TerminateProcess(h, 1);
            let _ = CloseHandle(h);
        }
    }
}

/// After we kill Office it lists our temp copy as a file that "caused a serious error" and would
/// ask about it next time. Drop those entries (only ones under our temp folder) from its list.
fn forget_crashes(app: App) {
    let ours = std::env::temp_dir().join("ShiftDrop").to_string_lossy().to_lowercase();
    let key = HSTRING::from(format!(r"Software\Microsoft\Office\16.0\{}\Resiliency\DisabledItems", app.name()));
    unsafe {
        let mut h = HKEY::default();
        if RegOpenKeyExW(HKEY_CURRENT_USER, &key, None, KEY_READ | KEY_SET_VALUE, &mut h).is_err() {
            return;
        }
        let mut doomed = vec![];
        for i in 0.. {
            let mut name = [0u16; 256];
            let mut name_len = name.len() as u32;
            let mut data = vec![0u8; 4096];
            let mut data_len = data.len() as u32;
            let r = RegEnumValueW(h, i, Some(PWSTR(name.as_mut_ptr())), &mut name_len, None, None, Some(data.as_mut_ptr()), Some(&mut data_len));
            if r.is_err() {
                break;
            }
            let text: Vec<u16> = data[..data_len as usize].chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
            if String::from_utf16_lossy(&text).to_lowercase().contains(&ours) {
                doomed.push(name[..name_len as usize].to_vec());
            }
        }
        for mut name in doomed {
            name.push(0);
            let _ = RegDeleteValueW(h, PCWSTR(name.as_ptr()));
        }
        let _ = RegCloseKey(h);
    }
}

/// Our Word or Excel was told to quit; make sure it really goes.
fn reap(pid: u32) {
    if pid == 0 {
        return;
    }
    std::thread::spawn(move || unsafe {
        if let Ok(h) = OpenProcess(PROCESS_TERMINATE | PROCESS_SYNCHRONIZE, false, pid) {
            if WaitForSingleObject(h, 30_000) == WAIT_TIMEOUT {
                let _ = TerminateProcess(h, 1);
            }
            let _ = CloseHandle(h);
        }
    });
}

/// Runs `job` against a fresh Office instance on its own STA thread, watching for cancel and for
/// Office hanging on a dialog nobody can see.
fn run<T: Send + 'static>(app: App, ctx: &Ctx, job: impl FnOnce(&Session) -> OpResult<T> + Send + 'static) -> OpResult<T> {
    let shared = Arc::new(Shared::default());
    let (tx, rx) = mpsc::channel();
    let theirs = shared.clone();
    std::thread::spawn(move || {
        let _ = tx.send(on_sta(|| automate(app, theirs, job)));
    });
    let deadline = Instant::now() + TIMEOUT;
    loop {
        match rx.recv_timeout(Duration::from_millis(100)) {
            Ok(r) => {
                if app != App::PowerPoint {
                    reap(shared.pid.load(Ordering::Relaxed));
                }
                return r;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                return Err(OpError::Failed(format!("{} stopped unexpectedly.", app.name())));
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        let milli = shared.milli.load(Ordering::Relaxed);
        if milli > 0 {
            ctx.progress.set(milli as f32 / 1000.0);
        }
        let stop = if ctx.progress.cancelled() {
            Some(OpError::Cancelled)
        } else if Instant::now() > deadline {
            Some(OpError::Failed(format!(
                "{} stopped responding (probably a hidden prompt), so ShiftDrop closed it after 2 minutes.",
                app.name()
            )))
        } else {
            None
        };
        if let Some(err) = stop {
            shared.cancel.store(true, Ordering::Relaxed);
            let pid = shared.pid.load(Ordering::Relaxed);
            kill(pid);
            let _ = rx.recv_timeout(Duration::from_secs(10));
            if pid != 0 {
                forget_crashes(app);
            }
            return Err(err);
        }
    }
}

fn automate<T>(app: App, shared: Arc<Shared>, job: impl FnOnce(&Session) -> OpResult<T>) -> OpResult<T> {
    let clsid = unsafe { CLSIDFromProgID(&HSTRING::from(app.prog_id())) }.map_err(|_| needs(app))?;
    let disp: IDispatch = {
        let _one = LAUNCH.lock().unwrap_or_else(|e| e.into_inner());
        let before = pids(app.exe());
        let d = unsafe { CoCreateInstance(&clsid, None, CLSCTX_LOCAL_SERVER) }
            .map_err(|e| OpError::Failed(format!("{} didn't start: {}", app.name(), e.message())))?;
        let after = pids(app.exe());
        let new: Vec<u32> = after.iter().copied().filter(|p| !before.contains(p)).collect();
        let ours = if app == App::PowerPoint {
            let mut pp = POWERPOINT.lock().unwrap_or_else(|e| e.into_inner());
            if before.is_empty() && new.len() == 1 {
                pp.1 = Some(new[0]);
            }
            pp.0 += 1;
            pp.1.filter(|p| after.contains(p))
        } else if new.is_empty() {
            // Word and Excel always start a new copy for automation; if none appeared we were
            // handed one that is already running, maybe the user's, so don't touch it.
            return Err(OpError::Failed(format!("{} didn't start a separate copy for ShiftDrop.", app.name())));
        } else {
            (new.len() == 1).then(|| new[0])
        };
        shared.pid.store(ours.unwrap_or(0), Ordering::Relaxed);
        d
    };
    let s = Session { app: Disp(disp), shared };
    let saved: Vec<(&str, VARIANT)> = ["DisplayAlerts", "AutomationSecurity"]
        .into_iter()
        .filter(|_| app == App::PowerPoint)
        .filter_map(|k| s.app.get(k).ok().map(|v| (k, v)))
        .collect();
    let r = prepare(app, &s.app).and_then(|()| job(&s));
    for (k, v) in saved {
        let _ = s.app.put(k, v);
    }
    match app {
        App::Word => {
            let _ = s.app.call("Quit", vec![("SaveChanges", 0.into())]);
        }
        App::Excel => {
            let _ = s.app.call("Quit", vec![]);
        }
        App::PowerPoint => {
            let mut pp = POWERPOINT.lock().unwrap_or_else(|e| e.into_inner());
            pp.0 -= 1;
            let pid = s.shared.pid.load(Ordering::Relaxed);
            if pp.0 == 0 && pid != 0 && pp.1 == Some(pid) && s.app.obj("Presentations").and_then(|p| p.int("Count")).is_ok_and(|n| n == 0) {
                let _ = s.app.call("Quit", vec![]);
                pp.1 = None;
            }
        }
    }
    r
}

fn prepare(app: App, a: &Disp) -> OpResult<()> {
    match app {
        App::Word => {
            a.put("Visible", false)?;
            a.put("DisplayAlerts", 0)?;
            a.put("AutomationSecurity", 3)?;
            let _ = a.put("ScreenUpdating", false);
        }
        App::Excel => {
            a.put("Visible", false)?;
            a.put("DisplayAlerts", false)?;
            a.put("AutomationSecurity", 3)?;
            a.put("AskToUpdateLinks", false)?;
            let _ = a.put("ScreenUpdating", false);
            let _ = a.put("EnableEvents", false);
        }
        App::PowerPoint => {
            a.put("DisplayAlerts", 1)?;
            a.put("AutomationSecurity", 3)?;
        }
    }
    Ok(())
}

fn path_var(p: &Path) -> VARIANT {
    VARIANT::from(p.to_string_lossy().as_ref())
}

/// When Office refuses a file the file is the problem; RPC and system errors mean Office is.
fn open_failed(app: App, e: ComError) -> OpError {
    let text = e.text.to_lowercase();
    if matches!((e.code as u32) >> 16, 0x8001 | 0x8007) {
        return e.into();
    }
    if e.code == 0x800A_1520_u32 as i32 || text.contains("password") {
        OpError::BadInput("This document is password-protected.".into())
    } else if text.contains("file block") {
        OpError::BadInput("Office's File Block settings won't open this kind of file.".into())
    } else {
        OpError::BadInput(format!("{} couldn't open this file. It may be damaged.", app.name()))
    }
}

/// Turns off Word's "Word will now convert your PDF" prompt (a per-user Options value, the same
/// one its "Don't show this message again" box sets) while one PDF opens, then puts it back.
struct PdfPromptOff {
    key: HSTRING,
    old: Option<u32>,
    _one: MutexGuard<'static, ()>,
}

const PROMPT_VALUE: PCWSTR = w!("DisableConvertPdfWarning");

impl PdfPromptOff {
    fn new(word_version: &str) -> PdfPromptOff {
        static ONE: Mutex<()> = Mutex::new(());
        let one = ONE.lock().unwrap_or_else(|e| e.into_inner());
        let key = HSTRING::from(format!(r"Software\Microsoft\Office\{word_version}\Word\Options"));
        let mut old = 0u32;
        let mut size = 4u32;
        let found = unsafe {
            RegGetValueW(HKEY_CURRENT_USER, &key, PROMPT_VALUE, RRF_RT_REG_DWORD, None, Some(&mut old as *mut u32 as _), Some(&mut size))
        }
        .is_ok();
        let one_dword = 1u32;
        let _ = unsafe { RegSetKeyValueW(HKEY_CURRENT_USER, &key, PROMPT_VALUE, REG_DWORD.0, Some(&one_dword as *const u32 as _), 4) };
        PdfPromptOff { key, old: found.then_some(old), _one: one }
    }
}

impl Drop for PdfPromptOff {
    fn drop(&mut self) {
        unsafe {
            let _ = match self.old {
                Some(v) => RegSetKeyValueW(HKEY_CURRENT_USER, &self.key, PROMPT_VALUE, REG_DWORD.0, Some(&v as *const u32 as _), 4),
                None => RegDeleteKeyValueW(HKEY_CURRENT_USER, &self.key, PROMPT_VALUE),
            };
        }
    }
}

/// Opens read-only. The document keeps Word's default visibility: Word itself is hidden so no
/// window shows, and in a Visible=false document some methods (BreakLink) silently do nothing.
fn word_open(s: &Session, src: &Path) -> OpResult<Disp> {
    let _prompt = (stem_ext(src).1 == "pdf").then(|| PdfPromptOff::new(&s.app.string("Version").unwrap_or_else(|_| "16.0".into())));
    s.app
        .obj("Documents")?
        .call_obj(
            "Open",
            vec![
                ("FileName", path_var(src)),
                ("ConfirmConversions", false.into()),
                ("ReadOnly", true.into()),
                ("AddToRecentFiles", false.into()),
                ("PasswordDocument", NO_PASSWORD.into()),
                ("PasswordTemplate", NO_PASSWORD.into()),
                ("Revert", false.into()),
                ("WritePasswordDocument", NO_PASSWORD.into()),
                ("WritePasswordTemplate", NO_PASSWORD.into()),
                ("OpenAndRepair", false.into()),
                ("NoEncodingDialog", true.into()),
            ],
        )
        .map_err(|e| open_failed(App::Word, e))
}

fn word_close(doc: Disp) {
    let _ = doc.call("Close", vec![("SaveChanges", 0.into())]);
}

fn word(s: &Session, src: &Path, to: Format, out: &Path) -> OpResult<Vec<(String, PathBuf)>> {
    let doc = word_open(s, src)?;
    s.step(0.4)?;
    let r = word_save(&doc, to, out);
    word_close(doc);
    let file = r?;
    s.step(0.9)?;
    Ok(vec![(String::new(), file)])
}

/// Runs `act` on every field that pulls in other files or data (INCLUDEPICTURE, LINK, DDE, ...),
/// in every part of the document, last first. Updating one makes Word show a security prompt,
/// even when hidden.
fn outside_fields(doc: &Disp, act: impl Fn(&Disp) -> com::ComResult<()>) {
    const OUTSIDE: [&str; 5] = ["INCLUDE", "LINK", "DDE", "IMPORT", "DATABASE"];
    let Ok(stories) = doc.obj("StoryRanges") else { return };
    for kind in 1..=17 {
        let mut range = stories.item(kind).ok();
        while let Some(r) = range {
            if let Ok(fields) = r.obj("Fields") {
                for i in (1..=fields.int("Count").unwrap_or(0)).rev() {
                    let Ok(field) = fields.item(i) else { continue };
                    let code = field.obj("Code").and_then(|c| c.string("Text")).unwrap_or_default().trim_start().to_ascii_uppercase();
                    if OUTSIDE.iter().any(|k| code.starts_with(k)) {
                        let _ = act(&field);
                    }
                }
            }
            range = r.obj("NextStoryRange").ok();
        }
    }
}

fn word_save(doc: &Disp, to: Format, out: &Path) -> OpResult<PathBuf> {
    outside_fields(doc, |f| f.put("Locked", true));
    if to == Format::Pdf {
        let file = out.join("out.pdf");
        doc.call(
            "ExportAsFixedFormat",
            vec![
                ("OutputFileName", path_var(&file)),
                ("ExportFormat", 17.into()),
                ("OpenAfterExport", false.into()),
                ("OptimizeFor", 0.into()),
                ("CreateBookmarks", 1.into()),
                ("DocStructureTags", true.into()),
            ],
        )?;
        return Ok(file);
    }
    let (format, ext) = match to {
        Format::Docx => (16, "docx"),
        Format::Odt => (23, "odt"),
        Format::Rtf => (6, "rtf"),
        Format::Txt => (2, "txt"),
        Format::Html | Format::Md => (10, "html"),
        _ => return Err(unsupported(App::Word, to)),
    };
    let file = out.join(format!("out.{ext}"));
    if format == 10 {
        doc.obj("WebOptions")?.put("Encoding", 65001)?;
    }
    let mut args = vec![("FileName", path_var(&file)), ("FileFormat", format.into()), ("AddToRecentFiles", false.into())];
    if format == 2 {
        args.push(("Encoding", 65001.into()));
    }
    doc.call("SaveAs2", args)?;
    Ok(file)
}

/// An HTML page as a Word document, with its pictures stored inside it.
pub fn html_to_docx(html: &Path, out: &Path, ctx: &Ctx) -> OpResult<()> {
    let scratch = Scratch::new()?;
    let file = if registered(App::Word) {
        let (src, file) = (std::path::absolute(html)?, scratch.path().join("out.docx"));
        let target = file.clone();
        run(App::Word, ctx, move |s| {
            let doc = word_open(s, &src)?;
            s.step(0.4)?;
            let r = (|| -> OpResult<()> {
                let shapes = doc.obj("InlineShapes")?;
                for i in 1..=shapes.int("Count")? {
                    if let Ok(link) = shapes.item(i).and_then(|p| p.obj("LinkFormat")) {
                        let _ = link.put("SavePictureWithDocument", true);
                        let _ = link.call("BreakLink", vec![]);
                    }
                }
                outside_fields(&doc, |f| f.call("Unlink", vec![]).map(|_| ()));
                doc.call("SaveAs2", vec![("FileName", path_var(&target)), ("FileFormat", 16.into()), ("AddToRecentFiles", false.into())])?;
                Ok(())
            })();
            word_close(doc);
            r
        })?;
        file
    } else if let Some(exe) = soffice() {
        let files = soffice_run(&exe, html, "docx:MS Word 2007 XML", Some("HTML (StarWriter)"), scratch.path(), ctx)?;
        files.into_iter().find(|f| stem_ext(f).1 == "docx").ok_or_else(|| OpError::Failed("LibreOffice didn't make a document.".into()))?
    } else {
        return Err(needs(App::Word));
    };
    fs::copy(&file, out)?;
    Ok(())
}

fn excel_open(s: &Session, src: &Path) -> OpResult<Disp> {
    s.app
        .obj("Workbooks")?
        .call_obj(
            "Open",
            vec![
                ("Filename", path_var(src)),
                ("UpdateLinks", 0.into()),
                ("ReadOnly", true.into()),
                ("Password", NO_PASSWORD.into()),
                ("WriteResPassword", NO_PASSWORD.into()),
                ("IgnoreReadOnlyRecommended", true.into()),
                ("Notify", false.into()),
                ("AddToMru", false.into()),
            ],
        )
        .map_err(|e| open_failed(App::Excel, e))
}

fn excel_close(wb: Disp) {
    let _ = wb.call("Close", vec![("SaveChanges", false.into())]);
}

fn excel(s: &Session, src: &Path, to: Format, out: &Path) -> OpResult<Vec<(String, PathBuf)>> {
    let wb = excel_open(s, src)?;
    s.step(0.4)?;
    let r = excel_save(s, &wb, to, out);
    excel_close(wb);
    let files = r?;
    s.step(0.9)?;
    Ok(files)
}

/// Visible worksheets that hold at least one value: (index, name).
fn sheets_with_data(s: &Session, wb: &Disp) -> OpResult<Vec<(i32, String)>> {
    let sheets = wb.obj("Worksheets")?;
    let counter = s.app.obj("WorksheetFunction")?;
    let mut found = vec![];
    for i in 1..=sheets.int("Count")? {
        let ws = sheets.item(i)?;
        if ws.int("Visible")? != -1 {
            continue;
        }
        let filled = f64::try_from(&counter.call("CountA", vec![("", ws.get("UsedRange")?)])?).map_err(ComError::from)?;
        if filled > 0.0 {
            found.push((i, ws.string("Name")?));
        }
    }
    if found.is_empty() {
        return Err(OpError::BadInput("This workbook has no data in it.".into()));
    }
    Ok(found)
}

fn excel_save(s: &Session, wb: &Disp, to: Format, out: &Path) -> OpResult<Vec<(String, PathBuf)>> {
    match to {
        Format::Xlsx | Format::Ods => {
            let file = out.join(format!("out.{}", to.ext()));
            let format = if to == Format::Xlsx { 51 } else { 60 };
            wb.call("SaveAs", vec![("Filename", path_var(&file)), ("FileFormat", format.into()), ("AddToMru", false.into())])?;
            Ok(vec![(String::new(), file)])
        }
        Format::Pdf => {
            sheets_with_data(s, wb)?;
            let file = out.join("out.pdf");
            wb.call(
                "ExportAsFixedFormat",
                vec![
                    ("Type", 0.into()),
                    ("Filename", path_var(&file)),
                    ("Quality", 0.into()),
                    ("IncludeDocProperties", true.into()),
                    ("IgnorePrintAreas", false.into()),
                    ("OpenAfterPublish", false.into()),
                ],
            )?;
            Ok(vec![(String::new(), file)])
        }
        Format::Csv | Format::Tsv => {
            let sheets = wb.obj("Worksheets")?;
            let found = sheets_with_data(s, wb)?;
            let mut files = vec![];
            for (n, (i, name)) in found.iter().enumerate() {
                s.step(0.4 + 0.5 * n as f32 / found.len() as f32)?;
                sheets.item(*i)?.call("Activate", vec![])?;
                let file = out.join(format!("sheet{i}.txt"));
                wb.call(
                    "SaveAs",
                    vec![("Filename", path_var(&file)), ("FileFormat", 42.into()), ("AddToMru", false.into()), ("Local", false.into())],
                )?;
                files.push((name.clone(), file));
            }
            Ok(files)
        }
        _ => Err(unsupported(App::Excel, to)),
    }
}

/// Text that goes into a sheet as a number only when Excel shows it back exactly as written:
/// no leading zeros, no `-0`, and at most the 11 digits General format displays.
fn plain_number(s: &str) -> bool {
    let d = s.strip_prefix('-').unwrap_or(s);
    let (int, frac) = d.split_once('.').unwrap_or((d, ""));
    !int.is_empty()
        && int.bytes().all(|b| b.is_ascii_digit())
        && frac.bytes().all(|b| b.is_ascii_digit())
        && !(d.contains('.') && frac.is_empty())
        && (int == "0" || !int.starts_with('0'))
        && !(s.starts_with('-') && d.bytes().all(|b| b == b'0' || b == b'.'))
        && int.len() + frac.len() <= 11
}

/// A block of cells for one `Range.Value2` call. Text gets Excel's `'` prefix so nothing is
/// reinterpreted: leading zeros, long IDs, dates, `=formulas` and TRUE all stay as written.
fn grid(rows: &[Vec<String>], cols: usize) -> OpResult<VARIANT> {
    unsafe {
        let bounds = [SAFEARRAYBOUND { cElements: rows.len() as u32, lLbound: 1 }, SAFEARRAYBOUND { cElements: cols as u32, lLbound: 1 }];
        let sa = SafeArrayCreate(VT_VARIANT, 2, bounds.as_ptr());
        if sa.is_null() {
            return Err(OpError::Failed("There wasn't enough memory to build the sheet.".into()));
        }
        let grid = VARIANT {
            Anonymous: VARIANT_0 {
                Anonymous: ManuallyDrop::new(VARIANT_0_0 {
                    vt: VARENUM(VT_ARRAY.0 | VT_VARIANT.0),
                    wReserved1: 0,
                    wReserved2: 0,
                    wReserved3: 0,
                    Anonymous: VARIANT_0_0_0 { parray: sa },
                }),
            },
        };
        for (r, row) in rows.iter().enumerate() {
            for (c, cell) in row.iter().enumerate().filter(|(_, c)| !c.is_empty()) {
                let value = match cell.parse::<f64>() {
                    Ok(n) if plain_number(cell) => VARIANT::from(n),
                    _ => VARIANT::from(format!("'{cell}").as_str()),
                };
                let at = [r as i32 + 1, c as i32 + 1];
                SafeArrayPutElement(sa, at.as_ptr(), &value as *const VARIANT as *const _)?;
            }
        }
        Ok(grid)
    }
}

fn column_name(mut n: usize) -> String {
    let mut s = vec![];
    while n > 0 {
        s.push(b'A' + ((n - 1) % 26) as u8);
        n = (n - 1) / 26;
    }
    s.reverse();
    String::from_utf8(s).unwrap_or_default()
}

fn sheet_title(name: &str) -> String {
    let s: String = name.chars().map(|c| if r"[]:*?/\".contains(c) { '_' } else { c }).take(31).collect();
    if s.trim().is_empty() { "Sheet1".into() } else { s }
}

/// Parsed CSV/TSV rows as XLSX, ODS or PDF at `out`.
pub fn sheet_from_rows(rows: Vec<Vec<String>>, sheet: &str, to: Format, out: &Path, ctx: &Ctx) -> OpResult<()> {
    if !matches!(to, Format::Xlsx | Format::Ods | Format::Pdf) {
        return Err(unsupported(App::Excel, to));
    }
    let cols = rows.iter().map(Vec::len).max().unwrap_or(0);
    if rows.iter().all(|r| r.iter().all(String::is_empty)) {
        return Err(OpError::BadInput("This file is empty.".into()));
    }
    if rows.len() > 1_048_576 {
        return Err(OpError::BadInput("This has more rows than a spreadsheet can hold (1,048,576).".into()));
    }
    if cols > 16_384 {
        return Err(OpError::BadInput("This has more columns than a spreadsheet can hold (16,384).".into()));
    }
    if rows.iter().flatten().any(|c| c.len() > 32_767 && c.encode_utf16().count() > 32_766) {
        return Err(OpError::BadInput("A cell is longer than a spreadsheet allows (32,767 characters).".into()));
    }
    let scratch = Scratch::new()?;
    let title = sheet_title(sheet);
    let file = if registered(App::Excel) {
        let file = scratch.path().join(format!("out.{}", to.ext()));
        let target = file.clone();
        run(App::Excel, ctx, move |s| fill_sheet(s, &rows, cols, &title, to, &target))?;
        file
    } else if let Some(exe) = soffice() {
        let csv = scratch.path().join(format!("{}.csv", safe_file_name(&title)));
        fs::write(&csv, write_delimited(&rows, Format::Csv).trim_start_matches('\u{feff}'))?;
        let formats: Vec<String> = (0..cols)
            .map(|c| {
                let risky = rows.iter().filter_map(|r| r.get(c)).any(|v| {
                    !plain_number(v) && v.trim_start_matches(['+', '-']).starts_with(|ch: char| ch.is_ascii_digit())
                });
                format!("{}/{}", c + 1, if risky { 2 } else { 1 })
            })
            .collect();
        let infilter = format!("CSV:44,34,76,1,{},0,false,false", formats.join("/"));
        let filter = match to {
            Format::Xlsx => "xlsx:Calc MS Excel 2007 XML",
            Format::Ods => "ods",
            _ => "pdf:calc_pdf_Export",
        };
        let files = soffice_run(&exe, &csv, filter, Some(&infilter), &scratch.path().join("out"), ctx)?;
        files.into_iter().next().ok_or_else(|| OpError::Failed("LibreOffice didn't make a spreadsheet.".into()))?
    } else {
        return Err(needs(App::Excel));
    };
    fs::copy(&file, out)?;
    Ok(())
}

fn fill_sheet(s: &Session, rows: &[Vec<String>], cols: usize, title: &str, to: Format, file: &Path) -> OpResult<()> {
    const CHUNK: usize = 10_000;
    let wb = s.app.obj("Workbooks")?.call_obj("Add", vec![("Template", (-4167).into())])?;
    let r = (|| -> OpResult<()> {
        let ws = wb.obj("Worksheets")?.item(1)?;
        let _ = ws.put("Name", title);
        for (i, chunk) in rows.chunks(CHUNK).enumerate() {
            s.step(0.1 + 0.6 * (i * CHUNK) as f32 / rows.len() as f32)?;
            let top = i * CHUNK + 1;
            let address = format!("A{top}:{}{}", column_name(cols), top + chunk.len() - 1);
            ws.at("Range", vec![("", address.as_str().into())])?.put("Value2", grid(chunk, cols)?)?;
        }
        let _ = ws.obj("UsedRange").and_then(|u| u.obj("Columns")).and_then(|c| c.call("AutoFit", vec![]));
        s.step(0.8)?;
        if to == Format::Pdf {
            let setup = ws.obj("PageSetup")?;
            let _ = s.app.put("PrintCommunication", false);
            let _ = setup.put("Zoom", false);
            let _ = setup.put("FitToPagesWide", 1);
            let _ = setup.put("FitToPagesTall", false);
            if cols > 6 {
                let _ = setup.put("Orientation", 2);
            }
            let _ = s.app.put("PrintCommunication", true);
            wb.call("ExportAsFixedFormat", vec![("Type", 0.into()), ("Filename", path_var(file)), ("Quality", 0.into()), ("OpenAfterPublish", false.into())])?;
        } else {
            let format = if to == Format::Xlsx { 51 } else { 60 };
            wb.call("SaveAs", vec![("Filename", path_var(file)), ("FileFormat", format.into()), ("AddToMru", false.into())])?;
        }
        Ok(())
    })();
    excel_close(wb);
    r
}

fn slides(s: &Session, src: &Path, to: Format, out: &Path, stem: &str) -> OpResult<Vec<(String, PathBuf)>> {
    let pres = s
        .app
        .obj("Presentations")?
        .call_obj("Open", vec![("FileName", path_var(src)), ("ReadOnly", (-1).into()), ("Untitled", 0.into()), ("WithWindow", 0.into())])
        .map_err(|e| open_failed(App::PowerPoint, e))?;
    s.step(0.4)?;
    let r = slides_save(s, &pres, to, out, stem);
    let _ = pres.call("Close", vec![]);
    let files = r?;
    s.step(0.9)?;
    Ok(files)
}

fn slides_save(s: &Session, pres: &Disp, to: Format, out: &Path, stem: &str) -> OpResult<Vec<(String, PathBuf)>> {
    let save_as = |format: i32| -> OpResult<Vec<(String, PathBuf)>> {
        let file = out.join(format!("out.{}", to.ext()));
        pres.call("SaveAs", vec![("FileName", path_var(&file)), ("FileFormat", format.into())])?;
        Ok(vec![(String::new(), file)])
    };
    match to {
        Format::Pdf => save_as(32),
        Format::Pptx => save_as(24),
        Format::Png | Format::Jpg => {
            let setup = pres.obj("PageSetup")?;
            let (w, h) = (f64::try_from(&setup.get("SlideWidth")?), f64::try_from(&setup.get("SlideHeight")?));
            let (w, h) = (w.map_err(ComError::from)?, h.map_err(ComError::from)?);
            let width = 1920;
            let height = (f64::from(width) * h / w.max(1.0)).round() as i32;
            let all = pres.obj("Slides")?;
            let n = all.int("Count")?;
            if n == 0 {
                return Err(OpError::BadInput("This presentation has no slides.".into()));
            }
            let digits = n.to_string().len().max(2);
            let mut files = vec![];
            for i in 1..=n {
                s.step(0.4 + 0.5 * i as f32 / n as f32)?;
                let file = out.join(format!("{i}.{}", to.ext()));
                all.item(i)?.call(
                    "Export",
                    vec![
                        ("FileName", path_var(&file)),
                        ("FilterName", (if to == Format::Png { "PNG" } else { "JPG" }).into()),
                        ("ScaleWidth", width.into()),
                        ("ScaleHeight", height.into()),
                    ],
                )?;
                files.push((format!("{stem} {i:0digits$}.{}", to.ext()), file));
            }
            Ok(files)
        }
        _ => Err(unsupported(App::PowerPoint, to)),
    }
}

// ---------------------------------------------------------------- LibreOffice fallback

fn libre(exe: &Path, src: &Path, kind: Kind, to: Format, out: &Path, ctx: &Ctx) -> OpResult<Vec<(String, PathBuf)>> {
    use Format::*;
    let (filter, ext) = match (kind, to) {
        (Kind::Word, Pdf) => ("pdf:writer_pdf_Export", "pdf"),
        (Kind::Word, Docx) => ("docx:MS Word 2007 XML", "docx"),
        (Kind::Word, Odt) => ("odt", "odt"),
        (Kind::Word, Rtf) => ("rtf", "rtf"),
        (Kind::Word, Txt) => ("txt:Text (encoded):UTF8", "txt"),
        (Kind::Word, Html | Md) => ("html:XHTML Writer File:UTF8", "html"),
        (Kind::Sheet, Xlsx) => ("xlsx:Calc MS Excel 2007 XML", "xlsx"),
        (Kind::Sheet, Ods) => ("ods", "ods"),
        (Kind::Sheet, Pdf) => ("pdf:calc_pdf_Export", "pdf"),
        (Kind::Sheet, Csv | Tsv) => ("csv:Text - txt - csv (StarCalc):9,34,76,1,,0,false,true,false,false,false,-1", "csv"),
        (Kind::Slides, Pdf) => ("pdf:impress_pdf_Export", "pdf"),
        (Kind::Slides, Pptx) => ("pptx:Impress MS PowerPoint 2007 XML", "pptx"),
        (Kind::Pdf, _) => return Err(OpError::Unsupported("Turning a PDF into a Word document needs Microsoft Word.".into())),
        _ => return Err(OpError::Unsupported("Saving slides as pictures needs Microsoft PowerPoint.".into())),
    };
    let base = stem_ext(src).0;
    let files: Vec<(String, PathBuf)> = soffice_run(exe, src, filter, None, out, ctx)?
        .into_iter()
        .filter(|f| stem_ext(f).1 == ext)
        .map(|f| {
            let sheet = stem_ext(&f).0.strip_prefix(&format!("{base}-")).map(str::to_string).unwrap_or_default();
            (sheet, f)
        })
        .collect();
    if files.is_empty() {
        return Err(OpError::BadInput("LibreOffice couldn't convert this file. It may be damaged.".into()));
    }
    Ok(files)
}

/// `soffice --headless --convert-to`, one at a time (they share a profile), killed on cancel or
/// after two minutes. Returns the non-empty files it wrote to `out`.
fn soffice_run(exe: &Path, input: &Path, filter: &str, infilter: Option<&str>, out: &Path, ctx: &Ctx) -> OpResult<Vec<PathBuf>> {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    fs::create_dir_all(out)?;
    let console = exe.with_extension("com");
    let mut cmd = Command::new(if console.is_file() { &console } else { exe });
    cmd.arg(format!("-env:UserInstallation={}", file_url(&local_dir().join("LibreOffice"))))
        .args(["--headless", "--invisible", "--norestore", "--nolockcheck", "--nodefault", "--nologo"]);
    if let Some(f) = infilter {
        cmd.arg(format!("--infilter={f}"));
    }
    cmd.arg("--convert-to").arg(filter).arg("--outdir").arg(out).arg(input);
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).creation_flags(CREATE_NO_WINDOW.0);
    let mut child = cmd.spawn().map_err(|e| OpError::Failed(format!("LibreOffice didn't start: {e}")))?;
    let deadline = Instant::now() + TIMEOUT;
    while child.try_wait()?.is_none() {
        let stop = if ctx.progress.cancelled() {
            Some(OpError::Cancelled)
        } else if Instant::now() > deadline {
            Some(OpError::Failed("LibreOffice stopped responding, so ShiftDrop closed it after 2 minutes.".into()))
        } else {
            None
        };
        if let Some(err) = stop {
            let _ = Command::new("taskkill")
                .args(["/T", "/F", "/PID", &child.id().to_string()])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(CREATE_NO_WINDOW.0)
                .status();
            let _ = child.wait();
            return Err(err);
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let mut files: Vec<PathBuf> = fs::read_dir(out)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() > 0))
        .collect();
    files.sort();
    if files.is_empty() {
        return Err(OpError::BadInput("LibreOffice couldn't convert this file. It may be damaged.".into()));
    }
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_matches_the_standard_padding() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64("ü€😀".as_bytes()), "w7zigqzwn5iA");
    }

    #[test]
    fn only_numbers_excel_keeps_exactly_go_in_as_numbers() {
        for yes in ["0", "42", "-7", "3.25", "0.5", "12345678901"] {
            assert!(plain_number(yes), "{yes}");
        }
        for no in ["007", "123456789012", "-0", "-0.00", "1e5", "+5", "1,000", ".5", "1.", "", "-", "12/03", "0x1F", " 5"] {
            assert!(!plain_number(no), "{no}");
        }
    }

    #[test]
    fn column_letters_follow_excel() {
        assert_eq!(column_name(1), "A");
        assert_eq!(column_name(26), "Z");
        assert_eq!(column_name(27), "AA");
        assert_eq!(column_name(16_384), "XFD");
    }

    #[test]
    fn sheet_names_become_safe_distinct_file_names() {
        let mut taken = HashSet::new();
        assert_eq!(unique_name(&mut taken, &safe_file_name("Q1/Q2: \"Sales\""), "csv"), "Q1_Q2_ _Sales_.csv");
        assert_eq!(unique_name(&mut taken, &safe_file_name("Q1_Q2_ _Sales_"), "csv"), "Q1_Q2_ _Sales_ (2).csv");
        assert_eq!(safe_file_name("CON"), "CON_");
        assert_eq!(safe_file_name("com1"), "com1_");
        assert_eq!(safe_file_name("  ..  "), "Sheet");
        assert_eq!(safe_file_name("売上 2026"), "売上 2026");
    }

    #[test]
    fn the_first_row_of_each_table_becomes_its_header() {
        let html = "<p>x</p><table><tr><td>a</td><td>b</td></tr><tr><td>1</td></tr></table><table>\n <tr>\n  <td>c</td></tr></table>";
        assert_eq!(
            first_rows_as_headers(html),
            "<p>x</p><table><tr><th>a</th><th>b</th></tr><tr><td>1</td></tr></table><table>\n <tr>\n  <th>c</th></tr></table>"
        );
    }

    #[test]
    fn word_bullets_and_numbers_become_a_tight_markdown_list() {
        let md = word_lists(
            "·\u{a0}\u{a0}\u{a0}\u{a0}\u{a0} First\n\n·\u{a0}\u{a0}\u{a0} Second\n\nordinary line\n\n1\\.\u{a0}\u{a0}\u{a0} One\n\n2.\u{a0}\u{a0}\u{a0} Two\n",
        );
        assert_eq!(md, "- First\n- Second\n\nordinary line\n\n1. One\n2. Two\n");
    }
}
