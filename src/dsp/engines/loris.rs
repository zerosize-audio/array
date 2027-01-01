//! LORIS: sixteen bandwidth-enhanced oscillators (Fitz and Haken).
//!
//! Each is a carrier whose amplitude is modulated by low-passed noise, which spreads a partial
//! into a band of noise around its pitch. GEN tunes them with the cursors and lets the input
//! drive their levels, without latency. MORPH takes pitch, level and noise of the sixteen
//! strongest partials from the input and the side input, and moves between the two.

use realfft::num_complex::Complex32;
use std::f32::consts::TAU;

use super::{Context, Frame, Process, Stereo};
use crate::dsp::cursor::{Lanes, MAX_CURSORS, Rng, SUB_BLOCK, SimdLanes};
use crate::dsp::filter::{Glide, Ramp, Svf, floor, one_pole, sin_turns, svf_g};
use crate::dsp::spec::{Engine, knob::loris as k};
use crate::dsp::stft::{BINS, Fft, HOP, History, SIZE, hann};

const N: usize = MAX_CURSORS;
const E: Engine = Engine::Loris;
/// Bandwidth of the modulating noise.
const NOISE_HZ: f32 = 500.0;
/// Brings typical band levels up to a gain near 1.
const FOLLOW_MAKEUP: f32 = 4.0;
/// Partials quieter than this are not tracked.
const FLOOR: f32 = 1e-4;
/// How far (in semitones) a partial may move between two frames and still be the same one.
const SAME_PARTIAL: f32 = 1.5;

/// Partials of one frame, one per lane.
#[derive(Clone, Copy, Debug)]
struct Partials {
    hz: SimdLanes,
    amp: SimdLanes,
    noise: SimdLanes,
}

impl Default for Partials {
    fn default() -> Self {
        Self {
            hz: Lanes::splat(100.0),
            amp: Lanes::ZERO,
            noise: Lanes::ZERO,
        }
    }
}

/// Finds the strongest partials of a stream and keeps each on its lane while it lasts.
struct Tracker {
    history: History,
    spectrum: Vec<Complex32>,
    /// The same frame under the window's derivative: its ratio to `spectrum` tells how far a
    /// partial lies from the bin it peaks in.
    derived: Vec<Complex32>,
    power: Vec<f32>,
    now: Partials,
}

impl Tracker {
    fn new() -> Self {
        Self {
            history: History::default(),
            spectrum: vec![Complex32::default(); BINS],
            derived: vec![Complex32::default(); BINS],
            power: vec![0.0; BINS],
            now: Partials::default(),
        }
    }

    fn reset(&mut self) {
        self.history.reset();
        self.now = Partials::default();
    }

