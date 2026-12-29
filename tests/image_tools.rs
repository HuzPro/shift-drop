mod image_common;

use std::path::{Path, PathBuf};

use image_common::*;
use shiftdrop::catalog::{Format, ToolId};
use shiftdrop::image;
use shiftdrop::ops::OpError;
use shiftdrop::tools::*;

fn run(tool: ToolId, inputs: &[PathBuf], p: Params) -> Result<Vec<PathBuf>, OpError> {
    with_ctx(|ctx| image::tool(tool, inputs, &p, ctx))
}

fn one(tool: ToolId, input: &Path, p: Params) -> PathBuf {
    run(tool, &[input.to_path_buf()], p).unwrap().remove(0)
}

fn squeeze(s: Squeeze) -> Params {
    Params::Compress(Compress { squeeze: s, ..Default::default() })
}

fn size(p: &Path) -> u64 {
    std::fs::metadata(p).unwrap().len()
}

fn red_left_blue_right(x: u32, _y: u32) -> [u8; 4] {
    if x < 100 { [255, 0, 0, 255] } else { [0, 0, 255, 255] }
}

#[test]
fn a_photo_compressed_at_medium_is_smaller_and_keeps_its_format_and_name() {
    let d = scratch("compress");
    let src = write_jpeg(&d.join("holiday photo.jpeg"), 640, 480, photo, &[]);
    let out = one(ToolId::Compress, &src, squeeze(Squeeze::Level { level: Level::Medium }));
    assert_eq!(out, d.join("holiday photo Compressed.jpeg"));
    assert!(is_jpeg(&out));
    assert!(size(&out) < size(&src));
}

#[test]
fn a_jpeg_that_is_already_tiny_is_reported_rather_than_made_bigger() {
    let d = scratch("tiny");
    let src = write_jpeg_q(&d.join("low.jpg"), 300, 200, photo, &[], 0.1);
    match run(ToolId::Compress, &[src], squeeze(Squeeze::Level { level: Level::Light })) {
        Err(OpError::BadInput(m)) => assert_eq!(m, "This image is already as small as it gets."),
        other => panic!("expected a refusal, got {other:?}"),
    }
    assert_eq!(files_in(&d), ["low.jpg"]);
}

#[test]
fn a_target_size_lands_at_or_just_under_the_target() {
    let d = scratch("target");
    let src = write_jpeg_q(&d.join("big.jpg"), 1200, 900, photo, &[], 0.98);
    let out = one(ToolId::Compress, &src, squeeze(Squeeze::TargetKb { kb: 40 }));
    let got = size(&out);
    assert!(got <= 40 * 1024, "{got} bytes is over 40 KB");
    assert!(got >= 28 * 1024, "{got} bytes is far under 40 KB");
}

#[test]
fn half_size_by_percent_gives_about_half_the_bytes() {
    let d = scratch("percent");
    let src = write_jpeg_q(&d.join("p.jpg"), 900, 700, photo, &[], 0.97);
    let out = one(ToolId::Compress, &src, squeeze(Squeeze::Percent { percent: 50 }));
    let ratio = size(&out) as f64 / size(&src) as f64;
    assert!((0.35..=0.5).contains(&ratio), "ratio {ratio}");
}

#[test]
fn an_impossible_target_shrinks_the_picture_until_it_fits() {
    let d = scratch("shrink");
    let src = write_png(&d.join("noise.png"), 800, 600, |x, y| [((x * 31) ^ (y * 17)) as u8, (x * y) as u8, (x + y * 3) as u8, 255]);
    let out = one(ToolId::Compress, &src, squeeze(Squeeze::TargetKb { kb: 4 }));
    assert!(size(&out) <= 4 * 1024);
    let img = decode(&out).unwrap();
    assert!(img.w < 800 && img.h < 600);
    assert!((img.w as f64 / img.h as f64 - 800.0 / 600.0).abs() < 0.05, "aspect kept");
}

