//! EXTRACT: what the sound is doing, measured every sub-block.
//!
//! Level and onsets follow within a millisecond or two, brightness and flux every 256 samples.
//! The pitch tracker compares the last 85 ms with itself at every lag (`McLeod`'s normalised
//! difference), which is too much work for one sub-block: it is spread over about 10 ms.

use realfft::num_complex::Complex32;

use super::cursor::{Lanes, SUB_BLOCK};
use super::filter::{Svf, one_pole, svf_g};
use super::stft::{Fft, hann};

/// The range of the pitch tracker, and of the normalised pitch.
pub const LOWEST_HZ: f32 = 20.0;
pub const HIGHEST_HZ: f32 = 2000.0;
/// Samples of the decimated signal (about 12 kHz) the tracker looks at.
const WINDOW: usize = 1024;
/// Sub-blocks between two pitch estimates at 48 kHz.
const PITCH_TICKS: usize = 14;
const FFT: usize = 1024;
const FFT_HOP: usize = 256;
/// Full-rate samples kept to refine high pitches.
const RECENT: usize = 4096;
/// A peak this close to the best one is taken if it comes first: the fundamental and not its
/// octave below.
const KEY: f32 = 0.9;

#[derive(Clone, Copy, Debug)]
pub struct Features {
    /// 0..=1; a full-scale sine reads 1.
    pub amp: f32,
    /// Share of the spectrum that is new since the last frame, 0..=1.
    pub flux: f32,
    /// An onset since the last tick.
    pub onset: bool,
    /// The last pitch heard clearly.
    pub hz: f32,
    /// How periodic the sound is now, 0..=1.
    pub confidence: f32,
    /// Spectral centroid, 100 Hz to 10 kHz on a log scale, as 0..=1.
    pub bright: f32,
}

impl Default for Features {
    fn default() -> Self {
        Self {
            amp: 0.0,
            flux: 0.0,
            onset: false,
            hz: 261.63,
            confidence: 0.0,
            bright: 0.0,
        }
    }
}

impl Features {
    /// The pitch on a scale of octaves from 20 Hz (0) to 2 kHz (1).
    #[must_use]
    pub fn pitch(&self) -> f32 {
        ((self.hz / LOWEST_HZ).log2() / (HIGHEST_HZ / LOWEST_HZ).log2()).clamp(0.0, 1.0)
    }
}

/// The last `N` samples of a stream in one contiguous slice: written twice, half a buffer
/// apart.
struct Window {
    data: Box<[f32]>,
    len: usize,
    at: usize,
}

impl Window {
    fn new(len: usize) -> Self {
        Self {
            data: vec![0.0; len * 2].into_boxed_slice(),
            len,
            at: 0,
        }
    }

    #[inline(always)]
    fn push(&mut self, v: f32) {
        self.data[self.at] = v;
        self.data[self.at + self.len] = v;
        self.at = (self.at + 1) % self.len;
    }

    /// Oldest first.
    fn slice(&self) -> &[f32] {
        &self.data[self.at..self.at + self.len]
    }
}

/// `2 sum(a b) / sum(a^2 + b^2)` of `x` and itself `lag` later: 1 for a perfect period.
fn similarity(x: &[f32], lag: usize) -> f32 {
    const W: usize = 8;
    let (a, b) = (&x[..x.len() - lag], &x[lag..]);
    let (mut dot, mut energy) = ([0.0_f32; W], [0.0_f32; W]);
    for (a, b) in a.as_chunks::<W>().0.iter().zip(b.as_chunks::<W>().0) {
        for i in 0..W {
            dot[i] += a[i] * b[i];
            energy[i] += a[i] * a[i] + b[i] * b[i];
        }
    }
    let energy: f32 = energy.iter().sum();
    if energy < 1e-9 {
        0.0
    } else {
        2.0 * dot.iter().sum::<f32>() / energy
    }
}

