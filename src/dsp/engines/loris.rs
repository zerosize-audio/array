//! LORIS: bandwidth-enhanced oscillators (Fitz and Haken).
//!
//! Each is a carrier whose amplitude is modulated by low-passed noise, which spreads a partial
//! into a band of noise around its pitch. GEN tunes sixteen of them with the cursors and lets
//! the input drive their levels, without latency. MORPH takes pitch, level and noise of up to
//! [`MAX_PARTIALS`] partials from the input and the side input, and moves between the two. Its
//! cursors share the partials, which are dealt out to them in turn. Between the two halves the
//! partials can be held, smeared over time, thinned out and stretched apart. A curve through
//! their levels, the timbre, can move without them or stay where it is when they move. For that
//! the partials only say what goes where: [`Recast`] moves the input itself, unless SMEAR,
//! SHAPE, a second input or a frozen cursor ask for oscillators.
//!
//! The oscillators run in banks of sixteen. Where the processor has AVX2, the same code runs in
//! a second build that computes eight of them at once, with the same result to the last bit.

use realfft::num_complex::Complex32;
use std::f32::consts::TAU;

use super::{Context, Frame, Process, Stereo};
use crate::dsp::cursor::{Lanes, MAX_CURSORS, Rng, SUB_BLOCK, SimdLanes};
use crate::dsp::filter::{DcBlock, Glide, Ramp, Svf, floor, one_pole, sin_turns, svf_g};
use crate::dsp::recast::{Move, REACH, Recast, Sine, is_harmonic};
use crate::dsp::spec::{Engine, knob::loris as k};
use crate::dsp::stft::{Fft, History, OVERLAP, hann, size};

const N: usize = MAX_CURSORS;
const E: Engine = Engine::Loris;
/// What MORPH can follow at once.
const MAX_PARTIALS: usize = 128;
/// Oscillators that the widest vector unit in use computes at once.
const WIDE: usize = 8;
const BANKS: usize = MAX_PARTIALS / N;
/// The steps of PARTIALS. With the first, every cursor has one partial of its own.
const COUNTS: [usize; 4] = [N, 32, 64, MAX_PARTIALS];
/// Bandwidth of the modulating noise.
const NOISE_HZ: f32 = 500.0;
/// The same for a pure partial among many, where a wide band would fill the gaps between them.
const NARROW_HZ: f32 = 60.0;
/// Brings typical band levels up to a gain near 1.
const FOLLOW_MAKEUP: f32 = 4.0;
/// How loud a tone is that does not follow: about as loud as a programme.
const DRONE: f32 = 0.18;
/// How readily a tone steps back. At normal level, a band that is heard takes some 10 dB.
const DUCK: f32 = 30.0;
/// The length of the shortest pulse. Above its bandwidth of some 17 kHz it has next to nothing
/// that could fold, and it is as long at every sample rate.
const PULSE_SECONDS: f32 = 1.5e-4;
/// The widest pulse, which is about as bright as a triangle, and the narrowest. Shares of a turn.
const PULSE_SHARE: [f32; 2] = [0.4, 0.05];
/// Partials quieter than this are not tracked.
const FLOOR: f32 = 1e-4;
/// Oscillators quieter than this rest.
const SILENCE: f32 = 1e-7;
/// How far a partial may move between two frames and still be the same one: 1.5 semitones.
const SAME_PARTIAL: f32 = 1.090_508;

/// KEEP's LOUD and QUIET part at 20 dB below the loudest partial. A partial between these two
/// belongs to both in part, so that none flickers.
const QUIET: f32 = 0.07;
const LOUD: f32 = 0.14;

/// Partials of one frame, one per lane.
#[derive(Clone, Copy, Debug)]
struct Partials {
    hz: Lanes<MAX_PARTIALS>,
    amp: Lanes<MAX_PARTIALS>,
    noise: Lanes<MAX_PARTIALS>,
    /// How much louder each is on the left and on the right than in the middle.
    sides: [Lanes<MAX_PARTIALS>; 2],
}

impl Default for Partials {
    fn default() -> Self {
        Self {
            hz: Lanes::splat(100.0),
            amp: Lanes::ZERO,
            noise: Lanes::ZERO,
            sides: [Lanes::splat(1.0); 2],
        }
    }
}

/// One partial.
#[derive(Clone, Copy, Debug, Default)]
struct Partial {
    hz: f32,
    amp: f32,
    noise: f32,
    sides: Stereo,
}

impl Partials {
    fn put(&mut self, lane: usize, p: Partial) {
        (self.hz[lane], self.amp[lane], self.noise[lane]) = (p.hz, p.amp, p.noise);
        (self.sides[0][lane], self.sides[1][lane]) = p.sides.into();
    }
}

/// From a bin's magnitude to a sine's amplitude: a Hann window halves it, a real transform splits
/// it again. To be divided by the size.
const SCALE: f32 = 4.0;
/// The least peaks to look at, however few partials play.
const SEEN: usize = 32;
/// Rounds of measuring close partials against each other.
const SWEEPS: usize = 3;
/// What is nearly gone in the middle does not get louder than this on a side.
const WIDEST: f32 = 2.0;

/// Finds the strongest partials of a stream and keeps each on its lane while it lasts.
struct Tracker {
    size: usize,
    history: History,
    spectrum: Vec<Complex32>,
    /// The side signal, half the difference of the channels, and what the partials leave of its
    /// spectrum.
    side: History,
    wide: Vec<Complex32>,
    /// For how many more samples the side signal has something in it.
    wide_for: usize,
    /// The same frame under the window's derivative: its ratio to `spectrum` tells how far a
    /// partial lies from the bin it peaks in.
    derived: Vec<Complex32>,
    power: Vec<f32>,
    now: Partials,
    /// The lanes that sound, from the lowest to the highest partial, then the silent ones.
    order: [usize; MAX_PARTIALS],
    sounding: usize,
    /// How much each partial strayed in pitch since the frame before, from 0 for a steady tone
    /// to 1 for noise, and for one that is new.
    stray: Lanes<MAX_PARTIALS>,
    /// The pitch whose multiples the partials are, as far as they have one.
    root: f32,
    /// Every sine of the last frame, loud or not. `spectrum` holds what they leave.
    sines: Vec<Sine>,
}

impl Tracker {
    fn new(size: usize) -> Self {
        let bins = size / 2 + 1;
        Self {
            size,
            history: History::new(size),
            spectrum: vec![Complex32::default(); bins],
            side: History::new(size),
            wide: vec![Complex32::default(); bins],
            wide_for: 0,
            derived: vec![Complex32::default(); bins],
            power: vec![0.0; bins],
            now: Partials::default(),
            order: std::array::from_fn(|i| i),
            sounding: 0,
            stray: Lanes::splat(1.0),
            root: 100.0,
            sines: Vec::with_capacity(MAX_PARTIALS),
        }
    }

    fn reset(&mut self) {
        self.history.reset();
        self.side.reset();
        self.wide_for = 0;
        self.now = Partials::default();
        self.sort();
    }

    #[inline(always)]
    fn push(&mut self, x: Stereo) {
        self.history.push(0.5 * (x[0] + x[1]));
        let side = 0.5 * (x[0] - x[1]);
        self.side.push(side);
        self.wide_for = if side == 0.0 {
            self.wide_for.saturating_sub(1)
        } else {
            self.size
        };
    }

    fn sort(&mut self) {
        let now = &self.now;
        let key = |i: &usize| {
            if now.amp[*i] > 0.0 {
                now.hz[*i]
            } else {
                f32::MAX
            }
        };
        self.order = std::array::from_fn(|i| i);
        // The lane settles ties, so that silent ones stay in order.
        self.order
            .sort_unstable_by(|a, b| key(a).total_cmp(&key(b)).then(a.cmp(b)));
        self.sounding = now.amp.0.iter().filter(|a| **a > 0.0).count();
    }

    /// The lane of the last frame's partial that is nearest to `hz`, if it is near enough to be
    /// the same one and not `taken`.
    fn nearest(&self, hz: f32, taken: &[bool; MAX_PARTIALS]) -> Option<usize> {
        let sounding = &self.order[..self.sounding];
        let (below, above) = sounding.split_at(sounding.partition_point(|&i| self.now.hz[i] < hz));
        let free = |i: &&usize| !taken[**i];
        let down = below
            .iter()
            .rev()
            .find(free)
            .map(|&i| (i, hz / self.now.hz[i]));
        let up = above.iter().find(free).map(|&i| (i, self.now.hz[i] / hz));
        down.into_iter()
            .chain(up)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .filter(|(_, ratio)| *ratio < SAME_PARTIAL)
            .map(|(i, _)| i)
    }

    /// How far from `bin` the partial in it lies, in bins.
    fn offset(&self, bin: usize) -> f32 {
        let (v, d) = (self.spectrum[bin], self.derived[bin]);
        let offset = -(d * v.conj()).im / v.norm_sqr().max(f32::MIN_POSITIVE);
        offset.clamp(-1.0, 1.0)
    }

    /// Add a sine to both spectra, or take it away.
    fn add(&mut self, sine: Sine) {
        let first = sine.bin.saturating_sub(REACH);
        for k in first..=(sine.bin + REACH).min(self.spectrum.len() - 1) {
            let v = sine.amp * sine.at(k);
            self.spectrum[k] += v;
            // Under the window's derivative: the same, times `i` and the distance.
            let u = k as f32 - sine.place;
            self.derived[k] += Complex32::new(-v.im * u, v.re * u);
        }
    }

    /// Lay a steady sine over what is in `bin` and two bins on either side. Returns it with the
    /// power of its shape and that of the bins.
    fn fit(&self, bin: usize) -> (Sine, f32, f32) {
        let mut sine = Sine::new(bin, bin as f32 + self.offset(bin));
        let (mut dot, mut shape, mut power) = (Complex32::default(), 0.0, 0.0);
        for k in bin - 2..=(bin + 2).min(self.spectrum.len() - 1) {
            let w = sine.at(k);
            dot += self.spectrum[k] * w;
            shape += w * w;
            power += self.spectrum[k].norm_sqr();
        }
        sine.amp = dot / shape;
        (sine, shape, power)
    }

    /// Find the same sines in the side signal, and take them out of it.
    fn widen(&mut self, sines: &mut [Sine]) {
        // Each is measured twice, the second time without its neighbours.
        for _ in 0..2 {
            for sine in &mut *sines {
                let (mut dot, mut shape) = (Complex32::default(), 0.0);
                for k in sine.bin - 2..=(sine.bin + 2).min(self.wide.len() - 1) {
                    let w = sine.at(k);
                    dot += self.wide[k] * w;
                    shape += w * w;
                }
                let more = dot / shape;
                sine.side += more;
                let first = sine.bin.saturating_sub(REACH);
                for k in first..=(sine.bin + REACH).min(self.wide.len() - 1) {
                    self.wide[k] -= more * sine.at(k);
                }
            }
        }
    }

    /// Measure the partials that peak in `bins`, the strongest first, which may be close to each
    /// other. Each is measured with the others taken out of the spectrum, over and over, because
    /// at first those are known badly too.
    fn resolve(&mut self, bins: &[(f32, usize)], sr: f32) -> [Partial; MAX_PARTIALS] {
        let mut sines = [Sine::new(0, 0.0); MAX_PARTIALS];
        let mut out = [Partial::default(); MAX_PARTIALS];
        for sweep in 0..SWEEPS {
            for (i, &(_, bin)) in bins.iter().enumerate() {
                if sweep > 0 {
                    self.add(sines[i]);
                }
                let (sine, shape, power) = self.fit(bin);
                self.add(-sine);
                sines[i] = sine;
                let rest = 1.0 - sine.amp.norm_sqr() * shape / power.max(f32::MIN_POSITIVE);
                out[i] = Partial {
                    hz: sine.place * sr / self.size as f32,
                    amp: (power / shape).sqrt() * SCALE / self.size as f32,
                    noise: rest.clamp(0.0, 1.0),
                    sides: [1.0; 2],
                };
            }
        }
        if self.wide_for > 0 {
            self.widen(&mut sines[..bins.len()]);
            for (sine, partial) in sines.iter().zip(&mut out[..bins.len()]) {
                let middle = sine.amp.norm().max(f32::MIN_POSITIVE);
                partial.sides = [sine.amp + sine.side, sine.amp - sine.side]
                    .map(|v| (v.norm() / middle).min(WIDEST));
            }
        }
        // Next to a much stronger one it is what the fit left of that.
        let sines = &sines[..bins.len()];
        self.sines.clear();
        self.sines.extend_from_slice(sines);
        for (sine, partial) in sines.iter().zip(&mut out) {
            let hides = |o: &Sine| {
                (o.place - sine.place).abs() < 4.0 && o.amp.norm() * 0.1 > sine.amp.norm()
            };
            if sines.iter().any(hides) {
                partial.amp = 0.0;
            }
        }
        out
    }

