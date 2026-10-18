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

/// A fresh folder per test; the next run clears it.
fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join("shiftdrop-media-tests").join(name);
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
    ($($a:expr),* $(,)?) => { [$(String::from($a)),*] };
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
    let mut a = args!["-f", "lavfi", "-i", format!("testsrc2=s={w}x{h}:r=25:d={secs}")].to_vec();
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
    let mut a = args!["-f", "lavfi", "-i", format!("sine=f=440:r=44100:d={secs}")].to_vec();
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

fn tool1(t: ToolId, input: &Path, p: Params) -> OpResult<Outputs> {
    tool(t, &[input.to_path_buf()], p)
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
        "-ss", format!("{t}"), "-i", s(p), "-frames:v", "1", "-vf", format!("format=rgb24,crop=1:1:{x}:{y}"), "-pix_fmt", "rgb24", "-f", "rawvideo", "-"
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
    bad_input(tool1(ToolId::Trim, &src, Params::Trim(Trim { start: 0.5, end: Some(1.0), trim_silence: false })));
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

#[test]
fn with_the_gpu_switched_off_videos_still_encode_in_software() {
    let _s = slot();
    let d = scratch("nohw");
    let src = video(&d.join("lossless.mkv"), 321, 241, 1.0, true, &["-c:v", "ffv1"]);
    let p = Prefs { video_hw: false, ..prefs() };
    let out = one(convert_with(&src, Format::Mp4, &p));
    let i = info(&out);
    assert_eq!((i.video_codec.as_str(), i.width, i.height), ("h264", 320, 240));
}

// ---------------------------------------------------------------- tools

fn level(level: Level) -> Params {
    Params::Compress(Compress { squeeze: Squeeze::Level { level }, ..Default::default() })
}

fn squeeze(squeeze: Squeeze, max_side: Option<u32>) -> Params {
    Params::Compress(Compress { squeeze, max_side, format: None })
}

fn size(p: &Path) -> u64 {
    fs::metadata(p).unwrap().len()
}

#[test]
fn compressing_a_1080p_video_shrinks_it_and_strong_caps_it_at_720p() {
    let _s = slot();
    let d = scratch("compress video");
    let src = video(&d.join("phone.mp4"), 1920, 1080, 2.0, true, &["-b:v", "20M"]);
    let light = one(tool1(ToolId::Compress, &src, level(Level::Light)));
    assert_eq!(name(&light), "phone Compressed.mp4");
    assert!(size(&light) < size(&src));
    assert_eq!(info(&light).height, 1080);
    let strong = one(tool1(ToolId::Compress, &src, level(Level::Strong)));
    assert_eq!(name(&strong), "phone Compressed (2).mp4");
    assert_eq!((info(&strong).width, info(&strong).height), (1280, 720));
    assert!(size(&strong) < size(&light));
    let capped = one(tool1(ToolId::Compress, &src, squeeze(Squeeze::Level { level: Level::Light }, Some(360))));
    assert_eq!((info(&capped).width, info(&capped).height), (640, 360));
    assert!(info(&capped).has_audio);
}

#[test]
fn compressing_to_a_target_size_or_percent_lands_close_to_it() {
    let _s = slot();
    let d = scratch("compress target");
    let src = video(&d.join("talk.mov"), 1280, 720, 3.0, true, &["-b:v", "8M"]);
    let kb = 400;
    let out = one(tool1(ToolId::Compress, &src, squeeze(Squeeze::TargetKb { kb }, None)));
    assert_eq!(name(&out), "talk Compressed.mov");
    let got = size(&out) as f64 / (kb * 1024) as f64;
    assert!((0.5..=1.2).contains(&got), "landed at {got:.2} of the target");
    let pct = one(tool1(ToolId::Compress, &src, squeeze(Squeeze::Percent { percent: 25 }, None)));
    let got = size(&pct) as f64 / size(&src) as f64;
    assert!((0.1..=0.32).contains(&got), "landed at {got:.2} of the original");
}

#[test]
fn compress_refuses_sizes_that_are_not_smaller_than_the_file() {
    let _s = slot();
    let d = scratch("compress refuse");
    let src = video(&d.join("x.mp4"), 320, 240, 1.0, true, &[]);
    let refuse = |sq| bad_input(tool1(ToolId::Compress, &src, squeeze(sq, None)));
    assert_eq!(refuse(Squeeze::TargetKb { kb: u64::MAX }), "This file is already smaller than that.");
    refuse(Squeeze::Percent { percent: 0 });
    refuse(Squeeze::Percent { percent: 100 });
    refuse(Squeeze::TargetKb { kb: 1 });
    assert_eq!(names(&d), vec!["x.mp4"]);
}

#[test]
fn compressing_audio_lowers_the_bitrate_and_turns_wav_into_flac() {
    let _s = slot();
    let d = scratch("compress audio");
    let mp3 = tone(&d.join("podcast.mp3"), 5.0, &["-c:a", "libmp3lame", "-b:a", "320k"]);
    let out = one(tool1(ToolId::Compress, &mp3, level(Level::Medium)));
    assert_eq!(name(&out), "podcast Compressed.mp3");
    assert!(ffprobe(&out, "stream=bit_rate").contains("bit_rate=128000"));
    let pct = one(tool1(ToolId::Compress, &mp3, squeeze(Squeeze::Percent { percent: 25 }, None)));
    let got = size(&pct) as f64 / size(&mp3) as f64;
    assert!((0.15..=0.32).contains(&got), "{got:.2}");
    let wav = tone(&d.join("voice memo.wav"), 3.0, &["-c:a", "pcm_s16le"]);
    let flac = one(tool1(ToolId::Compress, &wav, level(Level::Strong)));
    assert_eq!(name(&flac), "voice memo Compressed.flac");
    assert_eq!(info(&flac).audio_codec, "flac");
}

#[test]
fn compressing_a_gif_makes_a_smaller_gif() {
    let _s = slot();
    let d = scratch("compress gif");
    let src = d.join("reaction.gif");
    ff(&args!["-f", "lavfi", "-i", "testsrc2=s=320x240:r=15:d=2", s(&src)]);
    let out = one(tool1(ToolId::Compress, &src, level(Level::Medium)));
    assert_eq!(name(&out), "reaction Compressed.gif");
    assert!(size(&out) < size(&src));
    assert_eq!(info(&out).width, 256);
    let small = one(tool1(ToolId::Compress, &src, squeeze(Squeeze::TargetKb { kb: 150 }, None)));
    assert!(size(&small) <= 150 * 1024 || info(&small).width <= 128, "{} bytes", size(&small));
}

#[test]
fn trimming_a_video_is_frame_accurate() {
    let _s = slot();
    let d = scratch("trim video");
    let src = video(&d.join("match.mp4"), 320, 240, 4.0, true, &[]);
    let out = one(tool1(ToolId::Trim, &src, Params::Trim(Trim { start: 1.0, end: Some(2.0), trim_silence: false })));
    assert_eq!(name(&out), "match Trimmed.mp4");
    let i = info(&out);
    assert!((i.duration - 1.0).abs() < 0.08, "{}", i.duration);
    assert!((24..=26).contains(&frames(&out)), "{} frames", frames(&out));
    let to_end = one(tool1(ToolId::Trim, &src, Params::Trim(Trim { start: 3.0, end: Some(999.0), trim_silence: false })));
    assert!((info(&to_end).duration - 1.0).abs() < 0.08);
}

#[test]
fn trimming_silence_drops_the_quiet_ends_of_a_recording() {
    let _s = slot();
    let d = scratch("trim silence");
    let src = d.join("interview.wav");
    ff(&args!["-f", "lavfi", "-i", "sine=f=300:r=44100:d=4.5", "-af", "volume=enable='lt(t,1)+gt(t,3)':volume=0", "-c:a", "pcm_s16le", s(&src)]);
    let out = one(tool1(ToolId::Trim, &src, Params::Trim(Trim { start: 0.0, end: None, trim_silence: true })));
    assert_eq!(name(&out), "interview Trimmed.wav");
    assert!((info(&out).duration - 2.0).abs() < 0.15, "{}", info(&out).duration);
    let silent = tone(&d.join("blank.wav"), 2.0, &["-af", "volume=0", "-c:a", "pcm_s16le"]);
    bad_input(tool(ToolId::Trim, &[silent], Params::Trim(Trim { start: 0.0, end: None, trim_silence: true })));
}

#[test]
fn trimming_an_mp3_copies_the_audio_and_keeps_the_tags() {
    let _s = slot();
    let d = scratch("trim mp3");
    let src = tone(&d.join("song.mp3"), 4.0, &["-c:a", "libmp3lame", "-b:a", "192k", "-metadata", "title=Lied ☃"]);
    let out = one(tool1(ToolId::Trim, &src, Params::Trim(Trim { start: 1.0, end: Some(2.5), trim_silence: false })));
    assert!((info(&out).duration - 1.5).abs() < 0.08, "{}", info(&out).duration);
    let t = ffprobe(&out, "stream=bit_rate:format_tags=title");
    assert!(t.contains("bit_rate=192000") && t.contains("title=Lied ☃"), "{t}");
}

#[test]
fn trim_rejects_a_start_past_the_end_and_an_end_before_the_start() {
    let _s = slot();
    let d = scratch("trim bad");
    let src = tone(&d.join("a.flac"), 2.0, &[]);
    let trim = |start, end| tool1(ToolId::Trim, &src, Params::Trim(Trim { start, end, trim_silence: false }));
    assert_eq!(bad_input(trim(5.0, None)), "The start is past the end of the file.");
    assert_eq!(bad_input(trim(1.5, Some(1.0))), "The end has to come after the start.");
    assert_eq!(bad_input(trim(1.0, Some(1.0))), "The end has to come after the start.");
    assert_eq!(names(&d), vec!["a.flac"]);
}

#[test]
fn cropping_rounds_to_even_pixels_and_copies_the_sound() {
    let _s = slot();
    let d = scratch("crop");
    let src = video(&d.join("cam.mp4"), 320, 240, 1.0, true, &[]);
    let rect = Rect { x: 11.0, y: 7.0, w: 101.0, h: 77.0 };
    let out = one(tool1(ToolId::Crop, &src, Params::CropVideo(CropVideo { rect })));
    assert_eq!(name(&out), "cam Cropped.mp4");
    let i = info(&out);
    assert_eq!((i.width, i.height), (102, 78));
    assert_eq!(i.audio_codec, "aac");
    bad_input(tool1(ToolId::Crop, &src, Params::CropVideo(CropVideo::default())));
}

#[test]
fn changing_speed_changes_the_length_and_names_the_factor() {
    let _s = slot();
    let d = scratch("speed");
    let src = video(&d.join("run.mp4"), 320, 240, 4.0, true, &[]);
    let fast = one(tool1(ToolId::Speed, &src, Params::Speed(Speed::default())));
    assert_eq!(name(&fast), "run Speed 2x.mp4");
    assert!((info(&fast).duration - 2.0).abs() < 0.15, "{}", info(&fast).duration);
    let slow = one(tool1(ToolId::Speed, &src, Params::Speed(Speed { factor: 0.5, keep_pitch: false })));
    assert_eq!(name(&slow), "run Speed 0.5x.mp4");
    assert!((info(&slow).duration - 8.0).abs() < 0.25, "{}", info(&slow).duration);
    let wild = one(tool1(ToolId::Speed, &src, Params::Speed(Speed { factor: 40.0, keep_pitch: true })));
    assert_eq!(name(&wild), "run Speed 4x.mp4");
    assert!((info(&wild).duration - 1.0).abs() < 0.15);
    assert!((info(&wild).fps - 25.0).abs() < 0.5, "frame rate kept");
}

#[test]
fn muting_drops_the_sound_and_copies_the_picture() {
    let _s = slot();
    let d = scratch("mute");
    let src = video(&d.join("loud.mp4"), 320, 240, 1.0, true, &[]);
    let out = one(tool1(ToolId::Mute, &src, Params::Mute));
    assert_eq!(name(&out), "loud Muted.mp4");
    assert!(!info(&out).has_audio && info(&out).has_video);
    let silent = video(&d.join("quiet.mp4"), 320, 240, 1.0, false, &[]);
    assert_eq!(bad_input(tool(ToolId::Mute, &[silent], Params::Mute)), "This video has no sound to remove.");
}

#[test]
fn a_one_shot_snapshot_is_one_png_from_the_middle() {
    let _s = slot();
    let d = scratch("snapshot");
    let src = video(&d.join("drone.mp4"), 320, 240, 2.0, false, &[]);
    let out = one(tool1(ToolId::Snapshot, &src, Params::Snapshot(Snapshot::default())));
    assert_eq!(name(&out), "drone Snapshot.png");
    assert_eq!(&fs::read(&out).unwrap()[1..4], b"PNG");
    assert_eq!((info(&out).width, info(&out).height), (320, 240));
}

#[test]
fn several_snapshot_times_make_a_numbered_folder_without_repeats() {
    let _s = slot();
    let d = scratch("snapshots");
    let flat = video(&d.join("flat.mp4"), 320, 240, 2.0, false, &[]);
    let src = d.join("IMG_1.mp4");
    ff(&args!["-display_rotation", "90", "-i", s(&flat), "-c", "copy", s(&src)]);
    let p = Params::Snapshot(Snapshot { times: vec![0.5, 0.5, 1.5, 99.0, f64::NAN], every: 0.0 });
    let out = one(tool1(ToolId::Snapshot, &src, p));
    assert_eq!(name(&out), "IMG_1 Snapshots");
    assert_eq!(names(&out), vec!["IMG_1 01.png", "IMG_1 02.png", "IMG_1 03.png"]);
    let first = out.join("IMG_1 01.png");
    assert_eq!((info(&first).width, info(&first).height), (240, 320), "upright");
    let every = one(tool1(ToolId::Snapshot, &src, Params::Snapshot(Snapshot { times: vec![], every: 0.5 })));
    assert_eq!(name(&every), "IMG_1 Snapshots (2)");
    assert_eq!(names(&every).len(), 4);
}

#[test]
fn splitting_at_points_makes_numbered_clips_in_a_folder() {
    let _s = slot();
    let d = scratch("split video");
    let src = video(&d.join("lecture [1].mp4"), 320, 240, 4.0, true, &[]);
    let out = one(tool1(ToolId::Split, &src, Params::Split(Split::At { points: vec![2.5, 1.0, 1.0, 9.0] })));
    assert_eq!(name(&out), "lecture [1] Clips");
    let clips = names(&out);
    assert_eq!(clips, vec!["lecture [1] 01.mp4", "lecture [1] 02.mp4", "lecture [1] 03.mp4"]);
    let lens: Vec<f64> = clips.iter().map(|c| info(&out.join(c)).duration).collect();
    for (got, want) in lens.iter().zip([1.0, 1.5, 1.5]) {
        assert!((got - want).abs() < 0.1, "{lens:?}");
    }
    bad_input(tool1(ToolId::Split, &src, Params::Split(Split::EachPage)));
    assert_eq!(names(&d).len(), 2, "a refused split leaves no folder");
}

#[test]
fn splitting_audio_into_equal_parts() {
    let _s = slot();
    let d = scratch("split audio");
    let src = tone(&d.join("album side A.flac"), 6.0, &[]);
    let out = one(tool1(ToolId::Split, &src, Params::Split(Split::Equal { parts: 3 })));
    let clips = names(&out);
    assert_eq!(clips.len(), 3);
    for c in &clips {
        assert!(c.ends_with(".flac"));
        assert!((info(&out.join(c)).duration - 2.0).abs() < 0.05);
    }
}

#[test]
fn joining_videos_of_different_sizes_uses_the_first_size_and_fills_missing_sound() {
    let _s = slot();
    let d = scratch("join video");
    let a = video(&d.join("a.mp4"), 320, 240, 1.0, true, &[]);
    let b = video(&d.join("b.mkv"), 640, 360, 1.0, false, &[]);
    let c = video(&d.join("c.mov"), 240, 320, 1.0, true, &[]);
    let out = one(tool(ToolId::Join, &[a.clone(), b.clone(), c.clone()], Params::Join(Join::default())));
    assert_eq!(name(&out), "a Joined.mp4");
    let i = info(&out);
    assert_eq!((i.width, i.height), (320, 240));
    assert!(i.has_audio && (i.duration - 3.0).abs() < 0.2, "{}", i.duration);
    let order = Params::Join(Join { order: vec![c.clone(), a.clone()] });
    let flipped = one(tool(ToolId::Join, &[a.clone(), c.clone()], order));
    assert_eq!(name(&flipped), "c Joined.mp4");
    assert_eq!((info(&flipped).width, info(&flipped).height), (240, 320));
    assert_eq!(bad_input(tool1(ToolId::Join, &a, Params::Join(Join::default()))), "Pick at least two files to join.");
}

#[test]
fn joining_audio_keeps_the_first_files_format() {
    let _s = slot();
    let d = scratch("join audio");
    let a = tone(&d.join("part 1.mp3"), 1.0, &["-c:a", "libmp3lame"]);
    let b = d.join("part 2.wav");
    ff(&args!["-f", "lavfi", "-i", "sine=f=600:r=22050:d=1.5", "-c:a", "pcm_s16le", s(&b)]);
    let c = d.join("part 3.flac");
    ff(&args!["-f", "lavfi", "-i", "sine=f=800:r=96000:d=0.5", "-af", "pan=stereo|c0=c0|c1=c0", s(&c)]);
    let out = one(tool(ToolId::Join, &[a, b, c], Params::Join(Join::default())));
    assert_eq!(name(&out), "part 1 Joined.mp3");
    assert!((info(&out).duration - 3.0).abs() < 0.15, "{}", info(&out).duration);
    let broken = d.join("broken.wav");
    fs::write(&broken, b"RIFF....WAVEfmt nope").unwrap();
    let msg = bad_input(tool(ToolId::Join, &[d.join("part 1.mp3"), broken], Params::Join(Join::default())));
    assert!(msg.starts_with("broken.wav: "), "{msg}");
}

#[test]
fn redacting_covers_only_the_marked_area_for_the_marked_time() {
    let _s = slot();
    let d = scratch("redact");
    let src = video(&d.join("street.mp4"), 320, 240, 2.0, true, &["-b:v", "2M"]);
    let area = TimedArea { rect: Rect { x: 0.0, y: 0.0, w: 100.0, h: 100.0 }, start: 0.0, end: Some(1.0) };
    let solid = RedactVideo { areas: vec![area], cover: Cover::Solid, color: Color { r: 255, g: 0, b: 255, a: 255 } };
    let out = one(tool1(ToolId::Redact, &src, Params::RedactVideo(solid)));
    assert_eq!(name(&out), "street Redacted.mp4");
    let [r, g, b] = pixel(&out, 0.5, 50, 50);
    assert!(r > 200 && g < 60 && b > 200, "covered: {r},{g},{b}");
    assert_ne!(pixel(&out, 1.5, 50, 50), [255, 0, 255]);
    let near = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(x, y)| (*x as i32 - y as i32).abs() < 40);
    assert!(near(pixel(&out, 0.5, 200, 200), pixel(&src, 0.5, 200, 200)), "outside untouched");
    assert_eq!(info(&out).audio_codec, "aac");
    for cover in [Cover::Blur, Cover::Pixelate] {
        let r = RedactVideo { areas: vec![area, TimedArea { end: None, ..area }], cover, color: Color::default() };
        let out = one(tool1(ToolId::Redact, &src, Params::RedactVideo(r)));
        assert_eq!((info(&out).width, info(&out).height), (320, 240));
    }
    bad_input(tool1(ToolId::Redact, &src, Params::RedactVideo(RedactVideo::default())));
}

