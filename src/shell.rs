//! Explorer and Windows integration: reveal, recycle, clipboard, share, terminal, the selected
//! files, the right-click entry and starting with Windows.

use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
use windows::Win32::System::Com::*;
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GMEM_ZEROINIT, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::System::Ole::{CF_HDROP, CF_UNICODETEXT};
use windows::Win32::System::Registry::*;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::{CreatePopupMenu, DestroyMenu, FindWindowExW, GetClassNameW, GetForegroundWindow, IsWindowVisible};
use windows::core::{Interface, PCSTR, PCWSTR, w};

fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain(Some(0)).collect()
}

/// Double-NUL-terminated path list for SHFileOperation.
fn multi(paths: &[PathBuf]) -> Vec<u16> {
    let mut v = vec![];
    for p in paths {
        v.extend(p.as_os_str().encode_wide());
        v.push(0);
    }
    v.push(0);
    v
}

/// Opens Explorer on the folder of the first path with every path in that folder selected.
pub fn reveal(paths: &[PathBuf]) {
    let Some(first) = paths.first() else { return };
    let dir = first.parent().unwrap_or(first).to_path_buf();
    unsafe {
        let folder = ILCreateFromPathW(PCWSTR(wide(&dir).as_ptr()));
        if folder.is_null() {
            return;
        }
        let items: Vec<*mut ITEMIDLIST> = paths
            .iter()
            .filter(|p| p.parent() == Some(dir.as_path()))
            .map(|p| ILCreateFromPathW(PCWSTR(wide(p).as_ptr())))
            .filter(|p| !p.is_null())
            .collect();
        let consts: Vec<*const ITEMIDLIST> = items.iter().map(|p| *p as *const _).collect();
        let _ = SHOpenFolderAndSelectItems(folder, Some(&consts), 0);
        for i in items {
            ILFree(Some(i));
        }
        ILFree(Some(folder));
    }
}

/// Sends files to the Recycle Bin (silently, undoable from the bin).
pub fn recycle(paths: &[PathBuf]) -> bool {
    let paths: Vec<PathBuf> = paths.iter().filter(|p| p.exists()).cloned().collect();
    if paths.is_empty() {
        return true;
    }
    let from = multi(&paths);
    let mut op = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE as u32,
        pFrom: PCWSTR(from.as_ptr()),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI).0 as u16,
        ..Default::default()
    };
    unsafe { SHFileOperationW(&mut op) == 0 && !op.fAnyOperationsAborted.as_bool() }
}

/// Moves files with Explorer's own conflict prompts; undoable with Ctrl+Z in Explorer.
pub fn move_to(paths: &[PathBuf], dest: &Path, owner: HWND) -> bool {
    let from = multi(paths);
    let to = multi(&[dest.to_path_buf()]);
    let mut op = SHFILEOPSTRUCTW {
        hwnd: owner,
        wFunc: FO_MOVE as u32,
        pFrom: PCWSTR(from.as_ptr()),
        pTo: PCWSTR(to.as_ptr()),
        fFlags: FOF_ALLOWUNDO.0 as u16,
        ..Default::default()
    };
    unsafe { SHFileOperationW(&mut op) == 0 && !op.fAnyOperationsAborted.as_bool() }
}

fn global(bytes: &[u8]) -> Option<HGLOBAL> {
    unsafe {
        let h = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, bytes.len()).ok()?;
        let p = GlobalLock(h) as *mut u8;
        if p.is_null() {
            let _ = GlobalFree(Some(h));
            return None;
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
        let _ = GlobalUnlock(h);
        Some(h)
    }
}

fn put_clipboard(format: u32, bytes: &[u8]) -> bool {
    let Some(h) = global(bytes) else { return false };
    unsafe {
        if SetClipboardData(format, Some(HANDLE(h.0))).is_ok() {
            true
        } else {
            let _ = GlobalFree(Some(h));
            false
        }
    }
}

