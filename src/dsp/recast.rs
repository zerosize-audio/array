//! Moves the tones of a sound and its timbre apart, without taking it to pieces.
//!
//! The spectrum is cut into one region around each peak. A region moves as a whole, with the
//! breath and the noise around its tone, and every bin is then brought to the level that the
//! timbre has where it lands. Where nothing moves, the sound comes out as it went in.

use realfft::num_complex::Complex32;
use std::f32::consts::{PI, TAU};

use super::cursor::MAX_CURSORS;
use super::filter::floor;
use super::stft::{BINS, Fft, HOP, OverlapAdd, SIZE, hann};

/// The timbre is drawn over pairs of bins.
const COARSE: usize = SIZE / 2;
const POINTS: usize = COARSE / 2 + 1;
/// Rounds of pulling the curve up to the peaks.
const ROUNDS: usize = 3;
/// No bin gets louder than this by moving along the curve: 24 dB, in octaves of amplitude.
const MOST: f32 = 4.0;
/// How far a tone may lie from a multiple of the root, in multiples, and still be one.
const HARMONIC: f32 = 0.15;

/// What becomes of the region around one peak.
#[derive(Clone, Copy, Debug)]
pub struct Move {
    /// Regions of the same group move by the same ratio, so that their harmonics stay in step.
    /// None if that is not so.
    pub group: Option<usize>,
    pub ratio: f32,
    /// Where the timbre is read, as a share of the pitch.
    pub read: f32,
    /// Left and right.
    pub gain: [f32; 2],
}

/// A smooth curve over the harmonics, in octaves of amplitude.
struct Timbre {
    fft: Fft,
    spectrum: Vec<Complex32>,
    cepstrum: Vec<f32>,
    flat: Vec<f32>,
    peaks: Vec<f32>,
    curve: Vec<f32>,
}

impl Timbre {
    fn new() -> Self {
        Self {
            fft: Fft::new(COARSE),
            spectrum: vec![Complex32::default(); POINTS],
            cepstrum: vec![0.0; COARSE],
            flat: vec![1.0; COARSE],
            peaks: vec![0.0; POINTS],
            curve: vec![0.0; POINTS],
        }
    }

    /// Draw the curve over a spectrum whose harmonics are `root` bins apart. What is finer than
    /// they are is pitch and not timbre.
    fn draw(&mut self, spectrum: &[Complex32], root: f32) {
        for (i, peak) in self.peaks.iter_mut().enumerate() {
            let near = &spectrum[(2 * i).saturating_sub(1)..=(2 * i + 1).min(BINS - 1)];
            let loudest = near.iter().fold(1e-12_f32, |m, v| m.max(v.norm_sqr()));
            *peak = 0.5 * loudest.log2();
        }
        self.curve.copy_from_slice(&self.peaks);
        let finest = (SIZE as f32 / root).clamp(4.0, (COARSE / 2 - 1) as f32);
        for _ in 0..=ROUNDS {
            for ((to, v), peak) in self.spectrum.iter_mut().zip(&self.curve).zip(&self.peaks) {
                *to = Complex32::new(v.max(*peak), 0.0);
            }
            self.cepstrum
                .copy_from_slice(self.fft.inverse(&mut self.spectrum));
            for (i, v) in self.cepstrum.iter_mut().enumerate() {
                let fine = i.min(COARSE - i) as f32 / finest;
                *v *= if fine < 1.0 {
                    (0.5 + 0.5 * (PI * fine).cos()) / COARSE as f32
                } else {
                    0.0
                };
            }
            let cepstrum = self.cepstrum.iter().copied();
            self.fft.forward(cepstrum, &self.flat, &mut self.spectrum);
            for (v, from) in self.curve.iter_mut().zip(&self.spectrum) {
                *v = from.re;
            }
        }
    }

    /// The level at `place`, in bins.
    fn at(&self, place: f32) -> f32 {
        let place = (place * 0.5).clamp(0.0, (POINTS - 1) as f32);
        let i = (place as usize).min(POINTS - 2);
        self.curve[i] + (self.curve[i + 1] - self.curve[i]) * (place - i as f32)
    }
}

/// How a bin was last moved: by how many bins, and the phase this has come to.
#[derive(Clone, Copy, Default)]
struct Turn {
    by: f32,
    phase: f32,
}

pub struct Recast {
    /// Copies of a frame's transform, under the Hann window and under its derivative.
    pub spectrum: Vec<Complex32>,
    pub derived: Vec<Complex32>,
    timbre: Timbre,
    turns: Vec<Turn>,
    was: Vec<Turn>,
    /// How many samples late the pulses of each group are, within one period of the root.
    late: [f32; MAX_CURSORS],
    fft: Fft,
    window: Vec<f32>,
    moved: [Vec<Complex32>; 2],
    out: [OverlapAdd; 2],
}

impl Recast {
    #[must_use]
    pub fn new() -> Self {
        // Under two Hann windows four overlapping frames sum to 1.5, and not to 2.
        let window = hann(SIZE).iter().map(|w| w * (2.0 / 1.5)).collect();
        Self {
            spectrum: vec![Complex32::default(); BINS],
            derived: vec![Complex32::default(); BINS],
            timbre: Timbre::new(),
            turns: vec![Turn::default(); BINS],
            was: vec![Turn::default(); BINS],
            late: [0.0; MAX_CURSORS],
            fft: Fft::new(SIZE),
            window,
            moved: std::array::from_fn(|_| vec![Complex32::default(); BINS]),
            out: Default::default(),
        }
    }