#[test]
fn a_png_with_few_colours_becomes_an_identical_palette_png() {
    let d = scratch("palette");
    let src = write_png(&d.join("screenshot.png"), 400, 300, |x, y| match ((x * 7 + y * 13) ^ (x / 3)) % 5 {
        0 => [255, 255, 255, 255],
        1 => [30, 30, 30, 255],
        2 => [0, 120, 215, 255],
        3 => [255, 0, 0, 128],
        _ => [0, 0, 0, 0],
    });
    let out = one(ToolId::Compress, &src, squeeze(Squeeze::Level { level: Level::Medium }));
    let bytes = std::fs::read(&out).unwrap();
    assert_eq!(bytes[25], 3, "colour type 3 is a palette PNG");
    assert!(size(&out) < size(&src));
    assert_eq!(decode(&out).unwrap().px, decode(&src).unwrap().px, "no pixel changed");
}

#[test]
fn strong_compression_caps_the_long_side_at_2560() {
    let d = scratch("strong");
    let src = write_jpeg(&d.join("pano.jpg"), 3000, 1000, photo, &[]);
    let out = one(ToolId::Compress, &src, squeeze(Squeeze::Level { level: Level::Strong }));
    let img = decode(&out).unwrap();
    assert_eq!((img.w, img.h), (2560, 853));
}

#[test]
fn compress_can_resize_and_change_format_together() {
    if shiftdrop::deps::ffmpeg().is_none() {
        eprintln!("skipped: no ffmpeg for WebP");
        return;
    }
    let d = scratch("webp");
    let src = write_png(&d.join("art.png"), 900, 600, photo);
    let p = Params::Compress(Compress { squeeze: Squeeze::Quality { quality: 70 }, max_side: Some(300), format: Some(Format::Webp) });
    let out = one(ToolId::Compress, &src, p);
    assert_eq!(out, d.join("art Compressed.webp"));
    let img = decode(&out).unwrap();
    assert_eq!((img.w, img.h), (300, 200));
}

#[test]
fn a_bmp_compresses_to_a_lossless_png() {
    let d = scratch("bmp");
    let png = write_png(&d.join("old.png"), 120, 80, photo);
    let bmp = with_ctx(|ctx| image::convert(&png, Format::Bmp, ctx)).unwrap().remove(0);
    let out = one(ToolId::Compress, &bmp, squeeze(Squeeze::Level { level: Level::Medium }));
    assert_eq!(out, d.join("old Compressed.png"));
    assert_eq!(decode(&out).unwrap().px, decode(&bmp).unwrap().px);
}

#[test]
fn turning_90_degrees_then_cropping_uses_the_turned_picture() {
    let d = scratch("crop");
    // 200x100, left half red: after a clockwise turn it's 100x200 with red on top
    let src = write_png(&d.join("c.png"), 200, 100, red_left_blue_right);
    let p = Params::CropImage(CropImage { rect: Some(Rect { x: 0.0, y: 0.0, w: 100.0, h: 50.0 }), rotate: 90, flip_h: false, flip_v: false });
    let out = one(ToolId::Crop, &src, p);
    assert_eq!(out, d.join("c Cropped.png"));
    let img = decode(&out).unwrap();
    assert_eq!((img.w, img.h), (100, 50));
    assert_eq!(img.at(50, 25), [0, 0, 255, 255], "red, as BGRA");
}

#[test]
fn a_horizontal_flip_mirrors_the_picture() {
    let d = scratch("flip");
    let src = write_png(&d.join("f.png"), 200, 10, red_left_blue_right);
    let out = one(ToolId::Crop, &src, Params::CropImage(CropImage { flip_h: true, ..Default::default() }));
    let img = decode(&out).unwrap();
    assert_eq!(img.at(0, 5), [255, 0, 0, 255], "blue now on the left");
}

#[test]
fn a_crop_area_outside_the_picture_is_refused() {
    let d = scratch("crop-out");
    let src = write_png(&d.join("c.png"), 50, 50, photo);
    let p = Params::CropImage(CropImage { rect: Some(Rect { x: 60.0, y: 0.0, w: 10.0, h: 10.0 }), ..Default::default() });
    assert!(matches!(run(ToolId::Crop, &[src], p), Err(OpError::BadInput(_))));
    assert_eq!(files_in(&d), ["c.png"]);
}

