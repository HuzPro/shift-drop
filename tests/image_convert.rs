mod image_common;

use std::path::Path;

use image_common::*;
use shiftdrop::catalog::Format;
use shiftdrop::image;
use shiftdrop::ops::{OpError, Tracker};

fn convert(p: &Path, to: Format) -> Result<std::path::PathBuf, OpError> {
    with_ctx(|ctx| image::convert(p, to, ctx)).map(|v| v.into_iter().next().unwrap())
}

fn half_transparent(x: u32, _y: u32) -> [u8; 4] {
    if x < 32 { [255, 0, 0, 255] } else { [0, 0, 255, 0] }
}

#[test]
fn a_png_with_transparency_becomes_a_jpg_on_white() {
    let d = scratch("alpha-to-jpg");
    let src = write_png(&d.join("logo.png"), 64, 40, half_transparent);
    let out = convert(&src, Format::Jpg).unwrap();
    assert_eq!(out, d.join("logo.jpg"));
    assert!(is_jpeg(&out));
    let img = decode(&out).unwrap();
    let [b, g, r, _] = img.at(10, 20);
    assert!(r > 230 && g < 30 && b < 30, "opaque red stays red");
    let [b, g, r, _] = img.at(50, 20);
    assert!(r > 245 && g > 245 && b > 245, "transparent becomes white, got {r} {g} {b}");
}

#[test]
fn converting_the_same_file_twice_numbers_the_second_output() {
    let d = scratch("twice");
    let src = write_png(&d.join("x.png"), 30, 20, photo);
    assert_eq!(convert(&src, Format::Jpg).unwrap(), d.join("x.jpg"));
    assert_eq!(convert(&src, Format::Jpg).unwrap(), d.join("x (2).jpg"));
    assert_eq!(files_in(&d), ["x (2).jpg", "x.jpg", "x.png"]);
}

#[test]
fn every_lossless_target_keeps_the_pixels_and_alpha() {
    let d = scratch("lossless");
    let src = write_png(&d.join("tile.png"), 33, 17, |x, y| [(x * 7) as u8, (y * 13) as u8, 90, if x % 3 == 0 { 128 } else { 255 }]);
    let want = decode(&src).unwrap();
    for to in [Format::Tiff, Format::Bmp] {
        let out = convert(&src, to).unwrap();
        assert_eq!(out.extension().unwrap(), to.ext());
        let got = decode(&out).unwrap();
        assert!(diff(&got, &want) < 1.0, "{to:?} changed the pixels");
        assert_eq!(got.at(0, 0)[3], 128, "{to:?} kept alpha");
    }
}

#[test]
fn an_opaque_png_converts_to_every_wic_format_and_reads_back() {
    let d = scratch("all");
    let src = write_png(&d.join("Page 001.png"), 80, 60, photo);
    let want = decode(&src).unwrap();
    for to in [Format::Jpg, Format::Tiff, Format::Bmp] {
        let out = convert(&src, to).unwrap();
        assert_eq!(out.file_name().unwrap().to_string_lossy(), format!("Page 001.{}", to.ext()));
        let got = decode(&out).unwrap();
        assert!(diff(&got, &want) < 6.0, "{to:?} looks too different");
    }
}

#[test]
fn an_icon_has_every_size_from_16_to_256_and_stays_square() {
    let d = scratch("ico");
    let src = write_png(&d.join("wide.png"), 300, 100, half_transparent);
    let out = convert(&src, Format::Ico).unwrap();
    let b = std::fs::read(&out).unwrap();
    assert_eq!(&b[..4], &[0, 0, 1, 0]);
    let count = u16::from_le_bytes([b[4], b[5]]) as usize;
    let sizes: Vec<u32> = (0..count).map(|i| match b[6 + i * 16] { 0 => 256, s => s as u32 }).collect();
    assert_eq!(sizes, [16, 24, 32, 48, 64, 128, 256]);
    for i in 0..count {
        let e = &b[6 + i * 16..6 + i * 16 + 16];
        assert_eq!(e[0], e[1], "square entries");
        let off = u32::from_le_bytes(e[12..16].try_into().unwrap()) as usize;
        assert!(b[off..].starts_with(b"\x89PNG"), "entries are PNG-compressed");
    }
    let big = decode(&out).unwrap();
    assert_eq!(big.w, big.h);
}

