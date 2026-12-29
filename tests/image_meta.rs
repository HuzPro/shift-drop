mod image_common;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use image_common::*;
use shiftdrop::catalog::{Format, ToolId};
use shiftdrop::image;
use shiftdrop::ops::OpError;
use shiftdrop::tools::{Metadata, Params};

fn camera_photo(path: &Path, orientation: u16) -> PathBuf {
    write_jpeg(
        path,
        64,
        48,
        photo,
        &[
            Tag::Str("/app1/ifd/{ushort=271}", "Canon"),
            Tag::Str("/app1/ifd/{ushort=272}", "Canon EOS R5"),
            Tag::Str("/app1/ifd/{ushort=305}", "Lightroom"),
            Tag::U16("/app1/ifd/{ushort=274}", orientation),
            Tag::Str("/app1/ifd/exif/{ushort=36867}", "2024:05:01 12:34:56"),
            Tag::Rationals("/app1/ifd/exif/{ushort=33434}", vec![(1, 125)]),
            Tag::Rationals("/app1/ifd/exif/{ushort=33437}", vec![(18, 10)]),
            Tag::U16("/app1/ifd/exif/{ushort=34855}", 400),
            Tag::Str("/app1/ifd/gps/{ushort=1}", "N"),
            Tag::Rationals("/app1/ifd/gps/{ushort=2}", vec![(51, 1), (30, 1), (0, 1)]),
            Tag::Str("/app1/ifd/gps/{ushort=3}", "W"),
            Tag::Rationals("/app1/ifd/gps/{ushort=4}", vec![(0, 1), (7, 1), (30, 1)]),
        ],
    )
}

fn edit(input: &Path, m: Metadata) -> Result<PathBuf, OpError> {
    with_ctx(|ctx| image::tool(ToolId::Metadata, &[input.to_path_buf()], &Params::Metadata(m), ctx)).map(|mut v| v.remove(0))
}

fn tags(p: &Path) -> BTreeMap<String, String> {
    image::read_metadata(p).unwrap()
}

/// The bytes from the first start-of-scan marker on: the compressed picture itself.
fn scan(p: &Path) -> Vec<u8> {
    let b = std::fs::read(p).unwrap();
    let i = b.windows(2).position(|w| w == [0xFF, 0xDA]).unwrap();
    b[i..].to_vec()
}

#[test]
fn a_camera_photo_lists_camera_date_exposure_and_position() {
    let d = scratch("read");
    let src = camera_photo(&d.join("IMG_0042.JPG"), 1);
    let t = tags(&src);
    assert_eq!(t["Dimensions"], "64 × 48");
    assert_eq!(t["Camera"], "Canon EOS R5", "make isn't repeated");
    assert_eq!(t["Software"], "Lightroom");
    assert_eq!(t["Date taken"], "2024-05-01 12:34:56");
    assert_eq!(t["Exposure"], "1/125 s");
    assert_eq!(t["Aperture"], "f/1.8");
    assert_eq!(t["ISO"], "400");
    assert_eq!(t["GPS latitude"], "51.500000");
    assert_eq!(t["GPS longitude"], "-0.125000");
}

#[test]
fn a_picture_without_tags_still_reports_its_size() {
    let d = scratch("read-plain");
    let src = write_png(&d.join("plain.png"), 33, 7, photo);
    let t = tags(&src);
    assert_eq!(t["Dimensions"], "33 × 7");
    assert!(!t.contains_key("Camera"));
}

#[test]
fn stripping_everything_from_a_jpeg_keeps_the_picture_byte_for_byte() {
    let d = scratch("strip-jpeg");
    let src = camera_photo(&d.join("DSC 1.jpg"), 1);
    let before = std::fs::read(&src).unwrap();
    let out = edit(&src, Metadata { strip_all: true, ..Default::default() }).unwrap();
    assert_eq!(out, d.join("DSC 1 No Metadata.jpg"));
    assert_eq!(scan(&out), scan(&src));
    let b = std::fs::read(&out).unwrap();
    assert!(!b.windows(4).any(|w| w == b"Exif"), "no EXIF left");
    assert!(b.len() < before.len());
    let t = tags(&out);
    assert!(!t.contains_key("Camera") && !t.contains_key("GPS latitude"), "{t:?}");
    assert_eq!(std::fs::read(&src).unwrap(), before, "original untouched");
}

#[test]
fn a_photo_stored_sideways_still_shows_upright_after_stripping_everything() {
    let d = scratch("strip-rotated");
    let src = camera_photo(&d.join("tall.jpg"), 6);
    assert_eq!(image::dimensions(&src).unwrap(), (48, 64));
    let out = edit(&src, Metadata { strip_all: true, ..Default::default() }).unwrap();
    assert_eq!(image::dimensions(&out).unwrap(), (48, 64));
    assert_eq!(scan(&out), scan(&src));
    assert!(!tags(&out).contains_key("Camera"));
}

#[test]
fn removing_the_location_keeps_the_camera_and_the_file_size() {
    let d = scratch("strip-gps");
    let src = camera_photo(&d.join("trip.jpg"), 1);
    let out = edit(&src, Metadata { strip_location: true, ..Default::default() }).unwrap();
    assert_eq!(out, d.join("trip Edited.jpg"));
    let t = tags(&out);
    assert!(!t.contains_key("GPS latitude") && !t.contains_key("GPS longitude"), "{t:?}");
    assert_eq!(t["Camera"], "Canon EOS R5");
    assert_eq!(std::fs::metadata(&out).unwrap().len(), std::fs::metadata(&src).unwrap().len());
    assert_eq!(scan(&out), scan(&src));
}

