use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use shiftdrop::catalog::Format;
use shiftdrop::ops::{Ctx, OpError, Tracker};
use shiftdrop::settings::Prefs;
use shiftdrop::text::{self, Page};

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("shiftdrop text 测试 ü [{name}] {}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn convert(input: &Path, to: Format) -> Result<PathBuf, OpError> {
    let t = Tracker::default();
    let prefs = Prefs::default();
    let out = text::convert(input, to, &Ctx { progress: &t, prefs: &prefs })?;
    assert_eq!(out.len(), 1);
    Ok(out[0].clone())
}

fn read(p: &Path) -> String {
    String::from_utf8(fs::read(p).unwrap()).unwrap()
}

fn rows(text: &str, delim: char) -> Vec<Vec<String>> {
    text::parse_delimited(text.trim_start_matches('\u{feff}'), delim)
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    v.sort();
    v
}

fn webview_missing(r: &Result<PathBuf, OpError>) -> bool {
    if let Err(OpError::Unsupported(m)) = r {
        println!("skipped: {m}");
        return true;
    }
    false
}

// ---------------------------------------------------------------- CSV / TSV

#[test]
fn a_csv_with_quoted_newlines_becomes_a_tsv_with_the_same_rows() {
    let d = scratch("quoted");
    let csv = "id,name,note\r\n1,\"Smith, Jane\",\"line one\r\nline two\"\r\n2,\"He said \"\"hi\"\"\",\r\n3,,\"\"\r\n";
    let input = d.join("people.csv");
    fs::write(&input, csv).unwrap();
    let out = convert(&input, Format::Tsv).unwrap();
    assert_eq!(out, d.join("people.tsv"));
    let tsv = read(&out);
    assert!(!tsv.starts_with('\u{feff}'), "TSV has no BOM");
    assert_eq!(rows(&tsv, '\t'), rows(csv, ','));
    assert_eq!(rows(csv, ',')[1], vec!["1", "Smith, Jane", "line one\r\nline two"]);
    assert_eq!(rows(csv, ',')[2], vec!["2", "He said \"hi\"", ""]);
}

#[test]
fn a_tsv_with_tabs_quotes_and_blank_fields_becomes_a_csv_excel_reads_as_utf8() {
    let d = scratch("tsv");
    let tsv = "sku\tdescription\tprice\n007\t5\" screen, \"matte\"\t\n\t\t\n008\t\"tab\there\"\t9.99\n";
    let input = d.join("stock.tsv");
    fs::write(&input, tsv).unwrap();
    let csv = read(&convert(&input, Format::Csv).unwrap());
    assert!(csv.starts_with('\u{feff}'), "CSV starts with a BOM");
    assert!(csv.contains("\r\n"), "CSV uses CRLF");
    let got = rows(&csv, ',');
    assert_eq!(got, rows(tsv, '\t'));
    assert_eq!(got[1], vec!["007", "5\" screen, \"matte\"", ""]);
    assert_eq!(got[2], vec!["", "", ""]);
    assert_eq!(got[3], vec!["008", "tab\there", "9.99"]);
}

#[test]
fn ragged_rows_blank_lines_and_duplicates_are_kept_as_they_are() {
    let d = scratch("ragged");
    let csv = "a,b,c\n1\n\n1,2,3,4,5\n1,2,3,4,5\n,,\n";
    let input = d.join("ragged.csv");
    fs::write(&input, csv).unwrap();
    let got = rows(&read(&convert(&input, Format::Tsv).unwrap()), '\t');
    let want: Vec<Vec<&str>> = vec![vec!["a", "b", "c"], vec!["1"], vec![""], vec!["1", "2", "3", "4", "5"], vec!["1", "2", "3", "4", "5"], vec!["", "", ""]];
    assert_eq!(got, want);
}

#[test]
fn a_one_row_csv_without_a_trailing_newline_still_converts() {
    let d = scratch("onerow");
    let input = d.join("one.csv");
    fs::write(&input, "only,row").unwrap();
    assert_eq!(read(&convert(&input, Format::Tsv).unwrap()), "only\trow\r\n");
}

