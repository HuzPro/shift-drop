//! Format conversions, plus the encoder/container rules the tools share.

use std::collections::BTreeMap;
use std::path::Path;

use super::ff::{self, Args, Rate, VCodec};
use super::{Info, Stream, damaged, work_file};
use crate::catalog::{Format, Kind, kind_of};
use crate::naming::{self, Pending};
use crate::ops::{Ctx, OpError, OpResult, Outputs};
use crate::settings::Prefs;

/// x264-CRF-like quality for plain conversions.
const CONVERT_Q: u32 = 21;

pub fn convert(input: &Path, to: Format, ctx: &Ctx) -> OpResult<Outputs> {
    use Format::*;
    let kind = kind_of(input);
    let offered = match kind {
        Kind::Audio => matches!(to, Mp3 | M4a | Wav | Flac | Ogg | Opus | Aiff | Wma),
        Kind::Video => matches!(to, Mp4 | Mov | Mkv | Webm | Avi | Wmv | Gif | Mp3),
        Kind::Gif => matches!(to, Mp4 | Mov | Mkv | Webm | Avi | Webp),
        _ => false,
    };
    if !offered {
        return Err(OpError::Unsupported(format!("ShiftDrop can't turn this file into {}.", to.label())));
    }
    let info = Info::of(input)?;
    let out = Pending::new(ctx.dest(naming::converted(input, to.ext())))?;
    match to {
        Mp3 | M4a | Wav | Flac | Ogg | Opus | Aiff | Wma => {
            let a = info.audio().next().ok_or_else(|| no_sound(input, &info))?;
            let (codec, kbps) = audio_target(to.ext(), ctx.prefs).unwrap_or(("aac", ctx.prefs.aac_kbps));
            let plans: &[bool] = if can_copy_audio(to.ext(), a) { &[true, false] } else { &[false] };
            ff::first_ok(plans.iter().copied(), |copy| {
                let mut x = Args::default();
                x.input(input).all(["-map", &format!("0:{}", a.index)]);
                if copy {
                    x.all(["-c:a", "copy"]);
                } else {
                    audio_args(&mut x, 0, codec, kbps, a);
                }
                keep_tags_and_cover(&mut x, &info, a, to.ext());
                container_opts(&mut x, to.ext());
                ff::run(x.a(out.tmp()), ctx, info.duration, (0.0, 1.0)).map(drop)
            })?;
        }
        Gif => {
            let v = info.video().ok_or_else(no_video)?;
            let look = GifLook { fps: ctx.prefs.gif_fps as f64, width: ctx.prefs.gif_max_width, colors: 256, dither: "sierra2_4a" };
            gif(input, &info, v, &look, out.tmp(), ctx)?;
        }
        Webp => {
            let v = info.video().ok_or_else(no_video)?;
            let enc = ["libwebp_anim", "libwebp"].into_iter().find(|e| ff::has_encoder(e)).ok_or_else(|| {
                OpError::Unsupported("This copy of ShiftDrop can't write WEBP animations.".into())
            })?;
            let mut x = Args::default();
            x.input(input).all(["-map", &format!("0:{}", v.index), "-c:v", enc]);
            x.all(["-quality:v", &ctx.prefs.webp_quality.to_string(), "-loop", "0", "-fps_mode", "passthrough"]);
            ff::run(x.a(out.tmp()), ctx, info.duration, (0.0, 1.0))?;
        }
        _ => video_file(input, &info, to.ext(), kind == Kind::Gif, out.tmp(), ctx)?,
    }
    Ok(vec![out.commit()?])
}

pub fn no_video() -> OpError {
    OpError::BadInput("This file has no video.".into())
}

pub fn no_sound(input: &Path, info: &Info) -> OpError {
    if info.video().is_some() { OpError::BadInput("This video has no sound.".into()) } else { damaged(input) }
}

