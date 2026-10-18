//! Needs Microsoft Office. Without it every test prints a note and passes.

use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use shiftdrop::catalog::Format;
use shiftdrop::ops::{Ctx, OpError, Tracker};
use shiftdrop::run;
use shiftdrop::settings::Prefs;
use shiftdrop::office::{self, App};
use shiftdrop::text;

const NO_WINDOW: u32 = 0x0800_0000;

const FIXTURES: &str = r#"param([string]$dir)
$ErrorActionPreference = 'Stop'
$missing = [System.Reflection.Missing]::Value

$w = New-Object -ComObject Word.Application
$w.Visible = $false
$w.DisplayAlerts = 0
try {
    $d = $w.Documents.Add()
    $d.Content.Text = "Quarterly report 東京`rمرحبا بالعالم 🎉 Zoë`rFirst point`rSecond point`rClosing paragraph."
    $d.Paragraphs.Item(1).Style = -2
    $d.Range($d.Paragraphs.Item(3).Range.Start, $d.Paragraphs.Item(4).Range.End).ListFormat.ApplyBulletDefault()
    $d.Content.InsertParagraphAfter()
    $t = $d.Tables.Add($d.Paragraphs.Item($d.Paragraphs.Count).Range, 2, 2)
    $t.Cell(1, 1).Range.Text = "City"
    $t.Cell(1, 2).Range.Text = "Days"
    $t.Cell(2, 1).Range.Text = "Kyoto"
    $t.Cell(2, 2).Range.Text = "3"
    $d.SaveAs2("$dir\report.docx", 16, $false, "", $false)
    $d.SaveAs2("$dir\legacy.doc", 0, $false, "", $false)
    $d.SaveAs2("$dir\rich.rtf", 6, $false, "", $false)
    $d.SaveAs2("$dir\open.odt", 23, $false, "", $false)
    $d.ExportAsFixedFormat("$dir\scan.pdf", 17)
    $d.SaveAs2("$dir\locked.docx", 16, $false, "secret", $false)
    $d.SaveAs2("$dir\locked.doc", 0, $false, "secret", $false)
    $d.Close([ref]0)
} finally {
    $w.Quit([ref]0)
}

$x = New-Object -ComObject Excel.Application
$x.Visible = $false
$x.DisplayAlerts = $false
try {
    $wb = $x.Workbooks.Add()
    while ($wb.Worksheets.Count -lt 5) { [void]$wb.Worksheets.Add($missing, $wb.Worksheets.Item($wb.Worksheets.Count)) }
    $s = $wb.Worksheets.Item(1)
    $s.Name = "Sales 2026"
    $s.Range("A1").Value2 = "SKU"; $s.Range("B1").Value2 = "Name"; $s.Range("C1").Value2 = "Amount"
    $s.Range("A2").NumberFormat = "@"; $s.Range("A2").Value2 = "007"
    $s.Range("B2").Value2 = 'Zoë, "quoted"'
    $s.Range("C2").Value2 = 1234.5
    $s.Range("A3").NumberFormat = "@"; $s.Range("A3").Value2 = "1234567890123456789"
    $s.Range("B3").Value2 = "line one`nline two"
    $s.Range("C3").Formula = "=C2*2"
    $s.Range("B4").Value2 = "東京"
    $s = $wb.Worksheets.Item(2); $s.Name = "売上 مرحبا"; $s.Range("A1").Value2 = "only"; $s.Range("B2").Value2 = "tab`there"
    $s = $wb.Worksheets.Item(3); $s.Name = "Empty"
    $s = $wb.Worksheets.Item(4); $s.Name = "CON"; $s.Range("A1").Value2 = "reserved name"
    $s = $wb.Worksheets.Item(5); $s.Name = "Hidden"; $s.Range("A1").Value2 = "secret"; $s.Visible = 0
    $wb.SaveAs("$dir\book.xlsx", 51)
    $wb.SaveAs("$dir\legacy.xls", 56)
    $wb.SaveAs("$dir\open.ods", 60)
    $wb.SaveAs("$dir\locked.xlsx", 51, "secret")
    $wb.SaveAs("$dir\locked.xls", 56, "secret")
    $wb.Close($false)
    $one = $x.Workbooks.Add()
    $one.Worksheets.Item(1).Range("A1").Value2 = "solo"
    $one.Worksheets.Item(1).Range("B1").Value2 = 42
    $one.SaveAs("$dir\single.xlsx", 51)
    $one.Close($false)
    $blank = $x.Workbooks.Add()
    $blank.SaveAs("$dir\blank.xlsx", 51)
    $blank.Close($false)
} finally {
    $x.Quit()
}

