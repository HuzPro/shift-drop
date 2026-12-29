//! Compress, trim, crop, speed, mute, snapshot, split, join, redact, metadata, normalize,
//! channels, visualize and bleep.

use std::fs;
use std::path::{Path, PathBuf};

use super::convert::{
    GifLook, audio_args, audio_target, can_copy_audio, container_opts, even_chain, fits, gif, keep_tags_and_cover,
    no_sound, no_video, pixels_per_sec, video_target,
};
use super::ff::{self, Args, Rate, VCodec};
use super::{Info, Stream};
use crate::catalog::{Kind, ToolId, kind_of, tool_label};
use crate::naming::{Pending, PendingDir, folder_for, stem_ext, suffixed};
use crate::ops::{Ctx, OpError, OpResult, Outputs};
use crate::tools::{
    Bleep, Channels, Color, Compress, Cover, CropVideo, Level, Metadata, Normalize, Params, Rect, RedactVideo, Snapshot,
    Speed, Split, Squeeze, Trim, Visualize, Aspect,
};

const TOOL_Q: u32 = 21;
/// Frames one Snapshot run may write.
// ponytail: one seek-and-grab ffmpeg run per frame; a single fps-filter pass if this needs to grow
const MAX_SNAPSHOTS: usize = 1000;

fn bad(s: &str) -> OpError {
    OpError::BadInput(s.into())
}

pub fn tool(tool: ToolId, inputs: &[PathBuf], params: &Params, ctx: &Ctx) -> OpResult<Outputs> {
    if inputs.is_empty() {
        return Err(bad("No files"));
    }
    if tool == ToolId::Join {
        let order = match params {
            Params::Join(j) if !j.order.is_empty() => &j.order[..],
            _ => inputs,
        };
        return join(order, ctx);
    }
    let mut outs = vec![];
    for input in inputs {
        ctx.check()?;
        outs.extend(one(tool, input, params, ctx)?);
    }
    Ok(outs)
}

fn one(tool: ToolId, input: &Path, params: &Params, ctx: &Ctx) -> OpResult<Outputs> {
    use ToolId as T;
    macro_rules! param {
        ($v:ident) => {
            match params {
                Params::$v(p) => p.clone(),
                _ => Default::default(),
            }
        };
    }
    let kind = kind_of(input);
    let info = Info::of(input)?;
    match (tool, kind) {
        (T::Compress, _) => {
            let c = match params {
                Params::Compress(c) => c.clone(),
                _ => Compress { squeeze: Squeeze::Level { level: ctx.prefs.compress_level }, ..Default::default() },
            };
            compress(input, &info, kind, &c, ctx)
        }
        (T::Metadata, _) => metadata(input, &info, &param!(Metadata), ctx),
        (_, Kind::Gif) => Err(unavailable(tool)),
        (T::Trim, _) => trim(input, &info, &param!(Trim), ctx),
        (T::Crop, Kind::Video) => crop(input, &info, &param!(CropVideo), ctx),
        (T::Speed, _) => speed(input, &info, &param!(Speed), ctx),
        (T::Mute, Kind::Video) => mute(input, &info, ctx),
        (T::Snapshot, Kind::Video) => snapshot(input, &info, &param!(Snapshot), ctx),
        (T::Split, _) => split(input, &info, &param!(Split), ctx),
        (T::Redact, Kind::Video) => redact(input, &info, &param!(RedactVideo), ctx),
        (T::Normalize, _) => normalize(input, &info, &param!(Normalize), ctx),
        (T::Channels, _) => channels(input, &info, &param!(Channels), ctx),
        (T::Visualize, Kind::Audio) => visualize(input, &info, &param!(Visualize), ctx),
        (T::Bleep, _) => bleep(input, &info, &param!(Bleep), ctx),
        _ => Err(unavailable(tool)),
    }
}

fn unavailable(tool: ToolId) -> OpError {
    OpError::Unsupported(format!("{} isn't available for this file.", tool_label(tool).2))
}

fn is_lossless(codec: &str) -> bool {
    codec.starts_with("pcm_") || matches!(codec, "flac" | "alac" | "wavpack" | "tta" | "ape" | "mlp" | "truehd")
}

/// Video tools keep MP4, MOV, MKV and WEBM; anything else comes out as MP4. Audio keeps its
/// format when ShiftDrop can write it, else M4A.
fn out_ext(input: &Path, info: &Info) -> String {
    let ext = stem_ext(input).1;
    if info.video().is_some() {
        if matches!(ext.as_str(), "mp4" | "m4v" | "mov" | "mkv" | "webm") { ext } else { "mp4".into() }
    } else if audio_target(&ext, &Default::default()).is_some() {
        ext
    } else {
        "m4a".into()
    }
}

fn size(p: &Path) -> u64 {
    fs::metadata(p).map_or(0, |m| m.len())
}

fn secs(t: f64) -> String {
    format!("{t:.3}")
}

fn map(a: &mut Args, s: &Stream) {
    a.all(["-map", &format!("0:{}", s.index)]);
}

/// One re-encode of `input` into `ext`.
struct Job {
    /// (start, length) in seconds.
    seek: Option<(f64, f64)>,
    /// Video filters, applied before the even-size/8-bit step.
    vf: Vec<String>,
    /// A filtergraph from the video stream to `[vx]`, instead of `vf`.
    complex: Option<String>,
    /// Copy the video when the container takes it (audio-only tools).
    copy_video: bool,
    af: Option<String>,
    /// Copy audio the container takes as it is (only when there's no `af`).
    copy_audio: bool,
    rate: Rate,
    akbps: Option<u32>,
    out_dur: f64,
    span: (f32, f32),
}

impl Job {
    fn new(info: &Info) -> Job {
        Job {
            seek: None,
            vf: vec![],
            complex: None,
            copy_video: false,
            af: None,
            copy_audio: false,
            rate: Rate::Q(TOOL_Q),
            akbps: None,
            out_dur: info.duration,
            span: (0.0, 1.0),
        }
    }
}

/// Same codec family as the source where this PC can encode it: VP9 for WEBM, HEVC stays HEVC,
/// the rest H.264.
fn encoders_for(info: &Info, ext: &str, hw: bool) -> Vec<&'static str> {
    match info.video() {
        _ if ext == "webm" => ff::video_encoders(VCodec::Vp9, hw),
        Some(v) if v.codec == "hevc" => ff::hevc_then_h264(hw),
        _ => ff::video_encoders(VCodec::H264, hw),
    }
}

