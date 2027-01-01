//! CHISEL: up to sixteen band-pass and band-reject filters drawn on the spectrum.
//!
//! A cursor is a band around its pitch. A positive width passes the band, a negative one cuts
//! it out. All bands together replace the input; with cuts only, the input runs through them.
//!
//! Two forms share one set of band edges. LINEAR multiplies the spectrum of overlapping
//! 2048-sample frames and is late by exactly that much. MIN runs state-variable filters without
//! latency; its slopes are 12 dB per octave whatever Slope says, and it has no Flip.

use realfft::num_complex::Complex32;

use super::{Context, Frame, Process, Stereo};
use crate::dsp::cursor::{MAX_CURSORS, SimdLanes};
use crate::dsp::filter::{Glide, Ramp, Svf, one_pole, svf_g};
use crate::dsp::spec::{Engine, knob::chisel as k};
use crate::dsp::stft::{Fft, History, OVERLAP, OverlapAdd, hann, size};

const N: usize = MAX_CURSORS;
const E: Engine = Engine::Chisel;
/// Widths under this fade a band out, so that crossing zero does not click.
const THIN: f32 = 0.5;
/// Brings typical side-band levels up to a gain near 1.
const ENV_MAKEUP: f32 = 4.0;

/// One cursor's band.
#[derive(Clone, Copy, Debug, Default)]
struct Band {
    /// Edges in Hz.
    low: f32,
    high: f32,
    /// 0..=1: how much this band passes, or cuts.
    pass: f32,
    cut: f32,
    gain: f32,
}

impl Band {
    fn new(center: f32, width: f32, gain: f32, weight: f32) -> Self {
        // At the left edge of the pad the whole width lies above: the band becomes a low-pass
        // with a cutoff that reaches 20 kHz, and the cut a high-pass.
        let (low, high) = if center <= 20.5 {
            (0.0, 20.0 * (width.abs() / 6.0).exp2())
        } else {
            let half = (width.abs() / 24.0).exp2();
            (center / half, center * half)
        };
        let amount = (width.abs() / THIN).min(1.0) * weight;
        Self {
            low,
            high,
            pass: if width > 0.0 { amount } else { 0.0 },
            cut: if width < 0.0 { amount } else { 0.0 },
            gain,
        }
    }
}

/// How the side input's level `env` in a band scales that band.
#[inline(always)]
fn envelope_gain(env: f32, amount: f32) -> f32 {
    let env = env * ENV_MAKEUP;
    if amount >= 0.0 {
        1.0 + amount * (env - 1.0)
    } else {
        (1.0 + amount * env.min(1.0)).max(0.0)
    }
}

/// Filters without latency.
#[derive(Default)]
struct MinPhase {
    high_g: Ramp<N>,
    low_g: Ramp<N>,
    damp: Ramp<N>,
    level: Ramp<N>,
    /// 0 where the band has no lower edge.
    has_low: Ramp<N>,
    main: [Svf<N>; 2],
    side: [Svf<N>; 2],
    env: SimdLanes,
    /// Two staggered notches per cut, for each channel.
    notch: [[Svf<N>; 2]; 2],
    notch_g: [Ramp<N>; 2],
    notch_k: Ramp<N>,
    notch_mix: [Ramp<N>; 2],
}

/// The spectral form.
struct Linear {
    size: usize,
    fft: Fft,
    window: Vec<f32>,
    input: [History; 2],
    side: History,
    output: [OverlapAdd; 2],
    x: [Vec<Complex32>; 2],
    s: Vec<Complex32>,
    y: [Vec<Complex32>; 2],
    /// Pitch of every bin in semitones above 1 Hz.
    pitch: Vec<f32>,
    fill: usize,
    frames: u32,
}

pub struct Chisel {
    sr: f32,
    bands: [Band; N],
    stereo: [Stereo; N],
    env_amount: SimdLanes,
    slope: f32,
    bump: f32,
    flip: SimdLanes,
    dry: Glide,
    lanes: usize,
    cuts: bool,
    env_rate: f32,
    min: MinPhase,
    linear: Linear,
    spectral: bool,
    fresh: bool,
}

