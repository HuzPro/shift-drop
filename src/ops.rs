//! The contract every back-end implements: errors, progress, and the per-job context.

use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use crate::settings::Prefs;

#[derive(Debug)]
pub enum OpError {
    /// The user pressed cancel. Outputs must already be cleaned up.
    Cancelled,
    /// This machine can't do it (missing encoder, Office not installed, ...). Shown as-is.
    Unsupported(String),
    /// The input is corrupt, empty, password-protected or not what its extension says. Shown as-is.
    BadInput(String),
    /// An external tool or OS API failed. Shown as-is, so keep it to one line plus the useful tail.
    Failed(String),
    Io(std::io::Error),
}

impl fmt::Display for OpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OpError::Cancelled => f.write_str("Cancelled"),
            OpError::Unsupported(s) | OpError::BadInput(s) | OpError::Failed(s) => f.write_str(s),
            OpError::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for OpError {}

impl From<std::io::Error> for OpError {
    fn from(e: std::io::Error) -> Self {
        OpError::Io(e)
    }
}

impl From<windows_core::Error> for OpError {
    fn from(e: windows_core::Error) -> Self {
        OpError::Failed(e.message())
    }
}

pub type OpResult<T> = Result<T, OpError>;

/// Progress for one job. Back-ends call `set` with 0..=1 for the file they are on and poll
/// `cancelled` between chunks (and kill child processes when it turns true).
pub trait Progress: Send + Sync {
    fn set(&self, fraction: f32);
    fn cancelled(&self) -> bool;
}

/// Progress sink for tests and the CLI.
#[derive(Default)]
pub struct Tracker {
    milli: AtomicU32,
    cancel: AtomicBool,
}

impl Tracker {
    pub fn fraction(&self) -> f32 {
        self.milli.load(Ordering::Relaxed) as f32 / 1000.0
    }
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}

impl Progress for Tracker {
    fn set(&self, fraction: f32) {
        self.milli.store((fraction.clamp(0.0, 1.0) * 1000.0) as u32, Ordering::Relaxed);
    }
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

pub struct Ctx<'a> {
    pub progress: &'a dyn Progress,
    pub prefs: &'a Prefs,
}

impl Ctx<'_> {
    pub fn check(&self) -> OpResult<()> {
        if self.progress.cancelled() { Err(OpError::Cancelled) } else { Ok(()) }
    }

    /// Places a desired output path in `prefs.output_dir` when set, otherwise beside the original.
    pub fn dest(&self, want: PathBuf) -> PathBuf {
        crate::naming::place(want, self.prefs.output_dir.as_deref())
    }

    /// Like `dest`, and also shortens the stem so the whole path stays under MAX_PATH.
    pub fn dest_fit(&self, want: PathBuf, keep: usize) -> PathBuf {
        crate::naming::fit_path(self.dest(want), keep)
    }
}

/// What a finished operation produced, newest first in the undo log.
pub type Outputs = Vec<PathBuf>;
