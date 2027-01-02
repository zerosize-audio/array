//! CHISEL: up to sixteen band-pass and band-reject filters drawn on the spectrum.
//!
//! A cursor is a band around its pitch. A positive width passes the band, a negative one cuts
//! it out. All bands together replace the input; with cuts only, the input runs through them.
//!
//! Two forms share one set of band edges. LINEAR multiplies the spectrum of overlapping
//! 2048-sample frames and is late by exactly that much. MIN runs state-variable filters without
//! latency; its slopes are 12 dB per octave whatever Slope says, and it has no Flip.
//!
//! A cursor on its own filters both channels alike, so that the sound stays as wide as it was.

use realfft::num_complex::Complex32;

use super::{Context, Frame, Process, Stereo};
use crate::dsp::cursor::{Lanes, MAX_CURSORS, SUB_BLOCK, SimdLanes, stereo_gains};
use crate::dsp::filter::{Glide, Ramp, Svf, one_pole, svf_g};
use crate::dsp::spec::{Engine, knob::chisel as k};
use crate::dsp::stft::{Fft, History, OVERLAP, OverlapAdd, hann, size};

const N: usize = MAX_CURSORS;
/// Lanes of the band-pass filters, a multiple of 8: the cursors, and the other ear of a lone one.
const V: usize = N + 8;
const EAR: usize = N;
const E: Engine = Engine::Chisel;
/// Widths under this fade a band out, so that crossing zero does not click.
const THIN: f32 = 0.5;
/// Seconds for a band of MIN to come or go, at the least. WIDTH can jump from a wide pass to a
/// wide cut, which swaps all there is to hear.
const TURN: f32 = 0.01;
/// Brings the level of a band, usually -30 to -20 dB, up to about 1.
const ENV_MAKEUP: f32 = 16.0;
/// The most that X-ENV opens a band.
const ENV_MOST: f32 = 2.0;
/// How much harder it pushes down.
const ENV_DUCK: f32 = 4.0;
/// How far BUMP raises the Q of MIN's edges: to 12 dB, as in LINEAR.
const MOST_Q: f32 = 5.65;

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

/// How the side input's level `env` in a band scales that band. Quiet sounds count in full, and
/// loud ones less and less.
#[inline(always)]
fn envelope_gain(env: f32, amount: f32) -> f32 {
    let env = env * ENV_MAKEUP;
    if amount >= 0.0 {
        1.0 + amount * (env * ENV_MOST / (env + ENV_MOST - 1.0) - 1.0)
    } else {
        let env = env * ENV_DUCK;
        1.0 + amount * env / (env + 1.0)
    }
}

/// The two filters of a band in MIN: a high-pass and a low-pass.
///
/// Together they are a second-order low-pass turned into a band-pass. In a wide band each sits on
/// its own edge. In a narrow one they move in and ring more, so that the edges stay where WIDTH
/// has them, and the centre stays at 1.
#[derive(Clone, Copy, Debug)]
struct Pair {
    high_g: f32,
    low_g: f32,
    damp: f32,
    /// What goes into each filter. Before the filter and not after it, or moving WIDTH would
    /// turn up what still rings.
    drive: f32,
}

impl Pair {
    fn new(b: &Band, bump: f32, sr: f32) -> Self {
        // BUMP as the Q of the edges, 1 for none. Bends before it gets too sharp.
        let q = 1.0 + 8.0 * bump * bump;
        let q = q / (1.0 + (q / MOST_Q).powi(8)).powf(0.125);
        let damp = std::f32::consts::SQRT_2 / q;
        let (low, high) = (svf_g(b.low.max(1.0), sr), svf_g(b.high, sr));
        if b.low <= 0.0 {
            return Self {
                high_g: low,
                low_g: high,
                damp,
                drive: 1.0,
            };
        }
        let center = (low * high).sqrt();
        let wide = ((high - low) / center).max(0.02);
        // The poles lie at `center * apart` and `center / apart`, with the same damping.
        let sum = 4.0 + wide * wide;
        let square = 0.5 * (sum + (sum * sum - 4.0 * (damp * wide).powi(2)).max(0.0).sqrt());
        let apart = 0.5 * (square.sqrt() + (square - 4.0).max(0.0).sqrt());
        Self {
            high_g: center / apart,
            low_g: center * apart,
            damp: damp * wide / square.sqrt(),
            drive: wide / apart,
        }
    }