    pub fn reset(&mut self) {
        self.turns.fill(Turn::default());
        self.late = [0.0; MAX_CURSORS];
        self.out.iter_mut().for_each(OverlapAdd::reset);
    }

    #[inline(always)]
    pub fn pop(&mut self) -> [f32; 2] {
        self.out.each_mut().map(OverlapAdd::pop)
    }

    /// Move the frame in `spectrum`, whose harmonics are `root` bins apart. `part` tells what
    /// becomes of a peak at a place, in bins, and is asked from the lowest to the highest. The
    /// timbre `stays` where it is, or else goes with the tones. All of it stays as loud.
    pub fn frame(&mut self, root: f32, stays: bool, mut part: impl FnMut(f32) -> Move) {
        self.timbre.draw(&self.spectrum, root);
        std::mem::swap(&mut self.turns, &mut self.was);
        self.moved
            .iter_mut()
            .for_each(|m| m.fill(Complex32::default()));
        let mut stepped = [false; MAX_CURSORS];
        let (mut before, mut after) = (0.0, 0.0);
        let mut first = 0;
        let mut peak = self.peak_from(1);
        while let Some(bin) = peak {
            peak = self.peak_from(bin + 1);
            // Regions meet where it is quietest between their peaks.
            let end = peak.map_or(BINS, |next| {
                let quiet = (bin + 1..next).min_by(|a, b| {
                    let power = |k: usize| self.spectrum[k].norm_sqr();
                    power(*a).total_cmp(&power(*b))
                });
                quiet.unwrap_or(next)
            });
            let place = bin as f32 + self.offset(bin);
            let to = part(place);
            let by = place * (to.ratio - 1.0);
            let turn = self.turn(bin, place, root, by, &to, &mut stepped);
            self.turns[first..end].fill(turn);

            let spin = Complex32::from_polar(1.0, turn.phase);
            let whole = floor(by);
            let share = by - whole;
            // The phase is that in the middle of the frame, where odd bins are upside down.
            let spin = if whole as i32 % 2 == 0 { spin } else { -spin };
            for k in first..end {
                let lands = k as f32 + if stays { by } else { 0.0 };
                let change = self.timbre.at(lands * to.read) - self.timbre.at(k as f32);
                let gain = change.min(MOST).exp2();
                let v = self.spectrum[k];
                for (moved, side) in self.moved.iter_mut().zip(to.gain) {
                    let power = v.norm_sqr() * side * side;
                    before += power;
                    after += power * gain * gain;
                    let v = v * spin * (gain * side);
                    let at = k as i32 + whole as i32;
                    for (at, v) in [(at, v * (1.0 - share)), (at + 1, v * -share)] {
                        if let Some(bin) = usize::try_from(at).ok().and_then(|i| moved.get_mut(i)) {
                            *bin += v;
                        }
                    }
                }
            }
            first = end;
        }
        let level = if after > 0.0 {
            (before / after).sqrt().min(MOST.exp2())
        } else {
            1.0
        };
        for (moved, out) in self.moved.iter_mut().zip(&mut self.out) {
            for v in moved.iter_mut() {
                *v *= level;
            }
            out.add(self.fft.inverse(moved), &self.window);
        }
    }

    fn peak_from(&self, bin: usize) -> Option<usize> {
        let power = |k: usize| self.spectrum[k].norm_sqr();
        (bin.max(2)..BINS - 2).find(|&k| {
            let p = power(k);
            p > power(k - 1) && p >= power(k + 1) && p > power(k - 2) && p > power(k + 2)
        })
    }

    /// How far from `bin` the tone in it lies, in bins.
    fn offset(&self, bin: usize) -> f32 {
        let (v, d) = (self.spectrum[bin], self.derived[bin]);
        let offset = -(d * v.conj()).im / v.norm_sqr().max(f32::MIN_POSITIVE);
        offset.clamp(-1.0, 1.0)
    }

    /// The phase of a region that moves `by` bins, which goes on from that of the last frame.
    fn turn(
        &mut self,
        bin: usize,
        place: f32,
        root: f32,
        by: f32,
        to: &Move,
        stepped: &mut [bool; MAX_CURSORS],
    ) -> Turn {
        const SHARE: f32 = HOP as f32 / SIZE as f32;
        let was = self.was[bin];
        let mut phase = was.phase + PI * (was.by + by) * SHARE;
        if let Some(group) = to.group {
            let late = &mut self.late[group];
            if !std::mem::replace(&mut stepped[group], true) {
                let period = SIZE as f32 / root;
                *late += (to.ratio - 1.0) * HOP as f32;
                *late -= (*late / period).round() * period;
            }
            // Harmonics that drift apart turn the pulses of a voice into a blur. They are all
            // as late as the root, and each is led back to that.
            let multiple = (place / root).round();
            if multiple > 0.0 && (place / root - multiple).abs() < HARMONIC {
                let off = multiple * root * *late / SIZE as f32 - phase / TAU;
                phase += 0.3 * TAU * (off - off.round());
            }
        }
        Turn {
            by,
            phase: phase - (phase / TAU).round() * TAU,
        }
    }
}

impl Default for Recast {
    fn default() -> Self {
        Self::new()
    }
}