    fn analyse(&mut self, fft: &mut Fft, window: &[f32], derivative: &[f32], sr: f32) {
        fft.forward(self.history.iter(), window, &mut self.spectrum);
        fft.forward(self.history.iter(), derivative, &mut self.derived);
        for (p, v) in self.power.iter_mut().zip(&self.spectrum) {
            *p = v.norm_sqr();
        }
        // The strongest local maxima, by insertion into a short sorted list.
        let mut peaks = [(0.0_f32, 0_usize); N];
        let mut found = 0;
        for bin in 2..BINS - 2 {
            let p = self.power[bin];
            let is_peak = p > self.power[bin - 1]
                && p >= self.power[bin + 1]
                && p > self.power[bin - 2]
                && p > self.power[bin + 2];
            if !is_peak || (found == N && p <= peaks[N - 1].0) {
                continue;
            }
            let at = peaks[..found].partition_point(|q| q.0 > p);
            found = (found + 1).min(N);
            peaks[at..found].rotate_right(1);
            peaks[at] = (p, bin);
        }

        let mut taken = [false; N];
        let mut next = Partials {
            amp: Lanes::ZERO,
            ..self.now
        };
        let mut fresh = [(0.0, 0.0, 0.0); N];
        let mut unmatched = 0;
        for &(power, bin) in &peaks[..found] {
            // A Hann window halves the amplitude of a sine, a real transform splits it again.
            let amp = power.sqrt() * 4.0 / SIZE as f32;
            if amp < FLOOR {
                continue;
            }
            let offset = -(self.derived[bin] * self.spectrum[bin].conj()).im / power;
            let hz = (bin as f32 + offset.clamp(-1.0, 1.0)) * sr / SIZE as f32;
            // The main lobe spans two bins on either side; what lies around it is noise.
            let sum = |r: usize| -> f32 {
                self.power[bin.saturating_sub(r)..=(bin + r).min(BINS - 1)]
                    .iter()
                    .sum()
            };
            let (lobe, around) = (sum(2), sum(6));
            let noise = ((around - lobe) / around * 2.0).clamp(0.0, 1.0);
            // Scalloping: a partial between two bins peaks lower than its amplitude.
            let amp = amp * (lobe / power / 1.5).sqrt();
            let nearest = (0..N)
                .filter(|&i| !taken[i] && self.now.amp[i] > 0.0)
                .map(|i| (i, 12.0 * (hz / self.now.hz[i]).log2().abs()))
                .min_by(|a, b| a.1.total_cmp(&b.1));
            match nearest {
                Some((i, distance)) if distance < SAME_PARTIAL => {
                    taken[i] = true;
                    (next.hz[i], next.amp[i], next.noise[i]) = (hz, amp, noise);
                }
                _ => {
                    fresh[unmatched] = (hz, amp, noise);
                    unmatched += 1;
                }
            }
        }
        // New partials take lanes that are silent; a lane still fading out waits a frame.
        for &(hz, amp, noise) in &fresh[..unmatched] {
            if let Some(i) = (0..N).find(|&i| !taken[i] && self.now.amp[i] == 0.0) {
                taken[i] = true;
                (next.hz[i], next.amp[i], next.noise[i]) = (hz, amp, noise);
            }
        }
        self.now = next;
    }

    /// Lanes from the lowest to the highest partial, silent ones last.
    fn by_pitch(&self) -> [usize; N] {
        let mut order: [usize; N] = std::array::from_fn(|i| i);
        let key = |i: usize| {
            if self.now.amp[i] > 0.0 {
                self.now.hz[i]
            } else {
                f32::MAX
            }
        };
        order.sort_unstable_by(|a, b| key(*a).total_cmp(&key(*b)));
        order
    }
}

/// The analysis half of MORPH.
struct Analysis {
    fft: Fft,
    window: Vec<f32>,
    derivative: Vec<f32>,
    main: Tracker,
    side: Tracker,
    fill: usize,
    /// Results wait one hop here, so that with the frame's own delay and the glide to them the
    /// output is late by exactly the reported latency.
    waiting: Partials,
    heading: Partials,
    leaving: Partials,
}

pub struct Loris {
    sr: f32,
    phase: SimdLanes,
    /// Cycles per sample.
    speed: Ramp<N>,
    amp: Ramp<N>,
    tone: Ramp<N>,
    hiss: Ramp<N>,
    shape: Glide,
    headroom: Glide,
    stereo: [Stereo; N],
    noise: Rng,
    noise_low: [SimdLanes; 2],
    noise_coef: f32,
    noise_scale: f32,
    filter: Svf<N>,
    filter_g: Ramp<N>,
    filter_k: Ramp<N>,
    select: Glide,
    env: SimdLanes,
    follow: SimdLanes,
    react: f32,
    ring: f32,
    last_x: SimdLanes,
    levels: SimdLanes,
    analysis: Analysis,
    morphing: bool,
    lanes: usize,
    fresh: bool,
}

