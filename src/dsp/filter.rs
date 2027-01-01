//! Lane-parallel building blocks: control-rate ramps, state-variable filters, saturators.
//!
//! The lane loops are plain fixed-size array loops: LLVM turns them into 4- or 8-wide SIMD at
//! the alignment [`Lanes`] guarantees, on every target, without intrinsics.

use super::cursor::{Lanes, SUB_BLOCK};
use std::f32::consts::{PI, TAU};

/// Values that move linearly from one control update to the next, so nothing zippers.
#[derive(Clone, Copy, Debug, Default)]
pub struct Ramp<const N: usize> {
    pub now: Lanes<N>,
    step: Lanes<N>,
}

impl<const N: usize> Ramp<N> {
    /// Reach `target` in one sub-block; at once if `jump`.
    #[inline]
    pub fn aim(&mut self, target: &Lanes<N>, jump: bool) {
        if jump {
            self.now = *target;
            self.step = Lanes::ZERO;
        } else {
            for i in 0..N {
                self.step[i] = (target[i] - self.now[i]) * (1.0 / SUB_BLOCK as f32);
            }
        }
    }

    /// What one [`tick`](Self::tick) adds.
    #[must_use]
    pub fn step(&self) -> &Lanes<N> {
        &self.step
    }

    /// Where the sub-block that begins now will end.
    #[must_use]
    pub fn end(&self) -> Lanes<N> {
        Lanes::from_fn(|i| self.now[i] + self.step[i] * SUB_BLOCK as f32)
    }

    #[inline(always)]
    pub fn tick(&mut self) {
        for i in 0..N {
            self.now[i] += self.step[i];
        }
    }
}

/// One value that moves linearly from one control update to the next.
#[derive(Clone, Copy, Debug, Default)]
pub struct Glide {
    pub now: f32,
    step: f32,
}

impl Glide {
    #[inline]
    pub fn aim(&mut self, target: f32, jump: bool) {
        if jump {
            *self = Self {
                now: target,
                step: 0.0,
            };
        } else {
            self.step = (target - self.now) * (1.0 / SUB_BLOCK as f32);
        }
    }

    #[inline(always)]
    pub fn tick(&mut self) -> f32 {
        self.now += self.step;
        self.now
    }
}

/// `N` trapezoidal state-variable filters.
#[derive(Clone, Copy, Debug, Default)]
pub struct Svf<const N: usize> {
    ic1: Lanes<N>,
    ic2: Lanes<N>,
}

impl<const N: usize> Svf<N> {
    /// Returns `(low, band)`; high is `x - k * band - low`, and `k * band` has unity peak gain.
    #[inline(always)]
    pub fn tick(&mut self, x: &Lanes<N>, g: &Lanes<N>, k: &Lanes<N>) -> (Lanes<N>, Lanes<N>) {
        let (mut low, mut band) = (Lanes::ZERO, Lanes::ZERO);
        for i in 0..N {
            let a1 = 1.0 / (1.0 + g[i] * (g[i] + k[i]));
            let a2 = g[i] * a1;
            let v3 = x[i] - self.ic2[i];
            let v1 = a1 * self.ic1[i] + a2 * v3;
            let v2 = self.ic2[i] + a2 * self.ic1[i] + g[i] * a2 * v3;
            self.ic1[i] = 2.0 * v1 - self.ic1[i];
            self.ic2[i] = 2.0 * v2 - self.ic2[i];
            low[i] = v2;
            band[i] = v1;
        }
        (low, band)
    }

    /// One lane alone, for filters in series. Returns `(low, band)`.
    #[inline(always)]
    pub fn tick_one(&mut self, i: usize, x: f32, g: f32, k: f32) -> (f32, f32) {
        let a1 = 1.0 / (1.0 + g * (g + k));
        let a2 = g * a1;
        let v3 = x - self.ic2[i];
        let v1 = a1 * self.ic1[i] + a2 * v3;
        let v2 = self.ic2[i] + a2 * self.ic1[i] + g * a2 * v3;
        self.ic1[i] = 2.0 * v1 - self.ic1[i];
        self.ic2[i] = 2.0 * v2 - self.ic2[i];
        (v2, v1)
    }
}

/// The SVF's `g` for a cutoff, kept off Nyquist.
#[inline]
#[must_use]
pub fn svf_g(hz: f32, sr: f32) -> f32 {
    (PI * (hz / sr).clamp(1e-5, 0.47)).tan()
}

/// The coefficient of `y += c * (x - y)` with time constant `seconds`, updated at `rate` Hz.
#[inline]
#[must_use]
pub fn one_pole(seconds: f32, rate: f32) -> f32 {
    if seconds * rate < 0.05 {
        1.0
    } else {
        1.0 - (-1.0 / (seconds * rate)).exp()
    }
}

/// Transparent up to ±1, then bends toward ±2: keeps a lossless loop bounded without
/// touching normal levels.
#[inline(always)]
#[must_use]
pub fn soft_bound(v: f32) -> f32 {
    let a = v.abs();
    let over = (a - 1.0).max(0.0);
    (a.min(1.0) + over / (1.0 + over)).copysign(v)
}

