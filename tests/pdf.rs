use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};

use image::GenericImageView;
use lopdf::content::{Content, Operation};
use lopdf::{Dictionary, Object, Stream, dictionary};
use pdfium_render::prelude::*;
use shiftdrop::catalog::{Format, ToolId};
use shiftdrop::ops::{Ctx, OpError, Progress, Tracker};
use shiftdrop::pdf;
use shiftdrop::settings::Prefs;
use shiftdrop::tools::{self, Color, Level, PageRef, Params, Rect, Squeeze};

/// Fixtures and checks use PDFium too, so they take the app's PDFium lock like everything else.
fn with<T>(f: impl FnOnce(&Pdfium) -> T) -> T {
    pdf::with_pdfium(|lib| Ok(f(lib))).unwrap()
}

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join("shiftdrop-tests").join(format!("pdf-{name}"));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    v.sort();
    v
}

fn prefs(dpi: u32) -> Prefs {
    Prefs { pdf_dpi: dpi, ..Prefs::default() }
}

fn convert(input: &Path, to: Format, dpi: u32) -> Result<Vec<PathBuf>, OpError> {
    let t = Tracker::default();
    pdf::convert(input, to, &Ctx { progress: &t, prefs: &prefs(dpi) })
}

fn run(tool: ToolId, inputs: &[PathBuf], params: &Params) -> Result<Vec<PathBuf>, OpError> {
    let t = Tracker::default();
    pdf::tool(tool, inputs, params, &Ctx { progress: &t, prefs: &prefs(150) })
}

fn bad_input(r: Result<Vec<PathBuf>, OpError>) -> String {
    match r {
        Err(OpError::BadInput(m)) => m,
        other => panic!("expected BadInput, got {other:?}"),
    }
}

struct Pg<'a> {
    w: f32,
    h: f32,
    rot: u16,
    lines: &'a [&'a str],
}

const A4: (f32, f32) = (595.0, 842.0);
const LETTER: (f32, f32) = (612.0, 792.0);

fn pg<'a>(lines: &'a [&'a str]) -> Pg<'a> {
    Pg { w: A4.0, h: A4.1, rot: 0, lines }
}

fn font_for(line: &str) -> &'static str {
    if line.chars().any(|c| ('\u{1F300}'..='\u{1FAFF}').contains(&c)) {
        "C:/Windows/Fonts/seguiemj.ttf"
    } else if line.chars().any(|c| ('\u{AC00}'..='\u{D7AF}').contains(&c) || ('\u{4E00}'..='\u{9FFF}').contains(&c)) {
        "C:/Windows/Fonts/malgun.ttf"
    } else {
        "C:/Windows/Fonts/arial.ttf"
    }
}

/// A PDF made by PDFium with real embedded fonts, so text extraction and search work.
fn make_pdf(path: &Path, pages: &[Pg]) {
    with(|lib| {
        let mut doc = lib.create_new_pdf().unwrap();
        let mut fonts = BTreeMap::new();
        for p in pages {
            let mut page = doc.pages_mut().create_page_at_end(PdfPagePaperSize::Custom(PdfPoints::new(p.w), PdfPoints::new(p.h))).unwrap();
            for (i, line) in p.lines.iter().enumerate() {
                let file = font_for(line);
                let font = *fonts.entry(file).or_insert_with(|| doc.fonts_mut().load_true_type_from_file(file, true).unwrap());
                let y = p.h - 60.0 - 28.0 * i as f32;
                page.objects_mut().create_text_object(PdfPoints::new(50.0), PdfPoints::new(y), line, font, PdfPoints::new(18.0)).unwrap();
            }
            page.set_rotation(match p.rot {
                90 => PdfPageRenderRotation::Degrees90,
                180 => PdfPageRenderRotation::Degrees180,
                270 => PdfPageRenderRotation::Degrees270,
                _ => PdfPageRenderRotation::None,
            });
        }
        doc.save_to_file(path).unwrap();
    })
}

fn simple(path: &Path, n: usize) {
    let texts: Vec<String> = (1..=n).map(|i| format!("Page {i} of {n}")).collect();
    let lines: Vec<[&str; 1]> = texts.iter().map(|t| [t.as_str()]).collect();
    let pages: Vec<Pg> = lines.iter().map(|l| pg(l)).collect();
    make_pdf(path, &pages);
}

/// Each page's text as a reader would copy it (PDFium hands back no-break spaces for spaces).
fn page_texts(path: &Path) -> Vec<String> {
    with(|lib| {
        let doc = lib.load_pdf_from_file(path, None).unwrap();
        let text = |p: PdfPage| p.text().unwrap().inside_rect(p.boundaries().bounding().unwrap().bounds).replace('\u{a0}', " ");
        doc.pages().iter().map(text).collect()
    })
}

fn page_total(path: &Path) -> usize {
    with(|lib| lib.load_pdf_from_file(path, None).unwrap().pages().len() as usize)
}

/// A one-page lopdf document with Helvetica text, built by hand so tests control every object.
/// `add` puts extra objects in and returns more drawing operations and named XObjects.
fn lopdf_doc(text: &str, add: impl FnOnce(&mut lopdf::Document) -> (Vec<Operation>, Dictionary)) -> lopdf::Document {
    let mut doc = lopdf::Document::with_version("1.5");
    let (extra_ops, xobjects) = add(&mut doc);
    let pages_id = doc.new_object_id();
    let font = doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica" });
    let resources = doc.add_object(dictionary! { "Font" => dictionary! { "F1" => font }, "XObject" => xobjects });
    let mut ops = vec![
        Operation::new("BT", vec![]),
        Operation::new("Tf", vec!["F1".into(), 24.into()]),
        Operation::new("Td", vec![72.into(), 760.into()]),
        Operation::new("Tj", vec![Object::string_literal(text)]),
        Operation::new("ET", vec![]),
    ];
    ops.extend(extra_ops);
    let content = doc.add_object(Stream::new(dictionary! {}, Content { operations: ops }.encode().unwrap()));
    let page = doc.add_object(dictionary! { "Type" => "Page", "Parent" => pages_id, "Contents" => content });
    doc.objects.insert(
        pages_id,
        Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1, "Resources" => resources,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
        }),
    );
    let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id });
    doc.trailer.set("Root", catalog);
    doc
}