    /// Find the pitch that explains the partials best: most of them are multiples of it, and it
    /// has few multiples that are missing.
    fn find_root(&mut self) {
        const MULTIPLES: f32 = 20.0;
        let sounding = &self.order[..self.sounding];
        let mut loudest = [(0.0_f32, 0.0_f32); 6];
        for &i in sounding {
            if self.now.amp[i] > loudest[5].0 {
                loudest[5] = (self.now.amp[i], self.now.hz[i]);
                loudest.sort_unstable_by(|a, b| b.0.total_cmp(&a.0));
            }
        }
        let mut best = (0.0, self.root);
        for (_, hz) in loudest.into_iter().take_while(|l| l.0 > 0.0) {
            for part in 1..=8_u8 {
                let root = hz / f32::from(part);
                if root < 30.0 {
                    break;
                }
                let (mut fits, mut all, mut met) = (0.0, 0.0, 0_u32);
                // For the mean of what each partial makes of the pitch.
                let (mut sum, mut weight) = (0.0, 0.0);
                for &i in sounding {
                    let w = self.now.amp[i].sqrt();
                    all += w;
                    let ratio = self.now.hz[i] / root;
                    let n = floor(ratio + 0.5);
                    let fit = w * (1.0 - 8.0 * (ratio - n).abs());
                    if fit > 0.0 && (1.0..=MULTIPLES).contains(&n) {
                        fits += fit;
                        met |= 1 << n as u32;
                        (sum, weight) = (sum + fit * self.now.hz[i] / n, weight + fit);
                    }
                }
                let Some(highest) = met.checked_ilog2() else {
                    continue;
                };
                let filled = met.count_ones() as f32 / highest as f32;
                // The last one wins when in doubt.
                let stays = if (root / self.root - 1.0).abs() < 0.03 {
                    1.1
                } else {
                    1.0
                };
                let score = fits / all * filled.sqrt() * stays;
                if score > best.0 {
                    best = (score, sum / weight);
                }
            }
        }
        self.root = best.1;
    }

    /// Whether the partials are the harmonics of one pitch and not those of a chord.
    fn is_one_pitch(&self) -> bool {
        let (mut fits, mut all) = (0.0, 0.0);
        for &i in &self.order[..self.sounding] {
            let power = self.now.amp[i] * self.now.amp[i];
            all += power;
            if is_harmonic(self.now.hz[i] / self.root) {
                fits += power;
            }
        }
        fits > 0.9 * all
    }

    /// Follow up to `count` partials. New ones take the lanes that are quietest in `ringing`.
    /// `copy` gets the frame's transform.
    #[expect(
        clippy::too_many_arguments,
        reason = "what the two trackers share is lent to them"
    )]
    fn analyse(
        &mut self,
        fft: &mut Fft,
        window: &[f32],
        derivative: &[f32],
        sr: f32,
        count: usize,
        ringing: &Lanes<MAX_PARTIALS>,
        copy: Option<&mut Recast>,
    ) {
        fft.forward(self.history.iter(), window, &mut self.spectrum);
        fft.forward(self.history.iter(), derivative, &mut self.derived);
        if self.wide_for > 0 {
            fft.forward(self.side.iter(), window, &mut self.wide);
        }
        if let Some(copy) = copy {
            copy.spectrum.copy_from_slice(&self.spectrum);
            copy.derived.copy_from_slice(&self.derived);
        }
        for (p, v) in self.power.iter_mut().zip(&self.spectrum) {
            *p = v.norm_sqr();
        }
        // The side of a strong partial has peaks too, which are told apart later. They must not
        // take the place of a partial.
        let seen = count.max(SEEN);
        // The strongest local maxima, by insertion into a short sorted list.
        let mut peaks = [(0.0_f32, 0_usize); MAX_PARTIALS];
        let mut found = 0;
        for (i, p) in self.power.array_windows::<5>().enumerate() {
            let is_peak = p[2] > p[1] && p[2] >= p[3] && p[2] > 0.1 * p[0] && p[2] > 0.1 * p[4];
            if !is_peak || (found == seen && p[2] <= peaks[seen - 1].0) {
                continue;
            }
            let at = peaks[..found].partition_point(|q| q.0 > p[2]);
            found = (found + 1).min(seen);
            peaks[at..found].rotate_right(1);
            peaks[at] = (p[2], i + 2);
        }

        let mut taken = [false; MAX_PARTIALS];
        // A lane beyond the count ends here.
        taken[count..].fill(true);
        let mut next = Partials {
            amp: Lanes::ZERO,
            ..self.now
        };
        self.stray = Lanes::splat(1.0);
        let mut fresh = [Partial::default(); MAX_PARTIALS];
        let mut unmatched = 0;
        let audible = (FLOOR * self.size as f32 / SCALE).powi(2);
        let found = peaks[..found].partition_point(|p| p.0 >= audible);
        let partials = self.resolve(&peaks[..found], sr);
        let real = partials[..found].iter().filter(|p| p.amp > 0.0);
        for &Partial {
            hz,
            mut amp,
            mut noise,
            mut sides,
        } in real.take(count)
        {
            let lane = self.nearest(hz, &taken);
            if let Some(lane) = lane {
                // One frame cannot tell noise from an attack, a decay or a close neighbour:
                // all of them bend the lobe. Two can, because only noise wanders.
                let bins = (hz - self.now.hz[lane]).abs() * self.size as f32 / sr;
                self.stray[lane] = ((bins - 0.1) / 0.4).clamp(0.0, 1.0);
                // What does not fit a steady tone belongs to something else.
                amp *= (1.0 - noise * (1.0 - self.stray[lane])).sqrt();
                noise *= self.stray[lane];
                // Its place between the sides moves slowly, because noise shifts it a little.
                for (side, was) in sides.iter_mut().zip(&self.now.sides) {
                    *side = 0.5 * (*side + was[lane]);
                }
            }
            // The fit passes some of any noise for a tone.
            noise = (noise * 2.0).min(1.0);
            // An oscillator with noise `b` has 1 + b times the power of a pure one.
            let partial = Partial {
                hz,
                amp: amp / (1.0 + noise).sqrt(),
                noise,
                sides,
            };
            if let Some(lane) = lane {
                taken[lane] = true;
                next.put(lane, partial);
            } else {
                fresh[unmatched] = partial;
                unmatched += 1;
            }
        }
        // New partials take lanes that are silent; a lane still fading out waits a frame.
        let mut silent = [0; MAX_PARTIALS];
        let mut free = 0;
        for lane in (0..count).filter(|&i| !taken[i] && self.now.amp[i] == 0.0) {
            silent[free] = lane;
            free += 1;
        }
        silent[..free].sort_unstable_by(|a, b| ringing[*a].total_cmp(&ringing[*b]).then(a.cmp(b)));
        for (partial, lane) in fresh[..unmatched].iter().zip(&silent[..free]) {
            next.put(*lane, *partial);
        }
        self.now = next;
        self.sort();
        self.find_root();
    }
}

/// What the knobs and cursors ask of a frame's partials.
struct Wish {
    count: usize,
    morph: f32,
    stretch: f32,
    /// The time constant of SMEAR, in seconds.
    smear: f32,
    keep: usize,
    /// The lanes whose cursors are frozen.
    held: [bool; MAX_PARTIALS],
}

/// How much of a partial KEEP leaves: one that is the `rank`th multiple of the root, and `level`
/// times as loud as the loudest.
fn kept(keep: usize, rank: f32, level: f32) -> f32 {
    let is_odd = floor(rank + 0.5) % 2.0 == 1.0;
    let loud = ((level - QUIET) / (LOUD - QUIET)).clamp(0.0, 1.0);
    match keep {
        1 => f32::from(is_odd),
        2 => f32::from(!is_odd),
        3 => loud,
        4 => 1.0 - loud,
        _ => 1.0,
    }
}

/// Points of the timbre's curve, a semitone apart from 20 Hz on.
const POINTS: usize = 128;
/// No partial gets louder than this by moving along the curve: 24 dB, in octaves of amplitude.
const MOST: f32 = 4.0;

/// Where a pitch lies on the curve.
fn place(hz: f32) -> f32 {
    (hz / 20.0).log2() * 12.0
}

/// How loud a frame is at every pitch, whether or not a partial is there.
#[derive(Clone, Copy)]
struct Timbre {
    /// In octaves of amplitude.
    curve: [f32; POINTS],
    /// Where each partial was found, and the curve there.
    found: Lanes<MAX_PARTIALS>,
    level: Lanes<MAX_PARTIALS>,
    /// Where it plays when its cursor leaves it alone.
    plays: Lanes<MAX_PARTIALS>,
}

impl Default for Timbre {
    fn default() -> Self {
        Self {
            curve: [0.0; POINTS],
            found: Lanes::ZERO,
            level: Lanes::ZERO,
            plays: Lanes::ZERO,
        }
    }
}

impl Timbre {
    fn at(&self, place: f32) -> f32 {
        let place = place.clamp(0.0, (POINTS - 1) as f32);
        let i = (place as usize).min(POINTS - 2);
        self.curve[i] + (self.curve[i + 1] - self.curve[i]) * (place - i as f32)
    }

    /// How much louder partial `p` is, in octaves, where the curve is `down` semitones further
    /// on. `moved` is how far its cursor moves it, if the curve stays behind.
    fn change(&self, p: usize, down: f32, moved: Option<f32>) -> f32 {
        let from = moved.map_or(self.found[p], |by| self.plays[p] + by);
        (self.at(from - down) - self.level[p]).min(MOST)
    }

    /// Lay the curve over `found`, whose harmonics are `root` apart and which play at `plays`.
    fn draw(&mut self, found: &Partials, plays: &Lanes<MAX_PARTIALS>, root: f32) {
        let mut tones = [(0.0_f32, 0.0_f32); MAX_PARTIALS];
        let mut count = 0;
        for (hz, amp) in found.hz.0.iter().zip(&found.amp.0) {
            if *amp > 0.0 {
                tones[count] = (*hz, *amp);
                count += 1;
            }
        }
        let tones = &mut tones[..count];
        if tones.is_empty() {
            return;
        }
        tones.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        // What lies between two harmonics must not dent the curve: each tone counts as loud as
        // the loudest nearby.
        let level = |i: usize| {
            let near = |t: &&(f32, f32)| (t.0 - tones[i].0).abs() < 0.6 * root;
            let below = tones[..i].iter().rev().take_while(near);
            let above = tones[i..].iter().take_while(near);
            let loudest = below.chain(above).fold(0.0_f32, |m, t| m.max(t.1));
            (place(tones[i].0), loudest.log2())
        };
        let mut low = level(0);
        let mut high = low;
        let mut next = 1;
        for (i, v) in self.curve.iter_mut().enumerate() {
            let at = i as f32;
            while high.0 <= at && next < tones.len() {
                (low, high) = (high, level(next));
                next += 1;
            }
            *v = if at <= low.0 {
                low.1
            } else if at < high.0 {
                low.1 + (high.1 - low.1) * (at - low.0) / (high.0 - low.0)
            } else {
                // Above the highest it falls by 24 dB an octave.
                high.1 - (at - high.0) * (4.0 / 12.0)
            };
        }
        for p in 0..MAX_PARTIALS {
            if found.amp[p] > 0.0 {
                self.found[p] = place(found.hz[p]);
                self.level[p] = self.at(self.found[p]);
                self.plays[p] = place(plays[p]);
            }
        }
    }
}