fn encode(input: &Path, info: &Info, ext: &str, job: &Job, tmp: &Path, ctx: &Ctx) -> OpResult<()> {
    let v = info.video();
    let copy_v = job.copy_video && v.is_some_and(|v| fits(ext, v));
    let plans: Vec<Option<&str>> = match v {
        Some(_) if !copy_v => encoders_for(info, ext, ctx.prefs.video_hw).into_iter().map(Some).collect(),
        _ => vec![None],
    };
    let (acodec, akbps) =
        audio_target(ext, ctx.prefs).unwrap_or_else(|| { let (_, c, k) = video_target(ext, ctx.prefs); (c, k) });
    let akbps = job.akbps.unwrap_or(akbps);
    ff::first_ok(plans, |enc| {
        let mut x = Args::default();
        if let Some((s, _)) = job.seek {
            x.all(["-ss", &secs(s)]);
        }
        x.input(input);
        if let Some((_, len)) = job.seek
            && len.is_finite()
        {
            x.all(["-t", &secs(len)]);
        }
        if let Some(v) = v {
            match enc {
                None => {
                    map(&mut x, v);
                    x.all(["-c:v", "copy"]);
                }
                Some(e) => {
                    let even = even_chain(&[], false, info);
                    match &job.complex {
                        Some(g) => x.all(["-filter_complex", &format!("{g};[vx]{even}[v]"), "-map", "[v]"]),
                        None => {
                            map(&mut x, v);
                            x.all(["-filter:v", &even_chain(&job.vf, false, info)])
                        }
                    };
                    ff::video_args(&mut x, e, job.rate, pixels_per_sec(info));
                }
            }
            let hevc = enc.map_or(v.codec == "hevc", |e| e.starts_with("hevc"));
            if hevc && matches!(ext, "mp4" | "m4v" | "mov") {
                x.all(["-tag:v", "hvc1"]);
            }
        }
        for (k, a) in info.audio().enumerate() {
            map(&mut x, a);
            if job.af.is_none() && job.copy_audio && can_copy_audio(ext, a) {
                x.all([format!("-c:a:{k}"), "copy".into()]);
            } else {
                if let Some(af) = &job.af {
                    x.all([format!("-filter:a:{k}"), af.clone()]);
                }
                audio_args(&mut x, k, acodec, akbps, a);
                if acodec == "flac" {
                    x.all(["-compression_level", "8"]);
                }
            }
        }
        if v.is_none()
            && let Some(a) = info.audio().next()
        {
            keep_tags_and_cover(&mut x, info, a, ext);
        }
        container_opts(&mut x, ext);
        ff::run(x.a(tmp), ctx, job.out_dur, job.span).map(drop)
    })
}

fn level_of(s: Squeeze, fallback: Level) -> Level {
    match s {
        Squeeze::Level { level } => level,
        Squeeze::Quality { quality } if quality >= 75 => Level::Light,
        Squeeze::Quality { quality } if quality < 40 => Level::Strong,
        Squeeze::Quality { .. } => Level::Medium,
        _ => fallback,
    }
}

fn compress(input: &Path, info: &Info, kind: Kind, c: &Compress, ctx: &Ctx) -> OpResult<Outputs> {
    let target = match c.squeeze {
        Squeeze::Percent { percent } if percent == 0 || percent >= 100 => {
            return Err(bad("Pick a size between 1 and 99 percent of the original."));
        }
        Squeeze::Percent { percent } => Some(info.size * percent as u64 / 100),
        Squeeze::TargetKb { kb } if kb.saturating_mul(1024) >= info.size => {
            return Err(bad("This file is already smaller than that."));
        }
        Squeeze::TargetKb { kb } => Some((kb * 1024).max(1)),
        _ => None,
    };
    let level = level_of(c.squeeze, ctx.prefs.compress_level);
    let out = match kind {
        Kind::Gif => compress_gif(input, info, level, c.max_side, target, ctx)?,
        _ if info.video().is_some() => compress_video(input, info, level, c.max_side, target, ctx)?,
        _ => compress_audio(input, info, level, target, ctx)?,
    };
    if size(out.tmp()) >= info.size {
        return Err(bad("This file is already about as small as it can get."));
    }
    Ok(vec![out.commit()?])
}

/// Even frame size no bigger than `short` on the short side and `height` tall. None = as is.
fn fit(w: u32, h: u32, short: Option<u32>, height: Option<u32>) -> Option<(u32, u32)> {
    if w == 0 || h == 0 {
        return None;
    }
    let mut s: f64 = 1.0;
    if let Some(cap) = short {
        s = s.min(cap as f64 / w.min(h) as f64);
    }
    if let Some(cap) = height {
        s = s.min(cap.max(2) as f64 / h as f64);
    }
    let even = |x: f64| (((x / 2.0).round() as u32) * 2).max(2);
    (s < 1.0).then(|| (even(w as f64 * s), even(h as f64 * s)))
}

fn compress_video(
    input: &Path,
    info: &Info,
    level: Level,
    max_side: Option<u32>,
    target: Option<u64>,
    ctx: &Ctx,
) -> OpResult<Pending> {
    let v = info.video().ok_or_else(no_video)?;
    let ext = out_ext(input, info);
    let opus = ext == "webm";
    let tracks = info.audio().count() as f64;
    let (q, mut short, mut akbps) = match level {
        Level::Light => (24, None, 160),
        Level::Medium => (28, Some(1080), 128),
        Level::Strong => (32, Some(720), 96),
    };
    let mut job = Job::new(info);
    job.rate = Rate::Q(q);
    if let Some(bytes) = target {
        // kbps for the whole file, leaving a little for the container
        let total = bytes as f64 * 8.0 / 1000.0 / info.duration.max(0.1) * 0.96;
        akbps = if total > 1500.0 { 128 } else if total > 400.0 { 96 } else { 64 };
        let vk = total - akbps as f64 * tracks;
        if vk < 40.0 {
            return Err(bad("That's too small for a video this long. Try a bigger size."));
        }
        short = match vk {
            k if k < 600.0 => Some(480),
            k if k < 1500.0 => Some(720),
            k if k < 3500.0 => Some(1080),
            _ => None,
        };
        job.rate = Rate::Kbps(vk as u64);
    }
    if max_side.is_some() {
        short = None;
    }
    if opus {
        akbps = akbps * 3 / 4;
    }
    job.akbps = Some(akbps);
    if let Some((w, h)) = fit(v.width, v.height, short, max_side) {
        job.vf.push(format!("scale={w}:{h}"));
    }
    let out = Pending::new(ctx.dest(suffixed(input, "Compressed", &ext)))?;
    if target.is_some() {
        job.span = (0.0, 0.5);
    }
    encode(input, info, &ext, &job, out.tmp(), ctx)?;
    if let (Some(bytes), Rate::Kbps(vk)) = (target, job.rate) {
        let miss = size(out.tmp()) as f64 / bytes as f64;
        if (miss - 1.0).abs() > 0.15 {
            job.rate = Rate::Kbps(((vk as f64 / miss) as u64).max(20));
            job.span = (0.5, 1.0);
            encode(input, info, &ext, &job, out.tmp(), ctx)?;
        }
    }
    Ok(out)
}