fn semitones(hz: f32) -> f32 {
    12.0 * hz.max(1.0).log2()
}

impl Chisel {
    #[must_use]
    pub fn new(sr: f32) -> Self {
        let size = size(sr);
        let bins = || vec![Complex32::default(); size / 2 + 1];
        Self {
            sr,
            bands: [Band::default(); N],
            stereo: [[1.0, 0.0]; N],
            env_amount: SimdLanes::ZERO,
            slope: 1.0,
            bump: 0.0,
            flip: SimdLanes::ZERO,
            dry: Glide::default(),
            lanes: 1,
            cuts: false,
            env_rate: one_pole(0.012, sr),
            min: MinPhase::default(),
            linear: Linear {
                size,
                fft: Fft::new(size),
                window: hann(size).into_iter().map(f32::sqrt).collect(),
                input: [0, 1].map(|_| History::new(size)),
                side: History::new(size),
                output: [0, 1].map(|_| OverlapAdd::new(size)),
                x: [bins(), bins()],
                s: bins(),
                y: [bins(), bins()],
                pitch: (0..=size / 2)
                    .map(|b| semitones(b as f32 * sr / size as f32))
                    .collect(),
                fill: 0,
                frames: 0,
            },
            spectral: false,
            fresh: true,
        }
    }

    fn control_min(&mut self) {
        let m = &mut self.min;
        let q = std::f32::consts::FRAC_1_SQRT_2 * (1.0 + 8.0 * self.bump * self.bump);
        let mut t = [SimdLanes::ZERO; 5];
        let mut notch = [SimdLanes::ZERO; 5];
        for (i, b) in self.bands.iter().enumerate().take(self.lanes) {
            t[0][i] = svf_g(b.low.max(1.0), self.sr);
            t[1][i] = svf_g(b.high, self.sr);
            t[2][i] = 1.0 / q;
            t[3][i] = b.pass * b.gain;
            t[4][i] = if b.low > 0.0 { 1.0 } else { 0.0 };
            // Two notches an eighth of the width off the centre, wide enough to meet.
            let low = b.low.max(1.0);
            let center = (low * b.high).sqrt();
            let apart = (b.high / low).powf(0.12);
            notch[0][i] = svf_g(center / apart, self.sr);
            notch[1][i] = svf_g(center * apart, self.sr);
            notch[2][i] = ((b.high - low) / center).clamp(0.02, 20.0);
            for c in 0..2 {
                // `stereo` is [1, 0] when isolated and [0.7, 0.7] when shared: scale to 1.
                let share = self.stereo[i][c] / self.stereo[i][0].max(self.stereo[i][1]);
                notch[3 + c][i] = b.cut * share;
            }
        }
        let jump = self.fresh;
        m.high_g.aim(&t[0], jump);
        m.low_g.aim(&t[1], jump);
        m.damp.aim(&t[2], jump);
        m.level.aim(&t[3], jump);
        m.has_low.aim(&t[4], jump);
        m.notch_g[0].aim(&notch[0], jump);
        m.notch_g[1].aim(&notch[1], jump);
        m.notch_k.aim(&notch[2], jump);
        m.notch_mix[0].aim(&notch[3], jump);
        m.notch_mix[1].aim(&notch[4], jump);
    }

