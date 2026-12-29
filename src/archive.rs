//! ZIP, TAR (plain, gzip, bzip2, xz) and 7z through Rust crates; RAR and zstd tarballs are
//! unpacked with Windows' own tar.exe, which can't handle names outside the system code page.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufRead, BufReader, BufWriter, Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::System::Time::{
    FileTimeToSystemTime, SystemTimeToFileTime, SystemTimeToTzSpecificLocalTime, TzSpecificLocalTimeToSystemTime,
};
use zip::CompressionMethod;
use zip::write::SimpleFileOptions;

use crate::catalog::{Format, ToolId};
use crate::deps;
use crate::naming::{Pending, PendingDir, converted, numbered, numbered_dir, stem_ext};
use crate::ops::{Ctx, OpError, OpResult, Outputs};
use crate::tools::Params;

const DAMAGED: &str = "This file looks damaged or isn't really an archive.";
const LOCKED: &str = "This archive is password-protected.";
const UNSAFE: &str = "This archive has entries that would land outside its folder, so nothing was unpacked.";
const EMPTY: &str = "This archive is empty.";

fn bad(s: impl Into<String>) -> OpError {
    OpError::BadInput(s.into())
}

pub fn convert(input: &Path, to: Format, ctx: &Ctx) -> OpResult<Outputs> {
    if !matches!(to, Format::Zip | Format::Tar | Format::TarGz) {
        return Err(OpError::Unsupported(format!("Archives can't become {}.", to.label())));
    }
    if input.is_dir() {
        let want = ctx.dest(beside(input, to.ext()));
        return Ok(vec![pack(&walk(&[input.to_path_buf()])?, to, want, ctx, (0.0, 1.0))?]);
    }
    if to.matches_ext(&stem_ext(input).1) {
        return Err(bad(format!("This is already a {} file.", to.label())));
    }
    let stage = PendingDir::claim(&input.with_file_name(format!("~{}.unpacking", stem_ext(input).0)))?;
    unpack(input, stage.path(), &Ctx { progress: &Span { ctx, from: 0.0, to: 0.5 }, prefs: ctx.prefs })?;
    let mut roots: Vec<PathBuf> = fs::read_dir(stage.path())?.map(|e| e.map(|e| e.path())).collect::<io::Result<_>>()?;
    roots.sort();
    Ok(vec![pack(&walk(&roots)?, to, ctx.dest(converted(input, to.ext())), ctx, (0.5, 1.0))?])
}

pub fn tool(tool: ToolId, inputs: &[PathBuf], _params: &Params, ctx: &Ctx) -> OpResult<Outputs> {
    let first = inputs.first().ok_or_else(|| bad("No files"))?;
    match tool {
        ToolId::Extract => extract(first, ctx),
        _ => Err(OpError::Unsupported(format!("{tool:?} isn't available for archives."))),
    }
}

/// Zip several files and folders into one archive beside the first one (the Zip action).
pub fn zip_files(files: &[PathBuf], ctx: &Ctx) -> OpResult<Outputs> {
    let first = files.first().ok_or_else(|| bad("No files"))?;
    let want = match files.len() {
        1 => beside(first, "zip"),
        n => {
            let stem = if first.is_dir() { file_name(first) } else { stem_ext(first).0 };
            first.with_file_name(format!("{stem} and {} more.zip", n - 1))
        }
    };
    Ok(vec![pack(&walk(files)?, Format::Zip, ctx.dest(want), ctx, (0.0, 1.0))?])
}

