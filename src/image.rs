//! Images: JPG, PNG, WebP, AVIF, HEIC, TIFF, BMP, ICO, camera RAW and SVG.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::catalog::{Format, ToolId};
use crate::ops::{Ctx, OpError, OpResult, Outputs};
use crate::tools::{Params, Rect};

pub fn heic_encoder_available() -> bool {
    false
}

pub fn cutout_available() -> bool {
    false
}

pub fn convert(_input: &Path, to: Format, _ctx: &Ctx) -> OpResult<Outputs> {
    Err(OpError::Unsupported(format!("Converting images to {} isn't built yet", to.label())))
}

pub fn tool(tool: ToolId, _inputs: &[PathBuf], _params: &Params, _ctx: &Ctx) -> OpResult<Outputs> {
    Err(OpError::Unsupported(format!("{tool:?} for images isn't built yet")))
}

/// A PNG or JPG copy no larger than `max_side`, for editor windows (handles HEIC, RAW, SVG).
pub fn preview(_input: &Path, _max_side: u32) -> OpResult<PathBuf> {
    Err(OpError::Unsupported("image preview isn't built yet".into()))
}

/// Width and height in pixels after EXIF orientation.
pub fn dimensions(_input: &Path) -> OpResult<(u32, u32)> {
    Err(OpError::Unsupported("image dimensions isn't built yet".into()))
}

pub fn read_metadata(_input: &Path) -> OpResult<BTreeMap<String, String>> {
    Ok(BTreeMap::new())
}

/// Faces, in source pixels, for the redact window.
pub fn detect_faces(_input: &Path) -> OpResult<Vec<Rect>> {
    Ok(vec![])
}

/// Words found by OCR, in source pixels, for the redact window.
pub fn detect_text(_input: &Path) -> OpResult<Vec<(String, Rect)>> {
    Ok(vec![])
}