    fn process_min(&mut self, main: &[Stereo], side: &[Stereo], out: &mut [Stereo]) {
        let m = &mut self.min;
        let follow = self.env_amount.0.iter().any(|a| *a != 0.0);
        for ((x, s), out) in main.iter().zip(side).zip(out) {
            for r in [
                &mut m.high_g,
                &mut m.low_g,
                &mut m.damp,
                &mut m.level,
                &mut m.has_low,
            ] {
                r.tick();
            }
            let mut x = *x;
            if self.cuts {
                let [ga, gb] = &mut m.notch_g;
                ga.tick();
                gb.tick();
                m.notch_k.tick();
                for (c, x) in x.iter_mut().enumerate() {
                    m.notch_mix[c].tick();
                    for i in 0..self.lanes {
                        let depth = m.notch_mix[c].now[i];
                        if depth < 1e-5 {
                            continue;
                        }
                        let kq = m.notch_k.now[i];
                        let [first, second] = &mut m.notch[c];
                        let (_, band) = first.tick_one(i, *x, ga.now[i], kq);
                        let y = *x - kq * band;
                        let (_, band) = second.tick_one(i, y, gb.now[i], kq);
                        *x += (y - kq * band - *x) * depth;
                    }
                }
            }
            let mut mono = SimdLanes::ZERO;
            for i in 0..N {
                mono[i] = self.stereo[i][0] * x[0] + self.stereo[i][1] * x[1];
            }
            let band = |f: &mut [Svf<N>; 2], x: &SimdLanes| {
                let (low, mid) = f[0].tick(x, &m.high_g.now, &m.damp.now);
                let mut high = SimdLanes::ZERO;
                for i in 0..N {
                    high[i] = x[i] - (m.damp.now[i] * mid[i] + low[i]) * m.has_low.now[i];
                }
                f[1].tick(&high, &m.low_g.now, &m.damp.now).0
            };
            let mut y = band(&mut m.main, &mono);
            if follow {
                let side = SimdLanes::splat(0.5 * (s[0] + s[1]));
                let e = band(&mut m.side, &side);
                for i in 0..N {
                    m.env[i] += (e[i] * e[i] - m.env[i]) * self.env_rate;
                    y[i] *= envelope_gain(m.env[i].max(0.0).sqrt(), self.env_amount[i]);
                }
            }
            let dry = self.dry.tick();
            let mut sum = x.map(|v| v * dry);
            for i in 0..self.lanes {
                let v = y[i] * m.level.now[i];
                sum[0] += v * self.stereo[i][0];
                sum[1] += v * self.stereo[i][1];
            }
            *out = sum;
        }
    }

    #[inline(always)]
    fn shape(&self, pitch: f32, low: f32, high: f32) -> f32 {
        shape(pitch, (low, high), self.slope, self.bump)
    }

    fn spectral_frame(&mut self) {
        for c in 0..2 {
            let l = &mut self.linear;
            l.fft.forward(l.input[c].iter(), &l.window, &mut l.x[c]);
        }
        let follow = self.env_amount.0.iter().any(|a| *a != 0.0);
        if follow {
            let l = &mut self.linear;
            l.fft.forward(l.side.iter(), &l.window, &mut l.s);
        }
        // Cuts first, on the input of each channel.
        for i in 0..self.lanes {
            let b = self.bands[i];
            if b.cut <= 0.0 {
                continue;
            }
            let (low, high) = edges(&b);
            let (from, to) = self.reach(&b);
            for c in 0..2 {
                let depth = b.cut * self.stereo[i][c] / self.stereo[i][0].max(self.stereo[i][1]);
                for bin in from..to {
                    // A cut has no bump, or it would boost what it is there to remove.
                    let s = self.shape(self.linear.pitch[bin], low, high).min(1.0);
                    self.linear.x[c][bin] *= 1.0 - depth * s;
                }
            }
        }
        let dry = self.dry.now;
        for c in 0..2 {
            for bin in 0..self.linear.pitch.len() {
                self.linear.y[c][bin] = self.linear.x[c][bin] * dry;
            }
        }
        for i in 0..self.lanes {
            let b = self.bands[i];
            if b.pass <= 0.0 {
                continue;
            }
            let (low, high) = edges(&b);
            let (from, to) = self.reach(&b);
            let mut gain = b.pass * b.gain;
            if follow {
                let power: f32 = (from..to)
                    .map(|bin| {
                        let s = self.shape(self.linear.pitch[bin], low, high);
                        self.linear.s[bin].norm_sqr() * s * s
                    })
                    .sum();
                // Parseval, for a square-root Hann window (mean square 1/2).
                let rms = (4.0 * power).sqrt() / self.linear.size as f32;
                gain *= envelope_gain(rms, self.env_amount[i]);
            }
            let [gl, gr] = self.stereo[i];
            let flip = self.flip[i];
            // Twice the centre bin: a bin `b` mirrors to `mirror - b`.
            let hz = self.sr / self.linear.size as f32;
            let mirror = ((b.low.max(hz) + b.high.min(self.sr * 0.5)) / hz).round() as usize;
            for bin in from..to {
                let l = &self.linear;
                let mut v = l.x[0][bin] * gl + l.x[1][bin] * gr;
                if flip > 0.0 {
                    let other = mirror.wrapping_sub(bin);
                    let flipped = if other < l.pitch.len() {
                        // Moving a bin changes how far its phase must turn per hop. A quarter
                        // window hop makes that a multiple of 90 degrees.
                        let w = l.x[0][other] * gl + l.x[1][other] * gr;
                        quarter_turns(w.conj(), (bin + other) as u32 * l.frames)
                    } else {
                        Complex32::default()
                    };
                    v += (flipped - v) * flip;
                }
                v *= gain * self.shape(l.pitch[bin], low, high);
                self.linear.y[0][bin] += v * gl;
                self.linear.y[1][bin] += v * gr;
            }
        }
        let l = &mut self.linear;
        for c in 0..2 {
            let frame = l.fft.inverse(&mut l.y[c]);
            l.output[c].add(frame, &l.window);
        }
        l.frames = l.frames.wrapping_add(1);
    }

