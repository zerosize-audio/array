//! Delay memory.
//!
//! A [`Ring`] knows how much has been written since its last reset and reads silence beyond
//! that. Resetting is therefore O(1): waking a voice on the audio thread never clears tens of
//! megabytes, which would cost milliseconds.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering::Relaxed};

/// Seconds held by the capture rings and the TAPE buffer.
pub const CAPTURE_SECONDS: f32 = 30.0;
/// The highest sample rate the capture rings hold 30 seconds of.
pub const MAX_SAMPLE_RATE: f32 = 192_000.0;

/// A mono ring addressed by absolute position. `head` is the position the next write goes to.
#[derive(Clone, Debug, Default)]
pub struct Ring {
    buf: Box<[f32]>,
    index: usize,
    head: i64,
}

impl Ring {
    /// Memory for `len` samples. Zeroed pages come from the system and stay untouched until
    /// written, so a long ring costs address space first and memory only as it fills.
    #[must_use]
    pub fn new(len: usize) -> Self {
        Self {
            buf: vec![0.0; len.max(4)].into_boxed_slice(),
            index: 0,
            head: 0,
        }
    }

    pub fn reset(&mut self) {
        self.index = 0;
        self.head = 0;
    }

    /// Samples written since the reset; also the absolute position of the next write.
    #[inline(always)]
    pub fn head(&self) -> i64 {
        self.head
    }

    #[inline(always)]
    pub fn len(&self) -> usize {
        self.buf.len()
    }

    #[inline(always)]
    pub fn is_empty(&self) -> bool {
        self.head == 0
    }

    #[inline(always)]
    pub fn push(&mut self, v: f32) {
        self.buf[self.index] = v;
        self.index += 1;
        if self.index == self.buf.len() {
            self.index = 0;
        }
        self.head += 1;
    }

    /// The sample written `delay` pushes ago (1 is the newest); silence outside the memory.
    #[inline(always)]
    pub fn back(&self, delay: usize) -> f32 {
        if delay == 0 || delay as i64 > self.head || delay > self.buf.len() {
            return 0.0;
        }
        let i = if self.index >= delay {
            self.index - delay
        } else {
            self.index + self.buf.len() - delay
        };
        self.buf[i]
    }

    /// The sample at absolute position `pos`.
    #[inline(always)]
    pub fn at(&self, pos: i64) -> f32 {
        if pos < 0 || pos >= self.head {
            0.0
        } else {
            self.back((self.head - pos) as usize)
        }
    }

    /// Cubic Hermite read `delay` pushes ago (fractional, at least 2).
    #[inline(always)]
    pub fn back_cubic(&self, delay: f32) -> f32 {
        let d = delay as usize;
        let t = delay - d as f32;
        hermite(
            [
                self.back(d.wrapping_sub(1)),
                self.back(d),
                self.back(d + 1),
                self.back(d + 2),
            ],
            t,
        )
    }

    /// Linear read `delay` pushes ago (fractional, at least 1).
    #[inline(always)]
    pub fn back_linear(&self, delay: f32) -> f32 {
        let d = delay as usize;
        let t = delay - d as f32;
        let a = self.back(d);
        a + (self.back(d + 1) - a) * t
    }

    /// Cubic Hermite read at a fractional absolute position. Points past the newest sample
    /// hold its value, so a read just behind the head does not dip toward zero.
    #[inline(always)]
    pub fn at_cubic(&self, pos: f64) -> f32 {
        let base = pos.floor();
        let t = (pos - base) as f32;
        let i = base as i64;
        let last = self.head - 1;
        hermite(
            [
                self.at((i - 1).min(last)),
                self.at(i.min(last)),
                self.at((i + 1).min(last)),
                self.at((i + 2).min(last)),
            ],
            t,
        )
    }
}