fn file_name(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// `photos` -> `photos.zip` for a folder (dots and all), `notes.txt` -> `notes.zip` for a file.
fn beside(input: &Path, ext: &str) -> PathBuf {
    if input.is_dir() { input.with_file_name(format!("{}.{ext}", file_name(input))) } else { converted(input, ext) }
}

fn extract(input: &Path, ctx: &Ctx) -> OpResult<Outputs> {
    let fmt = sniff(input)?;
    if matches!(fmt, Fmt::Gz | Fmt::Bz2 | Fmt::Xz) && !holds_tar(input, fmt)? {
        let out = Pending::new(ctx.dest(input.with_file_name(single_name(input)?)))?;
        decompress_one(input, fmt, out.tmp(), ctx)?;
        return Ok(vec![out.commit()?]);
    }
    let dir = PendingDir::claim(&ctx.dest(input.with_file_name(stem_ext(input).0)))?;
    unpack(input, dir.path(), ctx)?;
    Ok(vec![dir.keep()])
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Fmt {
    Zip,
    Tar,
    Gz,
    Bz2,
    Xz,
    SevenZ,
    /// RAR and zstd: Windows' tar.exe.
    System,
}

fn read_up_to(mut r: impl Read, buf: &mut [u8]) -> io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..])? {
            0 => break,
            k => n += k,
        }
    }
    Ok(n)
}

fn sniff(input: &Path) -> OpResult<Fmt> {
    let mut head = [0u8; 512];
    let n = read_up_to(File::open(input)?, &mut head)?;
    let ext = stem_ext(input).1;
    Ok(match &head[..n] {
        [b'P', b'K', 3, 4, ..] | [b'P', b'K', 5, 6, ..] | [b'P', b'K', 7, 8, ..] => Fmt::Zip,
        [0x1f, 0x8b, ..] => Fmt::Gz,
        [b'B', b'Z', b'h', ..] => Fmt::Bz2,
        [0xfd, b'7', b'z', b'X', b'Z', 0, ..] => Fmt::Xz,
        [b'7', b'z', 0xbc, 0xaf, 0x27, 0x1c, ..] => Fmt::SevenZ,
        [b'R', b'a', b'r', b'!', 0x1a, 7, ..] | [0x28, 0xb5, 0x2f, 0xfd, ..] => Fmt::System,
        h if h.get(257..262) == Some(b"ustar") || (n == 512 && ext == "tar") => Fmt::Tar,
        h if !h.is_empty() && ext == "zip" => Fmt::Zip,
        _ => return Err(bad(DAMAGED)),
    })
}

fn decoder<'a>(fmt: Fmt, r: impl Read + 'a) -> Box<dyn Read + 'a> {
    match fmt {
        Fmt::Gz => Box::new(flate2::read::MultiGzDecoder::new(r)),
        Fmt::Bz2 => Box::new(bzip2::read::MultiBzDecoder::new(r)),
        Fmt::Xz => Box::new(lzma_rust2::XzReader::new(r, true)),
        _ => Box::new(r),
    }
}

/// Is this gzip/bzip2/xz stream a tarball, or one compressed file?
fn holds_tar(input: &Path, fmt: Fmt) -> OpResult<bool> {
    let mut head = [0u8; 512];
    let n = read_up_to(decoder(fmt, BufReader::new(File::open(input)?)), &mut head).map_err(|_| bad(DAMAGED))?;
    Ok((n == 512 && &head[257..262] == b"ustar") || matches!(stem_ext(input).1.as_str(), "tar.gz" | "tgz" | "tar.bz2" | "tar.xz"))
}

/// `data.csv.gz` -> `data.csv`, `logs.tgz` -> `logs.tar`.
fn single_name(input: &Path) -> OpResult<String> {
    let (stem, ext) = stem_ext(input);
    let name = safe_path(&if ext == "tgz" { format!("{stem}.tar") } else { stem })?.to_string_lossy().into_owned();
    if name.is_empty() { Err(bad(DAMAGED)) } else { Ok(name) }
}

fn decompress_one(input: &Path, fmt: Fmt, to: &Path, ctx: &Ctx) -> OpResult<()> {
    let total = fs::metadata(input)?.len();
    let mut r = decoder(fmt, Metered::new(BufReader::new(File::open(input)?), 0, total, ctx));
    let mut out = File::create(to)?;
    let n = copy(&mut r, &mut out, ctx, &mut Meter::default())?;
    if n == 0 {
        return Err(bad(EMPTY));
    }
    if let Ok(t) = fs::metadata(input).and_then(|m| m.modified()) {
        let _ = out.set_modified(t);
    }
    Ok(())
}