    /// The bins a band can touch.
    fn reach(&self, b: &Band) -> (usize, usize) {
        let wide = (self.slope / 12.0).exp2();
        let bin = self.linear.size as f32 / self.sr;
        let from = (b.low / wide * bin) as usize;
        let to = (b.high * wide * bin) as usize + 2;
        let bins = self.linear.pitch.len();
        (from.min(bins), to.min(bins))
    }
}

/// The share of a band at `pitch`, with raised-cosine edges `slope` wide and a bump on them.
#[inline(always)]
fn shape(pitch: f32, (low, high): (f32, f32), slope: f32, bump: f32) -> f32 {
    let edge = |over: f32| {
        let t = (over / slope + 0.5).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t)
    };
    let near = |off: f32| {
        let t = off / 1.5;
        1.0 / (1.0 + t * t * t * t)
    };
    let peak = bump * 3.0 * (near(pitch - low) + near(pitch - high)).min(1.0);
    edge(pitch - low) * edge(high - pitch) * (1.0 + peak)
}

/// The gain of all cursors together at each of `pitches` (semitones above 1 Hz), for the
/// editor. Leaves out X-ENV and Flip, and draws MIN's fixed slopes as an octave wide.
pub fn response(
    f: &Frame,
    f0: f32,
    pitches: impl Iterator<Item = f32>,
) -> impl Iterator<Item = f32> {
    let axes = E.axes();
    let track = if f.step(E, k::TRACK) == 1 {
        12.0 * (f0 / 261.626).log2()
    } else {
        0.0
    };
    let bands: [Band; N] = std::array::from_fn(|i| {
        if i >= f.lanes {
            return Band::default();
        }
        let shift = track + f.lane_knob(E, k::TRANSPOSE, i);
        Band::new(
            axes[0].map.value(f.x[i]) * (shift / 12.0).exp2(),
            axes[1].map.value(f.y[i]),
            axes[2].map.value(f.z[i]),
            f.weight[i],
        )
    });
    let min = f.step(E, k::PHASE_MODE) == 1;
    let slope = if min { 12.0 } else { f.knob(E, k::SLOPE) };
    let bump = f.knobs[k::BUMP][0];
    pitches.map(move |pitch| {
        let (mut dry, mut cut, mut pass) = (1.0, 1.0, 0.0);
        for b in &bands {
            if b.pass > 0.0 {
                dry *= 1.0 - b.pass;
                pass += b.pass * b.gain * shape(pitch, edges(b), slope, bump);
            } else if b.cut > 0.0 {
                cut *= 1.0 - b.cut * shape(pitch, edges(b), slope, bump).min(1.0);
            }
        }
        cut * (dry + pass)
    })
}

