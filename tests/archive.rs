use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::windows::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use shiftdrop::archive;
use shiftdrop::catalog::{Format, ToolId};
use shiftdrop::ops::{Ctx, OpError, Progress, Tracker};
use shiftdrop::settings::Prefs;
use shiftdrop::tools::Params;

const UNSAFE: &str = "This archive has entries that would land outside its folder, so nothing was unpacked.";
const LOCKED: &str = "This archive is password-protected.";
const DAMAGED: &str = "This file looks damaged or isn't really an archive.";

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join("shiftdrop-tests").join(format!("archive-{name}"));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    v.sort();
    v
}

fn with_ctx<T>(f: impl FnOnce(&Ctx) -> T) -> T {
    let t = Tracker::default();
    let prefs = Prefs::default();
    f(&Ctx { progress: &t, prefs: &prefs })
}

fn extract(p: &Path) -> Result<Vec<PathBuf>, OpError> {
    with_ctx(|c| archive::tool(ToolId::Extract, &[p.to_path_buf()], &Params::Extract, c))
}

fn convert(p: &Path, to: Format) -> Result<Vec<PathBuf>, OpError> {
    with_ctx(|c| archive::convert(p, to, c))
}

fn zip_files(files: &[PathBuf]) -> Result<Vec<PathBuf>, OpError> {
    with_ctx(|c| archive::zip_files(files, c))
}

fn bad_input(r: Result<Vec<PathBuf>, OpError>) -> String {
    match r {
        Err(OpError::BadInput(m)) => m,
        other => panic!("expected BadInput, got {other:?}"),
    }
}

fn write(path: &Path, data: &[u8]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, data).unwrap();
}

fn set_mtime(path: &Path, t: SystemTime) {
    OpenOptions::new().access_mode(0x100).custom_flags(0x0200_0000).open(path).unwrap().set_modified(t).unwrap();
}

fn mtime(path: &Path) -> SystemTime {
    fs::metadata(path).unwrap().modified().unwrap()
}

fn close(a: SystemTime, b: SystemTime, slack: u64) -> bool {
    let d = a.duration_since(b).unwrap_or_else(|e| e.duration());
    d <= Duration::from_secs(slack)
}

/// Every folder (None) and file (its bytes) under `root`, by `/`-separated relative path.
fn tree(root: &Path) -> Vec<(String, Option<Vec<u8>>)> {
    fn go(dir: &Path, prefix: &str, out: &mut Vec<(String, Option<Vec<u8>>)>) {
        for e in fs::read_dir(dir).unwrap() {
            let e = e.unwrap();
            let name = format!("{prefix}{}", e.file_name().to_string_lossy());
            if e.file_type().unwrap().is_dir() {
                out.push((format!("{name}/"), None));
                go(&e.path(), &format!("{name}/"), out);
            } else {
                out.push((name, Some(fs::read(e.path()).unwrap())));
            }
        }
    }
    let mut out = vec![];
    go(root, "", &mut out);
    out.sort();
    out
}

/// A folder with unicode names, an empty file, an empty folder, deep nesting and odd names.
fn sample(root: &Path) {
    write(&root.join("日本語").join("😀 файл.txt"), "привет 😀".as_bytes());
    write(&root.join("مجلد").join("ملف.txt"), "مرحبا".as_bytes());
    write(&root.join("docs").join("report (final) [v2].txt"), &b"report ".repeat(500));
    write(&root.join("nested").join("a").join("b").join("c").join("deep.txt"), b"deep");
    write(&root.join("blank.txt"), b"");
    write(&root.join("dup.txt"), b"one");
    write(&root.join("docs").join("dup.txt"), b"two");
    write(&root.join("photo.jpg"), &[0xFF, 0xD8, 0xFF, 0xE0, 1, 2, 3]);
    fs::create_dir_all(root.join("empty folder")).unwrap();
}