fn mean_brightness(img: &Img, x0: u32, y0: u32, x1: u32, y1: u32) -> f64 {
    let mut s = 0u64;
    for y in y0..y1 {
        for x in x0..x1 {
            let p = img.at(x, y);
            s += p[0] as u64 + p[1] as u64 + p[2] as u64;
        }
    }
    s as f64 / ((x1 - x0) * (y1 - y0) * 3) as f64
}

#[test]
fn more_exposure_brightens_a_jpeg_and_keeps_it_a_jpeg_of_the_same_size() {
    let d = scratch("edit");
    let src = write_jpeg(&d.join("dark.jpg"), 320, 240, |x, y| [(x / 4) as u8, (y / 4) as u8, 60, 255], &[]);
    let out = one(ToolId::Edit, &src, Params::EditImage(EditImage { exposure: 50.0, ..Default::default() }));
    assert_eq!(out, d.join("dark Edited.jpg"));
    let (a, b) = (decode(&src).unwrap(), decode(&out).unwrap());
    assert_eq!((a.w, a.h), (b.w, b.h));
    assert!(mean_brightness(&b, 0, 0, 320, 240) > mean_brightness(&a, 0, 0, 320, 240) + 20.0);
}

#[test]
fn edits_left_at_zero_change_nothing_visible() {
    let d = scratch("edit-zero");
    let src = write_png(&d.join("z.png"), 64, 48, photo);
    let out = one(ToolId::Edit, &src, Params::EditImage(EditImage::default()));
    assert!(diff(&decode(&src).unwrap(), &decode(&out).unwrap()) < 1.0);
}

#[test]
fn every_adjustment_at_full_strength_runs_keeps_alpha_and_does_not_darken_the_edges() {
    let d = scratch("edit-all");
    let src = write_png(&d.join("a.png"), 300, 200, |x, y| [180, 160, 140, if x < 20 && y < 20 { 0 } else { 255 }]);
    for k in [100.0, -100.0] {
        let e = EditImage {
            exposure: k * 0.2,
            contrast: k,
            highlights: k,
            shadows: k,
            saturation: k,
            vibrance: k,
            temperature: k,
            tint: k,
            sharpness: k,
            clarity: k,
            dehaze: k,
            noise_reduction: k.abs(),
            vignette: 0.0,
            grain: 0.0,
        };
        let out = one(ToolId::Edit, &src, Params::EditImage(e));
        let img = decode(&out).unwrap();
        assert_eq!(img.at(5, 5)[3], 0, "transparent corner stays transparent");
        assert_eq!(img.at(150, 100)[3], 255);
        let edge = mean_brightness(&img, 100, 0, 200, 2);
        let middle = mean_brightness(&img, 100, 99, 200, 101);
        assert!((edge - middle).abs() < 12.0, "edge {edge} vs middle {middle} with strength {k}");
    }
}

#[test]
fn a_vignette_darkens_the_corners_but_not_the_centre() {
    let d = scratch("vignette");
    let src = write_png(&d.join("v.png"), 300, 200, |_, _| [200, 200, 200, 255]);
    let out = one(ToolId::Edit, &src, Params::EditImage(EditImage { vignette: 100.0, grain: 30.0, ..Default::default() }));
    let img = decode(&out).unwrap();
    assert!(mean_brightness(&img, 0, 0, 10, 10) < 120.0);
    assert!((mean_brightness(&img, 140, 90, 160, 110) - 200.0).abs() < 15.0);
}

