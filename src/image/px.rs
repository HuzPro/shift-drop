//! 8-bit BGRA images (straight alpha) and the plain pixel work that needs no OS API.

use crate::ops::{OpError, OpResult};

pub struct Img {
    pub w: u32,
    pub h: u32,
    pub px: Vec<u8>,
}

/// `vec![0; n]` that reports running out of memory instead of aborting.
pub fn alloc(n: usize) -> OpResult<Vec<u8>> {
    let mut v = Vec::new();
    v.try_reserve_exact(n).map_err(|_| OpError::Failed("There isn't enough memory for an image this large.".into()))?;
    v.resize(n, 0);
    Ok(v)
}

impl Img {
    pub fn new(w: u32, h: u32) -> OpResult<Img> {
        Ok(Img { w, h, px: alloc(w as usize * h as usize * 4)? })
    }

    pub fn filled(w: u32, h: u32, bgra: [u8; 4]) -> OpResult<Img> {
        let mut img = Img::new(w, h)?;
        for p in img.px.chunks_exact_mut(4) {
            p.copy_from_slice(&bgra);
        }
        Ok(img)
    }

    pub fn stride(&self) -> usize {
        self.w as usize * 4
    }

    pub fn has_alpha(&self) -> bool {
        self.px.chunks_exact(4).any(|p| p[3] != 255)
    }

    /// Every pixel fully opaque or fully transparent.
    pub fn alpha_is_binary(&self) -> bool {
        self.px.chunks_exact(4).all(|p| p[3] == 0 || p[3] == 255)
    }

    /// The distinct colours as 0xAARRGGBB, or None when there are more than `max`.
    pub fn colours(&self, max: usize) -> Option<Vec<u32>> {
        let mut seen = std::collections::HashSet::new();
        for p in self.px.chunks_exact(4) {
            let c = if p[3] == 0 { 0 } else { u32::from_le_bytes([p[0], p[1], p[2], p[3]]) };
            if seen.insert(c) && seen.len() > max {
                return None;
            }
        }
        let mut v: Vec<u32> = seen.into_iter().collect();
        v.sort_unstable();
        Some(v)
    }

    /// Applies an EXIF orientation (1..=8) so the pixels are upright.
    pub fn oriented(self, o: u16) -> OpResult<Img> {
        Ok(match o {
            2 => self.flipped_h(),
            3 => self.flipped_h().flipped_v(),
            4 => self.flipped_v(),
            5 => self.rotated90()?.flipped_h(),
            6 => self.rotated90()?,
            7 => self.rotated90()?.flipped_v(),
            8 => self.rotated90()?.flipped_h().flipped_v(),
            _ => self,
        })
    }

    /// Clockwise quarter turn.
    pub fn rotated90(&self) -> OpResult<Img> {
        let (w, h) = (self.w as usize, self.h as usize);
        let mut out = Img::new(self.h, self.w)?;
        for y in 0..h {
            let nx = h - 1 - y;
            for x in 0..w {
                let (s, d) = ((y * w + x) * 4, (x * h + nx) * 4);
                out.px[d..d + 4].copy_from_slice(&self.px[s..s + 4]);
            }
        }
        Ok(out)
    }

    pub fn flipped_h(mut self) -> Img {
        let s = self.stride();
        let w = self.w as usize;
        for row in self.px.chunks_exact_mut(s.max(1)) {
            for x in 0..w / 2 {
                let (a, b) = (x * 4, (w - 1 - x) * 4);
                for k in 0..4 {
                    row.swap(a + k, b + k);
                }
            }
        }
        self
    }

    pub fn flipped_v(mut self) -> Img {
        let s = self.stride();
        let h = self.h as usize;
        for y in 0..h / 2 {
            let (a, b) = self.px.split_at_mut((h - 1 - y) * s);
            a[y * s..(y + 1) * s].swap_with_slice(&mut b[..s]);
        }
        self
    }

    pub fn crop(&self, x: u32, y: u32, w: u32, h: u32) -> OpResult<Img> {
        let mut out = Img::new(w, h)?;
        let (s, os) = (self.stride(), out.stride());
        for r in 0..h as usize {
            let from = (y as usize + r) * s + x as usize * 4;
            out.px[r * os..(r + 1) * os].copy_from_slice(&self.px[from..from + os]);
        }
        Ok(out)
    }