fn zip_with(path: &Path, entries: &[(&str, &[u8])]) {
    let mut z = zip::ZipWriter::new(File::create(path).unwrap());
    let opts = zip::write::SimpleFileOptions::default();
    for (name, data) in entries {
        if name.ends_with('/') {
            z.add_directory(*name, opts).unwrap();
        } else {
            z.start_file(*name, opts).unwrap();
            z.write_all(data).unwrap();
        }
    }
    z.finish().unwrap();
}

fn tar_with(path: &Path, entries: &[(&str, &[u8])]) {
    let mut b = tar::Builder::new(File::create(path).unwrap());
    for (name, data) in entries {
        let mut h = tar::Header::new_gnu();
        h.as_gnu_mut().unwrap().name[..name.len()].copy_from_slice(name.as_bytes());
        h.set_size(data.len() as u64);
        h.set_mode(0o644);
        h.set_mtime(1_000_000_000);
        h.set_entry_type(tar::EntryType::Regular);
        h.set_cksum();
        b.append(&h, *data).unwrap();
    }
    b.finish().unwrap();
}

fn crc32(data: &[u8]) -> u32 {
    let mut c = flate2::Crc::new();
    c.update(data);
    c.sum()
}

/// A RAR 4 archive with stored entries, written by hand (nothing else can create RAR).
fn rar4(path: &Path, entries: &[(&str, &[u8], bool)]) {
    fn block(out: &mut Vec<u8>, head_type: u8, flags: u16, body: &[u8], data: &[u8]) {
        let mut h = vec![head_type];
        h.extend(flags.to_le_bytes());
        h.extend(((7 + body.len()) as u16).to_le_bytes());
        h.extend(body);
        out.extend(((crc32(&h) & 0xffff) as u16).to_le_bytes());
        out.extend(&h);
        out.extend(data);
    }
    let mut out = b"Rar!\x1a\x07\x00".to_vec();
    block(&mut out, 0x73, 0, &[0; 6], &[]);
    let date: u32 = ((2020 - 1980) << 9) | (6 << 5) | 15;
    let time: u32 = (10 << 11) | (30 << 5);
    for (name, data, encrypted) in entries {
        let mut body = vec![];
        body.extend((data.len() as u32).to_le_bytes());
        body.extend((data.len() as u32).to_le_bytes());
        body.push(2);
        body.extend(crc32(data).to_le_bytes());
        body.extend(((date << 16) | time).to_le_bytes());
        body.extend([20, 0x30]);
        body.extend((name.len() as u16).to_le_bytes());
        body.extend(0x20u32.to_le_bytes());
        body.extend(name.as_bytes());
        block(&mut out, 0x74, 0x8000 | if *encrypted { 0x04 } else { 0 }, &body, data);
    }
    block(&mut out, 0x7b, 0x4000, &[], &[]);
    fs::write(path, out).unwrap();
}

fn system_tar(args: &[&str], cwd: &Path) {
    let tar = shiftdrop::deps::system_tar().expect("tar.exe");
    let ok = Command::new(tar).args(args).current_dir(cwd).status().unwrap().success();
    assert!(ok, "tar {args:?}");
}

/// Cancels the job after `n` progress updates.
struct CancelAfter {
    left: AtomicI32,
    hit: AtomicBool,
}

impl CancelAfter {
    fn new(n: i32) -> Self {
        CancelAfter { left: AtomicI32::new(n), hit: AtomicBool::new(false) }
    }
}

impl Progress for CancelAfter {
    fn set(&self, _: f32) {
        if self.left.fetch_sub(1, Ordering::Relaxed) <= 1 {
            self.hit.store(true, Ordering::Relaxed);
        }
    }
    fn cancelled(&self) -> bool {
        self.hit.load(Ordering::Relaxed)
    }
}

