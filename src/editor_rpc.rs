//! Back-end helpers the editor pages call (`sd.call(name, ...args)` in ui/bridge.js). Runs on a
//! worker thread; returns JSON or a user-facing error sentence.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::ops::{Ctx, OpError, Tracker};
use crate::{image, media, pdf};

fn arg_path(args: &[Value], i: usize) -> Result<PathBuf, String> {
    args.get(i).and_then(|v| v.as_str()).map(PathBuf::from).ok_or_else(|| "Missing file".to_string())
}

fn arg_u32(args: &[Value], i: usize, default: u32) -> u32 {
    args.get(i).and_then(|v| v.as_u64()).map(|v| v as u32).unwrap_or(default)
}

fn arg_f64(args: &[Value], i: usize) -> f64 {
    args.get(i).and_then(|v| v.as_f64()).unwrap_or(0.0)
}

fn ok<T: serde::Serialize>(r: Result<T, OpError>) -> Result<Value, String> {
    r.map(|v| json!(v)).map_err(|e| e.to_string())
}

/// Runs a tool on a scratch copy of `input` and reports the result's size, for the compress
/// windows' "about 1.2 MB" estimate.
fn estimate(params: Value, input: &Path) -> Result<Value, String> {
    let p: crate::tools::Params = serde_json::from_value(params).map_err(|e| e.to_string())?;
    let dir = std::env::temp_dir().join("ShiftDrop").join(format!("estimate-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let copy = dir.join(input.file_name().unwrap_or_default());
    std::fs::copy(input, &copy).map_err(|e| e.to_string())?;
    let prefs = crate::settings::Settings::load().prefs;
    let t = Tracker::default();
    let ctx = Ctx { progress: &t, prefs: &prefs };
    let r = crate::run::tool(crate::catalog::ToolId::Compress, &[copy], &p, &ctx);
    let size = r.as_ref().ok().and_then(|o| o.first()).and_then(|f| std::fs::metadata(f).ok()).map(|m| m.len());
    let _ = std::fs::remove_dir_all(&dir);
    match (r, size) {
        (Ok(_), Some(s)) => Ok(json!(s)),
        (Err(e), _) => Err(e.to_string()),
        _ => Err("Couldn't estimate the size".into()),
    }
}

pub fn call(name: &str, args: &[Value]) -> Result<Value, String> {
    match name {
        "image_preview" => ok(image::preview(&arg_path(args, 0)?, arg_u32(args, 1, 1600))),
        "image_dimensions" => ok(image::dimensions(&arg_path(args, 0)?)),
        "image_metadata" => ok(image::read_metadata(&arg_path(args, 0)?)),
        "detect_faces" => ok(image::detect_faces(&arg_path(args, 0)?)),
        "detect_text" => ok(image::detect_text(&arg_path(args, 0)?)),
        "media_probe" => ok(media::probe(&arg_path(args, 0)?)),
        "media_playable" => ok(media::playable(&arg_path(args, 0)?)),
        "media_waveform" => ok(media::waveform(&arg_path(args, 0)?, arg_u32(args, 1, 800) as usize)),
        "media_frame" => ok(media::frame(&arg_path(args, 0)?, arg_f64(args, 1), arg_u32(args, 2, 640))),
        "media_metadata" => ok(media::read_metadata(&arg_path(args, 0)?)),
        "pdf_page_count" => ok(pdf::page_count(&arg_path(args, 0)?)),
        "pdf_page_size" => ok(pdf::page_size(&arg_path(args, 0)?, arg_u32(args, 1, 0))),
        "pdf_render_page" => ok(pdf::render_page(&arg_path(args, 0)?, arg_u32(args, 1, 0), arg_u32(args, 2, 400))),
        "pdf_find_text" => ok(pdf::find_text(&arg_path(args, 0)?, args.get(1).and_then(|v| v.as_str()).unwrap_or(""))),
        "pdf_metadata" => ok(pdf::read_metadata(&arg_path(args, 0)?)),
        "file_info" => {
            let p = arg_path(args, 0)?;
            let size = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
            Ok(json!({ "path": p, "name": p.file_name().map(|n| n.to_string_lossy().into_owned()), "size": size }))
        }
        "estimate" => estimate(args.first().cloned().unwrap_or(Value::Null), &arg_path(args, 1)?),
        _ => Err(format!("Unknown helper {name}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_compress_window_gets_a_size_estimate_for_a_transparent_png() {
        let d = std::env::temp_dir().join(format!("shiftdrop-rpc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let png = d.join("cut out ü.png");
        let (w, h) = (640u32, 400u32);
        let mut px = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                let a = if (x / 40 + y / 40) % 2 == 0 { 255 } else { 0 };
                px.extend_from_slice(&[(x % 256) as u8, (y % 256) as u8, ((x * y) % 256) as u8, a]);
            }
        }
        let mut buf = vec![];
        ::image::ImageEncoder::write_image(::image::codecs::png::PngEncoder::new(&mut buf), &px, w, h, ::image::ExtendedColorType::Rgba8).unwrap();
        std::fs::write(&png, &buf).unwrap();
        let params = serde_json::json!({ "tool": "compress", "squeeze": { "mode": "level", "level": "Medium" }, "max_side": null, "format": null });
        let r = call("estimate", &[params, json!(png)]);
        assert!(r.is_ok(), "{r:?}");
        assert!(r.unwrap().as_u64().unwrap() > 0);
    }

}