/// Unpacks into `dest`, an empty folder this job owns (so a failure can simply delete it).
fn unpack(input: &Path, dest: &Path, ctx: &Ctx) -> OpResult<()> {
    let fmt = sniff(input)?;
    let mut dirs = vec![];
    match fmt {
        Fmt::Zip => unzip(input, dest, ctx, &mut dirs)?,
        Fmt::SevenZ => un7z(input, dest, ctx, &mut dirs)?,
        Fmt::System => system_untar(input, dest, ctx)?,
        Fmt::Tar => untar(input, fmt, dest, ctx, &mut dirs)?,
        _ if holds_tar(input, fmt)? => untar(input, fmt, dest, ctx, &mut dirs)?,
        _ => decompress_one(input, fmt, &dest.join(single_name(input)?), ctx)?,
    }
    for (d, t) in dirs.iter().rev() {
        let _ = OpenOptions::new().access_mode(0x100).custom_flags(0x0200_0000).open(d).and_then(|f| f.set_modified(*t));
    }
    if fs::read_dir(dest)?.next().is_none() {
        return Err(bad(EMPTY));
    }
    ctx.progress.set(1.0);
    Ok(())
}

/// The relative path an entry may be written to, or BadInput if it tries to escape (`..`,
/// absolute paths, drive letters, streams, device names). Characters Windows forbids become `_`.
fn safe_path(name: &str) -> OpResult<PathBuf> {
    if name.starts_with(['/', '\\']) || name.contains(':') || name.contains('\0') {
        return Err(bad(UNSAFE));
    }
    let mut out = PathBuf::new();
    for part in name.split(['/', '\\']) {
        if part.is_empty() || part == "." {
            continue;
        }
        if part.trim_end_matches(['.', ' ']).is_empty() && part.contains("..") {
            return Err(bad(UNSAFE));
        }
        let base = part.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
        let numbered_device = base.len() == 4
            && (base.starts_with("COM") || base.starts_with("LPT"))
            && base.ends_with(|c: char| c.is_ascii_digit() || "¹²³".contains(c));
        if matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$") || numbered_device {
            return Err(bad(UNSAFE));
        }
        let clean: String = part.chars().map(|c| if c < ' ' || "<>\"|?*".contains(c) { '_' } else { c }).collect();
        let clean = clean.trim_end_matches(['.', ' ']);
        out.push(if clean.is_empty() { "_" } else { clean });
    }
    Ok(out)
}

fn read_err(ctx: &Ctx) -> OpError {
    if ctx.progress.cancelled() { OpError::Cancelled } else { bad(DAMAGED) }
}

/// Bytes written so far against the archive's total, for archives that list sizes up front.
#[derive(Default)]
struct Meter {
    done: u64,
    total: u64,
}

/// Reports `(done + bytes read) / total` as it is read, and stops on cancel.
struct Metered<'a, R> {
    inner: R,
    done: u64,
    total: u64,
    ctx: &'a Ctx<'a>,
}

impl<'a, R> Metered<'a, R> {
    fn new(inner: R, done: u64, total: u64, ctx: &'a Ctx<'a>) -> Self {
        Metered { inner, done, total: total.max(1), ctx }
    }
}

impl<R: Read> Read for Metered<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.ctx.progress.cancelled() {
            return Err(io::Error::other("cancelled"));
        }
        let n = self.inner.read(buf)?;
        self.done += n as u64;
        self.ctx.progress.set(self.done as f32 / self.total as f32);
        Ok(n)
    }
}

/// Keeps one share of the overall progress bar, e.g. unpacking is the first half of a repack.
struct Span<'a> {
    ctx: &'a Ctx<'a>,
    from: f32,
    to: f32,
}

impl crate::ops::Progress for Span<'_> {
    fn set(&self, fraction: f32) {
        self.ctx.progress.set(self.from + (self.to - self.from) * fraction.clamp(0.0, 1.0));
    }
    fn cancelled(&self) -> bool {
        self.ctx.progress.cancelled()
    }
}