#[test]
fn a_folder_becomes_a_zip_beside_it_that_unpacks_to_the_same_tree() {
    let d = scratch("folder");
    let folder = d.join("my.photos 2024");
    sample(&folder);
    let out = convert(&folder, Format::Zip).unwrap();
    assert_eq!(out, vec![d.join("my.photos 2024.zip")]);
    let mut za = zip::ZipArchive::new(File::open(&out[0]).unwrap()).unwrap();
    let entry_names: Vec<String> = (0..za.len()).map(|i| za.by_index(i).unwrap().name().unwrap().into_owned()).collect();
    assert!(entry_names.contains(&"my.photos 2024/empty folder/".to_string()), "{entry_names:?}");
    assert!(entry_names.contains(&"my.photos 2024/日本語/😀 файл.txt".to_string()), "{entry_names:?}");
    assert!(entry_names.iter().all(|n| n.starts_with("my.photos 2024/")));
    let back = extract(&out[0]).unwrap();
    assert_eq!(back, vec![d.join("my.photos 2024 (2)")]);
    assert_eq!(tree(&back[0].join("my.photos 2024")), tree(&folder));
}

#[test]
fn a_folder_can_also_become_a_tar_or_tar_gz() {
    let d = scratch("foldertar");
    let folder = d.join("site");
    sample(&folder);
    for (to, name) in [(Format::Tar, "site.tar"), (Format::TarGz, "site.tar.gz")] {
        let out = convert(&folder, to).unwrap();
        assert_eq!(out, vec![d.join(name)]);
        let back = extract(&out[0]).unwrap().remove(0);
        assert_eq!(tree(&back.join("site")), tree(&folder), "{name}");
    }
}

#[test]
fn zipping_one_file_or_several_names_the_zip_after_the_first() {
    let d = scratch("zipfiles");
    let a = d.join("Résumé (final).v3.pdf");
    let b = d.join("notes.txt");
    let c = d.join("pics");
    write(&a, b"pdf");
    write(&b, b"notes");
    write(&c.join("1.jpg"), b"jpg");
    assert_eq!(zip_files(std::slice::from_ref(&a)).unwrap(), vec![d.join("Résumé (final).v3.zip")]);
    assert_eq!(zip_files(std::slice::from_ref(&c)).unwrap(), vec![d.join("pics.zip")]);
    let many = zip_files(&[a.clone(), b.clone(), c.clone()]).unwrap();
    assert_eq!(many, vec![d.join("Résumé (final).v3 and 2 more.zip")]);
    let back = extract(&many[0]).unwrap().remove(0);
    assert_eq!(names(&back), ["Résumé (final).v3.pdf", "notes.txt", "pics"]);
    assert_eq!(zip_files(std::slice::from_ref(&a)).unwrap(), vec![d.join("Résumé (final).v3 (2).zip")], "never overwrites");
}

#[test]
fn zipping_files_that_share_a_name_keeps_both() {
    let d = scratch("samename");
    let x = d.join("one").join("report.txt");
    let y = d.join("two").join("REPORT.txt");
    write(&x, b"first");
    write(&y, b"second");
    let out = zip_files(&[x.clone(), y.clone()]).unwrap();
    assert_eq!(out, vec![d.join("one").join("report and 1 more.zip")]);
    let back = extract(&out[0]).unwrap().remove(0);
    assert_eq!(tree(&back), [("REPORT (2).txt".to_string(), Some(b"second".to_vec())), ("report.txt".to_string(), Some(b"first".to_vec()))]);
}

#[test]
fn timestamps_survive_zip_and_tar_round_trips() {
    let d = scratch("times");
    let folder = d.join("dated");
    write(&folder.join("sub").join("old.txt"), b"old");
    let t = UNIX_EPOCH + Duration::from_secs(981_173_106);
    set_mtime(&folder.join("sub").join("old.txt"), t);
    set_mtime(&folder.join("sub"), t);
    for to in [Format::Zip, Format::Tar, Format::TarGz] {
        let out = convert(&folder, to).unwrap().remove(0);
        let back = extract(&out).unwrap().remove(0).join("dated");
        assert!(close(mtime(&back.join("sub").join("old.txt")), t, 2), "{to:?} file");
        assert!(close(mtime(&back.join("sub")), t, 2), "{to:?} folder");
    }
}