/// The top of the parabola through three neighbouring points: offset from the middle one, and
/// height.
fn vertex([a, b, c]: [f32; 3]) -> (f32, f32) {
    let bend = a - 2.0 * b + c;
    if bend.abs() < 1e-9 {
        return (0.0, b);
    }
    let t = (0.5 * (a - c) / bend).clamp(-1.0, 1.0);
    (t, b - 0.25 * (a - c) * t)
}

struct Pitch {
    sr: f32,
    /// Full-rate samples per decimated one.
    factor: usize,
    count: usize,
    filters: [Svf<1>; 2],
    g: Lanes<1>,
    decimated: Window,
    recent: Window,
    /// The similarity of the frame under analysis at each lag.
    score: Box<[f32]>,
    fft: Fft,
    /// Ones over the frame and zeros after it, so that its end does not meet its beginning.
    window: Box<[f32]>,
    bins: Box<[Complex32]>,
    /// Ticks into the frame, and how many it takes.
    tick: usize,
    ticks: usize,
}

impl Pitch {
    fn new(sr: f32) -> Self {
        let factor = (sr / 12_000.0).round().max(1.0) as usize;
        let slow = sr / factor as f32;
        let lags = (slow / LOWEST_HZ) as usize + 3;
        // Keep the 10 ms at every rate.
        let ticks = (PITCH_TICKS as f32 * sr / 48_000.0) as usize;
        Self {
            sr,
            factor,
            count: 0,
            filters: [Svf::default(); 2],
            g: Lanes::splat(svf_g(HIGHEST_HZ * 1.5, sr)),
            decimated: Window::new(WINDOW),
            recent: Window::new(RECENT),
            score: vec![0.0; lags].into_boxed_slice(),
            fft: Fft::new(2 * WINDOW),
            window: (0..2 * WINDOW)
                .map(|i| if i < WINDOW { 1.0 } else { 0.0 })
                .collect(),
            bins: vec![Complex32::default(); WINDOW + 1].into_boxed_slice(),
            tick: 0,
            ticks: ticks.max(1),
        }
    }

    #[inline(always)]
    fn push(&mut self, v: f32) {
        self.recent.push(v);
        let mut x = Lanes([v]);
        // A fourth-order Butterworth low-pass in two sections.
        for (f, damping) in self.filters.iter_mut().zip([1.847_76, 0.765_37]) {
            x = f.tick(&x, &self.g, &Lanes([damping])).0;
        }
        self.count += 1;
        if self.count == self.factor {
            self.count = 0;
            self.decimated.push(x[0]);
        }
    }

    /// Compare a frame with itself when it begins; its pitch and clarity when it ends.
    fn tick(&mut self) -> Option<(f32, f32)> {
        if self.tick == 0 {
            self.correlate();
        }
        self.tick += 1;
        if self.tick < self.ticks {
            return None;
        }
        self.tick = 0;
        Some(self.choose().unwrap_or((0.0, 0.0)))
    }

    /// [`similarity`] of the newest frame at every lag at once: the products are the transform
    /// of the power spectrum, and the energies are running sums.
    fn correlate(&mut self) {
        let x = self.decimated.slice();
        let padded = x.iter().copied().chain(std::iter::repeat(0.0));
        self.fft.forward(padded, &self.window, &mut self.bins);
        for v in &mut self.bins {
            *v = Complex32::new(v.norm_sqr(), 0.0);
        }
        let products = self.fft.inverse(&mut self.bins);
        let scale = 2.0 / products.len() as f32;
        // In double precision, because what remains at the end can be a small part of it.
        let square = |v: f32| f64::from(v) * f64::from(v);
        let whole = 2.0 * x.iter().copied().map(square).sum::<f64>();
        // Less than this is lost in the rounding of the transform.
        let least = (whole * 1e-5).max(1e-9);
        let mut energy = whole;
        for (lag, score) in self.score.iter_mut().enumerate() {
            *score = if energy < least {
                0.0
            } else {
                products[lag] * scale / energy as f32
            };
            // The next lag leaves out one more at either end.
            energy -= square(x[lag]) + square(x[WINDOW - 1 - lag]);
        }
    }