impl Loris {
    #[must_use]
    pub fn new(sr: f32) -> Self {
        let window = hann(SIZE);
        let derivative = (0..SIZE)
            .map(|i| 0.5 * (TAU * i as f32 / SIZE as f32).sin())
            .collect();
        // Two equal one-pole filters; the variance of their output for white noise in -1..1.
        let a = 1.0 - (-TAU * NOISE_HZ / sr).exp();
        let b = 1.0 - a;
        let b2 = f64::from(b * b);
        let variance = f64::from(a).powi(4) * (1.0 + b2) / (1.0 - b2).powi(3) / 3.0;
        Self {
            sr,
            phase: Lanes::ZERO,
            speed: Ramp::default(),
            amp: Ramp::default(),
            tone: Ramp::default(),
            hiss: Ramp::default(),
            shape: Glide::default(),
            headroom: Glide::default(),
            stereo: [[1.0, 0.0]; N],
            noise: Rng::new(0x10_215),
            noise_low: [Lanes::ZERO; 2],
            noise_coef: a,
            noise_scale: variance.sqrt().recip() as f32,
            filter: Svf::default(),
            filter_g: Ramp::default(),
            filter_k: Ramp::default(),
            select: Glide::default(),
            env: Lanes::ZERO,
            follow: Lanes::ZERO,
            react: 1.0,
            ring: 0.0,
            last_x: Lanes::ZERO,
            levels: Lanes::ZERO,
            analysis: Analysis {
                fft: Fft::new(SIZE),
                window,
                derivative,
                main: Tracker::new(),
                side: Tracker::new(),
                fill: 0,
                waiting: Partials::default(),
                heading: Partials::default(),
                leaving: Partials::default(),
            },
            morphing: false,
            lanes: 1,
            fresh: true,
        }
    }

    pub fn levels(&self) -> SimdLanes {
        self.levels
    }

    fn set(&mut self, hz: &SimdLanes, amp: &SimdLanes, noise: &SimdLanes) {
        let (mut speed, mut tone, mut hiss) = (Lanes::ZERO, Lanes::ZERO, Lanes::ZERO);
        let mut level = *amp;
        for i in 0..N {
            speed[i] = hz[i] / self.sr;
            if speed[i] > 0.45 {
                level[i] = 0.0;
                speed[i] = 0.45;
            }
            let beta = noise[i].clamp(0.0, 1.0);
            tone[i] = (1.0 - beta).sqrt();
            hiss[i] = (2.0 * beta).sqrt();
        }
        self.speed.aim(&speed, self.fresh);
        self.amp.aim(&level, self.fresh);
        self.tone.aim(&tone, self.fresh);
        self.hiss.aim(&hiss, self.fresh);
    }

    fn control_gen(&mut self, f: &Frame) {
        let axes = E.axes();
        let ratio = f.knob(E, k::RATIO);
        let (mut hz, mut amp, mut noise) = (Lanes::ZERO, Lanes::ZERO, Lanes::ZERO);
        let (mut g, mut q) = (Lanes::ZERO, Lanes::splat(1.0));
        let select = f.knobs[k::SELECT][0];
        for i in 0..f.lanes {
            let pitch = axes[0].map.value(f.x[i]);
            hz[i] = pitch * f.lane_knob(E, k::RATIO, i);
            amp[i] = f.gain(E, i);
            noise[i] = f.y[i];
            g[i] = svf_g(pitch, self.sr);
            q[i] = 1.0 / (0.5 * 80.0_f32.powf(select));
            self.follow[i] = f.lane_knob(E, k::FOLLOW, i) * 0.01;
            // Without a frequency, moving a cursor still turns its phase: agitated cursors then
            // click once per turn, which is what plucks a comb bank.
            if ratio < 0.02 && !self.fresh {
                let turn = (f.x[i] - self.last_x[i]) * 4.0;
                hz[i] += turn * self.sr / SUB_BLOCK as f32;
            }
            self.last_x[i] = f.x[i];
        }
        self.set(&hz, &amp, &noise);
        self.filter_g.aim(&g, self.fresh);
        self.filter_k.aim(&q, self.fresh);
        self.select.aim((select * 5.0).min(1.0), self.fresh);
        let react = f.knob(E, k::REACT) * 0.001;
        self.react = one_pole(react, self.sr);
        self.ring = (1.0 - react / 0.002).clamp(0.0, 1.0);
    }