#[test]
fn a_pdf_page_is_the_image_size_at_96_dpi() {
    let d = scratch("pdf");
    let src = write_png(&d.join("scan.png"), 960, 480, photo);
    let out = convert(&src, Format::Pdf).unwrap();
    let b = std::fs::read(&out).unwrap();
    let text = String::from_utf8_lossy(&b);
    assert!(b.starts_with(b"%PDF-1.4"));
    assert!(text.contains("/MediaBox [0 0 720.00 360.00]"), "960x480 px is 720x360 pt");
    assert!(text.contains("/DCTDecode"), "an opaque image is stored as JPEG");
    assert!(text.trim_end().ends_with("%%EOF"));
    let alpha = write_png(&d.join("logo.png"), 64, 64, half_transparent);
    let text = String::from_utf8_lossy(&std::fs::read(convert(&alpha, Format::Pdf).unwrap()).unwrap()).into_owned();
    assert!(text.contains("/SMask") && text.contains("/FlateDecode") && !text.contains("/DCTDecode"));
}

#[test]
fn a_jpeg_goes_into_a_pdf_without_being_recompressed() {
    let d = scratch("pdf-jpeg");
    let src = write_jpeg(&d.join("photo.jpg"), 120, 90, photo, &[]);
    let jpeg = std::fs::read(&src).unwrap();
    let pdf = std::fs::read(convert(&src, Format::Pdf).unwrap()).unwrap();
    assert!(pdf.windows(jpeg.len()).any(|w| w == jpeg.as_slice()));
}

#[test]
fn exif_orientation_is_applied_and_not_carried_over() {
    let d = scratch("orient");
    // stored 40x20 with a red left half; orientation 6 means "turn clockwise to view"
    let src = write_jpeg(
        &d.join("IMG_0001.JPG"),
        40,
        20,
        |x, _| if x < 20 { [255, 0, 0, 255] } else { [0, 0, 255, 255] },
        &[Tag::U16("/app1/ifd/{ushort=274}", 6)],
    );
    assert_eq!(image::dimensions(&src).unwrap(), (20, 40));
    for to in [Format::Png, Format::Jpg] {
        let out = with_ctx(|ctx| image::convert(&src, to, ctx)).unwrap().remove(0);
        let img = decode(&out).unwrap();
        assert_eq!((img.w, img.h), (20, 40), "{to:?} is upright");
        let [b, _, r, _] = img.at(10, 5);
        assert!(r > 200 && b < 60, "{to:?}: the red half is now on top");
        assert!(tag(&out, "/app1/ifd/{ushort=274}").is_none_or(|v| v == "1"), "{to:?} has no rotation tag left");
    }
}

#[test]
fn camera_details_survive_a_conversion_from_jpeg_to_tiff() {
    let d = scratch("meta");
    let src = write_jpeg(
        &d.join("DSC_0042.jpg"),
        64,
        48,
        photo,
        &[Tag::Str("/app1/ifd/{ushort=271}", "Nikon"), Tag::Str("/app1/ifd/{ushort=272}", "Z 6"), Tag::U16("/app1/ifd/{ushort=274}", 1)],
    );
    let out = convert(&src, Format::Tiff).unwrap();
    assert_eq!(tag(&out, "/ifd/{ushort=272}").as_deref(), Some("Z 6"));
}

