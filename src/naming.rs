//! Output names beside the original. Nothing is ever overwritten: a finished file is moved to the
//! first free name with a no-replace move, so two jobs racing for `photo.jpg` get `photo.jpg` and
//! `photo (2).jpg`.

use std::ffi::OsStr;
use std::fs::{self, OpenOptions};
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use windows::Win32::Storage::FileSystem::{MOVEFILE_COPY_ALLOWED, MOVEFILE_WRITE_THROUGH, MoveFileExW};
use windows::core::PCWSTR;

const DOUBLE_EXTS: [&str; 4] = ["tar.gz", "tar.bz2", "tar.xz", "tar.zst"];

/// `("Page 001", "pdf")`; `archive.tar.gz` gives `("archive", "tar.gz")`; `.env` gives `(".env", "")`.
pub fn stem_ext(path: &Path) -> (String, String) {
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let lower = name.to_lowercase();
    for d in DOUBLE_EXTS {
        if lower.len() > d.len() + 1 && lower.ends_with(&format!(".{d}")) {
            return (name[..name.len() - d.len() - 1].to_string(), d.to_string());
        }
    }
    match name.rfind('.') {
        Some(i) if i > 0 => (name[..i].to_string(), name[i + 1..].to_lowercase()),
        _ => (name, String::new()),
    }
}

fn join(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    if ext.is_empty() { dir.join(stem) } else { dir.join(format!("{stem}.{ext}")) }
}

fn dir_of(input: &Path) -> &Path {
    input.parent().unwrap_or(Path::new("."))
}

/// `Page 001.pdf` + `jpg` -> `Page 001.jpg`
pub fn converted(input: &Path, ext: &str) -> PathBuf {
    fit_name(join(dir_of(input), &stem_ext(input).0, ext), 0)
}

/// `photo.jpg` + `Compressed` + `jpg` -> `photo Compressed.jpg`
pub fn suffixed(input: &Path, suffix: &str, ext: &str) -> PathBuf {
    fit_name(join(dir_of(input), &format!("{} {suffix}", stem_ext(input).0), ext), suffix.chars().count() + 1)
}

/// `Page 001.pdf` + `Pages` -> folder `Page 001 Pages`
pub fn folder_for(input: &Path, suffix: &str) -> PathBuf {
    fit_name(dir_of(input).join(format!("{} {suffix}", stem_ext(input).0)), suffix.chars().count() + 1)
}

/// Redirects an output path into `dir` when the user configured a custom output folder.
pub fn place(want: PathBuf, dir: Option<&Path>) -> PathBuf {
    match dir.filter(|d| !d.as_os_str().is_empty()) {
        Some(d) => d.join(want.file_name().unwrap_or_default()),
        None => want,
    }
}

/// Shortens a stem that would push the name past what Windows allows (255 per name, and our temp
/// name adds ~10), keeping the last `keep` characters (a tool suffix) intact.
fn fit_name(want: PathBuf, keep: usize) -> PathBuf {
    fit(want, keep, false)
}

/// Like the default naming, but also keeps the whole path under MAX_PATH, for writers that can't
/// take longer paths (Windows Imaging Component without long-path support switched on).
pub fn fit_path(want: PathBuf, keep: usize) -> PathBuf {
    fit(want, keep, true)
}

fn fit(want: PathBuf, keep: usize, whole_path: bool) -> PathBuf {
    let (stem, ext) = stem_ext(&want);
    let dir = want.parent().map(Path::to_path_buf).unwrap_or_default();
    let dir_len = dir.as_os_str().encode_wide().count() + 1;
    let ext_len = if ext.is_empty() { 0 } else { ext.encode_utf16().count() + 1 };
    let room = if whole_path { 240usize.saturating_sub(dir_len).min(230) } else { 240 };
    let budget = room.saturating_sub(ext_len);
    let chars: Vec<char> = stem.chars().collect();
    if stem.encode_utf16().count() <= budget || chars.len() <= keep {
        return want;
    }
    let tail: String = chars[chars.len() - keep..].iter().collect();
    let room = budget.saturating_sub(tail.encode_utf16().count());
    let mut head = String::new();
    for c in &chars[..chars.len() - keep] {
        if head.encode_utf16().count() + c.len_utf16() > room {
            break;
        }
        head.push(*c);
    }
    let head = head.trim_end_matches(['.', ' ']);
    if head.is_empty() {
        return want;
    }
    let name = format!("{head}{tail}");
    dir.join(if ext.is_empty() { name } else { format!("{name}.{ext}") })
}