#[test]
fn old_zips_with_cp437_names_extract_with_the_right_characters() {
    let d = scratch("cp437");
    let p = d.join("old.zip");
    zip_with(&p, &[("cafXX.txt", b"coffee")]);
    let mut bytes = fs::read(&p).unwrap();
    let mut n = 0;
    for i in 0..bytes.len() - 5 {
        if &bytes[i..i + 5] == b"cafXX" {
            bytes[i + 3] = 0x82;
            bytes[i + 4] = 0x94;
            n += 1;
        }
    }
    assert_eq!(n, 2);
    fs::write(&p, bytes).unwrap();
    let back = extract(&p).unwrap().remove(0);
    assert_eq!(names(&back), ["caféö.txt"]);
}

#[test]
fn zip_slip_entries_are_refused_and_nothing_is_left() {
    let d = scratch("zipslip");
    let evil = [
        "../evil.txt",
        "ok/../../evil.txt",
        "..\\evil.txt",
        "/abs.txt",
        "\\abs.txt",
        "C:/Windows/evil.txt",
        "C:evil.txt",
        "docs/CON",
        "nul.txt",
        "COM1.log",
        "lpt9",
        "file.txt:hidden",
        ".. /x.txt",
    ];
    for (i, name) in evil.iter().enumerate() {
        let p = d.join(format!("evil {i}.zip"));
        zip_with(&p, &[("fine.txt", b"fine"), ("folder/", b""), (name, b"gotcha")]);
        assert_eq!(bad_input(extract(&p)), UNSAFE, "{name}");
        assert_eq!(bad_input(convert(&p, Format::Tar)), UNSAFE, "{name}");
    }
    let left: Vec<String> = names(&d).into_iter().filter(|n| !n.ends_with(".zip")).collect();
    assert!(left.is_empty(), "{left:?}");
    assert!(!d.parent().unwrap().join("evil.txt").exists());
}

#[test]
fn tar_and_7z_slip_entries_are_refused_too() {
    let d = scratch("tarslip");
    let t = d.join("evil.tar");
    tar_with(&t, &[("good.txt", b"good"), ("../evil.txt", b"bad")]);
    assert_eq!(bad_input(extract(&t)), UNSAFE);
    let s = d.join("evil.7z");
    let mut w = sevenz_rust2::ArchiveWriter::create(&s).unwrap();
    w.push_archive_entry(sevenz_rust2::ArchiveEntry::new_file("good.txt"), Some(&b"good"[..])).unwrap();
    w.push_archive_entry(sevenz_rust2::ArchiveEntry::new_file("../../evil.txt"), Some(&b"bad"[..])).unwrap();
    w.finish().unwrap();
    assert_eq!(bad_input(extract(&s)), UNSAFE);
    assert_eq!(names(&d), ["evil.7z", "evil.tar"]);
}

#[test]
fn password_protected_zip_and_7z_are_refused() {
    let d = scratch("locked");
    let z = d.join("locked.zip");
    zip_with(&z, &[("secret.txt", b"secret stuff")]);
    let mut bytes = fs::read(&z).unwrap();
    for sig in [b"PK\x03\x04", b"PK\x01\x02"] {
        let at = bytes.windows(4).position(|w| w == sig).unwrap();
        bytes[at + if sig[2] == 3 { 6 } else { 8 }] |= 1;
    }
    fs::write(&z, bytes).unwrap();
    assert_eq!(bad_input(extract(&z)), LOCKED);
    let src = d.join("src");
    write(&src.join("a.txt"), b"hello");
    let s = d.join("locked.7z");
    sevenz_rust2::compress_to_path_encrypted(&src, &s, sevenz_rust2::Password::from("pw")).unwrap();
    assert_eq!(bad_input(extract(&s)), LOCKED);
    assert_eq!(bad_input(convert(&s, Format::Zip)), LOCKED);
    assert_eq!(names(&d), ["locked.7z", "locked.zip", "src"]);
}