#[test]
fn one_pixel_odd_sized_and_16384_wide_images_convert() {
    let d = scratch("sizes");
    for (w, h) in [(1, 1), (3, 7), (127, 1), (16384, 3)] {
        let src = write_png(&d.join(format!("{w}x{h}.png")), w, h, photo);
        for to in [Format::Jpg, Format::Png, Format::Bmp, Format::Pdf] {
            let out = convert(&src, to).unwrap();
            if to != Format::Pdf {
                let img = decode(&out).unwrap();
                assert_eq!((img.w, img.h), (w, h), "{w}x{h} to {to:?}");
            }
        }
    }
}

#[test]
fn odd_file_names_keep_their_name() {
    let d = scratch("names");
    for name in ["my photo (1).png", "v1.2.final.PNG", "写真 2026.png", "emoji 🎉 party.png", "[draft] {x}.png", "..dots..png"] {
        let src = write_png(&d.join(name), 8, 8, photo);
        let out = convert(&src, Format::Jpg).unwrap();
        let stem = &name[..name.rfind('.').unwrap()];
        assert_eq!(out.file_name().unwrap().to_string_lossy(), format!("{stem}.jpg"));
    }
}

#[test]
fn a_name_near_the_255_character_limit_is_shortened_to_fit() {
    let d = scratch("long");
    let stem: String = "Ä".repeat(120) + &"b".repeat(130);
    let src = d.join(format!("{stem}.png"));
    std::fs::write(&src, png_bytes(4, 4, photo)).unwrap();
    let out = convert(&src, Format::Jpg).unwrap();
    assert!(out.exists());
    let name = out.file_name().unwrap().to_string_lossy().into_owned();
    assert!(name.starts_with("ÄÄÄ") && name.ends_with(".jpg"));
    assert!(out.as_os_str().len() < 260 * 3);
    assert!(out.to_string_lossy().encode_utf16().count() <= 255);
}

#[test]
fn empty_truncated_and_fake_files_are_refused_and_leave_nothing_behind() {
    let d = scratch("corrupt");
    let good = png_bytes(64, 64, photo);
    std::fs::write(d.join("empty.png"), b"").unwrap();
    std::fs::write(d.join("half.png"), &good[..good.len() / 2]).unwrap();
    std::fs::write(d.join("text.png"), b"this is not a picture at all, just words").unwrap();
    std::fs::write(d.join("notes.jpg"), vec![0x42; 5000]).unwrap();
    let jpg = write_jpeg(&d.join("cut.jpg"), 200, 200, photo, &[]);
    let bytes = std::fs::read(&jpg).unwrap();
    std::fs::write(&jpg, &bytes[..bytes.len() / 3]).unwrap();
    let before = files_in(&d);
    for name in ["empty.png", "half.png", "text.png", "notes.jpg", "cut.jpg"] {
        match convert(&d.join(name), Format::Png) {
            Err(OpError::BadInput(m)) => assert!(m.ends_with('.'), "{name}: {m}"),
            other => panic!("{name}: expected BadInput, got {other:?}"),
        }
    }
    assert_eq!(files_in(&d), before);
}

#[test]
fn a_heic_this_pc_cannot_read_names_the_store_extension_or_is_called_damaged() {
    let d = scratch("heic");
    std::fs::write(d.join("IMG_1234.HEIC"), b"\0\0\0\x18ftypheic\0\0\0\0mif1heic garbage").unwrap();
    match convert(&d.join("IMG_1234.HEIC"), Format::Jpg) {
        Err(OpError::Unsupported(m)) => assert!(m.contains("Microsoft Store"), "{m}"),
        Err(OpError::BadInput(m)) => assert!(m.contains("damaged"), "{m}"),
        other => panic!("expected a clear refusal, got {other:?}"),
    }
}

#[test]
fn a_cancelled_conversion_leaves_nothing_behind() {
    let d = scratch("cancel");
    let src = write_png(&d.join("big.png"), 2000, 1500, photo);
    let t = Tracker::default();
    t.cancel();
    let p = shiftdrop::settings::Prefs::default();
    let r = image::convert(&src, Format::Jpg, &shiftdrop::ops::Ctx { progress: &t, prefs: &p });
    assert!(matches!(r, Err(OpError::Cancelled)));
    assert_eq!(files_in(&d), ["big.png"]);
}