fn copy(r: &mut dyn Read, w: &mut dyn Write, ctx: &Ctx, meter: &mut Meter) -> OpResult<u64> {
    let mut buf = vec![0u8; 256 * 1024];
    let mut n = 0u64;
    loop {
        let k = r.read(&mut buf).map_err(|_| read_err(ctx))?;
        if k == 0 {
            return Ok(n);
        }
        w.write_all(&buf[..k])?;
        n += k as u64;
        if meter.total > 0 {
            meter.done += k as u64;
            ctx.progress.set(meter.done as f32 / meter.total as f32);
        }
        ctx.check()?;
    }
}

/// Writes one entry, numbering the name if an earlier entry already took it (`A.txt`, `a.txt`).
fn write_entry(r: &mut dyn Read, target: &Path, mtime: Option<SystemTime>, ctx: &Ctx, meter: &mut Meter) -> OpResult<()> {
    if let Some(p) = target.parent() {
        fs::create_dir_all(p)?;
    }
    let mut f = (1..10_000)
        .map(|n| OpenOptions::new().write(true).create_new(true).open(numbered(target, n)))
        .find(|r| !matches!(r, Err(e) if e.kind() == io::ErrorKind::AlreadyExists))
        .unwrap_or_else(|| Err(io::Error::other("no free name")))?;
    copy(r, &mut f, ctx, meter)?;
    if let Some(t) = mtime {
        let _ = f.set_modified(t);
    }
    Ok(())
}

fn zip_err(e: zip::result::ZipError) -> OpError {
    use zip::result::ZipError;
    match e {
        ZipError::UnsupportedArchive(ZipError::PASSWORD_REQUIRED) | ZipError::InvalidPassword => bad(LOCKED),
        ZipError::UnsupportedArchive(_) | ZipError::CompressionMethodNotSupported(_) => {
            bad("This archive uses a compression method ShiftDrop can't unpack.")
        }
        ZipError::Io(e) if e.kind() != io::ErrorKind::InvalidData && e.kind() != io::ErrorKind::UnexpectedEof => OpError::Io(e),
        _ => bad(DAMAGED),
    }
}

fn unzip(input: &Path, dest: &Path, ctx: &Ctx, dirs: &mut Vec<(PathBuf, SystemTime)>) -> OpResult<()> {
    let mut za = zip::ZipArchive::new(BufReader::new(File::open(input)?)).map_err(zip_err)?;
    let mut meter = Meter::default();
    let mut plan = Vec::with_capacity(za.len());
    for i in 0..za.len() {
        let f = za.by_index_raw(i).map_err(zip_err)?;
        if f.encrypted() {
            return Err(bad(LOCKED));
        }
        let ut = f.extra_data_fields().find_map(|x| match x {
            zip::ExtraField::ExtendedTimestamp(t) => t.mod_time(),
            _ => None,
        });
        let mtime = ut.map(|s| UNIX_EPOCH + Duration::from_secs(s as u64)).or_else(|| f.last_modified().and_then(from_dos));
        meter.total = meter.total.saturating_add(f.size());
        plan.push((i, safe_path(&f.name().map_err(zip_err)?)?, f.is_dir(), mtime));
    }
    for (i, rel, is_dir, mtime) in plan {
        ctx.check()?;
        if rel.as_os_str().is_empty() {
            continue;
        }
        let target = dest.join(&rel);
        if is_dir {
            fs::create_dir_all(&target)?;
            dirs.extend(mtime.map(|t| (target, t)));
            continue;
        }
        let mut f = za.by_index(i).map_err(zip_err)?;
        write_entry(&mut f, &target, mtime, ctx, &mut meter)?;
    }
    Ok(())
}

