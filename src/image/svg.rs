//! SVG rasterised with resvg.

use std::sync::{Arc, OnceLock};

use resvg::{tiny_skia, usvg};

use super::px::Img;
use crate::ops::{OpError, OpResult};

/// Shortest the longer side of a rendered SVG may be.
const MIN_LONG_SIDE: f32 = 1024.0;
const MAX_SIDE: f32 = 16384.0;

fn fonts() -> Arc<usvg::fontdb::Database> {
    static DB: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
    DB.get_or_init(|| {
        let mut db = usvg::fontdb::Database::new();
        db.load_system_fonts();
        Arc::new(db)
    })
    .clone()
}

fn bad() -> OpError {
    OpError::BadInput("This file looks damaged or isn't really an SVG.".into())
}

fn tree(bytes: &[u8]) -> OpResult<usvg::Tree> {
    let opt = usvg::Options { fontdb: fonts(), ..Default::default() };
    usvg::Tree::from_data(bytes, &opt).map_err(|_| bad())
}

/// Intrinsic size scaled up so the longer side is at least 1024 px (or exactly `fit` when given).
fn scale_for(size: usvg::Size, fit: Option<u32>) -> f32 {
    let long = size.width().max(size.height());
    let k = match fit {
        Some(m) => m as f32 / long,
        None => (MIN_LONG_SIDE / long).max(1.0),
    };
    k.min(MAX_SIDE / long)
}

fn dims(size: usvg::Size, k: f32) -> (u32, u32) {
    (((size.width() * k).round() as u32).max(1), ((size.height() * k).round() as u32).max(1))
}

pub fn size(bytes: &[u8]) -> OpResult<(u32, u32)> {
    let t = tree(bytes)?;
    Ok(dims(t.size(), scale_for(t.size(), None)))
}

pub fn render(bytes: &[u8], fit: Option<u32>) -> OpResult<Img> {
    let t = tree(bytes)?;
    let k = scale_for(t.size(), fit);
    let (w, h) = dims(t.size(), k);
    let mut pm = tiny_skia::Pixmap::new(w, h).ok_or_else(bad)?;
    resvg::render(&t, tiny_skia::Transform::from_scale(k, k), &mut pm.as_mut());
    let mut img = Img { w, h, px: pm.take() };
    for p in img.px.chunks_exact_mut(4) {
        p.swap(0, 2);
    }
    img.unpremultiply();
    Ok(img)
}
