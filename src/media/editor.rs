//! What the editor windows need: something a WebView2 <video> can play, waveforms and frames.

use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use super::convert::{even_chain, no_video};
use super::ff::{self, Args, Rate, VCodec};
use super::tools::grab;
use super::{Info, work_dir};
use crate::naming::{Pending, stem_ext};
use crate::ops::{Ctx, OpError, OpResult, Tracker};
use crate::settings::Prefs;

/// Cache name for `input` as it is now: a changed or replaced file gets a new name.
fn key(input: &Path, extra: &str) -> String {
    let m = fs::metadata(input).ok();
    let mut h = DefaultHasher::new();
    input.hash(&mut h);
    m.as_ref().map(|m| m.len()).hash(&mut h);
    m.and_then(|m| m.modified().ok()).hash(&mut h);
    extra.hash(&mut h);
    format!("{:016x}", h.finish())
}

fn cached(p: &Path) -> bool {
    fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() > 0)
}

/// Can Chromium (WebView2) play this as it is?
fn browser_plays(input: &Path, info: &Info) -> bool {
    let v = info.video();
    let audio_in = |ok: &[&str]| info.audio().all(|a| ok.contains(&a.codec.as_str()));
    match stem_ext(input).1.as_str() {
        "mp4" | "m4v" | "mov" => {
            v.is_none_or(|v| v.codec == "h264" && matches!(v.pix_fmt.as_str(), "yuv420p" | "yuvj420p"))
                && audio_in(&["aac", "mp3"])
        }
        "webm" => v.is_none_or(|v| matches!(v.codec.as_str(), "vp8" | "vp9" | "av1")) && audio_in(&["opus", "vorbis"]),
        "mp3" => audio_in(&["mp3"]),
        "m4a" | "aac" => v.is_none() && audio_in(&["aac"]),
        "wav" => audio_in(&["pcm_u8", "pcm_s16le", "pcm_s24le", "pcm_s32le", "pcm_f32le"]),
        "ogg" | "oga" | "opus" => v.is_none() && audio_in(&["opus", "vorbis"]),
        "flac" => audio_in(&["flac"]),
        _ => false,
    }
}

pub fn playable(input: &Path) -> OpResult<PathBuf> {
    let info = Info::of(input)?;
    if browser_plays(input, &info) {
        return Ok(input.to_path_buf());
    }
    let v = info.video();
    // ponytail: the previews folder is never trimmed; add an age/size sweep if %TEMP% cleanup isn't enough
    let dest = work_dir("previews")?.join(format!("{}.{}", key(input, ""), if v.is_some() { "mp4" } else { "m4a" }));
    if cached(&dest) {
        return Ok(dest);
    }
    let (tracker, prefs) = (Tracker::default(), Prefs::default());
    let ctx = Ctx { progress: &tracker, prefs: &prefs };
    let out = Pending::new(dest)?;
    let mut x = Args::default();
    x.input(input);
    if let Some(a) = info.audio().next() {
        x.all(["-map", &format!("0:{}", a.index), "-c:a", "aac", "-b:a", "128k", "-ac", "2"]);
    }
    x.all(["-movflags", "+faststart"]);
    match v {
        None => {
            ff::run(x.a(out.tmp()), &ctx, info.duration, (0.0, 1.0))?;
        }
        Some(v) => {
            let scale = if v.height > 720 { vec!["scale=-2:720".to_string()] } else { vec![] };
            ff::first_ok(ff::video_encoders(VCodec::H264, true), |enc| {
                let mut y = x.clone();
                y.all(["-map", &format!("0:{}", v.index), "-filter:v", &even_chain(&scale, false, &info)]);
                ff::video_args(&mut y, enc, Rate::Q(26), v.width as f64 * v.height as f64 * info.fps());
                ff::run(y.a(out.tmp()), &ctx, info.duration, (0.0, 1.0)).map(drop)
            })?;
        }
    }
    Ok(out.commit()?)
}