#[test]
fn stripping_metadata_removes_tags_location_and_chapters_without_reencoding() {
    let _s = slot();
    let d = scratch("strip");
    let meta = d.join("ch.txt");
    fs::write(&meta, ";FFMETADATA1\ntitle=Holiday\n[CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=500\ntitle=One\n").unwrap();
    let src = d.join("holiday.mp4");
    ff(&args![
        "-f", "lavfi", "-i", "testsrc2=s=320x240:r=25:d=1", "-f", "lavfi", "-i", "sine=d=1", "-i", s(&meta), "-map", "0", "-map", "1",
        "-map_metadata", "2", "-map_chapters", "2", "-c:v", h264(), "-pix_fmt", "yuv420p", "-c:a", "aac",
        "-metadata", "location=+48.8584+002.2945/", "-metadata", "comment=secret", s(&src)
    ]);
    assert!(media::read_metadata(&src).unwrap().contains_key("location"));
    let out = one(tool1(ToolId::Metadata, &src, Params::Metadata(Metadata { strip_all: true, ..Default::default() })));
    assert_eq!(name(&out), "holiday No Metadata.mp4");
    let m = media::read_metadata(&out).unwrap();
    assert!(!m.keys().any(|k| k.contains("location") || k == "title" || k == "comment"), "{m:?}");
    assert_eq!(ffprobe(&out, "chapter=start").lines().count(), 0);
    assert_eq!(info(&out).video_codec, "h264");
}