    fn control_morph(&mut self, f: &Frame) {
        let (from, to) = (self.analysis.leaving, self.analysis.heading);
        // Where the partials are at the end of this sub-block, on the way from one frame's to
        // the next one's.
        let t = ((self.analysis.fill + SUB_BLOCK) as f32 / HOP as f32).min(1.0);
        let (mut hz, mut amp, mut noise) = (to.hz, to.amp, to.noise);
        for i in 0..N {
            if from.amp[i] > 0.0 {
                hz[i] = from.hz[i] + (to.hz[i] - from.hz[i]) * t;
                noise[i] = from.noise[i] + (to.noise[i] - from.noise[i]) * t;
            }
            amp[i] = from.amp[i] + (to.amp[i] - from.amp[i]) * t;
        }
        for i in 0..N {
            if i < f.lanes {
                // The middle of the pad leaves a partial as it was found.
                hz[i] *= ((f.x[i] - 0.5) * 4.0).exp2();
                amp[i] *= 10.0_f32.powf((f.y[i] - 0.5) * 2.4) * f.gain(E, i);
            } else {
                amp[i] = 0.0;
            }
        }
        self.set(&hz, &amp, &noise);
        self.follow = Lanes::ZERO;
        self.ring = 0.0;
    }

    /// A frame is complete: find its partials, and head for those of the frame before.
    fn hop(&mut self, morph: f32) {
        let a = &mut self.analysis;
        a.main
            .analyse(&mut a.fft, &a.window, &a.derivative, self.sr);
        a.side
            .analyse(&mut a.fft, &a.window, &a.derivative, self.sr);
        a.leaving = a.heading;
        a.heading = a.waiting;
        // Partials pair up in order of pitch: the lowest of one turns into the lowest of the
        // other. One without a partner fades where it is.
        let (mine, other) = (a.main.by_pitch(), a.side.by_pitch());
        for (m, s) in mine.into_iter().zip(other) {
            let (am, asd) = (a.main.now.amp[m], a.side.now.amp[s]);
            let (hm, hs) = (a.main.now.hz[m], a.side.now.hz[s]);
            let (from, to) = match (am > 0.0, asd > 0.0) {
                (true, true) => (hm, hs),
                (false, true) => (hs, hs),
                _ => (hm, hm),
            };
            a.waiting.hz[m] = from * (to / from).powf(morph);
            a.waiting.amp[m] = am + (asd - am) * morph;
            a.waiting.noise[m] =
                a.main.now.noise[m] + (a.side.now.noise[s] - a.main.now.noise[m]) * morph;
        }
    }
}

impl Process for Loris {
    fn reset(&mut self) {
        self.analysis.main.reset();
        self.analysis.side.reset();
        self.analysis.fill = 0;
        self.analysis.waiting = Partials::default();
        self.analysis.heading = Partials::default();
        self.analysis.leaving = Partials::default();
        self.filter = Svf::default();
        self.env = Lanes::ZERO;
        self.levels = Lanes::ZERO;
        self.noise_low = [Lanes::ZERO; 2];
        for i in 0..N {
            // Spread phases keep a stack of partials from starting with one tall peak.
            self.phase[i] = (i as f32 * 0.618_034).fract();
        }
        self.fresh = true;
    }

