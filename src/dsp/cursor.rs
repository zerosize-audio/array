//! Cursor banks, the Spread and Rotate laws, and the pad's algorithmic distributors.

use std::f32::consts::{FRAC_PI_2, FRAC_PI_4};
use std::ops::{Index, IndexMut};

use serde::{Deserialize, Serialize};

/// Cursors of every engine but TAPE, and lanes of every polyadic modulator.
pub const MAX_CURSORS: usize = 16;
/// Cursors (taps) of the TAPE engine. Tap `i` is modulated by lane `i % MAX_CURSORS`.
pub const MAX_TAPS: usize = 32;
/// Samples between two control-rate updates.
pub const SUB_BLOCK: usize = 32;

/// `N` parallel values, aligned for 8-wide SIMD.
#[repr(align(32))]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lanes<const N: usize>(pub [f32; N]);

pub type SimdLanes = Lanes<MAX_CURSORS>;
pub type TapLanes = Lanes<MAX_TAPS>;

impl<const N: usize> Lanes<N> {
    pub const ZERO: Self = Self::splat(0.0);

    pub const fn splat(v: f32) -> Self {
        Self([v; N])
    }

    #[inline(always)]
    pub fn from_fn(f: impl FnMut(usize) -> f32) -> Self {
        Self(std::array::from_fn(f))
    }

    /// All lanes together, by halves, as a vector unit adds them.
    #[inline(always)]
    #[must_use]
    pub fn sum(&self) -> f32 {
        let mut eight = [0.0; 8];
        for lanes in self.0.as_chunks::<8>().0 {
            for (sum, v) in eight.iter_mut().zip(lanes) {
                *sum += v;
            }
        }
        let [a, b, c, d, e, f, g, h] = eight;
        ((a + e) + (c + g)) + ((b + f) + (d + h))
    }

    pub fn clamp_unit(&mut self) {
        for v in &mut self.0 {
            *v = v.clamp(0.0, 1.0);
        }
    }
}

impl<const N: usize> Default for Lanes<N> {
    fn default() -> Self {
        Self::ZERO
    }
}

impl<const N: usize> Index<usize> for Lanes<N> {
    type Output = f32;
    #[inline(always)]
    fn index(&self, i: usize) -> &f32 {
        &self.0[i]
    }
}

impl<const N: usize> IndexMut<usize> for Lanes<N> {
    #[inline(always)]
    fn index_mut(&mut self, i: usize) -> &mut f32 {
        &mut self.0[i]
    }
}

/// The base state of a slot's cursors: what the user placed on the pad, before modulation.
/// Values are normalised to 0..=1. Inactive lanes keep running and are masked in the mix.
/// Stored as the list of active cursors.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(from = "Vec<Point>", into = "Vec<Point>")]
pub struct CursorBank<const N: usize = MAX_CURSORS> {
    pub active_count: usize,
    pub x: Lanes<N>,
    pub y: Lanes<N>,
    pub z: Lanes<N>,
    pub flag: [bool; N],
}

/// A slot stores enough lanes for the largest engine.
pub type SlotBank = CursorBank<MAX_TAPS>;

impl<const N: usize> Default for CursorBank<N> {
    fn default() -> Self {
        Self {
            active_count: 1,
            x: Lanes::splat(0.5),
            y: Lanes::splat(0.5),
            z: Lanes::splat(0.6),
            flag: [false; N],
        }
    }
}

/// One cursor as a patch stores it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Point {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub flag: bool,
}

impl<const N: usize> CursorBank<N> {
    #[must_use]
    pub fn point(&self, i: usize) -> Point {
        Point {
            x: self.x[i],
            y: self.y[i],
            z: self.z[i],
            flag: self.flag[i],
        }
    }