/// Puts files on the clipboard so Paste in Explorer copies them.
pub fn copy_files(paths: &[PathBuf], owner: HWND) -> bool {
    // DROPFILES header: pFiles offset, pt, fNC, fWide
    let mut bytes: Vec<u8> = vec![];
    bytes.extend_from_slice(&20u32.to_le_bytes());
    bytes.extend_from_slice(&[0u8; 12]);
    bytes.extend_from_slice(&1u32.to_le_bytes());
    for u in multi(paths) {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    unsafe {
        if OpenClipboard(Some(owner)).is_err() {
            return false;
        }
        let _ = EmptyClipboard();
        let ok = put_clipboard(CF_HDROP.0 as u32, &bytes);
        let effect = RegisterClipboardFormatW(w!("Preferred DropEffect"));
        put_clipboard(effect, &1u32.to_le_bytes());
        let _ = CloseClipboard();
        ok
    }
}

pub fn copy_text(text: &str, owner: HWND) -> bool {
    let mut bytes = vec![];
    for u in text.encode_utf16().chain(Some(0)) {
        bytes.extend_from_slice(&u.to_le_bytes());
    }
    unsafe {
        if OpenClipboard(Some(owner)).is_err() {
            return false;
        }
        let _ = EmptyClipboard();
        let ok = put_clipboard(CF_UNICODETEXT.0 as u32, &bytes);
        let _ = CloseClipboard();
        ok
    }
}

/// Windows Terminal in `dir` if installed, otherwise PowerShell.
pub fn terminal(dir: &Path) {
    use std::os::windows::process::CommandExt;
    let wt = std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join(r"Microsoft\WindowsApps\wt.exe"));
    if let Some(wt) = wt.filter(|p| p.exists()) {
        if std::process::Command::new(wt).arg("-d").arg(dir).spawn().is_ok() {
            return;
        }
    }
    const CREATE_NEW_CONSOLE: u32 = 0x10;
    let _ = std::process::Command::new("powershell.exe").arg("-NoLogo").current_dir(dir).creation_flags(CREATE_NEW_CONSOLE).spawn();
}

pub fn pick_folder(owner: HWND, title: &str) -> Option<PathBuf> {
    unsafe {
        let d: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let opts = d.GetOptions().ok()?;
        d.SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM).ok()?;
        let t = wide(title);
        let _ = d.SetTitle(PCWSTR(t.as_ptr()));
        d.Show(Some(owner)).ok()?;
        let item = d.GetResult().ok()?;
        let p = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as _));
        s.map(PathBuf::from)
    }
}

fn item_array(paths: &[PathBuf]) -> Option<IShellItemArray> {
    unsafe {
        let pidls: Vec<*mut ITEMIDLIST> = paths.iter().map(|p| ILCreateFromPathW(PCWSTR(wide(p).as_ptr()))).filter(|p| !p.is_null()).collect();
        if pidls.is_empty() {
            return None;
        }
        let consts: Vec<*const ITEMIDLIST> = pidls.iter().map(|p| *p as *const _).collect();
        let arr = SHCreateShellItemArrayFromIDLists(&consts).ok();
        for p in pidls {
            ILFree(Some(p));
        }
        arr
    }
}

/// The Windows share sheet for these files (the same as Explorer's Share button).
pub fn share(paths: &[PathBuf], owner: HWND) -> bool {
    unsafe {
        let Some(arr) = item_array(paths) else { return false };
        let Ok(cm) = arr.BindToHandler::<_, IContextMenu>(None, &BHID_SFUIObject) else { return false };
        let Ok(menu) = CreatePopupMenu() else { return false };
        let _ = cm.QueryContextMenu(menu, 0, 1, 0x7FFF, CMF_NORMAL);
        let info = CMINVOKECOMMANDINFO {
            cbSize: std::mem::size_of::<CMINVOKECOMMANDINFO>() as u32,
            hwnd: owner,
            lpVerb: PCSTR(c"Windows.ModernShare".as_ptr() as *const u8),
            nShow: 1,
            ..Default::default()
        };
        let ok = cm.InvokeCommand(&info).is_ok();
        let _ = DestroyMenu(menu);
        ok
    }
}

fn class_of(h: HWND) -> String {
    let mut buf = [0u16; 64];
    let n = unsafe { GetClassNameW(h, &mut buf) } as usize;
    String::from_utf16_lossy(&buf[..n])
}