    /// Copies `other` in with its top-left at (x, y), replacing what was there.
    pub fn paste(&mut self, other: &Img, x: u32, y: u32) {
        let (s, os) = (self.stride(), other.stride());
        for r in 0..other.h as usize {
            let to = (y as usize + r) * s + x as usize * 4;
            self.px[to..to + os].copy_from_slice(&other.px[r * os..(r + 1) * os]);
        }
    }

    /// 24-bit BGR, transparent areas composited onto `bg`.
    pub fn bgr_on(&self, bg: [u8; 3]) -> OpResult<Vec<u8>> {
        let mut out = alloc(self.w as usize * self.h as usize * 3)?;
        for (d, p) in out.chunks_exact_mut(3).zip(self.px.chunks_exact(4)) {
            let a = p[3] as u32;
            for i in 0..3 {
                d[i] = ((p[i] as u32 * a + bg[i] as u32 * (255 - a) + 127) / 255) as u8;
            }
        }
        Ok(out)
    }

    pub fn premultiply(&mut self) {
        for p in self.px.chunks_exact_mut(4) {
            let a = p[3] as u32;
            if a != 255 {
                for c in &mut p[..3] {
                    *c = ((*c as u32 * a + 127) / 255) as u8;
                }
            }
        }
    }

    pub fn unpremultiply(&mut self) {
        for p in self.px.chunks_exact_mut(4) {
            let a = p[3] as u32;
            if a != 255 {
                for c in &mut p[..3] {
                    *c = (*c as u32 * 255 + a / 2).checked_div(a).map_or(0, |v| v.min(255) as u8);
                }
            }
        }
    }
}

/// Square blocks of their average colour.
pub fn pixelate(img: &mut Img, x0: u32, y0: u32, w: u32, h: u32, block: u32) {
    let s = img.stride();
    let block = block.max(1);
    for by in (y0..y0 + h).step_by(block as usize) {
        for bx in (x0..x0 + w).step_by(block as usize) {
            let (bw, bh) = (block.min(x0 + w - bx), block.min(y0 + h - by));
            let mut sum = [0u64; 4];
            for y in by..by + bh {
                for x in bx..bx + bw {
                    let i = y as usize * s + x as usize * 4;
                    let a = img.px[i + 3] as u64;
                    for (s, &v) in sum.iter_mut().zip(&img.px[i..i + 3]) {
                        *s += v as u64 * a;
                    }
                    sum[3] += a;
                }
            }
            let n = (bw * bh) as u64;
            let a = sum[3];
            let avg = [sum[0], sum[1], sum[2]].map(|s| s.checked_div(a).unwrap_or(0) as u8);
            let avg = [avg[0], avg[1], avg[2], (a / n) as u8];
            for y in by..by + bh {
                for x in bx..bx + bw {
                    let i = y as usize * s + x as usize * 4;
                    img.px[i..i + 4].copy_from_slice(&avg);
                }
            }
        }
    }
}

pub fn fill(img: &mut Img, x0: u32, y0: u32, w: u32, h: u32, bgra: [u8; 4]) {
    let s = img.stride();
    for y in y0..y0 + h {
        for x in x0..x0 + w {
            let i = y as usize * s + x as usize * 4;
            img.px[i..i + 4].copy_from_slice(&bgra);
        }
    }
}