/// The analysis half of MORPH.
struct Analysis {
    /// Samples from one frame to the next.
    hop: usize,
    fft: Fft,
    window: Vec<f32>,
    derivative: Vec<f32>,
    main: Tracker,
    side: Tracker,
    fill: usize,
    /// The partials of both as SMEAR and FREEZE leave them.
    found: Partials,
    /// Which multiple of the root each of them is.
    rank: Lanes<MAX_PARTIALS>,
    was_held: [bool; MAX_PARTIALS],
    /// Results wait one hop here, so that with the frame's own delay and the glide to them the
    /// output is late by exactly the reported latency.
    waiting: Partials,
    heading: Partials,
    leaving: Partials,
    /// The timbre of each of these three.
    timbre: [Timbre; 3],
}

impl Analysis {
    fn new(size: usize) -> Self {
        Self {
            hop: size / OVERLAP,
            fft: Fft::new(size),
            window: hann(size),
            derivative: (0..size)
                .map(|i| 0.5 * (TAU * i as f32 / size as f32).sin())
                .collect(),
            main: Tracker::new(size),
            side: Tracker::new(size),
            fill: 0,
            found: Partials::default(),
            rank: Lanes::splat(1.0),
            was_held: [false; MAX_PARTIALS],
            waiting: Partials::default(),
            heading: Partials::default(),
            leaving: Partials::default(),
            timbre: [Timbre::default(); 3],
        }
    }

    fn reset(&mut self) {
        self.main.reset();
        self.side.reset();
        self.fill = 0;
        (self.waiting, self.heading, self.leaving) = Default::default();
        self.timbre = [Timbre::default(); 3];
        self.found = Partials::default();
        self.was_held.fill(false);
    }

    /// A frame is complete: find its partials, and head for those of the frame before.
    /// `copy` gets the transform of the main input.
    fn advance(&mut self, wish: &Wish, sr: f32, mut copy: Option<&mut Recast>) {
        let before = self.main.now.amp;
        for (tracker, ringing) in [
            (&mut self.main, &self.found.amp),
            (&mut self.side, &Lanes::ZERO),
        ] {
            tracker.analyse(
                &mut self.fft,
                &self.window,
                &self.derivative,
                sr,
                wish.count,
                ringing,
                copy.take(),
            );
        }
        self.leaving = self.heading;
        self.heading = self.waiting;
        self.timbre.rotate_right(1);
        // By now it is known whether a partial that was new a frame ago is a tone. Without this
        // every attack would begin with a burst of noise.
        for p in 0..MAX_PARTIALS {
            if !self.was_held[p] {
                self.heading.noise[p] *= self.main.stray[p];
            }
        }
        // Partials pair up in order of pitch: the lowest of one turns into the lowest of the
        // other. One without a partner fades where it is.
        let (mine, other) = (&self.main, &self.side);
        let mut next = Partials::default();
        let mut rank = Lanes::ZERO;
        for (&m, &s) in mine.order.iter().zip(&other.order) {
            let (am, asd) = (mine.now.amp[m], other.now.amp[s]);
            let (hm, hs) = (mine.now.hz[m], other.now.hz[s]);
            let between = |a: f32, b: f32| match (am > 0.0, asd > 0.0) {
                (true, true) => a * (b / a).powf(wish.morph),
                (false, true) => b,
                _ => a,
            };
            let mix = |a: f32, b: f32| a + (b - a) * wish.morph;
            let noise = mix(mine.now.noise[m], other.now.noise[s]);
            let sides = [0, 1].map(|ear| {
                let (a, b) = (mine.now.sides[ear][m], other.now.sides[ear][s]);
                match (am > 0.0, asd > 0.0) {
                    (true, true) => mix(a, b),
                    (false, true) => b,
                    _ => a,
                }
            });
            next.put(
                m,
                Partial {
                    hz: between(hm, hs),
                    amp: mix(am, asd),
                    noise,
                    sides,
                },
            );
            rank[m] = between(hm / mine.root, hs / other.root);
        }
        self.settle(&next, &rank, &before, wish, self.hop as f32 / sr);
        self.shape(wish);
    }

    /// Bring `found` closer to `next`, except for what is held.
    fn settle(
        &mut self,
        next: &Partials,
        rank: &Lanes<MAX_PARTIALS>,
        before: &Lanes<MAX_PARTIALS>,
        wish: &Wish,
        frame: f32,
    ) {
        let fall = one_pole(wish.smear, 1.0 / frame);
        // A sound has to arrive before it can ring: it comes in faster than it goes.
        let rise = one_pole(wish.smear * 0.25, 1.0 / frame);
        let now = &mut self.found;
        for p in 0..MAX_PARTIALS {
            if wish.held[p] {
                self.was_held[p] = true;
                continue;
            }
            let was_held = std::mem::take(&mut self.was_held[p]);
            let to = next.amp[p];
            let is_new = self.main.now.amp[p] > 0.0 && before[p] == 0.0;
            if now.amp[p] > 0.0 && (was_held || (is_new && fall < 1.0)) {
                // Another partial takes this lane: the old one leaves first, instead of sweeping
                // to the pitch of the new one.
                now.amp[p] = 0.0;
                continue;
            }
            // Pitch is not slowed: the first frame of an attack gets it wrong, and that would ring
            // on out of tune. The more of a partial only rings, the more it stays where it is.
            let share = if fall < 1.0 && now.amp[p] > to {
                (to / now.amp[p]).powi(3) * (1.0 - self.main.stray[p])
            } else {
                1.0
            };
            let [left, right] = &mut now.sides;
            for (now, next) in [
                (&mut now.hz[p], next.hz[p]),
                (&mut now.noise[p], next.noise[p]),
                (&mut left[p], next.sides[0][p]),
                (&mut right[p], next.sides[1][p]),
                (&mut self.rank[p], rank[p]),
            ] {
                *now = if share == 1.0 {
                    next
                } else {
                    *now + (next - *now) * share
                };
            }
            let share = if to > now.amp[p] { rise } else { fall };
            now.amp[p] = if share == 1.0 {
                to
            } else {
                now.amp[p] + (to - now.amp[p]) * share
            };
            if to == 0.0 && now.amp[p] < FLOOR * 0.1 {
                now.amp[p] = 0.0;
            }
        }
    }

    /// STRETCH and KEEP, on the way out.
    fn shape(&mut self, wish: &Wish) {
        self.waiting = self.found;
        if wish.stretch != 0.0 {
            for (hz, rank) in self.waiting.hz.0.iter_mut().zip(&self.rank.0) {
                *hz *= rank.powf(wish.stretch);
            }
        }
        let heard = if wish.morph > 0.5 {
            &self.side
        } else {
            &self.main
        };
        self.timbre[0].draw(&self.found, &self.waiting.hz, heard.root);
        if wish.keep > 0 {
            let loudest = self.found.amp.0.iter().copied().fold(FLOOR, f32::max);
            for (amp, rank) in self.waiting.amp.0.iter_mut().zip(&self.rank.0) {
                *amp *= kept(wish.keep, *rank, *amp / loudest);
            }
        }
    }
}

impl Analysis {
    /// What FORMANT and TIMBRE do to the level of each partial, `t` of the way to the next
    /// frame, if anything. `gain` is that of the cursors. All of it together stays as loud.
    fn recast(&self, f: &Frame, t: f32, gain: &SimdLanes) -> Option<Lanes<MAX_PARTIALS>> {
        let stays = f.step(E, k::TIMBRE) == 1;
        let formant: SimdLanes = Lanes::from_fn(|i| f.lane_knob(E, k::FORMANT, i));
        if !stays && formant.0[..f.lanes].iter().all(|v| *v == 0.0) {
            return None;
        }
        let (from, to) = (&self.leaving.amp, &self.heading.amp);
        let [_, next, last] = &self.timbre;
        let is_shared = f.step(E, k::PARTIALS) > 0;
        let (mut before, mut after) = (0.0, 0.0);
        let mut by = Lanes::splat(1.0);
        for p in 0..MAX_PARTIALS {
            let cursor = if is_shared { p % f.lanes } else { p };
            if cursor >= f.lanes || (from[p] == 0.0 && to[p] == 0.0) {
                continue;
            }
            let moved = stays.then(|| (f.x[cursor] - 0.5) * 48.0);
            let change = |t: &Timbre| t.change(p, formant[cursor], moved);
            // One that comes or goes has a place in one of the frames only.
            let octaves = if from[p] == 0.0 {
                change(next)
            } else if to[p] == 0.0 {
                change(last)
            } else {
                let last = change(last);
                last + (change(next) - last) * t
            };
            by[p] = octaves.exp2();
            let amp = (from[p] + (to[p] - from[p]) * t) * gain[cursor];
            before += amp * amp;
            after += (amp * by[p]).powi(2);
        }
        if after > 0.0 {
            let level = (before / after).sqrt().min(MOST.exp2());
            for by in &mut by.0 {
                *by *= level;
            }
        }
        Some(by)
    }
}

/// Left and right of a tone in MORPH that is `sides` times as loud there as in the middle.
///
/// A cursor hears both channels and plays on both, as SPREAD says. The first one leaves the tone
/// where it was as long as it is alone.
fn pan(f: &Frame, cursor: usize, sides: Stereo) -> Stereo {
    let own = f.stereo(cursor);
    let alone = if cursor == 0 { 1.0 - f.weight[1] } else { 0.0 };
    let heard = own[0] * sides[0] + own[1] * sides[1];
    let middle = 0.5 * (sides[0] + sides[1]);
    std::array::from_fn(|ear| own[ear] * heard + alone * (sides[ear] - middle))
}

/// How much of a triangle there is at `shape`, from 0 for a sine.
#[inline(always)]
fn to_triangle(shape: f32) -> f32 {
    (shape * 2.0).min(1.0)
}

/// The upper half of SHAPE: a triangle becomes a pulse, which gets narrower and narrower.
///
/// The pulse is `(1 - x * x)^4` with `x` from -1 to 1. It starts and ends smoothly, so its
/// overtones fall fast and do not fold. It has no DC and as much power as the triangle, less up
/// to 2 dB where it is narrow: there the ear has it louder, and its peaks are high.
#[derive(Clone, Copy)]
struct Pulse {
    /// What is left of the triangle.
    body: f32,
    /// The height of the pulse, and its mean, which is taken off.
    height: f32,
    mean: f32,
    /// One over half its length in turns.
    narrow: f32,
}

impl Pulse {
    /// The mean of the curve over its length, and of its square.
    const MEAN: f32 = 128.0 / 315.0;
    const POWER: f32 = 32_768.0 / 109_395.0;
    const NONE: Self = Self {
        body: 1.0,
        height: 0.0,
        mean: 0.0,
        narrow: 2.0,
    };

    fn new(shape: f32, hz: f32) -> Self {
        let amount = (shape * 2.0 - 1.0).max(0.0);
        if amount == 0.0 {
            return Self::NONE;
        }
        let [wide, narrow] = PULSE_SHARE;
        let share = (wide * (narrow / wide).powf(amount))
            .max(hz * PULSE_SECONDS)
            .min(1.0);
        // The highest tones have no room for overtones.
        let room = ((10e3 - hz) * (1.0 / 3e3)).clamp(0.0, 1.0);
        let wet = (amount * 4.0).min(1.0) * room;
        let mean = share * Self::MEAN;
        // A third is the power of a triangle.
        let height = wet
            * (share / wide).min(1.0).powf(0.11)
            * (3.0 * (share * Self::POWER - mean * mean)).sqrt().recip();
        Self {
            body: 1.0 - wet,
            height,
            mean: mean * height,
            narrow: 2.0 / share,
        }
    }
}