fn kbps_range(codec: &str) -> (u32, u32) {
    match codec {
        "libmp3lame" => (32, 320),
        "libopus" => (8, 256),
        "libvorbis" => (48, 320),
        "wmav2" => (32, 192),
        "ac3" => (64, 640),
        _ => (24, 320),
    }
}

fn compress_audio(input: &Path, info: &Info, level: Level, target: Option<u64>, ctx: &Ctx) -> OpResult<Pending> {
    let a = info.audio().next().ok_or_else(|| no_sound(input, info))?;
    let in_ext = stem_ext(input).1;
    let (ext, codec) = if is_lossless(&a.codec) {
        // lossless squeezes to FLAC; a size target needs a lossy format
        if target.is_some() { ("m4a".to_string(), "aac") } else { ("flac".to_string(), "flac") }
    } else {
        match audio_target(&in_ext, ctx.prefs) {
            Some((c, _)) if !c.starts_with("pcm") && c != "flac" => (in_ext, c),
            _ => ("m4a".to_string(), "aac"),
        }
    };
    let (lo, hi) = kbps_range(codec);
    let mut kbps = match (target, codec) {
        (Some(bytes), _) => {
            let k = bytes as f64 * 8.0 / 1000.0 / info.duration.max(0.1) * 0.97;
            if k < lo as f64 / 2.0 {
                return Err(bad("That's too small for audio this long. Try a bigger size."));
            }
            (k as u32).clamp(lo, hi)
        }
        (None, "flac") => 0,
        (None, c) => {
            let k = match level {
                Level::Light => 160,
                Level::Medium => 128,
                Level::Strong => 96,
            };
            match c {
                "libopus" => k * 3 / 4,
                "libmp3lame" if level == Level::Light => 192,
                _ => k,
            }
        }
    };
    let out = Pending::new(ctx.dest(suffixed(input, "Compressed", &ext)))?;
    let run = |kbps: u32, span: (f32, f32)| {
        let mut x = Args::default();
        x.input(input);
        map(&mut x, a);
        audio_args(&mut x, 0, codec, kbps, a);
        if codec == "flac" {
            x.all(["-compression_level", "12"]);
        }
        keep_tags_and_cover(&mut x, info, a, &ext);
        container_opts(&mut x, &ext);
        ff::run(x.a(out.tmp()), ctx, info.duration, span).map(drop)
    };
    run(kbps, if target.is_some() { (0.0, 0.5) } else { (0.0, 1.0) })?;
    if let Some(bytes) = target {
        let miss = size(out.tmp()) as f64 / bytes as f64;
        if (miss - 1.0).abs() > 0.15 {
            kbps = ((kbps as f64 / miss) as u32).clamp(lo, hi);
            run(kbps, (0.5, 1.0))?;
        }
    }
    Ok(out)
}

fn compress_gif(
    input: &Path,
    info: &Info,
    level: Level,
    max_side: Option<u32>,
    target: Option<u64>,
    ctx: &Ctx,
) -> OpResult<Pending> {
    let v = info.video().ok_or_else(no_video)?;
    let longest = v.width.max(v.height).max(1);
    let base = match max_side {
        Some(m) if m < longest => (v.width as f64 * m as f64 / longest as f64).max(1.0),
        _ => v.width as f64,
    };
    // (colours, fps, share of the width), mildest first
    let looks: Vec<(u32, f64, f64)> = match (target, level) {
        (Some(_), _) => vec![(128, 15.0, 1.0), (64, 12.0, 0.85), (48, 10.0, 0.7), (32, 8.0, 0.55), (16, 6.0, 0.4)],
        (None, Level::Light) => vec![(128, 15.0, 1.0)],
        (None, Level::Medium) => vec![(64, 12.0, 0.8)],
        (None, Level::Strong) => vec![(32, 10.0, 0.6)],
    };
    let out = Pending::new(ctx.dest(suffixed(input, "Compressed", "gif")))?;
    for (colors, fps, share) in looks {
        let look = GifLook { fps, width: (base * share).round() as u32, colors, dither: "bayer:bayer_scale=3" };
        gif(input, info, v, &look, out.tmp(), ctx)?;
        if target.is_none_or(|t| size(out.tmp()) <= t) {
            break;
        }
    }
    Ok(out)
}

/// Start and end in seconds, checked against the file's length.
fn clamp_span(info: &Info, start: f64, end: Option<f64>) -> OpResult<(f64, f64)> {
    let d = if info.duration > 0.0 { info.duration } else { f64::INFINITY };
    let s = if start.is_finite() { start.max(0.0) } else { 0.0 };
    let e = end.filter(|e| e.is_finite()).map_or(d, |e| e.min(d));
    if s >= d {
        return Err(bad("The start is past the end of the file."));
    }
    if e - s < 0.01 {
        return Err(bad("The end has to come after the start."));
    }
    Ok((s, e))
}

/// Frame-accurate cut: video is re-encoded, lossy audio-only files are stream-copied (packet
/// accurate), lossless audio is re-encoded losslessly.
fn cut(input: &Path, info: &Info, ext: &str, (s, e): (f64, f64), tmp: &Path, span: (f32, f32), ctx: &Ctx) -> OpResult<()> {
    let mut job = Job::new(info);
    job.seek = Some((s, e - s));
    job.out_dur = if (e - s).is_finite() { e - s } else { 0.0 };
    job.copy_audio = info.video().is_none() && info.audio().next().is_some_and(|a| !is_lossless(&a.codec));
    job.span = span;
    encode(input, info, ext, &job, tmp, ctx)
}

fn trim(input: &Path, info: &Info, t: &Trim, ctx: &Ctx) -> OpResult<Outputs> {
    let mut range = clamp_span(info, t.start, t.end)?;
    let mut span = (0.0, 1.0);
    if t.trim_silence && info.video().is_none() {
        range = without_silence(input, info, range, ctx)?;
        span = (0.3, 1.0);
    }
    let ext = out_ext(input, info);
    let out = Pending::new(ctx.dest(suffixed(input, "Trimmed", &ext)))?;
    cut(input, info, &ext, range, out.tmp(), span, ctx)?;
    Ok(vec![out.commit()?])
}

/// Shrinks `(s, e)` past silence at either end.
fn without_silence(input: &Path, info: &Info, (s, e): (f64, f64), ctx: &Ctx) -> OpResult<(f64, f64)> {
    let a = info.audio().next().ok_or_else(|| no_sound(input, info))?;
    let mut x = Args::default();
    x.input(input);
    map(&mut x, a);
    let end = if e.is_finite() { format!(":end={}", secs(e)) } else { String::new() };
    x.all(["-af", &format!("atrim=start={}{end},silencedetect=noise=-50dB:d=0.2", secs(s)), "-f", "null", "-"]);
    let log = ff::run_at(&x, ctx, info.duration, (0.0, 0.3), "info")?;
    let (lead, tail) = silence_edges(&log, s, e);
    if tail - lead < 0.01 {
        return Err(bad("There's nothing but silence in that part."));
    }
    Ok((lead, tail))
}