#[test]
fn utf16_and_bom_and_windows_1252_csv_inputs_all_decode_to_the_same_text() {
    let d = scratch("encodings");
    let text = "name,city\r\nZoë,Köln\r\n";
    let mut le = vec![0xFF, 0xFE];
    le.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
    let mut be = vec![0xFE, 0xFF];
    be.extend(text.encode_utf16().flat_map(u16::to_be_bytes));
    let bom8 = [b"\xEF\xBB\xBF".as_slice(), text.as_bytes()].concat();
    let cp1252 = b"name,city\r\nZo\xEB,K\xF6ln\r\n".to_vec();
    for (name, bytes) in [("le", le), ("be", be), ("bom", bom8), ("plain", text.as_bytes().to_vec()), ("cp1252", cp1252)] {
        let input = d.join(format!("{name}.csv"));
        fs::write(&input, bytes).unwrap();
        assert_eq!(read(&convert(&input, Format::Tsv).unwrap()), "name\tcity\r\nZoë\tKöln\r\n", "{name}");
    }
    assert_eq!(text::decode(b"\x80 \x93quoted\x94"), "€ \u{201c}quoted\u{201d}");
}

#[test]
fn unicode_content_survives_csv_to_tsv() {
    let d = scratch("unicode");
    let csv = "lang,text\nja,東京都の天気\nar,مرحبا بالعالم\nemoji,👩‍👩‍👧 🎉\nmarks,e\u{301}a\u{308}\n";
    let input = d.join("世界 hello.csv");
    fs::write(&input, csv).unwrap();
    let out = convert(&input, Format::Tsv).unwrap();
    assert_eq!(out.file_name().unwrap(), "世界 hello.tsv");
    assert_eq!(rows(&read(&out), '\t'), rows(csv, ','));
}

#[test]
fn a_semicolon_csv_and_a_sep_hint_are_split_on_the_right_character() {
    let d = scratch("semicolon");
    let input = d.join("eu.csv");
    fs::write(&input, "Name;Betrag\nMüller;1,50\n").unwrap();
    assert_eq!(read(&convert(&input, Format::Tsv).unwrap()), "Name\tBetrag\r\nMüller\t1,50\r\n");
    let input = d.join("hint.csv");
    fs::write(&input, "sep=|\r\na|b,c\r\n").unwrap();
    assert_eq!(read(&convert(&input, Format::Tsv).unwrap()), "a\tb,c\r\n");
}

#[test]
fn a_very_long_field_and_a_100k_row_csv_convert_without_losing_anything() {
    let d = scratch("big");
    let long = "x".repeat(1_000_000);
    let mut csv = format!("id,name,amount,note\n0,\"{long}\",1,\n");
    for i in 1..100_000 {
        let name = ["Ünïcödé, Ltd", "東京", "dup", "dup", "", "\"quoted\""][i % 6];
        csv.push_str(&format!("{i},\"{}\",{}.5,\"multi\nline\"\n", name.replace('"', "\"\""), i % 977));
    }
    let input = d.join("big.csv");
    fs::write(&input, &csv).unwrap();
    let started = Instant::now();
    let tsv = read(&convert(&input, Format::Tsv).unwrap());
    assert!(started.elapsed().as_secs() < 20, "took {:?}", started.elapsed());
    let got = rows(&tsv, '\t');
    assert_eq!(got.len(), 100_001);
    assert_eq!(got[1][1], long);
    assert_eq!(got, rows(&csv, ','));
}

#[test]
fn empty_blank_and_binary_files_are_refused_and_leave_nothing_behind() {
    let d = scratch("bad");
    for (name, bytes) in [("empty.csv", b"".to_vec()), ("bom.csv", b"\xEF\xBB\xBF".to_vec()), ("blank.md", b"  \r\n\r\n".to_vec()), ("binary.txt", vec![0x89, b'P', b'N', b'G', 0, 0, 0, 13])] {
        fs::write(d.join(name), bytes).unwrap();
        let to = if name.ends_with(".csv") { Format::Tsv } else { Format::Html };
        let r = convert(&d.join(name), to);
        assert!(matches!(r, Err(OpError::BadInput(_))), "{name}: {r:?}");
    }
    assert_eq!(names(&d), vec!["binary.txt", "blank.md", "bom.csv", "empty.csv"]);
}

