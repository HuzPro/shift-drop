mod image_common;

use std::path::PathBuf;
use std::sync::Mutex;

use image_common::*;
use shiftdrop::catalog::{Format, ToolId};
use shiftdrop::image;
use shiftdrop::ops::OpError;
use shiftdrop::tools::{Annotate, Color, Mark, Metadata, Params};

/// Big jobs in this file take turns so they don't stack up in memory.
static HEAVY: Mutex<()> = Mutex::new(());

const SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100" viewBox="0 0 200 100">
  <rect x="0" y="0" width="100" height="100" fill="#ff0000"/>
  <circle cx="150" cy="50" r="40" fill="#0000ff" fill-opacity="0.5"/>
  <text x="10" y="90" font-family="Segoe UI" font-size="20" fill="#000">Hi ü</text>
</svg>"##;

fn convert(p: &std::path::Path, to: Format) -> Result<PathBuf, OpError> {
    with_ctx(|ctx| image::convert(p, to, ctx)).map(|mut v| v.remove(0))
}

#[test]
fn an_svg_renders_at_least_1024_pixels_on_its_long_side_with_text_and_transparency() {
    let d = scratch("svg");
    let src = d.join("logo.svg");
    std::fs::write(&src, SVG).unwrap();
    assert_eq!(image::dimensions(&src).unwrap(), (1024, 512));
    let out = convert(&src, Format::Png).unwrap();
    let img = decode(&out).unwrap();
    assert_eq!((img.w, img.h), (1024, 512));
    assert_eq!(img.at(100, 100), [0, 0, 255, 255], "red square");
    assert_eq!(img.at(1000, 10)[3], 0, "outside the circle is transparent");
    assert!((100..140).contains(&img.at(768, 256)[3]), "half-transparent circle");
    let dark = (50..250).flat_map(|x| (380..470).map(move |y| (x, y))).filter(|&(x, y)| img.at(x, y)[0] < 60 && img.at(x, y)[2] < 60).count();
    assert!(dark > 200, "the text was rendered ({dark} dark pixels)");
}

#[test]
fn an_svg_converts_to_every_format_the_wheel_offers() {
    let d = scratch("svg-all");
    let src = d.join("icon.svg");
    std::fs::write(&src, SVG).unwrap();
    for to in [Format::Png, Format::Jpg, Format::Webp, Format::Pdf, Format::Ico] {
        if to == Format::Webp && shiftdrop::deps::ffmpeg().is_none() {
            continue;
        }
        let out = convert(&src, to).unwrap();
        assert_eq!(out, d.join(format!("icon.{}", to.ext())));
    }
}