/// A band's edges in semitones; no lower edge is far below bin 0.
fn edges(b: &Band) -> (f32, f32) {
    let low = if b.low > 0.0 {
        semitones(b.low)
    } else {
        -1000.0
    };
    (low, semitones(b.high))
}

/// `v` turned by `n` quarter turns.
#[inline(always)]
fn quarter_turns(v: Complex32, n: u32) -> Complex32 {
    match n % 4 {
        0 => v,
        1 => Complex32::new(-v.im, v.re),
        2 => -v,
        _ => Complex32::new(v.im, -v.re),
    }
}

impl Process for Chisel {
    fn reset(&mut self) {
        self.min = MinPhase::default();
        let l = &mut self.linear;
        l.input.iter_mut().for_each(History::reset);
        l.side.reset();
        l.output.iter_mut().for_each(OverlapAdd::reset);
        l.fill = 0;
        self.fresh = true;
    }

    fn control(&mut self, f: &Frame, cx: &Context) {
        let axes = E.axes();
        let track = if f.step(E, k::TRACK) == 1 {
            12.0 * (cx.f0 / 261.626).log2()
        } else {
            0.0
        };
        self.spectral = cx.spectral;
        let mut dry = 1.0;
        for i in 0..f.lanes {
            let shift = track + f.lane_knob(E, k::TRANSPOSE, i);
            let center = axes[0].map.value(f.x[i]) * (shift / 12.0).exp2();
            let width = axes[1].map.value(f.y[i]);
            let gain = axes[2].map.value(f.z[i]);
            self.bands[i] = Band::new(center.min(self.sr * 0.47), width, gain, f.weight[i]);
            dry *= 1.0 - self.bands[i].pass;
            self.stereo[i] = f.stereo(i);
            self.env_amount[i] = f.lane_knob(E, k::X_ENV, i) * 0.01;
            self.flip[i] = f.knobs[k::FLIP][i];
        }
        self.bands[f.lanes..].fill(Band::default());
        self.lanes = f.lanes;
        // Cuts still fade out for one sub-block after the last one is gone.
        let cuts = self.bands.iter().any(|b| b.cut > 0.0);
        self.cuts = cuts
            || self.min.notch_mix[0].now.0.iter().any(|v| *v > 1e-5)
            || self.min.notch_mix[1].now.0.iter().any(|v| *v > 1e-5);
        self.slope = f.knob(E, k::SLOPE);
        self.bump = f.knobs[k::BUMP][0];
        self.dry.aim(dry, self.fresh || self.spectral);
        if !self.spectral {
            self.control_min();
        }
        self.fresh = false;
    }

