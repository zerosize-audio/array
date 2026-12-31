//! The 2048-point transform behind the spectral engines.

use realfft::{ComplexToReal, RealFftPlanner, RealToComplex, num_complex::Complex32};
use std::f32::consts::TAU;
use std::sync::Arc;

pub const SIZE: usize = 2048;
pub const HOP: usize = SIZE / 4;
pub const BINS: usize = SIZE / 2 + 1;

/// A forward and inverse real transform with its scratch memory: no call allocates.
pub struct Fft {
    forward: Arc<dyn RealToComplex<f32>>,
    inverse: Arc<dyn ComplexToReal<f32>>,
    scratch: Vec<Complex32>,
    time: Vec<f32>,
}

impl Fft {
    #[must_use]
    pub fn new(size: usize) -> Self {
        let mut planner = RealFftPlanner::new();
        let forward = planner.plan_fft_forward(size);
        let inverse = planner.plan_fft_inverse(size);
        let scratch = forward.get_scratch_len().max(inverse.get_scratch_len());
        Self {
            scratch: vec![Complex32::default(); scratch],
            time: vec![0.0; size],
            forward,
            inverse,
        }
    }

    /// The spectrum of `x[i] * window[i]`, where `x` yields the frame oldest first.
    ///
    /// # Panics
    /// If `out` does not have the transform's number of bins.
    pub fn forward(&mut self, x: impl Iterator<Item = f32>, window: &[f32], out: &mut [Complex32]) {
        for ((t, x), w) in self.time.iter_mut().zip(x).zip(window) {
            *t = x * w;
        }
        let used = self.forward.get_scratch_len();
        self.forward
            .process_with_scratch(&mut self.time, out, &mut self.scratch[..used])
            .expect("invariant: buffers have the planned size");
    }

    /// The (unscaled) inverse. `spectrum` is overwritten.
    ///
    /// # Panics
    /// If `spectrum` does not have the transform's number of bins.
    pub fn inverse(&mut self, spectrum: &mut [Complex32]) -> &[f32] {
        // A real signal has real DC and Nyquist bins; the transform insists on it.
        spectrum[0].im = 0.0;
        let last = spectrum.len() - 1;
        spectrum[last].im = 0.0;
        let used = self.inverse.get_scratch_len();
        self.inverse
            .process_with_scratch(spectrum, &mut self.time, &mut self.scratch[..used])
            .expect("invariant: buffers have the planned size");
        &self.time
    }
}

/// A periodic Hann window.
#[must_use]
pub fn hann(size: usize) -> Vec<f32> {
    (0..size)
        .map(|i| 0.5 - 0.5 * (TAU * i as f32 / size as f32).cos())
        .collect()
}

/// The last `SIZE` samples of a mono stream.
pub struct History {
    buf: Box<[f32; SIZE]>,
    pos: usize,
}

impl Default for History {
    fn default() -> Self {
        Self {
            buf: Box::new([0.0; SIZE]),
            pos: 0,
        }
    }
}

impl History {
    pub fn reset(&mut self) {
        self.buf.fill(0.0);
    }

    #[inline(always)]
    pub fn push(&mut self, v: f32) {
        self.buf[self.pos] = v;
        self.pos = (self.pos + 1) % SIZE;
    }

    /// Oldest first.
    pub fn iter(&self) -> impl Iterator<Item = f32> + '_ {
        let (newer, older) = self.buf.split_at(self.pos);
        older.iter().chain(newer).copied()
    }
}

/// Weighted overlap-add output. Audio comes out exactly [`SIZE`] samples after it went in.
pub struct OverlapAdd {
    acc: Box<[f32; SIZE]>,
    pos: usize,
}

impl Default for OverlapAdd {
    fn default() -> Self {
        Self {
            acc: Box::new([0.0; SIZE]),
            pos: 0,
        }
    }
}

impl OverlapAdd {
    pub fn reset(&mut self) {
        self.acc.fill(0.0);
    }

    #[inline(always)]
    pub fn pop(&mut self) -> f32 {
        let v = std::mem::take(&mut self.acc[self.pos]);
        self.pos = (self.pos + 1) % SIZE;
        v
    }

    /// Add an unscaled inverse transform. With a square-root Hann window on both sides, four
    /// overlapping frames sum to 2.
    pub fn add(&mut self, frame: &[f32], window: &[f32]) {
        const SCALE: f32 = 0.5 / SIZE as f32;
        for (i, (x, w)) in frame.iter().zip(window).enumerate() {
            self.acc[(self.pos + i) % SIZE] += x * w * SCALE;
        }
    }
}