#[test]
fn location_is_removed_from_a_tiff_too() {
    let d = scratch("strip-gps-tiff");
    let src = camera_photo(&d.join("scan.jpg"), 1);
    let tiff = with_ctx(|ctx| image::convert(&src, Format::Tiff, ctx)).unwrap().remove(0);
    if !tags(&tiff).contains_key("GPS latitude") {
        eprintln!("skipped: this PC's TIFF handler didn't keep the GPS tags to begin with");
        return;
    }
    let out = edit(&tiff, Metadata { strip_location: true, ..Default::default() }).unwrap();
    assert!(!tags(&out).contains_key("GPS latitude"));
    assert!(decode(&out).is_some(), "still a valid TIFF");
}

#[test]
fn new_tags_are_written_to_a_copy_and_read_back_the_same() {
    let d = scratch("set");
    let src = camera_photo(&d.join("beach.jpg"), 1);
    let before = std::fs::read(&src).unwrap();
    let set = BTreeMap::from([
        ("Title".to_string(), "Beach day ☀ 日本".to_string()),
        ("Author".to_string(), "Huz; Sam".to_string()),
        ("Subject".to_string(), "Summer".to_string()),
        ("Description".to_string(), "Golden hour".to_string()),
        ("Keywords".to_string(), "coast; sunset".to_string()),
        ("Date taken".to_string(), "2023-12-31 23:59:00".to_string()),
        ("GPS latitude".to_string(), "-33.856".to_string()),
        ("Copyright".to_string(), "CC0".to_string()),
    ]);
    let out = edit(&src, Metadata { set, ..Default::default() }).unwrap();
    assert_eq!(out, d.join("beach Edited.jpg"));
    let t = tags(&out);
    assert_eq!(t["Title"], "Beach day ☀ 日本");
    assert_eq!(t["Author"], "Huz; Sam");
    assert_eq!(t["Subject"], "Summer");
    assert_eq!(t["Description"], "Golden hour");
    assert_eq!(t["Keywords"], "coast; sunset");
    assert_eq!(t["Copyright"], "CC0");
    assert_eq!(t["Date taken"], "2023-12-31 23:59:00");
    assert_eq!(t["GPS latitude"], "-33.856000");
    assert_eq!(t["Camera"], "Canon EOS R5", "untouched tags stay");
    assert_eq!(std::fs::read(&src).unwrap(), before, "original untouched");
}

#[test]
fn an_empty_value_removes_a_tag() {
    let d = scratch("unset");
    let src = camera_photo(&d.join("x.jpg"), 1);
    let out = edit(&src, Metadata { set: BTreeMap::from([("Camera".to_string(), String::new())]), ..Default::default() }).unwrap();
    assert!(!tags(&out).contains_key("Camera"));
}

#[test]
fn worked_out_tags_and_bad_dates_are_refused_and_leave_nothing_behind() {
    let d = scratch("refuse");
    let src = camera_photo(&d.join("x.jpg"), 1);
    let ro = edit(&src, Metadata { set: BTreeMap::from([("Dimensions".to_string(), "1 × 1".to_string())]), ..Default::default() });
    assert!(matches!(ro, Err(OpError::Unsupported(_))), "{ro:?}");
    let bad = edit(&src, Metadata { set: BTreeMap::from([("Date taken".to_string(), "last tuesday".to_string())]), ..Default::default() });
    assert!(matches!(bad, Err(OpError::BadInput(_))), "{bad:?}");
    assert_eq!(files_in(&d), ["x.jpg"]);
}

#[test]
fn a_png_loses_its_text_chunks_but_not_its_pixels() {
    let d = scratch("strip-png");
    let bytes = png_with_chunks(40, 30, photo, &[(b"tEXt", b"Author\0Someone"), (b"tIME", &[7, 232, 1, 1, 0, 0, 0])]);
    let src = d.join("diagram.png");
    std::fs::write(&src, bytes).unwrap();
    let out = edit(&src, Metadata { strip_all: true, ..Default::default() }).unwrap();
    let b = std::fs::read(&out).unwrap();
    assert!(!b.windows(4).any(|w| w == b"tEXt" || w == b"tIME"));
    assert_eq!(decode(&out).unwrap().px, decode(&src).unwrap().px);
}

#[test]
fn stripping_a_tiff_re_encodes_it_without_tags() {
    let d = scratch("strip-tiff");
    let src = camera_photo(&d.join("t.jpg"), 1);
    let tiff = with_ctx(|ctx| image::convert(&src, Format::Tiff, ctx)).unwrap().remove(0);
    let out = edit(&tiff, Metadata { strip_all: true, ..Default::default() }).unwrap();
    assert_eq!(out, d.join("t No Metadata.tiff"));
    assert!(tag(&out, "/ifd/{ushort=272}").is_none());
    assert!(diff(&decode(&out).unwrap(), &decode(&tiff).unwrap()) < 1.0, "lossless");
}