fn untar(input: &Path, fmt: Fmt, dest: &Path, ctx: &Ctx, dirs: &mut Vec<(PathBuf, SystemTime)>) -> OpResult<()> {
    let total = fs::metadata(input)?.len();
    let mut ar = tar::Archive::new(decoder(fmt, Metered::new(BufReader::new(File::open(input)?), 0, total, ctx)));
    for entry in ar.entries().map_err(|_| read_err(ctx))? {
        ctx.check()?;
        let mut e = entry.map_err(|_| read_err(ctx))?;
        let rel = safe_path(&String::from_utf8_lossy(&e.path_bytes()))?;
        if rel.as_os_str().is_empty() {
            continue;
        }
        let mtime = e.header().mtime().ok().filter(|s| *s > 0).map(|s| UNIX_EPOCH + Duration::from_secs(s));
        let target = dest.join(&rel);
        match e.header().entry_type() {
            tar::EntryType::Directory => {
                fs::create_dir_all(&target)?;
                dirs.extend(mtime.map(|t| (target, t)));
            }
            tar::EntryType::Regular | tar::EntryType::Continuous => write_entry(&mut e, &target, mtime, ctx, &mut Meter::default())?,
            // ponytail: links and devices are skipped; copy hard-link targets if anyone misses them
            _ => {}
        }
    }
    Ok(())
}

fn un7z(input: &Path, dest: &Path, ctx: &Ctx, dirs: &mut Vec<(PathBuf, SystemTime)>) -> OpResult<()> {
    use sevenz_rust2::{ArchiveReader, Error, Password};
    let map = |e: Error| match e {
        Error::PasswordRequired | Error::MaybeBadPassword(_) => bad(LOCKED),
        Error::Io(e, _) | Error::FileOpen(e, _) if e.kind() == io::ErrorKind::NotFound => OpError::Io(e),
        Error::UnsupportedCompressionMethod(m) if m.to_ascii_lowercase().contains("aes") => bad(LOCKED),
        Error::UnsupportedCompressionMethod(_) | Error::ExternalUnsupported => {
            bad("This archive uses a compression method ShiftDrop can't unpack.")
        }
        _ => read_err(ctx),
    };
    let mut r = ArchiveReader::new(BufReader::new(File::open(input)?), Password::empty()).map_err(map)?;
    let mut meter = Meter::default();
    for f in &r.archive().files {
        safe_path(&f.name)?;
        meter.total += f.size;
    }
    let mut failure = None;
    let done = r.for_each_entries(|entry, reader| {
        let step = (|| -> OpResult<()> {
            ctx.check()?;
            let rel = safe_path(&entry.name)?;
            if rel.as_os_str().is_empty() || entry.is_anti_item {
                return Ok(());
            }
            let target = dest.join(&rel);
            let mtime = entry.has_last_modified_date.then(|| SystemTime::from(entry.last_modified_date));
            if entry.is_directory {
                fs::create_dir_all(&target)?;
                dirs.extend(mtime.map(|t| (target, t)));
                return Ok(());
            }
            write_entry(reader, &target, mtime, ctx, &mut meter)
        })();
        match step {
            Ok(()) => Ok(true),
            Err(e) => {
                failure = Some(e);
                Ok(false)
            }
        }
    });
    if let Some(e) = failure {
        return Err(e);
    }
    done.map_err(map)
}

/// What a finished helper process left behind.
pub(crate) struct Ran {
    pub ok: bool,
    pub stdout: Vec<u8>,
    pub stderr: String,
}

/// Runs a helper without a console window, killing it on cancel. With `expected_lines` set,
/// progress follows how many lines it has printed to stderr so far.
pub(crate) fn run_hidden(cmd: &mut Command, ctx: &Ctx, expected_lines: usize) -> OpResult<Ran> {
    let name = Path::new(cmd.get_program()).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut child = cmd
        .creation_flags(0x0800_0000)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| OpError::Failed(format!("Couldn't start {name}: {e}")))?;
    let (mut out, err) = (child.stdout.take(), child.stderr.take());
    let lines = Arc::new(AtomicUsize::new(0));
    let counter = lines.clone();
    let t_out = std::thread::spawn(move || {
        let mut v = vec![];
        if let Some(o) = out.as_mut() {
            let _ = o.read_to_end(&mut v);
        }
        v
    });
    let t_err = std::thread::spawn(move || {
        let mut s = String::new();
        for line in err.map(BufReader::new).into_iter().flat_map(|r| r.split(b'\n')).map_while(Result::ok) {
            counter.fetch_add(1, Ordering::Relaxed);
            s.push_str(String::from_utf8_lossy(&line).trim_end());
            s.push('\n');
        }
        s
    });
    let status = loop {
        if let Some(s) = child.try_wait()? {
            break s;
        }
        if ctx.progress.cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            let _ = (t_out.join(), t_err.join());
            return Err(OpError::Cancelled);
        }
        if expected_lines > 0 {
            ctx.progress.set(lines.load(Ordering::Relaxed) as f32 / expected_lines as f32);
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let stdout = t_out.join().unwrap_or_default();
    let stderr = t_err.join().unwrap_or_default();
    if status.success() {
        return Ok(Ran { ok: true, stdout, stderr });
    }
    if stderr.trim().is_empty() {
        return Err(OpError::Failed(format!("{name} stopped with {status}.")));
    }
    Ok(Ran { ok: false, stdout, stderr })
}