/// Files selected in the foreground Explorer window or on the desktop.
pub fn explorer_selection() -> Vec<PathBuf> {
    unsafe {
        let fg = GetForegroundWindow();
        let class = class_of(fg);
        let Ok(windows) = CoCreateInstance::<_, IShellWindows>(&ShellWindows, None, CLSCTX_ALL) else { return vec![] };
        let browser: Option<IShellBrowser> = if class == "Progman" || class == "WorkerW" {
            let loc = windows::Win32::System::Variant::VARIANT::from(0i32);
            let mut hwnd = 0i32;
            windows
                .FindWindowSW(&loc, &windows::Win32::System::Variant::VARIANT::default(), SWC_DESKTOP, &mut hwnd, SWFO_NEEDDISPATCH)
                .ok()
                .and_then(|d| d.cast::<IServiceProvider>().ok())
                .and_then(|sp| sp.QueryService::<IShellBrowser>(&SID_STopLevelBrowser).ok())
        } else if class == "CabinetWClass" {
            // Windows 11 tabbed Explorer shares one top-level CabinetWClass HWND across tabs;
            // match the active visible ShellTabWindowClass child against IShellBrowser::GetWindow.
            let mut active_tab = None;
            let mut after = None;
            while let Ok(child) = FindWindowExW(Some(fg), after, w!("ShellTabWindowClass"), None) {
                if child.is_invalid() {
                    break;
                }
                if IsWindowVisible(child).as_bool() {
                    active_tab = Some(child);
                    break;
                }
                after = Some(child);
            }
            let n = windows.Count().unwrap_or(0);
            let mut fallback = None;
            let mut exact = None;
            for i in 0..n {
                let Ok(d) = windows.Item(&windows::Win32::System::Variant::VARIANT::from(i)) else { continue };
                let Ok(wb) = d.cast::<IWebBrowserApp>() else { continue };
                if wb.HWND().ok().map(|h| h.0 as isize) != Some(fg.0 as isize) {
                    continue;
                }
                let Ok(sp) = wb.cast::<IServiceProvider>() else { continue };
                let Ok(sb) = sp.QueryService::<IShellBrowser>(&SID_STopLevelBrowser) else { continue };
                if active_tab.is_some_and(|tab| sb.GetWindow().ok() == Some(tab)) {
                    exact = Some(sb);
                    break;
                }
                if fallback.is_none() {
                    fallback = Some(sb);
                }
            }
            exact.or(fallback)
        } else {
            None
        };
        let Some(view) = browser.and_then(|b| b.QueryActiveShellView().ok()) else { return vec![] };
        let Ok(fv) = view.cast::<IFolderView2>() else { return vec![] };
        let Ok(arr) = fv.GetSelection(false) else { return vec![] };
        let n = arr.GetCount().unwrap_or(0);
        (0..n)
            .filter_map(|i| {
                let it = arr.GetItemAt(i).ok()?;
                let p = it.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
                let s = p.to_string().ok();
                CoTaskMemFree(Some(p.0 as _));
                s.map(PathBuf::from)
            })
            .collect()
    }
}

fn set_reg(root: HKEY, key: &str, name: Option<&str>, value: &str) -> bool {
    unsafe {
        let k = wide(key);
        let mut h = HKEY::default();
        if RegCreateKeyExW(root, PCWSTR(k.as_ptr()), None, None, REG_OPTION_NON_VOLATILE, KEY_WRITE, None, &mut h, None).is_err() {
            return false;
        }
        let v = wide(value);
        let bytes = std::slice::from_raw_parts(v.as_ptr() as *const u8, v.len() * 2);
        let n = name.map(wide);
        let r = RegSetValueExW(h, n.as_ref().map(|n| PCWSTR(n.as_ptr())).unwrap_or(PCWSTR::null()), None, REG_SZ, Some(bytes));
        let _ = RegCloseKey(h);
        r.is_ok()
    }
}

fn delete_tree(root: HKEY, key: &str) {
    unsafe {
        let k = wide(key);
        let _ = RegDeleteTreeW(root, PCWSTR(k.as_ptr()));
        let _ = RegDeleteKeyW(root, PCWSTR(k.as_ptr()));
    }
}

fn exe() -> String {
    std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_default()
}

const VERB_KEYS: [&str; 3] = [r"Software\Classes\*\shell\ShiftDrop", r"Software\Classes\Directory\shell\ShiftDrop", r"Software\Classes\Drive\shell\ShiftDrop"];

/// "ShiftDrop" in Explorer's right-click menu for files and folders (per user, no admin).
pub fn set_context_menu(on: bool) {
    for key in VERB_KEYS {
        if on {
            let exe = exe();
            set_reg(HKEY_CURRENT_USER, key, None, "ShiftDrop");
            set_reg(HKEY_CURRENT_USER, key, Some("MUIVerb"), "ShiftDrop…");
            set_reg(HKEY_CURRENT_USER, key, Some("Icon"), &format!("\"{exe}\",0"));
            set_reg(HKEY_CURRENT_USER, key, Some("MultiSelectModel"), "Player");
            set_reg(HKEY_CURRENT_USER, &format!(r"{key}\command"), None, &format!("\"{exe}\" --wheel \"%1\""));
        } else {
            delete_tree(HKEY_CURRENT_USER, key);
        }
    }
    unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) };
}

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";

pub fn set_start_with_windows(on: bool) {
    if on {
        set_reg(HKEY_CURRENT_USER, RUN_KEY, Some("ShiftDrop"), &format!("\"{}\" --background", exe()));
    } else {
        unsafe {
            let k = wide(RUN_KEY);
            let mut h = HKEY::default();
            if RegOpenKeyExW(HKEY_CURRENT_USER, PCWSTR(k.as_ptr()), None, KEY_WRITE, &mut h).is_ok() {
                let _ = RegDeleteValueW(h, w!("ShiftDrop"));
                let _ = RegCloseKey(h);
            }
        }
    }
}

pub fn starts_with_windows() -> bool {
    unsafe {
        let k = wide(RUN_KEY);
        let mut n = 0u32;
        RegGetValueW(HKEY_CURRENT_USER, PCWSTR(k.as_ptr()), w!("ShiftDrop"), RRF_RT_REG_SZ, None, None, Some(&mut n)).is_ok()
    }
}