/// Any RGB colour profile installed with Windows.
fn system_rgb_profile() -> Option<Vec<u8>> {
    let dir = Path::new(r"C:\Windows\System32\spool\drivers\color");
    std::fs::read_dir(dir).ok()?.flatten().filter_map(|e| std::fs::read(e.path()).ok()).find(|b| b.len() > 128 && &b[16..20] == b"RGB " && &b[36..40] == b"acsp")
}

#[test]
fn an_embedded_colour_profile_travels_with_the_converted_picture() {
    let Some(icc) = system_rgb_profile() else {
        eprintln!("skipped: no RGB profile on this PC");
        return;
    };
    let d = scratch("icc");
    let src = write_jpeg(&d.join("p3.jpg"), 40, 30, photo, &[]);
    let plain = std::fs::read(&src).unwrap();
    let mut with_icc = plain[..2].to_vec();
    with_icc.extend([0xFF, 0xE2]);
    with_icc.extend(((2 + 14 + icc.len()) as u16).to_be_bytes());
    with_icc.extend(b"ICC_PROFILE\0\x01\x01");
    with_icc.extend(&icc);
    with_icc.extend(&plain[2..]);
    std::fs::write(&src, with_icc).unwrap();
    let tiff = std::fs::read(convert(&src, Format::Tiff).unwrap()).unwrap();
    assert!(tiff.windows(64).any(|w| w == &icc[..64]), "the TIFF carries the profile");
    let png = std::fs::read(convert(&src, Format::Png).unwrap()).unwrap();
    assert!(png.windows(4).any(|w| w == b"iCCP"), "the PNG carries the profile");
}

#[test]
fn a_png_saved_with_a_jpg_extension_still_converts() {
    let d = scratch("misnamed");
    let src = d.join("actually png.jpg");
    std::fs::write(&src, png_bytes(20, 10, photo)).unwrap();
    let out = convert(&src, Format::Png).unwrap();
    assert_eq!(out, d.join("actually png.png"));
    assert_eq!(decode(&out).unwrap().w, 20);
}

#[test]
fn a_raw_file_this_pc_reads_converts_and_garbage_raw_is_refused_clearly() {
    let d = scratch("raw");
    // a DNG is a TIFF underneath, so a TIFF named .dng goes down the camera RAW path
    let png = write_png(&d.join("shot.png"), 30, 20, photo);
    let tiff = convert(&png, Format::Tiff).unwrap();
    let dng = d.join("DSC_0001.dng");
    std::fs::rename(&tiff, &dng).unwrap();
    assert_eq!(convert(&dng, Format::Jpg).unwrap(), d.join("DSC_0001.jpg"));
    std::fs::write(d.join("IMG_9.CR2"), vec![7u8; 4096]).unwrap();
    match convert(&d.join("IMG_9.CR2"), Format::Jpg) {
        Err(OpError::Unsupported(m)) => assert!(m.contains("Raw Image Extension"), "{m}"),
        Err(OpError::BadInput(m)) => assert!(m.contains("camera RAW"), "{m}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn three_hundred_small_images_including_duplicates_all_convert() {
    let d = scratch("many");
    let mut srcs = vec![];
    for i in 0..300u32 {
        let name = if i % 50 == 0 { format!("dup {}.png", i % 2) } else { format!("img {i:03}.png") };
        let p = d.join(&name);
        if !p.exists() {
            srcs.push(write_png(&p, 16 + i % 9, 12 + i % 5, move |x, y| [(x * i) as u8, y as u8, i as u8, 255]));
        }
    }
    for s in &srcs {
        convert(s, Format::Jpg).unwrap();
        convert(s, Format::Jpg).unwrap();
    }
    let jpgs = files_in(&d).into_iter().filter(|n| n.ends_with(".jpg")).count();
    assert_eq!(jpgs, srcs.len() * 2);
}