#[test]
fn converting_the_same_file_twice_never_overwrites_the_first_result() {
    let d = scratch("twice");
    let input = d.join("data.csv");
    fs::write(&input, "a,b\n1,2\n").unwrap();
    assert_eq!(convert(&input, Format::Tsv).unwrap(), d.join("data.tsv"));
    fs::write(d.join("data.tsv"), "keep me").unwrap();
    assert_eq!(convert(&input, Format::Tsv).unwrap(), d.join("data (2).tsv"));
    assert_eq!(read(&d.join("data.tsv")), "keep me");
    assert_eq!(read(&input), "a,b\n1,2\n", "the original is untouched");
}

#[test]
fn odd_file_names_keep_their_full_stem() {
    let d = scratch("names");
    let long = "a".repeat(180);
    for stem in ["report [final] (v2)", "v1.2.final", "  spaced  out ", "#hash & 100%", long.as_str()] {
        let input = d.join(format!("{stem}.csv"));
        fs::write(&input, "x,y\n").unwrap();
        assert_eq!(convert(&input, Format::Tsv).unwrap(), d.join(format!("{stem}.tsv")));
    }
}

#[test]
fn fifty_files_converted_at_once_each_get_their_own_output() {
    let d = scratch("many");
    let inputs: Vec<PathBuf> = (0..50)
        .map(|i| {
            let p = d.join(format!("file {i}.csv"));
            fs::write(&p, format!("n,sq\n{i},{}\n", i * i)).unwrap();
            p
        })
        .collect();
    std::thread::scope(|s| {
        for p in &inputs {
            s.spawn(|| convert(p, Format::Tsv).unwrap());
        }
    });
    for i in 0..50 {
        assert_eq!(read(&d.join(format!("file {i}.tsv"))), format!("n\tsq\r\n{i}\t{}\r\n", i * i));
    }
    assert_eq!(fs::read_dir(&d).unwrap().count(), 100, "no temp files left");
}

#[test]
fn a_cancelled_job_writes_nothing() {
    let d = scratch("cancel");
    let input = d.join("a.csv");
    fs::write(&input, "a\n").unwrap();
    let t = Tracker::default();
    t.cancel();
    let prefs = Prefs::default();
    let r = text::convert(&input, Format::Tsv, &Ctx { progress: &t, prefs: &prefs });
    assert!(matches!(r, Err(OpError::Cancelled)));
    assert_eq!(names(&d), vec!["a.csv"]);
}

#[test]
fn a_target_this_module_does_not_make_is_unsupported() {
    let d = scratch("unsupported");
    let input = d.join("a.srt");
    fs::write(&input, "1\n00:00:01,000 --> 00:00:02,000\nHi\n").unwrap();
    assert!(matches!(convert(&input, Format::Mp4), Err(OpError::Unsupported(_))));
}

// ---------------------------------------------------------------- subtitles

const SRT: &str = "\u{feff}1\r\n00:00:01,000 --> 00:00:02,500\r\n<i>Hello</i> &amp; <font color=\"#ff0000\">welcome</font>\r\n\r\n2\r\n00:00:03,000 --> 00:00:04,000 X1:10 X2:20\r\n{\\an8}Top line\r\nsecond line\r\n3\r\n00:01:05,250 --> 00:01:06,000\r\nNo blank line before me, a < b\r\n\r\n4\r\n123:59:59,999 --> 124:00:00,000\r\nHours past ninety-nine\r\n";

#[test]
fn an_srt_becomes_a_vtt_with_a_header_dotted_times_and_safe_tags() {
    let d = scratch("srt2vtt");
    let input = d.join("film.srt");
    fs::write(&input, SRT).unwrap();
    let vtt = read(&convert(&input, Format::Vtt).unwrap());
    assert_eq!(
        vtt,
        "WEBVTT\n\n00:00:01.000 --> 00:00:02.500\n<i>Hello</i> &amp; welcome\n\n00:00:03.000 --> 00:00:04.000\nTop line\nsecond line\n\n00:01:05.250 --> 00:01:06.000\nNo blank line before me, a &lt; b\n\n123:59:59.999 --> 124:00:00.000\nHours past ninety-nine\n\n"
    );
}