/// n = 1 gives the path itself, n >= 2 gives `stem (n).ext` like Explorer.
pub fn numbered(path: &Path, n: u32) -> PathBuf {
    if n <= 1 {
        return path.to_path_buf();
    }
    let (stem, ext) = stem_ext(path);
    join(dir_of(path), &format!("{stem} ({n})"), &ext)
}

/// Folders have no extension: `report v1.2 Pages` -> `report v1.2 Pages (2)`.
pub fn numbered_dir(path: &Path, n: u32) -> PathBuf {
    if n <= 1 {
        return path.to_path_buf();
    }
    let name = path.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    dir_of(path).join(format!("{name} ({n})"))
}

fn wide(p: &Path) -> Vec<u16> {
    let w: Vec<u16> = OsStr::new(p).encode_wide().collect();
    // MoveFileExW only takes paths past MAX_PATH in the \\?\ form unless long paths are switched on
    let full: Vec<u16> = match std::path::absolute(p) {
        Ok(f) if w.len() >= 260 => f.as_os_str().encode_wide().collect(),
        _ => return w.into_iter().chain(Some(0)).collect(),
    };
    let u = |s: &str| s.encode_utf16().collect::<Vec<u16>>();
    let long = if full.starts_with(&u(r"\\?\")) {
        full
    } else if let Some(unc) = full.strip_prefix(&u(r"\\")[..]) {
        [u(r"\\?\UNC\"), unc.to_vec()].concat()
    } else {
        [u(r"\\?\"), full].concat()
    };
    long.into_iter().chain(Some(0)).collect()
}

/// Moves `from` to `to` only if `to` doesn't exist. Ok(false) when the name is taken.
fn move_no_replace(from: &Path, to: &Path) -> io::Result<bool> {
    let (f, t) = (wide(from), wide(to));
    match unsafe {
        MoveFileExW(PCWSTR(f.as_ptr()), PCWSTR(t.as_ptr()), MOVEFILE_COPY_ALLOWED | MOVEFILE_WRITE_THROUGH)
    } {
        Ok(()) => Ok(true),
        Err(e) => {
            let code = (e.code().0 & 0xFFFF) as i32;
            if code == 80 || code == 183 { Ok(false) } else { Err(io::Error::from_raw_os_error(code)) }
        }
    }
}

static TAG: AtomicU32 = AtomicU32::new(0);

fn tag() -> String {
    format!("{:x}{:x}", std::process::id() & 0xFFFF, TAG.fetch_add(1, Ordering::Relaxed))
}

/// Where outputs go when the input's folder can't be written to.
pub fn fallback_dir() -> PathBuf {
    let home = std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    home.join("Downloads").join("ShiftDrop")
}

/// One output file in progress. Producers write to `tmp()` (same folder, same extension, so
/// encoders that pick the format from the name still work), then `commit()` claims the name.
/// Dropping it uncommitted deletes the partial file.
pub struct Pending {
    tmp: PathBuf,
    want: PathBuf,
    pub relocated: bool,
    done: bool,
}

impl Pending {
    pub fn new(want: PathBuf) -> io::Result<Pending> {
        let dir = dir_of(&want);
        let ready = if dir.exists() { Ok(()) } else { fs::create_dir_all(dir) };
        match ready.and_then(|_| Self::claim_tmp(&want)) {
            Ok(tmp) => Ok(Pending { tmp, want, relocated: false, done: false }),
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied || e.raw_os_error() == Some(19) => {
                let dir = fallback_dir();
                fs::create_dir_all(&dir)?;
                let want = dir.join(want.file_name().unwrap_or_default());
                let tmp = Self::claim_tmp(&want)?;
                Ok(Pending { tmp, want, relocated: true, done: false })
            }
            Err(e) => Err(e),
        }
    }

    fn claim_tmp(want: &Path) -> io::Result<PathBuf> {
        let (stem, ext) = stem_ext(want);
        loop {
            let tmp = join(dir_of(want), &format!("~{stem}.{}", tag()), &ext);
            match OpenOptions::new().write(true).create_new(true).open(&tmp) {
                Ok(_) => return Ok(tmp),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
    }

    pub fn tmp(&self) -> &Path {
        &self.tmp
    }

    /// The name this output will get if nothing else takes it first.
    pub fn want(&self) -> &Path {
        &self.want
    }

    pub fn commit(mut self) -> io::Result<PathBuf> {
        if fs::metadata(&self.tmp)?.len() == 0 {
            return Err(io::Error::other("the converter produced an empty file"));
        }
        for n in 1..10_000 {
            let to = numbered(&self.want, n);
            if move_no_replace(&self.tmp, &to)? {
                self.done = true;
                return Ok(to);
            }
        }
        Err(io::Error::other("no free output name"))
    }
}

impl Drop for Pending {
    fn drop(&mut self) {
        if !self.done {
            let _ = fs::remove_file(&self.tmp);
        }
    }
}

/// A new output folder (`Page 001 Pages`, then `Page 001 Pages (2)`). Deleted with its contents on
/// drop unless `keep()` is called, so a failed split leaves nothing behind.
pub struct PendingDir {
    path: PathBuf,
    kept: bool,
}

impl PendingDir {
    /// Falls back to `fallback_dir()` only when the folder refuses writes: Documents, Desktop and
    /// Downloads carry the read-only attribute as a customisation flag but are writable.
    pub fn claim(want: &Path) -> io::Result<PendingDir> {
        match Self::claim_at(want) {
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied || e.raw_os_error() == Some(19) => {
                Self::claim_at(&fallback_dir().join(want.file_name().unwrap_or_default()))
            }
            r => r,
        }
    }

    fn claim_at(want: &Path) -> io::Result<PendingDir> {
        for n in 1..10_000 {
            let p = numbered_dir(want, n);
            match fs::create_dir_all(dir_of(&p)).and_then(|_| fs::create_dir(&p)) {
                Ok(()) => return Ok(PendingDir { path: p, kept: false }),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        Err(io::Error::other("no free folder name"))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn keep(mut self) -> PathBuf {
        self.kept = true;
        self.path.clone()
    }
}

impl Drop for PendingDir {
    fn drop(&mut self) {
        if !self.kept {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("shiftdrop-naming-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_pdf_page_becomes_a_jpg_with_the_same_name() {
        assert_eq!(converted(Path::new(r"C:\x\Page 001.pdf"), "jpg"), PathBuf::from(r"C:\x\Page 001.jpg"));
    }

    #[test]
    fn dotted_unicode_and_extensionless_names_keep_their_stem() {
        assert_eq!(stem_ext(Path::new("v1.2.final.PNG")), ("v1.2.final".into(), "png".into()));
        assert_eq!(stem_ext(Path::new("Résumé (final).docx")), ("Résumé (final)".into(), "docx".into()));
        assert_eq!(stem_ext(Path::new("写真 2026.heic")), ("写真 2026".into(), "heic".into()));
        assert_eq!(stem_ext(Path::new("Makefile")), ("Makefile".into(), "".into()));
        assert_eq!(stem_ext(Path::new(".env")), (".env".into(), "".into()));
        assert_eq!(stem_ext(Path::new("backup.tar.gz")), ("backup".into(), "tar.gz".into()));
        assert_eq!(stem_ext(Path::new(".tar.gz")), (".tar".into(), "gz".into()));
    }

    #[test]
    fn tools_add_a_suffix_and_folders_get_one_too() {
        assert_eq!(suffixed(Path::new(r"C:\a\photo 2.jpg"), "Compressed", "jpg"), PathBuf::from(r"C:\a\photo 2 Compressed.jpg"));
        assert_eq!(folder_for(Path::new(r"C:\a\Page 001.pdf"), "Pages"), PathBuf::from(r"C:\a\Page 001 Pages"));
    }

    #[test]
    fn a_name_at_the_windows_limit_still_gets_an_output_with_its_suffix() {
        let d = scratch("long");
        let stem: String = "写真 holiday ".repeat(40).chars().take(250).collect();
        let input = d.join(format!("{stem}.png"));
        let want = suffixed(&input, "Compressed", "jpg");
        let name = want.file_name().unwrap().to_string_lossy().into_owned();
        assert!(name.encode_utf16().count() <= 240, "{} chars", name.encode_utf16().count());
        assert!(name.ends_with(" Compressed.jpg"));
        let p = Pending::new(want).unwrap();
        fs::write(p.tmp(), b"x").unwrap();
        assert!(p.commit().unwrap().exists());
    }

    #[test]
    fn collisions_count_up_like_explorer() {
        assert_eq!(numbered(Path::new(r"C:\a\b.jpg"), 1), PathBuf::from(r"C:\a\b.jpg"));
        assert_eq!(numbered(Path::new(r"C:\a\b.jpg"), 2), PathBuf::from(r"C:\a\b (2).jpg"));
        assert_eq!(numbered(Path::new(r"C:\a\b.tar.gz"), 3), PathBuf::from(r"C:\a\b (3).tar.gz"));
    }

    #[test]
    fn committing_never_overwrites_an_existing_file() {
        let d = scratch("nooverwrite");
        let want = d.join("Page 001.jpg");
        fs::write(&want, b"original").unwrap();
        let p = Pending::new(want.clone()).unwrap();
        fs::write(p.tmp(), b"new").unwrap();
        let got = p.commit().unwrap();
        assert_eq!(got, d.join("Page 001 (2).jpg"));
        assert_eq!(fs::read(&want).unwrap(), b"original");
    }

    #[test]
    fn many_threads_writing_the_same_name_all_get_distinct_files() {
        let d = scratch("race");
        let want = d.join("same name ü.png");
        let got: Vec<PathBuf> = std::thread::scope(|s| {
            let hs: Vec<_> = (0..32)
                .map(|i| {
                    let want = want.clone();
                    s.spawn(move || {
                        let p = Pending::new(want).unwrap();
                        fs::write(p.tmp(), format!("{i}")).unwrap();
                        p.commit().unwrap()
                    })
                })
                .collect();
            hs.into_iter().map(|h| h.join().unwrap()).collect()
        });
        let mut uniq = got.clone();
        uniq.sort();
        uniq.dedup();
        assert_eq!(uniq.len(), 32);
        assert_eq!(fs::read_dir(&d).unwrap().count(), 32, "no temp files left behind");
    }

    #[test]
    fn a_failed_output_leaves_nothing_behind() {
        let d = scratch("fail");
        {
            let p = Pending::new(d.join("x.mp4")).unwrap();
            fs::write(p.tmp(), b"half a video").unwrap();
        }
        let p = Pending::new(d.join("y.mp4")).unwrap();
        assert!(p.commit().is_err(), "empty output is refused");
        assert_eq!(fs::read_dir(&d).unwrap().count(), 0);
    }

    #[test]
    fn output_folders_are_numbered_and_removed_unless_kept() {
        let d = scratch("dirs");
        let want = d.join("Page 001 Pages");
        let a = PendingDir::claim(&want).unwrap();
        let b = PendingDir::claim(&want).unwrap();
        assert_eq!(b.path(), d.join("Page 001 Pages (2)"));
        fs::write(b.path().join("p1.jpg"), b"x").unwrap();
        drop(b);
        assert!(!d.join("Page 001 Pages (2)").exists());
        assert_eq!(a.keep(), want);
        assert!(want.exists());
    }
}
