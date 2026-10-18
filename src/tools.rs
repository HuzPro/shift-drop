//! Parameters for every tool. Editor windows send these as JSON; one-shot tools use `Default`.
//! Coordinates are in source pixels (images, video frames) or PDF points, origin top-left.

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::catalog::Format;

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Color {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Default for Color {
    fn default() -> Self {
        Color { r: 0, g: 0, b: 0, a: 255 }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Level {
    Light,
    #[default]
    Medium,
    Strong,
}

/// How hard to compress. `Level` uses the default from settings when the tool runs one-shot.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum Squeeze {
    Level { level: Level },
    /// Output about this percent of the input size.
    Percent { percent: u8 },
    /// Output at most this many kilobytes.
    TargetKb { kb: u64 },
    /// Encoder quality 1..=100 (images only).
    Quality { quality: u8 },
}

impl Default for Squeeze {
    fn default() -> Self {
        Squeeze::Level { level: Level::Medium }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Compress {
    pub squeeze: Squeeze,
    /// Longest side in pixels (images) or frame height (video). None keeps the size.
    pub max_side: Option<u32>,
    /// Re-encode to another format while compressing (images only), e.g. PNG -> WEBP.
    pub format: Option<Format>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CropImage {
    /// Applied after rotation and flips.
    pub rect: Option<Rect>,
    /// Clockwise degrees: 0, 90, 180 or 270.
    pub rotate: u16,
    pub flip_h: bool,
    pub flip_v: bool,
}

/// Photo adjustments, all 0 = unchanged, range -100..=100 unless noted.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct EditImage {
    pub exposure: f32,
    pub contrast: f32,
    pub highlights: f32,
    pub shadows: f32,
    pub saturation: f32,
    pub vibrance: f32,
    pub temperature: f32,
    pub tint: f32,
    pub sharpness: f32,
    pub clarity: f32,
    pub dehaze: f32,
    pub noise_reduction: f32,
    pub vignette: f32,
    /// 0..=100
    pub grain: f32,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Mark {
    Arrow { from: (f64, f64), to: (f64, f64), color: Color, width: f64 },
    Line { from: (f64, f64), to: (f64, f64), color: Color, width: f64 },
    Rect { rect: Rect, color: Color, width: f64, fill: Option<Color>, radius: f64 },
    Ellipse { rect: Rect, color: Color, width: f64, fill: Option<Color> },
    Pen { points: Vec<(f64, f64)>, color: Color, width: f64 },
    Highlight { rect: Rect, color: Color },
    Text { at: (f64, f64), text: String, size: f64, color: Color, background: Option<Color> },
    /// Numbered circle: 1, 2, 3...
    Callout { at: (f64, f64), number: u32, color: Color, size: f64 },
    /// Circle at `at` showing the area around `source` enlarged `zoom` times.
    Magnify { at: (f64, f64), source: (f64, f64), radius: f64, zoom: f64 },
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Annotate {
    pub marks: Vec<Mark>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Cover {
    #[default]
    Solid,
    Blur,
    Pixelate,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RedactImage {
    pub areas: Vec<Rect>,
    pub cover: Cover,
    pub color: Color,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum CollageLayout {
    #[default]
    Grid,
    Row,
    Column,
    /// First image large, the rest in a strip.
    Featured,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Collage {
    /// Files in the order to place them.
    pub order: Vec<PathBuf>,
    pub layout: CollageLayout,
    /// Output width in pixels; 0 = automatic.
    pub width: u32,
    pub spacing: u32,
    pub radius: u32,
    pub background: Color,
}

/// Metadata edits. `strip_all` wins over `set`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Metadata {
    pub strip_all: bool,
    pub strip_location: bool,
    /// Tag name -> value; an empty value removes the tag. Names are the ones `read_metadata` returns.
    pub set: BTreeMap<String, String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Trim {
    pub start: f64,
    /// Seconds; None = to the end.
    pub end: Option<f64>,
    /// Audio only: also cut silence at both ends.
    pub trim_silence: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CropVideo {
    pub rect: Rect,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Speed {
    /// 0.25..=4.0
    pub factor: f64,
    pub keep_pitch: bool,
}

impl Default for Speed {
    fn default() -> Self {
        Speed { factor: 2.0, keep_pitch: true }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    /// Seconds into the video. Empty with `every` = 0 means one frame from the middle.
    pub times: Vec<f64>,
    /// Also a frame every N seconds (0 = off).
    pub every: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "mode", rename_all = "snake_case")]
pub enum Split {
    At { points: Vec<f64> },
    Equal { parts: u32 },
    /// PDFs: every page on its own.
    EachPage,
}

impl Default for Split {
    fn default() -> Self {
        Split::EachPage
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Join {
    /// Files in order. Video: the first one sets the frame size.
    pub order: Vec<PathBuf>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RedactVideo {
    pub areas: Vec<TimedArea>,
    pub cover: Cover,
    pub color: Color,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TimedArea {
    pub rect: Rect,
    pub start: f64,
    /// None = until the end.
    pub end: Option<f64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Normalize {
    /// Integrated loudness, LUFS.
    pub target: f64,
    /// Maximum true peak, dBTP.
    pub true_peak: f64,
    /// Loudness range, LU.
    pub range: f64,
}

impl Default for Normalize {
    fn default() -> Self {
        Normalize { target: -14.0, true_peak: -1.0, range: 11.0 }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Channels {
    pub mono: bool,
    pub left_db: f64,
    pub right_db: f64,
    pub swap: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Aspect {
    #[default]
    Landscape,
    Portrait,
    Square,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Visualize {
    /// false = animated waveform video, true = a single still image of the waveform.
    pub still: bool,
    pub aspect: Aspect,
    pub color: Color,
    pub background: Color,
    /// Optional cover image shown behind the waveform.
    pub image: Option<PathBuf>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Bleep {
    pub ranges: Vec<(f64, f64)>,
    /// false = 1 kHz beep, true = silence.
    pub silence: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Merge {
    pub order: Vec<PathBuf>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct PageRef {
    /// 0-based page in the source PDF.
    pub page: u32,
    /// Extra clockwise rotation: 0, 90, 180, 270.
    pub rotate: u16,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Organize {
    /// The new document, page by page; pages may repeat (duplicate) or be left out (remove).
    pub pages: Vec<PageRef>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RedactPdf {
    /// (0-based page, rectangle in PDF points from the top-left of the page)
    pub areas: Vec<(u32, Rect)>,
    /// Also cover every match of these words (case-insensitive).
    pub terms: Vec<String>,
    pub color: Color,
}

/// Parameters for one tool run, tagged so editors can send `{"tool":"trim","start":1.5,...}`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "tool", rename_all = "snake_case")]
pub enum Params {
    Compress(Compress),
    CropImage(CropImage),
    EditImage(EditImage),
    Annotate(Annotate),
    RedactImage(RedactImage),
    CutOut,
    Metadata(Metadata),
    CreatePdf,
    Collage(Collage),
    Trim(Trim),
    CropVideo(CropVideo),
    Speed(Speed),
    Mute,
    Snapshot(Snapshot),
    Split(Split),
    Join(Join),
    RedactVideo(RedactVideo),
    Normalize(Normalize),
    Channels(Channels),
    Visualize(Visualize),
    Bleep(Bleep),
    Merge(Merge),
    Organize(Organize),
    RedactPdf(RedactPdf),
    Extract,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roundtrip(p: Params) -> serde_json::Value {
        let v = serde_json::to_value(&p).expect("serialises");
        let back: Params = serde_json::from_value(v.clone()).expect("parses back");
        assert_eq!(back, p);
        v
    }

    #[test]
    fn every_editor_payload_round_trips_through_json() {
        let c = Color { r: 255, g: 0, b: 0, a: 255 };
        let r = Rect { x: 1.0, y: 2.0, w: 30.0, h: 40.0 };
        roundtrip(Params::Compress(Compress { squeeze: Squeeze::TargetKb { kb: 500 }, max_side: Some(1920), format: Some(Format::Webp) }));
        roundtrip(Params::CropImage(CropImage { rect: Some(r), rotate: 90, flip_h: true, flip_v: false }));
        roundtrip(Params::EditImage(EditImage { exposure: 12.5, ..Default::default() }));
        roundtrip(Params::Annotate(Annotate {
            marks: vec![
                Mark::Arrow { from: (0.0, 0.0), to: (5.0, 5.0), color: c, width: 4.0 },
                Mark::Text { at: (3.0, 4.0), text: "Résumé ✓ 写真".into(), size: 24.0, color: c, background: None },
                Mark::Callout { at: (1.0, 1.0), number: 3, color: c, size: 28.0 },
            ],
        }));
        roundtrip(Params::RedactImage(RedactImage { areas: vec![r], cover: Cover::Pixelate, color: c }));
        roundtrip(Params::CutOut);
        roundtrip(Params::Metadata(Metadata { strip_all: false, strip_location: true, set: [("Title".to_string(), String::new())].into() }));
        roundtrip(Params::Collage(Collage { order: vec!["a b.jpg".into()], layout: CollageLayout::Featured, ..Default::default() }));
        roundtrip(Params::Trim(Trim { start: 1.5, end: None, trim_silence: true }));
        roundtrip(Params::Split(Split::At { points: vec![10.0, 20.5] }));
        roundtrip(Params::Split(Split::EachPage));
        roundtrip(Params::RedactVideo(RedactVideo { areas: vec![TimedArea { rect: r, start: 0.0, end: Some(3.0) }], cover: Cover::Blur, color: c }));
        roundtrip(Params::Bleep(Bleep { ranges: vec![(1.0, 2.0)], silence: false }));
        roundtrip(Params::Organize(Organize { pages: vec![PageRef { page: 2, rotate: 90 }, PageRef { page: 0, rotate: 0 }] }));
        roundtrip(Params::RedactPdf(RedactPdf { areas: vec![(0, r)], terms: vec!["secret".into()], color: c }));
    }

    #[test]
    fn editors_send_tags_in_snake_case() {
        let v = serde_json::to_value(Params::CropVideo(CropVideo::default())).unwrap();
        assert_eq!(v["tool"], "crop_video");
        let v = serde_json::to_value(Params::Compress(Compress::default())).unwrap();
        assert_eq!(v["squeeze"]["mode"], "level");
        assert_eq!(v["squeeze"]["level"], "Medium");
        let v = serde_json::to_value(Params::Split(Split::Equal { parts: 3 })).unwrap();
        assert_eq!((v["tool"].as_str(), v["mode"].as_str(), v["parts"].as_u64()), (Some("split"), Some("equal"), Some(3)));
    }
}