/// Catmull-Rom between `p[1]` and `p[2]`.
#[inline(always)]
#[must_use]
pub fn hermite(p: [f32; 4], t: f32) -> f32 {
    let c1 = 0.5 * (p[2] - p[0]);
    let c2 = p[0] - 2.5 * p[1] + 2.0 * p[2] - 0.5 * p[3];
    let c3 = 0.5 * (p[3] - p[0]) + 1.5 * (p[1] - p[2]);
    ((c3 * t + c2) * t + c1) * t + p[1]
}

/// A fixed whole-sample delay, for latency compensation.
#[derive(Clone, Debug)]
pub struct StereoDelay([Ring; 2]);

impl StereoDelay {
    #[must_use]
    pub fn new(max: usize) -> Self {
        Self([Ring::new(max + 1), Ring::new(max + 1)])
    }

    pub fn reset(&mut self) {
        self.0.iter_mut().for_each(Ring::reset);
    }

    /// Delay by `samples` (0 passes through). The memory is written either way.
    #[inline(always)]
    pub fn tick(&mut self, x: [f32; 2], samples: usize) -> [f32; 2] {
        for c in 0..2 {
            self.0[c].push(x[c]);
        }
        self.peek(samples)
    }

    /// What the last `tick` would have returned for another delay.
    #[inline(always)]
    pub fn peek(&self, samples: usize) -> [f32; 2] {
        [0, 1].map(|c| self.0[c].back(samples + 1))
    }
}

/// `n` zeroed atomics in memory that the system commits page by page as it is used.
fn zeroed_atomics(n: usize) -> Box<[AtomicU32]> {
    let zeros = Box::into_raw(vec![0_u32; n].into_boxed_slice());
    // SAFETY: `AtomicU32` is documented to have the size, alignment and bit validity of `u32`,
    // and the pointer comes from `Box::into_raw` and is used once.
    unsafe { Box::from_raw(zeros as *mut [AtomicU32]) }
}

/// A stereo capture ring the audio thread writes and any other thread may read, without a
/// lock: every sample is a relaxed atomic, which compiles to a plain store.
///
/// A reader that races the writer sees a mix of old and new audio around the write position,
/// never anything undefined. That is what a waveform display needs, and a frozen ring has no
/// writer.
pub struct SharedRing {
    data: Box<[AtomicU32]>,
    /// Frames in use: 30 seconds at the running sample rate.
    frames: AtomicUsize,
    head: AtomicUsize,
    filled: AtomicUsize,
    frozen: AtomicBool,
    sample_rate: AtomicU32,
}

impl SharedRing {
    #[must_use]
    pub fn new(frames: usize) -> Self {
        Self {
            data: zeroed_atomics(frames * 2),
            frames: AtomicUsize::new(frames),
            head: AtomicUsize::new(0),
            filled: AtomicUsize::new(0),
            frozen: AtomicBool::new(false),
            sample_rate: AtomicU32::new(48_000),
        }
    }

    pub fn capacity(&self) -> usize {
        self.frames.load(Relaxed)
    }

    /// Forget the content and hold `CAPTURE_SECONDS` at `sr` from now on. Not while the audio
    /// thread is running.
    pub fn prepare(&self, sr: f32) {
        let frames = (CAPTURE_SECONDS * sr) as usize;
        self.frames
            .store(frames.clamp(1, self.data.len() / 2), Relaxed);
        self.head.store(0, Relaxed);
        self.reset();
        self.set_sample_rate(sr);
    }

    /// Valid frames, counted back from the write position.
    pub fn filled(&self) -> usize {
        self.filled.load(Relaxed)
    }

    pub fn head(&self) -> usize {
        self.head.load(Relaxed)
    }

    pub fn sample_rate(&self) -> f32 {
        self.sample_rate.load(Relaxed) as f32
    }

    pub fn set_sample_rate(&self, sr: f32) {
        self.sample_rate.store(sr.round() as u32, Relaxed);
    }

    pub fn is_frozen(&self) -> bool {
        self.frozen.load(Relaxed)
    }

    pub fn set_frozen(&self, on: bool) {
        self.frozen.store(on, Relaxed);
    }

    pub fn reset(&self) {
        self.filled.store(0, Relaxed);
    }

