//! A small rolling log in %APPDATA%\ShiftDrop\shiftdrop.log for "what went wrong" reports.

use std::io::Write;

pub fn path() -> std::path::PathBuf {
    crate::settings::data_dir().join("shiftdrop.log")
}

pub fn write(msg: &str) {
    let p = path();
    let _ = std::fs::create_dir_all(p.parent().unwrap());
    if std::fs::metadata(&p).map(|m| m.len() > 1_000_000).unwrap_or(false) {
        let _ = std::fs::rename(&p, p.with_extension("old.log"));
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&p) {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let _ = writeln!(f, "{t} {msg}");
    }
}