#[test]
fn damaged_and_fake_archives_are_refused_without_leaving_files() {
    let d = scratch("damaged");
    let src = d.join("src");
    sample(&src);
    let good_zip = convert(&src, Format::Zip).unwrap().remove(0);
    let good_tgz = convert(&src, Format::TarGz).unwrap().remove(0);
    let zip_bytes = fs::read(&good_zip).unwrap();
    let tgz_bytes = fs::read(&good_tgz).unwrap();
    let garbage: Vec<u8> = (0..4096u32).map(|i| (i * 131 % 251) as u8).collect();
    let mut fake_gz = vec![0x1f, 0x8b];
    fake_gz.extend(&garbage);
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("empty.zip", vec![]),
        ("garbage.zip", garbage.clone()),
        ("garbage.7z", garbage.clone()),
        ("garbage.rar", garbage.clone()),
        ("garbage.tar", garbage.clone()),
        ("fake.tar.gz", fake_gz),
        ("half.zip", zip_bytes[..zip_bytes.len() / 2].to_vec()),
        ("half.tar.gz", tgz_bytes[..tgz_bytes.len() / 2].to_vec()),
        ("half.7z", b"7z\xbc\xaf\x27\x1c\x00\x04".to_vec()),
    ];
    for (name, data) in &cases {
        let p = d.join(name);
        fs::write(&p, data).unwrap();
        assert_eq!(bad_input(extract(&p)), DAMAGED, "{name}");
        let to = if name.ends_with(".zip") { Format::Tar } else { Format::Zip };
        assert_eq!(bad_input(convert(&p, to)), DAMAGED, "{name}");
    }
    let mut left = names(&d);
    left.retain(|n| !cases.iter().any(|c| c.0 == n) && !["src", "src.zip", "src.tar.gz"].contains(&n.as_str()));
    assert!(left.is_empty(), "left behind: {left:?}");
}

#[test]
fn an_archive_with_the_wrong_extension_still_extracts() {
    let d = scratch("wrongext");
    let p = d.join("photos.rar");
    zip_with(&p, &[("a.jpg", b"jpg"), ("b/c.jpg", b"jpg2")]);
    let out = extract(&p).unwrap();
    assert_eq!(out, vec![d.join("photos")]);
    assert_eq!(tree(&out[0]), [("a.jpg".into(), Some(b"jpg".to_vec())), ("b/".into(), None), ("b/c.jpg".into(), Some(b"jpg2".to_vec()))]);
}

#[test]
fn a_plain_gz_file_unpacks_to_the_file_inside() {
    let d = scratch("plaingz");
    let p = d.join("data.csv.gz");
    let mut gz = flate2::write::GzEncoder::new(File::create(&p).unwrap(), flate2::Compression::default());
    gz.write_all(b"a,b\n1,2\n").unwrap();
    gz.finish().unwrap();
    assert_eq!(extract(&p).unwrap(), vec![d.join("data.csv")]);
    assert_eq!(fs::read(d.join("data.csv")).unwrap(), b"a,b\n1,2\n");
    assert_eq!(extract(&p).unwrap(), vec![d.join("data (2).csv")]);
    let zipped = convert(&p, Format::Zip).unwrap().remove(0);
    assert_eq!(zipped, d.join("data.csv.zip"));
    assert_eq!(tree(&extract(&zipped).unwrap()[0]), [("data.csv".to_string(), Some(b"a,b\n1,2\n".to_vec()))]);
}