pub fn waveform(input: &Path, buckets: usize) -> OpResult<Vec<f32>> {
    if buckets == 0 {
        return Ok(vec![]);
    }
    let info = Info::of(input)?;
    let a = info.audio().next().ok_or_else(|| OpError::BadInput("This file has no sound.".into()))?;
    // 8 kHz mono, peaks kept per 10 ms block, then spread over the buckets
    const BLOCK: usize = 80;
    let mut child = ff::ffmpeg_cmd()?
        .args(["-hide_banner", "-nostdin", "-v", "error"])
        .arg("-i")
        .arg(input)
        .args(["-map", &format!("0:{}", a.index), "-ac", "1", "-ar", "8000", "-c:a", "pcm_s16le", "-f", "s16le", "-"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| OpError::Failed(format!("Couldn't start ffmpeg: {e}")))?;
    let mut blocks: Vec<f32> = vec![];
    let (mut peak, mut n) = (0u16, 0usize);
    let mut buf = vec![0u8; 1 << 16];
    let mut have = 0;
    if let Some(mut out) = child.stdout.take() {
        loop {
            let got = out.read(&mut buf[have..])?;
            if got == 0 {
                break;
            }
            have += got;
            let whole = have & !1;
            for s in buf[..whole].chunks_exact(2) {
                peak = peak.max(i16::from_le_bytes([s[0], s[1]]).unsigned_abs());
                n += 1;
                if n == BLOCK {
                    blocks.push(peak as f32 / 32768.0);
                    (peak, n) = (0, 0);
                }
            }
            buf.copy_within(whole..have, 0);
            have -= whole;
        }
    }
    if n > 0 {
        blocks.push(peak as f32 / 32768.0);
    }
    let ok = child.wait()?.success();
    if blocks.is_empty() {
        return Err(if ok { OpError::BadInput("This file has no sound.".into()) } else { super::damaged(input) });
    }
    Ok(spread(&blocks, buckets))
}

/// The loudest block in each of `buckets` equal slices of `blocks`.
fn spread(blocks: &[f32], buckets: usize) -> Vec<f32> {
    let n = blocks.len();
    (0..buckets)
        .map(|b| {
            let lo = (b * n / buckets).min(n - 1);
            let hi = ((b + 1) * n / buckets).clamp(lo + 1, n);
            blocks[lo..hi].iter().copied().fold(0.0, f32::max)
        })
        .collect()
}

pub fn frame(input: &Path, t: f64, max_side: u32) -> OpResult<PathBuf> {
    let info = Info::of(input)?;
    let v = info.video().ok_or_else(no_video)?;
    let t = if t.is_finite() { t.clamp(0.0, (info.duration - 0.05).max(0.0)) } else { 0.0 };
    let dest = work_dir("previews")?.join(format!("{}.png", key(input, &format!("{t:.3}@{max_side}"))));
    if cached(&dest) {
        return Ok(dest);
    }
    let s = max_side as f64 / v.width.max(v.height).max(1) as f64;
    let scale = (max_side > 0 && s < 1.0)
        .then(|| (((v.width as f64 * s).round() as u32).max(1), ((v.height as f64 * s).round() as u32).max(1)));
    let (tracker, prefs) = (Tracker::default(), Prefs::default());
    let ctx = Ctx { progress: &tracker, prefs: &prefs };
    let out = Pending::new(dest)?;
    grab(input, v, t, scale, out.tmp(), &ctx, (0.0, 1.0))?;
    Ok(out.commit()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waveform_buckets_keep_the_loudest_block_whether_there_are_more_or_fewer_blocks() {
        let blocks: Vec<f32> = (0..10_000).map(|i| if i == 4321 { 1.0 } else { 0.1 }).collect();
        let w = spread(&blocks, 100);
        assert_eq!(w.len(), 100);
        assert_eq!(w[43], 1.0);
        assert!(w.iter().filter(|v| **v == 1.0).count() == 1);
        let few = spread(&[0.2, 0.9, 0.4], 7);
        assert_eq!(few.len(), 7);
        assert!(few.iter().all(|v| *v > 0.0));
        assert_eq!(spread(&[0.5], 3), vec![0.5, 0.5, 0.5]);
    }
}