#[test]
fn every_kind_of_mark_is_drawn_and_the_result_is_a_png() {
    let d = scratch("annotate");
    let src = write_jpeg(&d.join("shot.jpg"), 400, 300, |x, y| if (180..200).contains(&x) && (40..60).contains(&y) { [0, 160, 0, 255] } else { [255, 255, 255, 255] }, &[]);
    let red = Color { r: 255, g: 0, b: 0, a: 255 };
    let marks = vec![
        Mark::Arrow { from: (10.0, 10.0), to: (100.0, 100.0), color: red, width: 4.0 },
        Mark::Line { from: (10.0, 290.0), to: (390.0, 290.0), color: red, width: 3.0 },
        Mark::Rect { rect: Rect { x: 150.0, y: 20.0, w: 80.0, h: 60.0 }, color: red, width: 2.0, fill: Some(Color { r: 0, g: 0, b: 255, a: 255 }), radius: 10.0 },
        Mark::Ellipse { rect: Rect { x: 250.0, y: 20.0, w: 60.0, h: 40.0 }, color: red, width: 2.0, fill: None },
        Mark::Pen { points: vec![(20.0, 200.0), (40.0, 210.0), (60.0, 190.0), (80.0, 205.0)], color: red, width: 5.0 },
        Mark::Pen { points: vec![(390.0, 10.0)], color: red, width: 6.0 },
        Mark::Highlight { rect: Rect { x: 150.0, y: 150.0, w: 100.0, h: 20.0 }, color: Color { r: 255, g: 230, b: 0, a: 255 } },
        Mark::Text { at: (150.0, 200.0), text: "Hi ü 🎉".into(), size: 24.0, color: Color::default(), background: Some(Color { r: 255, g: 230, b: 0, a: 255 }) },
        Mark::Callout { at: (350.0, 200.0), number: 7, color: red, size: 40.0 },
        Mark::Magnify { at: (350.0, 100.0), source: (190.0, 50.0), radius: 30.0, zoom: 2.0 },
    ];
    let out = one(ToolId::Annotate, &src, Params::Annotate(Annotate { marks }));
    assert_eq!(out, d.join("shot Annotated.png"));
    assert!(is_png(&out));
    let img = decode(&out).unwrap();
    assert_eq!(img.at(190, 50), [255, 0, 0, 255], "rect fill is blue");
    assert_eq!(img.at(97, 97)[2], 255, "arrow head is red");
    assert!(img.at(97, 97)[1] < 60);
    assert!(img.at(200, 160)[0] < 200, "highlight tints the white");
    assert!(img.at(334, 200)[1] < 80, "callout is filled red");
    let lens = img.at(350, 100);
    assert!(lens[1] > 120 && lens[2] < 80, "the magnifier shows the green square under the marks, got {lens:?}");
    let text: u32 = (150..200).flat_map(|x| (200..225).map(move |y| (x, y))).filter(|&(x, y)| img.at(x, y)[0] < 100).count() as u32;
    assert!(text > 30, "text was drawn ({text} dark pixels)");
}

#[test]
fn solid_redaction_paints_only_inside_the_area() {
    let d = scratch("redact");
    let src = write_png(&d.join("r.png"), 100, 100, photo);
    let p = Params::RedactImage(RedactImage { areas: vec![Rect { x: 10.0, y: 10.0, w: 30.0, h: 20.0 }], cover: Cover::Solid, color: Color { r: 0, g: 0, b: 0, a: 0 } });
    let out = one(ToolId::Redact, &src, p);
    assert_eq!(out, d.join("r Redacted.png"));
    let (a, b) = (decode(&src).unwrap(), decode(&out).unwrap());
    assert_eq!(b.at(20, 20), [0, 0, 0, 255], "always opaque");
    assert_eq!(b.at(50, 50), a.at(50, 50));
    assert_eq!(b.at(9, 9), a.at(9, 9));
}

fn checker(x: u32, y: u32) -> [u8; 4] {
    if (x + y).is_multiple_of(2) { [255, 255, 255, 255] } else { [0, 0, 0, 255] }
}

fn contrast(img: &Img, x0: u32, y0: u32, x1: u32, y1: u32) -> u32 {
    let mut d = 0;
    for y in y0..y1 {
        for x in x0..x1 - 1 {
            d = d.max((img.at(x, y)[0] as i32 - img.at(x + 1, y)[0] as i32).unsigned_abs());
        }
    }
    d
}