    fn choose(&self) -> Option<(f32, f32)> {
        let s = &self.score;
        let shortest = (self.sr / self.factor as f32 / HIGHEST_HZ) as usize;
        // The peak at lag 0 ends where the curve first turns negative.
        let start = s.iter().position(|v| *v < 0.0)?.max(shortest);
        let peaks = || {
            (start.max(1)..s.len() - 1)
                .filter(|&i| s[i] > 0.0 && s[i] > s[i - 1] && s[i] >= s[i + 1])
        };
        let best = peaks().map(|i| s[i]).max_by(f32::total_cmp)?;
        let at = peaks().find(|&i| s[i] >= KEY * best)?;
        let (offset, clarity) = vertex([s[at - 1], s[at], s[at + 1]]);
        let mut period = (at as f32 + offset) * self.factor as f32;

        // Few decimated samples per period make a coarse estimate: look again at full rate.
        let near = period.round() as usize;
        if near + self.factor + 1 < RECENT / 4 {
            let x = &self.recent.slice()[RECENT / 2..];
            let (from, to) = (near.saturating_sub(self.factor).max(2), near + self.factor);
            let top = (from..=to)
                .map(|lag| (lag, similarity(x, lag)))
                .max_by(|a, b| a.1.total_cmp(&b.1))?
                .0;
            let around = [top - 1, top, top + 1].map(|lag| similarity(x, lag));
            period = top as f32 + vertex(around).0;
        }
        Some((self.sr / period, clarity.clamp(0.0, 1.0)))
    }
}

struct Spectrum {
    hz_per_bin: f32,
    fft: Fft,
    window: Vec<f32>,
    input: Window,
    fill: usize,
    bins: Vec<Complex32>,
    last: Vec<f32>,
    /// The running mean of the flux, for the adaptive threshold.
    usual: f32,
}

impl Spectrum {
    fn new(sr: f32) -> Self {
        Self {
            hz_per_bin: sr / FFT as f32,
            fft: Fft::new(FFT),
            window: hann(FFT),
            input: Window::new(FFT),
            fill: 0,
            bins: vec![Complex32::default(); FFT / 2 + 1],
            last: vec![0.0; FFT / 2 + 1],
            usual: 0.0,
        }
    }

    /// Flux and centroid (if there is any sound) of the newest frame, and whether the flux
    /// stands out.
    fn analyse(&mut self) -> (f32, Option<f32>, bool) {
        self.fft.forward(
            self.input.slice().iter().copied(),
            &self.window,
            &mut self.bins,
        );
        let (mut rise, mut sum, mut moment) = (0.0, 0.0, 0.0);
        for (i, (v, last)) in self.bins.iter().zip(&mut self.last).enumerate().skip(1) {
            let m = v.norm();
            rise += (m - *last).max(0.0);
            sum += m;
            moment += m * i as f32;
            *last = m;
        }
        // Below about -80 dB there is nothing worth describing.
        if sum < 0.05 {
            self.usual *= 0.95;
            return (0.0, None, false);
        }
        let flux = (rise / sum).min(1.0);
        let stands_out = flux > 0.25 + 1.6 * self.usual;
        self.usual += (flux - self.usual) * 0.1;
        let hz = (moment / sum * self.hz_per_bin).max(1.0);
        (
            flux,
            Some((0.5 * (hz / 100.0).log10()).clamp(0.0, 1.0)),
            stands_out,
        )
    }
}

pub struct Extract {
    features: Features,
    pitch: Pitch,
    spectrum: Spectrum,
    power: f32,
    power_rate: f32,
    /// Peak followers whose ratio shows an attack.
    fast: f32,
    slow: f32,
    fast_fall: f32,
    slow_rate: f32,
    /// Ticks until the next onset may fire.
    rest: usize,
    rest_for: usize,
    onset: bool,
}

