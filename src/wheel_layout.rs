//! Wheel geometry in DIPs, centred on (0, 0). Petal 0 sits at 12 o'clock, then clockwise.

use std::f32::consts::{PI, TAU};

pub const R_OUT: f32 = 140.0;
pub const R_IN: f32 = 60.0;
pub const CORE: f32 = 49.0;
pub const RING: f32 = R_OUT + 7.0;
pub const GAP: f32 = 5.0;
pub const ROUND: f32 = 10.0;
/// Pointer still counts as on a petal this far past the outer edge.
pub const OVERSHOOT: f32 = 34.0;
/// Room for the shadow and the hovered petal growing.
pub const MARGIN: f32 = 40.0;
pub const SIZE: f32 = 2.0 * (RING + MARGIN);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hit {
    Petal(usize),
    Centre,
    Outside,
}

pub fn span(n: usize) -> f32 {
    TAU / n.max(1) as f32
}

/// Angle of petal `i`'s centre line, radians clockwise from 12 o'clock.
pub fn mid_angle(i: usize, n: usize) -> f32 {
    i as f32 * span(n)
}

/// Unit vector pointing from the centre through petal `i`.
pub fn direction(i: usize, n: usize) -> (f32, f32) {
    let a = mid_angle(i, n);
    (a.sin(), -a.cos())
}

pub fn hit(x: f32, y: f32, n: usize) -> Hit {
    let r = (x * x + y * y).sqrt();
    if r < R_IN - 6.0 {
        return Hit::Centre;
    }
    if n == 0 || r > R_OUT + OVERSHOOT {
        return Hit::Outside;
    }
    let mut a = x.atan2(-y);
    if a < 0.0 {
        a += TAU;
    }
    let s = span(n);
    Hit::Petal((((a + s / 2.0) / s).floor() as usize) % n)
}

/// Outline of petal `i` of `n` before its corners are rounded: (outer arc start, outer arc end,
/// inner arc end, inner arc start) plus the radii, shrunk by ROUND so that stroking it with a
/// 2*ROUND round-joined pen gives the final rounded petal with GAP between neighbours.
pub struct PetalCore {
    pub ro: f32,
    pub ri: f32,
    pub outer: (f32, f32),
    pub inner: (f32, f32),
}

pub fn petal_core(i: usize, n: usize) -> PetalCore {
    let ro = R_OUT - ROUND;
    let ri = R_IN + ROUND;
    let half = span(n) / 2.0;
    let mid = mid_angle(i, n);
    let off = |r: f32| ((GAP / 2.0 + ROUND) / r).min(0.99).asin();
    let (oh, ih) = ((half - off(ro)).max(0.01), (half - off(ri)).max(0.01));
    let _ = PI;
    PetalCore { ro, ri, outer: (mid - oh, mid + oh), inner: (mid - ih, mid + ih) }
}

/// Point at radius `r`, angle `a` (clockwise from 12 o'clock).
pub fn polar(r: f32, a: f32) -> (f32, f32) {
    (r * a.sin(), -r * a.cos())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn straight_up_is_the_first_petal_and_right_is_a_quarter_round() {
        assert_eq!(hit(0.0, -100.0, 4), Hit::Petal(0));
        assert_eq!(hit(100.0, 0.0, 4), Hit::Petal(1));
        assert_eq!(hit(0.0, 100.0, 4), Hit::Petal(2));
        assert_eq!(hit(-100.0, 0.0, 4), Hit::Petal(3));
    }

    #[test]
    fn the_hole_cancels_and_far_away_is_outside() {
        assert_eq!(hit(5.0, 5.0, 6), Hit::Centre);
        assert_eq!(hit(0.0, -(R_OUT + OVERSHOOT + 1.0), 6), Hit::Outside);
        assert_eq!(hit(0.0, -(R_OUT + 10.0), 6), Hit::Petal(0));
    }

    #[test]
    fn a_boundary_between_petals_belongs_to_exactly_one() {
        for n in 2..=9 {
            for k in 0..720 {
                let a = k as f32 / 720.0 * TAU;
                let (x, y) = polar(100.0, a);
                match hit(x, y, n) {
                    Hit::Petal(i) => assert!(i < n),
                    h => panic!("{n} petals, angle {a}: {h:?}"),
                }
            }
        }
    }

    #[test]
    fn nine_petals_still_leave_room_for_a_rounded_shape() {
        let p = petal_core(0, 9);
        assert!(p.outer.1 > p.outer.0 && p.inner.1 > p.inner.0);
    }

    #[test]
    fn an_empty_wheel_never_reports_a_petal() {
        assert_eq!(hit(0.0, -100.0, 0), Hit::Outside);
    }
}