#[test]
fn editing_metadata_sets_and_removes_tags_including_unicode() {
    let _s = slot();
    let d = scratch("edit tags");
    let src = tone(&d.join("track.mp3"), 1.0, &["-c:a", "libmp3lame", "-metadata", "title=Old", "-metadata", "artist=Ana", "-metadata", "comment=bye"]);
    let mut set = std::collections::BTreeMap::new();
    set.insert("title".to_string(), "Новое ☃ 🎵".to_string());
    set.insert("comment".to_string(), String::new());
    let out = one(tool1(ToolId::Metadata, &src, Params::Metadata(Metadata { set, ..Default::default() })));
    assert_eq!(name(&out), "track Edited.mp3");
    let m = media::read_metadata(&out).unwrap();
    assert_eq!(m.get("title").map(String::as_str), Some("Новое ☃ 🎵"));
    assert_eq!(m.get("artist").map(String::as_str), Some("Ana"));
    assert!(!m.contains_key("comment"));
}

#[test]
fn stripping_only_the_location_keeps_every_other_tag() {
    let _s = slot();
    let d = scratch("strip location");
    let src = video(&d.join("trip.mov"), 320, 240, 1.0, true, &["-metadata", "location=+35.6586+139.7454/", "-metadata", "title=Tokyo"]);
    let out = one(tool1(ToolId::Metadata, &src, Params::Metadata(Metadata { strip_location: true, ..Default::default() })));
    assert_eq!(name(&out), "trip Edited.mov");
    let m = media::read_metadata(&out).unwrap();
    assert!(!m.keys().any(|k| k.contains("location")), "{m:?}");
    assert_eq!(m.get("title").map(String::as_str), Some("Tokyo"));
}