impl Extract {
    #[must_use]
    pub fn new(sr: f32) -> Self {
        Self {
            features: Features::default(),
            pitch: Pitch::new(sr),
            spectrum: Spectrum::new(sr),
            power: 0.0,
            power_rate: one_pole(0.008, sr),
            fast: 0.0,
            slow: 0.0,
            fast_fall: one_pole(0.01, sr),
            slow_rate: one_pole(0.04, sr),
            rest: 0,
            rest_for: (0.06 * sr) as usize / SUB_BLOCK,
            onset: false,
        }
    }

    pub fn reset(&mut self) {
        self.pitch.decimated.data.fill(0.0);
        self.pitch.recent.data.fill(0.0);
        self.pitch.filters = [Svf::default(); 2];
        self.pitch.tick = 0;
        self.spectrum.input.data.fill(0.0);
        self.spectrum.last.fill(0.0);
        self.spectrum.usual = 0.0;
        (self.power, self.fast, self.slow) = (0.0, 0.0, 0.0);
        self.rest = 0;
        self.onset = false;
        self.features = Features::default();
    }

    /// Listen to up to one sub-block.
    pub fn feed(&mut self, x: &[[f32; 2]]) {
        for [l, r] in x {
            let v = 0.5 * (l + r);
            self.pitch.push(v);
            self.spectrum.input.push(v);
            self.power += (v * v - self.power) * self.power_rate;
            let a = v.abs();
            self.fast = a.max(self.fast - self.fast * self.fast_fall);
            self.onset |= self.fast > 2.5 * self.slow + 0.004;
            self.slow += (self.fast - self.slow) * self.slow_rate;
        }
        self.spectrum.fill += x.len();
    }

    /// The result of the last tick.
    pub fn now(&self) -> Features {
        self.features
    }

    /// Once per sub-block.
    pub fn tick(&mut self) -> Features {
        let f = &mut self.features;
        f.amp = (2.0 * self.power).max(0.0).sqrt().min(1.0);
        if self.spectrum.fill >= FFT_HOP {
            self.spectrum.fill -= FFT_HOP;
            let (flux, bright, stands_out) = self.spectrum.analyse();
            f.flux = flux;
            f.bright = bright.unwrap_or(f.bright);
            self.onset |= stands_out;
        }
        if let Some((hz, clarity)) = self.pitch.tick() {
            f.confidence = if f.amp > 0.001 { clarity } else { 0.0 };
            if f.confidence > 0.8 && (LOWEST_HZ..=HIGHEST_HZ * 1.03).contains(&hz) {
                f.hz = hz;
            }
        }
        self.rest = self.rest.saturating_sub(1);
        f.onset = std::mem::take(&mut self.onset) && self.rest == 0;
        if f.onset {
            self.rest = self.rest_for;
        }
        *f
    }
}

#[cfg(test)]
mod tests {
    use super::super::engines::testing::{noise, sine};
    use super::*;

    #[test]
    fn all_lags_at_once_are_as_one_by_one() {
        let mut p = Pitch::new(48_000.0);
        for x in noise(5000, 3).iter().zip(sine(5000, 220.0, 48e3, 0.5)) {
            p.push(x.0[0] * 0.1 + x.1[0]);
        }
        p.correlate();
        for (lag, s) in p.score.iter().enumerate() {
            // The other takes eight samples at a time and leaves out the rest.
            if (WINDOW - lag).is_multiple_of(8) {
                let exact = similarity(p.decimated.slice(), lag);
                assert!((s - exact).abs() < 1e-4, "{lag}: {s}, not {exact}");
            }
        }
    }

    fn listen(sr: f32, x: &[[f32; 2]]) -> Vec<Features> {
        let mut e = Extract::new(sr);
        x.chunks(SUB_BLOCK)
            .map(|c| {
                e.feed(c);
                e.tick()
            })
            .collect()
    }