#[test]
fn pixelate_and_blur_wipe_out_fine_detail_inside_the_area_only() {
    let d = scratch("redact-blur");
    let src = write_png(&d.join("text.png"), 200, 100, checker);
    for cover in [Cover::Pixelate, Cover::Blur] {
        let p = Params::RedactImage(RedactImage { areas: vec![Rect { x: 40.0, y: 20.0, w: 80.0, h: 60.0 }], cover, color: Color::default() });
        let img = decode(&one(ToolId::Redact, &src, p)).unwrap();
        assert!(contrast(&img, 41, 21, 119, 79) < 60, "{cover:?} left detail");
        assert_eq!(contrast(&img, 0, 0, 39, 100), 255, "{cover:?} touched the outside");
    }
}

#[test]
fn redaction_areas_hanging_off_the_edge_are_clipped_and_empty_ones_skipped() {
    let d = scratch("redact-edge");
    let src = write_png(&d.join("e.png"), 50, 50, photo);
    let areas = vec![Rect { x: 40.0, y: 40.0, w: 100.0, h: 100.0 }, Rect { x: 10.0, y: 10.0, w: 0.0, h: 0.0 }, Rect { x: -20.0, y: -20.0, w: 5.0, h: 5.0 }];
    let out = one(ToolId::Redact, &src, Params::RedactImage(RedactImage { areas, cover: Cover::Solid, color: Color { r: 255, g: 0, b: 0, a: 255 } }));
    let img = decode(&out).unwrap();
    assert_eq!(img.at(49, 49), [0, 0, 255, 255]);
    assert_eq!(img.at(10, 10), decode(&src).unwrap().at(10, 10));
}

#[test]
fn three_pictures_make_a_three_page_pdf_in_the_order_given() {
    let d = scratch("pdf");
    let a = write_png(&d.join("b first.png"), 96, 48, photo);
    let b = write_jpeg(&d.join("a second.jpg"), 48, 96, photo, &[]);
    let c = write_png(&d.join("c third.png"), 10, 10, |_, _| [0, 0, 0, 0]);
    let out = run(ToolId::CreatePdf, &[a, b, c], Params::CreatePdf).unwrap().remove(0);
    assert_eq!(out, d.join("b first.pdf"));
    let text = String::from_utf8_lossy(&std::fs::read(&out).unwrap()).into_owned();
    assert!(text.contains("/Count 3"));
    let boxes: Vec<&str> = text.match_indices("/MediaBox [").map(|(i, _)| &text[i + 11..i + 30]).collect();
    assert!(boxes[0].starts_with("0 0 72.00 36.00") && boxes[1].starts_with("0 0 36.00 72.00") && boxes[2].starts_with("0 0 7.50 7.50"), "{boxes:?}");
}

#[test]
fn a_damaged_picture_in_a_pdf_batch_is_named_and_no_pdf_is_left() {
    let d = scratch("pdf-bad");
    let a = write_png(&d.join("good.png"), 20, 20, photo);
    std::fs::write(d.join("bad [2].png"), b"nope").unwrap();
    match run(ToolId::CreatePdf, &[a, d.join("bad [2].png")], Params::CreatePdf) {
        Err(OpError::BadInput(m)) => assert!(m.starts_with("bad [2].png: "), "{m}"),
        other => panic!("{other:?}"),
    }
    assert_eq!(files_in(&d), ["bad [2].png", "good.png"]);
}

#[test]
fn every_collage_layout_makes_a_jpg_of_the_asked_width() {
    let d = scratch("collage");
    let files: Vec<PathBuf> = (0..5).map(|i| write_png(&d.join(format!("p{i}.png")), 100 + i * 40, 100, photo)).collect();
    for layout in [CollageLayout::Grid, CollageLayout::Row, CollageLayout::Column, CollageLayout::Featured] {
        let p = Collage { order: vec![], layout, width: 1200, spacing: 12, radius: 16, background: Color { r: 20, g: 20, b: 20, a: 255 } };
        let out = run(ToolId::Collage, &files, Params::Collage(p)).unwrap().remove(0);
        assert!(out.file_name().unwrap().to_string_lossy().starts_with("p0 Collage"));
        assert!(is_jpeg(&out));
        let img = decode(&out).unwrap();
        assert_eq!(img.w, 1200, "{layout:?}");
        assert!(img.at(5, 5)[0] < 40, "{layout:?}: the gap shows the background");
    }
}