/// What a bank plays besides sines and triangles.
const PLAIN: u8 = 0;
const PULSES: u8 = 1;
/// One sample per turn, for tones that stand still and are turned by moving them.
const CLICKS: u8 = 2;

/// Sixteen oscillators.
#[derive(Clone, Copy, Default)]
struct Bank {
    phase: SimdLanes,
    /// Cycles per sample.
    speed: Ramp<N>,
    amp: Ramp<N>,
    tone: Ramp<N>,
    hiss: Ramp<N>,
    /// Left and right.
    pan: [Ramp<N>; 2],
    /// The values of [`Pulse`], in its order.
    pulse: [Ramp<N>; 4],
    clicks: bool,
    /// A noise generator for each.
    seeds: [u32; N],
    noise_coef: SimdLanes,
    noise_scale: SimdLanes,
    noise_low: [SimdLanes; 2],
    /// The loudest each was in this sub-block.
    peak: SimdLanes,
}

impl Bank {
    fn reset(&mut self, bank: usize) {
        for i in 0..N {
            let partial = bank * N + i;
            // Spread phases keep a stack of partials from starting with one tall peak.
            self.phase[i] = (partial as f32 * 0.618_034).fract();
            self.seeds[i] = Rng::new(0x10_215 + partial as u32).next_u32();
        }
        self.noise_low = [Lanes::ZERO; 2];
        self.peak = Lanes::ZERO;
    }

    /// The bandwidth of each oscillator's noise: two equal one-pole low-passes, and what brings
    /// their output back to a variance of 1.
    #[inline(always)]
    fn widen(&mut self, sr: f32, hz: impl Fn(usize) -> f32) {
        for i in 0..N {
            let a = 1.0 - (-TAU * hz(i) / sr).exp();
            // Of the output for white noise in -1..1.
            let variance = a * (1.0 + (1.0 - a) * (1.0 - a)) / (3.0 * (2.0 - a).powi(3));
            self.noise_coef[i] = a;
            self.noise_scale[i] = variance.sqrt().recip();
        }
    }

    /// SHAPE, for tones at `hz`.
    fn form(&mut self, shape: f32, hz: &SimdLanes, clicks: bool, jump: bool) {
        self.clicks = clicks;
        let pulse: [Pulse; N] = std::array::from_fn(|i| {
            if clicks {
                let amount = (shape * 2.0 - 1.0).max(0.0);
                Pulse {
                    body: 1.0 - amount,
                    height: amount,
                    ..Pulse::NONE
                }
            } else {
                Pulse::new(shape, hz[i].abs())
            }
        });
        let [body, height, mean, narrow] = &mut self.pulse;
        body.aim(&Lanes::from_fn(|i| pulse[i].body), jump);
        height.aim(&Lanes::from_fn(|i| pulse[i].height), jump);
        mean.aim(&Lanes::from_fn(|i| pulse[i].mean), jump);
        narrow.aim(&Lanes::from_fn(|i| pulse[i].narrow), jump);
    }

    fn wave(&self) -> u8 {
        let is_plain = |v: &SimdLanes| v.0.iter().all(|body| *body == 1.0);
        match (self.clicks, &self.pulse[0]) {
            (true, _) => CLICKS,
            (_, body) if is_plain(&body.now) && is_plain(&body.end()) => PLAIN,
            _ => PULSES,
        }
    }

    fn aim(&mut self, hz: &SimdLanes, amp: &SimdLanes, noise: &SimdLanes, sr: f32, jump: bool) {
        let (mut speed, mut level) = (Lanes::ZERO, Lanes::ZERO);
        let (mut tone, mut hiss) = (Lanes::ZERO, Lanes::ZERO);
        for i in 0..N {
            let turns = hz[i] / sr;
            level[i] = if turns > 0.45 { 0.0 } else { amp[i] };
            speed[i] = turns.min(0.45);
            let beta = noise[i].clamp(0.0, 1.0);
            tone[i] = (1.0 - beta).sqrt();
            hiss[i] = (2.0 * beta).sqrt();
        }
        self.speed.aim(&speed, jump);
        self.amp.aim(&level, jump);
        self.tone.aim(&tone, jump);
        self.hiss.aim(&hiss, jump);
    }

    /// Whether anything can be heard of it in the sub-block to come.
    fn sounds(&self) -> bool {
        let ends = self.amp.end();
        let loud = |v: &Lanes<N>| v.0.iter().any(|a| a.abs() > SILENCE);
        loud(&self.amp.now) || loud(&ends)
    }

    /// Add one sub-block to `mix`, with `level` on top of each oscillator's own.
    #[inline(always)]
    fn play<const WAVE: u8>(
        &mut self,
        level: &[SimdLanes],
        shape: &[f32],
        mix: &mut [[SimdLanes; 2]],
    ) {
        // Half a bank at a time: what it remembers then stays in registers from one sample to
        // the next.
        for half in 0..N / WIDE {
            let at = half * WIDE;
            let take =
                |lanes: &SimdLanes| -> [f32; WIDE] { std::array::from_fn(|i| lanes[at + i]) };
            let [mut speed, mut amp, mut tone, mut hiss] =
                [&self.speed, &self.amp, &self.tone, &self.hiss].map(|r| take(&r.now));
            let [d_speed, d_amp, d_tone, d_hiss] =
                [&self.speed, &self.amp, &self.tone, &self.hiss].map(|r| take(r.step()));
            let (coef, scale) = (take(&self.noise_coef), take(&self.noise_scale));
            let mut pan = self.pan.each_ref().map(|r| take(&r.now));
            let d_pan = self.pan.each_ref().map(|r| take(r.step()));
            let mut pulse = self.pulse.each_ref().map(|r| take(&r.now));
            let d_pulse = self.pulse.each_ref().map(|r| take(r.step()));
            let mut low = self.noise_low.each_ref().map(take);
            let mut phase = take(&self.phase);
            let mut seeds: [u32; WIDE] = std::array::from_fn(|i| self.seeds[at + i]);
            let mut peak = [0.0_f32; WIDE];
            for ((level, shape), mix) in level.iter().zip(shape).zip(&mut *mix) {
                for i in 0..WIDE {
                    speed[i] += d_speed[i];
                    amp[i] += d_amp[i];
                    tone[i] += d_tone[i];
                    hiss[i] += d_hiss[i];
                    pan[0][i] += d_pan[0][i];
                    pan[1][i] += d_pan[1][i];
                    // White noise in -1..1, by `xorshift`, which every vector unit can do.
                    let mut s = seeds[i];
                    s ^= s << 13;
                    s ^= s >> 17;
                    s ^= s << 5;
                    seeds[i] = s;
                    let white = s as i32 as f32 * (1.0 / 2_147_483_648.0);
                    low[0][i] += coef[i] * (white - low[0][i]);
                    low[1][i] += coef[i] * (low[0][i] - low[1][i]);
                    let zeta = low[1][i] * scale[i];

                    let p = phase[i] + speed[i];
                    let turns = floor(p);
                    let p = p - turns;
                    phase[i] = p;
                    let sine = sin_turns(p);
                    let quarter = p + 0.25;
                    let tri = 1.0 - 4.0 * (quarter - floor(quarter) - 0.5).abs();
                    let mut v = sine + (tri - sine) * shape;
                    if WAVE != PLAIN {
                        for (v, step) in pulse.iter_mut().zip(&d_pulse) {
                            v[i] += step[i];
                        }
                        let [body, height, mean, narrow] = &pulse;
                        let up = if WAVE == CLICKS {
                            // Whichever way the phase runs.
                            if turns == 0.0 { 0.0 } else { 1.0 }
                        } else {
                            // Where the triangle has its peak.
                            let away = p - 0.25;
                            let x = (away - floor(away + 0.5)) * narrow[i];
                            let bow = (1.0 - x * x).max(0.0);
                            let bow = bow * bow;
                            bow * bow
                        };
                        v = v * body[i] + up * height[i] - mean[i];
                    }
                    let y = v * (tone[i] + hiss[i] * zeta) * amp[i] * level[at + i];
                    peak[i] = peak[i].max(y.abs());
                    mix[0][at + i] += y * pan[0][i];
                    mix[1][at + i] += y * pan[1][i];
                }
            }
            for i in 0..WIDE {
                self.speed.now[at + i] = speed[i];
                self.amp.now[at + i] = amp[i];
                self.tone.now[at + i] = tone[i];
                self.hiss.now[at + i] = hiss[i];
                for (ramp, pan) in self.pan.iter_mut().zip(&pan) {
                    ramp.now[at + i] = pan[i];
                }
                for (ramp, pulse) in self.pulse.iter_mut().zip(&pulse) {
                    ramp.now[at + i] = pulse[i];
                }
                self.noise_low[0][at + i] = low[0][i];
                self.noise_low[1][at + i] = low[1][i];
                self.phase[at + i] = phase[i];
                self.seeds[at + i] = seeds[i];
                self.peak[at + i] = peak[i];
            }
        }
    }
}

pub struct Loris {
    sr: f32,
    /// On the heap, like `analysis`: a host's thread may have little stack to build it on.
    banks: Vec<Bank>,
    shape: Glide,
    headroom: Glide,
    filter: Svf<N>,
    filter_g: Ramp<N>,
    filter_k: Ramp<N>,
    select: Glide,
    env: SimdLanes,
    follow: SimdLanes,
    /// Takes off what a tone leaves that stands still, at RATIO 0.
    dc: DcBlock,
    /// 0 for a cursor of GEN that is frozen and keeps its level, otherwise 1.
    hears: SimdLanes,
    react: f32,
    ring: f32,
    last_x: SimdLanes,
    levels: SimdLanes,
    analysis: Box<Analysis>,
    recast: Box<Recast>,
    /// How much of `recast` is heard instead of the oscillators, and how many frames it has.
    whole: f32,
    whole_gain: Glide,
    frames: usize,
    /// How much of each partial its oscillator plays.
    played: Lanes<MAX_PARTIALS>,
    morphing: bool,
    lanes: usize,
    fresh: bool,
    has_avx2: bool,
}

impl Loris {
    #[must_use]
    pub fn new(sr: f32) -> Self {
        let mut dc = DcBlock::default();
        dc.set(10.0, sr);
        Self {
            sr,
            dc,
            banks: vec![Bank::default(); BANKS],
            shape: Glide::default(),
            headroom: Glide::default(),
            filter: Svf::default(),
            filter_g: Ramp::default(),
            filter_k: Ramp::default(),
            select: Glide::default(),
            env: Lanes::ZERO,
            follow: Lanes::ZERO,
            hears: Lanes::splat(1.0),
            react: 1.0,
            ring: 0.0,
            last_x: Lanes::ZERO,
            levels: Lanes::ZERO,
            analysis: Box::new(Analysis::new(size(sr))),
            recast: Box::new(Recast::new(size(sr))),
            whole: 0.0,
            whole_gain: Glide::default(),
            frames: 0,
            played: Lanes::splat(1.0),
            morphing: false,
            lanes: 1,
            fresh: true,
            #[cfg(target_arch = "x86_64")]
            has_avx2: std::arch::is_x86_feature_detected!("avx2"),
            #[cfg(not(target_arch = "x86_64"))]
            has_avx2: false,
        }
    }

    pub fn levels(&self) -> SimdLanes {
        self.levels
    }

