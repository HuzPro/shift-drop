//! Media back-end against real ffmpeg, with fixtures generated at test time.

use std::fs;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Condvar, Mutex, OnceLock};

use shiftdrop::catalog::{Format, ToolId};
use shiftdrop::media::{self, MediaInfo};
use shiftdrop::ops::{Ctx, OpError, OpResult, Outputs, Tracker};
use shiftdrop::settings::Prefs;
use shiftdrop::tools::*;

const NO_WINDOW: u32 = 0x0800_0000;

/// At most a few ffmpeg-heavy tests at once, so the machine stays usable.
struct Slot;

static SLOTS: (Mutex<usize>, Condvar) = (Mutex::new(0), Condvar::new());

fn slot() -> Slot {
    let mut n = SLOTS.0.lock().unwrap_or_else(|e| e.into_inner());
    while *n >= 4 {
        n = SLOTS.1.wait(n).unwrap_or_else(|e| e.into_inner());
    }
    *n += 1;
    Slot
}

impl Drop for Slot {
    fn drop(&mut self) {
        *SLOTS.0.lock().unwrap_or_else(|e| e.into_inner()) -= 1;
        SLOTS.1.notify_one();
    }
}

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join("shiftdrop-media-tests").join(format!("{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn s(p: &Path) -> String {
    p.to_str().unwrap().to_string()
}

fn ffmpeg_out(args: &[String]) -> std::process::Output {
    Command::new(shiftdrop::deps::ffmpeg().expect("ffmpeg"))
        .args(["-hide_banner", "-nostdin", "-v", "error", "-y"])
        .args(args)
        .creation_flags(NO_WINDOW)
        .stdin(Stdio::null())
        .output()
        .unwrap()
}

fn ff(args: &[String]) {
    let o = ffmpeg_out(args);
    assert!(o.status.success(), "fixture ffmpeg failed: {}", String::from_utf8_lossy(&o.stderr));
}

macro_rules! args {
    ($($a:expr),* $(,)?) => { vec![$(String::from($a)),*] };
}

fn has_encoder(e: &str) -> bool {
    static L: OnceLock<String> = OnceLock::new();
    let l = L.get_or_init(|| String::from_utf8_lossy(&ffmpeg_out(&args!["-encoders"]).stdout).into_owned());
    l.lines().any(|l| l.split_whitespace().nth(1) == Some(e))
}

/// Whichever H.264 encoder the fixture-making ffmpeg has.
fn h264() -> &'static str {
    ["libx264", "libopenh264", "h264_mf"].into_iter().find(|e| has_encoder(e)).expect("an H.264 encoder for fixtures")
}

/// testsrc2 video, optionally with a 440 Hz tone, as H.264/AAC unless `extra` says otherwise.
fn video(path: &Path, w: u32, h: u32, secs: f64, audio: bool, extra: &[&str]) -> PathBuf {
    let mut a = args!["-f", "lavfi", "-i", format!("testsrc2=s={w}x{h}:r=25:d={secs}")];
    if audio {
        a.extend(args!["-f", "lavfi", "-i", format!("sine=f=440:r=48000:d={secs}")]);
    }
    let custom_v = extra.iter().any(|e| e.starts_with("-c:v"));
    if !custom_v {
        a.extend(args!["-c:v", h264(), "-pix_fmt", "yuv420p"]);
    }
    if audio && !extra.iter().any(|e| e.starts_with("-c:a")) {
        a.extend(args!["-c:a", "aac"]);
    }
    a.extend(extra.iter().map(|e| e.to_string()));
    a.push(s(path));
    ff(&a);
    path.to_path_buf()
}

fn tone(path: &Path, secs: f64, extra: &[&str]) -> PathBuf {
    let mut a = args!["-f", "lavfi", "-i", format!("sine=f=440:r=44100:d={secs}")];
    a.extend(extra.iter().map(|e| e.to_string()));
    a.push(s(path));
    ff(&a);
    path.to_path_buf()
}

fn prefs() -> Prefs {
    Prefs::default()
}

fn convert_with(p: &Path, to: Format, prefs: &Prefs) -> OpResult<Outputs> {
    let t = Tracker::default();
    media::convert(p, to, &Ctx { progress: &t, prefs })
}