/// RAR and zstd tarballs. The archive goes in on stdin and the output folder is the working
/// directory, because tar.exe mangles non-ANSI paths given as arguments.
fn system_untar(input: &Path, dest: &Path, ctx: &Ctx) -> OpResult<()> {
    let tar = deps::system_tar().ok_or_else(|| OpError::Unsupported("Unpacking this needs Windows' tar.exe, which wasn't found.".into()))?;
    let explain = |ran: &Ran| {
        let e = ran.stderr.to_lowercase();
        if e.contains("encrypt") || e.contains("passphrase") || e.contains("password") {
            bad(LOCKED)
        } else if e.contains("unreadable filename") || e.contains("can't convert") {
            bad("Some names in this archive use characters Windows' unpacker can't handle.")
        } else {
            bad(DAMAGED)
        }
    };
    let mut head = vec![0u8; 64 * 1024];
    let n = read_up_to(File::open(input)?, &mut head)?;
    if rar_encrypted(&head[..n]) {
        return Err(bad(LOCKED));
    }
    let list = run_hidden(Command::new(&tar).args(["-t", "-f", "-"]).stdin(File::open(input)?), ctx, 0)?;
    if !list.ok {
        return Err(explain(&list));
    }
    let names = String::from_utf8_lossy(&list.stdout).into_owned();
    let names: Vec<&str> = names.lines().filter(|l| !l.is_empty()).collect();
    for n in &names {
        safe_path(n)?;
    }
    let ran = run_hidden(Command::new(&tar).args(["-x", "-v", "-f", "-"]).stdin(File::open(input)?).current_dir(dest), ctx, names.len())?;
    if !ran.ok {
        return Err(explain(&ran));
    }
    Ok(())
}

/// tar.exe only notices a password when the headers themselves are encrypted (and otherwise
/// fails with a decoding error), so the file headers near the start are checked here.
fn rar_encrypted(h: &[u8]) -> bool {
    fn vint(h: &[u8], at: &mut usize) -> Option<usize> {
        let mut v = 0usize;
        for shift in (0..70).step_by(7) {
            let b = *h.get(*at)?;
            *at += 1;
            v |= ((b & 0x7f) as usize).checked_shl(shift)?;
            if b & 0x80 == 0 {
                return Some(v);
            }
        }
        None
    }
    fn rar5(h: &[u8]) -> Option<bool> {
        let mut pos = 8;
        while pos < h.len() {
            let mut at = pos + 4;
            let size = vint(h, &mut at)?;
            let start = at;
            let kind = vint(h, &mut at)?;
            let flags = vint(h, &mut at)?;
            let extra = if flags & 1 != 0 { vint(h, &mut at)? } else { 0 };
            let data = if flags & 2 != 0 { vint(h, &mut at)? } else { 0 };
            if kind == 4 {
                return Some(true);
            }
            let end = start.checked_add(size)?;
            if kind == 2 || kind == 3 {
                let mut r = end.checked_sub(extra)?;
                while r < end {
                    let len = vint(h, &mut r)?;
                    let next = r.checked_add(len)?;
                    if vint(h, &mut r)? == 1 {
                        return Some(true);
                    }
                    r = next;
                }
            }
            pos = end.checked_add(data)?;
        }
        Some(false)
    }
    let u16_at = |i: usize| h.get(i..i + 2).map_or(0, |b| u16::from_le_bytes([b[0], b[1]]) as usize);
    if h.starts_with(b"Rar!\x1a\x07\x01\x00") {
        return rar5(h).unwrap_or(false);
    }
    let mut pos = 7;
    while pos + 7 <= h.len() {
        let (kind, flags, size) = (h[pos + 2], u16_at(pos + 3), u16_at(pos + 5));
        if (kind == 0x73 && flags & 0x80 != 0) || (kind == 0x74 && flags & 0x04 != 0) {
            return true;
        }
        let data = match h.get(pos + 7..pos + 11) {
            Some(b) if flags & 0x8000 != 0 => u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize,
            _ => 0,
        };
        if size < 7 {
            break;
        }
        pos += size + data;
    }
    false
}