/// From a silencedetect log: where the sound starts and stops inside `(s, e)`.
fn silence_edges(log: &str, s: f64, e: f64) -> (f64, f64) {
    let val = |l: &str, key: &str| l.split(key).nth(1)?.split_whitespace().next()?.parse::<f64>().ok();
    let mut runs: Vec<(f64, Option<f64>)> = vec![];
    for l in log.lines() {
        if let Some(t) = val(l, "silence_start: ") {
            runs.push((t, None));
        } else if let Some(t) = val(l, "silence_end: ")
            && let Some(last) = runs.last_mut()
        {
            last.1 = Some(t);
        }
    }
    let mut lead = s;
    let mut tail = e;
    if let Some(&(start, end)) = runs.first()
        && start <= s + 0.05
    {
        lead = end.unwrap_or(e);
    }
    if let Some(&(start, end)) = runs.last()
        && end.is_none_or(|end| end >= e - 0.05)
        && start > lead
    {
        tail = start;
    }
    (lead, tail.max(lead))
}

/// Even-aligned (x, y, w, h) inside a `fw` x `fh` frame.
fn even_rect(r: Rect, fw: u32, fh: u32) -> Option<(u32, u32, u32, u32)> {
    if ![r.x, r.y, r.w, r.h].iter().all(|v| v.is_finite()) {
        return None;
    }
    let (x0, y0) = (r.x.clamp(0.0, fw as f64), r.y.clamp(0.0, fh as f64));
    let (x1, y1) = ((r.x + r.w).clamp(0.0, fw as f64), (r.y + r.h).clamp(0.0, fh as f64));
    let (x, y) = ((x0 as u32) & !1, (y0 as u32) & !1);
    let w = ((x1 - x as f64).max(0.0) as u32) & !1;
    let h = ((y1 - y as f64).max(0.0) as u32) & !1;
    (w >= 2 && h >= 2).then_some((x, y, w, h))
}

fn crop(input: &Path, info: &Info, c: &CropVideo, ctx: &Ctx) -> OpResult<Outputs> {
    let v = info.video().ok_or_else(no_video)?;
    let (x, y, w, h) = even_rect(c.rect, v.width, v.height).ok_or_else(|| bad("Draw the part of the video to keep."))?;
    let ext = out_ext(input, info);
    let mut job = Job::new(info);
    job.vf.push(format!("crop={w}:{h}:{x}:{y}"));
    job.copy_audio = true;
    let out = Pending::new(ctx.dest(suffixed(input, "Cropped", &ext)))?;
    encode(input, info, &ext, &job, out.tmp(), ctx)?;
    Ok(vec![out.commit()?])
}

/// atempo sounds best between 0.5 and 2, so bigger changes are chained.
fn atempo(mut f: f64) -> String {
    let mut parts = vec![];
    while f > 2.0 {
        parts.push("atempo=2".to_string());
        f /= 2.0;
    }
    while f < 0.5 {
        parts.push("atempo=0.5".to_string());
        f /= 0.5;
    }
    parts.push(format!("atempo={f:.6}"));
    parts.join(",")
}

fn speed(input: &Path, info: &Info, s: &Speed, ctx: &Ctx) -> OpResult<Outputs> {
    let f = if s.factor.is_finite() { s.factor.clamp(0.25, 4.0) } else { 2.0 };
    let label = format!("Speed {}x", (f * 100.0).round() / 100.0);
    let ext = out_ext(input, info);
    let mut job = Job::new(info);
    job.vf = vec![format!("setpts=PTS/{f:.6}"), format!("fps={:.3}", info.fps())];
    if let Some(a) = info.audio().next() {
        job.af = Some(if s.keep_pitch || a.sample_rate == 0 {
            atempo(f)
        } else {
            format!("asetrate={},aresample={}", (a.sample_rate as f64 * f).round(), a.sample_rate)
        });
    }
    job.out_dur = info.duration / f;
    let out = Pending::new(ctx.dest(suffixed(input, &label, &ext)))?;
    encode(input, info, &ext, &job, out.tmp(), ctx)?;
    Ok(vec![out.commit()?])
}

fn mute(input: &Path, info: &Info, ctx: &Ctx) -> OpResult<Outputs> {
    info.video().ok_or_else(no_video)?;
    if info.audio().next().is_none() {
        return Err(bad("This video has no sound to remove."));
    }
    let ext = stem_ext(input).1;
    let out = Pending::new(ctx.dest(suffixed(input, "Muted", &ext)))?;
    let mut x = Args::default();
    x.input(input);
    for s in info.streams.iter().filter(|s| !matches!(s.kind.as_str(), "audio" | "data")) {
        map(&mut x, s);
    }
    x.all(["-c", "copy"]);
    container_opts(&mut x, &ext);
    ff::run(x.a(out.tmp()), ctx, info.duration, (0.0, 1.0))?;
    Ok(vec![out.commit()?])
}

/// Every requested time, plus one every `every` seconds, sorted without repeats. None at all =
/// the middle frame.
fn snapshot_times(times: &[f64], every: f64, dur: f64) -> OpResult<Vec<f64>> {
    let last = (dur - 0.05).max(0.0);
    let mut t: Vec<f64> = times.iter().copied().filter(|t| t.is_finite() && *t >= 0.0).map(|t| t.min(last)).collect();
    if every.is_finite() && every > 0.0 {
        let n = (last / every).floor() + 1.0;
        if n > MAX_SNAPSHOTS as f64 {
            return Err(bad("That's too many frames. Pick a longer gap."));
        }
        t.extend((0..n as usize).map(|k| k as f64 * every));
    }
    if t.is_empty() {
        t.push(dur / 2.0);
    }
    t.sort_by(f64::total_cmp);
    t.dedup_by(|a, b| (*a - *b).abs() < 0.001);
    if t.len() > MAX_SNAPSHOTS {
        return Err(bad("That's too many frames. Pick a longer gap."));
    }
    Ok(t)
}

/// One PNG of the frame at `t` (the last frame when `t` is at or past the end).
pub(super) fn grab(input: &Path, v: &Stream, t: f64, scale: Option<(u32, u32)>, out: &Path, ctx: &Ctx, span: (f32, f32)) -> OpResult<()> {
    for at_end in [false, true] {
        let mut x = Args::default();
        if at_end {
            x.all(["-sseof", "-1"]);
        } else {
            x.all(["-ss", &secs(t)]);
        }
        x.input(input);
        map(&mut x, v);
        if !at_end {
            x.all(["-frames:v", "1"]);
        }
        if let Some((w, h)) = scale {
            x.all(["-vf", &format!("scale={w}:{h}")]);
        }
        x.all(["-pix_fmt", "rgb24", "-update", "1"]);
        ff::run(x.a(out), ctx, 0.0, span)?;
        if size(out) > 0 {
            return Ok(());
        }
    }
    Err(OpError::Failed("ffmpeg couldn't read a frame at that time.".into()))
}

