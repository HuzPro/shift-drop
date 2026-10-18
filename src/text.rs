//! CSV/TSV, Markdown, HTML, plain text and subtitles.

use std::path::Path;

use crate::catalog::Format;
use crate::ops::{Ctx, OpError, OpResult, Outputs};

pub fn convert(_input: &Path, to: Format, _ctx: &Ctx) -> OpResult<Outputs> {
    Err(OpError::Unsupported(format!("Converting to {} isn't built yet", to.label())))
}