#[test]
fn a_one_shot_metadata_run_on_a_gif_strips_it() {
    let _s = slot();
    let d = scratch("gif meta");
    let src = d.join("meme.gif");
    ff(&args!["-f", "lavfi", "-i", "testsrc2=s=120x90:r=10:d=1", s(&src)]);
    let out = one(tool1(ToolId::Metadata, &src, Params::Metadata(Metadata::default())));
    assert_eq!(name(&out), "meme No Metadata.gif");
    assert_eq!(frames(&out), 10);
}

/// Integrated loudness as ffmpeg's loudnorm measures it.
fn lufs(p: &Path) -> f64 {
    let o = Command::new(shiftdrop::deps::ffmpeg().unwrap())
        .args(["-hide_banner", "-nostdin", "-i"])
        .arg(p)
        .args(["-af", "loudnorm=print_format=json", "-f", "null", "-"])
        .creation_flags(NO_WINDOW)
        .output()
        .unwrap();
    let e = String::from_utf8_lossy(&o.stderr);
    let j = &e[e.rfind('{').unwrap()..=e.rfind('}').unwrap()];
    serde_json::from_str::<serde_json::Value>(j).unwrap()["input_i"].as_str().unwrap().parse().unwrap()
}

#[test]
fn normalizing_brings_loudness_close_to_the_target() {
    let _s = slot();
    let d = scratch("normalize");
    let src = tone(&d.join("quiet take.m4a"), 5.0, &["-af", "volume=0.05", "-c:a", "aac"]);
    let out = one(tool1(ToolId::Normalize, &src, Params::Normalize(Normalize::default())));
    assert_eq!(name(&out), "quiet take Normalized.m4a");
    let got = lufs(&out);
    assert!((got + 14.0).abs() < 1.5, "{got} LUFS");
    assert_eq!(info(&out).audio_codec, "aac");
    let silent = tone(&d.join("silence.wav"), 2.0, &["-af", "volume=0", "-c:a", "pcm_s16le"]);
    let msg = bad_input(tool(ToolId::Normalize, &[silent], Params::Normalize(Normalize::default())));
    assert_eq!(msg, "This file is silent, so there's nothing to normalize.");
}