fn snapshot(input: &Path, info: &Info, s: &Snapshot, ctx: &Ctx) -> OpResult<Outputs> {
    let v = info.video().ok_or_else(no_video)?;
    let times = snapshot_times(&s.times, s.every, info.duration)?;
    if let [t] = times[..] {
        let out = Pending::new(ctx.dest(suffixed(input, "Snapshot", "png")))?;
        grab(input, v, t, None, out.tmp(), ctx, (0.0, 1.0))?;
        return Ok(vec![out.commit()?]);
    }
    let dir = PendingDir::claim(&ctx.dest(folder_for(input, "Snapshots")))?;
    let stem = stem_ext(input).0;
    let n = times.len();
    let width = n.to_string().len().max(2);
    for (i, t) in times.iter().enumerate() {
        ctx.check()?;
        let p = dir.path().join(format!("{stem} {:0width$}.png", i + 1));
        ctx.progress.set(i as f32 / n as f32);
        grab(input, v, *t, None, &p, ctx, (i as f32 / n as f32, (i + 1) as f32 / n as f32))?;
    }
    Ok(vec![dir.keep()])
}

/// Where to cut, inside the file and at least a tenth of a second apart.
fn split_points(s: &Split, dur: f64) -> OpResult<Vec<f64>> {
    let mut p: Vec<f64> = match s {
        Split::At { points } => points.iter().copied().filter(|p| p.is_finite()).collect(),
        Split::Equal { parts } if *parts < 2 => return Err(bad("Split needs at least two parts.")),
        Split::Equal { parts } if dur / (*parts as f64) < 0.1 => return Err(bad("Those parts would be too short.")),
        Split::Equal { parts } => (1..*parts).map(|i| dur * i as f64 / *parts as f64).collect(),
        Split::EachPage => return Err(bad("Choose where to split it.")),
    };
    p.retain(|p| *p >= 0.1 && *p <= dur - 0.1);
    p.sort_by(f64::total_cmp);
    p.dedup_by(|a, b| (*a - *b).abs() < 0.1);
    if p.is_empty() {
        return Err(bad("Choose at least one point inside the file to split at."));
    }
    Ok(p)
}

fn split(input: &Path, info: &Info, s: &Split, ctx: &Ctx) -> OpResult<Outputs> {
    if info.duration <= 0.0 {
        return Err(bad("This file's length can't be read, so it can't be split."));
    }
    let mut edges = vec![0.0];
    edges.extend(split_points(s, info.duration)?);
    edges.push(info.duration);
    let ext = out_ext(input, info);
    let stem = stem_ext(input).0;
    let dir = PendingDir::claim(&ctx.dest(folder_for(input, "Clips")))?;
    let n = edges.len() - 1;
    let width = n.to_string().len().max(2);
    for i in 0..n {
        let p = dir.path().join(format!("{stem} {:0width$}.{ext}", i + 1));
        let span = (edges[i] as f32 / info.duration as f32, edges[i + 1] as f32 / info.duration as f32);
        cut(input, info, &ext, (edges[i], edges[i + 1]), &p, span, ctx)?;
    }
    Ok(vec![dir.keep()])
}

fn layout(a: &Stream) -> String {
    match (a.layout.as_str(), a.channels) {
        ("", 1) => "mono".into(),
        ("", 2) => "stereo".into(),
        ("", n) => format!("{n}c"),
        (l, _) => l.into(),
    }
}

fn join(files: &[PathBuf], ctx: &Ctx) -> OpResult<Outputs> {
    if files.len() < 2 {
        return Err(bad("Pick at least two files to join."));
    }
    let name = |p: &Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let infos: Vec<Info> = files
        .iter()
        .map(|f| {
            Info::of(f).map_err(|e| match e {
                OpError::BadInput(m) => OpError::BadInput(format!("{}: {m}", name(f))),
                e => e,
            })
        })
        .collect::<OpResult<_>>()?;
    let video = kind_of(&files[0]) != Kind::Audio && infos[0].video().is_some();
    let total: f64 = infos.iter().map(|i| i.duration).sum();
    let mut x = Args::default();
    let mut graph = String::new();
    let mut pads = String::new();
    // ponytail: every input is open at once and named on the command line (32k chars on
    // Windows); fine for dozens of clips, a concat-demuxer list if hundreds are needed.
    if video {
        let v0 = infos[0].video().ok_or_else(no_video)?;
        let (w, h, fps) = ((v0.width & !1).max(2), (v0.height & !1).max(2), infos[0].fps());
        let mut next = 0;
        for (f, info) in files.iter().zip(&infos) {
            let v = info.video().ok_or_else(|| bad(&format!("{} has no video, so it can't be joined to videos.", name(f))))?;
            x.input(f);
            let i = next;
            next += 1;
            let a = match info.audio().next() {
                Some(a) => format!("[{i}:{}]", a.index),
                None => {
                    x.all(["-f", "lavfi", "-t", &secs(info.duration.max(0.04)), "-i", "anullsrc=r=48000:cl=stereo"]);
                    next += 1;
                    format!("[{}:0]", i + 1)
                }
            };
            graph += &format!(
                "[{i}:{}]scale={w}:{h}:force_original_aspect_ratio=decrease,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,setsar=1,fps={fps:.3},format=yuv420p[v{i}];\
                 {a}aresample=48000,aformat=sample_fmts=fltp:channel_layouts=stereo[a{i}];",
                v.index
            );
            pads += &format!("[v{i}][a{i}]");
        }
        graph += &format!("{pads}concat=n={}:v=1:a=1[v][a]", files.len());
        let out = Pending::new(ctx.dest(suffixed(&files[0], "Joined", "mp4")))?;
        let px = w as f64 * h as f64 * fps;
        ff::first_ok(ff::video_encoders(VCodec::H264, ctx.prefs.video_hw), |enc| {
            let mut y = x.clone();
            y.all(["-filter_complex", &graph, "-map", "[v]", "-map", "[a]"]);
            ff::video_args(&mut y, enc, Rate::Q(TOOL_Q), px);
            y.all(["-c:a", "aac", "-b:a", &format!("{}k", ctx.prefs.aac_kbps), "-movflags", "+faststart"]);
            ff::run(y.a(out.tmp()), ctx, total, (0.0, 1.0)).map(drop)
        })?;
        return Ok(vec![out.commit()?]);
    }
    let a0 = infos[0].audio().next().ok_or_else(|| bad(&format!("{} has no sound.", name(&files[0]))))?;
    let ext = out_ext(&files[0], &infos[0]);
    let (codec, kbps) = audio_target(&ext, ctx.prefs).unwrap_or(("aac", ctx.prefs.aac_kbps));
    let rate = if a0.sample_rate > 0 { a0.sample_rate } else { 48000 };
    for (i, (f, info)) in files.iter().zip(&infos).enumerate() {
        let a = info.audio().next().ok_or_else(|| bad(&format!("{} has no sound.", name(f))))?;
        x.input(f);
        graph += &format!("[{i}:{}]aresample={rate},aformat=sample_rates={rate}:channel_layouts={}[a{i}];", a.index, layout(a0));
        pads += &format!("[a{i}]");
    }
    graph += &format!("{pads}concat=n={}:v=0:a=1[a]", files.len());
    x.all(["-filter_complex", &graph, "-map", "[a]"]);
    audio_args(&mut x, 0, codec, kbps, a0);
    keep_tags_and_cover(&mut x, &infos[0], a0, &ext);
    container_opts(&mut x, &ext);
    let out = Pending::new(ctx.dest(suffixed(&files[0], "Joined", &ext)))?;
    ff::run(x.a(out.tmp()), ctx, total, (0.0, 1.0))?;
    Ok(vec![out.commit()?])
}

