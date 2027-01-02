//! Moves the tones of a sound and its timbre apart, without taking it to pieces.
//!
//! Tones move one by one, so that close ones stay apart. What they leave of the spectrum, the
//! breath and the noise, is cut into one region around each peak, which moves along with the
//! tone there. Both are then brought to the level that the timbre has where they land. Where nothing moves, the sound comes out as it went in.

use realfft::num_complex::Complex32;
use std::f32::consts::{PI, TAU};

use super::cursor::MAX_CURSORS;
use super::filter::floor;
use super::stft::{Fft, OVERLAP, OverlapAdd, hann};

/// Rounds of pulling the curve up to the peaks.
const ROUNDS: usize = 3;
/// No bin gets louder than this by moving along the curve: 24 dB, in octaves of amplitude.
const MOST: f32 = 4.0;
/// How far a tone may lie from a multiple of the root and still be one: 9 cents. The notes of a
/// chord have one root between them, and must not be drawn to its multiples.
const HARMONIC: f32 = 0.005;

/// Whether a tone `rank` times as high as a root belongs to it.
#[must_use]
pub fn is_harmonic(rank: f32) -> bool {
    let multiple = (rank + 0.5).floor();
    multiple > 0.0 && (rank - multiple).abs() < HARMONIC * multiple
}

/// Further away than this many bins a partial is too weak to disturb another.
pub const REACH: usize = 8;

/// A steady sine as the transform sees it.
#[derive(Clone, Copy, Debug)]
pub struct Sine {
    pub bin: usize,
    /// Its pitch, in bins.
    pub place: f32,
    pub amp: Complex32,
    /// What it has more of on the left than on the right, halved, like a side signal.
    pub side: Complex32,
    /// `sin(PI * place)`, which every bin needs.
    turn: f32,
}

impl Sine {
    #[must_use]
    pub fn new(bin: usize, place: f32) -> Self {
        Self {
            bin,
            place,
            amp: Complex32::default(),
            side: Complex32::default(),
            turn: (PI * place).sin(),
        }
    }

    /// The transform of a Hann window around `place`, in bin `k`. Its sign alternates from bin to
    /// bin.
    #[must_use]
    pub fn at(&self, k: usize) -> f32 {
        let u = k as f32 - self.place;
        let sign = if k.is_multiple_of(2) { 1.0 } else { -1.0 };
        if u.abs() < 1e-3 {
            sign
        } else if (u.abs() - 1.0).abs() < 1e-3 {
            0.5 * sign
        } else {
            -self.turn / (PI * u * (1.0 - u * u))
        }
    }
}

impl std::ops::Neg for Sine {
    type Output = Self;

    fn neg(self) -> Self {
        Self {
            amp: -self.amp,
            side: -self.side,
            ..self
        }
    }
}

/// How many turns a bin makes from one frame to the next.
const SHARE: f32 = 1.0 / OVERLAP as f32;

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
    /// The same for the side signal.
    pub width: [f32; 2],
}

/// A smooth curve over the harmonics, in octaves of amplitude. It is drawn over pairs of bins.
struct Timbre {
    fft: Fft,
    spectrum: Vec<Complex32>,
    cepstrum: Vec<f32>,
    flat: Vec<f32>,
    peaks: Vec<f32>,
    curve: Vec<f32>,
}

impl Timbre {
    fn new(size: usize) -> Self {
        let coarse = size / 2;
        let points = coarse / 2 + 1;
        Self {
            fft: Fft::new(coarse),
            spectrum: vec![Complex32::default(); points],
            cepstrum: vec![0.0; coarse],
            flat: vec![1.0; coarse],
            peaks: vec![0.0; points],
            curve: vec![0.0; points],
        }
    }