#[test]
fn channels_can_downmix_swap_and_rebalance() {
    let _s = slot();
    let d = scratch("channels");
    let src = d.join("left only.wav");
    ff(&args!["-f", "lavfi", "-i", "sine=f=440:r=44100:d=1", "-af", "pan=stereo|c0=c0|c1=0*c0", "-c:a", "pcm_s16le", s(&src)]);
    assert!(rms(&samples(&src, 0)) > 1000.0 && rms(&samples(&src, 1)) < 10.0);
    let swapped = one(tool1(ToolId::Channels, &src, Params::Channels(Channels { swap: true, ..Default::default() })));
    assert_eq!(name(&swapped), "left only Stereo.wav");
    assert!(rms(&samples(&swapped, 0)) < 10.0 && rms(&samples(&swapped, 1)) > 1000.0);
    let mono = one(tool1(ToolId::Channels, &src, Params::Channels(Channels { mono: true, ..Default::default() })));
    assert_eq!(name(&mono), "left only Mono.wav");
    assert_eq!(info(&mono).audio_channels, 1);
    let quieter = one(tool1(ToolId::Channels, &src, Params::Channels(Channels { left_db: -6.0, ..Default::default() })));
    let ratio = rms(&samples(&quieter, 0)) / rms(&samples(&src, 0));
    assert!((ratio - 0.5).abs() < 0.03, "{ratio}");
    let surround = d.join("5.1.flac");
    ff(&args!["-f", "lavfi", "-i", "sine=d=1", "-af", "pan=5.1|c0=c0|c1=c0|c2=c0|c3=c0|c4=c0|c5=c0", s(&surround)]);
    let down = one(tool(ToolId::Channels, &[surround], Params::Channels(Channels::default())));
    assert_eq!(info(&down).audio_channels, 2);
}