fn hex(c: Color) -> String {
    format!("0x{:02X}{:02X}{:02X}", c.r, c.g, c.b)
}

fn redact(input: &Path, info: &Info, r: &RedactVideo, ctx: &Ctx) -> OpResult<Outputs> {
    let v = info.video().ok_or_else(no_video)?;
    let areas: Vec<_> = r
        .areas
        .iter()
        .filter_map(|a| {
            let rect = even_rect(a.rect, v.width, v.height)?;
            let s = if a.start.is_finite() { a.start.max(0.0) } else { 0.0 };
            let on = match a.end.filter(|e| e.is_finite()) {
                Some(e) if e <= s => return None,
                Some(e) => format!("between(t,{},{})", secs(s), secs(e)),
                None => format!("gte(t,{})", secs(s)),
            };
            Some((rect, on))
        })
        .collect();
    if areas.is_empty() {
        return Err(bad("Mark at least one area to cover."));
    }
    let mut g = String::new();
    let mut cur = format!("[0:{}]", v.index);
    for (i, ((x, y, w, h), on)) in areas.iter().enumerate() {
        let next = if i + 1 == areas.len() { "[vx]".to_string() } else { format!("[r{i}]") };
        let piece = match r.cover {
            Cover::Solid => format!(
                "{cur}drawbox=x={x}:y={y}:w={w}:h={h}:color={}@{:.3}:t=fill:enable='{on}'{next}",
                hex(r.color),
                r.color.a as f64 / 255.0
            ),
            Cover::Blur => format!(
                "{cur}split[b{i}][c{i}];[c{i}]crop={w}:{h}:{x}:{y},gblur=sigma={:.1}:steps=3[k{i}];[b{i}][k{i}]overlay={x}:{y}:enable='{on}'{next}",
                ((*w).min(*h) as f64 / 4.0).max(4.0)
            ),
            Cover::Pixelate => {
                let block = (w.min(h) / 10).max(4);
                format!(
                    "{cur}split[b{i}][c{i}];[c{i}]crop={w}:{h}:{x}:{y},scale={}:{}:flags=area,scale={w}:{h}:flags=neighbor[k{i}];[b{i}][k{i}]overlay={x}:{y}:enable='{on}'{next}",
                    w.div_ceil(block),
                    h.div_ceil(block)
                )
            }
        };
        if !g.is_empty() {
            g.push(';');
        }
        g += &piece;
        cur = next;
    }
    let ext = out_ext(input, info);
    let mut job = Job::new(info);
    job.complex = Some(g);
    job.copy_audio = true;
    let out = Pending::new(ctx.dest(suffixed(input, "Redacted", &ext)))?;
    encode(input, info, &ext, &job, out.tmp(), ctx)?;
    Ok(vec![out.commit()?])
}

/// Tags that can give away where a recording was made.
fn is_location(key: &str) -> bool {
    let k = key.to_lowercase();
    k.contains("location") || k.contains("gps") || k.contains("xyz") || k.contains("iso6709")
}

fn metadata(input: &Path, info: &Info, m: &Metadata, ctx: &Ctx) -> OpResult<Outputs> {
    let ext = stem_ext(input).1;
    let strip = m.strip_all || (!m.strip_location && m.set.is_empty());
    let out = Pending::new(ctx.dest(suffixed(input, if strip { "No Metadata" } else { "Edited" }, &ext)))?;
    let mut x = Args::default();
    x.input(input);
    // data tracks (GPS, telemetry) are dropped: most containers can't take them back anyway
    let kept: Vec<&Stream> = info.streams.iter().filter(|s| s.kind != "data").collect();
    for s in &kept {
        map(&mut x, s);
    }
    x.all(["-c", "copy"]);
    if strip {
        x.all(["-map_metadata", "-1", "-map_chapters", "-1", "-fflags", "+bitexact"]);
        x.all(["-flags:v", "+bitexact", "-flags:a", "+bitexact"]);
    } else {
        let mut set = m.set.clone();
        if m.strip_location {
            for k in info.tags.keys().filter(|k| is_location(k)) {
                set.insert(k.clone(), String::new());
            }
            for s in &info.streams {
                for k in s.tags.keys().filter(|k| is_location(k)) {
                    set.insert(format!("{}:{k}", s.index), String::new());
                }
            }
        }
        for (k, val) in &set {
            let stream = k.split_once(':').and_then(|(i, key)| Some((i.parse::<usize>().ok()?, key)));
            match stream {
                Some((i, key)) => {
                    if let Some(o) = kept.iter().position(|s| s.index == i) {
                        x.all([format!("-metadata:s:{o}"), format!("{key}={val}")]);
                    }
                }
                None => {
                    x.all(["-metadata".to_string(), format!("{k}={val}")]);
                }
            }
        }
    }
    container_opts(&mut x, &ext);
    ff::run(x.a(out.tmp()), ctx, info.duration, (0.0, 1.0))?;
    Ok(vec![out.commit()?])
}

/// Re-encodes the audio through `af` (video copied when it can be) into the same format.
fn audio_tool(input: &Path, info: &Info, suffix: &str, af: String, span: (f32, f32), ctx: &Ctx) -> OpResult<Outputs> {
    let ext = out_ext(input, info);
    let mut job = Job::new(info);
    job.copy_video = true;
    job.af = Some(af);
    job.span = span;
    let out = Pending::new(ctx.dest(suffixed(input, suffix, &ext)))?;
    encode(input, info, &ext, &job, out.tmp(), ctx)?;
    Ok(vec![out.commit()?])
}