    fn control_gen(&mut self, f: &Frame) {
        let pan: [Stereo; N] =
            std::array::from_fn(|i| if i < f.lanes { f.stereo(i) } else { [0.0; 2] });
        let axes = E.axes();
        let ratio = f.knob(E, k::RATIO);
        let (mut hz, mut amp, mut noise) = (SimdLanes::ZERO, SimdLanes::ZERO, SimdLanes::ZERO);
        let (mut g, mut q) = (Lanes::ZERO, Lanes::splat(1.0));
        let select = f.knobs[k::SELECT][0];
        for i in 0..f.lanes {
            let pitch = axes[0].map.value(f.x[i]);
            hz[i] = pitch * f.lane_knob(E, k::RATIO, i);
            amp[i] = f.gain(E, i);
            noise[i] = f.y[i];
            g[i] = svf_g(pitch, self.sr);
            q[i] = 1.0 / (0.5 * 80.0_f32.powf(select));
            self.hears[i] = if f.flag[i] { 0.0 } else { 1.0 };
            self.follow[i] = f.lane_knob(E, k::FOLLOW, i) * 0.01;
            // Without a frequency, moving a cursor still turns its phase: agitated cursors then
            // click once per turn, which is what plucks a comb bank.
            if ratio < 0.02 && !self.fresh {
                let turn = (f.x[i] - self.last_x[i]) * 4.0;
                hz[i] += turn * self.sr / SUB_BLOCK as f32;
            }
            self.last_x[i] = f.x[i];
        }
        let (first, rest) = self.banks.split_at_mut(1);
        first[0].widen(self.sr, |_| NOISE_HZ);
        first[0].aim(&hz, &amp, &noise, self.sr, self.fresh);
        first[0].form(f.knobs[k::SHAPE][0], &hz, ratio < 0.02, self.fresh);
        for (ear, ramp) in first[0].pan.iter_mut().enumerate() {
            ramp.aim(&Lanes::from_fn(|i| pan[i][ear]), self.fresh);
        }
        for bank in rest {
            bank.amp.aim(&Lanes::ZERO, self.fresh);
        }
        self.filter_g.aim(&g, self.fresh);
        self.filter_k.aim(&q, self.fresh);
        self.select.aim((select * 5.0).min(1.0), self.fresh);
        let react = f.knob(E, k::REACT) * 0.001;
        self.react = one_pole(react, self.sr);
        self.ring = (1.0 - react / 0.002).clamp(0.0, 1.0);
    }

    /// Whether the sound can move in one piece, which keeps all of it. Everything else takes
    /// oscillators.
    fn moves_whole(f: &Frame) -> bool {
        let is_recast =
            f.step(E, k::TIMBRE) == 1 || (0..f.lanes).any(|i| f.lane_knob(E, k::FORMANT, i) != 0.0);
        let needs = [k::MORPH, k::SMEAR, k::SHAPE];
        // With EACH a cursor has one tone, and not a share of the sound.
        let is_shared = f.step(E, k::PARTIALS) > 0;
        (is_recast || is_shared) && needs.iter().all(|k| f.knobs[*k][0] == 0.0)
    }

    /// Move the newest frame of the main input as the cursors, STRETCH and KEEP ask.
    fn move_whole(&mut self, f: &Frame, wish: &Wish) {
        let heard = &self.analysis.main;
        let to_hz = self.sr / size(self.sr) as f32;
        let sounding = &heard.order[..heard.sounding.max(1)];
        let loudest = heard.now.amp.0.iter().copied().fold(FLOOR, f32::max);
        let is_shared = f.step(E, k::PARTIALS) > 0;
        let in_step = wish.stretch == 0.0 && heard.is_one_pitch();
        let mut near = 0;
        self.recast.frame(
            &heard.sines,
            &heard.spectrum,
            if heard.wide_for > 0 { &heard.wide } else { &[] },
            heard.root / to_hz,
            f.step(E, k::TIMBRE) == 1,
            |place| {
                let hz = place * to_hz;
                // It goes with the nearest partial.
                let off = |i: usize| (heard.now.hz[sounding[i]] - hz).abs();
                while near + 1 < sounding.len() && off(near + 1) <= off(near) {
                    near += 1;
                }
                let lane = sounding[near];
                let cursor = if is_shared { lane % f.lanes } else { lane };
                if cursor >= f.lanes || wish.held[lane] {
                    return Move {
                        group: None,
                        ratio: 1.0,
                        read: 1.0,
                        gain: [0.0; 2],
                        width: [0.0; 2],
                    };
                }
                let rank = hz / heard.root;
                let kept = kept(wish.keep, rank, heard.now.amp[lane] / loudest);
                let gain = 10.0_f32.powf((f.y[cursor] - 0.5) * 2.4) * f.gain(E, cursor) * kept;
                let stretch = if wish.stretch == 0.0 {
                    1.0
                } else {
                    rank.max(0.1).powf(wish.stretch)
                };
                Move {
                    group: in_step.then_some(cursor),
                    ratio: ((f.x[cursor] - 0.5) * 4.0).exp2() * stretch,
                    read: (f.lane_knob(E, k::FORMANT, cursor) / -12.0).exp2(),
                    gain: pan(f, cursor, [1.0, 1.0]).map(|v| v * gain),
                    width: pan(f, cursor, [1.0, -1.0]).map(|v| v * gain),
                }
            },
        );
    }

    /// Cross over between the oscillators and the sound in one piece, within a frame.
    fn cross(&mut self, f: &Frame, moves_whole: bool) {
        let step = if self.fresh {
            1.0
        } else {
            SUB_BLOCK as f32 / self.analysis.hop as f32
        };
        // At first it is made of too few frames, unless the input starts with it.
        let is_ready = self.fresh || self.frames >= OVERLAP;
        let to = if moves_whole && is_ready { 1.0 } else { 0.0 };
        self.whole += (to - self.whole).clamp(-step, step);
        self.whole_gain.aim(self.whole, self.fresh);
        let is_shared = f.step(E, k::PARTIALS) > 0;
        for (p, played) in self.played.0.iter_mut().enumerate() {
            let cursor = if is_shared { p % f.lanes } else { p };
            let is_held = cursor < f.lanes && f.flag[cursor];
            let to = if is_held { 1.0 } else { 1.0 - self.whole };
            *played += (to - *played).clamp(-step, step);
        }
    }

    fn control_morph(&mut self, f: &Frame) {
        let (from, to) = (&self.analysis.leaving, &self.analysis.heading);
        // Where the partials are at the end of this sub-block, on the way from one frame's to
        // the next one's.
        let t = ((self.analysis.fill + SUB_BLOCK) as f32 / self.analysis.hop as f32).min(1.0);
        // What a cursor does to its partials. The middle of the pad leaves them as found.
        let (mut ratio, mut gain) = (SimdLanes::ZERO, SimdLanes::ZERO);
        for i in 0..f.lanes {
            ratio[i] = ((f.x[i] - 0.5) * 4.0).exp2();
            gain[i] = 10.0_f32.powf((f.y[i] - 0.5) * 2.4) * f.gain(E, i);
        }
        let is_shared = f.step(E, k::PARTIALS) > 0;
        let recast = if self.whole < 1.0 || self.played.0.iter().any(|v| *v > 0.0) {
            self.analysis.recast(f, t, &gain)
        } else {
            None
        };
        for (b, bank) in self.banks.iter_mut().enumerate() {
            let range = b * N..(b + 1) * N;
            let is_silent = |p: &Partials| p.amp.0[range.clone()].iter().all(|a| *a == 0.0);
            if is_silent(from) && is_silent(to) {
                bank.amp.aim(&Lanes::ZERO, self.fresh);
                continue;
            }
            let (mut hz, mut amp, mut noise) = (SimdLanes::ZERO, SimdLanes::ZERO, SimdLanes::ZERO);
            let mut ears = [SimdLanes::ZERO; 2];
            for (i, p) in range.enumerate() {
                let mix = |a: f32, b: f32| a + (b - a) * t;
                // A new partial starts at its own pitch.
                let is_new = from.amp[p] == 0.0;
                let pick = |a: f32, b: f32| if is_new { b } else { mix(a, b) };
                hz[i] = pick(from.hz[p], to.hz[p]);
                noise[i] = pick(from.noise[p], to.noise[p]);
                amp[i] = mix(from.amp[p], to.amp[p]) * self.played[p];
                let cursor = if is_shared { p % f.lanes } else { p };
                if cursor < f.lanes {
                    hz[i] *= ratio[cursor];
                    amp[i] *= gain[cursor];
                    if let Some(recast) = &recast {
                        amp[i] *= recast[p];
                    }
                    let sides = [0, 1].map(|ear| pick(from.sides[ear][p], to.sides[ear][p]));
                    (ears[0][i], ears[1][i]) = pan(f, cursor, sides).into();
                } else {
                    amp[i] = 0.0;
                }
            }
            bank.widen(self.sr, |i| {
                // Sixteen that each have a cursor are too few to fill a noisy sound if narrow.
                let narrow = if is_shared { NARROW_HZ } else { NOISE_HZ };
                narrow + (NOISE_HZ - narrow) * noise[i] * noise[i]
            });
            // What was silent has no place to come from.
            let jump = self.fresh || !bank.sounds();
            bank.form(f.knobs[k::SHAPE][0], &hz, false, jump);
            for (ramp, to) in bank.pan.iter_mut().zip(&ears) {
                ramp.aim(to, jump);
            }
            bank.aim(&hz, &amp, &noise, self.sr, self.fresh);
        }
        self.follow = Lanes::ZERO;
        self.ring = 0.0;
    }

    /// How loud the input makes each of GEN's oscillators.
    #[inline(always)]
    fn listen(&mut self, main: &[Stereo], level: &mut [SimdLanes]) {
        for (x, level) in main.iter().zip(level) {
            let mono = 0.5 * (x[0] + x[1]);
            self.filter_g.tick();
            self.filter_k.tick();
            let select = self.select.tick();
            let input = Lanes::splat(mono);
            let (_, band) = self
                .filter
                .tick(&input, &self.filter_g.now, &self.filter_k.now);
            for i in 0..N {
                let v = mono + (band[i] * self.filter_k.now[i] - mono) * select;
                self.env[i] += (v.abs() - self.env[i]) * self.react * self.hears[i];
                // With no time to react the input multiplies the carrier: ring modulation.
                let e =
                    (self.env[i] + (v - self.env[i]) * self.ring * self.hears[i]) * FOLLOW_MAKEUP;
                let a = self.follow[i];
                level[i] = if a >= 0.0 {
                    (1.0 - a) * DRONE + a * e
                } else {
                    DRONE / (1.0 - a * DUCK * e.abs())
                };
            }
        }
    }

    #[inline(always)]
    fn play(&mut self, main: &[Stereo], side: &[Stereo], out: &mut [Stereo]) {
        let n = out.len();
        let mut level = [SimdLanes::splat(1.0); SUB_BLOCK];
        if self.morphing {
            for (x, s) in main.iter().zip(side) {
                self.analysis.main.push(*x);
                self.analysis.side.push(*s);
            }
            self.analysis.fill += n;
        } else {
            self.listen(main, &mut level);
        }
        let mut shape = [0.0; SUB_BLOCK];
        shape[..n].fill_with(|| to_triangle(self.shape.tick()));
        let mut mix = [[SimdLanes::ZERO; 2]; SUB_BLOCK];
        for bank in &mut self.banks {
            if bank.sounds() {
                let (level, shape, mix) = (&level[..n], &shape[..n], &mut mix[..n]);
                match bank.wave() {
                    PULSES => bank.play::<PULSES>(level, shape, mix),
                    CLICKS => bank.play::<CLICKS>(level, shape, mix),
                    _ => bank.play::<PLAIN>(level, shape, mix),
                }
            } else {
                bank.amp = Ramp::default();
                bank.peak = Lanes::ZERO;
            }
        }
        for (out, mix) in out.iter_mut().zip(&mix) {
            let head = self.headroom.tick();
            *out = mix.map(|lanes| lanes.sum() * head);
        }
        if !self.morphing {
            for out in out {
                *out = self.dc.tick(*out);
            }
        } else if self.frames > 0 {
            for out in out {
                let gain = self.whole_gain.tick();
                let moved = self.recast.pop();
                *out = std::array::from_fn(|side| out[side] + moved[side] * gain);
            }
        }
    }

    #[cfg(target_arch = "x86_64")]
    #[target_feature(enable = "avx2")]
    fn play_avx2(&mut self, main: &[Stereo], side: &[Stereo], out: &mut [Stereo]) {
        self.play(main, side, out);
    }
}