    /// What the two do to a sine at `w`, the tangent of half its angle per sample.
    fn response(&self, has_low: bool, w: f32) -> Complex32 {
        let low = second_order(w / self.low_g, self.damp).inv();
        if !has_low {
            return low;
        }
        let at = w / self.high_g;
        low * second_order(at, self.damp).inv() * (-at * at * self.drive * self.drive)
    }
}

/// `s^2 + damp * s + 1` at `s = i * w`.
fn second_order(w: f32, damp: f32) -> Complex32 {
    Complex32::new(1.0 - w * w, damp * w)
}

/// The two staggered notches of a cut in MIN, an eighth of the width off the centre and wide
/// enough to meet: their `g`, and the damping of both.
fn notches(b: &Band, sr: f32) -> ([f32; 2], f32) {
    let low = b.low.max(1.0);
    let center = (low * b.high).sqrt();
    let apart = (b.high / low).powf(0.12);
    (
        [svf_g(center / apart, sr), svf_g(center * apart, sr)],
        ((b.high - low) / center).clamp(0.02, 20.0),
    )
}

/// Filters without latency.
#[derive(Default)]
struct MinPhase {
    high_g: Ramp<V>,
    low_g: Ramp<V>,
    damp: Ramp<V>,
    drive: Ramp<V>,
    level: Ramp<V>,
    /// 0 where the band has no lower edge.
    has_low: Ramp<V>,
    /// What a band takes from each channel, and gives to it.
    share: [Ramp<V>; 2],
    env_amount: Ramp<V>,
    main: [Svf<V>; 2],
    side: [Svf<V>; 2],
    env: Lanes<V>,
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
    /// How each cursor couples to the channels: as a pair of cursors does, and as it does alone.
    paired: [Stereo; N],
    stereo: [Stereo; N],
    /// 1 while there is a single cursor.
    alone: f32,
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
            paired: [[1.0, 0.0]; N],
            stereo: [[1.0, 0.0]; N],
            alone: 0.0,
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
        let jump = self.fresh;
        // A cursor that is gone fades out where it was.
        let keep = |r: &Ramp<V>| if jump { Lanes::ZERO } else { r.now };
        let mut high_g = keep(&m.high_g);
        let mut low_g = keep(&m.low_g);
        let mut damp = keep(&m.damp);
        let mut drive = keep(&m.drive);
        let mut has_low = keep(&m.has_low);
        let mut share = [keep(&m.share[0]), keep(&m.share[1])];
        let mut env_amount = keep(&m.env_amount);
        let mut level = Lanes::ZERO;
        for i in 0..self.lanes {
            let b = &self.bands[i];
            let pair = Pair::new(b, self.bump, self.sr);
            high_g[i] = pair.high_g;
            low_g[i] = pair.low_g;
            damp[i] = pair.damp;
            drive[i] = pair.drive;
            has_low[i] = if b.low > 0.0 { 1.0 } else { 0.0 };
            level[i] = b.pass * b.gain;
            (share[0][i], share[1][i]) = self.paired[i].into();
            env_amount[i] = self.env_amount[i];
        }
        for lanes in [
            &mut high_g,
            &mut low_g,
            &mut damp,
            &mut drive,
            &mut has_low,
            &mut env_amount,
        ] {
            lanes[EAR] = lanes[0];
        }
        level[EAR] = level[0] * self.alone;
        (share[0][EAR], share[1][EAR]) = (0.0, 1.0);
        // A band that was silent starts in its place.
        for i in 0..V {
            if m.level.now[i] == 0.0 {
                m.high_g.now[i] = high_g[i];
                m.low_g.now[i] = low_g[i];
                m.damp.now[i] = damp[i];
                m.drive.now[i] = drive[i];
                m.has_low.now[i] = has_low[i];
                m.share[0].now[i] = share[0][i];
                m.share[1].now[i] = share[1][i];
                m.env_amount.now[i] = env_amount[i];
            }
        }
        m.high_g.aim(&high_g, jump);
        m.low_g.aim(&low_g, jump);
        m.damp.aim(&damp, jump);
        m.drive.aim(&drive, jump);
        m.has_low.aim(&has_low, jump);
        m.share[0].aim(&share[0], jump);
        m.share[1].aim(&share[1], jump);
        m.env_amount.aim(&env_amount, jump);
        m.level.aim(&level, jump);