#[test]
fn visualizing_audio_makes_a_1080p_video_and_a_still_waveform() {
    let _s = slot();
    let d = scratch("visualize");
    let src = tone(&d.join("beat.mp3"), 1.5, &["-c:a", "libmp3lame"]);
    let out = one(tool1(ToolId::Visualize, &src, Params::Visualize(Visualize::default())));
    assert_eq!(name(&out), "beat Visualizer.mp4");
    let i = info(&out);
    assert_eq!((i.width, i.height, i.video_codec.as_str(), i.audio_codec.as_str()), (1920, 1080, "h264", "aac"));
    assert!((i.duration - 1.5).abs() < 0.2, "{}", i.duration);
    let still = Visualize { still: true, aspect: Aspect::Portrait, ..Default::default() };
    let png = one(tool1(ToolId::Visualize, &src, Params::Visualize(still)));
    assert_eq!(name(&png), "beat Waveform.png");
    assert_eq!((info(&png).width, info(&png).height), (1080, 1920));
    assert!(pixel(&png, 0.0, 540, 960).iter().any(|c| *c > 128), "a visible wave on the default black");
    let jpg = d.join("art.jpg");
    ff(&args!["-f", "lavfi", "-i", "testsrc2=s=500x500", "-frames:v", "1", s(&jpg)]);
    let covered = d.join("with art.mp3");
    ff(&args!["-i", s(&src), "-i", s(&jpg), "-map", "0", "-map", "1", "-c", "copy", "-disposition:v", "attached_pic", s(&covered)]);
    let sq = Visualize { aspect: Aspect::Square, ..Default::default() };
    let art = one(tool1(ToolId::Visualize, &covered, Params::Visualize(sq)));
    assert_eq!((info(&art).width, info(&art).height), (1080, 1080), "the cover art fills the frame");
    assert!((info(&art).duration - 1.5).abs() < 0.2, "{}", info(&art).duration);
    let backdrop = Visualize { still: true, image: Some(d.join("art.jpg")), ..Default::default() };
    let png = one(tool1(ToolId::Visualize, &src, Params::Visualize(backdrop)));
    assert_eq!((info(&png).width, info(&png).height), (1920, 1080));
    let missing = Visualize { image: Some(d.join("nope.jpg")), ..Default::default() };
    bad_input(tool1(ToolId::Visualize, &src, Params::Visualize(missing)));
}

