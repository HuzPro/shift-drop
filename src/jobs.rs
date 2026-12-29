//! Runs a chosen wedge on worker threads and keeps what the progress card and Undo need.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use crate::catalog::{Format, Kind, ToolId, kind_of};
use crate::ops::{Ctx, OpError, Progress};
use crate::settings::Prefs;
use crate::tools::Params;

#[derive(Clone, Debug)]
pub enum Work {
    Convert(Format),
    Tool(ToolId, Params),
    Zip,
}

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub id: u64,
    pub title: String,
    pub total: usize,
    pub done: usize,
    pub failed: Vec<(String, String)>,
    pub outputs: Vec<PathBuf>,
    pub fraction: f32,
    pub finished: bool,
    pub cancelled: bool,
    pub undone: bool,
    pub relocated: bool,
}

pub struct Job {
    pub id: u64,
    pub started: Instant,
    cancel: Arc<AtomicBool>,
    state: Mutex<Snapshot>,
    slots: Vec<AtomicU32>,
}

struct FileProgress<'a> {
    milli: &'a AtomicU32,
    cancel: &'a AtomicBool,
}

impl Progress for FileProgress<'_> {
    fn set(&self, f: f32) {
        self.milli.store((f.clamp(0.0, 1.0) * 1000.0) as u32, Ordering::Relaxed);
    }
    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

static NEXT: AtomicU64 = AtomicU64::new(1);

impl Job {
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn snapshot(&self) -> Snapshot {
        let mut s = self.state.lock().unwrap().clone();
        if !s.finished && s.total > 0 {
            let partial: f32 = self.slots.iter().map(|m| m.load(Ordering::Relaxed) as f32 / 1000.0).sum();
            s.fraction = ((s.done + s.failed.len()) as f32 + partial).min(s.total as f32) / s.total as f32;
        }
        s
    }

    pub fn mark_undone(&self) {
        self.state.lock().unwrap().undone = true;
    }
}

fn file_name(p: &std::path::Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string())
}

/// How many files to work on at once: media encoders already use every core.
fn lanes(inputs: &[PathBuf], work: &Work) -> usize {
    let heavy = inputs.iter().any(|p| matches!(kind_of(p), Kind::Video | Kind::Audio | Kind::Gif | Kind::Word | Kind::Sheet | Kind::Slides));
    let cutout = matches!(work, Work::Tool(ToolId::CutOut, _));
    if heavy || cutout {
        1
    } else {
        std::thread::available_parallelism().map(|n| (n.get() / 2).clamp(1, 4)).unwrap_or(2)
    }
}

pub fn start(title: String, work: Work, inputs: Vec<PathBuf>, prefs: Prefs) -> Arc<Job> {
    let units: Vec<Vec<PathBuf>> = match &work {
        Work::Tool(t, _) if crate::run::takes_all_files(*t) => vec![inputs.clone()],
        Work::Zip => vec![inputs.clone()],
        _ => inputs.iter().map(|p| vec![p.clone()]).collect(),
    };
    let lanes = lanes(&inputs, &work).min(units.len().max(1));
    let job = Arc::new(Job {
        id: NEXT.fetch_add(1, Ordering::Relaxed),
        started: Instant::now(),
        cancel: Arc::new(AtomicBool::new(false)),
        state: Mutex::new(Snapshot { title, total: units.len(), ..Default::default() }),
        slots: (0..lanes).map(|_| AtomicU32::new(0)).collect(),
    });
    {
        let mut s = job.state.lock().unwrap();
        s.id = job.id;
    }
    let j = job.clone();
    std::thread::spawn(move || {
        let next = AtomicU64::new(0);
        std::thread::scope(|scope| {
            for lane in 0..lanes {
                let (j, units, work, prefs, next) = (&j, &units, &work, &prefs, &next);
                scope.spawn(move || {
                    let _com = crate::com::Com::mta();
                    loop {
                        let i = next.fetch_add(1, Ordering::Relaxed) as usize;
                        if i >= units.len() || j.cancel.load(Ordering::Relaxed) {
                            break;
                        }
                        let unit = &units[i];
                        j.slots[lane].store(0, Ordering::Relaxed);
                        let prog = FileProgress { milli: &j.slots[lane], cancel: &j.cancel };
                        let ctx = Ctx { progress: &prog, prefs };
                        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match work {
                            Work::Convert(f) => crate::run::convert(&unit[0], *f, &ctx),
                            Work::Tool(t, p) => crate::run::tool(*t, unit, p, &ctx),
                            Work::Zip => crate::archive::zip_files(unit, &ctx),
                        }))
                        .unwrap_or_else(|_| Err(OpError::Failed("Something went wrong inside ShiftDrop.".into())));
                        j.slots[lane].store(0, Ordering::Relaxed);
                        let mut s = j.state.lock().unwrap();
                        match r {
                            Ok(outs) => {
                                let fb = crate::naming::fallback_dir();
                                let asked_fb = prefs.output_dir.as_deref().is_some_and(|d| d.starts_with(&fb));
                                let from_fb = unit[0].starts_with(&fb);
                                if !asked_fb && !from_fb {
                                    s.relocated |= outs.iter().any(|o| o.starts_with(&fb));
                                }
                                s.outputs.extend(outs);
                                s.done += 1;
                            }
                            Err(OpError::Cancelled) => {}
                            Err(e) => {
                                crate::log::write(&format!("{}: {e}", unit[0].display()));
                                s.failed.push((file_name(&unit[0]), e.to_string()));
                            }
                        }
                    }
                });
            }
        });
        let mut s = j.state.lock().unwrap();
        s.cancelled = j.cancel.load(Ordering::Relaxed);
        s.finished = true;
        s.fraction = 1.0;
    });
    job
}

/// Jobs this session, newest last, for the card and the tray's Undo list.
pub struct Ledger {
    pub jobs: Vec<Arc<Job>>,
}

impl Ledger {
    pub fn latest(&self) -> Option<&Arc<Job>> {
        self.jobs.last()
    }

    pub fn running(&self) -> usize {
        self.jobs.iter().filter(|j| !j.snapshot().finished).count()
    }

    pub fn push(&mut self, j: Arc<Job>) {
        self.jobs.push(j);
        if self.jobs.len() > 30 {
            self.jobs.remove(0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_output_dir_receives_converted_files_and_archives() {
        let base = std::env::temp_dir().join(format!("shiftdrop-outdir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let src_dir = base.join("src");
        let out_dir = base.join("custom-out").join("nested");
        std::fs::create_dir_all(&src_dir).unwrap();
        let md = src_dir.join("note.md");
        std::fs::write(&md, "# Hello\n\nBody text.\n").unwrap();

        let prefs = Prefs { output_dir: Some(out_dir.clone()), ..Default::default() };
        let job = start("Convert".into(), Work::Convert(Format::Html), vec![md.clone()], prefs.clone());
        while !job.snapshot().finished {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let snap = job.snapshot();
        assert!(snap.failed.is_empty(), "{:?}", snap.failed);
        assert_eq!(snap.outputs, vec![out_dir.join("note.html")]);
        assert!(!snap.relocated);
        assert!(!src_dir.join("note.html").exists());

        let zip_job = start("Zip".into(), Work::Zip, vec![md], prefs);
        while !zip_job.snapshot().finished {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let zsnap = zip_job.snapshot();
        assert!(zsnap.failed.is_empty(), "{:?}", zsnap.failed);
        assert_eq!(zsnap.outputs, vec![out_dir.join("note.zip")]);
        assert!(!zsnap.relocated);
        let _ = std::fs::remove_dir_all(&base);
    }
}