#[test]
fn bzip2_xz_and_zstd_tarballs_extract() {
    let Some(_) = shiftdrop::deps::system_tar() else { return };
    let d = scratch("tarballs");
    let src = d.join("src");
    write(&src.join("pkg").join("readme.txt"), &b"read me ".repeat(300));
    write(&src.join("pkg").join("bin").join("tool.exe"), &[0u8, 1, 2, 3, 255]);
    for (flag, name) in [("-j", "pkg.tar.bz2"), ("-J", "pkg.tar.xz"), ("--zstd", "pkg.tar.zst")] {
        system_tar(&["-c", flag, "-f", &format!("../{name}"), "pkg"], &src);
        let out = extract(&d.join(name)).unwrap().remove(0);
        assert_eq!(tree(&out.join("pkg")), tree(&src.join("pkg")), "{name}");
    }
}

#[test]
fn a_rar_archive_extracts_with_windows_tar() {
    if shiftdrop::deps::system_tar().is_none() {
        return;
    }
    let d = scratch("rar");
    let p = d.join("old backup.rar");
    rar4(&p, &[("readme.txt", b"hello from rar", false), ("docs\\notes.txt", b"nested", false)]);
    let out = extract(&p).unwrap();
    assert_eq!(out, vec![d.join("old backup")]);
    assert_eq!(fs::read(out[0].join("readme.txt")).unwrap(), b"hello from rar");
    assert_eq!(fs::read(out[0].join("docs").join("notes.txt")).unwrap(), b"nested");
    let local = fs::metadata(out[0].join("readme.txt")).unwrap().modified().unwrap();
    let year = local.duration_since(UNIX_EPOCH).unwrap().as_secs() / 31_557_600 + 1970;
    assert_eq!(year, 2020, "timestamp kept");
    let zipped = convert(&p, Format::Zip).unwrap().remove(0);
    assert_eq!(zipped, d.join("old backup.zip"));
}

#[test]
fn a_rar_that_is_password_protected_or_escapes_is_refused() {
    if shiftdrop::deps::system_tar().is_none() {
        return;
    }
    let d = scratch("rarbad");
    let locked = d.join("locked.rar");
    rar4(&locked, &[("fine.txt", b"fine", false), ("secret.txt", b"xxxxxxxxxxxxxxxx", true)]);
    assert_eq!(bad_input(extract(&locked)), LOCKED);
    let mut hidden_names = fs::read(&locked).unwrap();
    hidden_names[10] |= 0x80;
    let hidden = d.join("hidden names.rar");
    fs::write(&hidden, hidden_names).unwrap();
    assert_eq!(bad_input(extract(&hidden)), LOCKED);
    let rar5 = d.join("new format.rar");
    fs::write(&rar5, rar5_encrypted()).unwrap();
    assert_eq!(bad_input(extract(&rar5)), LOCKED);
    let evil = d.join("evil.rar");
    rar4(&evil, &[("fine.txt", b"fine", false), ("..\\..\\evil.txt", b"bad", false)]);
    assert_eq!(bad_input(extract(&evil)), UNSAFE);
    assert_eq!(names(&d), ["evil.rar", "hidden names.rar", "locked.rar", "new format.rar"]);
}

fn vint(mut v: u64) -> Vec<u8> {
    let mut out = vec![];
    loop {
        let b = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            out.push(b);
            return out;
        }
        out.push(b | 0x80);
    }
}

/// The start of a RAR 5 archive whose one file carries an encryption record.
fn rar5_encrypted() -> Vec<u8> {
    let block = |kind: u64, fields: &[u8], extra: &[u8]| {
        let mut h = vint(kind);
        h.extend(vint(if extra.is_empty() { 0 } else { 1 }));
        if !extra.is_empty() {
            h.extend(vint(extra.len() as u64));
        }
        h.extend(fields);
        h.extend(extra);
        let mut out = vec![0; 4];
        out.extend(vint(h.len() as u64));
        out.extend(h);
        out
    };
    let mut fields = vec![];
    for v in [0, 5, 0x20, 0, 0, 8] {
        fields.extend(vint(v));
    }
    fields.extend(b"data.txt");
    let mut record = vint(1);
    record.extend([0, 0, 15]);
    let mut extra = vint(record.len() as u64);
    extra.extend(record);
    let mut out = b"Rar!\x1a\x07\x01\x00".to_vec();
    out.extend(block(1, &vint(0), &[]));
    out.extend(block(2, &fields, &extra));
    out.extend([0u8; 64]);
    out
}