    pub fn place(&mut self, i: usize, p: Point) {
        let unit = |v: f32| {
            if v.is_finite() {
                v.clamp(0.0, 1.0)
            } else {
                0.5
            }
        };
        (self.x[i], self.y[i], self.z[i], self.flag[i]) = (unit(p.x), unit(p.y), unit(p.z), p.flag);
    }

    /// Add a cursor after the last one; `false` if `max` are in use.
    pub fn add(&mut self, p: Point, max: usize) -> bool {
        let room = self.active_count < max.min(N);
        if room {
            self.place(self.active_count, p);
            self.active_count += 1;
        }
        room
    }

    /// Take cursor `i` out; the ones after it move up.
    pub fn remove(&mut self, i: usize) {
        if i >= self.active_count {
            return;
        }
        for j in i + 1..self.active_count {
            self.place(j - 1, self.point(j));
        }
        self.active_count -= 1;
    }
}

impl<const N: usize> From<Vec<Point>> for CursorBank<N> {
    fn from(points: Vec<Point>) -> Self {
        let mut bank = Self {
            active_count: 0,
            ..Self::default()
        };
        for p in points {
            bank.add(p, N);
        }
        bank
    }
}

impl<const N: usize> From<CursorBank<N>> for Vec<Point> {
    fn from(bank: CursorBank<N>) -> Self {
        (0..bank.active_count.min(N))
            .map(|i| bank.point(i))
            .collect()
    }
}

/// How a cursor couples to the stereo channels: `[left, right]`, used for both the input
/// pickup and the output pan.
///
/// Even cursors live on the left, odd ones on the right. At `spread` 0 a cursor only touches
/// its home channel; at 1 it takes and feeds both alike. The power is constant in between.
#[inline]
#[must_use]
pub fn stereo_gains(cursor: usize, spread: f32) -> [f32; 2] {
    let (away, home) = (spread.clamp(0.0, 1.0) * FRAC_PI_4).sin_cos();
    if cursor.is_multiple_of(2) {
        [home, away]
    } else {
        [away, home]
    }
}

/// A Givens rotation of a stereo (or cursor) pair. It is orthogonal, so a feedback loop with
/// it inside keeps its energy at every angle.
#[derive(Clone, Copy, Debug)]
pub struct Givens {
    pub cos: f32,
    pub sin: f32,
}

impl Givens {
    /// `amount` 0..=1 turns the pair by 0..=90 degrees: 1 swaps the channels (ping-pong).
    #[must_use]
    pub fn new(amount: f32) -> Self {
        let (sin, cos) = (amount.clamp(0.0, 1.0) * FRAC_PI_2).sin_cos();
        Self { cos, sin }
    }

    #[inline(always)]
    #[must_use]
    pub fn apply(self, [a, b]: [f32; 2]) -> [f32; 2] {
        [self.cos * a - self.sin * b, self.sin * a + self.cos * b]
    }
}

/// `n` positions evenly spread over 0..=1 (one alone sits in the middle).
pub fn even(n: usize) -> impl Iterator<Item = f32> {
    (0..n).map(move |i| {
        if n == 1 {
            0.5
        } else {
            i as f32 / (n - 1) as f32
        }
    })
}

/// Overtones `1..=n` of `root` (all in octaves).
pub fn harmonic(n: usize, root: f32) -> impl Iterator<Item = f32> {
    (1..=n).map(move |h| root + (h as f32).log2())
}

/// The notes of a chord from `root` upward (in octaves), repeated an octave higher when they
/// run out. `steps` are semitones above the root.
pub fn chord(n: usize, root: f32, steps: &[f32]) -> impl Iterator<Item = f32> {
    (0..n).map(move |i| {
        let (octave, step) = match steps.len() {
            0 => (i, 0.0),
            len => (i / len, steps[i % len]),
        };
        root + octave as f32 + step / 12.0
    })
}

/// xorshift32: enough for modulation and noise, and free of allocation and locks.
#[derive(Clone, Copy, Debug)]
pub struct Rng(u32);

