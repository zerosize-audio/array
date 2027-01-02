//! SPACE/FOLD: moving sources in a room, a wavefolder, and a safety limiter.

use super::{Context, Frame, Process, Stereo};
use crate::dsp::cursor::{Lanes, stereo_gains};
use crate::dsp::filter::{DcBlock, Glide, Ramp, one_pole, sin_turns};
use crate::dsp::ring::{Ring, mix_back_cubic};
use crate::dsp::spec::{Engine, knob::space as k};
use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, SQRT_2, TAU};

const N: usize = 8;
/// The voices: the other ear of a lone cursor, then the cursors.
const V: usize = N + 4;
const E: Engine = Engine::Space;
/// Delay per metre: 150 ms at 50 m.
const SECONDS_PER_METRE: f32 = 0.003;
/// The most that FOLD turns a voice up before the folder.
const MOST_DRIVE: f32 = 32.0;
/// How long the folder takes to weigh what it does to the level, in seconds.
const WEIGHING: f32 = 0.05;
/// Keeps the two levels apart from nothing in silence, where the folder only turns up.
const FAINT: f32 = 1e-9;
/// Where AIR DAMP at 100 % puts the cutoff at 50 m, in octaves below 20 kHz, and how that
/// builds up on the way: the first metres take the most.
const AIR_OCTAVES: f32 = 6.5;
const AIR_CURVE: f32 = 0.3;
/// -0.2 dBFS.
pub const CEILING: f32 = 0.977_237;
/// Where the limiter starts to bend.
const KNEE: f32 = 0.7;

/// A limiter without lookahead: the gain drops at once, so no sample passes the ceiling.
#[derive(Clone, Copy, Debug, Default)]
pub struct Limiter {
    peak: f32,
    fall: f32,
}

impl Limiter {
    #[must_use]
    pub fn new(sr: f32) -> Self {
        Self {
            peak: 0.0,
            fall: one_pole(0.06, sr),
        }
    }

    pub fn reset(&mut self) {
        self.peak = 0.0;
    }

    #[inline(always)]
    pub fn tick(&mut self, x: Stereo) -> Stereo {
        self.peak = (self.peak - self.peak * self.fall)
            .max(x[0].abs())
            .max(x[1].abs());
        if self.peak <= KNEE {
            return x;
        }
        // The level leaves the knee with slope 1 and never reaches the ceiling.
        let room = CEILING - KNEE;
        let over = (self.peak - KNEE) / room;
        let level = KNEE + room * over / (1.0 + over);
        x.map(|v| v * level / self.peak)
    }
}

/// `sin` averaged over the step from `a` to `b`: first-order antiderivative anti-aliasing.
///
/// `(cos a - cos b) / (b - a)` in a form that needs no special case for small steps.
#[inline(always)]
#[must_use]
fn fold(a: f32, b: f32) -> f32 {
    let (mid, half) = (0.5 * (a + b), 0.5 * (b - a));
    // Both forms are computed, so that lanes can run together.
    let h2 = half * half;
    let near = 1.0 + h2 * (-1.0 / 6.0 + h2 * (1.0 / 120.0 - h2 * (1.0 / 5040.0)));
    let far = sin_turns(half / TAU) / half;
    let sinc = if half.abs() < 0.25 { near } else { far };
    sin_turns(mid / TAU) * sinc
}

/// How much FOLD turns a voice up. The first steps do the most, as the ear has it.
#[inline]
fn drive_of(amount: f32) -> f32 {
    (MOST_DRIVE.ln() * amount.sqrt()).exp()
}

/// The cutoff of the air, in Hz.
#[inline]
fn air_cutoff(metres: f32, damp: f32) -> f32 {
    20_000.0 * (-AIR_OCTAVES * damp * (metres / 50.0).powf(AIR_CURVE)).exp2()
}

pub struct SpaceFold {
    sr: f32,
    input: [Ring; 2],
    target: Lanes<V>,
    delay: Lanes<V>,
    slew: f32,
    air: Ramp<V>,
    low: Lanes<V>,
    /// The cursors' Z: how hard a voice goes into the folder.
    level: Ramp<V>,
    /// What the distance leaves of a voice, on each side.
    left: Ramp<V>,
    right: Ramp<V>,
    pickup: [Stereo; V],
    phase: Lanes<V>,
    /// What the folder turns into an offset, and the power before and after it.
    offset: Lanes<V>,
    before: Lanes<V>,
    after: Lanes<V>,
    weigh: f32,
    settle: f32,
    drive: Glide,
    folded: Glide,
    symmetry: Glide,
    headroom: Glide,
    dc: DcBlock,
    limiter: Limiter,
    limit: bool,
    voices: usize,
    fresh: bool,
}