    fn control(&mut self, f: &Frame, cx: &Context) {
        self.morphing = cx.spectral;
        for i in 0..f.lanes {
            self.stereo[i] = f.stereo(i);
        }
        self.lanes = f.lanes;
        if self.morphing {
            if self.analysis.fill >= HOP {
                self.analysis.fill -= HOP;
                self.hop(f.knobs[k::MORPH][0]);
            }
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
        let mut peak = SimdLanes::ZERO;
        for ((x, s), out) in main.iter().zip(side).zip(out) {
            let mono = 0.5 * (x[0] + x[1]);
            let mut level = SimdLanes::splat(1.0);
            if self.morphing {
                self.analysis.main.history.push(mono);
                self.analysis.side.history.push(0.5 * (s[0] + s[1]));
                self.analysis.fill += 1;
            } else {
                self.filter_g.tick();
                self.filter_k.tick();
                let select = self.select.tick();
                let input = Lanes::splat(mono);
                let (_, band) = self
                    .filter
                    .tick(&input, &self.filter_g.now, &self.filter_k.now);
                for i in 0..N {
                    let v = mono + (band[i] * self.filter_k.now[i] - mono) * select;
                    self.env[i] += (v.abs() - self.env[i]) * self.react;
                    // With no time to react the input multiplies the carrier: ring modulation.
                    let e = (self.env[i] + (v - self.env[i]) * self.ring) * FOLLOW_MAKEUP;
                    let a = self.follow[i];
                    level[i] = if a >= 0.0 {
                        1.0 - a + a * e
                    } else {
                        (1.0 + a * e.abs().min(1.0)).max(0.0)
                    };
                }
            }
            self.speed.tick();
            self.amp.tick();
            self.tone.tick();
            self.hiss.tick();
            let shape = self.shape.tick();
            let head = self.headroom.tick();
            // Sine to triangle over the first half, triangle to pulse over the second.
            let (to_tri, to_pulse) = ((shape * 2.0).min(1.0), (shape * 2.0 - 1.0).max(0.0));
            let mut white = SimdLanes::ZERO;
            for v in &mut white.0 {
                *v = self.noise.bipolar();
            }
            let mut y = SimdLanes::ZERO;
            for i in 0..N {
                let c = self.noise_coef;
                self.noise_low[0][i] += c * (white[i] - self.noise_low[0][i]);
                self.noise_low[1][i] += c * (self.noise_low[0][i] - self.noise_low[1][i]);
                let zeta = self.noise_low[1][i] * self.noise_scale;

                let step = self.speed.now[i];
                let p = self.phase[i] + step;
                let turns = floor(p);
                let p = p - turns;
                self.phase[i] = p;
                let sine = sin_turns(p);
                let quarter = p + 0.25;
                let tri = 1.0 - 4.0 * (quarter - floor(quarter) - 0.5).abs();
                let mut v = sine + (tri - sine) * to_tri;
                // One sample per turn, whichever way the phase runs.
                let pulse = if turns == 0.0 { 0.0 } else { 1.0 };
                v += (pulse - v) * to_pulse;
                y[i] =
                    v * (self.tone.now[i] + self.hiss.now[i] * zeta) * self.amp.now[i] * level[i];
                peak[i] = peak[i].max(y[i].abs());
            }
            let mut sum = [0.0; 2];
            for i in 0..self.lanes {
                sum[0] += y[i] * self.stereo[i][0];
                sum[1] += y[i] * self.stereo[i][1];
            }
            *out = sum.map(|v| v * head);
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
        assert!((tone(&clean, 1000.0, 48e3) - 1.0).abs() < 0.02);
        s.bank.y[0] = 0.5;
        let noisy = run(&s, &silence);
        assert!(tone(&noisy, 1000.0, 48e3) < 0.85);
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
        let clicks = left(&out).iter().filter(|v| v.abs() > 0.5).count();
        assert!((10..400).contains(&clicks), "{clicks}");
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
        // Spread 1 puts sin(45 deg) on each side.
        let got = tone(&dry[24_000..], 400.0, 48e3);
        assert!((0.25..0.32).contains(&got), "{got}");
        assert!(tone(&morph(1.0, &a, &b)[24_000..], 900.0, 48e3) > 0.25);
        let half = morph(0.5, &a, &b);
        assert!(tone(&half[24_000..], 600.0, 48e3) > 0.25);
        assert!(tone(&half[24_000..], 400.0, 48e3) < 0.02);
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
}
