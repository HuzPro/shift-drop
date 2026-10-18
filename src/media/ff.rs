//! Running the bundled ffmpeg/ffprobe (no console window, progress from `-progress`, killed on
//! cancel) and picking encoders this PC can actually use.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::io::{BufRead, BufReader, Read};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use windows::Win32::System::Threading::CREATE_NO_WINDOW;

use crate::deps;
use crate::ops::{Ctx, OpError, OpResult};

/// An ffmpeg argument list.
#[derive(Default, Clone)]
pub struct Args(pub Vec<OsString>);

impl Args {
    pub fn a(&mut self, s: impl AsRef<OsStr>) -> &mut Self {
        self.0.push(s.as_ref().to_owned());
        self
    }

    pub fn all<S: AsRef<OsStr>>(&mut self, items: impl IntoIterator<Item = S>) -> &mut Self {
        self.0.extend(items.into_iter().map(|s| s.as_ref().to_owned()));
        self
    }

    pub fn input(&mut self, p: &Path) -> &mut Self {
        self.a("-i").a(p)
    }
}

fn exe(p: Option<PathBuf>) -> OpResult<PathBuf> {
    p.ok_or_else(|| OpError::Unsupported("ShiftDrop's media helper (ffmpeg) is missing. Reinstall ShiftDrop.".into()))
}

pub fn command(p: &Path) -> Command {
    let mut c = Command::new(p);
    c.creation_flags(CREATE_NO_WINDOW.0).stdin(Stdio::null());
    c
}

pub fn ffmpeg_cmd() -> OpResult<Command> {
    Ok(command(&exe(deps::ffmpeg())?))
}

/// Runs ffmpeg; progress maps `dur` seconds of output onto `span`. Returns stderr.
pub fn run(args: &Args, ctx: &Ctx, dur: f64, span: (f32, f32)) -> OpResult<String> {
    run_at(args, ctx, dur, span, "error")
}

pub fn run_at(args: &Args, ctx: &Ctx, dur: f64, span: (f32, f32), loglevel: &str) -> OpResult<String> {
    ctx.check()?;
    let mut child = ffmpeg_cmd()?
        .args(["-hide_banner", "-nostdin", "-nostats", "-loglevel", loglevel, "-progress", "pipe:1", "-y"])
        .args(&args.0)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| OpError::Failed(format!("Couldn't start ffmpeg: {e}")))?;
    let out = child.stdout.take();
    let err = child.stderr.take();
    std::thread::scope(|s| {
        s.spawn(|| {
            let Some(out) = out else { return };
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                if let Some(us) = line.strip_prefix("out_time_us=")
                    && let Ok(us) = us.trim().parse::<f64>()
                    && dur > 0.0
                {
                    ctx.progress.set(span.0 + (span.1 - span.0) * (us / 1e6 / dur).clamp(0.0, 1.0) as f32);
                }
            }
        });
        let stderr = s.spawn(|| {
            let mut b = Vec::new();
            if let Some(mut e) = err {
                let _ = e.read_to_end(&mut b);
            }
            String::from_utf8_lossy(&b).into_owned()
        });
        let status = loop {
            if ctx.progress.cancelled() {
                let _ = child.kill();
                let _ = child.wait();
                return Err(OpError::Cancelled);
            }
            match child.try_wait()? {
                Some(st) => break st,
                None => std::thread::sleep(Duration::from_millis(40)),
            }
        };
        let stderr = stderr.join().unwrap_or_default();
        if status.success() {
            ctx.progress.set(span.1);
            Ok(stderr)
        } else {
            Err(failure(&stderr))
        }
    })
}

const DAMAGED: [&str; 6] = [
    "Invalid data found when processing input",
    "End of file",
    "moov atom not found",
    "could not find codec parameters",
    "Could not find codec parameters",
    "invalid frame dimensions",
];

pub fn failure(stderr: &str) -> OpError {
    if DAMAGED.iter().any(|d| stderr.contains(d)) {
        return OpError::BadInput("This file looks damaged or can't be read.".into());
    }
    OpError::Failed(format!("ffmpeg stopped with an error: {}", tail(stderr)))
}

/// ffmpeg's follow-on lines after the real error.
const NOISE: [&str; 8] = [
    "Conversion failed",
    "Terminating thread",
    "Task finished",
    "Nothing was written",
    "Error sending frames",
    "Could not open encoder before EOF",
    "Error while opening encoder",
    "Error while filtering",
];