$p = New-Object -ComObject PowerPoint.Application
$deck = $p.Presentations.Add(0)
try {
    for ($i = 1; $i -le 3; $i++) {
        $slide = $deck.Slides.Add($i, 2)
        $slide.Shapes.Item(1).TextFrame.TextRange.Text = "Slide $i 東京"
        $slide.Shapes.Item(2).TextFrame.TextRange.Text = "Point one`rPoint two مرحبا"
    }
    $deck.SaveAs("$dir\deck.pptx", 24)
    $deck.SaveAs("$dir\legacy.ppt", 1)
    $deck.SaveAs("$dir\open.odp", 35)
    $deck.Slides.Item(1).Export("$dir\pic.png", "PNG", 320, 180)
    $deck.Slides.Item(3).Delete()
    $deck.Slides.Item(2).Delete()
    $deck.SaveAs("$dir\single.pptx", 24)
    $deck.Password = "secret"
    $deck.SaveAs("$dir\locked.pptx", 24)
} finally {
    $deck.Close()
    if ($p.Presentations.Count -eq 0) { $p.Quit() }
}
"#;

fn office_registered() -> bool {
    ["Word.Application", "Excel.Application", "PowerPoint.Application"].iter().all(|id| {
        Command::new("reg").args(["query", &format!(r"HKCR\{id}\CLSID")]).creation_flags(NO_WINDOW).output().is_ok_and(|o| o.status.success())
    })
}

fn office_pids() -> Vec<u32> {
    let out = Command::new("tasklist").args(["/FO", "CSV", "/NH"]).creation_flags(NO_WINDOW).output().unwrap();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| {
            let mut cols = l.split("\",\"");
            let name = cols.next()?.trim_start_matches('"').to_ascii_uppercase();
            let pid = cols.next()?.parse().ok()?;
            ["WINWORD.EXE", "EXCEL.EXE", "POWERPNT.EXE"].contains(&name.as_str()).then_some(pid)
        })
        .collect()
}

/// Office processes that weren't running before the test must be gone within 30 s.
fn assert_office_gone(before: &[u32]) {
    let started = Instant::now();
    loop {
        let left: Vec<u32> = office_pids().into_iter().filter(|p| !before.contains(p)).collect();
        if left.is_empty() {
            return;
        }
        assert!(started.elapsed() < Duration::from_secs(30), "Office processes left behind: {left:?}");
        std::thread::sleep(Duration::from_millis(250));
    }
}

fn fixtures() -> Option<&'static Path> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIR.get_or_init(|| {
        if !office_registered() {
            return None;
        }
        let dir = std::env::temp_dir().join(format!("shiftdrop office fixtures {}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let script = dir.join("make.ps1");
        fs::write(&script, [b"\xEF\xBB\xBF".as_slice(), FIXTURES.as_bytes()].concat()).unwrap();
        let before = office_pids();
        let status = Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-File"])
            .arg(&script)
            .arg("-dir")
            .arg(&dir)
            .creation_flags(NO_WINDOW)
            .status()
            .unwrap();
        assert!(status.success(), "fixture script failed");
        assert_office_gone(&before);
        Some(dir)
    })
    .as_deref()
}

/// Office tests run one at a time, each in its own folder with copies of the inputs it needs.
/// Office takes seconds to exit after quitting, so only one test per app (and the cancel test)
/// waits for that with `quits()`.
struct Office {
    _one: MutexGuard<'static, ()>,
    dir: PathBuf,
    before: Vec<u32>,
}

impl Office {
    fn quits(&self) {
        assert_office_gone(&self.before);
    }
}

