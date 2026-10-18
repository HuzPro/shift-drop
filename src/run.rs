//! Routes a wedge to the back-end for the file kind.

use std::path::{Path, PathBuf};

use crate::catalog::{Caps, Format, Kind, ToolId, kind_of};
use crate::ops::{Ctx, OpError, OpResult, Outputs};
use crate::tools::Params;
use crate::{archive, image, media, office, pdf, text};

pub fn caps() -> Caps {
    Caps {
        heic_encode: image::heic_encoder_available(),
        word: office::available(office::App::Word),
        excel: office::available(office::App::Excel),
        powerpoint: office::available(office::App::PowerPoint),
        cutout_model: image::cutout_available(),
    }
}

/// Convert one file. Outputs land beside it (see `naming`).
pub fn convert(input: &Path, to: Format, ctx: &Ctx) -> OpResult<Outputs> {
    ctx.check()?;
    match kind_of(input) {
        Kind::Image | Kind::Svg => image::convert(input, to, ctx),
        Kind::Audio | Kind::Video | Kind::Gif => media::convert(input, to, ctx),
        Kind::Pdf if to == Format::Docx => office::convert(input, to, ctx),
        Kind::Pdf => pdf::convert(input, to, ctx),
        Kind::Word | Kind::Sheet | Kind::Slides => office::convert(input, to, ctx),
        Kind::Csv | Kind::Markdown | Kind::Html | Kind::Text | Kind::Subtitle => text::convert(input, to, ctx),
        Kind::Archive | Kind::Folder => archive::convert(input, to, ctx),
        Kind::Other => Err(OpError::Unsupported("ShiftDrop doesn't know this kind of file".into())),
    }
}

/// Tools that take every dropped file in one go; the rest run once per file.
pub fn takes_all_files(tool: ToolId) -> bool {
    matches!(tool, ToolId::Join | ToolId::Merge | ToolId::Collage | ToolId::CreatePdf)
}

/// Run a tool on `inputs` (one file, or all of them for `takes_all_files` tools).
pub fn tool(tool: ToolId, inputs: &[PathBuf], params: &Params, ctx: &Ctx) -> OpResult<Outputs> {
    ctx.check()?;
    let first = inputs.first().ok_or_else(|| OpError::BadInput("No files".into()))?;
    match kind_of(first) {
        Kind::Image | Kind::Svg => image::tool(tool, inputs, params, ctx),
        Kind::Audio | Kind::Video | Kind::Gif => media::tool(tool, inputs, params, ctx),
        Kind::Pdf => pdf::tool(tool, inputs, params, ctx),
        Kind::Archive => archive::tool(tool, inputs, params, ctx),
        _ => Err(OpError::Unsupported(format!("{tool:?} isn't available for this file"))),
    }
}