    fn cents(a: f32, b: f32) -> f32 {
        1200.0 * (a / b).log2()
    }

    #[test]
    fn hears_the_pitch_of_plain_and_rich_tones() {
        for sr in [44_100.0_f32, 48_000.0, 96_000.0, 192_000.0] {
            for hz in [27.5_f32, 55.0, 110.0, 440.0, 1000.0, 1760.0] {
                let n = (sr * 0.4) as usize;
                let last = *listen(sr, &sine(n, hz, sr, 0.3)).last().expect("ticks");
                assert!(cents(last.hz, hz).abs() < 6.0, "{hz} at {sr}: {}", last.hz);
                assert!(last.confidence > 0.95, "{hz} at {sr}: {}", last.confidence);
                // A saw without its fundamental still has its pitch.
                let rich: Vec<[f32; 2]> = (0..n)
                    .map(|i| {
                        let t = f64::from(i as u32) * f64::from(hz) / f64::from(sr);
                        let v: f64 = (2..7)
                            .map(|h| {
                                (std::f64::consts::TAU * t * f64::from(h)).sin() / f64::from(h)
                            })
                            .sum();
                        [v as f32 * 0.4; 2]
                    })
                    .collect();
                // The low-pass takes most of the harmonics of a high tone.
                if hz < 600.0 {
                    let last = *listen(sr, &rich).last().expect("ticks");
                    assert!(
                        cents(last.hz, hz).abs() < 12.0,
                        "rich {hz} at {sr}: {}",
                        last.hz
                    );
                }
            }
        }
    }

    #[test]
    fn holds_the_pitch_through_noise_and_silence() {
        let mut x = sine(24_000, 220.0, 48_000.0, 0.4);
        x.extend(noise(24_000, 5));
        x.extend(vec![[0.0; 2]; 24_000]);
        let f = listen(48_000.0, &x);
        let end = f.last().expect("ticks");
        assert!(cents(end.hz, 220.0).abs() < 30.0, "{}", end.hz);
        assert!(end.confidence < 0.05 && end.amp < 1e-3);
        assert!(f[1400].confidence < 0.6, "{}", f[1400].confidence);
    }

    #[test]
    fn level_and_brightness() {
        let of = |hz, a| {
            *listen(48_000.0, &sine(24_000, hz, 48_000.0, a))
                .last()
                .expect("ticks")
        };
        assert!((of(500.0, 0.5).amp - 0.5).abs() < 0.03);
        assert!((of(1000.0, 0.5).bright - 0.5).abs() < 0.03);
        assert!(of(5000.0, 0.5).bright > 0.8);
    }

    #[test]
    fn finds_each_hit_once_and_quickly() {
        // Four hits with a 150 ms tail.
        let hits = [4800, 16_800, 28_800, 40_800];
        let mut x = noise(52_800, 9);
        for (i, v) in x.iter_mut().enumerate() {
            let since = hits.iter().rev().find(|h| **h <= i).map(|h| i - h);
            let env = since.map_or(0.0, |s| (-(s as f32) / 2400.0).exp());
            *v = v.map(|v| v * env);
        }
        let at: Vec<usize> = listen(48_000.0, &x)
            .iter()
            .enumerate()
            .filter(|(_, f)| f.onset)
            .map(|(i, _)| i * SUB_BLOCK)
            .collect();
        assert_eq!(at.len(), hits.len(), "{at:?}");
        assert!(
            at.iter()
                .zip(hits)
                .all(|(a, h)| a + SUB_BLOCK >= h && a - h.min(*a) < 480)
        );
        // A steady tone starts once.
        let steady = listen(48_000.0, &sine(48_000, 300.0, 48_000.0, 0.5));
        assert_eq!(steady.iter().filter(|f| f.onset).count(), 1);
    }
}