/// Can `s` go into a `container` file untouched?
pub fn fits(container: &str, s: &Stream) -> bool {
    let c = s.codec.as_str();
    match (container, s.kind.as_str()) {
        ("mp4" | "m4v", "video") => matches!(c, "h264" | "hevc" | "av1"),
        ("mov", "video") => matches!(c, "h264" | "hevc" | "prores"),
        ("mp4" | "m4v", "audio") => matches!(c, "aac" | "mp3" | "alac"),
        ("mov", "audio") => matches!(c, "aac" | "mp3" | "alac") || c.starts_with("pcm_s"),
        ("mkv", "video") => !matches!(c, "gif" | "none" | ""),
        ("mkv", "audio") => !c.is_empty() && c != "none",
        ("webm", "video") => matches!(c, "vp8" | "vp9" | "av1"),
        ("webm", "audio") => matches!(c, "opus" | "vorbis"),
        ("avi", "video") => matches!(c, "mpeg4" | "mjpeg"),
        ("avi", "audio") => matches!(c, "mp3" | "ac3" | "pcm_s16le"),
        ("wmv", "video") => matches!(c, "wmv1" | "wmv2" | "wmv3" | "vc1"),
        ("wmv", "audio") => matches!(c, "wmav1" | "wmav2" | "wmapro"),
        _ => false,
    }
}

/// Can `a` be stream-copied into a file with extension `ext`?
pub fn can_copy_audio(ext: &str, a: &Stream) -> bool {
    let c = a.codec.as_str();
    let same = match ext {
        "mp3" => c == "mp3",
        "m4a" | "aac" => c == "aac",
        "ogg" | "oga" => c == "vorbis",
        "opus" => c == "opus",
        "wma" => c == "wmav2",
        "ac3" => c == "ac3",
        "flac" => c == "flac",
        "wav" => matches!(c, "pcm_s16le" | "pcm_s24le"),
        "aif" | "aiff" | "aifc" => matches!(c, "pcm_s16be" | "pcm_s24be"),
        _ => false,
    };
    same || fits(ext, a)
}

/// How a subtitle stream goes into `container`, if it can.
fn subtitle_codec(container: &str, s: &Stream) -> Option<&'static str> {
    let text = matches!(s.codec.as_str(), "subrip" | "srt" | "ass" | "ssa" | "webvtt" | "mov_text" | "text");
    match container {
        "mp4" | "m4v" | "mov" => text.then_some("mov_text"),
        "mkv" if s.codec == "mov_text" => Some("srt"),
        "mkv" => Some("copy"),
        "webm" => text.then_some("webvtt"),
        _ => None,
    }
}

/// Video and audio codecs a re-encoded `container` file gets.
pub fn video_target(container: &str, prefs: &Prefs) -> (VCodec, &'static str, u32) {
    match container {
        "webm" => (VCodec::Vp9, "libopus", prefs.opus_kbps),
        "avi" => (VCodec::Mpeg4, "libmp3lame", prefs.mp3_kbps),
        "wmv" => (VCodec::Wmv2, "wmav2", 192),
        _ => (VCodec::H264, "aac", prefs.aac_kbps),
    }
}

/// The encoder and bitrate an audio file with extension `ext` is written with. None = ShiftDrop
/// doesn't write that format and uses M4A instead.
pub fn audio_target(ext: &str, prefs: &Prefs) -> Option<(&'static str, u32)> {
    Some(match ext {
        "mp3" => ("libmp3lame", prefs.mp3_kbps),
        "m4a" | "aac" => ("aac", prefs.aac_kbps),
        "wav" => ("pcm_s16le", 0),
        "flac" => ("flac", 0),
        "ogg" | "oga" => ("libvorbis", 192),
        "opus" => ("libopus", prefs.opus_kbps),
        "aif" | "aiff" | "aifc" => ("pcm_s16be", 0),
        "wma" => ("wmav2", 192),
        "ac3" => ("ac3", 384),
        _ => return None,
    })
}