fn noise_jpeg(w: u32, h: u32, seed: u32) -> Vec<u8> {
    let mut s = seed.wrapping_mul(2654435761).max(1);
    let img = image::RgbImage::from_fn(w, h, |x, y| {
        s ^= s << 13;
        s ^= s >> 17;
        s ^= s << 5;
        image::Rgb([(x * 255 / w) as u8 ^ (s as u8 & 0x3f), (y * 255 / h) as u8, (s >> 8) as u8])
    });
    let mut out = vec![];
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 95).encode_image(&img).unwrap();
    out
}

fn draw(name: &str, x: i64, y: i64, w: i64, h: i64) -> Vec<Operation> {
    vec![
        Operation::new("q", vec![]),
        Operation::new("cm", vec![w.into(), 0.into(), 0.into(), h.into(), x.into(), y.into()]),
        Operation::new("Do", vec![Object::Name(name.as_bytes().to_vec())]),
        Operation::new("Q", vec![]),
    ]
}

/// Text plus a 1200 px photo drawn 3 inches wide (400 DPI) and a flate image inside a form.
fn photo_pdf(path: &Path) {
    let mut doc = lopdf_doc("Quarterly report", |doc| {
        let photo = doc.add_object(Stream::new(
            dictionary! { "Type" => "XObject", "Subtype" => "Image", "Width" => 1200, "Height" => 1200, "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8, "Filter" => "DCTDecode" },
            noise_jpeg(1200, 1200, 7),
        ));
        let raw: Vec<u8> = (0..800 * 600).flat_map(|i: u32| [(i % 800 / 4) as u8, (i / 800 / 3) as u8, ((i * 7) % 251) as u8]).collect();
        let mut flat = Stream::new(
            dictionary! { "Type" => "XObject", "Subtype" => "Image", "Width" => 800, "Height" => 600, "ColorSpace" => "DeviceRGB", "BitsPerComponent" => 8 },
            raw,
        );
        flat.compress().unwrap();
        let flat = doc.add_object(flat);
        let form = doc.add_object(Stream::new(
            dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => vec![0.into(), 0.into(), 1.into(), 1.into()],
                "Matrix" => vec![144.into(), 0.into(), 0.into(), 108.into(), 0.into(), 0.into()],
                "Resources" => dictionary! { "XObject" => dictionary! { "Flat" => flat } } },
            b"/Flat Do".to_vec(),
        ));
        let mut ops = draw("Photo", 72, 400, 216, 216);
        ops.extend(vec![
            Operation::new("q", vec![]),
            Operation::new("cm", vec![1.into(), 0.into(), 0.into(), 1.into(), 300.into(), 100.into()]),
            Operation::new("Do", vec![Object::Name(b"Box".to_vec())]),
            Operation::new("Q", vec![]),
        ]);
        (ops, dictionary! { "Photo" => photo, "Box" => form })
    });
    doc.save(path).unwrap();
}

fn plain_doc(text: &str) -> lopdf::Document {
    lopdf_doc(text, |_| (vec![], Dictionary::new()))
}

fn encrypted(path: &Path, user_password: &str) {
    simple(path, 2);
    let mut doc = lopdf::Document::load(path).unwrap();
    let state = lopdf::EncryptionState::try_from(lopdf::EncryptionVersion::V2 {
        document: &doc,
        owner_password: "owner-pass",
        user_password,
        key_length: 128,
        permissions: lopdf::Permissions::all(),
    })
    .unwrap();
    doc.encrypt(&state).unwrap();
    doc.save(path).unwrap();
}

/// Pixels of black ink (not white paper, not a coloured redaction box) inside `r`.
fn dark_inside(png: &Path, r: Rect, scale: f64) -> usize {
    let img = image::open(png).unwrap().to_rgb8();
    let mut n = 0;
    for y in (r.y * scale) as u32..((r.y + r.h) * scale) as u32 {
        for x in (r.x * scale) as u32..((r.x + r.w) * scale) as u32 {
            if x < img.width() && y < img.height() && img.get_pixel(x, y).0.iter().all(|c| *c < 128) {
                n += 1;
            }
        }
    }
    n
}