#[test]
fn a_vtt_with_notes_styles_ids_and_voice_tags_becomes_a_numbered_srt() {
    let d = scratch("vtt2srt");
    let vtt = "WEBVTT - Kind: captions\nLanguage: en\n\nSTYLE\n::cue { color: yellow }\n\nNOTE this is a comment\nspanning lines\n\nintro\n00:01.000 --> 00:02.000 align:start position:10%\n<v Roger>Hi <c.loud>there</c> &lt;3</v>\n\n00:00:03.5 --> 00:00:04.000\n<b>bold</b> <ruby>漢<rt>kan</rt></ruby> مرحبا 🎉\n";
    let input = d.join("clip.vtt");
    fs::write(&input, vtt).unwrap();
    let srt = read(&convert(&input, Format::Srt).unwrap());
    assert_eq!(
        srt,
        "1\r\n00:00:01,000 --> 00:00:02,000\r\nHi there <3\r\n\r\n2\r\n00:00:03,500 --> 00:00:04,000\r\n<b>bold</b> 漢kan مرحبا 🎉\r\n\r\n"
    );
}

#[test]
fn subtitles_become_dialogue_only_text_one_cue_per_line() {
    let d = scratch("srt2txt");
    let input = d.join("film.srt");
    fs::write(&input, SRT).unwrap();
    let txt = read(&convert(&input, Format::Txt).unwrap());
    assert_eq!(txt, "Hello & welcome\r\nTop line second line\r\nNo blank line before me, a < b\r\nHours past ninety-nine\r\n");
}

#[test]
fn a_file_with_no_cues_is_refused() {
    let d = scratch("nocues");
    let input = d.join("empty.vtt");
    fs::write(&input, "WEBVTT\n\nNOTE nothing here\n").unwrap();
    assert!(matches!(convert(&input, Format::Srt), Err(OpError::BadInput(_))));
    assert_eq!(names(&d), vec!["empty.vtt"]);
}

// ---------------------------------------------------------------- Markdown, HTML, text

const MD: &str = "# Trip notes 東京\n\nA paragraph with **bold**, ~~struck~~ and a [link](https://example.com).\n\n- [x] book flights\n- [ ] pack\n  1. passport\n  2. charger\n\n| City | Days |\n|------|-----:|\n| Kyoto | 3 |\n| Kyoto | 3 |\n\nFootnote here[^1].\n\n```\ncode   keeps  spacing\n```\n\n[^1]: The note.\n";

#[test]
fn markdown_becomes_a_complete_styled_html_page_with_gfm_features() {
    let d = scratch("md2html");
    let input = d.join("notes.md");
    fs::write(&input, MD).unwrap();
    let html = read(&convert(&input, Format::Html).unwrap());
    assert!(html.starts_with("<!DOCTYPE html>"));
    assert!(html.contains("<title>Trip notes 東京</title>"));
    assert!(html.contains("<meta charset=\"utf-8\">"));
    assert!(html.contains("prefers-color-scheme: dark"));
    assert!(html.contains("<table>") && html.contains("<td style=\"text-align: right\">3</td>"));
    assert!(html.contains("type=\"checkbox\"") && html.contains("checked"));
    assert!(html.contains("<del>struck</del>"));
    assert!(html.contains("footnote-definition"));
    assert!(html.trim_end().ends_with("</html>"));
}

#[test]
fn markdown_becomes_plain_text_with_paragraphs_and_bullets() {
    let txt = text::markdown_to_text(MD);
    assert!(txt.starts_with("Trip notes 東京\n\nA paragraph with bold, struck and a link (https://example.com).\n\n"), "{txt}");
    assert!(txt.contains("- [x] book flights\n- [ ] pack\n  1. passport\n  2. charger\n"), "{txt}");
    assert!(txt.contains("City\tDays\nKyoto\t3\nKyoto\t3\n"), "{txt}");
    assert!(txt.contains("code   keeps  spacing"), "{txt}");
    assert!(!txt.contains("**") && !txt.contains("~~"));
}

