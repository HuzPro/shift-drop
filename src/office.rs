//! Word, Excel and PowerPoint documents through the installed Office (or LibreOffice).

use std::path::Path;

use crate::catalog::Format;
use crate::ops::{Ctx, OpError, OpResult, Outputs};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum App {
    Word,
    Excel,
    PowerPoint,
}

pub fn available(_app: App) -> bool {
    false
}

pub fn convert(_input: &Path, to: Format, _ctx: &Ctx) -> OpResult<Outputs> {
    Err(OpError::Unsupported(format!("Office to {} isn't built yet", to.label())))
}