fn normalize(input: &Path, info: &Info, n: &Normalize, ctx: &Ctx) -> OpResult<Outputs> {
    let a = info.audio().next().ok_or_else(|| no_sound(input, info))?;
    let fix = |v: f64, lo: f64, hi: f64, d: f64| if v.is_finite() { v.clamp(lo, hi) } else { d };
    let base = format!(
        "loudnorm=I={:.1}:TP={:.1}:LRA={:.1}",
        fix(n.target, -70.0, -5.0, -14.0),
        fix(n.true_peak, -9.0, 0.0, -1.0),
        fix(n.range, 1.0, 50.0, 11.0)
    );
    let mut x = Args::default();
    x.input(input);
    map(&mut x, a);
    x.all(["-af", &format!("{base}:print_format=json"), "-f", "null", "-"]);
    let log = ff::run_at(&x, ctx, info.duration, (0.0, 0.4), "info")?;
    let m = loudnorm_json(&log).ok_or_else(|| OpError::Failed("ffmpeg didn't report the loudness.".into()))?;
    let get = |k: &str| m[k].as_str().unwrap_or("").to_string();
    if get("input_i").parse::<f64>().ok().is_none_or(|i| !i.is_finite() || i < -70.0) {
        return Err(bad("This file is silent, so there's nothing to normalize."));
    }
    let rate = if a.sample_rate > 0 { a.sample_rate } else { 48000 };
    let af = format!(
        "{base}:measured_I={}:measured_TP={}:measured_LRA={}:measured_thresh={}:offset={}:linear=true,aresample={rate}",
        get("input_i"),
        get("input_tp"),
        get("input_lra"),
        get("input_thresh"),
        get("target_offset")
    );
    audio_tool(input, info, "Normalized", af, (0.4, 1.0), ctx)
}

fn loudnorm_json(log: &str) -> Option<serde_json::Value> {
    let start = log.rfind('{')?;
    let end = log[start..].find('}')? + start;
    serde_json::from_str(&log[start..=end]).ok()
}

fn channels(input: &Path, info: &Info, c: &Channels, ctx: &Ctx) -> OpResult<Outputs> {
    let a = info.audio().next().ok_or_else(|| no_sound(input, info))?;
    let gain = |db: f64| 10f64.powf(if db.is_finite() { db.clamp(-60.0, 24.0) } else { 0.0 } / 20.0);
    let (gl, gr) = (gain(c.left_db), gain(c.right_db));
    let (l, r) = if c.swap { ("c1", "c0") } else { ("c0", "c1") };
    let af = match (a.channels, c.mono) {
        (1, true) => format!("pan=mono|c0={:.6}*c0", (gl + gr) / 2.0),
        (1, false) => format!("pan=stereo|c0={gl:.6}*c0|c1={gr:.6}*c0"),
        (n, mono) => {
            let pre = if n > 2 { "aformat=channel_layouts=stereo," } else { "" };
            if mono {
                format!("{pre}pan=mono|c0={:.6}*c0+{:.6}*c1", gl / 2.0, gr / 2.0)
            } else {
                format!("{pre}pan=stereo|c0={gl:.6}*{l}|c1={gr:.6}*{r}")
            }
        }
    };
    audio_tool(input, info, if c.mono { "Mono" } else { "Stereo" }, af, (0.0, 1.0), ctx)
}

/// Sorted, clamped to the file, overlaps merged.
fn merge_ranges(ranges: &[(f64, f64)], dur: f64) -> Vec<(f64, f64)> {
    let end = if dur > 0.0 { dur } else { f64::MAX };
    let mut r: Vec<(f64, f64)> = ranges
        .iter()
        .filter(|(a, b)| a.is_finite() && b.is_finite())
        .map(|&(a, b)| (a.min(b).clamp(0.0, end), a.max(b).clamp(0.0, end)))
        .filter(|(a, b)| b - a >= 0.001)
        .collect();
    r.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut out: Vec<(f64, f64)> = vec![];
    for (a, b) in r {
        match out.last_mut() {
            Some(last) if a <= last.1 => last.1 = last.1.max(b),
            _ => out.push((a, b)),
        }
    }
    out
}

fn bleep(input: &Path, info: &Info, b: &Bleep, ctx: &Ctx) -> OpResult<Outputs> {
    let a = info.audio().next().ok_or_else(|| no_sound(input, info))?;
    let ranges = merge_ranges(&b.ranges, info.duration);
    if ranges.is_empty() {
        return Err(bad("Mark at least one part to bleep."));
    }
    // ponytail: the ranges go on the command line, so a few hundred at most; a filter script if more
    let on: Vec<String> = ranges.iter().map(|(s, e)| format!("between(t,{},{})", secs(*s), secs(*e))).collect();
    let on = on.join("+");
    let af = if b.silence {
        format!("volume=0:enable='{on}'")
    } else {
        let rate = if a.sample_rate > 0 { a.sample_rate } else { 48000 };
        format!(
            "volume=0:enable='{on}'[m];sine=frequency=1000:sample_rate={rate},volume=0.3,volume=0:enable='not({on})',aformat=channel_layouts={}[t];[m][t]amix=inputs=2:duration=first:normalize=0",
            layout(a)
        )
    };
    audio_tool(input, info, "Bleeped", af, (0.0, 1.0), ctx)
}