/// The last couple of useful stderr lines, without the `[codec @ 0x...]` prefixes.
pub fn tail(stderr: &str) -> String {
    let lines: Vec<&str> = stderr
        .lines()
        .map(|l| l.rsplit_once("] ").map_or(l, |(_, r)| r).trim())
        .filter(|l| !l.is_empty() && !NOISE.iter().any(|n| l.starts_with(n)))
        .collect();
    let mut t = lines[lines.len().saturating_sub(2)..].join("; ");
    if t.len() > 300 {
        let mut cut = 300;
        while !t.is_char_boundary(cut) {
            cut -= 1;
        }
        t.truncate(cut);
    }
    if t.is_empty() { "no details".into() } else { t }
}

pub fn ffprobe_json(input: &Path) -> OpResult<serde_json::Value> {
    let out = command(&exe(deps::ffprobe())?)
        .args(["-v", "error", "-print_format", "json", "-show_format", "-show_streams"])
        .arg(input)
        .output()
        .map_err(|e| OpError::Failed(format!("Couldn't start ffprobe: {e}")))?;
    if !out.status.success() {
        return Err(failure(&String::from_utf8_lossy(&out.stderr)));
    }
    serde_json::from_slice(&out.stdout).map_err(|_| OpError::BadInput("This file looks damaged or can't be read.".into()))
}

fn encoder_list() -> &'static str {
    static L: OnceLock<String> = OnceLock::new();
    L.get_or_init(|| {
        ffmpeg_cmd()
            .ok()
            .and_then(|mut c| c.args(["-hide_banner", "-encoders"]).output().ok())
            .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
            .unwrap_or_default()
    })
}

pub fn has_encoder(name: &str) -> bool {
    encoder_list().lines().any(|l| l.split_whitespace().nth(1) == Some(name))
}

fn is_hw(enc: &str) -> bool {
    enc.ends_with("_amf") || enc.ends_with("_nvenc") || enc.ends_with("_qsv")
}

/// Listed encoders can still fail (no GPU, driver too old, missing Windows codec), so each one
/// gets a short test encode the first time it's wanted. 640x480 because hardware encoders
/// refuse small frames.
fn works(enc: &'static str) -> bool {
    static W: OnceLock<Mutex<HashMap<&'static str, bool>>> = OnceLock::new();
    let m = W.get_or_init(Default::default);
    if let Some(&ok) = m.lock().unwrap().get(enc) {
        return ok;
    }
    let ok = has_encoder(enc)
        && ffmpeg_cmd().is_ok_and(|mut c| {
            c.args(["-hide_banner", "-v", "error", "-f", "lavfi", "-i", "color=c=gray:s=640x480:r=30", "-frames:v", "5"])
                .args(["-c:v", enc, "-pix_fmt", "yuv420p", "-f", "null", "-"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|s| s.success())
        });
    m.lock().unwrap().insert(enc, ok);
    ok
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum VCodec {
    H264,
    Hevc,
    Vp9,
    Mpeg4,
    Wmv2,
}

/// Encoders for `codec` in the order to try them: hardware that works, then software.
pub fn video_encoders(codec: VCodec, hw: bool) -> Vec<&'static str> {
    let list: &[&'static str] = match codec {
        VCodec::H264 => &["h264_amf", "h264_nvenc", "h264_qsv", "h264_mf", "libopenh264"],
        VCodec::Hevc => &["hevc_amf", "hevc_nvenc", "hevc_qsv", "hevc_mf"],
        VCodec::Vp9 => &["libvpx-vp9"],
        VCodec::Mpeg4 => &["mpeg4"],
        VCodec::Wmv2 => &["wmv2"],
    };
    list.iter().copied().filter(|e| (hw || !is_hw(e)) && works(e)).collect()
}

/// HEVC encoders, then H.264 ones for when none of them takes the frame size (AMF's HEVC
/// refuses small frames).
pub fn hevc_then_h264(hw: bool) -> Vec<&'static str> {
    [video_encoders(VCodec::Hevc, hw), video_encoders(VCodec::H264, hw)].concat()
}

#[derive(Clone, Copy, Debug)]
pub enum Rate {
    /// Constant quality on an x264-like CRF scale (lower is better, 18..=35 is sensible).
    Q(u32),
    Kbps(u64),
}

