//! Audio, video and GIF through the bundled ffmpeg.

mod convert;
mod editor;
mod ff;
mod tools;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::catalog::{Format, ToolId};
use crate::naming::{Pending, stem_ext};
use crate::ops::{Ctx, OpError, OpResult, Outputs};
use crate::tools::Params;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct MediaInfo {
    pub duration: f64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub has_video: bool,
    pub has_audio: bool,
    pub video_codec: String,
    pub audio_codec: String,
    pub audio_channels: u32,
    pub size_bytes: u64,
}

pub fn convert(input: &Path, to: Format, ctx: &Ctx) -> OpResult<Outputs> {
    convert::convert(input, to, ctx)
}

pub fn tool(tool: ToolId, inputs: &[PathBuf], params: &Params, ctx: &Ctx) -> OpResult<Outputs> {
    tools::tool(tool, inputs, params, ctx)
}

pub fn probe(input: &Path) -> OpResult<MediaInfo> {
    Ok(Info::of(input)?.media())
}

/// A file the editor's <video>/<audio> element can play: the input itself when it already can,
/// otherwise a small H.264/AAC (or AAC-only) copy in the temp folder.
pub fn playable(input: &Path) -> OpResult<PathBuf> {
    editor::playable(input)
}

/// Peak level per bucket, 0..=1, for waveform drawing.
pub fn waveform(input: &Path, buckets: usize) -> OpResult<Vec<f32>> {
    editor::waveform(input, buckets)
}

/// One frame at `t` seconds as a PNG in the temp folder, no larger than `max_side`.
pub fn frame(input: &Path, t: f64, max_side: u32) -> OpResult<PathBuf> {
    editor::frame(input, t, max_side)
}

/// Container tags as they are, stream tags as `"<stream index>:<tag>"`. `Metadata.set` takes the
/// same names.
pub fn read_metadata(input: &Path) -> OpResult<BTreeMap<String, String>> {
    let info = Info::of(input)?;
    let mut m = info.tags.clone();
    for s in &info.streams {
        for (k, v) in &s.tags {
            m.insert(format!("{}:{k}", s.index), v.clone());
        }
    }
    Ok(m)
}

/// `%TEMP%\ShiftDrop\<sub>`, created if needed.
fn work_dir(sub: &str) -> OpResult<PathBuf> {
    let d = std::env::temp_dir().join("ShiftDrop").join(sub);
    std::fs::create_dir_all(&d)?;
    Ok(d)
}

/// A scratch file (palettes and the like) that deletes itself when dropped.
fn work_file(name: &str) -> OpResult<Pending> {
    Ok(Pending::new(work_dir("work")?.join(name))?)
}

#[derive(Clone, Debug, Default)]
struct Stream {
    index: usize,
    /// "video", "audio", "subtitle", "data" or "attachment"
    kind: String,
    codec: String,
    /// Cover art rather than real video.
    pic: bool,
    /// As displayed, after the rotation flag.
    width: u32,
    height: u32,
    fps: f64,
    pix_fmt: String,
    channels: u32,
    layout: String,
    sample_rate: u32,
    bits: u32,
    tags: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Default)]
struct Info {
    duration: f64,
    size: u64,
    tags: BTreeMap<String, String>,
    streams: Vec<Stream>,
}

fn num(v: &Value) -> f64 {
    match v {
        Value::Number(n) => n.as_f64().unwrap_or(0.0),
        Value::String(s) => s.parse().unwrap_or(0.0),
        _ => 0.0,
    }
}

fn ratio(v: &Value) -> f64 {
    let s = v.as_str().unwrap_or("");
    match s.split_once('/') {
        Some((n, d)) => {
            let (n, d) = (n.parse::<f64>().unwrap_or(0.0), d.parse::<f64>().unwrap_or(0.0));
            if d > 0.0 { n / d } else { 0.0 }
        }
        None => s.parse().unwrap_or(0.0),
    }
}

fn tags(v: &Value) -> BTreeMap<String, String> {
    v.as_object()
        .map(|o| o.iter().map(|(k, v)| (k.clone(), v.as_str().map_or_else(|| v.to_string(), str::to_string))).collect())
        .unwrap_or_default()
}

/// "an MP4", "a WAV": the article for an extension read out loud.
fn a_or_an(ext: &str) -> String {
    let up = ext.to_uppercase();
    // spelled out letter by letter, except the ones said as words
    let an = !matches!(ext, "flac" | "wav" | "webm" | "mov" | "gif" | "webp")
        && up.starts_with(['A', 'E', 'F', 'H', 'I', 'L', 'M', 'N', 'O', 'R', 'S', 'X']);
    format!("{} {up}", if an { "an" } else { "a" })
}

fn damaged(input: &Path) -> OpError {
    let ext = stem_ext(input).1;
    if ext.is_empty() {
        OpError::BadInput("This file looks damaged or isn't a media file.".into())
    } else {
        OpError::BadInput(format!("This file looks damaged or isn't really {}.", a_or_an(&ext)))
    }
}