        let keep = |r: &Ramp<N>| if jump { Lanes::ZERO } else { r.now };
        let mut notch_g = [keep(&m.notch_g[0]), keep(&m.notch_g[1])];
        let mut notch_k = keep(&m.notch_k);
        let mut notch_mix = [Lanes::ZERO; 2];
        for (i, b) in self.bands.iter().enumerate().take(self.lanes) {
            ([notch_g[0][i], notch_g[1][i]], notch_k[i]) = notches(b, self.sr);
            for c in 0..2 {
                notch_mix[c][i] = b.cut * cut_share(self.stereo[i], c);
            }
        }
        m.notch_k.aim(&notch_k, jump);
        for c in 0..2 {
            m.notch_g[c].aim(&notch_g[c], jump);
            m.notch_mix[c].aim(&notch_mix[c], jump);
        }
    }

    fn process_min(&mut self, main: &[Stereo], side: &[Stereo], out: &mut [Stereo]) {
        let m = &mut self.min;
        let follow = self.env_amount.0.iter().any(|a| *a != 0.0)
            || m.env_amount.now.0.iter().any(|a| *a != 0.0);
        for ((x, s), out) in main.iter().zip(side).zip(out) {
            let [to_left, to_right] = &mut m.share;
            for r in [
                &mut m.high_g,
                &mut m.low_g,
                &mut m.damp,
                &mut m.drive,
                &mut m.level,
                &mut m.has_low,
                to_left,
                to_right,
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
                    for i in 0..N {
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
            let (left, right) = (&m.share[0].now, &m.share[1].now);
            let band = |f: &mut [Svf<V>; 2], x: &Lanes<V>| {
                let x = Lanes::from_fn(|i| x[i] * m.drive.now[i]);
                let (low, mid) = f[0].tick(&x, &m.high_g.now, &m.damp.now);
                let high = Lanes::from_fn(|i| {
                    (x[i] - (m.damp.now[i] * mid[i] + low[i]) * m.has_low.now[i]) * m.drive.now[i]
                });
                f[1].tick(&high, &m.low_g.now, &m.damp.now).0
            };
            let heard = Lanes::from_fn(|i| left[i] * x[0] + right[i] * x[1]);
            let mut y = band(&mut m.main, &heard);
            if follow {
                m.env_amount.tick();
                let e = band(&mut m.side, &Lanes::splat(0.5 * (s[0] + s[1])));
                for i in 0..V {
                    m.env[i] += (e[i] * e[i] - m.env[i]) * self.env_rate;
                    y[i] *= envelope_gain(m.env[i].max(0.0).sqrt(), m.env_amount.now[i]);
                }
            }
            let dry = self.dry.tick();
            let y = Lanes::<V>::from_fn(|i| y[i] * m.level.now[i]);
            *out = [
                x[0] * dry + Lanes::<V>::from_fn(|i| y[i] * left[i]).sum(),
                x[1] * dry + Lanes::<V>::from_fn(|i| y[i] * right[i]).sum(),
            ];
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
            let (b, scale) = self.fit(&b);
            let (low, high) = edges(&b);
            let (from, to) = self.reach(&b);
            for c in 0..2 {
                let depth = b.cut * cut_share(self.stereo[i], c);
                for bin in from..to {
                    // A cut has no bump, or it would boost what it is there to remove.
                    let s = (scale * self.shape(self.linear.pitch[bin], low, high)).min(1.0);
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
            let hz = self.sr / self.linear.size as f32;
            // Twice the centre bin: a bin `b` mirrors to `mirror - b`.
            let mirror = ((b.low.max(hz) + b.high.min(self.sr * 0.5)) / hz).round() as usize;
            let (b, scale) = self.fit(&b);
            let (low, high) = edges(&b);
            let (from, to) = self.reach(&b);
            let mut gain = b.pass * b.gain * scale;
            if follow {
                let power: f32 = (from..to)
                    .map(|bin| {
                        let s = self.shape(self.linear.pitch[bin], low, high);
                        self.linear.s[bin].norm_sqr() * s * s
                    })
                    .sum();
                // Parseval, for a square-root Hann window (mean square 1/2).
                let rms = scale * (4.0 * power).sqrt() / self.linear.size as f32;
                gain *= envelope_gain(rms, self.env_amount[i]);
            }
            let flip = self.flip[i];
            // What goes from left to left, across, and from right to right.
            let [l, r] = self.paired[i];
            let other_ear = if i == 0 { self.alone } else { 0.0 };
            let (ll, lr, rr) = (l * l, l * r, r * r + other_ear);
            for bin in from..to {
                let l = &self.linear;
                let pair = |bin: usize| {
                    let (a, b) = (l.x[0][bin], l.x[1][bin]);
                    [a * ll + b * lr, a * lr + b * rr]
                };
                let mut v = pair(bin);
                if flip > 0.0 {
                    let other = mirror.wrapping_sub(bin);
                    let flipped = if other < l.pitch.len() {
                        // Moving a bin changes how far its phase must turn per hop. A quarter
                        // window hop makes that a multiple of 90 degrees.
                        let turns = (bin + other) as u32 * l.frames;
                        pair(other).map(|w| quarter_turns(w.conj(), turns))
                    } else {
                        [Complex32::default(); 2]
                    };
                    for (v, flipped) in v.iter_mut().zip(flipped) {
                        *v += (flipped - *v) * flip;
                    }
                }
                let gain = gain * self.shape(l.pitch[bin], low, high);
                self.linear.y[0][bin] += v[0] * gain;
                self.linear.y[1][bin] += v[1] * gain;
            }
        }
        let l = &mut self.linear;
        for c in 0..2 {
            let frame = l.fft.inverse(&mut l.y[c]);
            l.output[c].add(frame, &l.window);
        }
        l.frames = l.frames.wrapping_add(1);
    }

    fn fit(&self, b: &Band) -> (Band, f32) {
        fit(b, self.sr / self.linear.size as f32, self.slope)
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

/// How much of a cut reaches channel `c`. A cursor couples with [1, 0] at one side and with
/// [0.7, 0.7] in the middle: both cut in full.
fn cut_share(stereo: Stereo, c: usize) -> f32 {
    stereo[c] / stereo[0].max(stereo[1])
}

/// The bins that hear a sine at `at`, counted in bins.
fn near(at: f32, last: usize) -> std::ops::RangeInclusive<usize> {
    let middle = at.round() as usize;
    middle.saturating_sub(3)..=(middle + 3).min(last)
}

/// How much of a sine `off` bins away a bin of LINEAR takes in and gives back, against one in
/// the middle of the bin: the square of the transform of a square-root Hann window.
fn leak(off: f32) -> f32 {
    let under = 1.0 - 4.0 * off * off;
    let v = if under.abs() < 1e-3 {
        std::f32::consts::FRAC_PI_4
    } else {
        (std::f32::consts::PI * off).cos() / under
    };
    v * v
}

/// A band as LINEAR can make it with bins `hz` apart: at least a bin wide to both sides, or it
/// would fall between two of them. And what brings its centre up to 1 where the edges meet.
fn fit(b: &Band, hz: f32, slope: f32) -> (Band, f32) {
    if b.low <= 0.0 {
        return (*b, 1.0);
    }
    let center = (b.low * b.high).sqrt();
    let b = Band {
        low: b.low.min((center - hz).max(0.5 * hz)),
        high: b.high.max(center + hz),
        ..*b
    };
    let (mut heard, mut all) = (0.0, 0.0);
    for bin in near(center / hz, usize::MAX) {
        let k = leak(bin as f32 - center / hz);
        all += k;
        heard += k * shape(semitones(bin as f32 * hz), edges(&b), slope, 0.0);
    }
    (b, (all / heard.max(1e-3)).min(8.0))
}

/// The bands of all cursors.
fn bands(f: &Frame, f0: f32, sr: f32) -> [Band; N] {
    let axes = E.axes();
    let track = if f.step(E, k::TRACK) == 1 {
        12.0 * (f0 / 261.626).log2()
    } else {
        0.0
    };
    std::array::from_fn(|i| {
        if i >= f.lanes {
            return Band::default();
        }
        let shift = track + f.lane_knob(E, k::TRANSPOSE, i);
        let center = axes[0].map.value(f.x[i]) * (shift / 12.0).exp2();
        Band::new(
            center.min(sr * 0.47),
            axes[1].map.value(f.y[i]),
            axes[2].map.value(f.z[i]),
            f.weight[i],
        )
    })
}

/// The gain of all cursors together at each of `pitches` (semitones above 1 Hz), for the
/// editor: that of the filters in use, LINEAR's if `spectral`, with every cursor in the middle.
/// Leaves out X-ENV and Flip.
pub fn response(
    f: &Frame,
    f0: f32,
    spectral: bool,
    sr: f32,
    pitches: impl Iterator<Item = f32>,
) -> impl Iterator<Item = f32> {
    let bump = f.knobs[k::BUMP][0];
    let slope = f.knob(E, k::SLOPE);
    let size = size(sr);
    let hz = sr / size as f32;
    let bands = bands(f, f0, sr);
    let dry: f32 = bands.iter().map(|b| 1.0 - b.pass).product();
    let fitted = bands.map(|b| fit(&b, hz, slope));
    let pairs = bands.map(|b| Pair::new(&b, bump, sr));
    let notches = bands.map(|b| notches(&b, sr));

    let bin_gain = move |bin: usize| {
        let pitch = semitones(bin as f32 * hz);
        let (mut cut, mut pass) = (1.0, dry);
        for (b, scale) in &fitted {
            if b.pass > 0.0 {
                pass += b.pass * b.gain * scale * shape(pitch, edges(b), slope, bump);
            } else if b.cut > 0.0 {
                cut *= 1.0 - b.cut * (scale * shape(pitch, edges(b), slope, bump)).min(1.0);
            }
        }
        cut * pass
    };
    let filter_gain = move |hz: f32| {
        let w = (std::f32::consts::PI * (hz / sr).min(0.499)).tan();
        let mut cut = Complex32::new(1.0, 0.0);
        let mut pass = Complex32::new(dry, 0.0);
        for (i, b) in bands.iter().enumerate() {
            if b.pass > 0.0 {
                pass += pairs[i].response(b.low > 0.0, w) * (b.pass * b.gain);
            } else if b.cut > 0.0 {
                let (g, damp) = notches[i];
                let both = g
                    .map(|g| second_order(w / g, damp).inv() * (1.0 - (w / g).powi(2)))
                    .into_iter()
                    .product::<Complex32>();
                cut *= (both - 1.0) * b.cut + 1.0;
            }
        }
        (cut * pass).norm()
    };
    pitches.map(move |pitch| {
        let at = (pitch / 12.0).exp2();
        if !spectral {
            return filter_gain(at);
        }
        let (mut sum, mut all) = (0.0, 0.0);
        for bin in near(at / hz, size / 2) {
            let k = leak(bin as f32 - at / hz);
            all += k;
            sum += k * bin_gain(bin);
        }
        sum / all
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
        self.spectral = cx.spectral;
        let was = std::mem::replace(&mut self.bands, bands(f, cx.f0, self.sr));
        if !self.fresh && !self.spectral {
            let most = SUB_BLOCK as f32 / (TURN * self.sr);
            for (b, was) in self.bands.iter_mut().zip(&was).take(f.lanes) {
                b.pass = b.pass.clamp(was.pass - most, was.pass + most);
                b.cut = b.cut.clamp(was.cut - most, was.cut + most);
            }
        }
        for i in 0..f.lanes {
            self.paired[i] = stereo_gains(i, f.spread[i]);
            self.stereo[i] = f.stereo(i);
            self.env_amount[i] = f.lane_knob(E, k::X_ENV, i) * 0.01;
            self.flip[i] = f.knobs[k::FLIP][i];
        }
        // A cursor on its own has an ear for each channel. As a second one fades in, the first
        // goes over to what SPREAD gives it, and its other ear closes.
        self.alone = 1.0 - f.weight[1];
        let [left, right] = self.paired[0];
        self.paired[0] = [left + (1.0 - left) * self.alone, right * (1.0 - self.alone)];
        let dry = self.bands.iter().map(|b| 1.0 - b.pass).product();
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

    /// What the editor draws at `hz`.
    fn drawn(s: &SlotScene, hz: f32, spectral: bool) -> f64 {
        response(
            &frame(s),
            261.6,
            spectral,
            SR,
            std::iter::once(semitones(hz)),
        )
        .next()
        .expect("one value")
        .into()
    }

    #[test]
    fn the_drawn_response_is_the_one_heard() {
        for (center, width, bump) in [
            (1000.0, 24.0, 0.0),
            (1000.0, 24.0, 0.6),
            (1000.0, 4.0, 0.3),
            (1000.0, -12.0, 0.0),
            (60.0, 4.0, 0.0),
            (20.0, 30.0, 0.5),
        ] {
            let mut s = band(center, width);
            s.knobs[k::BUMP] = bump;
            for spectral in [false, true] {
                for hz in [60.0, 250.0, 500.0, 900.0, 1000.0, 1800.0, 2500.0, 5000.0] {
                    let (drawn, heard) = (drawn(&s, hz, spectral), gain_at(&s, hz, spectral));
                    assert!(
                        (drawn - heard).abs() < 0.02 + 0.03 * heard,
                        "{center} {width} {bump} {spectral} {hz}: {drawn} {heard}"
                    );
                }
            }
        }
    }

    /// How many semitones of `s`, a band around 1 kHz, are within 3 dB of its centre.
    fn heard_width(s: &SlotScene, spectral: bool) -> f64 {
        let limit = gain_at(s, 1000.0, spectral) * 0.708;
        let edge = |up: f64| {
            (1..400)
                .map(|i| f64::from(i) * 0.1)
                .find(|st| {
                    let hz = 1000.0 * 2f64.powf(up * st / 12.0);
                    gain_at(s, hz as f32, spectral) < limit
                })
                .expect("an edge")
        };
        edge(-1.0) + edge(1.0)
    }

    #[test]
    fn both_forms_make_the_band_as_wide_as_it_says() {
        for width in [2.0, 4.0, 8.0, 16.0, 24.0] {
            for spectral in [false, true] {
                let s = band(1000.0, width);
                let center = gain_at(&s, 1000.0, spectral);
                assert!(
                    (0.93..1.07).contains(&center),
                    "{width} {spectral}: {center}"
                );
                let heard = heard_width(&s, spectral);
                assert!(
                    (heard - f64::from(width)).abs() < 1.2,
                    "{width} {spectral}: {heard}"
                );
            }
        }
    }

    #[test]
    fn the_bump_stays_near_12_db_at_any_width() {
        for width in [1.0, 4.0, 12.0, 24.0, 48.0] {
            let mut s = band(1000.0, width);
            s.knobs[k::BUMP] = 1.0;
            let most = |spectral| {
                (-300..=300)
                    .map(|i| drawn(&s, 1000.0 * (i as f32 / 120.0).exp2(), spectral))
                    .fold(0.0, f64::max)
            };
            assert!(
                (3.2..4.6).contains(&most(false)),
                "{width}: {}",
                most(false)
            );
            assert!(gain_at(&s, 1000.0, false) < 1.2);
        }
    }

    #[test]
    fn a_narrow_band_in_the_bass_keeps_its_level() {
        for hz in [40.0, 50.0, 60.0, 70.0, 82.0, 98.0, 110.0, 147.0] {
            for width in [2.0, 4.0, 7.0] {
                let heard = gain_at(&band(hz, width), hz, true);
                assert!((0.85..1.18).contains(&heard), "{hz} {width}: {heard}");
            }
        }
    }

    #[test]
    fn a_lone_cursor_keeps_the_width_and_a_pair_takes_sides() {
        // 900 Hz on the left and 1100 Hz on the right, both in the band.
        let input: Vec<Stereo> = sine(24_000, 900.0, SR, 0.3)
            .iter()
            .zip(sine(24_000, 1100.0, SR, 0.3))
            .map(|(a, b)| [a[0], b[0]])
            .collect();
        for spectral in [false, true] {
            let cx = Context {
                spectral,
                ..context(SR)
            };
            let hears = |f: &Frame, c: usize, hz: f64| {
                let out = render(&mut Chisel::new(SR), f, &cx, &input);
                let side: Vec<f32> = out[9600..].iter().map(|v| v[c]).collect();
                tone(&side, hz, 48e3) / 0.3
            };
            for spread in [0.0, 0.5, 1.0] {
                let mut s = band(1000.0, 24.0);
                s.spread = spread;
                let f = frame(&s);
                for (c, here, there) in [(0, 900.0, 1100.0), (1, 1100.0, 900.0)] {
                    assert!(hears(&f, c, here) > 0.9, "{spectral} {spread}");
                    assert!(hears(&f, c, there) < 0.01, "{spectral} {spread}");
                }
                // With a second cursor, far away, the first stands where SPREAD puts it.
                let mut f = f;
                f.lanes = 2;
                f.weight[1] = 1.0;
                f.x[1] = 1.0;
                let [l, r] = stereo_gains(0, spread).map(f64::from);
                assert!((hears(&f, 0, 900.0) - l * l).abs() < 0.06, "{spread}");
                assert!((hears(&f, 1, 900.0) - l * r).abs() < 0.06, "{spread}");
            }
        }
    }

    #[test]
    fn min_has_no_slope_and_no_flip_to_turn() {
        for knob in [k::SLOPE, k::FLIP] {
            assert!(E.uses(knob, true) && !E.uses(knob, false));
            let mut s = band(1000.0, 12.0);
            let plain = gain_at(&s, 1500.0, false);
            s.knobs[knob] = 1.0;
            assert_eq!(plain, gain_at(&s, 1500.0, false));
        }
        assert!(E.uses(k::BUMP, false));
    }

    #[test]
    fn x_env_works_at_usual_levels_and_opens_no_further_than_6_db() {
        for spectral in [false, true] {
            let cx = Context {
                spectral,
                ..context(SR)
            };
            let gain = |amount: f32, db: f32| {
                let mut s = band(1000.0, 12.0);
                let input = sine(24_000, 1000.0, SR, 10f32.powf(db / 20.0) * 1.414);
                let mut run = |x: f32| {
                    s.knobs[k::X_ENV] = x;
                    let f = frame(&s);
                    let out = render_with(&mut Chisel::new(SR), &input, &input, |_| (f, cx));
                    rms(&left(&out)[12_000..])
                };
                20.0 * (run(0.5 + 0.5 * amount) / run(0.5)).log10()
            };
            assert!(gain(1.0, -30.0) > -6.0);
            assert!((-1.5..3.0).contains(&gain(1.0, -22.0)));
            assert!((3.0..6.1).contains(&gain(1.0, -6.0)));
            assert!(gain(-1.0, -30.0) < -6.0);
            assert!(gain(-1.0, -20.0) < -12.0);
        }
    }

    #[test]
    fn x_env_and_a_new_cursor_do_not_click() {
        let mut one = band(1000.0, 24.0);
        one.spread = 0.5;
        let mut two = frame(&one);
        two.lanes = 2;
        two.weight[1] = 1.0;
        let mut opened = frame(&one);
        opened.knobs[k::X_ENV] = SimdLanes::splat(0.9);
        let input = sine(24_000, 300.0, SR, 0.16);
        let cx = context(SR);
        let one = frame(&one);
        for (from, to) in [(one, two), (two, one), (one, opened), (opened, one)] {
            let out = left(&render_with(&mut Chisel::new(SR), &input, &input, |b| {
                (if b < 400 { from } else { to }, cx)
            }));
            // A step shows in the second difference; the sine itself has 0.0003 there.
            let bend = out[9600..]
                .windows(3)
                .map(|w| (w[0] - 2.0 * w[1] + w[2]).abs())
                .fold(0.0, f32::max);
            assert!(bend < 0.0035, "{bend}");
        }
    }

    #[test]
    fn a_band_that_turns_into_a_cut_does_not_click() {
        let (pass, cut) = (band(1000.0, 24.0), band(1000.0, -24.0));
        let (pass, cut) = (frame(&pass), frame(&cut));
        let input = sine(24_000, 1000.0, SR, 0.16);
        for (from, to) in [(pass, cut), (cut, pass)] {
            let out = left(&render_with(&mut Chisel::new(SR), &input, &input, |b| {
                (if b < 400 { from } else { to }, context(SR))
            }));
            // The sine itself has 0.0027 in the second difference.
            let bend = out[9600..]
                .windows(3)
                .map(|w| (w[0] - 2.0 * w[1] + w[2]).abs())
                .fold(0.0, f32::max);
            assert!(bend < 0.0036, "{bend}");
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