#[test]
fn a_collage_follows_the_order_list_not_the_drop_order() {
    let d = scratch("collage-order");
    let red = write_png(&d.join("red.png"), 100, 100, |_, _| [255, 0, 0, 255]);
    let blue = write_png(&d.join("blue.png"), 100, 100, |_, _| [0, 0, 255, 255]);
    let p = Collage { order: vec![blue.clone(), red.clone()], layout: CollageLayout::Row, width: 400, ..Default::default() };
    let out = run(ToolId::Collage, &[red, blue], Params::Collage(p)).unwrap().remove(0);
    assert_eq!(out, d.join("blue Collage.jpg"));
    let img = decode(&out).unwrap();
    assert!(img.at(50, img.h / 2)[0] > 200, "blue first");
    assert!(img.at(350, img.h / 2)[2] > 200, "then red");
}

#[test]
fn a_collage_of_two_hundred_pictures_stays_within_size_limits() {
    let d = scratch("collage-many");
    let files: Vec<PathBuf> = (0..200).map(|i| write_png(&d.join(format!("{i}.png")), 30 + i % 7, 20 + i % 5, photo)).collect();
    let p = Collage { layout: CollageLayout::Column, width: 0, spacing: 4, ..Default::default() };
    let out = run(ToolId::Collage, &files, Params::Collage(p)).unwrap().remove(0);
    let img = decode(&out).unwrap();
    assert!(img.h <= 16384 && img.w >= 1, "{}x{}", img.w, img.h);
}

#[test]
fn a_collage_with_transparent_background_saves_a_png_with_alpha() {
    let d = scratch("collage-alpha");
    let red = write_png(&d.join("red.png"), 100, 100, |_, _| [255, 0, 0, 255]);
    let blue = write_png(&d.join("blue.png"), 100, 100, |_, _| [0, 0, 255, 255]);
    let p = Collage {
        order: vec![red.clone(), blue.clone()],
        layout: CollageLayout::Row,
        width: 400,
        spacing: 24,
        radius: 16,
        background: Color { r: 255, g: 255, b: 255, a: 0 },
    };
    let out = run(ToolId::Collage, &[red, blue], Params::Collage(p)).unwrap().remove(0);
    assert_eq!(out, d.join("red Collage.png"));
    assert!(is_png(&out));
    let img = decode(&out).unwrap();
    assert_eq!(img.at(4, 4)[3], 0, "outer padding stays transparent");
    assert_eq!(img.at(100, img.h / 2)[3], 255, "placed photo stays opaque");
}

#[test]
fn edits_and_marks_on_a_picture_wider_than_direct2d_allows_are_done_in_seamless_tiles() {
    let d = scratch("tiles");
    let src = write_png(&d.join("strip.png"), 20000, 24, |_, _| [100, 100, 100, 255]);
    let out = one(ToolId::Edit, &src, Params::EditImage(EditImage { exposure: 30.0, clarity: 50.0, ..Default::default() }));
    let img = decode(&out).unwrap();
    assert_eq!((img.w, img.h), (20000, 24));
    let first = img.at(10, 12);
    for x in (0..20000).step_by(97) {
        assert!((img.at(x, 12)[0] as i32 - first[0] as i32).abs() <= 2, "seam at x={x}");
    }
    let marks = vec![Mark::Line { from: (0.0, 12.0), to: (20000.0, 12.0), color: Color { r: 255, g: 0, b: 0, a: 255 }, width: 4.0 }];
    let img = decode(&one(ToolId::Annotate, &src, Params::Annotate(Annotate { marks }))).unwrap();
    assert!((0..20000).step_by(251).all(|x| img.at(x, 12)[2] > 200), "the line crosses every tile");
}
