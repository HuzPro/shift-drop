//! Background removal: BiRefNet through the bundled ONNX Runtime, on the GPU with DirectML and on
//! the CPU when that isn't available. The session is built on first use and kept.

use std::sync::{Mutex, OnceLock};

use ort::environment::Environment;
use ort::ep;
use ort::session::Session;
use ort::session::builder::GraphOptimizationLevel;
use ort::value::Tensor;
use windows::Win32::Graphics::Imaging::GUID_WICPixelFormat8bppGray;

use super::px::Img;
use super::wic;
use crate::deps;
use crate::ops::{Ctx, OpError, OpResult};

const SIDE: usize = 1024;
const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
const STD: [f32; 3] = [0.229, 0.224, 0.225];

struct Model {
    session: Session,
    gpu: bool,
}

// ponytail: one global session, so cut-outs run one at a time; that's the machine rule anyway
static MODEL: Mutex<Option<Model>> = Mutex::new(None);

fn failed(e: impl std::fmt::Display) -> OpError {
    OpError::Failed(format!("Background removal failed: {e}"))
}

fn env() -> OpResult<&'static Environment> {
    static ENV: OnceLock<Result<Environment, String>> = OnceLock::new();
    ENV.get_or_init(|| {
        let dll = deps::onnxruntime().ok_or("onnxruntime.dll is missing")?;
        // load the DirectML we ship first; otherwise Windows' older System32 copy would be used
        if let Some(dml) = dll.parent().map(|d| d.join("DirectML.dll")).filter(|p| p.is_file()) {
            let _ = ort::util::preload_dylib(dml);
        }
        ort::init_from(&dll).map_err(|e| e.to_string())?.with_name("ShiftDrop").with_telemetry(false).build().map_err(|e| e.to_string())
    })
    .as_ref()
    .map_err(|e| OpError::Unsupported(format!("Background removal couldn't start: {e}.")))
}

fn session(gpu: bool) -> OpResult<Session> {
    let model = deps::cutout_model().ok_or_else(|| OpError::Unsupported("The background-removal model is missing. Reinstall ShiftDrop.".into()))?;
    let mut b = Session::builder(env()?)
        .map_err(failed)?
        .with_optimization_level(GraphOptimizationLevel::Level1)
        .map_err(failed)?
        .with_prepacking(false)
        .map_err(failed)?
        .with_parallel_execution(false)
        .map_err(failed)?;
    if gpu {
        b = b
            .with_execution_providers([ep::DirectML::default().build().error_on_failure()])
            .map_err(failed)?
            .with_memory_pattern(false)
            .map_err(failed)?;
    } else {
        let threads = std::thread::available_parallelism().map(|n| n.get().clamp(1, 4)).unwrap_or(4);
        b = b.with_intra_threads(threads).map_err(failed)?.with_inter_threads(1).map_err(failed)?;
    }
    b.commit_from_file(model).map_err(failed)
}

fn run(s: &mut Session, input: &[f32]) -> OpResult<Vec<u8>> {
    let t = Tensor::from_array(([1usize, 3, SIDE, SIDE], input.to_vec().into_boxed_slice())).map_err(failed)?;
    let name = s.inputs()[0].name().to_string();
    let out = s.run(ort::inputs![name => t]).map_err(failed)?;
    // the full-resolution mask is the output with SIDE x SIDE values
    for i in 0..out.len() {
        let Ok((_, mask)) = out[i].try_extract_tensor::<f32>() else { continue };
        if mask.len() != SIDE * SIDE {
            continue;
        }
        let (lo, hi) = mask.iter().fold((f32::MAX, f32::MIN), |(lo, hi), &v| (lo.min(v), hi.max(v)));
        let logits = lo < 0.0 || hi > 1.0;
        return Ok(mask
            .iter()
            .map(|&v| {
                let p = if logits { 1.0 / (1.0 + (-v).exp()) } else { v };
                (p.clamp(0.0, 1.0) * 255.0).round() as u8
            })
            .collect());
    }
    Err(failed("the model gave no mask"))
}

/// Mask for a 1024x1024 normalised RGB input; DirectML first, falling back to the CPU.
fn infer(input: &[f32]) -> OpResult<Vec<u8>> {
    let mut guard = MODEL.lock().unwrap_or_else(|p| p.into_inner());
    if guard.is_none() {
        *guard = Some(match session(true) {
            Ok(session) => Model { session, gpu: true },
            Err(_) => Model { session: session(false)?, gpu: false },
        });
    }
    let m = guard.as_mut().expect("model was just loaded");
    match run(&mut m.session, input) {
        Err(_) if m.gpu => {
            // Drop the GPU session before allocating the CPU one so both don't sit in memory at once.
            *guard = None;
            *guard = Some(Model { session: session(false)?, gpu: false });
            run(&mut guard.as_mut().expect("model was just loaded").session, input)
        }
        r => r,
    }
}

/// Releases the cached ONNX session once a cut-out job finishes so the tray app doesn't hold
/// gigabytes of GPU/RAM commit while idle.
pub fn release() {
    *MODEL.lock().unwrap_or_else(|p| p.into_inner()) = None;
}

/// Sets each pixel's alpha to the model's foreground confidence (existing transparency is kept).
pub fn cut_out(img: &mut Img, ctx: &Ctx) -> OpResult<()> {
    let bgr = img.bgr_on([255; 3])?;
    let small = wic::scale(&wic::Raw::bgr(img.w, img.h, &bgr), 3, SIDE as u32, SIDE as u32)?;
    let plane = SIDE * SIDE;
    let mut input = vec![0f32; 3 * plane];
    for (i, p) in small.chunks_exact(3).enumerate() {
        for c in 0..3 {
            // BGR in, RGB planes out
            input[c * plane + i] = (p[2 - c] as f32 / 255.0 - MEAN[c]) / STD[c];
        }
    }
    ctx.check()?;
    ctx.progress.set(0.5);
    let mask = infer(&input)?;
    ctx.check()?;
    ctx.progress.set(0.8);
    let raw = wic::Raw { fmt: GUID_WICPixelFormat8bppGray, w: SIDE as u32, h: SIDE as u32, stride: SIDE as u32, data: &mask };
    let full = wic::scale(&raw, 1, img.w, img.h)?;
    for (p, m) in img.px.chunks_exact_mut(4).zip(full) {
        p[3] = ((p[3] as u32 * m as u32 + 127) / 255) as u8;
    }
    Ok(())
}