    /// Append one frame (audio thread). A frozen ring ignores it.
    #[inline]
    pub fn push(&self, frame: [f32; 2]) {
        if self.is_frozen() {
            return;
        }
        let h = self.head.load(Relaxed);
        self.data[h * 2].store(frame[0].to_bits(), Relaxed);
        self.data[h * 2 + 1].store(frame[1].to_bits(), Relaxed);
        self.head.store((h + 1) % self.capacity(), Relaxed);
        self.filled
            .store((self.filled() + 1).min(self.capacity()), Relaxed);
    }

    /// The frame written `delay` pushes ago (1 is the newest).
    #[inline]
    pub fn back(&self, delay: usize) -> [f32; 2] {
        if delay == 0 || delay > self.filled() {
            return [0.0; 2];
        }
        let cap = self.capacity();
        let i = (self.head() + cap - delay) % cap;
        [0, 1].map(|c| f32::from_bits(self.data[i * 2 + c].load(Relaxed)))
    }

    /// Everything captured, oldest first.
    #[must_use]
    pub fn snapshot(&self) -> Vec<[f32; 2]> {
        (1..=self.filled()).rev().map(|d| self.back(d)).collect()
    }

    /// Replace the content with `frames` and freeze it (restoring a project's capture).
    pub fn restore(&self, frames: &[[f32; 2]], sample_rate: f32) {
        self.set_frozen(true);
        let frames = &frames[..frames.len().min(self.capacity())];
        self.reset();
        for (i, f) in frames.iter().enumerate() {
            self.data[i * 2].store(f[0].to_bits(), Relaxed);
            self.data[i * 2 + 1].store(f[1].to_bits(), Relaxed);
        }
        self.head.store(frames.len() % self.capacity(), Relaxed);
        self.set_sample_rate(sample_rate);
        self.filled.store(frames.len(), Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reset_ring_reads_silence_not_its_old_content() {
        let mut r = Ring::new(8);
        (0..20).for_each(|i| r.push(i as f32));
        assert_eq!((r.back(1), r.back(8), r.back(9)), (19.0, 12.0, 0.0));
        r.reset();
        r.push(5.0);
        assert_eq!(
            (r.back(1), r.back(2), r.at(0), r.at(1)),
            (5.0, 0.0, 5.0, 0.0)
        );
    }

    #[test]
    fn reads_interpolate_a_ramp_exactly() {
        let mut r = Ring::new(64);
        (0..200).for_each(|i| r.push(i as f32));
        assert!((r.back_cubic(10.25) - (200.0 - 10.25)).abs() < 1e-3);
        assert!((r.back_linear(10.75) - (200.0 - 10.75)).abs() < 1e-3);
        assert!((r.at_cubic(180.5) - 180.5).abs() < 1e-3);
    }

    #[test]
    fn the_delay_is_exact_and_transparent_at_zero() {
        let mut d = StereoDelay::new(2048);
        for i in 0..5000 {
            let x = i as f32;
            let expect = if i >= 2048 { x - 2048.0 } else { 0.0 };
            assert_eq!(d.tick([x, -x], 2048), [expect, -expect]);
        }
        assert_eq!(StereoDelay::new(4).tick([3.0, 4.0], 0), [3.0, 4.0]);
    }

    #[test]
    fn a_frozen_capture_keeps_its_audio() {
        let r = SharedRing::new(4);
        (1..=6).for_each(|i| r.push([i as f32, 0.0]));
        r.set_frozen(true);
        r.push([99.0, 0.0]);
        let left: Vec<f32> = r.snapshot().iter().map(|f| f[0]).collect();
        assert_eq!(left, [3.0, 4.0, 5.0, 6.0]);
        r.restore(&[[1.0, 2.0], [3.0, 4.0]], 44_100.0);
        assert_eq!(r.snapshot(), [[1.0, 2.0], [3.0, 4.0]]);
        assert_eq!(r.sample_rate(), 44_100.0);
    }
}
