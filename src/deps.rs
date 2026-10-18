//! Finds the bundled helpers. Installed layout: `<app>\shiftdrop.exe` with `<app>\bin\` holding
//! ffmpeg.exe, ffprobe.exe, pdfium.dll, onnxruntime.dll, DirectML.dll and `<app>\models\`.
//! During development `SHIFTDROP_BIN` points at a folder with the same layout.

use std::path::PathBuf;
use std::sync::OnceLock;

fn app_dir() -> PathBuf {
    std::env::current_exe().ok().and_then(|p| p.parent().map(|p| p.to_path_buf())).unwrap_or_default()
}

fn search(file: &str, extra: &[&str]) -> Option<PathBuf> {
    let mut dirs = vec![];
    if let Some(d) = std::env::var_os("SHIFTDROP_BIN") {
        dirs.push(PathBuf::from(d));
    }
    let app = app_dir();
    dirs.push(app.join("bin"));
    // target\debug\shiftdrop.exe -> repo\vendor\bin
    for up in app.ancestors().take(4) {
        dirs.push(up.join("vendor").join("bin"));
    }
    dirs.extend(extra.iter().map(PathBuf::from));
    if let Some(path) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&path));
    }
    dirs.into_iter().map(|d| d.join(file)).find(|p| p.is_file())
}

macro_rules! cached {
    ($name:ident, $file:expr, $extra:expr) => {
        pub fn $name() -> Option<PathBuf> {
            static P: OnceLock<Option<PathBuf>> = OnceLock::new();
            P.get_or_init(|| search($file, $extra)).clone()
        }
    };
}

cached!(ffmpeg, "ffmpeg.exe", &[r"C:\ffmpeg\bin"]);
cached!(ffprobe, "ffprobe.exe", &[r"C:\ffmpeg\bin"]);
cached!(pdfium, "pdfium.dll", &[]);
cached!(onnxruntime, "onnxruntime.dll", &[]);

/// Background-removal model.
pub fn cutout_model() -> Option<PathBuf> {
    static P: OnceLock<Option<PathBuf>> = OnceLock::new();
    P.get_or_init(|| {
        let mut dirs = vec![app_dir().join("models")];
        if let Some(d) = std::env::var_os("SHIFTDROP_BIN") {
            dirs.push(PathBuf::from(d).join("..").join("models"));
        }
        for up in app_dir().ancestors().take(4) {
            dirs.push(up.join("vendor").join("models"));
        }
        dirs.into_iter().map(|d| d.join("cutout.onnx")).find(|p| p.is_file())
    })
    .clone()
}

/// Windows' own bsdtar (libarchive), used to unpack RAR and 7z.
pub fn system_tar() -> Option<PathBuf> {
    let p = PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into()))
        .join("System32")
        .join("tar.exe");
    p.is_file().then_some(p)
}