impl Process for Loris {
    fn reset(&mut self) {
        self.analysis.reset();
        self.recast.reset();
        self.frames = 0;
        self.filter = Svf::default();
        self.dc.reset();
        self.env = Lanes::ZERO;
        self.levels = Lanes::ZERO;
        for (b, bank) in self.banks.iter_mut().enumerate() {
            bank.reset(b);
        }
        self.fresh = true;
    }

    fn control(&mut self, f: &Frame, cx: &Context) {
        self.morphing = cx.spectral;
        self.lanes = f.lanes;
        if self.morphing {
            let moves_whole = Self::moves_whole(f);
            if self.analysis.fill >= self.analysis.hop {
                self.analysis.fill -= self.analysis.hop;
                let step = f.step(E, k::PARTIALS);
                let wish = Wish {
                    count: COUNTS[step],
                    morph: f.knobs[k::MORPH][0],
                    stretch: f.knob(E, k::STRETCH) * 0.01,
                    smear: f.knob(E, k::SMEAR),
                    keep: f.step(E, k::KEEP),
                    held: std::array::from_fn(|p| {
                        let cursor = if step > 0 { p % f.lanes } else { p };
                        cursor < f.lanes && f.flag[cursor]
                    }),
                };
                let is_used = moves_whole || self.whole > 0.0;
                let copy = is_used.then_some(&mut *self.recast);
                self.analysis.advance(&wish, self.sr, copy);
                if is_used {
                    if self.frames == 0 {
                        self.recast.reset();
                    }
                    self.frames += 1;
                    self.move_whole(f, &wish);
                } else {
                    self.frames = 0;
                }
            }
            self.cross(f, moves_whole);
            self.control_morph(f);
        } else {
            self.control_gen(f);
        }
        self.shape.aim(f.knobs[k::SHAPE][0], self.fresh);
        self.headroom
            .aim(if self.morphing { 1.0 } else { f.headroom() }, self.fresh);
        self.fresh = false;
    }

