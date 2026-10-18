//! Settings, welcome, details and tool editor windows (WebView2).

use std::path::PathBuf;

use windows::Win32::Foundation::POINT;

use crate::catalog::ToolId;

pub fn open_settings() {}
pub fn open_welcome() {}
pub fn open_details(_title: &str, _text: &str) {}
pub fn open_editor(tool: ToolId, files: Vec<PathBuf>, anchor: POINT) {
    crate::app::run_tool_with(tool, crate::app::default_params(tool), files, anchor);
}