/// One thing to pack: a file or folder on disk and its name inside the archive (`/`-separated).
struct Entry {
    src: PathBuf,
    name: String,
    dir: bool,
    len: u64,
}

/// Every file and folder under `roots`, each root at the top level under its own name (numbered
/// if two roots share one). Symlinks and junctions are not followed.
fn walk(roots: &[PathBuf]) -> OpResult<Vec<Entry>> {
    fn add(src: &Path, name: String, out: &mut Vec<Entry>) -> io::Result<()> {
        let meta = fs::symlink_metadata(src)?;
        if meta.file_type().is_symlink() {
            return Ok(());
        }
        if meta.is_dir() {
            let mut kids: Vec<PathBuf> = fs::read_dir(src)?.map(|e| e.map(|e| e.path())).collect::<io::Result<_>>()?;
            kids.sort();
            out.push(Entry { src: src.to_path_buf(), name: format!("{name}/"), dir: true, len: 0 });
            for k in kids {
                add(&k, format!("{name}/{}", file_name(&k)), out)?;
            }
        } else {
            out.push(Entry { src: src.to_path_buf(), name, dir: false, len: meta.len() });
        }
        Ok(())
    }
    let mut out = vec![];
    let mut taken: Vec<String> = vec![];
    for root in roots {
        let base = file_name(root);
        let number = if root.is_dir() { numbered_dir } else { numbered };
        let name = (1..)
            .map(|n| number(Path::new(&base), n).to_string_lossy().into_owned())
            .find(|c| !taken.iter().any(|t| t.eq_ignore_ascii_case(c)))
            .unwrap_or(base);
        taken.push(name.clone());
        add(root, name, &mut out)?;
    }
    Ok(out)
}

/// Already-compressed files are stored, not deflated again.
fn stored(name: &str) -> bool {
    const PACKED: &[&str] = &[
        "jpg", "jpeg", "png", "gif", "webp", "heic", "avif", "mp4", "mov", "mkv", "webm", "mp3", "m4a", "aac", "ogg",
        "opus", "flac", "zip", "7z", "rar", "gz", "tgz", "bz2", "xz", "zst", "docx", "xlsx", "pptx",
    ];
    PACKED.contains(&stem_ext(Path::new(name)).1.as_str())
}