    fn process(&mut self, main: &[Stereo], side: &[Stereo], out: &mut [Stereo]) {
        #[cfg(target_arch = "x86_64")]
        if self.has_avx2 {
            // SAFETY: `has_avx2` is only set where the processor has it.
            unsafe { self.play_avx2(main, side, out) };
        } else {
            self.play(main, side, out);
        }
        #[cfg(not(target_arch = "x86_64"))]
        self.play(main, side, out);

        // A cursor glows with the loudest of its partials.
        let mut peak = SimdLanes::ZERO;
        for (b, bank) in self.banks.iter().enumerate() {
            for (i, v) in bank.peak.0.iter().enumerate() {
                let p = b * N + i;
                let cursor = if p < N { p } else { p % self.lanes };
                peak[cursor] = peak[cursor].max(*v);
            }
        }
        let fall = SUB_BLOCK as f32 / (0.05 * self.sr);
        for i in 0..N {
            let up = peak[i] > self.levels[i];
            self.levels[i] += (peak[i] - self.levels[i]) * if up { 1.0 } else { fall };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::*;
    use super::*;
    use crate::dsp::scene::SlotScene;

    const FRAME: usize = 2048;

    const SR: f32 = 48_000.0;

    fn voice(hz: f32) -> SlotScene {
        let mut s = SlotScene::new(E);
        s.bank.x[0] = E.axes()[0].map.norm(hz);
        s.bank.y[0] = 0.0;
        s.spread = 0.0;
        s.knobs[k::FOLLOW] = 0.5;
        s
    }

    fn run(s: &SlotScene, input: &[Stereo]) -> Vec<f32> {
        let mut l = Loris::new(SR);
        l.reset();
        left(&render(&mut l, &frame(s), &context(SR), input))
    }

    #[test]
    fn gen_plays_the_pitch_and_noise_spreads_it_without_changing_the_power() {
        let silence = vec![[0.0; 2]; 96_000];
        let mut s = voice(1000.0);
        let clean = run(&s, &silence);
        // Alone in the middle: on either side it has half the power.
        let level = tone(&clean, 1000.0, 48e3) / f64::from(DRONE);
        assert!((level - 0.5_f64.sqrt()).abs() < 0.02, "{level}");
        s.bank.y[0] = 0.5;
        let noisy = run(&s, &silence);
        assert!(tone(&noisy, 1000.0, 48e3) < 0.85 * tone(&clean, 1000.0, 48e3));
        // (1 - b) + 2b of the carrier's power, as Fitz and Haken define it.
        let ratio = (rms(&noisy) / rms(&clean)).powi(2);
        assert!((1.2..1.8).contains(&ratio), "{ratio}");
    }

    #[test]
    fn follow_opens_only_the_cursors_the_input_excites() {
        let mut s = voice(1000.0);
        s.knobs[k::FOLLOW] = 1.0;
        s.knobs[k::SELECT] = 0.9;
        let hit = rms(&run(&s, &sine(48_000, 1000.0, SR, 0.3))[24_000..]);
        let miss = rms(&run(&s, &sine(48_000, 5000.0, SR, 0.3))[24_000..]);
        assert!(hit > 0.3 && miss < 0.1 * hit, "{hit} {miss}");
        s.knobs[k::FOLLOW] = 0.0;
        let ducked = rms(&run(&s, &sine(48_000, 1000.0, SR, 0.6))[24_000..]);
        assert!(ducked < 0.05, "{ducked}");
    }

    #[test]
    fn agitated_cursors_at_ratio_zero_click() {
        let mut s = voice(300.0);
        s.knobs[k::RATIO] = 0.0;
        s.knobs[k::SHAPE] = 1.0;
        let base = frame(&s);
        let silence = vec![[0.0; 2]; 48_000];
        let still = run(&s, &silence);
        assert!(still[100..].iter().all(|v| v.abs() < 1e-6));
        let mut l = Loris::new(SR);
        l.reset();
        let out = render_with(&mut l, &silence, &silence, |b| {
            let mut f = base;
            f.x[0] = 0.5 + 0.4 * (b as f32 * 0.02).sin();
            (f, context(SR))
        });
        let clicks = left(&out).iter().filter(|v| v.abs() > 0.5 * DRONE).count();
        assert!((10..400).contains(&clicks), "{clicks}");
    }

    /// The level of each channel over the last half second, in dB.
    fn ears(out: &[Stereo]) -> [f32; 2] {
        let end = &out[out.len() - 24_000..];
        [0, 1].map(|ear| {
            let one: Vec<f32> = end.iter().map(|x| x[ear]).collect();
            20.0 * rms(&one).max(1e-9).log10()
        })
    }

    #[test]
    fn a_lone_cursor_of_morph_leaves_level_and_width_alone() {
        // One tone left, one right, and one in the middle.
        let input: Vec<Stereo> = (0..72_000)
            .map(|i| {
                let [a, b, c] = [300.0, 700.0, 1700.0]
                    .map(|hz| (std::f64::consts::TAU * hz * f64::from(i) / 48e3).sin() as f32);
                [0.1 * (a + c), 0.1 * (b + c)]
            })
            .collect();
        // In one piece, by oscillators, and with one tone for the cursor.
        let forms = [shared(1, 64), tones(1, 64), shared(1, N)].map(|mut f| {
            f.spread = SimdLanes::splat(0.5);
            f
        });
        for (f, most) in forms.iter().zip([0.05, 0.5]) {
            let out = rebuild(&mut Loris::new(SR), f, &input);
            for (got, want) in ears(&out).into_iter().zip(ears(&input)) {
                assert!((got - want).abs() < most, "{got} dB for {want}");
            }
            let right: Vec<f32> = out[48_000..].iter().map(|x| x[1]).collect();
            let (away, home) = (tone(&right, 300.0, 48e3), tone(&right, 700.0, 48e3));
            assert!(away < 0.005 && home > 0.09, "{away} {home}");
        }
        // Mono stays in the middle, whichever lanes its tones have.
        for f in &forms {
            let out = rebuild(&mut Loris::new(SR), f, &harmonics());
            assert!(rms(&left(&out)) > 0.05);
            assert!(out.iter().all(|x| (x[0] - x[1]).abs() < 1e-5));
        }
    }

    #[test]
    fn cursors_of_morph_stand_where_spread_puts_them() {
        // A tone for every lane, whichever it takes.
        let input = comb(200.0, &std::array::from_fn::<_, N, _>(|i| i as u32 + 1));
        for count in [N, 64] {
            // One of three is heard. With three, a tone's lane and its cursor differ.
            for cursor in 0..3 {
                let mut f = shared(3, count);
                f.spread = SimdLanes::ZERO;
                for other in (0..3).filter(|i| *i != cursor) {
                    f.z[other] = 0.0;
                }
                let [left, right] = ears(&rebuild(&mut Loris::new(SR), &f, &input));
                let (home, away) = if cursor % 2 == 0 {
                    (left, right)
                } else {
                    (right, left)
                };
                assert!(
                    home > -40.0 && away < -100.0,
                    "{count} {cursor}: {left} {right}"
                );
            }
        }
    }

    #[test]
    fn a_pulse_is_as_loud_as_a_triangle_at_every_rate_and_does_not_fold() {
        let hz = 1234.5_f32;
        for sr in [44.1e3, 48e3, 192e3_f32] {
            let n = sr as usize;
            let play = |shape| {
                let mut s = voice(hz);
                s.knobs[k::SHAPE] = shape;
                let mut l = Loris::new(sr);
                l.reset();
                let silence = vec![[0.0; 2]; n];
                left(&render(&mut l, &frame(&s), &context(sr), &silence)).split_off(n / 2)
            };
            let overtone = |out: &[f32], h: u8| tone(out, f64::from(hz) * f64::from(h), sr.into());
            let triangle = play(0.5);
            let mut fifth = overtone(&triangle, 5);
            for shape in [0.55, 0.7, 1.0] {
                let out = play(shape);
                let off = 20.0 * (rms(&out) / rms(&triangle)).log10();
                assert!((-2.5..0.5).contains(&off), "{off} dB at {shape}, {sr}");
                let power: f64 = (1..=14).map(|h| overtone(&out, h).powi(2) / 2.0).sum();
                // What is not an overtone has folded.
                let rest = 1.0 - power / f64::from(rms(&out)).powi(2);
                assert!(rest < 1e-3, "{rest} at {shape}, {sr}");
                let brighter = overtone(&out, 5);
                assert!(brighter > 0.9 * fifth, "{brighter} {fifth} at {shape}");
                fifth = brighter;
            }
        }
    }

    #[test]
    fn a_drone_is_as_loud_as_a_programme_and_steps_back_for_one() {
        // -19 dBFS.
        let input = sine(48_000, 1000.0, SR, 0.159);
        let level = |follow: f32| {
            let mut s = voice(1000.0);
            s.knobs[k::FOLLOW] = E.knobs()[k::FOLLOW].map.norm(follow);
            20.0 * rms(&run(&s, &input)[24_000..]).log10()
        };
        let [down, half, drone] = [-100.0, -50.0, 0.0].map(level);
        assert!((-24.0..-17.0).contains(&drone), "{drone}");
        assert!(
            half < drone - 6.0 && down < half - 3.0,
            "{down} {half} {drone}"
        );
        assert!(down > drone - 30.0, "{down} is silence");
    }

    #[test]
    fn a_tone_that_stands_still_leaves_no_dc() {
        let mut s = voice(440.0);
        s.bank.active_count = 2;
        s.bank.x[1] = E.axes()[0].map.norm(660.0);
        (s.knobs[k::RATIO], s.knobs[k::FOLLOW]) = (0.0, 1.0);
        s.spread = 1.0;
        let out = run(&s, &sine(48_000, 660.0, SR, 0.3));
        let mean = out[24_000..].iter().sum::<f32>() / 24_000.0;
        assert!(mean.abs() < 1e-3, "{mean}");
    }

    fn morph(amount: f32, main: &[Stereo], side: &[Stereo]) -> Vec<f32> {
        let mut s = SlotScene::new(E);
        s.bank.active_count = 16;
        s.bank.x.0.fill(0.5);
        s.bank.y.0.fill(0.5);
        s.spread = 1.0;
        s.knobs[k::MORPH] = amount;
        let f = frame(&s);
        let cx = Context {
            spectral: true,
            ..context(SR)
        };
        let mut l = Loris::new(SR);
        l.reset();
        left(&render_with(&mut l, main, side, |_| (f, cx)))
    }

    #[test]
    fn morph_resynthesises_and_moves_between_the_inputs() {
        let (a, b) = (sine(48_000, 400.0, SR, 0.4), sine(48_000, 900.0, SR, 0.4));
        let dry = morph(0.0, &a, &b);
        let got = tone(&dry[24_000..], 400.0, 48e3);
        assert!((0.36..0.44).contains(&got), "{got}");
        assert!(tone(&morph(1.0, &a, &b)[24_000..], 900.0, 48e3) > 0.36);
        let half = morph(0.5, &a, &b);
        assert!(tone(&half[24_000..], 600.0, 48e3) > 0.36);
        assert!(tone(&half[24_000..], 400.0, 48e3) < 0.02);
    }

    /// MORPH with `cursors` in the middle of the pad that share `count` partials.
    fn shared(cursors: usize, count: usize) -> Frame {
        let mut s = SlotScene::new(E);
        s.bank.active_count = cursors;
        s.bank.x.0.fill(0.5);
        s.bank.y.0.fill(0.5);
        s.spread = 1.0;
        let step = COUNTS.iter().position(|c| *c == count).expect("a step");
        s.knobs[k::PARTIALS] = E.knobs()[k::PARTIALS].map.norm(step as f32);
        frame(&s)
    }

    /// The same, played by oscillators: a trace of SHAPE asks for them.
    fn tones(cursors: usize, count: usize) -> Frame {
        let mut f = shared(cursors, count);
        f.knobs[k::SHAPE] = SimdLanes::splat(1e-6);
        f
    }

    fn rebuild(l: &mut Loris, f: &Frame, input: &[Stereo]) -> Vec<Stereo> {
        let cx = Context {
            spectral: true,
            ..context(SR)
        };
        l.reset();
        render(l, f, &cx, input)
    }

    /// Sixty harmonics of 110 Hz, each weaker than the one below.
    fn harmonics() -> Vec<Stereo> {
        (0..48_000)
            .map(|i| {
                let turns = f64::from(i) * 110.0 / 48e3;
                let v: f64 = (1..=60)
                    .map(|h| (std::f64::consts::TAU * turns * f64::from(h)).sin() / f64::from(h))
                    .sum();
                [v as f32 * 0.2; 2]
            })
            .collect()
    }

    /// How far harmonic `h` is from where it was, in dB.
    fn off_by(out: &[f32], h: u32) -> f64 {
        let hz = 110.0 * f64::from(h);
        let want = 0.2 / f64::from(h);
        20.0 * (tone(&out[24_000..], hz, 48e3) / want).log10()
    }

    #[test]
    fn many_partials_rebuild_what_sixteen_cannot() {
        let input = harmonics();
        let play = |count| left(&rebuild(&mut Loris::new(SR), &tones(1, count), &input));
        let (some, all) = (play(32), play(64));
        for h in 1..=60 {
            let off = off_by(&all, h);
            assert!(off.abs() < 1.0, "harmonic {h}: {off} dB");
        }
        assert!(off_by(&some, 30).abs() < 1.0 && off_by(&some, 50) < -20.0);
    }

    #[test]
    fn close_harmonics_are_not_noise_and_noise_is() {
        let heard = |input: &[Stereo]| {
            let mut l = Loris::new(SR);
            rebuild(&mut l, &shared(1, 128), input);
            let p = l.analysis.heading;
            let (mut sum, mut all) = (0.0, 0.0);
            for i in 0..MAX_PARTIALS {
                let power = p.amp[i] * p.amp[i];
                (sum, all) = (sum + power * p.noise[i], all + power);
            }
            sum / all
        };
        let (pure, noisy) = (heard(&harmonics()), heard(&noise(48_000, 3)));
        assert!(pure < 0.01 && noisy > 0.2, "{pure} {noisy}");
    }

    #[test]
    fn noise_keeps_its_loudness() {
        let input = noise(96_000, 5);
        let out = left(&rebuild(&mut Loris::new(SR), &tones(1, 128), &input));
        let mono: Vec<f32> = input.iter().map(|s| 0.5 * (s[0] + s[1])).collect();
        let off = 20.0 * (rms(&out[24_000..]) / rms(&mono)).log10();
        assert!(off.abs() < 4.0, "{off} dB");
    }

    #[test]
    fn cursors_move_the_partials_they_share() {
        // All the way left is two octaves down.
        let mut f = shared(1, 64);
        f.x[0] = 0.25;
        let out = left(&rebuild(&mut Loris::new(SR), &f, &harmonics()));
        let octave = tone(&out[24_000..], 55.0, 48e3);
        assert!((octave / 0.2 - 1.0).abs() < 0.1, "{octave}");
    }

    #[test]
    fn fewer_partials_leave_none_behind() {
        let input = harmonics();
        let (many, few) = (tones(2, 128), tones(2, 32));
        let cx = Context {
            spectral: true,
            ..context(SR)
        };
        let mut l = Loris::new(SR);
        l.reset();
        render_with(&mut l, &input, &input, |b| {
            (if b < 750 { many } else { few }, cx)
        });
        let sounding = l.banks.iter().filter(|b| b.sounds()).count();
        assert_eq!(sounding, 2);
    }

    /// What one cursor makes of `input` with these knobs.
    fn with(knobs: &[(usize, f32)], input: &[Stereo]) -> Vec<f32> {
        let mut f = shared(1, 64);
        for (k, v) in knobs {
            f.knobs[*k] = SimdLanes::splat(E.knobs()[*k].map.norm(*v));
        }
        left(&rebuild(&mut Loris::new(SR), &f, input))
    }

    /// These harmonics of `hz`, equally loud.
    fn comb(hz: f64, harmonics: &[u32]) -> Vec<Stereo> {
        (0..48_000)
            .map(|i| {
                let turns = f64::from(i) * hz / 48e3;
                let v: f64 = harmonics
                    .iter()
                    .map(|h| (std::f64::consts::TAU * turns * f64::from(*h)).sin())
                    .sum();
                [v as f32 * 0.05; 2]
            })
            .collect()
    }

    #[test]
    fn the_root_is_the_pitch_the_partials_share() {
        let root = |input: &[Stereo]| {
            let mut l = Loris::new(SR);
            rebuild(&mut l, &shared(1, 64), input);
            l.analysis.main.root
        };
        for (input, hz) in [
            (harmonics(), 110.0),
            (comb(220.0, &[1]), 220.0),
            (comb(150.0, &[2, 3, 4, 5, 6, 7, 8, 9]), 150.0),
            (comb(130.0, &[1, 3, 5, 7, 9, 11, 13, 15]), 130.0),
            (comb(100.0, &[2, 3]), 100.0),
        ] {
            let found = root(&input);
            assert!((found / hz - 1.0).abs() < 0.005, "{found} for {hz}");
        }
    }

    #[test]
    fn keep_parts_odd_from_even_and_loud_from_quiet() {
        let input = comb(200.0, &[1, 2, 3, 4, 5, 6, 7, 8]);
        let level = |out: &[f32], h: u32| tone(&out[24_000..], 200.0 * f64::from(h), 48e3);
        let whole = with(&[], &input);
        for (keep, rest) in [(1.0, 1), (2.0, 0)] {
            let out = with(&[(k::KEEP, keep)], &input);
            for h in 1..=8 {
                let share = level(&out, h) / level(&whole, h);
                let want = f64::from(h % 2 == rest);
                assert!((share - want).abs() < 0.02, "KEEP {keep}, {h}: {share}");
            }
        }
        // Each harmonic is weaker than the one below: the tenth is 20 dB down.
        let input = harmonics();
        let (loud, quiet) = (
            with(&[(k::KEEP, 3.0)], &input),
            with(&[(k::KEEP, 4.0)], &input),
        );
        assert!(off_by(&loud, 1).abs() < 1.0 && off_by(&loud, 20) < -30.0);
        assert!(off_by(&quiet, 20).abs() < 1.0 && off_by(&quiet, 1) < -50.0);
    }

    #[test]
    fn stretch_moves_all_but_the_root() {
        let input = comb(200.0, &[1, 2, 3, 4]);
        let out = with(&[(k::STRETCH, 10.0)], &input);
        for h in 1..=4_u32 {
            let hz = 200.0 * f64::from(h).powf(1.1);
            assert!(tone(&out[24_000..], hz, 48e3) > 0.02, "{h} at {hz} Hz");
        }
        assert!(tone(&out[24_000..], 800.0, 48e3) < 0.002);
        // All the way down they meet.
        let out = with(&[(k::STRETCH, -100.0)], &input);
        assert!(tone(&out[24_000..], 400.0, 48e3) < 0.002);
    }

    #[test]
    fn smear_rings_on() {
        let mut input = comb(200.0, &[1, 2, 3, 4]);
        input[24_000..].fill([0.0; 2]);
        let late = |smear| rms(&with(&[(k::SMEAR, smear)], &input)[36_000..]);
        let whole = rms(&with(&[], &input)[12_000..24_000]);
        assert!(late(0.0) < 1e-5);
        assert!(late(1.0) > 0.4 * whole, "{} {whole}", late(1.0));
    }

    #[test]
    fn what_smear_holds_is_in_tune() {
        // Three struck notes, of a chord. Each rings into the next.
        let mut input = vec![[0.0; 2]; 96_000];
        for (i, hz) in [523.3, 659.3, 784.0].into_iter().enumerate() {
            for (j, x) in input[i * 24_000..].iter_mut().enumerate() {
                let t = j as f64 / 48e3;
                let v = (std::f64::consts::TAU * hz * t).sin() * (-4.0 * t).exp();
                *x = x.map(|x| x + 0.2 * v as f32);
            }
        }
        let out = with(&[(k::SMEAR, 2.0)], &input);
        let at = |hz| tone(&out[60_000..], hz, 48e3);
        let between = [
            540.0, 560.0, 590.0, 620.0, 640.0, 680.0, 710.0, 740.0, 765.0,
        ]
        .map(at)
        .into_iter()
        .fold(0.0, f64::max);
        for hz in [523.3, 659.3, 784.0] {
            assert!(at(hz) > 8.0 * between, "{hz}: {} {between}", at(hz));
        }
    }

    /// The middle of the timbre of a vowel sung at 150 Hz, whose formant is at 1 kHz, when all
    /// cursors are `up` semitones from the middle. Harmonics of `hz` measure it.
    fn formant(knobs: &[(usize, f32)], up: f32, hz: f64) -> f64 {
        let input: Vec<Stereo> = (0..48_000)
            .map(|i| {
                let v: f64 = (1..=30)
                    .map(|h| {
                        let hz = 150.0 * f64::from(h);
                        let level = (-((hz / 1000.0).log2() * 2.5).powi(2)).exp() + 0.01;
                        (std::f64::consts::TAU * hz * f64::from(i) / 48e3).sin() * level
                    })
                    .sum();
                [v as f32 * 0.1; 2]
            })
            .collect();
        let mut f = shared(4, 64);
        f.x.0.fill(0.5 + up / 48.0);
        for (k, v) in knobs {
            f.knobs[*k] = SimdLanes::splat(E.knobs()[*k].map.norm(*v));
        }
        let out = left(&rebuild(&mut Loris::new(SR), &f, &input));
        let (mut sum, mut all) = (0.0, 0.0);
        for h in 1..=30 {
            let hz = hz * f64::from(h);
            let power = tone(&out[24_000..], hz, 48e3).powi(2);
            (sum, all) = (sum + power * hz.log2(), all + power);
        }
        assert!(all.sqrt() > 0.03, "harmonics of {hz} at {}", all.sqrt());
        (sum / all).exp2()
    }

    #[test]
    fn timbre_and_pitch_move_apart() {
        let fifth = 2.0_f64.powf(7.0 / 12.0);
        // What harmonics of `hz` make of a formant that has moved by `by`.
        let near = |is: f64, hz: f64, by: f64| {
            let (mut sum, mut all) = (0.0, 0.0);
            for h in 1..=30 {
                let hz = hz * f64::from(h);
                let level = (-((hz / by / 1000.0).log2() * 2.5).powi(2)).exp() + 0.01;
                (sum, all) = (sum + level * level * hz.log2(), all + level * level);
            }
            let want = (sum / all).exp2();
            assert!((is / want).log2().abs() < 0.1, "{is} for {want}");
        };
        near(formant(&[], 0.0, 150.0), 150.0, 1.0);
        // With the pitch, without it, and without the pitch.
        let high = 150.0 * fifth;
        near(formant(&[], 7.0, high), high, fifth);
        near(formant(&[(k::TIMBRE, 1.0)], 7.0, high), high, 1.0);
        near(formant(&[(k::FORMANT, 7.0)], 0.0, 150.0), 150.0, fifth);
        near(
            formant(&[(k::FORMANT, -7.0)], 0.0, 150.0),
            150.0,
            fifth.recip(),
        );
        // Nothing moves, so nothing changes.
        near(formant(&[(k::TIMBRE, 1.0)], 0.0, 150.0), 150.0, 1.0);
    }

    /// By how many dB `out` is off a mono `input` that comes late.
    fn residue(out: &[f32], input: &[Stereo], from: usize) -> f32 {
        let want = |i: usize| input[i - FRAME][0];
        let off: Vec<f32> = (from..out.len()).map(|i| out[i] - want(i)).collect();
        20.0 * (rms(&off) / rms(&out[from..])).log10()
    }

    #[test]
    fn what_does_not_move_comes_out_as_it_went_in() {
        // Noise is what oscillators cannot play.
        let input: Vec<Stereo> = noise(48_000, 8).iter().map(|s| [s[0]; 2]).collect();
        let out = with(&[(k::TIMBRE, 1.0)], &input);
        assert!(residue(&out, &input, 2 * FRAME) < -80.0);
        assert!(residue(&with(&[], &input), &input, 2 * FRAME) < -80.0);
        assert!(residue(&with(&[(k::SHAPE, 1e-4)], &input), &input, 2 * FRAME) > -10.0);
    }

    #[test]
    fn the_sound_crosses_over_to_one_piece_and_back() {
        let input = harmonics();
        let cx = Context {
            spectral: true,
            ..context(SR)
        };
        let (off, on) = (tones(1, 64), shared(1, 64));
        let mut l = Loris::new(SR);
        l.reset();
        let out = left(&render_with(&mut l, &input, &input, |b| {
            let is_on = (b * SUB_BLOCK / 12_000) % 2 == 1;
            (if is_on { on } else { off }, cx)
        }));
        let peak = |x: &[f32]| x.iter().fold(0.0_f32, |m, v| m.max(v.abs()));
        let whole = peak(&left(&input));
        for (i, part) in out.chunks(1000).enumerate().skip(5) {
            assert!(
                rms(part) > 0.05 && peak(part) < 1.4 * whole,
                "{i}: {}",
                rms(part)
            );
        }
    }

    #[test]
    fn a_frozen_cursor_rings_on_while_the_others_move_whole() {
        let mut input = harmonics();
        input[24_000..].fill([0.0; 2]);
        let cx = Context {
            spectral: true,
            ..context(SR)
        };
        let mut f = shared(2, 64);
        f.knobs[k::TIMBRE] = SimdLanes::splat(1.0);
        let mut l = Loris::new(SR);
        l.reset();
        let out = left(&render_with(&mut l, &input, &input, |b| {
            let mut f = f;
            f.flag[0] = b * SUB_BLOCK > 16_000;
            (f, cx)
        }));
        let before = rms(&out[8000..14_000]);
        let after = rms(&out[40_000..]);
        assert!((0.1..0.98).contains(&(after / before)), "{before} {after}");
    }

    #[test]
    fn a_chord_moves_in_tune() {
        // A fifth up. The notes share no harmonics.
        let notes = [196.0, 247.0, 311.0];
        let chord = |hz: f64| -> f64 { notes.iter().map(|n| (n * hz).sin()).sum() };
        let input: Vec<Stereo> = (0..72_000)
            .map(|i| [chord(std::f64::consts::TAU * f64::from(i) / 48e3) as f32 * 0.1; 2])
            .collect();
        let mut f = shared(1, 64);
        f.x.0.fill(0.5 + 7.0 / 48.0);
        let out = left(&rebuild(&mut Loris::new(SR), &f, &input));
        for note in notes {
            let hz = note * 2.0_f64.powf(7.0 / 12.0);
            // Over a second, 1 Hz off is silence.
            let level = tone(&out[24_000..], hz, 48e3);
            assert!((0.08..0.11).contains(&level), "{hz}: {level} for 0.1");
        }
    }

    #[test]
    fn another_timbre_is_as_loud() {
        let input = comb(200.0, &[1, 2, 3, 4, 7]);
        let level = |knobs: &[(usize, f32)]| rms(&with(knobs, &input)[24_000..]);
        let plain = level(&[]);
        for formant in [-12.0, 5.0, 12.0] {
            let share = level(&[(k::FORMANT, formant)]) / plain;
            assert!((share - 1.0).abs() < 0.05, "{share} at {formant}");
        }
    }

    /// Cursor 1 of two freezes after half a second, and lets go `after` blocks later.
    fn freeze(f: &Frame, spectral: bool, input: &[Stereo], after: usize) -> Vec<f32> {
        let cx = Context {
            spectral,
            ..context(SR)
        };
        let mut l = Loris::new(SR);
        l.reset();
        left(&render_with(&mut l, input, input, |b| {
            let mut f = *f;
            f.flag[0] = (750..750 + after).contains(&b);
            (f, cx)
        }))
    }

    #[test]
    fn a_frozen_cursor_keeps_its_partials() {
        let mut input = comb(200.0, &[1, 2, 3, 4]);
        input.resize(96_000, [0.0; 2]);
        input[30_000..].fill([0.0; 2]);
        let f = shared(2, 64);
        let whole = rms(&freeze(&f, true, &input, 0)[12_000..24_000]);
        // Two of four equal partials stay, for as long as they are held.
        let held = freeze(&f, true, &input, 3000);
        let share = rms(&held[72_000..]) / whole;
        assert!((0.6..0.8).contains(&share), "{share}");
        let freed = freeze(&f, true, &input, 750);
        assert!(rms(&freed[72_000..]) < 1e-5);
        let jump = freed
            .array_windows::<2>()
            .map(|[a, b]| (b - a).abs())
            .fold(0.0, f32::max);
        assert!(jump < 0.05, "a click of {jump}");
    }

    #[test]
    fn a_frozen_cursor_of_gen_keeps_its_level() {
        let mut s = voice(200.0);
        s.knobs[k::FOLLOW] = 1.0;
        let mut input = comb(200.0, &[1]);
        input[30_000..].fill([0.0; 2]);
        let (free, held) = (
            freeze(&frame(&s), false, &input, 0),
            freeze(&frame(&s), false, &input, 3000),
        );
        let whole = rms(&free[12_000..24_000]);
        assert!(rms(&free[42_000..]) < 1e-3 * whole);
        assert!((rms(&held[42_000..]) / whole - 1.0).abs() < 0.1);
    }

    #[test]
    fn close_partials_are_all_found() {
        // Three bins apart, and each weaker than the one below.
        let input: Vec<Stereo> = (0..48_000)
            .map(|i| {
                let v: f64 = (1..=12)
                    .map(|h| {
                        let h = f64::from(h);
                        (std::f64::consts::TAU * 70.0 * h * f64::from(i) / 48e3).sin() / h
                    })
                    .sum();
                [v as f32 * 0.2; 2]
            })
            .collect();
        // All sixteen cursors, with one partial each, and one cursor that has them all.
        for f in [shared(16, N), tones(1, 64)] {
            let out = left(&rebuild(&mut Loris::new(SR), &f, &input));
            for h in 1..=12_u32 {
                let hz = 70.0 * f64::from(h);
                let share =
                    tone(&out[24_000..], hz, 48e3) / tone(&left(&input)[24_000..], hz, 48e3);
                assert!((0.8..1.25).contains(&share), "harmonic {h}: {share}");
            }
        }
    }

    #[test]
    fn a_struck_note_has_no_hiss() {
        // It starts at once and decays, which in one frame looks like noise.
        let input: Vec<Stereo> = (0..48_000)
            .map(|i| {
                let t = (f64::from(i) - 20_000.0).max(0.0) / 48e3;
                let v = (std::f64::consts::TAU * 440.0 * t).sin() * (-4.0 * t).exp();
                [v as f32 * 0.3; 2]
            })
            .collect();
        let cx = Context {
            spectral: true,
            ..context(SR)
        };
        for f in [shared(16, N), tones(1, 64)] {
            let mut l = Loris::new(SR);
            let mut most = 0.0_f32;
            l.reset();
            for x in input.chunks(SUB_BLOCK) {
                l.control(&f, &cx);
                l.process(x, x, &mut vec![[0.0; 2]; x.len()]);
                let p = l.analysis.heading;
                for i in 0..MAX_PARTIALS {
                    most = most.max(p.amp[i] * p.noise[i].sqrt());
                }
            }
            assert!(most < 0.003, "hiss at {most}");
        }
    }

    #[test]
    fn a_wider_vector_unit_gives_the_same_sound() {
        let input = noise(24_000, 9);
        let f = tones(3, 128);
        for spectral in [false, true] {
            let cx = Context {
                spectral,
                ..context(SR)
            };
            let play = |has_avx2| {
                let mut l = Loris::new(SR);
                l.has_avx2 &= has_avx2;
                l.reset();
                render(&mut l, &f, &cx, &input)
            };
            assert_eq!(play(true), play(false));
        }
    }

    #[test]
    fn morph_is_late_by_the_reported_latency() {
        let mut input = vec![[0.0; 2]; 24_000];
        let burst = sine(24_000, 1000.0, SR, 0.5);
        input[9600..].copy_from_slice(&burst[9600..]);
        let out = morph(0.0, &input, &input);
        let half = 0.5 * rms(&out[18_000..]);
        let at = (0..out.len() - 256)
            .find(|&i| rms(&out[i..i + 256]) > half)
            .expect("sound")
            + 128;
        let late = at - 9600;
        assert!((1500..2300).contains(&late), "{late}");
    }

    #[test]
    fn low_notes_survive_at_every_rate() {
        for sr in [44.1e3, 48e3, 96e3, 192e3_f32] {
            let n = (1.5 * sr) as usize;
            let mut input = vec![[0.0; 2]; n];
            for h in 1..=20_u8 {
                let tone = sine(n, 110.0 * f32::from(h), sr, 0.2 / f32::from(h));
                for (x, v) in input.iter_mut().zip(tone) {
                    *x = [x[0] + v[0], x[1] + v[1]];
                }
            }
            let mut s = SlotScene::new(E);
            (s.bank.x[0], s.bank.y[0]) = (0.5, 0.5);
            s.knobs[k::MODE] = 1.0;
            // With EACH it is made of oscillators alone.
            s.knobs[k::PARTIALS] = 0.0;
            let cx = Context {
                spectral: true,
                ..context(sr)
            };
            let out = render(&mut Loris::new(sr), &frame(&s), &cx, &input);
            let out = &left(&out)[n / 2..];
            // The first of them only, because a cursor has one partial. It is the strongest.
            let level = tone(out, 110.0, sr.into());
            assert!((0.16..0.24).contains(&level), "{sr}: {level}");
        }
    }
}