impl Info {
    fn of(input: &Path) -> OpResult<Info> {
        let size = std::fs::metadata(input)
            .map_err(|_| OpError::BadInput("This file can't be opened. It may have been moved or deleted.".into()))?
            .len();
        if size == 0 {
            return Err(OpError::BadInput("This file is empty.".into()));
        }
        let j = ff::ffprobe_json(input).map_err(|e| match e {
            OpError::BadInput(_) => damaged(input),
            e => e,
        })?;
        let f = &j["format"];
        let mut info = Info { duration: num(&f["duration"]), size, tags: tags(&f["tags"]), streams: vec![] };
        let mut longest: f64 = 0.0;
        for s in j["streams"].as_array().into_iter().flatten() {
            let mut st = Stream {
                index: num(&s["index"]) as usize,
                kind: s["codec_type"].as_str().unwrap_or("").into(),
                codec: s["codec_name"].as_str().unwrap_or("").into(),
                pic: num(&s["disposition"]["attached_pic"]) > 0.0,
                width: num(&s["width"]) as u32,
                height: num(&s["height"]) as u32,
                fps: ratio(&s["avg_frame_rate"]),
                pix_fmt: s["pix_fmt"].as_str().unwrap_or("").into(),
                channels: num(&s["channels"]) as u32,
                layout: s["channel_layout"].as_str().unwrap_or("").into(),
                sample_rate: num(&s["sample_rate"]) as u32,
                bits: num(&s["bits_per_raw_sample"]).max(num(&s["bits_per_sample"])) as u32,
                tags: tags(&s["tags"]),
            };
            if !(st.fps > 0.0 && st.fps < 1000.0) {
                st.fps = ratio(&s["r_frame_rate"]);
            }
            let rot = s["side_data_list"]
                .as_array()
                .into_iter()
                .flatten()
                .find_map(|d| d.get("rotation").map(num))
                .unwrap_or_else(|| st.tags.get("rotate").and_then(|r| r.parse().ok()).unwrap_or(0.0));
            if (rot.abs() as i64) % 180 == 90 {
                std::mem::swap(&mut st.width, &mut st.height);
            }
            longest = longest.max(num(&s["duration"]));
            info.streams.push(st);
        }
        if info.duration <= 0.0 {
            info.duration = longest;
        }
        let real = info.video().is_some() || info.audio().next().is_some();
        if !real {
            return Err(damaged(input));
        }
        Ok(info)
    }

    /// The main video stream (not cover art).
    fn video(&self) -> Option<&Stream> {
        self.streams.iter().find(|s| s.kind == "video" && !s.pic && s.width > 0)
    }

    fn audio(&self) -> impl Iterator<Item = &Stream> {
        self.streams.iter().filter(|s| s.kind == "audio" && s.channels > 0)
    }

    fn cover(&self) -> Option<&Stream> {
        self.streams.iter().find(|s| s.pic && matches!(s.codec.as_str(), "mjpeg" | "png" | "bmp"))
    }

    fn media(&self) -> MediaInfo {
        let v = self.video();
        let a = self.audio().next();
        MediaInfo {
            duration: self.duration,
            width: v.map_or(0, |v| v.width),
            height: v.map_or(0, |v| v.height),
            fps: v.map_or(0.0, |v| v.fps),
            has_video: v.is_some(),
            has_audio: a.is_some(),
            video_codec: v.map_or(String::new(), |v| v.codec.clone()),
            audio_codec: a.map_or(String::new(), |a| a.codec.clone()),
            audio_channels: a.map_or(0, |a| a.channels),
            size_bytes: self.size,
        }
    }

    /// Frame rate to use when one has to be fixed (AVI, speed changes): the average, or 30.
    fn fps(&self) -> f64 {
        self.video().map(|v| v.fps).filter(|f| *f >= 1.0 && *f <= 240.0).unwrap_or(30.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn articles_follow_how_the_extension_is_said() {
        assert_eq!(a_or_an("mp4"), "an MP4");
        assert_eq!(a_or_an("mkv"), "an MKV");
        assert_eq!(a_or_an("avi"), "an AVI");
        assert_eq!(a_or_an("wav"), "a WAV");
        assert_eq!(a_or_an("flac"), "a FLAC");
        assert_eq!(a_or_an("wmv"), "a WMV");
        assert_eq!(a_or_an("ogg"), "an OGG");
        assert_eq!(a_or_an("gif"), "a GIF");
        assert_eq!(a_or_an("3gp"), "a 3GP");
    }

    #[test]
    fn frame_rates_parse_from_fractions_and_ignore_zero_denominators() {
        assert!((ratio(&Value::from("30000/1001")) - 29.97).abs() < 0.01);
        assert_eq!(ratio(&Value::from("0/0")), 0.0);
        assert_eq!(ratio(&Value::from("")), 0.0);
        assert_eq!(ratio(&Value::from("25")), 25.0);
    }
}