#[test]
fn html_becomes_markdown_and_readable_text() {
    let d = scratch("html");
    let html = "<!doctype html><html><head><title>Ignored</title><style>p{color:red}</style><script>alert(1)</script></head><body><h1>Héllo</h1><p>Some <b>bold</b> and <a href=\"https://x.org\">a link</a>.</p><ul><li>one</li><li>two</li></ul><img src=\"pic.png\"></body></html>";
    let input = d.join("page.html");
    fs::write(&input, html).unwrap();
    let md = read(&convert(&input, Format::Md).unwrap());
    assert_eq!(md, "# Héllo\n\nSome **bold** and [a link](https://x.org).\n\n- one\n- two\n");
    let txt = read(&convert(&input, Format::Txt).unwrap());
    assert_eq!(txt, "Héllo\r\n\r\nSome bold and a link (https://x.org).\r\n\r\n- one\r\n- two\r\n");
}

#[test]
fn plain_text_turned_into_markdown_renders_back_as_the_same_text() {
    let text = "# not a heading\n- not a list\n+ nor this\n1. not numbered\n2) either\n> no quote\n*stars* and _underscores_ and `ticks`\n[brackets](paren) <tag> a|b ~tilde~ \\back\\slash\nAT&T &amp; &#169;\n===\n---\n\n    indented four\n\tand a tab\n日本語 🎉 مرحبا\n";
    let md = text::text_to_markdown(text);
    assert_eq!(text::markdown_to_text(&md).replace('\u{a0}', " "), text.replace('\t', "    "));
}

#[test]
fn plain_text_becomes_escaped_html_paragraphs() {
    let d = scratch("txt2html");
    let input = d.join("readme.txt");
    fs::write(&input, "First <b>line</b> & more\nsame paragraph\n\n\n  Second   paragraph\n").unwrap();
    let html = read(&convert(&input, Format::Html).unwrap());
    assert!(html.contains("<p class=\"text\">First &lt;b&gt;line&lt;/b&gt; &amp; more<br>same paragraph</p>\n<p class=\"text\">  Second   paragraph</p>"), "{html}");
    assert!(html.contains("<title>readme</title>"));
}

#[test]
fn markdown_html_and_text_print_to_pdf_without_a_window() {
    let d = scratch("pdf");
    fs::write(d.join("pic.png"), b"not really a png").unwrap();
    let md = d.join("notes.md");
    fs::write(&md, format!("{MD}\n![pic](pic.png)\n")).unwrap();
    let r = convert(&md, Format::Pdf);
    if webview_missing(&r) {
        return;
    }
    let pdf = fs::read(r.unwrap()).unwrap();
    assert!(pdf.starts_with(b"%PDF-"));
    assert!(pdf.len() > 1000);

    let html = d.join("page.html");
    fs::write(&html, "<html><body><h1>Remote images are blocked</h1><img src=\"https://example.com/x.png\"><img src=\"pic.png\"></body></html>").unwrap();
    assert!(fs::read(convert(&html, Format::Pdf).unwrap()).unwrap().starts_with(b"%PDF-"));

    let txt = d.join("log file.txt");
    fs::write(&txt, "col1    col2\n".repeat(2000)).unwrap();
    assert!(fs::read(convert(&txt, Format::Pdf).unwrap()).unwrap().starts_with(b"%PDF-"));
    assert_eq!(names(&d), vec!["log file.pdf", "log file.txt", "notes.md", "notes.pdf", "page.html", "page.pdf", "pic.png"]);
}

#[test]
fn html_to_pdf_writes_exactly_the_path_it_is_given() {
    let d = scratch("html2pdf");
    let out = d.join("out.pdf");
    let t = Tracker::default();
    let prefs = Prefs::default();
    match text::html_to_pdf(Page::Markup("<h1>直接</h1>"), &out, &Ctx { progress: &t, prefs: &prefs }) {
        Err(OpError::Unsupported(m)) => println!("skipped: {m}"),
        r => {
            r.unwrap();
            assert!(fs::read(&out).unwrap().starts_with(b"%PDF-"));
        }
    }
}