fn visualize(input: &Path, info: &Info, p: &Visualize, ctx: &Ctx) -> OpResult<Outputs> {
    let a = info.audio().next().ok_or_else(|| no_sound(input, info))?;
    let (w, h) = match p.aspect {
        Aspect::Landscape => (1920, 1080),
        Aspect::Portrait => (1080, 1920),
        Aspect::Square => (1080, 1080),
    };
    let bg = p.background;
    let wave = if p.color == bg {
        let light = bg.r as u32 + bg.g as u32 + bg.b as u32 > 384;
        if light { Color { r: 0, g: 0, b: 0, a: 255 } } else { Color { r: 255, g: 255, b: 255, a: 255 } }
    } else {
        p.color
    };
    let mut x = Args::default();
    x.input(input);
    let fill = format!("scale={w}:{h}:force_original_aspect_ratio=increase,crop={w}:{h},setsar=1");
    let back = match (&p.image, info.cover()) {
        (Some(img), _) => {
            if !img.is_file() {
                return Err(bad("The background picture can't be found."));
            }
            x.all(["-loop", "1", "-framerate", "30"]).input(img);
            format!("[1:v]{fill},format=yuv420p")
        }
        (None, Some(c)) => format!("[0:{}]{fill},format=yuv420p,loop=loop=-1:size=1,fps=30", c.index),
        (None, None) => format!("color=c={}:s={w}x{h}:r=30", hex(bg)),
    };
    let wh = if p.still { h / 2 } else { h / 3 };
    if p.still {
        let graph = format!(
            "[0:{}]showwavespic=s={w}x{wh}:colors={}[w];{back}[b];[b][w]overlay=(W-w)/2:(H-h)/2,format=rgb24[v]",
            a.index,
            hex(wave)
        );
        x.all(["-filter_complex", &graph, "-map", "[v]", "-frames:v", "1", "-update", "1"]);
        let out = Pending::new(ctx.dest(suffixed(input, "Waveform", "png")))?;
        ff::run(x.a(out.tmp()), ctx, info.duration, (0.0, 1.0))?;
        return Ok(vec![out.commit()?]);
    }
    let graph = format!(
        "[0:{}]showwaves=s={w}x{wh}:mode=cline:rate=30:colors={}[w];{back}[b];[b][w]overlay=(W-w)/2:(H-h)/2:shortest=1,format=yuv420p[v]",
        a.index,
        hex(wave)
    );
    let out = Pending::new(ctx.dest(suffixed(input, "Visualizer", "mp4")))?;
    let px = w as f64 * h as f64 * 30.0;
    ff::first_ok(ff::video_encoders(VCodec::H264, ctx.prefs.video_hw), |enc| {
        let mut y = x.clone();
        y.all(["-filter_complex", &graph, "-map", "[v]", "-map", &format!("0:{}", a.index)]);
        ff::video_args(&mut y, enc, Rate::Q(TOOL_Q + 2), px);
        y.all(["-c:a", "aac", "-b:a", &format!("{}k", ctx.prefs.aac_kbps), "-shortest", "-movflags", "+faststart"]);
        ff::run(y.a(out.tmp()), ctx, info.duration, (0.0, 1.0)).map(drop)
    })?;
    Ok(vec![out.commit()?])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thousands_of_overlapping_and_repeated_bleeps_merge_into_a_few_ranges() {
        let mut r = vec![];
        for i in 0..3000 {
            let s = (i % 10) as f64;
            r.push((s, s + 0.5));
            r.push((s + 0.5, s + 0.25));
        }
        r.push((f64::NAN, 1.0));
        r.push((5.0, 5.0));
        r.push((-3.0, 0.2));
        r.push((9.9, 99.0));
        let m = merge_ranges(&r, 10.0);
        assert_eq!(m.len(), 11);
        assert_eq!(m[0], (0.0, 0.5));
        assert_eq!(m[9], (9.0, 9.5));
        assert_eq!(m[10], (9.9, 10.0), "clamped to the end of the file");
    }

    #[test]
    fn snapshot_times_are_sorted_deduplicated_and_kept_inside_the_video() {
        let t = snapshot_times(&[3.0, 3.0, 1.0, f64::NAN, -1.0, 99.0, 3.0004], 0.0, 10.0).unwrap();
        assert_eq!(t, vec![1.0, 3.0, 9.95]);
        assert_eq!(snapshot_times(&[], 0.0, 10.0).unwrap(), vec![5.0]);
        let every = snapshot_times(&[2.0], 2.5, 10.0).unwrap();
        assert_eq!(every, vec![0.0, 2.0, 2.5, 5.0, 7.5]);
        assert!(snapshot_times(&[], 0.001, 3600.0).is_err());
        assert!(snapshot_times(&vec![1.0; 5000], 0.0, 10.0).unwrap().len() == 1);
    }

    #[test]
    fn crop_rectangles_snap_to_even_pixels_inside_the_frame() {
        let r = |x, y, w, h| Rect { x, y, w, h };
        assert_eq!(even_rect(r(1.0, 3.0, 101.0, 51.0), 1920, 1080), Some((0, 2, 102, 52)));
        assert_eq!(even_rect(r(1900.0, 1000.0, 500.0, 500.0), 1920, 1080), Some((1900, 1000, 20, 80)));
        assert_eq!(even_rect(r(-50.0, -50.0, 10.0, 10.0), 1920, 1080), None);
        assert_eq!(even_rect(r(0.0, 0.0, f64::INFINITY, 10.0), 1920, 1080), None);
        assert_eq!(even_rect(r(0.0, 0.0, 1.0, 1.0), 1920, 1080), None);
    }

    #[test]
    fn split_points_drop_duplicates_and_points_outside_the_file() {
        let at = Split::At { points: vec![5.0, 5.0, 5.05, 0.0, 10.0, -1.0, f64::NAN, 2.0] };
        assert_eq!(split_points(&at, 10.0).unwrap(), vec![2.0, 5.0]);
        assert_eq!(split_points(&Split::Equal { parts: 4 }, 8.0).unwrap(), vec![2.0, 4.0, 6.0]);
        assert!(split_points(&Split::Equal { parts: 1 }, 8.0).is_err());
        assert!(split_points(&Split::Equal { parts: 1000 }, 8.0).is_err());
        assert!(split_points(&Split::At { points: vec![] }, 8.0).is_err());
        assert!(split_points(&Split::EachPage, 8.0).is_err());
    }

    #[test]
    fn sizes_shrink_to_even_numbers_and_never_grow() {
        assert_eq!(fit(1920, 1080, Some(720), None), Some((1280, 720)));
        assert_eq!(fit(1080, 1920, Some(720), None), Some((720, 1280)));
        assert_eq!(fit(1280, 720, Some(1080), None), None);
        assert_eq!(fit(1921, 1081, None, Some(541)), Some((962, 542)));
        assert_eq!(fit(0, 0, Some(720), None), None);
    }

    #[test]
    fn big_speed_changes_chain_atempo_within_its_sweet_spot() {
        assert_eq!(atempo(4.0), "atempo=2,atempo=2.000000");
        assert_eq!(atempo(0.25), "atempo=0.5,atempo=0.500000");
        assert_eq!(atempo(1.5), "atempo=1.500000");
    }

    #[test]
    fn silence_at_both_ends_moves_the_cut_inward() {
        let log = "[silencedetect @ 0x1] silence_start: 0\n[silencedetect @ 0x1] silence_end: 1.5 | silence_duration: 1.5\n\
                   [silencedetect @ 0x1] silence_start: 4.2\n[silencedetect @ 0x1] silence_end: 4.6 | silence_duration: 0.4\n\
                   [silencedetect @ 0x1] silence_start: 8.75\n";
        assert_eq!(silence_edges(log, 0.0, 10.0), (1.5, 8.75));
        assert_eq!(silence_edges("", 2.0, 5.0), (2.0, 5.0));
    }

    #[test]
    fn location_tags_are_recognised_in_any_spelling() {
        assert!(is_location("com.apple.quicktime.location.ISO6709"));
        assert!(is_location("location-eng"));
        assert!(is_location("GPSLatitude"));
        assert!(!is_location("title"));
    }
}
