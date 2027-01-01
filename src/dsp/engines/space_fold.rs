//! SPACE/FOLD: moving sources in a room, a wavefolder, and a safety limiter.

use super::{Context, Frame, Process, Stereo};
use crate::dsp::cursor::Lanes;
use crate::dsp::filter::{DcBlock, Glide, Ramp, one_pole, sin_turns};
use crate::dsp::ring::{Ring, mix_back_cubic};
use crate::dsp::spec::{Engine, knob::space as k};
use std::f32::consts::{FRAC_PI_2, FRAC_PI_4, TAU};

const N: usize = 8;
const E: Engine = Engine::Space;
/// Delay per metre: 150 ms at 50 m.
const SECONDS_PER_METRE: f32 = 0.003;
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

pub struct SpaceFold {
    sr: f32,
    input: [Ring; 2],
    target: Lanes<N>,
    delay: Lanes<N>,
    slew: f32,
    air: Ramp<N>,
    low: Lanes<N>,
    level: Ramp<N>,
    left: Ramp<N>,
    right: Ramp<N>,
    pickup: [Stereo; N],
    phase: Lanes<N>,
    drive: Glide,
    folded: Glide,
    symmetry: Glide,
    headroom: Glide,
    dc: DcBlock,
    limiter: Limiter,
    limit: bool,
    lanes: usize,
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
            pickup: [[1.0, 0.0]; N],
            phase: Lanes::ZERO,
            drive: Glide::default(),
            folded: Glide::default(),
            symmetry: Glide::default(),
            headroom: Glide::default(),
            dc,
            limiter: Limiter::new(sr),
            limit: true,
            lanes: 1,
            fresh: true,
        }
    }
}

impl Process for SpaceFold {
    fn reset(&mut self) {
        self.input.iter_mut().for_each(Ring::reset);
        self.low = Lanes::ZERO;
        self.phase = Lanes::ZERO;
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
            let metres = axes[0].map.value(f.x[i]);
            self.target[i] = 2.0 + metres * SECONDS_PER_METRE * self.sr;
            let cutoff = 20_000.0 * (-metres * 0.08 * f.knobs[k::AIR][i]).exp();
            air[i] = 1.0 - (-TAU * (cutoff / self.sr).min(0.45)).exp();
            if metres * f.knobs[k::AIR][i] == 0.0 {
                air[i] = 1.0;
            }
            level[i] = f.gain(E, i) / (1.0 + metres * 0.2);
            (right[i], left[i]) = (f.y[i].clamp(0.0, 1.0) * FRAC_PI_2).sin_cos();
            self.pickup[i] = f.stereo(i);
        }
        let started = if self.fresh { 0 } else { self.lanes };
        for i in started..lanes {
            self.delay[i] = self.target[i];
        }
        self.lanes = lanes;
        self.slew = one_pole(f.knob(E, k::DOPPLER) * 0.001, self.sr);
        self.air.aim(&air, self.fresh);
        self.level.aim(&level, self.fresh);
        self.left.aim(&left, self.fresh);
        self.right.aim(&right, self.fresh);
        let amount = f.knobs[k::FOLD][0];
        // The first tenth of the knob brings the folder in, the rest drives it.
        self.folded.aim((amount * 10.0).min(1.0), self.fresh);
        self.drive.aim(1.0 + 11.0 * amount * amount, self.fresh);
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
            let (mut dry, mut wet) = (Lanes::<N>::ZERO, Lanes::<N>::ZERO);
            for i in 0..self.lanes {
                self.delay[i] += (self.target[i] - self.delay[i]) * self.slew;
                let v = mix_back_cubic(&self.input, self.pickup[i], self.delay[i]);
                self.low[i] += (v - self.low[i]) * self.air.now[i];
                dry[i] = self.low[i] * self.level.now[i];
            }
            let phase = Lanes::<N>::from_fn(|i| dry[i] * drive + symmetry);
            if folded > 0.0 {
                for i in 0..N {
                    wet[i] = fold(self.phase[i], phase[i]);
                }
            }
            let mut sum = [0.0; 2];
            for i in 0..self.lanes {
                self.phase[i] = phase[i];
                let v = dry[i] + (wet[i] - dry[i]) * folded;
                sum[0] += v * self.left.now[i];
                sum[1] += v * self.right.now[i];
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
}
