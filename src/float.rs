//! The Float shelf: a small glass tray that holds files so you can drag them out later.

use std::path::PathBuf;

use windows::Win32::Foundation::POINT;
use windows::core::Result;

pub fn init() -> Result<()> {
    Ok(())
}

pub fn add(_files: Vec<PathBuf>, _anchor: POINT) {}