/// Cancels the job after `n` progress updates.
struct CancelAfter {
    left: AtomicI32,
    hit: AtomicBool,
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
fn a_one_page_pdf_becomes_one_jpg_with_the_same_name() {
    let d = scratch("onepage");
    let input = d.join("Page 001.pdf");
    make_pdf(&input, &[Pg { w: LETTER.0, h: LETTER.1, rot: 0, lines: &["Hello"] }]);
    let out = convert(&input, Format::Jpg, 72).unwrap();
    assert_eq!(out, vec![d.join("Page 001.jpg")]);
    let img = image::open(&out[0]).unwrap();
    assert_eq!(img.dimensions(), (612, 792));
    assert!(img.get_pixel(5, 5).0[0] > 240, "white background");
    assert_eq!(names(&d), ["Page 001.jpg", "Page 001.pdf"]);
}

#[test]
fn pages_are_rendered_at_the_dpi_from_settings() {
    let d = scratch("dpi");
    let input = d.join("scan.pdf");
    make_pdf(&input, &[Pg { w: 144.0, h: 72.0, rot: 0, lines: &[] }]);
    let out = convert(&input, Format::Png, 300).unwrap();
    assert_eq!(image::open(&out[0]).unwrap().dimensions(), (600, 300));
}

#[test]
fn a_three_page_pdf_becomes_a_folder_of_three_pngs() {
    let d = scratch("threepages");
    let input = d.join("report [final] v1.2.pdf");
    simple(&input, 3);
    let out = convert(&input, Format::Png, 50).unwrap();
    let folder = d.join("report [final] v1.2 Pages");
    assert_eq!(out, vec![folder.clone()]);
    assert_eq!(names(&folder), ["report [final] v1.2 01.png", "report [final] v1.2 02.png", "report [final] v1.2 03.png"]);
    assert_eq!(convert(&input, Format::Png, 20).unwrap(), vec![d.join("report [final] v1.2 Pages (2)")]);
}

#[test]
fn a_500_page_pdf_numbers_its_images_with_three_digits() {
    let d = scratch("fivehundred");
    let input = d.join("big.pdf");
    simple(&input, 500);
    assert_eq!(pdf::page_count(&input).unwrap(), 500);
    let folder = convert(&input, Format::Jpg, 8).unwrap().remove(0);
    let files = names(&folder);
    assert_eq!(files.len(), 500);
    assert_eq!(files[0], "big 001.jpg");
    assert_eq!(files[499], "big 500.jpg");
}

#[test]
fn rotated_and_landscape_pages_render_the_way_they_are_shown() {
    let d = scratch("rotated");
    let input = d.join("mixed.pdf");
    make_pdf(
        &input,
        &[
            Pg { w: A4.0, h: A4.1, rot: 90, lines: &["Turned"] },
            Pg { w: A4.1, h: A4.0, rot: 0, lines: &["Landscape"] },
            Pg { w: 420.0, h: 595.0, rot: 270, lines: &["Small A5"] },
            Pg { w: LETTER.0, h: LETTER.1, rot: 180, lines: &["Upside down"] },
        ],
    );
    assert_eq!(pdf::page_size(&input, 0).unwrap(), (842.0, 595.0));
    assert_eq!(pdf::page_size(&input, 2).unwrap(), (595.0, 420.0));
    let folder = convert(&input, Format::Png, 72).unwrap().remove(0);
    let dims: Vec<(u32, u32)> = names(&folder).iter().map(|n| image::open(folder.join(n)).unwrap().dimensions()).collect();
    assert_eq!(dims, [(842, 595), (842, 595), (595, 420), (612, 792)]);
    assert!(matches!(pdf::page_size(&input, 4), Err(OpError::BadInput(_))));
}

#[test]
fn converting_the_same_pdf_twice_numbers_the_second_output() {
    let d = scratch("twice");
    let one = d.join("a.pdf");
    let many = d.join("b.pdf");
    simple(&one, 1);
    simple(&many, 2);
    assert_eq!(convert(&one, Format::Jpg, 30).unwrap(), vec![d.join("a.jpg")]);
    assert_eq!(convert(&one, Format::Jpg, 30).unwrap(), vec![d.join("a (2).jpg")]);
    assert_eq!(convert(&many, Format::Jpg, 30).unwrap(), vec![d.join("b Pages")]);
    assert_eq!(convert(&many, Format::Jpg, 30).unwrap(), vec![d.join("b Pages (2)")]);
    assert_eq!(names(&d.join("b Pages (2)")), ["b 01.jpg", "b 02.jpg"]);
}

#[test]
fn webp_pages_are_real_webp_files() {
    if shiftdrop::deps::ffmpeg().is_none() {
        eprintln!("skipped: no ffmpeg");
        return;
    }
    let d = scratch("webp");
    let input = d.join("写真 ملف.pdf");
    simple(&input, 2);
    let folder = convert(&input, Format::Webp, 40).unwrap().remove(0);
    assert_eq!(names(&folder), ["写真 ملف 01.webp", "写真 ملف 02.webp"]);
    let bytes = fs::read(folder.join("写真 ملف 01.webp")).unwrap();
    assert_eq!((&bytes[..4], &bytes[8..12]), (b"RIFF".as_slice(), b"WEBP".as_slice()));
}

#[test]
fn text_comes_out_page_by_page_with_unicode_intact() {
    let d = scratch("text");
    let dir = d.join("مجلد 文件夹 😀");
    fs::create_dir_all(&dir).unwrap();
    let input = dir.join("notes 😀.pdf");
    make_pdf(&input, &[pg(&["Hello world", "Café déjà vu", "한국어 텍스트"]), pg(&[]), pg(&["Привет мир", "Second line"])]);
    let out = convert(&input, Format::Txt, 72).unwrap();
    assert_eq!(out, vec![dir.join("notes 😀.txt")]);
    let text = fs::read_to_string(&out[0]).unwrap();
    let pages: Vec<&str> = text.split('\u{c}').collect();
    assert_eq!(pages.len(), 3, "{text:?}");
    for want in ["Hello world", "Café déjà vu", "한국어 텍스트"] {
        assert!(pages[0].contains(want), "{want} missing from {:?}", pages[0]);
    }
    assert!(pages[1].trim().is_empty());
    assert!(pages[2].contains("Привет мир") && pages[2].contains("Second line"));
    assert!(text.contains("\r\n") && !text.replace("\r\n", "").contains('\n'), "CRLF line ends");
}

#[test]
fn markdown_has_paragraphs_and_page_breaks() {
    let d = scratch("md");
    let input = d.join("doc.pdf");
    make_pdf(
        &input,
        &[
            pg(&["This first line is quite long and keeps going", "and continues the same paragraph here.", "Short end.", "", "# not a heading"]),
            pg(&["• first item", "• second item", "", "3. Third point stays text"]),
        ],
    );
    let md = fs::read_to_string(&convert(&input, Format::Md, 72).unwrap()[0]).unwrap();
    assert!(md.contains("This first line is quite long and keeps going and continues the same paragraph here."), "{md}");
    assert!(md.contains("\n---\n"), "{md}");
    assert!(md.contains("- first item") && md.contains("- second item"), "{md}");
    assert!(md.contains("\\# not a heading"), "{md}");
    assert!(md.contains("3\\. Third point stays text"), "{md}");
}

#[test]
fn a_pdf_without_a_text_layer_says_so_and_leaves_nothing() {
    let d = scratch("notext");
    let input = d.join("scan.pdf");
    make_pdf(&input, &[pg(&[]), pg(&[])]);
    assert_eq!(bad_input(convert(&input, Format::Txt, 72)), "This PDF has no text layer.");
    assert_eq!(bad_input(convert(&input, Format::Md, 72)), "This PDF has no text layer.");
    assert_eq!(names(&d), ["scan.pdf"]);
}

#[test]
fn damaged_and_fake_pdfs_are_refused_without_leaving_files() {
    let d = scratch("damaged");
    let good = d.join("good.pdf");
    simple(&good, 3);
    let bytes = fs::read(&good).unwrap();
    let cases: Vec<(&str, Vec<u8>)> = vec![
        ("empty.pdf", vec![]),
        ("garbage.pdf", (0..5000u32).map(|i| (i * 31 % 256) as u8).collect()),
        ("page.pdf", b"<html><body>not a pdf</body></html>".to_vec()),
        ("header only.pdf", bytes[..40].to_vec()),
    ];
    for (name, data) in &cases {
        let p = d.join(name);
        fs::write(&p, data).unwrap();
        for to in [Format::Jpg, Format::Txt, Format::Md] {
            assert_eq!(bad_input(convert(&p, to, 30)), "This file looks damaged or isn't really a PDF.", "{name} {to:?}");
        }
        for (tool, params) in [
            (ToolId::Compress, Params::Compress(Default::default())),
            (ToolId::Split, Params::Split(tools::Split::EachPage)),
            (ToolId::Metadata, Params::Metadata(tools::Metadata { strip_all: true, ..Default::default() })),
            (ToolId::Redact, Params::RedactPdf(tools::RedactPdf { terms: vec!["x".into()], ..Default::default() })),
        ] {
            assert!(matches!(run(tool, std::slice::from_ref(&p), &params), Err(OpError::BadInput(_))), "{name} {tool:?}");
        }
        assert!(matches!(pdf::page_count(&p), Err(OpError::BadInput(_))));
        assert!(matches!(pdf::read_metadata(&p), Err(OpError::BadInput(_))));
    }
    let mut left = names(&d);
    left.retain(|n| !cases.iter().any(|c| c.0 == n) && n != "good.pdf");
    assert!(left.is_empty(), "left behind: {left:?}");
}

#[test]
fn a_truncated_pdf_never_panics_or_leaves_temp_files() {
    let d = scratch("truncated");
    let good = d.join("good.pdf");
    simple(&good, 4);
    let bytes = fs::read(&good).unwrap();
    for cut in [bytes.len() / 3, bytes.len() * 2 / 3, bytes.len() - 10] {
        let p = d.join(format!("cut {cut}.pdf"));
        fs::write(&p, &bytes[..cut]).unwrap();
        match convert(&p, Format::Jpg, 20) {
            Ok(out) => assert!(out.iter().all(|o| o.exists())),
            Err(OpError::BadInput(_)) => {}
            Err(e) => panic!("{e:?}"),
        }
    }
    assert!(names(&d).iter().all(|n| !n.starts_with('~')), "{:?}", names(&d));
}

#[test]
fn a_password_protected_pdf_is_refused_politely() {
    let d = scratch("locked");
    let input = d.join("locked.pdf");
    encrypted(&input, "secret");
    assert_eq!(bad_input(convert(&input, Format::Jpg, 30)), "This PDF is password-protected.");
    assert_eq!(bad_input(run(ToolId::Compress, std::slice::from_ref(&input), &Params::Compress(Default::default()))), "This PDF is password-protected.");
    assert!(matches!(pdf::page_count(&input), Err(OpError::BadInput(_))));
    assert_eq!(names(&d), ["locked.pdf"]);
}

#[test]
fn a_pdf_locked_only_against_editing_still_works_and_reports_encryption() {
    let d = scratch("ownerlocked");
    let input = d.join("restricted.pdf");
    encrypted(&input, "");
    assert_eq!(pdf::read_metadata(&input).unwrap()["Encrypted"], "Yes");
    let out = run(ToolId::Metadata, std::slice::from_ref(&input), &Params::Metadata(tools::Metadata { strip_all: true, ..Default::default() })).unwrap();
    assert_eq!(page_total(&out[0]), 2);
    assert!(page_texts(&out[0])[1].contains("Page 2 of 2"));
}

#[test]
fn split_each_page_makes_numbered_one_page_pdfs() {
    let d = scratch("split");
    let input = d.join("Page 001.pdf");
    simple(&input, 3);
    let out = run(ToolId::Split, std::slice::from_ref(&input), &Params::Split(tools::Split::EachPage)).unwrap();
    let folder = d.join("Page 001 Pages");
    assert_eq!(out, vec![folder.clone()]);
    assert_eq!(names(&folder), ["Page 001 01.pdf", "Page 001 02.pdf", "Page 001 03.pdf"]);
    assert!(page_texts(&folder.join("Page 001 02.pdf"))[0].contains("Page 2 of 3"));
    // one-shot from the wheel sends no split parameters
    let again = run(ToolId::Split, std::slice::from_ref(&input), &Params::Extract).unwrap();
    assert_eq!(again, vec![d.join("Page 001 Pages (2)")]);
}

#[test]
fn split_at_page_numbers_ignores_duplicates_and_impossible_pages() {
    let d = scratch("splitat");
    let input = d.join("ten.pdf");
    simple(&input, 10);
    let out = run(ToolId::Split, std::slice::from_ref(&input), &Params::Split(tools::Split::At { points: vec![8.0, 4.0, 4.4, 8.0, 0.0, 1.0, 99.0, f64::NAN] })).unwrap();
    let folder = &out[0];
    let counts: Vec<usize> = names(folder).iter().map(|n| page_total(&folder.join(n))).collect();
    assert_eq!(counts, [3, 4, 3]);
    assert!(page_texts(&folder.join("ten 02.pdf"))[0].contains("Page 4 of 10"));
}

#[test]
fn split_into_equal_parts_spreads_the_remainder() {
    let d = scratch("splitequal");
    let input = d.join("ten.pdf");
    simple(&input, 10);
    let folder = run(ToolId::Split, std::slice::from_ref(&input), &Params::Split(tools::Split::Equal { parts: 3 })).unwrap().remove(0);
    let counts: Vec<usize> = names(&folder).iter().map(|n| page_total(&folder.join(n))).collect();
    assert_eq!(counts, [4, 3, 3]);
    let folder = run(ToolId::Split, std::slice::from_ref(&input), &Params::Split(tools::Split::Equal { parts: 40 })).unwrap().remove(0);
    assert_eq!(names(&folder).len(), 10);
}

#[test]
fn splitting_a_one_page_pdf_or_at_nothing_is_refused() {
    let d = scratch("splitone");
    let one = d.join("one.pdf");
    let two = d.join("two.pdf");
    simple(&one, 1);
    simple(&two, 2);
    assert_eq!(bad_input(run(ToolId::Split, std::slice::from_ref(&one), &Params::Split(tools::Split::EachPage))), "This PDF has only one page.");
    assert!(matches!(run(ToolId::Split, std::slice::from_ref(&two), &Params::Split(tools::Split::At { points: vec![] })), Err(OpError::BadInput(_))));
    assert!(matches!(run(ToolId::Split, std::slice::from_ref(&two), &Params::Split(tools::Split::Equal { parts: 0 })), Err(OpError::BadInput(_))));
    assert_eq!(names(&d), ["one.pdf", "two.pdf"]);
}

#[test]
fn organize_reorders_rotates_duplicates_and_drops_pages() {
    let d = scratch("organize");
    let input = d.join("abcd.pdf");
    make_pdf(&input, &[pg(&["Alpha"]), pg(&["Bravo"]), pg(&["Charlie"]), Pg { w: A4.0, h: A4.1, rot: 90, lines: &["Delta"] }]);
    let pages = vec![
        PageRef { page: 3, rotate: 90 },
        PageRef { page: 0, rotate: 0 },
        PageRef { page: 0, rotate: 270 },
        PageRef { page: 2, rotate: 180 },
    ];
    let out = run(ToolId::Organize, std::slice::from_ref(&input), &Params::Organize(tools::Organize { pages })).unwrap();
    assert_eq!(out, vec![d.join("abcd Organized.pdf")]);
    let texts = page_texts(&out[0]);
    let first_words: Vec<&str> = texts.iter().map(|t| t.trim()).collect();
    assert_eq!(first_words, ["Delta", "Alpha", "Alpha", "Charlie"]);
    let sizes: Vec<(f64, f64)> = (0..4).map(|i| pdf::page_size(&out[0], i).unwrap()).collect();
    assert_eq!(sizes, [(595.0, 842.0), (595.0, 842.0), (842.0, 595.0), (595.0, 842.0)]);
}

#[test]
fn organize_refuses_missing_pages_odd_angles_and_empty_lists() {
    let d = scratch("organizebad");
    let input = d.join("two.pdf");
    simple(&input, 2);
    let org = |pages: Vec<PageRef>| run(ToolId::Organize, std::slice::from_ref(&input), &Params::Organize(tools::Organize { pages }));
    assert_eq!(bad_input(org(vec![PageRef { page: 2, rotate: 0 }])), "This PDF has no page 3.");
    assert!(matches!(org(vec![PageRef { page: 0, rotate: 45 }]), Err(OpError::BadInput(_))));
    assert!(matches!(org(vec![]), Err(OpError::BadInput(_))));
    assert!(matches!(run(ToolId::Organize, std::slice::from_ref(&input), &Params::Extract), Err(OpError::BadInput(_))));
    assert_eq!(names(&d), ["two.pdf"]);
}

#[test]
fn merge_keeps_every_page_in_the_chosen_order_including_repeats() {
    let d = scratch("merge");
    let a = d.join("α first.pdf");
    let b = d.join("b (copy).pdf");
    let c = d.join("مستند.pdf");
    make_pdf(&a, &[pg(&["A1"])]);
    make_pdf(&b, &[pg(&["B1"]), pg(&["B2"])]);
    make_pdf(&c, &[pg(&["C1"]), pg(&["C2"]), pg(&["C3"])]);
    let order = vec![c.clone(), a.clone(), b.clone(), a.clone()];
    let out = run(ToolId::Merge, &[a.clone(), b.clone(), c.clone()], &Params::Merge(tools::Merge { order })).unwrap();
    assert_eq!(out, vec![d.join("مستند Merged.pdf")]);
    let texts: Vec<String> = page_texts(&out[0]).iter().map(|t| t.trim().to_string()).collect();
    assert_eq!(texts, ["C1", "C2", "C3", "A1", "B1", "B2", "A1"]);
    let plain = run(ToolId::Merge, &[a.clone(), b.clone()], &Params::Extract).unwrap();
    assert_eq!(plain, vec![d.join("α first Merged.pdf")]);
    assert_eq!(page_total(&plain[0]), 3);
}

#[test]
fn merging_forty_files_at_once_works() {
    let d = scratch("mergemany");
    let files: Vec<PathBuf> = (0..40)
        .map(|i| {
            let p = d.join(format!("part {i:02}.pdf"));
            simple(&p, 1 + i % 3);
            p
        })
        .collect();
    let out = run(ToolId::Merge, &files, &Params::Merge(Default::default())).unwrap();
    assert_eq!(page_total(&out[0]), (0..40).map(|i| 1 + i % 3).sum::<usize>());
}

#[test]
fn merge_names_the_file_that_is_password_protected_and_leaves_nothing() {
    let d = scratch("mergelocked");
    let a = d.join("open.pdf");
    let b = d.join("locked.pdf");
    simple(&a, 1);
    encrypted(&b, "pw");
    assert_eq!(bad_input(run(ToolId::Merge, &[a.clone(), b.clone()], &Params::Extract)), "locked.pdf: This PDF is password-protected.");
    assert!(matches!(run(ToolId::Merge, std::slice::from_ref(&a), &Params::Extract), Err(OpError::BadInput(_))));
    assert_eq!(names(&d), ["locked.pdf", "open.pdf"]);
}

#[test]
fn find_text_finds_every_match_case_insensitively_even_across_words() {
    let d = scratch("find");
    let input = d.join("invoice.pdf");
    make_pdf(&input, &[pg(&["Invoice 42", "INVOICE total due", "nothing here"]), pg(&[]), pg(&["see invoice total due"])]);
    let hits = pdf::find_text(&input, "invoice").unwrap();
    assert_eq!(hits.iter().map(|h| h.0).collect::<Vec<_>>(), [0, 0, 2]);
    let phrase = pdf::find_text(&input, "Total Due").unwrap();
    assert_eq!(phrase.len(), 2, "one rect per match, not per word");
    let (_, r) = phrase[0];
    assert!(r.w > 60.0 && r.h > 8.0 && r.h < 40.0, "{r:?}");
    assert!((r.y - (60.0 + 28.0 - 18.0)).abs() < 12.0, "measured from the top: {r:?}");
    assert!(pdf::find_text(&input, "   ").unwrap().is_empty());
    assert!(pdf::find_text(&input, "absent").unwrap().is_empty());
}

#[test]
fn find_text_on_rotated_pages_points_at_the_drawn_words() {
    let d = scratch("findrot");
    let input = d.join("turned.pdf");
    let pages: Vec<Pg> = [0, 90, 180, 270].iter().map(|&rot| Pg { w: A4.0, h: A4.1, rot, lines: &["Find me please"] }).collect();
    make_pdf(&input, &pages);
    let hits = pdf::find_text(&input, "find me").unwrap();
    assert_eq!(hits.len(), 4);
    for (page, r) in hits {
        let (w, h) = pdf::page_size(&input, page).unwrap();
        assert!(r.x >= 0.0 && r.y >= 0.0 && r.x + r.w <= w && r.y + r.h <= h, "page {page}: {r:?}");
        let png = pdf::render_page(&input, page, 842).unwrap();
        assert!(dark_inside(&png, r, 842.0 / w.max(h)) > 20, "page {page}: no ink inside {r:?}");
    }
}

#[test]
fn render_page_is_cached_until_the_file_changes_and_fits_max_side() {
    let d = scratch("render");
    let input = d.join("preview 预览.pdf");
    make_pdf(&input, &[pg(&["one"]), Pg { w: A4.1, h: A4.0, rot: 0, lines: &["two"] }]);
    let a = pdf::render_page(&input, 1, 400).unwrap();
    let (w, h) = image::open(&a).unwrap().dimensions();
    assert!(w == 400 && (282..=283).contains(&h), "{w}x{h}");
    assert_eq!(pdf::render_page(&input, 1, 400).unwrap(), a);
    assert_ne!(pdf::render_page(&input, 0, 400).unwrap(), a);
    assert_ne!(pdf::render_page(&input, 1, 200).unwrap(), a);
    std::thread::sleep(std::time::Duration::from_millis(20));
    make_pdf(&input, &[pg(&["changed"]), pg(&["two"])]);
    assert_ne!(pdf::render_page(&input, 1, 400).unwrap(), a);
    assert!(matches!(pdf::render_page(&input, 9, 400), Err(OpError::BadInput(_))));
}

#[test]
fn read_metadata_lists_info_fields_and_document_facts() {
    let d = scratch("meta");
    let input = d.join("m.pdf");
    let mut doc = plain_doc("Hello");
    let info = doc.add_object(dictionary! {
        "Title" => lopdf::text_string("Rapport annuel — 年度报告 😀"),
        "Author" => Object::string_literal("Jane Doe"),
        "CreationDate" => Object::string_literal("D:20240531143000+02'00'"),
        "ModDate" => Object::string_literal("D:20250101000000Z"),
    });
    doc.trailer.set("Info", info);
    doc.save(&input).unwrap();
    let m = pdf::read_metadata(&input).unwrap();
    assert_eq!(m["Title"], "Rapport annuel — 年度报告 😀");
    assert_eq!(m["Author"], "Jane Doe");
    assert_eq!(m["Subject"], "");
    assert_eq!(m["Created"], "2024-05-31 14:30:00 +02:00");
    assert_eq!(m["Modified"], "2025-01-01 00:00:00 UTC");
    assert_eq!(m["Pages"], "1");
    assert_eq!(m["Page size"], "612 × 792 pt (Letter)");
    assert_eq!(m["PDF version"], "1.5");
    assert_eq!(m["Encrypted"], "No");
}

#[test]
fn metadata_strip_all_removes_the_info_dictionary_and_xmp() {
    let d = scratch("strip");
    let input = d.join("cv.pdf");
    let mut doc = plain_doc("Hello");
    let info = doc.add_object(dictionary! { "Title" => Object::string_literal("SecretTitle"), "Author" => Object::string_literal("Somebody") });
    doc.trailer.set("Info", info);
    let xmp = doc.add_object(Stream::new(dictionary! { "Type" => "Metadata", "Subtype" => "XML" }, b"<x:xmpmeta>SecretTitle</x:xmpmeta>".to_vec()));
    let root = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
    doc.get_dictionary_mut(root).unwrap().set("Metadata", xmp);
    doc.save(&input).unwrap();
    let out = run(ToolId::Metadata, std::slice::from_ref(&input), &Params::Metadata(tools::Metadata { strip_all: true, ..Default::default() })).unwrap();
    assert_eq!(out, vec![d.join("cv No Metadata.pdf")]);
    let bytes = fs::read(&out[0]).unwrap();
    assert!(!bytes.windows(11).any(|w| w == b"SecretTitle"));
    assert!(!bytes.windows(8).any(|w| w == b"Somebody"));
    let m = pdf::read_metadata(&out[0]).unwrap();
    assert_eq!((m["Title"].as_str(), m["Author"].as_str()), ("", ""));
    assert!(page_texts(&out[0])[0].contains("Hello"));
}

#[test]
fn metadata_set_edits_fields_and_blank_values_remove_them() {
    let d = scratch("setmeta");
    let input = d.join("doc.pdf");
    let mut doc = plain_doc("Hello");
    let info = doc.add_object(dictionary! { "Title" => Object::string_literal("Old"), "Author" => Object::string_literal("Remove Me") });
    doc.trailer.set("Info", info);
    doc.save(&input).unwrap();
    let set: BTreeMap<String, String> = [
        ("Title", "التقرير 😀 报告"),
        ("Author", "   "),
        ("Keywords", "a, a, b"),
        ("Created", "2024-05-31 14:30 +02:00"),
        ("Modified", "2023-12-24"),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    let out = run(ToolId::Metadata, std::slice::from_ref(&input), &Params::Metadata(tools::Metadata { set, ..Default::default() })).unwrap();
    assert_eq!(out, vec![d.join("doc Edited.pdf")]);
    let m = pdf::read_metadata(&out[0]).unwrap();
    assert_eq!(m["Title"], "التقرير 😀 报告");
    assert_eq!(m["Author"], "");
    assert_eq!(m["Keywords"], "a, a, b");
    assert_eq!(m["Created"], "2024-05-31 14:30:00 +02:00");
    assert_eq!(m["Modified"], "2023-12-24 00:00:00");
    let again = |k: &str, v: &str| {
        let set = BTreeMap::from([(k.to_string(), v.to_string())]);
        run(ToolId::Metadata, std::slice::from_ref(&input), &Params::Metadata(tools::Metadata { set, ..Default::default() }))
    };
    assert!(matches!(again("Created", "next tuesday"), Err(OpError::BadInput(_))));
    assert!(matches!(again("Created", "2024-13-40"), Err(OpError::BadInput(_))));
    assert_eq!(bad_input(again("Pages", "3")), "Pages can't be changed in a PDF.");
    assert!(matches!(run(ToolId::Metadata, std::slice::from_ref(&input), &Params::Metadata(Default::default())), Err(OpError::BadInput(_))));
}

fn compress(input: &Path, squeeze: Squeeze) -> Result<Vec<PathBuf>, OpError> {
    run(ToolId::Compress, &[input.to_path_buf()], &Params::Compress(tools::Compress { squeeze, ..Default::default() }))
}

fn image_widths(path: &Path) -> Vec<i64> {
    let doc = lopdf::Document::load(path).unwrap();
    let mut w: Vec<i64> = doc
        .objects
        .values()
        .filter_map(|o| o.as_stream().ok())
        .filter(|s| s.dict.get(b"Subtype").and_then(Object::as_name).is_ok_and(|n| n == b"Image"))
        .map(|s| s.dict.get(b"Width").unwrap().as_i64().unwrap())
        .collect();
    w.sort();
    w
}

#[test]
fn compress_downsamples_big_images_and_keeps_the_text() {
    let d = scratch("compress");
    let input = d.join("report.pdf");
    photo_pdf(&input);
    let before = fs::metadata(&input).unwrap().len();
    let out = compress(&input, Squeeze::Level { level: Level::Medium }).unwrap();
    assert_eq!(out, vec![d.join("report Compressed.pdf")]);
    let after = fs::metadata(&out[0]).unwrap().len();
    assert!(after * 3 < before, "{before} -> {after}");
    // the photo is drawn 3 inches wide and the flate image 2 inches (inside a form): 150 DPI
    assert_eq!(image_widths(&out[0]), [300, 450]);
    assert!(page_texts(&out[0])[0].contains("Quarterly report"));
    assert_eq!(bad_input(compress(&out[0], Squeeze::Level { level: Level::Medium })), "This PDF is already as small as it gets.");
}

#[test]
fn stronger_levels_and_size_targets_give_smaller_files() {
    let d = scratch("levels");
    let input = d.join("photos.pdf");
    photo_pdf(&input);
    let size = |r: Result<Vec<PathBuf>, OpError>| fs::metadata(&r.unwrap()[0]).unwrap().len();
    let light = size(compress(&input, Squeeze::Level { level: Level::Light }));
    let strong = size(compress(&input, Squeeze::Level { level: Level::Strong }));
    assert!(strong < light, "{light} vs {strong}");
    let target = strong / 1024 + 2;
    assert!(size(compress(&input, Squeeze::TargetKb { kb: target })) <= target * 1024);
    let half = fs::metadata(&input).unwrap().len() / 2;
    assert!(size(compress(&input, Squeeze::Percent { percent: 50 })) <= half);
    let shrunk = run(ToolId::Compress, std::slice::from_ref(&input), &Params::Compress(tools::Compress { max_side: Some(100), ..Default::default() })).unwrap();
    assert!(image_widths(&shrunk[0]).iter().all(|w| *w <= 100));
}

#[test]
fn redact_burns_matched_words_and_areas_into_an_image() {
    let d = scratch("redact");
    let input = d.join("statement.pdf");
    make_pdf(&input, &[pg(&["Account SECRET-1234", "balance 99"]), pg(&["public page"]), Pg { w: A4.0, h: A4.1, rot: 90, lines: &["turned page"] }]);
    let params = tools::RedactPdf {
        areas: vec![(2, Rect { x: 10.0, y: 10.0, w: 100.0, h: 50.0 }), (1, Rect { x: 0.0, y: 0.0, w: 0.0, h: 10.0 })],
        terms: vec!["secret".into(), "Secret".into(), " ".into()],
        color: Color { r: 255, g: 0, b: 0, a: 0 },
    };
    let out = run(ToolId::Redact, std::slice::from_ref(&input), &Params::RedactPdf(params)).unwrap();
    assert_eq!(out, vec![d.join("statement Redacted.pdf")]);
    let texts = page_texts(&out[0]);
    assert!(texts[0].trim().is_empty(), "page 1 is now a picture: {:?}", texts[0]);
    assert!(texts[1].contains("public page"), "untouched pages stay text");
    assert!(texts[2].trim().is_empty());
    assert!(pdf::find_text(&out[0], "secret").unwrap().is_empty());
    assert_eq!(pdf::page_size(&out[0], 2).unwrap(), (842.0, 595.0));
    let png = pdf::render_page(&out[0], 2, 842).unwrap();
    let px = image::open(&png).unwrap().to_rgb8();
    assert_eq!(px.get_pixel(50, 30).0, [255, 0, 0], "box painted opaque in the chosen colour");
    let raw = fs::read(&out[0]).unwrap();
    assert!(!raw.windows(6).any(|w| w.eq_ignore_ascii_case(b"secret")));
    let (_, word) = pdf::find_text(&input, "secret").unwrap()[0];
    let taller = Rect { y: word.y - 2.0, h: word.h + 4.0, ..word };
    let page1 = pdf::render_page(&out[0], 0, 1684).unwrap();
    assert_eq!(dark_inside(&page1, taller, 2.0), 0, "no glyph edges peek out of the box");
    assert!(dark_inside(&page1, Rect { x: 40.0, y: 70.0, w: 200.0, h: 30.0 }, 2.0) > 50, "the next line is still visible");
}

#[test]
fn redacting_a_page_also_removes_its_form_field_values() {
    let d = scratch("redactform");
    let input = d.join("form.pdf");
    let mut doc = plain_doc("Name field below");
    let page = *doc.get_pages().get(&1).unwrap();
    let widget = doc.add_object(dictionary! {
        "Type" => "Annot", "Subtype" => "Widget", "FT" => "Tx", "T" => Object::string_literal("name"),
        "V" => Object::string_literal("TopSecretValue"), "Rect" => vec![72.into(), 600.into(), 300.into(), 630.into()], "P" => page,
    });
    doc.get_dictionary_mut(page).unwrap().set("Annots", vec![widget.into()]);
    let form = doc.add_object(dictionary! { "Fields" => vec![widget.into()] });
    let root = doc.trailer.get(b"Root").unwrap().as_reference().unwrap();
    doc.get_dictionary_mut(root).unwrap().set("AcroForm", form);
    doc.save(&input).unwrap();
    let params = tools::RedactPdf { areas: vec![(0, Rect { x: 0.0, y: 0.0, w: 50.0, h: 50.0 })], ..Default::default() };
    let out = run(ToolId::Redact, std::slice::from_ref(&input), &Params::RedactPdf(params)).unwrap();
    let raw = fs::read(&out[0]).unwrap();
    assert!(!raw.windows(14).any(|w| w == b"TopSecretValue"));
    assert!(!raw.windows(16).any(|w| w == b"Name field below"));
}

#[test]
fn redact_with_nothing_to_hide_is_refused() {
    let d = scratch("redactnothing");
    let input = d.join("plain.pdf");
    simple(&input, 2);
    let r = |p: tools::RedactPdf| run(ToolId::Redact, std::slice::from_ref(&input), &Params::RedactPdf(p));
    assert_eq!(bad_input(r(Default::default())), "Mark at least one area to redact.");
    assert_eq!(bad_input(r(tools::RedactPdf { terms: vec!["zebra".into()], ..Default::default() })), "None of those words appear in this PDF.");
    assert_eq!(bad_input(r(tools::RedactPdf { areas: vec![(5, Rect { x: 0.0, y: 0.0, w: 9.0, h: 9.0 })], ..Default::default() })), "This PDF has no page 6.");
    assert_eq!(names(&d), ["plain.pdf"]);
}

#[test]
fn cancelling_halfway_leaves_nothing_behind() {
    let d = scratch("cancel");
    let input = d.join("many.pdf");
    simple(&input, 12);
    let cancel = CancelAfter { left: AtomicI32::new(4), hit: AtomicBool::new(false) };
    let ctx = Ctx { progress: &cancel, prefs: &prefs(20) };
    assert!(matches!(pdf::convert(&input, Format::Png, &ctx), Err(OpError::Cancelled)));
    let cancel = CancelAfter { left: AtomicI32::new(3), hit: AtomicBool::new(false) };
    let ctx = Ctx { progress: &cancel, prefs: &prefs(20) };
    assert!(matches!(pdf::tool(ToolId::Split, std::slice::from_ref(&input), &Params::Split(tools::Split::EachPage), &ctx), Err(OpError::Cancelled)));
    assert_eq!(names(&d), ["many.pdf"]);
}

#[test]
fn long_names_with_dots_spaces_and_emoji_work() {
    let d = scratch("longname");
    let stem = format!("Ünïcödé 😀 report.v2 [draft] (final) {}", "x".repeat(200));
    let input = d.join(format!("{stem}.pdf"));
    simple(&input, 2);
    let out = run(ToolId::Split, std::slice::from_ref(&input), &Params::Split(tools::Split::EachPage)).unwrap();
    assert_eq!(names(&out[0]), [format!("{stem} 01.pdf"), format!("{stem} 02.pdf")]);
    let short = d.join("a.b.c v1.0 (2) [x].pdf");
    simple(&short, 1);
    assert_eq!(convert(&short, Format::Txt, 72).unwrap(), vec![d.join("a.b.c v1.0 (2) [x].txt")]);
}

#[test]
fn tools_that_pdfs_do_not_have_are_unsupported() {
    let d = scratch("unsupported");
    let input = d.join("a.pdf");
    simple(&input, 1);
    assert!(matches!(run(ToolId::Trim, std::slice::from_ref(&input), &Params::Extract), Err(OpError::Unsupported(_))));
    assert!(matches!(convert(&input, Format::Mp3, 72), Err(OpError::Unsupported(_))));
}
