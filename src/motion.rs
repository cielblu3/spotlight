//! Animation state: what is on screen now, chasing what should be.
//!
//! Each value closes a fixed share of the remaining distance per millisecond, so
//! animations can be redirected half-way and never queue up.

use crate::settings::SET_COUNT;
use std::time::Instant;

/// Where everything should end up.
#[derive(Clone, PartialEq)]
pub struct Pose {
    pub height: f32,
    /// Result list and settings scroll offsets.
    pub scroll: f32,
    pub set_scroll: f32,
    /// Top of the selection highlight within the list.
    pub sel_y: f32,
    /// Opacity of the content.
    pub fade: f32,
    /// Vertical offset of the window while it opens.
    pub slide: f32,
    /// Switch positions, 0 off to 1 on.
    pub knobs: [f32; SET_COUNT],
}

pub struct Motion {
    pub now: Pose,
    pub last: Instant,
    pub running: bool,
}

fn chase(v: &mut f32, to: f32, k: f32, close: f32) {
    *v += (to - *v) * k;
    if (to - *v).abs() < close {
        *v = to;
    }
}

impl Motion {
    pub fn new() -> Self {
        let now =
            Pose { height: 0.0, scroll: 0.0, set_scroll: 0.0, sel_y: 0.0, fade: 1.0, slide: 0.0, knobs: [0.0; SET_COUNT] };
        Motion { now, last: Instant::now(), running: false }
    }

    /// Moves everything `ms` milliseconds closer to `to`.
    pub fn step(&mut self, to: &Pose, ms: f32) {
        let k = |tau: f32| 1.0 - (-ms / tau).exp();
        let n = &mut self.now;
        chase(&mut n.height, to.height, k(40.0), 0.4);
        chase(&mut n.scroll, to.scroll, k(45.0), 0.4);
        chase(&mut n.set_scroll, to.set_scroll, k(45.0), 0.4);
        chase(&mut n.sel_y, to.sel_y, k(30.0), 0.4);
        chase(&mut n.fade, to.fade, k(45.0), 0.01);
        chase(&mut n.slide, to.slide, k(50.0), 0.3);
        for (v, t) in n.knobs.iter_mut().zip(to.knobs) {
            chase(v, t, k(40.0), 0.01);
        }
    }
}

/// Blends two ARGB colours.
pub fn mix(a: u32, b: u32, t: f32) -> u32 {
    (0..4).fold(0, |out, i| {
        let c = |v: u32| (v >> (i * 8) & 0xFF) as f32;
        out | ((c(a) + (c(b) - c(a)) * t).round() as u32) << (i * 8)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn settles_without_overshoot() {
        let mut m = Motion::new();
        let mut to = m.now.clone();
        to.height = 600.0;
        to.sel_y = -50.0;
        to.knobs[0] = 1.0;
        let (mut frames, mut before) = (0, 0.0);
        while m.now != to {
            m.step(&to, 16.0);
            assert!(m.now.height >= before && m.now.height <= 600.0);
            before = m.now.height;
            frames += 1;
            assert!(frames < 60, "should finish within a second");
        }
        assert!(frames > 5, "should be visible");
        assert_eq!(mix(0xFF000000, 0x00FFFFFF, 0.0), 0xFF000000);
        assert_eq!(mix(0xFF000000, 0x00FFFFFF, 1.0), 0x00FFFFFF);
    }
}