#[test]
fn a_big_svg_is_not_scaled_up_and_a_broken_one_is_refused() {
    let d = scratch("svg-edge");
    let big = d.join("poster.svg");
    std::fs::write(&big, r#"<svg xmlns="http://www.w3.org/2000/svg" width="3000" height="1000"><rect width="3000" height="1000" fill="green"/></svg>"#).unwrap();
    assert_eq!(image::dimensions(&big).unwrap(), (3000, 1000));
    for (name, body) in [("cut.svg", &SVG[..60]), ("text.svg", "hello"), ("empty.svg", "")] {
        std::fs::write(d.join(name), body).unwrap();
        assert!(matches!(convert(&d.join(name), Format::Png), Err(OpError::BadInput(_))), "{name}");
    }
}

#[test]
fn webp_and_avif_keep_transparency() {
    if shiftdrop::deps::ffmpeg().is_none() {
        eprintln!("skipped: no ffmpeg");
        return;
    }
    let d = scratch("modern");
    let src = write_png(&d.join("sticker.png"), 65, 33, |x, _| if x < 32 { [0, 200, 0, 255] } else { [0, 0, 0, 0] });
    for to in [Format::Webp, Format::Avif] {
        let out = convert(&src, to).unwrap();
        if to == Format::Avif && image::dimensions(&out).is_ok() {
            // Windows' own AVIF decoder drops the alpha plane; ShiftDrop reads it back anyway
            let back = decode(&convert(&out, Format::Png).unwrap()).unwrap();
            assert!(back.at(10, 10)[3] > 240 && back.at(55, 10)[3] < 15, "transparency survives AVIF and back");
        }
        let Some(img) = decode(&out) else {
            eprintln!("skipped reading {to:?} back: no decoder on this PC");
            continue;
        };
        assert_eq!((img.w, img.h), (65, 33), "{to:?}");
        assert!(img.at(10, 10)[3] > 240 && img.at(10, 10)[1] > 150, "{to:?} opaque green kept");
        if to == Format::Webp {
            assert!(img.at(55, 10)[3] < 15, "transparent kept, got {:?}", img.at(55, 10));
        }
    }
}

#[test]
fn cancelling_a_slow_avif_stops_ffmpeg_and_leaves_nothing_behind() {
    if shiftdrop::deps::ffmpeg().is_none() {
        eprintln!("skipped: no ffmpeg");
        return;
    }
    let _turn = HEAVY.lock();
    let d = scratch("avif-cancel");
    let src = write_png(&d.join("big.png"), 4000, 3000, |x, y| [((x * 7) ^ (y * 3)) as u8, (x / 9) as u8, (y / 7) as u8, 255]);
    let t = shiftdrop::ops::Tracker::default();
    let p = shiftdrop::settings::Prefs { avif_quality: 95, ..Default::default() };
    let cancelled_at = Mutex::new(None);
    let r = std::thread::scope(|s| {
        s.spawn(|| {
            // wait until ffmpeg is running, give it a moment, then cancel
            while t.fraction() < 0.5 {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            std::thread::sleep(std::time::Duration::from_millis(400));
            *cancelled_at.lock().unwrap() = Some(std::time::Instant::now());
            t.cancel();
        });
        image::convert(&src, Format::Avif, &shiftdrop::ops::Ctx { progress: &t, prefs: &p })
    });
    assert!(matches!(r, Err(OpError::Cancelled)), "{r:?}");
    let waited = cancelled_at.lock().unwrap().unwrap().elapsed();
    assert!(waited.as_millis() < 1500, "ffmpeg was stopped promptly, took {waited:?}");
    assert_eq!(files_in(&d), ["big.png"]);
}

#[test]
fn heic_round_trips_when_this_pc_can_write_it() {
    if !image::heic_encoder_available() {
        eprintln!("skipped: no HEIF encoder on this PC");
        return;
    }
    let d = scratch("heic");
    let src = write_jpeg(
        &d.join("IMG 1.jpg"),
        321,
        241,
        photo,
        &[Tag::Str("/app1/ifd/gps/{ushort=1}", "N"), Tag::Rationals("/app1/ifd/gps/{ushort=2}", vec![(51, 1), (30, 1), (0, 1)])],
    );
    let heic = convert(&src, Format::Heic).unwrap();
    assert_eq!(heic, d.join("IMG 1.heic"));
    assert_eq!(&std::fs::read(&heic).unwrap()[4..8], b"ftyp");
    assert_eq!(image::dimensions(&heic).unwrap(), (321, 241));
    let back = convert(&heic, Format::Png).unwrap();
    assert!(diff(&decode(&back).unwrap(), &decode(&src).unwrap()) < 12.0);
    assert!(image::read_metadata(&heic).unwrap().contains_key("GPS latitude"));
    let out = with_ctx(|ctx| image::tool(ToolId::Metadata, std::slice::from_ref(&heic), &Params::Metadata(Metadata { strip_location: true, ..Default::default() }), ctx)).unwrap().remove(0);
    assert!(!image::read_metadata(&out).unwrap().contains_key("GPS latitude"));
    assert!(decode(&out).is_some(), "still a valid HEIC");
}

/// Child boxes of an ISO-BMFF box body: (type, start, end).
fn boxes(b: &[u8], from: usize, to: usize) -> Vec<([u8; 4], usize, usize)> {
    let mut v = vec![];
    let mut i = from;
    while i + 8 <= to {
        let size = u32::from_be_bytes(b[i..i + 4].try_into().unwrap()) as usize;
        let size = if size == 0 { to - i } else { size };
        v.push((b[i + 4..i + 8].try_into().unwrap(), i, i + size));
        i += size;
    }
    v
}

fn find(list: &[([u8; 4], usize, usize)], kind: &[u8; 4]) -> (usize, usize) {
    list.iter().find(|(k, ..)| k == kind).map(|(_, s, e)| (*s, *e)).unwrap()
}

fn grow(b: &mut [u8], at: usize, by: usize) {
    let size = u32::from_be_bytes(b[at..at + 4].try_into().unwrap()) as usize + by;
    b[at..at + 4].copy_from_slice(&(size as u32).to_be_bytes());
}

fn read_n(b: &[u8], at: usize, n: usize) -> u64 {
    b[at..at + n].iter().fold(0, |a, &x| a << 8 | x as u64)
}

fn write_n(b: &mut [u8], at: usize, n: usize, v: u64) {
    for k in 0..n {
        b[at + k] = (v >> (8 * (n - 1 - k))) as u8;
    }
}

/// Adds an `irot` (rotate 90° clockwise to view, like EXIF orientation 6) to a HEIC's primary
/// image, the way phones store portrait photos.
fn rotate_heic(b: &[u8]) -> Vec<u8> {
    let mut b = b.to_vec();
    let top = boxes(&b, 0, b.len());
    let (meta, meta_end) = find(&top, b"meta");
    let kids = boxes(&b, meta + 12, meta_end);
    let (pitm, _) = find(&kids, b"pitm");
    let primary = read_n(&b, pitm + 12, 2);
    let (iprp, iprp_end) = find(&kids, b"iprp");
    let props = boxes(&b, iprp + 8, iprp_end);
    let (ipco, ipco_end) = find(&props, b"ipco");
    let (ipma, _) = find(&props, b"ipma");
    let index = boxes(&b, ipco + 8, ipco_end).len() as u64 + 1;
    let (version, flags) = (b[ipma + 8], b[ipma + 11]);
    let wide = flags & 1 == 1;
    let id_len = if version < 1 { 2 } else { 4 };
    let mut at = ipma + 16;
    let mut insert_at = 0;
    for _ in 0..read_n(&b, ipma + 12, 4) {
        let id = read_n(&b, at, id_len);
        let count = b[at + id_len] as usize;
        let next = at + id_len + 1 + count * if wide { 2 } else { 1 };
        if id == primary {
            b[at + id_len] += 1;
            insert_at = next;
        }
        at = next;
    }
    let assoc: Vec<u8> = if wide { (0x8000 | index as u16).to_be_bytes().to_vec() } else { vec![0x80 | index as u8] };
    let irot = [0, 0, 0, 9, b'i', b'r', b'o', b't', 3];
    let added = irot.len() + assoc.len();
    // item data sits after the meta box, so every file offset in iloc moves by `added`
    let (iloc, _) = find(&kids, b"iloc");
    let v = b[iloc + 8];
    let (off_size, len_size, base_size) = ((b[iloc + 12] >> 4) as usize, (b[iloc + 12] & 15) as usize, (b[iloc + 13] >> 4) as usize);
    let index_size = if v == 1 || v == 2 { (b[iloc + 13] & 15) as usize } else { 0 };
    let (count_len, item_len) = if v < 2 { (2, 2) } else { (4, 4) };
    let mut at = iloc + 14;
    let items = read_n(&b, at, count_len);
    at += count_len;
    for _ in 0..items {
        at += item_len;
        let method = if v == 1 || v == 2 { let m = read_n(&b, at, 2) & 15; at += 2; m } else { 0 };
        at += 2;
        let base_at = at;
        at += base_size;
        let extents = read_n(&b, at, 2);
        at += 2;
        for _ in 0..extents {
            at += index_size;
            if method == 0 && base_size == 0 {
                let o = read_n(&b, at, off_size);
                write_n(&mut b, at, off_size, o + added as u64);
            }
            at += off_size + len_size;
        }
        if method == 0 && base_size > 0 {
            let o = read_n(&b, base_at, base_size);
            write_n(&mut b, base_at, base_size, o + added as u64);
        }
    }
    grow(&mut b, meta, added);
    grow(&mut b, iprp, added);
    grow(&mut b, ipco, irot.len());
    grow(&mut b, ipma, assoc.len());
    let mut out = b[..ipco_end].to_vec();
    out.extend(irot);
    out.extend(&b[ipco_end..insert_at]);
    out.extend(assoc);
    out.extend(&b[insert_at..]);
    out
}

#[test]
fn a_heic_stored_sideways_comes_out_upright() {
    if !image::heic_encoder_available() {
        eprintln!("skipped: no HEIF encoder on this PC");
        return;
    }
    let d = scratch("heic-rotated");
    let png = write_png(&d.join("side.png"), 40, 20, |x, _| if x < 20 { [255, 0, 0, 255] } else { [0, 0, 255, 255] });
    let heic = convert(&png, Format::Heic).unwrap();
    let rotated = d.join("portrait.heic");
    std::fs::write(&rotated, rotate_heic(&std::fs::read(&heic).unwrap())).unwrap();
    let stored = decode(&rotated).unwrap();
    eprintln!("WIC hands out the HEIC as {}x{} before ShiftDrop turns it", stored.w, stored.h);
    assert_eq!(image::dimensions(&rotated).unwrap(), (20, 40));
    let img = decode(&convert(&rotated, Format::Png).unwrap()).unwrap();
    assert_eq!((img.w, img.h), (20, 40));
    let [b, _, r, _] = img.at(10, 5);
    assert!(r > 200 && b < 80, "red, the stored left half, is now on top");
}

#[test]
fn a_cut_out_keeps_the_subject_and_clears_the_background_for_each_file() {
    if !image::cutout_available() {
        eprintln!("skipped: no ONNX Runtime or cut-out model");
        return;
    }
    let _turn = HEAVY.lock();
    let d = scratch("cutout");
    let ball = |x: u32, y: u32| {
        let (dx, dy) = (x as i32 - 200, y as i32 - 150);
        if dx * dx + dy * dy < 90 * 90 { [230, 40, 30, 255] } else { [40, 120, 220, 255] }
    };
    let a = write_png(&d.join("ball.png"), 400, 300, ball);
    let b = write_jpeg(&d.join("ball 2.jpg"), 400, 300, ball, &[]);
    let outs = with_ctx(|ctx| image::tool(ToolId::CutOut, &[a, b], &Params::CutOut, ctx)).unwrap();
    assert_eq!(outs, [d.join("ball Cutout.png"), d.join("ball 2 Cutout.png")]);
    for o in outs {
        let img = decode(&o).unwrap();
        assert_eq!((img.w, img.h), (400, 300));
        assert!(img.at(200, 150)[3] > 200, "the ball stays");
        assert!(img.at(10, 10)[3] < 40, "the background goes");
    }
}

#[test]
fn a_preview_is_made_once_and_remade_when_the_file_changes() {
    let d = scratch("preview");
    let src = write_png(&d.join("p.png"), 3000, 2000, photo);
    let p1 = image::preview(&src, 800).unwrap();
    assert!(is_jpeg(&p1), "opaque previews are JPEG");
    let img = decode(&p1).unwrap();
    assert_eq!((img.w, img.h), (800, 533));
    assert_eq!(image::preview(&src, 800).unwrap(), p1, "cached");
    std::thread::sleep(std::time::Duration::from_millis(20));
    write_png(&src, 300, 200, |_, _| [0, 0, 0, 0]);
    let p2 = image::preview(&src, 800).unwrap();
    assert_ne!(p2, p1);
    assert!(is_png(&p2), "transparent previews are PNG");
    assert_eq!(decode(&p2).unwrap().w, 300, "never scaled up");
}

#[test]
fn ocr_finds_printed_words_where_they_are() {
    let d = scratch("ocr");
    let src = write_png(&d.join("note.png"), 900, 300, |_, _| [255, 255, 255, 255]);
    let marks = vec![Mark::Text { at: (100.0, 100.0), text: "INVOICE 2026".into(), size: 64.0, color: Color::default(), background: None }];
    let page = with_ctx(|ctx| image::tool(ToolId::Annotate, &[src], &Params::Annotate(Annotate { marks }), ctx)).unwrap().remove(0);
    let words = image::detect_text(&page).unwrap();
    if words.is_empty() {
        eprintln!("skipped: no OCR language on this PC");
        return;
    }
    let (_, r) = words.iter().find(|(w, _)| w.contains("INVOICE")).unwrap_or_else(|| panic!("{words:?}"));
    assert!((80.0..140.0).contains(&r.x) && (90.0..150.0).contains(&r.y), "{r:?}");
}

#[test]
fn face_detection_on_a_picture_without_faces_is_an_empty_list() {
    let d = scratch("faces");
    let src = write_png(&d.join("wall.png"), 640, 480, photo);
    assert!(image::detect_faces(&src).unwrap().is_empty());
}

#[test]
fn a_50_megapixel_photo_converts_to_jpg() {
    let _turn = HEAVY.lock();
    let d = scratch("huge");
    let src = write_png(&d.join("big.png"), 8660, 5774, photo);
    let out = convert(&src, Format::Jpg).unwrap();
    assert_eq!(image::dimensions(&out).unwrap(), (8660, 5774));
}