/// Vibrance (-1..=1) boosts muted colours more than saturated ones; vignette (-1..=1) darkens
/// (or lightens) the corners; grain (0..=1) adds fixed-seed luminance noise.
pub fn finish(img: &mut Img, vibrance: f32, vignette: f32, grain: f32) {
    if vibrance == 0.0 && vignette == 0.0 && grain == 0.0 {
        return;
    }
    let (w, h) = (img.w as f32, img.h as f32);
    let (cx, cy) = (w / 2.0, h / 2.0);
    let s = img.stride();
    for y in 0..img.h as usize {
        for x in 0..img.w as usize {
            let i = y * s + x * 4;
            let p = &mut img.px[i..i + 4];
            let mut c = [p[0] as f32, p[1] as f32, p[2] as f32];
            if vibrance != 0.0 {
                let max = c[0].max(c[1]).max(c[2]);
                let min = c[0].min(c[1]).min(c[2]);
                let sat = if max > 0.0 { (max - min) / max } else { 0.0 };
                let k = vibrance * (1.0 - sat) * 1.2;
                let l = 0.114 * c[0] + 0.587 * c[1] + 0.299 * c[2];
                for v in &mut c {
                    *v = l + (*v - l) * (1.0 + k);
                }
            }
            if vignette != 0.0 {
                let dx = (x as f32 + 0.5 - cx) / cx;
                let dy = (y as f32 + 0.5 - cy) / cy;
                let d = ((dx * dx + dy * dy) / 2.0).sqrt();
                let t = ((d - 0.35) / 0.65).clamp(0.0, 1.0);
                let t = t * t * (3.0 - 2.0 * t);
                for v in &mut c {
                    *v = if vignette > 0.0 { *v * (1.0 - vignette * 0.8 * t) } else { *v + (255.0 - *v) * (-vignette * 0.8 * t) };
                }
            }
            if grain > 0.0 {
                let n = noise(x as u32, y as u32) * grain * 40.0;
                for v in &mut c {
                    *v += n;
                }
            }
            for k in 0..3 {
                p[k] = c[k].round().clamp(0.0, 255.0) as u8;
            }
        }
    }
}

/// Deterministic noise in -1..=1.
fn noise(x: u32, y: u32) -> f32 {
    let mut n = x.wrapping_mul(0x27d4_eb2d) ^ y.wrapping_mul(0x1656_67b1);
    n ^= n >> 15;
    n = n.wrapping_mul(0x85eb_ca6b);
    n ^= n >> 13;
    (n & 0xFFFF) as f32 / 32767.5 - 1.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn numbered(w: u32, h: u32) -> Img {
        let mut img = Img::new(w, h).unwrap();
        for (i, p) in img.px.chunks_exact_mut(4).enumerate() {
            p.copy_from_slice(&(i as u32).to_le_bytes());
        }
        img
    }

    fn at(img: &Img, x: u32, y: u32) -> u32 {
        let i = (y * img.w + x) as usize * 4;
        u32::from_le_bytes(img.px[i..i + 4].try_into().unwrap())
    }

    #[test]
    fn a_quarter_turn_moves_the_bottom_left_corner_to_the_top_left() {
        let img = numbered(3, 2);
        let r = img.rotated90().unwrap();
        assert_eq!((r.w, r.h), (2, 3));
        assert_eq!(at(&r, 0, 0), 3);
        assert_eq!(at(&r, 1, 0), 0);
        assert_eq!(at(&r, 1, 2), 2);
    }

    #[test]
    fn every_exif_orientation_turns_a_marked_corner_upright() {
        // the stored pixel that should end up top-left for each orientation of a 3x2 image
        let want = [(1, 0), (2, 2), (3, 5), (4, 3), (5, 0), (6, 3), (7, 5), (8, 2)];
        for (o, top_left) in want {
            let r = numbered(3, 2).oriented(o).unwrap();
            assert_eq!(at(&r, 0, 0), top_left, "orientation {o}");
            assert_eq!((r.w, r.h), if o >= 5 { (2, 3) } else { (3, 2) });
        }
    }

    #[test]
    fn premultiplying_and_back_keeps_opaque_and_clears_invisible_pixels() {
        let mut img = Img { w: 3, h: 1, px: vec![10, 20, 30, 255, 200, 100, 50, 128, 9, 9, 9, 0] };
        img.premultiply();
        img.unpremultiply();
        assert_eq!(&img.px[..4], &[10, 20, 30, 255]);
        assert!((img.px[4] as i32 - 200).abs() <= 1);
        assert_eq!(&img.px[8..], &[0, 0, 0, 0]);
    }

    #[test]
    fn colour_counting_stops_past_the_limit() {
        let mut img = numbered(20, 20);
        for p in img.px.chunks_exact_mut(4) {
            p[3] = 255;
        }
        assert!(img.colours(256).is_none());
        let invisible = numbered(20, 20);
        assert_eq!(invisible.colours(256).unwrap(), [0], "fully transparent pixels count as one colour");
        let flat = Img::filled(50, 50, [1, 2, 3, 255]).unwrap();
        assert_eq!(flat.colours(256).unwrap().len(), 1);
    }
}