impl SpaceFold {
    #[must_use]
    pub fn new(sr: f32) -> Self {
        let mut dc = DcBlock::default();
        dc.set(10.0, sr);
        Self {
            sr,
            input: [0, 1].map(|_| Ring::new((0.16 * sr) as usize + 8)),
            target: Lanes::ZERO,
            delay: Lanes::ZERO,
            slew: 0.0,
            air: Ramp::default(),
            low: Lanes::ZERO,
            level: Ramp::default(),
            left: Ramp::default(),
            right: Ramp::default(),
            pickup: [[1.0, 0.0]; V],
            phase: Lanes::ZERO,
            offset: Lanes::ZERO,
            before: Lanes::ZERO,
            after: Lanes::ZERO,
            weigh: one_pole(WEIGHING, sr),
            settle: TAU * 10.0 / sr,
            drive: Glide::default(),
            folded: Glide::default(),
            symmetry: Glide::default(),
            headroom: Glide::default(),
            dc,
            limiter: Limiter::new(sr),
            limit: true,
            voices: 2,
            fresh: true,
        }
    }
}

impl Process for SpaceFold {
    fn reset(&mut self) {
        self.input.iter_mut().for_each(Ring::reset);
        self.low = Lanes::ZERO;
        self.phase = Lanes::ZERO;
        self.offset = Lanes::ZERO;
        (self.before, self.after) = (Lanes::ZERO, Lanes::ZERO);
        self.dc.reset();
        self.limiter.reset();
        self.fresh = true;
    }

    fn control(&mut self, f: &Frame, _: &Context) {
        let axes = E.axes();
        let lanes = f.lanes.min(N);
        let (mut air, mut level) = (Lanes::ZERO, Lanes::ZERO);
        let (mut left, mut right) = (Lanes::ZERO, Lanes::ZERO);
        for i in 0..lanes {
            let v = i + 1;
            let metres = axes[0].map.value(f.x[i]);
            self.target[v] = 2.0 + metres * SECONDS_PER_METRE * self.sr;
            let damp = f.knobs[k::AIR][i];
            air[v] = if metres * damp == 0.0 {
                1.0
            } else {
                let cutoff = air_cutoff(metres, damp);
                1.0 - (-TAU * (cutoff / self.sr).min(0.45)).exp()
            };
            level[v] = f.gain(E, i);
            let far = 1.0 / (1.0 + metres * 0.2);
            let (sin, cos) = (f.y[i].clamp(0.0, 1.0) * FRAC_PI_2).sin_cos();
            (left[v], right[v]) = (cos * far, sin * far);
            self.pickup[v] = stereo_gains(i, f.spread[i]);
        }
        // A cursor on its own has an ear for each channel, so that the sound stays as wide as it
        // was. To one side there is less room for width. As a second cursor fades in, the first
        // one goes over to what SPREAD gives it, and its other ear closes.
        let alone = 1.0 - f.weight[1];
        let width = 1.0 - (2.0 * f.y[0].clamp(0.0, 1.0) - 1.0).abs();
        let (near, across) = (0.5 * (1.0 + width), 0.5 * (1.0 - width));
        (self.target[0], air[0], level[0]) = (self.target[1], air[1], level[1]);
        (left[0], right[0]) = (left[1] * across * alone, right[1] * near * alone);
        left[1] *= 1.0 - alone * (1.0 - near);
        right[1] *= 1.0 - alone * (1.0 - across);
        self.pickup[0] = [0.0, SQRT_2];
        let paired = self.pickup[1];
        self.pickup[1] = [
            paired[0] + (SQRT_2 - paired[0]) * alone,
            paired[1] * (1.0 - alone),
        ];

        let voices = lanes + 1;
        let started = if self.fresh { 0 } else { self.voices };
        for v in started..voices {
            self.delay[v] = self.target[v];
        }
        self.voices = voices;
        self.slew = one_pole(f.knob(E, k::DOPPLER) * 0.001, self.sr);
        self.air.aim(&air, self.fresh);
        self.level.aim(&level, self.fresh);
        self.left.aim(&left, self.fresh);
        self.right.aim(&right, self.fresh);
        let amount = f.knobs[k::FOLD][0].clamp(0.0, 1.0);
        // The first twentieth of the knob brings the folder in, all of it drives it.
        self.folded.aim((amount * 20.0).min(1.0), self.fresh);
        self.drive.aim(drive_of(amount), self.fresh);
        self.symmetry
            .aim(f.knobs[k::SYMMETRY][0] * FRAC_PI_4, self.fresh);
        self.headroom.aim(f.headroom(), self.fresh);
        self.limit = f.step(E, k::LIMITER) == 1;
        self.fresh = false;
    }