    /// Draw the curve over a spectrum whose harmonics are `root` bins apart. What is finer than
    /// they are is pitch and not timbre.
    fn draw(&mut self, spectrum: &[Complex32], root: f32) {
        let coarse = self.cepstrum.len();
        for (i, peak) in self.peaks.iter_mut().enumerate() {
            let near = &spectrum[(2 * i).saturating_sub(1)..=(2 * i + 1).min(spectrum.len() - 1)];
            let loudest = near.iter().fold(1e-12_f32, |m, v| m.max(v.norm_sqr()));
            *peak = 0.5 * loudest.log2();
        }
        self.curve.copy_from_slice(&self.peaks);
        let finest = (2.0 * coarse as f32 / root).clamp(4.0, (coarse / 2 - 1) as f32);
        for _ in 0..=ROUNDS {
            for ((to, v), peak) in self.spectrum.iter_mut().zip(&self.curve).zip(&self.peaks) {
                *to = Complex32::new(v.max(*peak), 0.0);
            }
            self.cepstrum
                .copy_from_slice(self.fft.inverse(&mut self.spectrum));
            for (i, v) in self.cepstrum.iter_mut().enumerate() {
                let fine = i.min(coarse - i) as f32 / finest;
                *v *= if fine < 1.0 {
                    (0.5 + 0.5 * (PI * fine).cos()) / coarse as f32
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
        let last = self.curve.len() - 1;
        let place = (place * 0.5).clamp(0.0, last as f32);
        let i = (place as usize).min(last - 1);
        self.curve[i] + (self.curve[i + 1] - self.curve[i]) * (place - i as f32)
    }
}

/// How a bin was last moved: by how many bins, and the phase this has come to.
#[derive(Clone, Copy, Default)]
struct Turn {
    by: f32,
    phase: f32,
}

/// A tone that moved, and for how many frames it has been out of sight.
#[derive(Clone, Copy)]
struct Tone {
    place: f32,
    turn: Turn,
    lost: u8,
}

/// Frames for which a tone is remembered: two close ones hide each other now and then.
const MEMORY: u8 = 3;

pub struct Recast {
    size: usize,
    bins: usize,
    /// Copies of a frame's transform, under the Hann window and under its derivative.
    pub spectrum: Vec<Complex32>,
    pub derived: Vec<Complex32>,
    timbre: Timbre,
    sine_at: Vec<Option<Sine>>,
    /// From the lowest to the highest: those of this frame, and of the one before.
    tones: Vec<Tone>,
    were: Vec<Tone>,
    /// The phase of each bin, for what comes up in a place without a tone.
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
    /// For frames of `size` samples.
    #[must_use]
    pub fn new(size: usize) -> Self {
        let bins = size / 2 + 1;
        // More than there can be centres of regions, with those remembered.
        let tones = 2 * bins;
        // Under two Hann windows four overlapping frames sum to 1.5, and not to 2.
        let window = hann(size).iter().map(|w| w * (2.0 / 1.5)).collect();
        Self {
            size,
            bins,
            spectrum: vec![Complex32::default(); bins],
            derived: vec![Complex32::default(); bins],
            timbre: Timbre::new(size),
            sine_at: vec![None; bins],
            tones: Vec::with_capacity(tones),
            were: Vec::with_capacity(tones),
            turns: vec![Turn::default(); bins],
            was: vec![Turn::default(); bins],
            late: [0.0; MAX_CURSORS],
            fft: Fft::new(size),
            window,
            moved: std::array::from_fn(|_| vec![Complex32::default(); bins]),
            out: [0, 1].map(|_| OverlapAdd::new(size)),
        }
    }

    pub fn reset(&mut self) {
        self.turns.fill(Turn::default());
        self.tones.clear();
        self.late = [0.0; MAX_CURSORS];
        self.out.iter_mut().for_each(OverlapAdd::reset);
    }

    #[inline(always)]
    pub fn pop(&mut self) -> [f32; 2] {
        self.out.each_mut().map(OverlapAdd::pop)
    }

    /// Move the frame in `spectrum`, whose harmonics are `root` bins apart. It consists of
    /// `sines` and of `rest`, and its side signal of theirs and of `wide`, which is empty if the
    /// sound is mono. `part` tells what becomes of a peak at a place, in bins, and is
    /// asked from the lowest to the highest. The timbre `stays` where it is, or else goes with
    /// the tones. All of it stays as loud.
    pub fn frame(
        &mut self,
        sines: &[Sine],
        rest: &[Complex32],
        wide: &[Complex32],
        root: f32,
        stays: bool,
        mut part: impl FnMut(f32) -> Move,
    ) {
        self.timbre.draw(&self.spectrum, root);
        std::mem::swap(&mut self.turns, &mut self.was);
        std::mem::swap(&mut self.tones, &mut self.were);
        self.tones.clear();
        for moved in &mut self.moved {
            moved.fill(Complex32::default());
        }
        self.sine_at.fill(None);
        for sine in sines {
            self.sine_at[sine.bin] = Some(*sine);
        }
        let mut stepped = [false; MAX_CURSORS];
        let (mut before, mut after) = (0.0, 0.0);
        let mut first = 0;
        let mut peak = self.peak_from(1);
        while let Some(bin) = peak {
            peak = self.peak_from(bin + 1);
            // Regions meet where it is quietest between their peaks.
            let end = peak.map_or(self.bins, |next| {
                let quiet = (bin + 1..next).min_by(|a, b| {
                    let power = |k: usize| self.spectrum[k].norm_sqr();
                    power(*a).total_cmp(&power(*b))
                });
                quiet.unwrap_or(next)
            });
            let sine = self.sine_at[bin];
            let place = sine.map_or_else(|| bin as f32 + self.offset(bin), |s| s.place);
            let to = part(place);
            let by = place * (to.ratio - 1.0);
            let turn = self.turn(bin, place, root, by, &to, &mut stepped);
            self.turns[first..end].fill(turn);
            self.tones.push(Tone {
                place,
                turn,
                lost: 0,
            });
            let spin = Complex32::from_polar(1.0, turn.phase);
            let gain_at = |place: f32| {
                let lands = place + if stays { by } else { 0.0 };
                let change = self.timbre.at(lands * to.read) - self.timbre.at(place);
                change.min(MOST).exp2()
            };
            let sides = to.gain[0] * to.gain[0] + to.gain[1] * to.gain[1];

            if let Some(sine) = sine {
                let gain = gain_at(place);
                // The bins of a Hann window's lobe have 1.5 times the power of its middle.
                let power = 1.5 * sine.amp.norm_sqr() * sides;
                before += power;
                after += power * gain * gain;
                let lands = place + by;
                if lands > 0.0 && lands < (self.bins - 1) as f32 {
                    let moved = Sine {
                        amp: sine.amp * spin * gain,
                        side: sine.side * spin * gain,
                        ..Sine::new((bin as f32 + by + 0.5).max(0.0) as usize, lands)
                    };
                    let (low, high) = (moved.bin.saturating_sub(REACH), moved.bin + REACH);
                    for k in low..=high.min(self.bins - 1) {
                        let shape = moved.at(k);
                        for (ear, out) in self.moved.iter_mut().enumerate() {
                            out[k] +=
                                (moved.amp * to.gain[ear] + moved.side * to.width[ear]) * shape;
                        }
                    }
                }
            }

            let whole = floor(by);
            let share = by - whole;
            // The phase is that in the middle of the frame, where odd bins are upside down.
            let spin = if whole as i32 % 2 == 0 { spin } else { -spin };
            for (k, v) in rest.iter().enumerate().take(end).skip(first) {
                let gain = gain_at(k as f32);
                let power = v.norm_sqr() * sides;
                before += power;
                after += power * gain * gain;
                let turned = spin * gain;
                let side = wide.get(k).copied().unwrap_or_default();
                let at = k as i32 + whole as i32;
                for (at, share) in [(at, 1.0 - share), (at + 1, -share)] {
                    let Some(at) = usize::try_from(at).ok().filter(|at| *at < self.bins) else {
                        continue;
                    };
                    for (ear, moved) in self.moved.iter_mut().enumerate() {
                        moved[at] += (v * to.gain[ear] + side * to.width[ear]) * turned * share;
                    }
                }
            }
            first = end;
        }
        self.remember();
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

    /// The next bin with a sine, or else a peak.
    fn peak_from(&self, bin: usize) -> Option<usize> {
        let power = |k: usize| self.spectrum[k].norm_sqr();
        (bin.max(2)..self.bins - 2).find(|&k| {
            let p = power(k);
            self.sine_at[k].is_some()
                || p > power(k - 1) && p >= power(k + 1) && p > power(k - 2) && p > power(k + 2)
        })
    }

    /// How far from `bin` the tone in it lies, in bins.
    fn offset(&self, bin: usize) -> f32 {
        let (v, d) = (self.spectrum[bin], self.derived[bin]);
        let offset = -(d * v.conj()).im / v.norm_sqr().max(f32::MIN_POSITIVE);
        offset.clamp(-1.0, 1.0)
    }

    /// Keep the tones that were there and are not now, and let their phase run on.
    fn remember(&mut self) {
        for were in &self.were {
            let is_lost = were.lost < MEMORY && self.tones.len() < self.tones.capacity();
            if is_lost && nearest(&self.tones, were.place).is_none() {
                let turn = Turn {
                    phase: were.turn.phase + TAU * were.turn.by * SHARE,
                    ..were.turn
                };
                let at = self.tones.partition_point(|t| t.place < were.place);
                self.tones.insert(
                    at,
                    Tone {
                        turn,
                        lost: were.lost + 1,
                        ..*were
                    },
                );
            }
        }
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
        let was = nearest(&self.were, place).map_or(self.was[bin], |t| t.turn);
        let mut phase = was.phase + PI * (was.by + by) * SHARE;
        if let Some(group) = to.group {
            let late = &mut self.late[group];
            if !std::mem::replace(&mut stepped[group], true) {
                let period = self.size as f32 / root;
                *late += (to.ratio - 1.0) * (self.size / OVERLAP) as f32;
                *late -= (*late / period).round() * period;
            }
            // Harmonics that drift apart turn the pulses of a voice into a blur. They are all
            // as late as the root, and each is led back to that.
            if is_harmonic(place / root) {
                let multiple = (place / root).round();
                let off = multiple * root * *late / self.size as f32 - phase / TAU;
                phase += 0.3 * TAU * (off - off.round());
            }
        }
        Turn {
            by,
            phase: phase - (phase / TAU).round() * TAU,
        }
    }
}

/// The tone within half a bin of `place`.
fn nearest(tones: &[Tone], place: f32) -> Option<&Tone> {
    let at = tones.partition_point(|t| t.place < place);
    let off = |t: &&Tone| (t.place - place).abs();
    tones[at.saturating_sub(1)..(at + 1).min(tones.len())]
        .iter()
        .min_by(|a, b| off(a).total_cmp(&off(b)))
        .filter(|t| off(t) < 0.5)
}