    fn process(&mut self, main: &[Stereo], side: &[Stereo], out: &mut [Stereo]) {
        if !self.spectral {
            self.process_min(main, side, out);
            return;
        }
        for ((x, s), out) in main.iter().zip(side).zip(out) {
            let l = &mut self.linear;
            *out = [l.output[0].pop(), l.output[1].pop()];
            l.input[0].push(x[0]);
            l.input[1].push(x[1]);
            l.side.push(0.5 * (s[0] + s[1]));
            l.fill += 1;
            if l.fill == l.size / OVERLAP {
                l.fill = 0;
                self.spectral_frame();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::*;
    use super::*;
    use crate::dsp::scene::SlotScene;

    const SR: f32 = 48_000.0;

    fn band(hz: f32, width: f32) -> SlotScene {
        let mut s = SlotScene::new(E);
        let [x, y, z] = E.axes();
        s.bank.x[0] = x.map.norm(hz);
        s.bank.y[0] = y.map.norm(width);
        s.bank.z[0] = z.map.norm(1.0);
        s.knobs[k::SLOPE] = E.knobs()[k::SLOPE].map.norm(1.0);
        s.spread = 1.0;
        s
    }

    fn gain_at(s: &SlotScene, hz: f32, spectral: bool) -> f64 {
        let cx = Context {
            spectral,
            ..context(SR)
        };
        let out = render(
            &mut Chisel::new(SR),
            &frame(s),
            &cx,
            &sine(24_000, hz, SR, 0.5),
        );
        tone(&left(&out)[9600..], f64::from(hz), 48e3) / 0.5
    }

    #[test]
    fn positive_width_passes_and_negative_cuts_in_both_forms() {
        for spectral in [false, true] {
            let pass = band(1000.0, 24.0);
            assert!((0.8..1.15).contains(&gain_at(&pass, 1000.0, spectral)));
            assert!(gain_at(&pass, 60.0, spectral) < 0.05);
            assert!(gain_at(&pass, 15_000.0, spectral) < 0.05);
            let cut = band(1000.0, -12.0);
            assert!(gain_at(&cut, 1000.0, spectral) < 0.1, "{spectral}");
            assert!((0.8..1.15).contains(&gain_at(&cut, 60.0, spectral)));
            assert!((0.8..1.15).contains(&gain_at(&cut, 12_000.0, spectral)));
        }
    }

    #[test]
    fn the_drawn_response_is_the_one_heard() {
        let s = band(1000.0, 24.0);
        for hz in [300.0, 1000.0, 1800.0, 5000.0] {
            let drawn = response(&frame(&s), 261.6, std::iter::once(semitones(hz)))
                .next()
                .expect("one value");
            let heard = gain_at(&s, hz, true);
            assert!(
                (f64::from(drawn) - heard).abs() < 0.12,
                "{hz}: {drawn} {heard}"
            );
        }
    }

    #[test]
    fn at_the_left_edge_the_width_is_a_cutoff() {
        for spectral in [false, true] {
            let low = band(20.0, 30.0); // 20 Hz * 2^5 = 640 Hz
            assert!(gain_at(&low, 100.0, spectral) > 0.85);
            assert!(gain_at(&low, 8000.0, spectral) < 0.05);
            let high = band(20.0, -30.0);
            assert!(gain_at(&high, 8000.0, spectral) > 0.85, "{spectral}");
        }
    }

    #[test]
    fn a_full_band_is_a_pure_delay_of_2048() {
        let mut s = band(20.0, 60.0);
        s.bank.active_count = 0;
        let cx = Context {
            spectral: true,
            ..context(SR)
        };
        let input = noise(12_000, 3);
        let mut f = frame(&s);
        f.lanes = 1;
        let out = render(&mut Chisel::new(SR), &f, &cx, &input);
        for i in 4096..12_000 {
            assert!((out[i][0] - input[i - 2048][0]).abs() < 1e-5);
        }
    }

    #[test]
    fn flip_mirrors_a_tone_around_the_centre() {
        let mut s = band(1500.0, 24.0); // 750 to 3000 Hz, mirrored around 1875 Hz
        s.knobs[k::FLIP] = 1.0;
        let cx = Context {
            spectral: true,
            ..context(SR)
        };
        let out = render(
            &mut Chisel::new(SR),
            &frame(&s),
            &cx,
            &sine(48_000, 1200.0, SR, 0.5),
        );
        let out = &left(&out)[9600..];
        let mirrored = 2.0 * 1875.0 - 1200.0;
        let near = (-24..=24)
            .map(|d| tone(out, mirrored + f64::from(d), 48e3))
            .fold(0.0, f64::max);
        assert!(near > 0.35, "{near}");
        assert!(tone(out, 1200.0, 48e3) < 0.02);
    }

    #[test]
    fn the_side_input_opens_or_ducks_its_own_band() {
        let mut s = band(1000.0, 12.0);
        let input = sine(24_000, 1000.0, SR, 0.5);
        let quiet = vec![[0.0; 2]; input.len()];
        for spectral in [false, true] {
            let mut run = |amount: f32, side: &[Stereo]| {
                s.knobs[k::X_ENV] = amount;
                let cx = Context {
                    spectral,
                    ..context(SR)
                };
                let f = frame(&s);
                rms(&left(&render_with(&mut Chisel::new(SR), &input, side, |_| {
                    (f, cx)
                }))[12_000..])
            };
            assert!(run(1.0, &quiet) < 1e-3);
            assert!(run(1.0, &input) > 0.2);
            assert!(run(0.0, &quiet) > 0.2);
            assert!(run(0.0, &input) < 0.02, "{spectral}");
        }
    }
}