/// Sign changes per second, a rough pitch.
fn crossings(s: &[i16]) -> f64 {
    s.windows(2).filter(|w| (w[0] < 0) != (w[1] < 0)).count() as f64 / (s.len() as f64 / 8000.0)
}

#[test]
fn bleeping_replaces_the_marked_ranges_with_a_tone_or_silence() {
    let _s = slot();
    let d = scratch("bleep");
    let src = d.join("rant.wav");
    ff(&args!["-f", "lavfi", "-i", "sine=f=200:r=44100:d=4", "-c:a", "pcm_s16le", s(&src)]);
    let ranges = vec![(1.0, 2.0), (1.5, 1.8), (2.0, 1.0)];
    let silenced = one(tool1(ToolId::Bleep, &src, Params::Bleep(Bleep { ranges: ranges.clone(), silence: true })));
    let pcm = samples(&silenced, 0);
    assert!(rms(&pcm[8800..15200]) < 10.0, "muted inside");
    assert!(rms(&pcm[0..7200]) > 1000.0 && rms(&pcm[16800..]) > 1000.0, "untouched outside");
    let beeped = one(tool1(ToolId::Bleep, &src, Params::Bleep(Bleep { ranges, silence: false })));
    assert_eq!(name(&beeped), "rant Bleeped (2).wav");
    let pcm = samples(&beeped, 0);
    let inside = crossings(&pcm[8800..15200]);
    assert!((1700.0..2300.0).contains(&inside), "1 kHz inside: {inside}");
    let outside = crossings(&pcm[0..7200]);
    assert!((300.0..500.0).contains(&outside), "200 Hz outside: {outside}");
    bad_input(tool1(ToolId::Bleep, &src, Params::Bleep(Bleep::default())));
}

#[test]
fn gifs_only_get_compress_and_metadata() {
    let _s = slot();
    let d = scratch("gif tools");
    let src = d.join("a.gif");
    ff(&args!["-f", "lavfi", "-i", "testsrc2=s=64x48:r=10:d=0.5", s(&src)]);
    assert!(matches!(tool1(ToolId::Trim, &src, Params::Trim(Trim::default())), Err(OpError::Unsupported(_))));
    assert!(matches!(tool(ToolId::Visualize, &[src], Params::Visualize(Visualize::default())), Err(OpError::Unsupported(_))));
}

// ---------------------------------------------------------------- editor helpers

#[test]
fn probe_reports_what_the_editor_needs() {
    let _s = slot();
    let d = scratch("probe");
    let src = video(&d.join("x.mkv"), 320, 240, 2.0, true, &[]);
    let i = info(&src);
    assert!((i.duration - 2.0).abs() < 0.1);
    assert_eq!((i.width, i.height, i.has_video, i.has_audio, i.audio_channels), (320, 240, true, true, 1));
    assert!((i.fps - 25.0).abs() < 0.01);
    assert_eq!((i.video_codec.as_str(), i.audio_codec.as_str()), ("h264", "aac"));
    assert_eq!(i.size_bytes, size(&src));
}