fn pack(entries: &[Entry], to: Format, want: PathBuf, ctx: &Ctx, span: (f32, f32)) -> OpResult<PathBuf> {
    let out = Pending::new(want)?;
    let ctx = &Ctx { progress: &Span { ctx, from: span.0, to: span.1 }, prefs: ctx.prefs };
    let mut meter = Meter { done: 0, total: entries.iter().map(|e| e.len).sum::<u64>().max(1) };
    let entries = entries.iter().filter(|e| !e.src.as_os_str().eq_ignore_ascii_case(out.tmp().as_os_str()));
    let file = BufWriter::new(File::create(out.tmp())?);
    match to {
        Format::Zip => {
            let mut zw = zip::ZipWriter::new(file);
            for e in entries {
                ctx.check()?;
                let mtime = fs::metadata(&e.src).and_then(|m| m.modified()).ok();
                let method = if e.dir || stored(&e.name) { CompressionMethod::Stored } else { CompressionMethod::Deflated };
                let opts = SimpleFileOptions::default()
                    .compression_method(method)
                    .last_modified_time(mtime.and_then(to_dos).unwrap_or_default())
                    .large_file(e.len >= u32::MAX as u64);
                if e.dir {
                    zw.add_directory(e.name.as_str(), opts).map_err(zip_write_err)?;
                } else {
                    zw.start_file(e.name.as_str(), opts).map_err(zip_write_err)?;
                    copy(&mut File::open(&e.src)?, &mut zw, ctx, &mut meter)?;
                }
            }
            zw.finish().map_err(zip_write_err)?.flush()?;
        }
        Format::Tar => tar_into(file, entries, ctx, &mut meter)?.flush()?,
        _ => tar_into(flate2::write::GzEncoder::new(file, flate2::Compression::default()), entries, ctx, &mut meter)?.finish()?.flush()?,
    }
    ctx.progress.set(1.0);
    Ok(out.commit()?)
}

fn zip_write_err(e: zip::result::ZipError) -> OpError {
    match e {
        zip::result::ZipError::Io(e) => OpError::Io(e),
        e => OpError::Failed(format!("Couldn't write the ZIP: {e}")),
    }
}

fn tar_into<'a, W: Write>(w: W, entries: impl Iterator<Item = &'a Entry>, ctx: &Ctx, meter: &mut Meter) -> OpResult<W> {
    let mut tb = tar::Builder::new(w);
    for e in entries {
        ctx.check()?;
        let meta = fs::metadata(&e.src)?;
        let mut h = tar::Header::new_gnu();
        h.set_metadata(&meta);
        if e.dir {
            h.set_size(0);
            tb.append_data(&mut h, e.name.trim_end_matches('/'), io::empty())?;
        } else {
            let r = Metered::new(File::open(&e.src)?, meter.done, meter.total, ctx);
            h.set_size(meta.len());
            let added = tb.append_data(&mut h, &e.name, r.take(meta.len()));
            ctx.check()?;
            added?;
            meter.done += meta.len();
        }
    }
    Ok(tb.into_inner()?)
}

const UNIX_AS_FILETIME: u64 = 116_444_736_000_000_000;

fn to_dos(t: SystemTime) -> Option<zip::DateTime> {
    let ticks = match t.duration_since(UNIX_EPOCH) {
        Ok(d) => UNIX_AS_FILETIME + d.as_nanos() as u64 / 100,
        Err(e) => UNIX_AS_FILETIME.checked_sub(e.duration().as_nanos() as u64 / 100)?,
    };
    let ft = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let (mut utc, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    unsafe {
        FileTimeToSystemTime(&ft, &mut utc).ok()?;
        SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).ok()?;
    }
    zip::DateTime::from_date_and_time(local.wYear, local.wMonth as u8, local.wDay as u8, local.wHour as u8, local.wMinute as u8, local.wSecond as u8).ok()
}

/// DOS times are local wall-clock times.
fn from_dos(d: zip::DateTime) -> Option<SystemTime> {
    let local = SYSTEMTIME {
        wYear: d.year(),
        wMonth: d.month() as u16,
        wDay: d.day() as u16,
        wHour: d.hour() as u16,
        wMinute: d.minute() as u16,
        wSecond: d.second() as u16,
        ..Default::default()
    };
    let (mut utc, mut ft) = (SYSTEMTIME::default(), FILETIME::default());
    unsafe {
        TzSpecificLocalTimeToSystemTime(None, &local, &mut utc).ok()?;
        SystemTimeToFileTime(&utc, &mut ft).ok()?;
    }
    let ticks = ((ft.dwHighDateTime as u64) << 32) | ft.dwLowDateTime as u64;
    let since = Duration::from_nanos(ticks.abs_diff(UNIX_AS_FILETIME) * 100);
    if ticks >= UNIX_AS_FILETIME { UNIX_EPOCH.checked_add(since) } else { UNIX_EPOCH.checked_sub(since) }
}
