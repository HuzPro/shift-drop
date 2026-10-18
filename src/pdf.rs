//! PDFs through the bundled PDFium.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::catalog::{Format, ToolId};
use crate::ops::{Ctx, OpError, OpResult, Outputs};
use crate::tools::{Params, Rect};

pub fn convert(_input: &Path, to: Format, _ctx: &Ctx) -> OpResult<Outputs> {
    Err(OpError::Unsupported(format!("PDF to {} isn't built yet", to.label())))
}

pub fn tool(tool: ToolId, _inputs: &[PathBuf], _params: &Params, _ctx: &Ctx) -> OpResult<Outputs> {
    Err(OpError::Unsupported(format!("{tool:?} for PDFs isn't built yet")))
}

pub fn page_count(_input: &Path) -> OpResult<u32> {
    Err(OpError::Unsupported("page count isn't built yet".into()))
}

/// Page size in points (1/72 inch), after the page's own rotation.
pub fn page_size(_input: &Path, _page: u32) -> OpResult<(f64, f64)> {
    Err(OpError::Unsupported("page size isn't built yet".into()))
}

/// A PNG of one page in the temp folder, no larger than `max_side`.
pub fn render_page(_input: &Path, _page: u32, _max_side: u32) -> OpResult<PathBuf> {
    Err(OpError::Unsupported("page render isn't built yet".into()))
}

/// Every case-insensitive match of `term`: (0-based page, rectangle in points from top-left).
pub fn find_text(_input: &Path, _term: &str) -> OpResult<Vec<(u32, Rect)>> {
    Ok(vec![])
}

pub fn read_metadata(_input: &Path) -> OpResult<BTreeMap<String, String>> {
    Ok(BTreeMap::new())
}