    fn process(&mut self, main: &[Stereo], _side: &[Stereo], out: &mut [Stereo]) {
        for (x, out) in main.iter().zip(out) {
            for c in 0..2 {
                self.input[c].push(x[c]);
            }
            for r in [
                &mut self.air,
                &mut self.level,
                &mut self.left,
                &mut self.right,
            ] {
                r.tick();
            }
            let (drive, folded) = (self.drive.tick(), self.folded.tick());
            let symmetry = self.symmetry.tick();
            let mut voice = Lanes::<V>::ZERO;
            for i in 0..self.voices {
                self.delay[i] += (self.target[i] - self.delay[i]) * self.slew;
                let v = mix_back_cubic(&self.input, self.pickup[i], self.delay[i]);
                voice[i] = v * self.level.now[i];
            }
            let phase = Lanes::<V>::from_fn(|i| voice[i] * drive + symmetry);
            if folded > 0.0 {
                let still = sin_turns(symmetry / TAU);
                for i in 0..V {
                    // SYMMETRY moves the middle of the wave, which is not to count as level.
                    let bent = fold(self.phase[i], phase[i]) - still - self.offset[i];
                    self.offset[i] += bent * self.settle;
                    self.before[i] += (voice[i] * voice[i] - self.before[i]) * self.weigh;
                    self.after[i] += (bent * bent - self.after[i]) * self.weigh;
                    // As loud as it went in. Both start from nothing together, so the first
                    // sample of a hit has the right gain already.
                    let even = (self.before[i] + FAINT) / (self.after[i] + FAINT * drive * drive);
                    let wet = bent * even.min(4.0).sqrt();
                    voice[i] += (wet - voice[i]) * folded;
                }
            }
            self.phase = phase;
            let mut sum = [0.0; 2];
            for i in 0..self.voices {
                self.low[i] += (voice[i] - self.low[i]) * self.air.now[i];
                sum[0] += self.low[i] * self.left.now[i];
                sum[1] += self.low[i] * self.right.now[i];
            }
            let head = self.headroom.tick();
            let mut y = self.dc.tick(sum.map(|v| v * head));
            if self.limit {
                y = self.limiter.tick(y);
            }
            *out = y;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::*;
    use super::*;
    use crate::dsp::scene::SlotScene;

    const SR: f32 = 48_000.0;

    #[test]
    fn nothing_passes_the_ceiling() {
        let mut l = Limiter::new(SR);
        for (i, x) in noise(48_000, 9).iter().enumerate() {
            let push = 1.0 + (i % 5000) as f32 * 0.01;
            let y = l.tick(x.map(|v| v * push * 4.0));
            assert!(y[0].abs() <= CEILING && y[1].abs() <= CEILING);
        }
        assert_eq!(Limiter::new(SR).tick([0.5, -0.5]), [0.5, -0.5]);
    }

    #[test]
    fn distance_delays_and_dims() {
        let mut s = SlotScene::new(E);
        s.knobs[k::AIR] = 0.0;
        let mut input = vec![[0.0; 2]; 9600];
        input[0] = [0.5; 2];
        let mut peak = |metres: f32| {
            s.bank.x[0] = metres / 50.0;
            let out = left(&render(
                &mut SpaceFold::new(SR),
                &frame(&s),
                &context(SR),
                &input,
            ));
            let at = (0..out.len())
                .max_by(|a, b| out[*a].abs().total_cmp(&out[*b].abs()))
                .expect("samples");
            (at, out[at].abs())
        };
        let ((near, loud), (far, dim)) = (peak(0.0), peak(50.0));
        assert_eq!(far - near, 7200, "50 m is 150 ms");
        assert!(dim < loud * 0.2);
    }

    #[test]
    fn folding_aliases_less_than_a_plain_sine_shaper() {
        // 5 kHz driven hard: the 5th harmonic (25 kHz) folds back to 23 kHz, the 7th to 13 kHz.
        let x = |i: usize| (TAU * 5000.0 * i as f32 / SR).sin() * 6.0;
        let smooth: Vec<f32> = (1..9600).map(|i| fold(x(i - 1), x(i))).collect();
        let plain: Vec<f32> = (1..9600).map(|i| x(i).sin()).collect();
        let alias = |v: &[f32]| tone(v, 13_000.0, 48e3) / tone(v, 5000.0, 48e3);
        assert!(alias(&smooth) < 0.5 * alias(&plain));
    }

    #[test]
    fn symmetry_adds_even_harmonics_but_no_dc() {
        let mut s = SlotScene::new(E);
        s.bank.x[0] = 0.0;
        s.knobs[k::FOLD] = 0.4;
        let run = |s: &SlotScene| {
            let input = sine(48_000, 300.0, SR, 0.5);
            left(&render(
                &mut SpaceFold::new(SR),
                &frame(s),
                &context(SR),
                &input,
            ))[24_000..]
                .to_vec()
        };
        let even = run(&s);
        s.knobs[k::SYMMETRY] = 1.0;
        let odd = run(&s);
        assert!(tone(&odd, 600.0, 48e3) > 20.0 * tone(&even, 600.0, 48e3));
        let mean = odd.iter().sum::<f32>() / odd.len() as f32;
        assert!(mean.abs() < 2e-3, "{mean}");
    }

    /// A slot with one cursor at `metres`.
    fn at(metres: f32, fold: f32) -> SlotScene {
        let mut s = SlotScene::new(E);
        s.bank.x[0] = metres / 50.0;
        (s.knobs[k::FOLD], s.knobs[k::AIR], s.knobs[k::LIMITER]) = (fold, 0.0, 0.0);
        s
    }

    /// The second half of what `s` makes of `input`.
    fn settled(s: &SlotScene, input: &[Stereo]) -> Vec<Stereo> {
        let out = render(&mut SpaceFold::new(SR), &frame(s), &context(SR), input);
        out[input.len() / 2..].to_vec()
    }

    #[test]
    fn fold_changes_the_tone_and_not_the_level() {
        // The peak of a usual sound, at -16 dB.
        let input = sine(48_000, 300.0, SR, 0.16);
        for metres in [0.0, 5.0, 20.0] {
            let plain = rms(&left(&settled(&at(metres, 0.0), &input)));
            let mut last = 0.0;
            for fold in [0.1, 0.2, 0.35, 0.5] {
                let out = left(&settled(&at(metres, fold), &input));
                let level = rms(&out) / plain;
                assert!((0.9..1.1).contains(&level), "{metres} m, {fold}: {level}");
                let third = tone(&out, 900.0, 48e3) / tone(&out, 300.0, 48e3);
                assert!(third > 1.5 * last, "{metres} m, {fold}: {third}");
                last = third;
            }
            // -7 dB at 50 %, as near as far.
            assert!(last > 0.3, "{metres} m: {last}");
        }
    }

    #[test]
    fn symmetry_keeps_the_level() {
        let input = sine(48_000, 300.0, SR, 0.16);
        for fold in [0.1, 0.3, 0.6] {
            let mut s = at(0.0, fold);
            let even = rms(&left(&settled(&s, &input)));
            s.knobs[k::SYMMETRY] = 1.0;
            let level = rms(&left(&settled(&s, &input))) / even;
            assert!((0.9..1.1).contains(&level), "{fold}: {level}");
        }
    }

    #[test]
    fn a_lone_cursor_keeps_the_width() {
        let input: Vec<Stereo> = sine(24_000, 300.0, SR, 0.3)
            .iter()
            .zip(sine(24_000, 500.0, SR, 0.3))
            .map(|(a, b)| [a[0], b[0]])
            .collect();
        let hears = |out: &[Stereo], c: usize, hz: f64| {
            tone(&out.iter().map(|v| v[c]).collect::<Vec<_>>(), hz, 48e3)
        };
        let out = settled(&at(0.0, 0.0), &input);
        assert!(hears(&out, 0, 300.0) > 100.0 * hears(&out, 0, 500.0));
        assert!(hears(&out, 1, 500.0) > 100.0 * hears(&out, 1, 300.0));
        // All the way to one side both channels are there, and nothing on the other side.
        let mut s = at(0.0, 0.0);
        s.bank.y[0] = 0.0;
        let out = settled(&s, &input);
        let (a, b) = (hears(&out, 0, 300.0), hears(&out, 0, 500.0));
        assert!((a / b - 1.0).abs() < 0.05, "{a} {b}");
        assert!(out.iter().all(|v| v[1].abs() < 1e-3));
    }

    #[test]
    fn air_is_heard_from_a_few_metres() {
        let input = sine(24_000, 6000.0, SR, 0.3);
        let mut s = at(5.0, 0.0);
        let clear = rms(&left(&settled(&s, &input)));
        s.knobs[k::AIR] = 1.0;
        let dull = rms(&left(&settled(&s, &input)));
        assert!(dull < 0.5 * clear, "{dull} of {clear}");
    }

    #[test]
    fn silence_and_hits_into_a_deep_fold_stay_in_bounds() {
        let mut s = at(0.0, 1.0);
        s.knobs[k::SYMMETRY] = 1.0;
        let mut input = vec![[0.0; 2]; 48_000];
        assert!(settled(&s, &input).iter().flatten().all(|v| v.abs() < 1e-4));
        for (i, x) in input.iter_mut().enumerate() {
            let t = (i % 12_000) as f32 / SR;
            *x = [0.5 * (-t * 40.0).exp() * (TAU * 200.0 * t).cos(); 2];
        }
        let out = render(&mut SpaceFold::new(SR), &frame(&s), &context(SR), &input);
        let most = out.iter().flatten().fold(0.0_f32, |m, v| m.max(v.abs()));
        assert!((0.1..1.5).contains(&most), "{most}");
    }
}