#[test]
fn repacking_converts_between_zip_tar_tar_gz_and_7z() {
    let d = scratch("repack");
    let src = d.join("project");
    sample(&src);
    let zip = convert(&src, Format::Zip).unwrap().remove(0);
    let want = tree(&src);
    let tar = convert(&zip, Format::Tar).unwrap().remove(0);
    assert_eq!(tar, d.join("project.tar"));
    let tgz = convert(&tar, Format::TarGz).unwrap().remove(0);
    assert_eq!(tgz, d.join("project.tar.gz"));
    let rezip = convert(&tgz, Format::Zip).unwrap().remove(0);
    assert_eq!(rezip, d.join("project (2).zip"));
    for p in [&tar, &tgz, &rezip] {
        assert_eq!(tree(&extract(p).unwrap()[0].join("project")), want, "{p:?}");
    }
    let seven = d.join("unicode 七.7z");
    sevenz_rust2::compress_to_path(&src, &seven).unwrap();
    let from7 = convert(&seven, Format::Zip).unwrap().remove(0);
    assert_eq!(from7, d.join("unicode 七.zip"));
    assert_eq!(tree(&extract(&from7).unwrap()[0]), want);
    assert_eq!(bad_input(convert(&zip, Format::Zip)), "This is already a ZIP file.");
    assert!(names(&d).iter().all(|n| !n.starts_with('~')), "{:?}", names(&d));
}

#[test]
fn thousands_of_small_files_round_trip() {
    let d = scratch("thousands");
    let src = d.join("many");
    for i in 0..2000 {
        write(&src.join(format!("dir {:02}", i % 20)).join(format!("file {i:04} ✓.txt")), format!("{i}").as_bytes());
    }
    let zip = zip_files(std::slice::from_ref(&src)).unwrap().remove(0);
    let back = extract(&zip).unwrap().remove(0);
    let files = tree(&back.join("many"));
    assert_eq!(files.iter().filter(|(_, c)| c.is_some()).count(), 2000);
    assert_eq!(files, tree(&src));
    let tgz = convert(&zip, Format::TarGz).unwrap().remove(0);
    assert_eq!(tree(&extract(&tgz).unwrap()[0].join("many")), tree(&src));
}

#[test]
fn a_large_file_round_trips_and_progress_reaches_the_end() {
    let d = scratch("large");
    let big = d.join("video.bin");
    let mut data = Vec::with_capacity(24 << 20);
    let mut s: u32 = 12345;
    while data.len() < 24 << 20 {
        s ^= s << 13;
        s ^= s >> 17;
        s ^= s << 5;
        data.extend(if s.is_multiple_of(4) { s.to_le_bytes() } else { [b'a'; 4] });
    }
    write(&big, &data);
    let t = Tracker::default();
    let prefs = Prefs::default();
    let zip = archive::zip_files(std::slice::from_ref(&big), &Ctx { progress: &t, prefs: &prefs }).unwrap().remove(0);
    assert_eq!(t.fraction(), 1.0);
    let back = extract(&zip).unwrap().remove(0);
    let mut got = vec![];
    File::open(back.join("video.bin")).unwrap().read_to_end(&mut got).unwrap();
    assert!(got == data, "same bytes back");
}