/// What the delay engines feed back: transparent up to ±0.5, then bends toward ±1. Echoes at
/// normal levels stay clean however often they come round, and a loop above 100 % stays bounded.
#[inline(always)]
#[must_use]
pub fn soft_clip(v: f32) -> f32 {
    0.5 * soft_bound(2.0 * v)
}

/// Two-pole sections of a [`Steep`] low-pass.
const SECTIONS: usize = 4;

/// Coefficients of an eighth-order Butterworth low-pass, which keeps what is above a rate from
/// folding back when that rate drops.
#[derive(Clone, Copy, Debug)]
pub struct Cutoff([[f32; 3]; SECTIONS]);

impl Cutoff {
    /// `hz` as a share of the sample rate, below 0.5.
    #[must_use]
    pub fn new(hz: f32) -> Self {
        let k = (std::f32::consts::PI * hz).tan();
        Self(std::array::from_fn(|i| {
            let damp = 2.0 * (TAU * (2 * i + 1) as f32 / (8 * SECTIONS) as f32).cos();
            let n = 1.0 / (1.0 + k * (damp + k));
            [
                k * k * n,
                2.0 * (k * k - 1.0) * n,
                (1.0 - k * (damp - k)) * n,
            ]
        }))
    }
}

/// The memory of such a low-pass.
#[derive(Clone, Copy, Debug, Default)]
pub struct Steep([[f32; 2]; SECTIONS]);

impl Steep {
    #[inline(always)]
    pub fn tick(&mut self, x: f32, at: &Cutoff) -> f32 {
        let mut v = x;
        for (z, [b, a1, a2]) in self.0.iter_mut().zip(at.0) {
            let y = b * v + z[0];
            z[0] = 2.0 * b * v - a1 * y + z[1];
            z[1] = b * v - a2 * y;
            v = y;
        }
        v
    }
}

/// The largest whole number up to `v`, which must be within ±2^22. Unlike `f32::floor` it is no
/// library call on x86-64 without SSE4.1, and unlike a cast to an integer, which checks the
/// range of every value, it vectorises.
#[inline(always)]
#[must_use]
pub fn floor(v: f32) -> f32 {
    // So large that an `f32` has no place left for a fraction: adding it rounds.
    const WHOLE: f32 = 12_582_912.0;
    let nearest = (v + WHOLE) - WHOLE;
    nearest - if nearest > v { 1.0 } else { 0.0 }
}

/// `sin(TAU * turns)` for `turns` within ±2^22, to about 4e-6. Vectorises.
#[inline(always)]
#[must_use]
pub fn sin_turns(turns: f32) -> f32 {
    let x = turns - 0.25;
    let x = x - floor(x + 0.5);
    let y = (0.25 - x.abs()) * TAU;
    let y2 = y * y;
    y * (1.0
        + y2 * (-1.0 / 6.0 + y2 * (1.0 / 120.0 + y2 * (-1.0 / 5040.0 + y2 * (1.0 / 362_880.0)))))
}

/// A first-order DC blocker around 10 Hz (20 Hz with `hz` = 20).
#[derive(Clone, Copy, Debug, Default)]
pub struct DcBlock {
    x1: [f32; 2],
    y1: [f32; 2],
    r: f32,
}

impl DcBlock {
    pub fn set(&mut self, hz: f32, sr: f32) {
        self.r = 1.0 - TAU * hz / sr;
    }

    pub fn reset(&mut self) {
        (self.x1, self.y1) = ([0.0; 2], [0.0; 2]);
    }

    #[inline(always)]
    pub fn tick(&mut self, x: [f32; 2]) -> [f32; 2] {
        for c in 0..2 {
            self.y1[c] = x[c] - self.x1[c] + self.r * self.y1[c];
            self.x1[c] = x[c];
        }
        self.y1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_floor_is_exact() {
        let whole = [0.0_f32, -0.0, 0.5, 1.0, 1.5, 2.5, 100.0, 4_000_000.0];
        let beside = whole.iter().flat_map(|v| [*v, v.next_up(), v.next_down()]);
        let many = (-70_000..70_000).map(|i| i as f32 * 0.037);
        for v in beside.chain(many).flat_map(|v| [v, -v]) {
            assert_eq!(floor(v), v.floor(), "{v}");
        }
    }

    #[test]
    fn the_sine_is_close() {
        for i in -2000..2000 {
            let t = i as f32 / 700.0;
            let exact = (f64::from(t) * std::f64::consts::TAU).sin() as f32;
            assert!((sin_turns(t) - exact).abs() < 1.5e-5, "{t}");
        }
    }

    #[test]
    fn the_bound_is_transparent_then_bounded() {
        assert_eq!(soft_bound(0.9), 0.9);
        assert_eq!(soft_bound(-1.0), -1.0);
        assert!(soft_bound(1e9) <= 2.0 && soft_bound(-1e9) >= -2.0);
    }

    #[test]
    fn a_ramp_lands_on_its_target() {
        let mut r = Ramp::<8>::default();
        r.aim(&Lanes::splat(1.0), false);
        (0..SUB_BLOCK).for_each(|_| r.tick());
        assert!((r.now[7] - 1.0).abs() < 1e-5);
    }
}