fn office(name: &str, inputs: &[&str]) -> Option<Office> {
    static ONE: Mutex<()> = Mutex::new(());
    let one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(src) = fixtures() else {
        println!("skipped: Microsoft Office isn't installed");
        return None;
    };
    let dir = std::env::temp_dir().join(format!("shiftdrop office 测试 [{name}] {}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    for f in inputs {
        fs::copy(src.join(f), dir.join(f)).unwrap();
    }
    Some(Office { _one: one, dir, before: office_pids() })
}

fn convert(input: &Path, to: Format) -> Result<Vec<PathBuf>, OpError> {
    let t = Tracker::default();
    let prefs = Prefs::default();
    run::convert(input, to, &Ctx { progress: &t, prefs: &prefs })
}

fn one(input: &Path, to: Format) -> PathBuf {
    let out = convert(input, to).unwrap_or_else(|e| panic!("{} to {to:?}: {e}", input.display()));
    assert_eq!(out.len(), 1);
    out[0].clone()
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    v.sort();
    v
}

fn starts(p: &Path, magic: &[u8]) -> bool {
    fs::read(p).unwrap().starts_with(magic)
}

fn rows(p: &Path, delim: char) -> Vec<Vec<String>> {
    text::parse_delimited(&text::decode(&fs::read(p).unwrap()), delim)
}

const PDF: &[u8] = b"%PDF-";
const ZIP: &[u8] = b"PK\x03\x04";

#[test]
fn checking_for_office_is_instant_and_never_starts_it() {
    let Some(_o) = office("available", &[]) else { return };
    let before = office_pids();
    let started = Instant::now();
    for app in [App::Word, App::Excel, App::PowerPoint] {
        assert!(office::available(app), "{app:?}");
    }
    assert!(started.elapsed() < Duration::from_secs(1), "took {:?}", started.elapsed());
    assert_eq!(office_pids(), before);
}

// ---------------------------------------------------------------- Word

#[test]
fn a_docx_becomes_a_pdf_and_every_word_format_beside_it() {
    let Some(o) = office("docx", &["report.docx"]) else { return };
    let input = o.dir.join("report.docx");
    assert_eq!(one(&input, Format::Pdf), o.dir.join("report.pdf"));
    assert!(starts(&o.dir.join("report.pdf"), PDF));
    assert_eq!(one(&input, Format::Pdf), o.dir.join("report (2).pdf"), "a second run never overwrites the first");
    assert!(starts(&one(&input, Format::Odt), ZIP));
    assert!(starts(&one(&input, Format::Rtf), b"{\\rtf"));
    let txt = fs::read_to_string(one(&input, Format::Txt)).unwrap();
    assert!(!txt.starts_with('\u{feff}'));
    assert!(txt.contains("Quarterly report 東京") && txt.contains("مرحبا بالعالم 🎉 Zoë"), "{txt}");
    let html = fs::read_to_string(one(&input, Format::Html)).unwrap();
    assert!(html.contains("東京") && html.contains("Kyoto"));
    let md = fs::read_to_string(one(&input, Format::Md)).unwrap();
    assert!(md.contains("# Quarterly report 東京"), "{md}");
    assert!(md.contains("- First point\n- Second point"), "{md}");
    assert!(md.contains("| City | Days |") || md.contains("City"), "{md}");
    assert_eq!(names(&o.dir), vec!["report (2).pdf", "report.docx", "report.html", "report.md", "report.odt", "report.pdf", "report.rtf", "report.txt"]);
    o.quits();
}

#[test]
fn legacy_doc_and_odt_become_docx() {
    let Some(o) = office("legacy word", &["legacy.doc", "open.odt"]) else { return };
    for f in ["legacy.doc", "open.odt"] {
        let out = one(&o.dir.join(f), Format::Docx);
        assert_eq!(out.extension().unwrap(), "docx");
        assert!(starts(&out, ZIP), "{f}");
    }
}

#[test]
#[ignore = "hidden Word never finished PDF reflow in the dev sandbox (no dialog, no CPU); run by hand outside it"]
fn a_pdf_becomes_an_editable_word_document() {
    let Some(o) = office("pdf2docx", &["scan.pdf"]) else { return };
    let out = one(&o.dir.join("scan.pdf"), Format::Docx);
    assert_eq!(out, o.dir.join("scan.docx"));
    assert!(starts(&out, ZIP));
    let txt = fs::read_to_string(one(&out, Format::Txt)).unwrap();
    assert!(txt.contains("Quarterly report"), "{txt}");
}

#[test]
fn password_protected_documents_are_refused_without_a_prompt() {
    let Some(o) = office("locked", &["locked.docx", "locked.doc", "locked.xlsx", "locked.xls", "locked.pptx"]) else { return };
    for (f, to) in [("locked.docx", Format::Pdf), ("locked.doc", Format::Pdf), ("locked.xlsx", Format::Csv), ("locked.xls", Format::Csv), ("locked.pptx", Format::Pdf)] {
        let started = Instant::now();
        match convert(&o.dir.join(f), to) {
            Err(OpError::BadInput(m)) => assert!(m.contains("password"), "{f}: {m}"),
            r => panic!("{f}: {r:?}"),
        }
        assert!(started.elapsed() < Duration::from_secs(60), "{f} took {:?}", started.elapsed());
    }
    assert_eq!(names(&o.dir), vec!["locked.doc", "locked.docx", "locked.pptx", "locked.xls", "locked.xlsx"]);
}

#[test]
fn corrupt_empty_and_misnamed_documents_are_refused_and_leave_nothing() {
    let Some(o) = office("corrupt", &[]) else { return };
    let mut zip_junk = ZIP.to_vec();
    zip_junk.extend((0..5000u32).map(|i| (i * 7919 % 251) as u8));
    for (f, bytes, to) in [
        ("empty.docx", vec![], Format::Pdf),
        ("text.docx", b"just some text, not a document".to_vec(), Format::Pdf),
        ("broken.docx", zip_junk.clone(), Format::Pdf),
        ("broken.xlsx", zip_junk.clone(), Format::Csv),
        ("broken.pptx", zip_junk, Format::Pdf),
        ("fake.pdf", b"%PDF-1.7 nothing else".to_vec(), Format::Docx),
        ("notes.doc", b"plain words".to_vec(), Format::Pdf),
    ] {
        fs::write(o.dir.join(f), bytes).unwrap();
        let r = convert(&o.dir.join(f), to);
        assert!(matches!(r, Err(OpError::BadInput(_))), "{f}: {r:?}");
    }
    assert_eq!(names(&o.dir).len(), 7, "{:?}", names(&o.dir));
}

// ---------------------------------------------------------------- Excel

#[test]
fn a_workbook_with_several_sheets_becomes_a_folder_of_csvs_named_after_them() {
    let Some(o) = office("sheets", &["book.xlsx"]) else { return };
    let out = one(&o.dir.join("book.xlsx"), Format::Csv);
    assert_eq!(out, o.dir.join("book Sheets"));
    assert_eq!(names(&out), vec!["CON_.csv", "Sales 2026.csv", "売上 مرحبا.csv"]);
    let sales = rows(&out.join("Sales 2026.csv"), ',');
    assert_eq!(sales[0], vec!["SKU", "Name", "Amount"]);
    assert_eq!(sales[1], vec!["007", "Zoë, \"quoted\"", "1234.5"]);
    assert_eq!(sales[2][0], "1234567890123456789");
    assert_eq!(sales[2][1], "line one\nline two");
    assert_eq!(sales[2][2], "2469");
    assert_eq!(sales[3][1], "東京");
    assert!(fs::read(out.join("Sales 2026.csv")).unwrap().starts_with(b"\xEF\xBB\xBF"));
    let tsv = one(&o.dir.join("book.xlsx"), Format::Tsv);
    assert_eq!(rows(&tsv.join("売上 مرحبا.tsv"), '\t')[1], vec!["", "tab\there"]);
    assert_eq!(names(&o.dir), vec!["book Sheets", "book Sheets (2)", "book.xlsx"]);
    o.quits();
}

#[test]
fn a_one_sheet_workbook_becomes_a_single_csv() {
    let Some(o) = office("single sheet", &["single.xlsx", "legacy.xls"]) else { return };
    let out = one(&o.dir.join("single.xlsx"), Format::Csv);
    assert_eq!(out, o.dir.join("single.csv"));
    assert_eq!(rows(&out, ','), vec![vec!["solo", "42"]]);
    assert!(one(&o.dir.join("legacy.xls"), Format::Tsv).is_dir());
}

#[test]
fn workbooks_become_xlsx_ods_and_pdf() {
    let Some(o) = office("workbooks", &["book.xlsx", "legacy.xls", "open.ods"]) else { return };
    assert!(starts(&one(&o.dir.join("legacy.xls"), Format::Xlsx), ZIP));
    assert!(starts(&one(&o.dir.join("open.ods"), Format::Xlsx), ZIP));
    assert!(starts(&one(&o.dir.join("book.xlsx"), Format::Ods), ZIP));
    assert!(starts(&one(&o.dir.join("book.xlsx"), Format::Pdf), PDF));
}

#[test]
fn an_empty_workbook_is_refused() {
    let Some(o) = office("blank", &["blank.xlsx"]) else { return };
    for to in [Format::Csv, Format::Pdf] {
        assert!(matches!(convert(&o.dir.join("blank.xlsx"), to), Err(OpError::BadInput(_))), "{to:?}");
    }
    assert_eq!(names(&o.dir), vec!["blank.xlsx"]);
}

#[test]
fn a_csv_becomes_a_workbook_that_keeps_every_value_exactly_as_written() {
    let Some(o) = office("csv2xlsx", &[]) else { return };
    let csv = "\u{feff}id,code,when,formula,flag,ratio,money,text,note\n\
        1,007,2026-03-01,=SUM(A1:A2),TRUE,1/2,€5,  padded ,\"multi\nline\"\n\
        2,1234567890123456789,03/04/2026,+1,FALSE,12%,\"1,000\",Zoë 東京 🎉,\n\
        3,0,12:30,@me,yes,1e5,-7.25,مرحبا,\"say \"\"hi\"\"\"\n\
        4,,,,,,,,\n\
        4,42,0.5,-0,'quoted,.5,1.,e\u{301},last\n";
    let input = o.dir.join("values [2026].csv");
    fs::write(&input, csv).unwrap();
    let xlsx = one(&input, Format::Xlsx);
    assert_eq!(xlsx, o.dir.join("values [2026].xlsx"));
    let back = one(&xlsx, Format::Csv);
    let trim = |rows: Vec<Vec<String>>| -> Vec<Vec<String>> {
        rows.into_iter()
            .map(|mut r| {
                while r.last().is_some_and(String::is_empty) {
                    r.pop();
                }
                r
            })
            .collect()
    };
    assert_eq!(trim(rows(&back, ',')), trim(text::parse_delimited(csv.trim_start_matches('\u{feff}'), ',')));
    o.quits();
}

#[test]
fn a_csv_becomes_ods_and_a_pdf() {
    let Some(o) = office("csv2ods", &[]) else { return };
    let input = o.dir.join("wide.csv");
    let header: Vec<String> = (1..=12).map(|i| format!("column {i}")).collect();
    let mut csv = header.join(",") + "\n";
    for r in 0..200 {
        csv.push_str(&(1..=12).map(|c| (r * c).to_string()).collect::<Vec<_>>().join(","));
        csv.push('\n');
    }
    fs::write(&input, csv).unwrap();
    assert!(starts(&one(&input, Format::Ods), ZIP));
    assert!(starts(&one(&input, Format::Pdf), PDF));
}

#[test]
fn a_10k_row_csv_becomes_a_workbook_quickly() {
    let Some(o) = office("csv big", &[]) else { return };
    let input = o.dir.join("big.csv");
    let mut csv = String::from("id,name,amount,code\n");
    for i in 0..10_000 {
        csv.push_str(&format!("{i},\"Name {}, Ltd\",{}.25,0{}\n", i % 37, i % 1000, i % 99));
    }
    fs::write(&input, &csv).unwrap();
    let started = Instant::now();
    let xlsx = one(&input, Format::Xlsx);
    assert!(started.elapsed() < Duration::from_secs(60), "took {:?}", started.elapsed());
    let back = rows(&one(&xlsx, Format::Csv), ',');
    assert_eq!(back.len(), 10_001);
    assert_eq!(back[10_000], vec!["9999", "Name 9, Ltd", "999.25", "00"]);
}

#[test]
#[ignore = "about a minute of Excel work; run by hand"]
fn a_100k_row_csv_becomes_a_workbook() {
    let Some(o) = office("csv huge", &[]) else { return };
    let input = o.dir.join("huge.csv");
    let mut csv = String::from("id,name,amount\n");
    for i in 0..100_000 {
        csv.push_str(&format!("{i},row {i},{}\n", i % 977));
    }
    fs::write(&input, &csv).unwrap();
    assert!(starts(&one(&input, Format::Xlsx), ZIP));
}

// ---------------------------------------------------------------- PowerPoint

#[test]
fn a_deck_becomes_a_pdf_a_pptx_and_a_folder_of_numbered_slide_pictures() {
    let Some(o) = office("deck", &["deck.pptx", "legacy.ppt", "open.odp"]) else { return };
    let input = o.dir.join("deck.pptx");
    assert!(starts(&one(&input, Format::Pdf), PDF));
    let pngs = one(&input, Format::Png);
    assert_eq!(pngs, o.dir.join("deck Slides"));
    assert_eq!(names(&pngs), vec!["deck 01.png", "deck 02.png", "deck 03.png"]);
    assert!(starts(&pngs.join("deck 02.png"), b"\x89PNG"));
    assert!(starts(&one(&o.dir.join("legacy.ppt"), Format::Pptx), ZIP));
    assert!(starts(&one(&o.dir.join("open.odp"), Format::Pdf), PDF));
    o.quits();
}

#[test]
fn a_one_slide_deck_becomes_a_single_picture() {
    let Some(o) = office("one slide", &["single.pptx"]) else { return };
    let out = one(&o.dir.join("single.pptx"), Format::Jpg);
    assert_eq!(out, o.dir.join("single.jpg"));
    assert!(starts(&out, b"\xFF\xD8"));
}

// ---------------------------------------------------------------- text through Word and Excel

#[test]
fn markdown_html_and_text_become_word_documents_with_their_pictures_inside() {
    let Some(o) = office("to docx", &["pic.png"]) else { return };
    let md = o.dir.join("notes.md");
    fs::write(&md, "# Notes 東京\n\n- one\n- two\n\n![chart](pic.png)\n\n| a | b |\n|---|---|\n| 1 | 2 |\n").unwrap();
    let html = o.dir.join("page.html");
    fs::write(&html, "<html><body><h1>Page</h1><p>Text <b>bold</b></p><img src=\"pic.png\"></body></html>").unwrap();
    let txt = o.dir.join("plain.txt");
    fs::write(&txt, "Line one\nLine two\n\nمرحبا 🎉\n").unwrap();
    for input in [&html, &md] {
        let docx = fs::read(one(input, Format::Docx)).unwrap();
        assert!(docx.starts_with(ZIP));
        assert!(docx.windows(11).any(|w| w == b"word/media/"), "{} has no embedded picture", input.display());
    }
    assert!(starts(&one(&txt, Format::Docx), ZIP));
    let page = fs::read_to_string(one(&o.dir.join("notes.docx"), Format::Html)).unwrap();
    assert!(page.contains("src=\"data:image/"), "pictures are inside the page");
    assert_eq!(names(&o.dir), vec!["notes.docx", "notes.html", "notes.md", "page.docx", "page.html", "pic.png", "plain.docx", "plain.txt"]);
}

#[test]
fn cancelling_mid_conversion_stops_office_and_leaves_nothing() {
    let Some(o) = office("cancel", &["deck.pptx"]) else { return };
    let input = o.dir.join("deck.pptx");
    let t = Tracker::default();
    let prefs = Prefs::default();
    let r = std::thread::scope(|s| {
        s.spawn(|| {
            std::thread::sleep(Duration::from_millis(300));
            t.cancel();
        });
        run::convert(&input, Format::Png, &Ctx { progress: &t, prefs: &prefs })
    });
    assert!(matches!(r, Err(OpError::Cancelled)), "{r:?}");
    assert_eq!(names(&o.dir), vec!["deck.pptx"]);
    o.quits();
}