#[test]
fn cancelling_leaves_no_half_extracted_folder_or_partial_zip() {
    let d = scratch("cancel");
    let src = d.join("lots");
    for i in 0..60 {
        write(&src.join(format!("f{i}.txt")), &vec![b'x'; 300_000]);
    }
    let zip = zip_files(std::slice::from_ref(&src)).unwrap().remove(0);
    let before = names(&d);
    let prefs = Prefs::default();
    let c = CancelAfter::new(20);
    let r = archive::tool(ToolId::Extract, std::slice::from_ref(&zip), &Params::Extract, &Ctx { progress: &c, prefs: &prefs });
    assert!(matches!(r, Err(OpError::Cancelled)), "{r:?}");
    let c = CancelAfter::new(20);
    let r = archive::zip_files(std::slice::from_ref(&src), &Ctx { progress: &c, prefs: &prefs });
    assert!(matches!(r, Err(OpError::Cancelled)), "{r:?}");
    let c = CancelAfter::new(20);
    let r = archive::convert(&zip, Format::TarGz, &Ctx { progress: &c, prefs: &prefs });
    assert!(matches!(r, Err(OpError::Cancelled)), "{r:?}");
    assert_eq!(names(&d), before);
}

#[test]
fn entries_that_collide_on_windows_are_all_kept() {
    let d = scratch("collide");
    let z = d.join("case.zip");
    zip_with(&z, &[("Readme.txt", b"upper"), ("readme.txt", b"lower"), ("what?.txt", b"q"), ("a<b>|c.txt", b"x")]);
    let back = extract(&z).unwrap().remove(0);
    assert_eq!(names(&back), ["Readme.txt", "a_b__c.txt", "readme (2).txt", "what_.txt"]);
    let t = d.join("twice.tar");
    tar_with(&t, &[("same.txt", b"first"), ("same.txt", b"second"), ("trailing dot.", b"dot")]);
    let back = extract(&t).unwrap().remove(0);
    assert_eq!(tree(&back), [
        ("same (2).txt".to_string(), Some(b"second".to_vec())),
        ("same.txt".to_string(), Some(b"first".to_vec())),
        ("trailing dot".to_string(), Some(b"dot".to_vec())),
    ]);
}

#[test]
fn an_empty_archive_is_reported_and_extracting_twice_numbers_the_folder() {
    let d = scratch("empty");
    let e = d.join("nothing.zip");
    zip_with(&e, &[]);
    assert_eq!(bad_input(extract(&e)), "This archive is empty.");
    let z = d.join("x.zip");
    zip_with(&z, &[("only/", b""), ("blank.txt", b"")]);
    assert_eq!(extract(&z).unwrap(), vec![d.join("x")]);
    assert_eq!(extract(&z).unwrap(), vec![d.join("x (2)")]);
    assert_eq!(tree(&d.join("x (2)")), [("blank.txt".into(), Some(vec![])), ("only/".into(), None)]);
}

#[test]
fn a_folder_flagged_read_only_like_downloads_still_gets_the_output_beside_the_archive() {
    let d = scratch("readonlyflag");
    let downloads = d.join("Downloads");
    let z = downloads.join("photos.zip");
    write(&z, b"");
    zip_with(&z, &[("a.jpg", b"jpg")]);
    let flag = |on: bool| {
        let mut p = fs::metadata(&downloads).unwrap().permissions();
        p.set_readonly(on);
        fs::set_permissions(&downloads, p).unwrap();
    };
    flag(true);
    let out = extract(&z);
    let zipped = zip_files(&[downloads.join("photos").join("a.jpg")]);
    flag(false);
    assert_eq!(out.unwrap(), vec![downloads.join("photos")]);
    assert_eq!(zipped.unwrap(), vec![downloads.join("photos").join("a.zip")]);
}

#[test]
fn tools_other_than_extract_are_unsupported_for_archives() {
    let d = scratch("unsupported");
    let z = d.join("a.zip");
    zip_with(&z, &[("a.txt", b"a")]);
    assert!(matches!(with_ctx(|c| archive::tool(ToolId::Compress, std::slice::from_ref(&z), &Params::Extract, c)), Err(OpError::Unsupported(_))));
    assert!(matches!(convert(&z, Format::Mp4), Err(OpError::Unsupported(_))));
}
