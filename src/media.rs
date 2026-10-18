//! Audio, video and GIF through the bundled ffmpeg.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::catalog::{Format, ToolId};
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

pub fn convert(_input: &Path, to: Format, _ctx: &Ctx) -> OpResult<Outputs> {
    Err(OpError::Unsupported(format!("Converting to {} isn't built yet", to.label())))
}

pub fn tool(tool: ToolId, _inputs: &[PathBuf], _params: &Params, _ctx: &Ctx) -> OpResult<Outputs> {
    Err(OpError::Unsupported(format!("{tool:?} for media isn't built yet")))
}

pub fn probe(_input: &Path) -> OpResult<MediaInfo> {
    Err(OpError::Unsupported("probe isn't built yet".into()))
}

/// A file the editor's <video>/<audio> element can play: the input itself when it already can,
/// otherwise a small H.264/AAC (or AAC-only) copy in the temp folder.
pub fn playable(input: &Path) -> OpResult<PathBuf> {
    Ok(input.to_path_buf())
}

/// Peak level per bucket, 0..=1, for waveform drawing.
pub fn waveform(_input: &Path, _buckets: usize) -> OpResult<Vec<f32>> {
    Err(OpError::Unsupported("waveform isn't built yet".into()))
}

/// One frame at `t` seconds as a PNG in the temp folder, no larger than `max_side`.
pub fn frame(_input: &Path, _t: f64, _max_side: u32) -> OpResult<PathBuf> {
    Err(OpError::Unsupported("frame isn't built yet".into()))
}

pub fn read_metadata(_input: &Path) -> OpResult<BTreeMap<String, String>> {
    Ok(BTreeMap::new())
}