/// Encoder options for output audio stream `k` from source stream `src`.
pub fn audio_args(a: &mut Args, k: usize, codec: &str, kbps: u32, src: &Stream) {
    let o = |name: &str| format!("-{name}:a:{k}");
    let codec = match codec {
        "pcm_s16le" if src.bits > 16 => "pcm_s24le",
        "pcm_s16be" if src.bits > 16 => "pcm_s24be",
        c => c,
    };
    a.all([o("c"), codec.into()]);
    if codec == "libvorbis" {
        // libvorbis can't hold a set bitrate for every rate and layout; quality mode always works
        let q = if kbps <= 128 { (kbps as f64 - 64.0) / 16.0 } else { 4.0 + (kbps as f64 - 128.0) / 32.0 };
        a.all([o("q"), format!("{:.1}", q.clamp(-1.0, 10.0))]);
    } else if kbps > 0 && !codec.starts_with("pcm") && codec != "flac" {
        a.all([o("b"), format!("{kbps}k")]);
    }
    let max_channels = match codec {
        "libmp3lame" | "wmav2" => 2,
        "ac3" => 6,
        _ => 8,
    };
    if src.channels > max_channels {
        a.all([o("ac"), max_channels.to_string()]);
    }
    if matches!(codec, "wmav2" | "ac3") && src.sample_rate > 48000 {
        a.all([o("ar"), "48000".into()]);
    }
}

fn user_tags(m: &BTreeMap<String, String>) -> bool {
    m.keys().any(|k| {
        !matches!(
            k.to_lowercase().as_str(),
            "encoder" | "major_brand" | "minor_version" | "compatible_brands" | "language" | "handler_name" | "vendor_id" | "creation_time"
        )
    })
}

/// Ogg/Opus keep their tags on the stream, everything else on the file; map whichever has them.
/// Cover art comes along for formats that hold it.
pub fn keep_tags_and_cover(a: &mut Args, info: &Info, audio: &Stream, ext: &str) {
    if !user_tags(&info.tags) && user_tags(&audio.tags) {
        a.all(["-map_metadata", &format!("0:s:{}", audio.index)]);
    }
    if matches!(ext, "mp3" | "m4a" | "flac")
        && let Some(c) = info.cover()
    {
        a.all(["-map", &format!("0:{}", c.index), "-c:v", "copy", "-disposition:v:0", "attached_pic"]);
    }
}

pub fn container_opts(a: &mut Args, ext: &str) {
    match ext {
        "mp4" | "m4v" | "mov" | "m4a" => a.all(["-movflags", "+faststart"]),
        "mp3" => a.all(["-id3v2_version", "3"]),
        "aif" | "aiff" | "aifc" => a.all(["-write_id3v2", "1"]),
        "wav" => a.all(["-rf64", "auto"]),
        _ => a,
    };
}

/// Even dimensions (and a steady frame rate for GIFs), 8-bit 4:2:0, for every encoder we use.
pub fn even_chain(extra: &[String], from_gif: bool, info: &Info) -> String {
    let mut f: Vec<String> = extra.to_vec();
    if from_gif {
        f.insert(0, format!("fps={}", gif_rate(info)));
    }
    f.push("scale=trunc(iw/2)*2:trunc(ih/2)*2".into());
    f.push("format=yuv420p".into());
    f.join(",")
}

/// GIF delays are in centiseconds and vary frame to frame; a fixed 30 (or 50) fps keeps them
/// within a frame of where they should be.
fn gif_rate(info: &Info) -> u32 {
    if info.fps() > 30.0 { 50 } else { 30 }
}

pub fn pixels_per_sec(info: &Info) -> f64 {
    info.video().map_or(0.0, |v| v.width as f64 * v.height as f64) * info.fps()
}