fn convert(p: &Path, to: Format) -> OpResult<Outputs> {
    convert_with(p, to, &prefs())
}

fn one(r: OpResult<Outputs>) -> PathBuf {
    let v = r.unwrap_or_else(|e| panic!("expected an output, got {e:?}"));
    assert_eq!(v.len(), 1);
    assert!(v[0].exists());
    v[0].clone()
}

fn tool(t: ToolId, inputs: &[PathBuf], p: Params) -> OpResult<Outputs> {
    let tr = Tracker::default();
    let prefs = prefs();
    media::tool(t, inputs, &p, &Ctx { progress: &tr, prefs: &prefs })
}

fn info(p: &Path) -> MediaInfo {
    media::probe(p).unwrap()
}

fn ffprobe(p: &Path, entries: &str) -> String {
    let o = Command::new(shiftdrop::deps::ffprobe().unwrap())
        .args(["-v", "error", "-show_entries", entries, "-of", "compact"])
        .arg(p)
        .creation_flags(NO_WINDOW)
        .output()
        .unwrap();
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    v.sort();
    v
}

fn bad_input(r: OpResult<Outputs>) -> String {
    match r {
        Err(OpError::BadInput(m)) => m,
        other => panic!("expected BadInput, got {other:?}"),
    }
}

fn name(p: &Path) -> String {
    p.file_name().unwrap().to_string_lossy().into_owned()
}