#[test]
fn browser_friendly_files_play_as_they_are_and_others_get_a_cached_proxy() {
    let _s = slot();
    let d = scratch("playable");
    let mp4 = video(&d.join("ok.mp4"), 320, 240, 1.0, true, &[]);
    assert_eq!(media::playable(&mp4).unwrap(), mp4);
    let wav = tone(&d.join("ok.wav"), 1.0, &["-c:a", "pcm_s16le"]);
    assert_eq!(media::playable(&wav).unwrap(), wav);
    let avi = video(&d.join("old.avi"), 1280, 720, 1.0, true, &["-c:v", "mpeg4", "-c:a", "libmp3lame"]);
    let proxy = media::playable(&avi).unwrap();
    assert_ne!(proxy, avi);
    assert!(proxy.starts_with(std::env::temp_dir().join("ShiftDrop").join("previews")));
    let i = info(&proxy);
    assert_eq!((i.video_codec.as_str(), i.audio_codec.as_str(), i.height), ("h264", "aac", 720));
    let t = std::time::Instant::now();
    assert_eq!(media::playable(&avi).unwrap(), proxy, "cached");
    assert!(t.elapsed().as_secs_f64() < 1.0);
    let wma = tone(&d.join("old.wma"), 1.0, &["-c:a", "wmav2"]);
    let p = media::playable(&wma).unwrap();
    assert_eq!(p.extension().unwrap(), "m4a");
    assert!(!info(&p).has_video);
    assert_eq!(names(&d), vec!["ok.mp4", "ok.wav", "old.avi", "old.wma"], "nothing written beside the originals");
}

#[test]
fn an_hour_long_recording_gives_a_waveform_quickly() {
    let _s = slot();
    let d = scratch("hour");
    let src = d.join("meeting.flac");
    ff(&args!["-f", "lavfi", "-i", "sine=f=220:r=8000:d=3600", "-af", "volume=enable='between(t,1800,1810)':volume=0", "-c:a", "flac", s(&src)]);
    let t = std::time::Instant::now();
    let w = media::waveform(&src, 3600).unwrap();
    assert!(t.elapsed().as_secs_f64() < 20.0, "took {:?}", t.elapsed());
    assert_eq!(w.len(), 3600);
    assert!(w.iter().all(|v| (0.0..=1.0).contains(v)));
    assert!((0.1..0.15).contains(&w[100]), "{}", w[100]);
    assert!(w[1805] < 0.01, "the silent stretch shows: {}", w[1805]);
}

#[test]
fn waveform_handles_zero_and_more_buckets_than_samples() {
    let _s = slot();
    let d = scratch("buckets");
    let src = tone(&d.join("blip.wav"), 0.2, &["-c:a", "pcm_s16le"]);
    assert!(media::waveform(&src, 0).unwrap().is_empty());
    let w = media::waveform(&src, 50_000).unwrap();
    assert_eq!(w.len(), 50_000);
    assert!(w.iter().all(|v| *v > 0.05));
    let video_only = video(&d.join("mute.mp4"), 64, 48, 0.5, false, &[]);
    assert!(matches!(media::waveform(&video_only, 10), Err(OpError::BadInput(_))));
}

#[test]
fn frame_gives_a_scaled_png_and_copes_with_odd_times() {
    let _s = slot();
    let d = scratch("frame");
    let src = video(&d.join("x.mp4"), 320, 240, 2.0, false, &[]);
    let f = media::frame(&src, 0.5, 160).unwrap();
    assert_eq!((info(&f).width, info(&f).height), (160, 120));
    for t in [999.0, -5.0, f64::NAN, 1.999] {
        let f = media::frame(&src, t, 0).unwrap();
        assert_eq!((info(&f).width, info(&f).height), (320, 240), "t={t}");
    }
    assert_eq!(names(&d), vec!["x.mp4"]);
}

#[test]
fn read_metadata_lists_container_and_stream_tags() {
    let _s = slot();
    let d = scratch("readmeta");
    let src = video(&d.join("x.mkv"), 64, 48, 0.5, true, &["-metadata", "title=Été", "-metadata:s:a:0", "language=fra"]);
    let m = media::read_metadata(&src).unwrap();
    assert_eq!(m.get("title").map(String::as_str), Some("Été"));
    assert_eq!(m.get("1:language").map(String::as_str), Some("fra"));
}