/// Encoder options for the one output video stream. `px` = pixels per second, for encoders that
/// only take a bitrate.
pub fn video_args(a: &mut Args, enc: &str, rate: Rate, px: f64) {
    a.all(["-c:v", enc]);
    let kb = |k: u64| format!("{k}k");
    match (enc, rate) {
        (e, Rate::Q(q)) if e.ends_with("_amf") => {
            a.all(["-rc:v", "cqp", "-quality:v", "balanced"]);
            a.all(["-qp_i:v", &q.to_string(), "-qp_p:v", &(q + 2).to_string()]);
            if e == "h264_amf" {
                a.all(["-qp_b:v", &(q + 4).to_string()]);
            }
        }
        (e, Rate::Kbps(k)) if e.ends_with("_amf") => {
            a.all(["-rc:v", "vbr_peak", "-quality:v", "balanced", "-b:v", &kb(k)]);
            a.all(["-maxrate:v", &kb(k * 3 / 2), "-bufsize:v", &kb(k * 2)]);
        }
        (e, Rate::Q(q)) if e.ends_with("_nvenc") => {
            a.all(["-preset:v", "p5", "-rc:v", "vbr", "-cq:v", &q.to_string(), "-b:v", "0"]);
        }
        (e, Rate::Kbps(k)) if e.ends_with("_nvenc") => {
            a.all(["-preset:v", "p5", "-rc:v", "vbr", "-b:v", &kb(k), "-maxrate:v", &kb(k * 3 / 2), "-bufsize:v", &kb(k * 2)]);
        }
        (e, Rate::Q(q)) if e.ends_with("_qsv") => {
            a.all(["-preset:v", "medium", "-global_quality:v", &q.to_string()]);
        }
        (e, Rate::Kbps(k)) if e.ends_with("_qsv") => {
            a.all(["-preset:v", "medium", "-b:v", &kb(k), "-maxrate:v", &kb(k * 3 / 2), "-bufsize:v", &kb(k * 2)]);
        }
        (e, Rate::Q(q)) if e.ends_with("_mf") => {
            let quality = (50 + (27 - q as i32) * 4).clamp(1, 100);
            a.all(["-rate_control:v", "quality", "-quality:v", &quality.to_string()]);
        }
        (e, Rate::Kbps(k)) if e.ends_with("_mf") => {
            a.all(["-rate_control:v", "cbr", "-b:v", &kb(k)]);
        }
        ("libvpx-vp9", r) => {
            match r {
                Rate::Q(q) => a.all(["-crf:v", &(q + 8).min(63).to_string(), "-b:v", "0"]),
                Rate::Kbps(k) => a.all(["-b:v", &kb(k)]),
            };
            a.all(["-row-mt:v", "1", "-deadline:v", "good", "-cpu-used:v", "4"]);
        }
        ("mpeg4", _) => {
            a.all(["-q:v", "3", "-tag:v", "XVID"]);
        }
        ("wmv2", _) => {
            a.all(["-q:v", "3"]);
        }
        (_, r) => {
            // libopenh264 and anything else that only understands a bitrate
            let k = match r {
                Rate::Kbps(k) => k,
                Rate::Q(q) => (px * 0.1 * 2f64.powf((23.0 - q as f64) / 6.0) / 1000.0).max(200.0) as u64,
            };
            a.all(["-b:v", &kb(k), "-maxrate:v", &kb(k * 3 / 2), "-bufsize:v", &kb(k * 2)]);
        }
    }
}

/// Tries `plans` in order; a plain failure moves on to the next, anything else (bad input,
/// cancel) stops at once.
pub fn first_ok<T>(plans: impl IntoIterator<Item = T>, mut f: impl FnMut(T) -> OpResult<()>) -> OpResult<()> {
    let mut last = None;
    for p in plans {
        match f(p) {
            Ok(()) => return Ok(()),
            Err(OpError::Failed(m)) => last = Some(OpError::Failed(m)),
            Err(e) => return Err(e),
        }
    }
    Err(last.unwrap_or_else(|| OpError::Unsupported("This PC has no working video encoder for this format.".into())))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_error_tail_skips_ffmpeg_boilerplate_and_keeps_the_cause() {
        let log = "[wmav2 @ 000002a644912280] too many channels: got 6, need 2 or fewer\n\
                   [aost#0:0/wmav2 @ 0000] [enc:wmav2 @ 0000] Error while opening encoder - maybe incorrect parameters\n\
                   [af#0:0 @ 0000] Error sending frames to consumers: Invalid argument\n\
                   [af#0:0 @ 0000] Terminating thread with return code -22 (Invalid argument)\n\
                   [out#0/asf @ 0000] Nothing was written into output file\n\
                   Conversion failed!\n";
        assert_eq!(tail(log), "too many channels: got 6, need 2 or fewer");
        assert_eq!(tail(""), "no details");
        assert_eq!(tail(&"é".repeat(500)).len(), 300);
    }

    #[test]
    fn damaged_input_messages_become_bad_input() {
        assert!(matches!(failure("x.mp4: Invalid data found when processing input"), OpError::BadInput(_)));
        assert!(matches!(failure("[mov,mp4 @ 0] moov atom not found"), OpError::BadInput(_)));
        assert!(matches!(failure("Unknown encoder 'libx264'"), OpError::Failed(_)));
    }
}