/// Whole-file conversion into a video container, copying every stream the container can hold.
fn video_file(input: &Path, info: &Info, ext: &str, from_gif: bool, tmp: &Path, ctx: &Ctx) -> OpResult<()> {
    let (vcodec, acodec, akbps) = video_target(ext, ctx.prefs);
    let v = info.video();
    let copy_v = !from_gif && v.is_some_and(|v| fits(ext, v));
    let copy_any = copy_v || info.audio().any(|a| fits(ext, a));
    let encs = if v.is_some() { ff::video_encoders(vcodec, ctx.prefs.video_hw) } else { vec![] };
    let mut plans: Vec<(bool, Option<&str>)> = vec![];
    for allow_copy in if copy_any { vec![true, false] } else { vec![false] } {
        match v {
            Some(_) if !(allow_copy && copy_v) => plans.extend(encs.iter().map(|e| (allow_copy, Some(*e)))),
            _ => plans.push((allow_copy, None)),
        }
    }
    ff::first_ok(plans, |(allow_copy, enc)| {
        let mut x = Args::default();
        x.input(input);
        if let Some(v) = v {
            x.all(["-map", &format!("0:{}", v.index)]);
            match enc {
                None => x.all(["-c:v", "copy"]),
                Some(enc) => {
                    x.all(["-filter:v", &even_chain(&[], from_gif, info)]);
                    ff::video_args(&mut x, enc, Rate::Q(CONVERT_Q), pixels_per_sec(info));
                    if matches!(ext, "avi" | "wmv") {
                        let fps = if from_gif { gif_rate(info) as f64 } else { info.fps() };
                        x.all(["-r", &format!("{fps:.3}")]);
                    }
                    &mut x
                }
            };
            let hevc = enc.map_or(v.codec == "hevc", |e| e.starts_with("hevc"));
            if hevc && matches!(ext, "mp4" | "m4v" | "mov") {
                x.all(["-tag:v", "hvc1"]);
            }
        }
        for (k, a) in info.audio().enumerate() {
            x.all(["-map", &format!("0:{}", a.index)]);
            if allow_copy && fits(ext, a) {
                x.all([format!("-c:a:{k}"), "copy".into()]);
            } else {
                audio_args(&mut x, k, acodec, akbps, a);
            }
        }
        if allow_copy {
            let subs = info.streams.iter().filter(|s| s.kind == "subtitle");
            for (k, (s, c)) in subs.filter_map(|s| subtitle_codec(ext, s).map(|c| (s, c))).enumerate() {
                x.all(["-map".into(), format!("0:{}", s.index), format!("-c:s:{k}"), c.into()]);
            }
            if ext == "mkv" {
                x.all(["-map", "0:t?", "-c:t", "copy"]);
            }
        }
        container_opts(&mut x, ext);
        ff::run(x.a(tmp), ctx, info.duration, (0.0, 1.0)).map(drop)
    })
}

pub struct GifLook {
    pub fps: f64,
    pub width: u32,
    pub colors: u32,
    pub dither: &'static str,
}

/// Two passes (palette, then frames) so a long clip never has to sit in memory.
pub fn gif(input: &Path, info: &Info, v: &Stream, look: &GifLook, tmp: &Path, ctx: &Ctx) -> OpResult<()> {
    let fps = if v.fps > 0.0 { look.fps.min(v.fps) } else { look.fps };
    let pre = format!("fps={fps:.3},scale={}:-1:flags=lanczos", look.width.min(v.width).max(1));
    let palette = work_file("palette.png")?;
    let mut x = Args::default();
    x.input(input).all(["-map", &format!("0:{}", v.index)]);
    x.all(["-vf", &format!("{pre},palettegen=max_colors={}", look.colors), "-frames:v", "1", "-update", "1"]);
    ff::run(x.a(palette.tmp()), ctx, info.duration, (0.0, 0.3))?;
    let mut y = Args::default();
    y.input(input).input(palette.tmp());
    let graph = format!("[0:{}]{pre}[v];[v][1:v]paletteuse=dither={}:diff_mode=rectangle", v.index, look.dither);
    y.all(["-filter_complex", &graph, "-loop", "0"]);
    ff::run(y.a(tmp), ctx, info.duration, (0.3, 1.0)).map(drop)
}