impl Rng {
    #[must_use]
    pub fn new(seed: u32) -> Self {
        // Scramble so that neighbouring seeds give unrelated streams; 0 is a fixed point.
        let s = (seed.wrapping_add(0x9E37_79B9)).wrapping_mul(0x85EB_CA6B);
        Self((s ^ (s >> 13)).wrapping_mul(0xC2B2_AE35) | 1)
    }

    #[inline(always)]
    pub fn next_u32(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0
    }

    /// Uniform in 0..1.
    #[inline(always)]
    pub fn unit(&mut self) -> f32 {
        (self.next_u32() >> 8) as f32 * (1.0 / 16_777_216.0)
    }

    /// Uniform in -1..1.
    #[inline(always)]
    pub fn bipolar(&mut self) -> f32 {
        self.unit() * 2.0 - 1.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lanes_are_aligned_for_simd() {
        assert_eq!(align_of::<SimdLanes>(), 32);
        assert_eq!(size_of::<SimdLanes>(), 64);
    }

    #[test]
    fn spread_isolates_at_zero_and_centres_at_one() {
        assert_eq!(stereo_gains(0, 0.0), [1.0, 0.0]);
        assert_eq!(stereo_gains(1, 0.0), [0.0, 1.0]);
        let [l, r] = stereo_gains(3, 1.0);
        assert!((l - r).abs() < 1e-6);
    }

    #[test]
    fn spread_keeps_the_power() {
        for step in 0..=100 {
            let [l, r] = stereo_gains(step, step as f32 / 100.0);
            assert!((l * l + r * r - 1.0).abs() < 1e-5);
        }
    }

    #[test]
    fn rotate_keeps_the_energy_and_swaps_at_full() {
        for step in 0..=100 {
            let [a, b] = Givens::new(step as f32 / 100.0).apply([0.3, -0.8]);
            assert!((a.hypot(b) - 0.3_f32.hypot(0.8)).abs() < 1e-6);
        }
        let [a, b] = Givens::new(1.0).apply([1.0, 0.0]);
        assert!(a.abs() < 1e-6 && (b - 1.0).abs() < 1e-6);
    }

    #[test]
    fn cursors_come_and_go() {
        let at = |x| Point {
            x,
            y: 0.5,
            z: 0.5,
            flag: false,
        };
        let mut b = CursorBank::<16>::from(vec![at(0.1), at(0.2), at(f32::NAN)]);
        assert_eq!((b.active_count, b.x[2]), (3, 0.5));
        assert!(b.add(at(7.0), 4) && !b.add(at(0.4), 4));
        assert_eq!(b.x[3], 1.0);
        b.remove(0);
        b.remove(9);
        assert_eq!((b.active_count, b.x[0], b.x[2]), (3, 0.2, 1.0));
        assert_eq!(CursorBank::<16>::from(vec![at(0.0); 99]).active_count, 16);
    }

    #[test]
    fn distributors() {
        let h: Vec<f32> = harmonic(4, 1.0).collect();
        assert_eq!((h[0], h[1], h[3]), (1.0, 2.0, 3.0));
        let c: Vec<f32> = chord(4, 0.0, &[0.0, 3.0, 7.0]).collect();
        assert_eq!((c[1], c[3]), (0.25, 1.0));
        assert_eq!(chord(2, 0.0, &[]).last(), Some(1.0));
        assert_eq!(even(3).collect::<Vec<_>>(), [0.0, 0.5, 1.0]);
    }

    #[test]
    fn neighbouring_seeds_are_unrelated() {
        let mean = |seed| {
            let mut r = Rng::new(seed);
            (0..4000).map(|_| r.bipolar()).sum::<f32>() / 4000.0
        };
        for seed in 0..32 {
            assert!(mean(seed).abs() < 0.05, "seed {seed}: {}", mean(seed));
        }
        assert_ne!(Rng::new(1).next_u32(), Rng::new(2).next_u32());
    }
}