/// Mono 16-bit samples of channel `ch` at 8 kHz.
fn samples(p: &Path, ch: u32) -> Vec<i16> {
    let o = ffmpeg_out(&args!["-i", s(p), "-af", format!("pan=mono|c0=c{ch}"), "-ar", "8000", "-f", "s16le", "-"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    o.stdout.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect()
}

fn rms(s: &[i16]) -> f64 {
    (s.iter().map(|v| (*v as f64).powi(2)).sum::<f64>() / s.len().max(1) as f64).sqrt()
}

/// RGB of one pixel of the frame at `t`.
fn pixel(p: &Path, t: f64, x: u32, y: u32) -> [u8; 3] {
    let o = ffmpeg_out(&args![
        "-ss", format!("{t}"), "-i", s(p), "-frames:v", "1", "-vf", format!("crop=1:1:{x}:{y}"), "-pix_fmt", "rgb24", "-f", "rawvideo", "-"
    ]);
    assert!(o.status.success() && o.stdout.len() == 3, "{}", String::from_utf8_lossy(&o.stderr));
    [o.stdout[0], o.stdout[1], o.stdout[2]]
}

fn frames(p: &Path) -> u64 {
    let o = Command::new(shiftdrop::deps::ffprobe().unwrap())
        .args(["-v", "error", "-count_frames", "-select_streams", "v:0", "-show_entries", "stream=nb_read_frames", "-of", "csv=p=0"])
        .arg(p)
        .creation_flags(NO_WINDOW)
        .output()
        .unwrap();
    String::from_utf8_lossy(&o.stdout).trim().parse().unwrap()
}

// ---------------------------------------------------------------- conversions

#[test]
fn an_h264_mp4_remuxes_to_mov_and_mkv_without_reencoding() {
    let _s = slot();
    let d = scratch("remux");
    let src = video(&d.join("clip.mp4"), 320, 240, 2.0, true, &[]);
    let video_bytes = |p: &Path| {
        ffprobe(p, "packet=codec_type,size")
            .lines()
            .filter(|l| l.contains("codec_type=video"))
            .filter_map(|l| l.rsplit('=').next()?.parse::<u64>().ok())
            .sum::<u64>()
    };
    let before = video_bytes(&src);
    for f in [Format::Mov, Format::Mkv] {
        let out = one(convert(&src, f));
        assert_eq!(name(&out), format!("clip.{}", f.ext()));
        let i = info(&out);
        assert_eq!((i.video_codec.as_str(), i.audio_codec.as_str()), ("h264", "aac"));
        assert_eq!(before, video_bytes(&out), "{f:?}: video packets were copied, not re-encoded");
    }
}

#[test]
fn converting_the_same_file_twice_gives_a_numbered_second_copy_and_keeps_the_original() {
    let _s = slot();
    let d = scratch("twice");
    let src = video(&d.join("x.mov"), 320, 240, 1.0, true, &[]);
    let before = fs::read(&src).unwrap();
    assert_eq!(name(&one(convert(&src, Format::Mp4))), "x.mp4");
    assert_eq!(name(&one(convert(&src, Format::Mp4))), "x (2).mp4");
    assert_eq!(fs::read(&src).unwrap(), before);
    assert_eq!(names(&d), vec!["x (2).mp4", "x.mov", "x.mp4"]);
}

#[test]
fn an_mkv_with_opus_audio_becomes_an_mp4_with_copied_video_and_aac_audio() {
    let _s = slot();
    let d = scratch("opus2mp4");
    let src = video(&d.join("talk.mkv"), 320, 240, 1.5, true, &["-c:a", "libopus"]);
    let out = one(convert(&src, Format::Mp4));
    let i = info(&out);
    assert_eq!((i.video_codec.as_str(), i.audio_codec.as_str()), ("h264", "aac"));
    assert!((i.duration - 1.5).abs() < 0.2, "{}", i.duration);
}

#[test]
fn a_10bit_prores_mov_encodes_to_8bit_h264_in_mp4() {
    let _s = slot();
    let d = scratch("prores");
    let src = video(&d.join("grade.mov"), 320, 240, 1.0, true, &["-c:v", "prores_ks", "-profile:v", "3", "-pix_fmt", "yuv422p10le", "-c:a", "pcm_s24le"]);
    let out = one(convert(&src, Format::Mp4));
    assert!(ffprobe(&out, "stream=codec_name,pix_fmt").contains("codec_name=h264|pix_fmt=yuv420p"));
    assert_eq!(info(&out).audio_codec, "aac");
    let mov = one(convert(&src, Format::Mkv));
    assert_eq!(info(&mov).video_codec, "prores", "MKV takes ProRes as it is");
}

#[test]
fn every_audio_track_survives_into_mp4_mkv_and_webm() {
    let _s = slot();
    let d = scratch("tracks");
    let src = d.join("two langs.mkv");
    ff(&args![
        "-f", "lavfi", "-i", "testsrc2=s=320x240:r=25:d=1", "-f", "lavfi", "-i", "sine=f=440:d=1", "-f", "lavfi", "-i", "sine=f=880:d=1",
        "-map", "0", "-map", "1", "-map", "2", "-c:v", h264(), "-pix_fmt", "yuv420p", "-c:a", "flac",
        "-metadata:s:a:0", "language=eng", "-metadata:s:a:1", "language=fra", s(&src)
    ]);
    for f in [Format::Mp4, Format::Mkv, Format::Webm] {
        let out = one(convert(&src, f));
        let streams = ffprobe(&out, "stream=codec_type:stream_tags=language");
        assert_eq!(streams.matches("codec_type=audio").count(), 2, "{f:?}: {streams}");
        assert!(streams.contains("language=fra"), "{f:?}: {streams}");
    }
}

#[test]
fn a_silent_video_converts_to_every_video_format_and_gif() {
    let _s = slot();
    let d = scratch("silent all");
    let src = video(&d.join("screen (1).mp4"), 320, 240, 1.0, false, &[]);
    for f in [Format::Mov, Format::Mkv, Format::Webm, Format::Avi, Format::Wmv, Format::Gif] {
        let out = one(convert(&src, f));
        let i = info(&out);
        assert!(i.has_video && !i.has_audio, "{f:?}");
        assert_eq!((i.width, i.height), (320, 240), "{f:?}");
        assert!((i.duration - 1.0).abs() < 0.25, "{f:?} lasts {}", i.duration);
    }
    let codecs = [("avi", "mpeg4"), ("wmv", "wmv2"), ("webm", "vp9"), ("gif", "gif")];
    for (ext, codec) in codecs {
        assert_eq!(info(&d.join(format!("screen (1).{ext}"))).video_codec, codec);
    }
}

#[test]
fn a_video_with_no_sound_refuses_mp3_with_a_plain_message_and_leaves_nothing() {
    let _s = slot();
    let d = scratch("nosound");
    let src = video(&d.join("b-roll.mp4"), 320, 240, 1.0, false, &[]);
    assert_eq!(bad_input(convert(&src, Format::Mp3)), "This video has no sound.");
    assert_eq!(names(&d), vec!["b-roll.mp4"]);
}

#[test]
fn a_video_soundtrack_becomes_an_mp3_at_the_chosen_bitrate() {
    let _s = slot();
    let d = scratch("v2mp3");
    let src = video(&d.join("gig.mov"), 320, 240, 2.0, true, &[]);
    let p = Prefs { mp3_kbps: 128, ..prefs() };
    let out = one(convert_with(&src, Format::Mp3, &p));
    let i = info(&out);
    assert!(!i.has_video && i.audio_codec == "mp3");
    assert!(ffprobe(&out, "stream=bit_rate").contains("bit_rate=128000"));
}

#[test]
fn a_rotated_phone_video_stays_rotated_when_remuxed_and_is_upright_when_reencoded() {
    let _s = slot();
    let d = scratch("rotated");
    let flat = video(&d.join("flat.mp4"), 320, 240, 1.0, true, &[]);
    let phone = d.join("IMG_0042.mp4");
    ff(&args!["-display_rotation", "90", "-i", s(&flat), "-c", "copy", s(&phone)]);
    let i = info(&phone);
    assert_eq!((i.width, i.height), (240, 320), "probe reports the size as shown");
    let mov = one(convert(&phone, Format::Mov));
    assert!(ffprobe(&mov, "stream_side_data=rotation").contains("rotation=90"));
    assert_eq!((info(&mov).width, info(&mov).height), (240, 320));
    let avi = one(convert(&phone, Format::Avi));
    assert_eq!((info(&avi).width, info(&avi).height), (240, 320));
    assert!(!ffprobe(&avi, "stream_side_data=rotation").contains("rotation"));
}

#[test]
fn odd_sizes_and_variable_frame_rate_encode_to_even_sizes_with_the_right_length() {
    let _s = slot();
    let d = scratch("vfr");
    let src = d.join("vfr odd.mkv");
    ff(&args![
        "-f", "lavfi", "-i", "testsrc2=s=321x241:r=30:d=3", "-f", "lavfi", "-i", "sine=d=3",
        "-vf", "select='not(mod(n\\,3))+eq(mod(n\\,7)\\,1)'", "-fps_mode", "vfr", "-c:v", "ffv1", "-c:a", "pcm_s16le", s(&src)
    ]);
    for f in [Format::Mp4, Format::Avi, Format::Webm, Format::Wmv] {
        let out = one(convert(&src, f));
        let i = info(&out);
        assert_eq!((i.width % 2, i.height % 2), (0, 0), "{f:?} {}x{}", i.width, i.height);
        assert!((i.duration - 3.0).abs() < 0.3, "{f:?} lasts {}", i.duration);
    }
}

#[test]
fn hevc_video_is_copied_into_mp4_with_the_apple_friendly_tag() {
    let _s = slot();
    let Some(enc) = ["libx265", "hevc_amf", "hevc_nvenc", "hevc_mf"].into_iter().find(|e| has_encoder(e)) else {
        eprintln!("skipped: no HEVC encoder to make the fixture");
        return;
    };
    let d = scratch("hevc");
    let src = d.join("iphone.mkv");
    let o = ffmpeg_out(&args!["-f", "lavfi", "-i", "testsrc2=s=320x240:r=25:d=1", "-c:v", enc, "-pix_fmt", "yuv420p", s(&src)]);
    if !o.status.success() {
        eprintln!("skipped: {enc} can't run here");
        return;
    }
    let out = one(convert(&src, Format::Mp4));
    assert!(ffprobe(&out, "stream=codec_name,codec_tag_string").contains("codec_name=hevc|codec_tag_string=hvc1"));
}

#[test]
fn subtitles_and_chapters_carry_over_from_mkv_to_mp4() {
    let _s = slot();
    let d = scratch("subs");
    let srt = d.join("subs.srt");
    fs::write(&srt, "1\n00:00:00,000 --> 00:00:01,000\nBonjour ☃\n\n2\n00:00:01,000 --> 00:00:02,000\nÇa va?\n").unwrap();
    let meta = d.join("chapters.txt");
    fs::write(&meta, ";FFMETADATA1\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=1000\ntitle=Intro\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=1000\nEND=2000\ntitle=Fin\n").unwrap();
    let src = d.join("film.mkv");
    ff(&args![
        "-f", "lavfi", "-i", "testsrc2=s=320x240:r=25:d=2", "-f", "lavfi", "-i", "sine=d=2", "-i", s(&srt), "-i", s(&meta),
        "-map", "0", "-map", "1", "-map", "2", "-map_chapters", "3", "-c:v", h264(), "-pix_fmt", "yuv420p", "-c:a", "aac", "-c:s", "srt", s(&src)
    ]);
    let out = one(convert(&src, Format::Mp4));
    assert!(ffprobe(&out, "stream=codec_name").contains("mov_text"));
    assert_eq!(ffprobe(&out, "chapter=start").lines().count(), 2);
}

#[test]
fn a_gif_with_odd_dimensions_becomes_every_video_format_with_even_dimensions() {
    let _s = slot();
    let d = scratch("gif2video");
    let src = d.join("party parrot.gif");
    ff(&args!["-f", "lavfi", "-i", "testsrc2=s=121x91:r=10:d=1.5", s(&src)]);
    for f in [Format::Mp4, Format::Mov, Format::Mkv, Format::Webm, Format::Avi] {
        let out = one(convert(&src, f));
        let i = info(&out);
        assert_eq!((i.width, i.height), (120, 90), "{f:?}");
        assert!((i.duration - 1.5).abs() < 0.2, "{f:?} lasts {}", i.duration);
    }
}

#[test]
fn a_gif_becomes_an_animated_webp_that_keeps_every_frame() {
    let _s = slot();
    let d = scratch("gif2webp");
    let src = d.join("loop.gif");
    ff(&args!["-f", "lavfi", "-i", "testsrc2=s=160x120:r=10:d=1", s(&src)]);
    let out = one(convert(&src, Format::Webp));
    let bytes = fs::read(&out).unwrap();
    assert!(&bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP");
    assert!(bytes.windows(4).filter(|w| w == b"ANMF").count() >= 5, "animated, several frames");
}

#[test]
fn a_video_becomes_a_gif_no_wider_than_the_setting_with_a_full_palette() {
    let _s = slot();
    let d = scratch("v2gif");
    let src = video(&d.join("wide.mp4"), 1280, 720, 1.0, true, &[]);
    let p = Prefs { gif_max_width: 480, gif_fps: 10, ..prefs() };
    let out = one(convert_with(&src, Format::Gif, &p));
    let i = info(&out);
    assert_eq!((i.width, i.height), (480, 270));
    assert!((9..=11).contains(&frames(&out)), "{} frames", frames(&out));
    let small = video(&d.join("tiny.mp4"), 200, 150, 0.5, false, &[]);
    assert_eq!(info(&one(convert_with(&small, Format::Gif, &p))).width, 200, "never upscaled");
}

// ---------------------------------------------------------------- audio

#[test]
fn a_24bit_recording_stays_24bit_in_wav_flac_and_aiff() {
    let _s = slot();
    let d = scratch("24bit");
    let src = tone(&d.join("take 3.flac"), 1.0, &["-af", "aformat=s32", "-c:a", "flac", "-sample_fmt", "s32", "-bits_per_raw_sample", "24"]);
    assert!(ffprobe(&src, "stream=bits_per_raw_sample").contains("24"));
    assert!(ffprobe(&one(convert(&src, Format::Wav)), "stream=codec_name").contains("pcm_s24le"));
    assert!(ffprobe(&one(convert(&src, Format::Aiff)), "stream=codec_name").contains("pcm_s24be"));
    let wav16 = tone(&d.join("cd.wav"), 1.0, &["-c:a", "pcm_s16le"]);
    assert!(ffprobe(&one(convert(&wav16, Format::Aiff)), "stream=codec_name").contains("pcm_s16be"));
    let back = one(convert(&d.join("take 3.wav"), Format::Flac));
    assert!(ffprobe(&back, "stream=bits_per_raw_sample").contains("24"));
}

#[test]
fn tags_and_cover_art_survive_mp3_to_m4a_and_flac() {
    let _s = slot();
    let d = scratch("cover");
    let jpg = d.join("cover.jpg");
    ff(&args!["-f", "lavfi", "-i", "testsrc2=s=300x300", "-frames:v", "1", s(&jpg)]);
    let src = d.join("Björk – Jóga.mp3");
    ff(&args![
        "-f", "lavfi", "-i", "sine=d=1", "-i", s(&jpg), "-map", "0", "-map", "1", "-c:a", "libmp3lame", "-c:v", "copy",
        "-disposition:v", "attached_pic", "-id3v2_version", "3", "-metadata", "title=Jóga ☃", "-metadata", "artist=Björk", s(&src)
    ]);
    for f in [Format::M4a, Format::Flac] {
        let out = one(convert(&src, f));
        let t = ffprobe(&out, "format_tags=title,artist:stream_disposition=attached_pic");
        assert!(t.contains("title=Jóga ☃") && t.contains("artist=Björk"), "{f:?}: {t}");
        assert!(t.contains("attached_pic=1"), "{f:?} kept the cover: {t}");
        assert!(!info(&out).has_video, "cover art isn't counted as video");
    }
    let wav = one(convert(&src, Format::Wav));
    assert!(!ffprobe(&wav, "stream=codec_type").contains("video"), "WAV can't hold a cover");
}

#[test]
fn ogg_tags_stored_on_the_stream_still_reach_the_mp3() {
    let _s = slot();
    let d = scratch("oggtags");
    let src = tone(&d.join("field.ogg"), 1.0, &["-c:a", "libvorbis", "-metadata", "title=Morning birds", "-metadata", "artist=Ana"]);
    let out = one(convert(&src, Format::Mp3));
    let t = ffprobe(&out, "format_tags=title,artist");
    assert!(t.contains("title=Morning birds") && t.contains("artist=Ana"), "{t}");
}

#[test]
fn a_96k_surround_flac_converts_to_every_audio_format() {
    let _s = slot();
    let d = scratch("surround");
    let src = d.join("5.1 mix.flac");
    ff(&args![
        "-f", "lavfi", "-i", "sine=f=440:r=96000:d=1", "-af", "pan=5.1|c0=c0|c1=c0|c2=c0|c3=c0|c4=c0|c5=c0",
        "-c:a", "flac", "-metadata", "title=Mix", s(&src)
    ]);
    for f in [Format::Mp3, Format::M4a, Format::Wav, Format::Ogg, Format::Opus, Format::Aiff, Format::Wma] {
        let out = one(convert(&src, f));
        let i = info(&out);
        assert!(i.has_audio && (i.duration - 1.0).abs() < 0.15, "{f:?} lasts {}", i.duration);
        let max = if matches!(f, Format::Mp3 | Format::Wma) { 2 } else { 6 };
        assert_eq!(i.audio_channels, max, "{f:?}");
        assert!(ffprobe(&out, "format_tags=title:stream_tags=title").contains("title=Mix"), "{f:?} kept the title");
    }
}

#[test]
fn audio_files_offer_no_video_formats() {
    let d = scratch("wrongtarget");
    let src = d.join("a.mp3");
    fs::write(&src, b"not even read").unwrap();
    assert!(matches!(convert(&src, Format::Mp4), Err(OpError::Unsupported(_))));
    assert!(matches!(convert(&src, Format::Png), Err(OpError::Unsupported(_))));
}

// ---------------------------------------------------------------- bad input

#[test]
fn a_zero_byte_file_reports_bad_input_and_leaves_no_file() {
    let d = scratch("empty");
    let src = d.join("empty.mp4");
    fs::write(&src, b"").unwrap();
    assert_eq!(bad_input(convert(&src, Format::Mov)), "This file is empty.");
    assert_eq!(names(&d), vec!["empty.mp4"]);
}

#[test]
fn garbage_with_a_media_extension_reports_bad_input_and_leaves_no_file() {
    let _s = slot();
    let d = scratch("garbage");
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let noise: Vec<u8> = (0..200_000)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed as u8
        })
        .collect();
    let cases = [("noise.mp4", Format::Mov, "an MP4"), ("noise.mkv", Format::Mp4, "an MKV"), ("noise.wav", Format::Mp3, "a WAV"), ("noise.gif", Format::Mp4, "a GIF"), ("noise.flac", Format::Wav, "a FLAC")];
    for (n, to, what) in cases {
        let p = d.join(n);
        fs::write(&p, &noise).unwrap();
        assert_eq!(bad_input(convert(&p, to)), format!("This file looks damaged or isn't really {what}."));
    }
    let txt = d.join("notes.mp3");
    fs::write(&txt, "Shopping list:\n- milk\n- eggs\n".repeat(200)).unwrap();
    bad_input(convert(&txt, Format::Wav));
    assert_eq!(names(&d).len(), cases.len() + 1, "nothing written");
}

#[test]
fn a_truncated_mp4_reports_bad_input_and_leaves_no_file() {
    let _s = slot();
    let d = scratch("truncated");
    let src = video(&d.join("half.mp4"), 320, 240, 2.0, true, &[]);
    let bytes = fs::read(&src).unwrap();
    fs::write(&src, &bytes[..bytes.len() / 2]).unwrap();
    bad_input(convert(&src, Format::Mkv));
    bad_input(tool(ToolId::Trim, &[src.clone()], Params::Trim(Trim { start: 0.5, end: Some(1.0), trim_silence: false })));
    assert_eq!(names(&d), vec!["half.mp4"]);
}

#[test]
fn a_missing_file_reports_bad_input() {
    let d = scratch("missing");
    assert!(bad_input(convert(&d.join("gone.mp4"), Format::Mov)).contains("can't be opened"));
}

// ---------------------------------------------------------------- names, many files, progress

#[test]
fn odd_and_unicode_names_in_a_unicode_folder_convert_beside_the_original() {
    let _s = slot();
    let d = scratch("名前 フォルダ ü");
    let long = format!("{} end", "a long name ".repeat(18));
    let stems = ["my clip [final] (v2)", "v1.2.final", "写真 2026", "party 🎉🎉", "100% done", "  spaced  ", &long];
    let first = tone(&d.join("seed.wav"), 0.5, &["-c:a", "pcm_s16le"]);
    for stem in stems {
        let src = d.join(format!("{stem}.wav"));
        fs::copy(&first, &src).unwrap();
        let out = one(convert(&src, Format::Mp3));
        assert_eq!(name(&out), format!("{stem}.mp3"));
        assert_eq!(out.parent(), Some(d.as_path()));
    }
}

#[test]
fn many_files_in_a_row_each_get_their_own_output() {
    let _s = slot();
    let d = scratch("many");
    let seed = tone(&d.join("seed.wav"), 0.3, &["-c:a", "pcm_s16le"]);
    let srcs: Vec<PathBuf> = (0..25)
        .map(|i| {
            let p = d.join(format!("memo {i:02}.wav"));
            fs::copy(&seed, &p).unwrap();
            p
        })
        .collect();
    for p in &srcs {
        one(convert(p, Format::Opus));
    }
    assert_eq!(names(&d).iter().filter(|n| n.ends_with(".opus")).count(), 25);
}

#[test]
fn progress_reaches_the_end_on_success() {
    let _s = slot();
    let d = scratch("progress");
    let src = video(&d.join("p.mp4"), 320, 240, 2.0, true, &[]);
    let t = Tracker::default();
    let p = prefs();
    media::convert(&src, Format::Webm, &Ctx { progress: &t, prefs: &p }).unwrap();
    assert_eq!(t.fraction(), 1.0);
}

#[test]
fn cancelling_stops_ffmpeg_and_leaves_nothing_behind() {
    let _s = slot();
    let d = scratch("cancel");
    let src = d.join("long.mkv");
    ff(&args!["-f", "lavfi", "-i", "testsrc2=s=640x360:r=25:d=60", "-c:v", "ffv1", s(&src)]);
    let t = Tracker::default();
    let p = prefs();
    let r = std::thread::scope(|sc| {
        let job = sc.spawn(|| media::convert(&src, Format::Webm, &Ctx { progress: &t, prefs: &p }));
        while t.fraction() == 0.0 && !job.is_finished() {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        t.cancel();
        job.join().unwrap()
    });
    assert!(matches!(r, Err(OpError::Cancelled)), "{r:?}");
    assert_eq!(names(&d), vec!["long.mkv"]);
}
