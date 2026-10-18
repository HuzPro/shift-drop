//! ZIP, TAR and GZIP archives; RAR and 7z are unpacked with Windows' own tar.exe.

use std::path::{Path, PathBuf};

use crate::catalog::{Format, ToolId};
use crate::ops::{Ctx, OpError, OpResult, Outputs};
use crate::tools::Params;

pub fn convert(_input: &Path, to: Format, _ctx: &Ctx) -> OpResult<Outputs> {
    Err(OpError::Unsupported(format!("Repacking to {} isn't built yet", to.label())))
}

pub fn tool(tool: ToolId, _inputs: &[PathBuf], _params: &Params, _ctx: &Ctx) -> OpResult<Outputs> {
    Err(OpError::Unsupported(format!("{tool:?} for archives isn't built yet")))
}

/// Zip several files and folders into one archive beside the first one (the Zip action).
pub fn zip_files(_files: &[PathBuf], _ctx: &Ctx) -> OpResult<Outputs> {
    Err(OpError::Unsupported("Zip isn't built yet".into()))
}
