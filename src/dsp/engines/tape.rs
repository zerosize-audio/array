//! TAPE: a varispeed loop with up to 32 taps.
//!
//! The memory is a strip of cells. Speed moves the write head: at 0.5x two samples go by per
//! cell, so the strip holds half the bandwidth and every tap comes back an octave down and at
//! half tempo until the strip is rewritten. A tap's delay is a distance on the strip.

use super::{Context, Frame, Process, Stereo};
use crate::dsp::cursor::{Givens, MAX_TAPS, TapLanes};
use crate::dsp::filter::{Cutoff, Glide, Ramp, Steep, Svf, one_pole, soft_clip, svf_g};
use crate::dsp::ring::{CAPTURE_SECONDS, Ring, mix_at_cubic};
use crate::dsp::spec::{Engine, knob::tape as k};

const N: usize = MAX_TAPS;
const E: Engine = Engine::Tape;
/// How long a tap takes to follow its cursor when it repitches.
const SLEW: f32 = 0.08;
/// The input is filtered fully below the first of these speeds and not at all above the second:
/// there is hardly anything to fold back, and SPEED may wobble around 1x.
const FILTERED: [f32; 2] = [0.85, 0.92];

pub struct Tape {
    sr: f32,
    strip: [Ring; 2],
    /// Where the write head is, in cells.
    head: f64,
    last: Stereo,
    /// Takes out what the strip cannot hold at a low speed.
    limit: [Steep; 2],
    cutoff: Cutoff,
    filtered: Glide,
    speed: Glide,
    /// Delay of every tap in cells: where it should be, and where it is while it slews.
    target: TapLanes,
    delay: TapLanes,
    slew: f32,
    /// Two overlapping reads per tap when Fade is on, and the crossfade between them.
    grains: [[f64; N]; 2],
    fade: f32,
    turn: usize,
    /// Samples per crossfade; 0 repitches.
    fade_len: f32,
    filters: Svf<N>,
    g: Ramp<N>,
    damp: Ramp<N>,
    wet: Ramp<N>,
    level: Ramp<N>,
    stereo: [Stereo; N],
    feedback: Glide,
    headroom: Glide,
    rotate: Givens,
    back: Stereo,
    lanes: usize,
    fresh: bool,
}

impl Tape {
    #[must_use]
    pub fn new(sr: f32) -> Self {
        Self {
            sr,
            strip: [0, 1].map(|_| Ring::new((CAPTURE_SECONDS * sr) as usize + 64)),
            head: 0.0,
            last: [0.0; 2],
            limit: Default::default(),
            cutoff: Cutoff::new(0.42),
            filtered: Glide::default(),
            speed: Glide::default(),
            target: TapLanes::ZERO,
            delay: TapLanes::ZERO,
            slew: one_pole(SLEW, sr),
            grains: [[0.0; N]; 2],
            fade: 0.0,
            turn: 0,
            fade_len: 0.0,
            filters: Svf::default(),
            g: Ramp::default(),
            damp: Ramp::default(),
            wet: Ramp::default(),
            level: Ramp::default(),
            stereo: [[1.0, 0.0]; N],
            feedback: Glide::default(),
            headroom: Glide::default(),
            rotate: Givens::new(0.0),
            back: [0.0; 2],
            lanes: 1,
            fresh: true,
        }
    }

    /// Move the write head by `speed` cells and lay `x` on every cell it passes.
    #[inline(always)]
    fn record(&mut self, x: Stereo, speed: f64) {
        let next = self.head + speed;
        // The head is never negative.
        let mut cell = (self.head as u64 + 1) as f64;
        while cell <= next {
            let t = ((cell - self.head) / speed) as f32;
            for c in 0..2 {
                self.strip[c].push(self.last[c] + (x[c] - self.last[c]) * t);
            }
            cell += 1.0;
        }
        self.head = next;
        self.last = x;
    }

    /// Where a new grain of tap `i` starts: far enough back that it cannot overtake the head.
    fn grain_start(&self, i: usize) -> f64 {
        let gain = 2.0 * f64::from(self.fade_len) * (1.0 - f64::from(self.speed.now)).max(0.0);
        self.head - f64::from(self.target[i]).max(gain + 1.0)
    }

    #[inline(always)]
    fn read(&self, i: usize, pos: f64) -> f32 {
        // Position 0 is the start of the first sample; the ring counts whole cells from 1.
        mix_at_cubic(&self.strip, self.stereo[i], pos - 1.0)
    }
}

impl Process for Tape {
    fn reset(&mut self) {
        self.strip.iter_mut().for_each(Ring::reset);
        self.head = 0.0;
        self.last = [0.0; 2];
        self.limit = Default::default();
        self.back = [0.0; 2];
        self.filters = Svf::default();
        self.fade = 0.0;
        self.fresh = true;
    }

    fn control(&mut self, f: &Frame, _: &Context) {
        let axes = E.axes();
        let speed = f.knob(E, k::SPEED);
        self.speed.aim(speed, self.fresh);
        self.cutoff = Cutoff::new(0.42 * speed.min(1.0));
        let [full, none] = FILTERED;
        let share = ((none - speed) / (none - full)).clamp(0.0, 1.0);
        self.filtered.aim(share, self.fresh);
        let was_fading = self.fade_len > 0.0;
        self.fade_len = f.knob(E, k::FADE) * 0.001 * self.sr;
        if self.fade_len < 16.0 {
            self.fade_len = 0.0;
        }
        let longest = CAPTURE_SECONDS * self.sr;
        let (mut g, mut damp) = (TapLanes::ZERO, TapLanes::ZERO);
        let (mut wet, mut level) = (TapLanes::ZERO, TapLanes::ZERO);
        let mut total = 0.0;
        for i in 0..f.lanes {
            self.target[i] = (axes[0].map.value(f.x[i]) * self.sr).clamp(1.0, longest);
            g[i] = svf_g(axes[1].map.value(f.y[i]), self.sr);
            let q = f.lane_knob(E, k::Q, i);
            damp[i] = 1.0 / (0.5 + q * q);
            wet[i] = (q * 2.0).min(1.0);
            level[i] = f.gain(E, i);
            total += level[i];
            self.stereo[i] = f.stereo(i);
        }
        let started = if self.fresh { 0 } else { self.lanes };
        for i in started..f.lanes {
            self.delay[i] = self.target[i];
            g_now(&mut self.g, &g, i);
            g_now(&mut self.damp, &damp, i);
            g_now(&mut self.wet, &wet, i);
            for grain in 0..2 {
                self.grains[grain][i] = self.grain_start(i);
            }
        }
        if self.fade_len > 0.0 && !was_fading {
            for i in 0..f.lanes {
                let at = self.head - f64::from(self.delay[i]);
                self.grains.iter_mut().for_each(|grain| grain[i] = at);
            }
        }
        self.lanes = f.lanes;
        self.g.aim(&g, self.fresh);
        self.damp.aim(&damp, self.fresh);
        self.wet.aim(&wet, self.fresh);
        self.level.aim(&level, self.fresh);
        self.headroom.aim(f.headroom(), self.fresh);
        // All taps together feed back what one would, so adding taps cannot start a howl.
        self.feedback
            .aim(f.knob(E, k::FEEDBACK) * 0.01 / total.max(1.0), self.fresh);
        self.rotate = Givens::new(f.knobs[k::ROTATE][0]);
        self.fresh = false;
    }

    fn process(&mut self, main: &[Stereo], _side: &[Stereo], out: &mut [Stereo]) {
        let n = self.lanes;
        for (x, out) in main.iter().zip(out) {
            let speed = self.speed.tick();
            let mut x = [x[0] + self.back[0], x[1] + self.back[1]];
            let share = self.filtered.tick();
            for (x, limit) in x.iter_mut().zip(&mut self.limit) {
                // It always listens, so that it can fade in at any time.
                *x += (limit.tick(*x, &self.cutoff) - *x) * share;
            }
            self.record(x, f64::from(speed));

            let mut tap = TapLanes::ZERO;
            if self.fade_len > 0.0 {
                self.fade += 1.0 / self.fade_len;
                if self.fade >= 1.0 {
                    self.fade -= 1.0;
                    self.turn ^= 1;
                    for i in 0..n {
                        self.grains[self.turn][i] = self.grain_start(i);
                        self.delay[i] = self.target[i];
                    }
                }
                let t = self.fade;
                for i in 0..n {
                    let (new, old) = (self.grains[self.turn][i], self.grains[self.turn ^ 1][i]);
                    // Grains run at the acoustic rate whatever the head does. Against a slower
                    // or faster head that shifts the pitch again and again: the barber pole.
                    self.grains[self.turn][i] += 1.0;
                    self.grains[self.turn ^ 1][i] += 1.0;
                    tap[i] = if new == old {
                        self.read(i, new)
                    } else {
                        self.read(i, new) * t + self.read(i, old) * (1.0 - t)
                    };
                }
            } else {
                for i in 0..n {
                    self.delay[i] += (self.target[i] - self.delay[i]) * self.slew;
                    tap[i] = self.read(i, self.head - f64::from(self.delay[i]));
                }
            }

            self.g.tick();
            self.damp.tick();
            self.wet.tick();
            self.level.tick();
            let (_, band) = self.filters.tick(&tap, &self.g.now, &self.damp.now);
            let mut sum = [0.0; 2];
            for i in 0..N {
                let d = self.damp.now[i];
                let shaped = band[i] * d.sqrt().min(1.0);
                tap[i] = (tap[i] + (shaped - tap[i]) * self.wet.now[i]) * self.level.now[i];
            }
            for i in 0..n {
                sum[0] += tap[i] * self.stereo[i][0];
                sum[1] += tap[i] * self.stereo[i][1];
            }
            let fb = self.feedback.tick();
            self.back = self.rotate.apply(sum.map(|v| soft_clip(v * fb)));
            let head = self.headroom.tick();
            *out = sum.map(|v| v * head);
        }
    }
}

/// Start lane `i` at its target instead of gliding from whatever it held.
fn g_now(ramp: &mut Ramp<N>, target: &TapLanes, i: usize) {
    ramp.now[i] = target[i];
}

#[cfg(test)]
mod tests {
    use super::super::testing::*;
    use super::*;
    use crate::dsp::scene::SlotScene;

    const SR: f32 = 48_000.0;

    fn tap(seconds: f32) -> SlotScene {
        let mut s = SlotScene::new(E);
        s.bank.x[0] = E.axes()[0].map.norm(seconds);
        s.spread = 0.0;
        s.knobs[k::FEEDBACK] = 0.0;
        s
    }

    fn set(s: &mut SlotScene, knob: usize, v: f32) {
        s.knobs[knob] = E.knobs()[knob].map.norm(v);
    }

    #[test]
    fn a_tap_is_a_clean_delay() {
        let input = noise(20_000, 5);
        for fade in [0.0, 50.0] {
            let mut s = tap(0.1);
            set(&mut s, k::FADE, fade);
            let out = render(&mut Tape::new(SR), &frame(&s), &context(SR), &input);
            let input = both(&input);
            for i in 5000..20_000 {
                let d = (out[i][0] - input[i - 4800]).abs();
                assert!(d < 0.02, "fade {fade}, sample {i}: off by {d}");
            }
        }
    }

    #[test]
    fn a_slow_tape_drops_what_it_cannot_hold() {
        // At half speed the strip ends at 12 kHz: 15 kHz would come back as 9 kHz.
        let mut s = tap(0.1);
        set(&mut s, k::SPEED, 0.5);
        let level = |hz: f32| {
            let input = sine(48_000, hz, SR, 0.5);
            let out = render(&mut Tape::new(SR), &frame(&s), &context(SR), &input);
            rms(&left(&out)[24_000..])
        };
        assert!(level(15_000.0) < 0.03);
        assert!(level(3000.0) > 0.3);
    }

    #[test]
    fn echoes_at_normal_levels_come_back_clean() {
        let mut s = tap(0.05);
        set(&mut s, k::FEEDBACK, 70.0);
        let input = sine(96_000, 200.0, SR, 0.1);
        let out = render(&mut Tape::new(SR), &frame(&s), &context(SR), &input);
        let out = &left(&out)[48_000..];
        assert!(tone(out, 600.0, 48e3) < 0.002 * tone(out, 200.0, 48e3));
    }

    #[test]
    fn half_speed_plays_an_octave_down() {
        let input = sine(96_000, 1000.0, SR, 0.5);
        let mut s = tap(0.5);
        let full = frame(&s);
        set(&mut s, k::SPEED, 0.5);
        let half = frame(&s);
        // Record at full speed, then slow the head: what is on the strip comes back lower.
        let out = left(&render_with(&mut Tape::new(SR), &input, &input, |b| {
            (if b < 1000 { full } else { half }, context(SR))
        }));
        let slowed = &out[36_000..46_000];
        assert!(tone(slowed, 500.0, 48e3) > 0.4);
        assert!(tone(slowed, 1000.0, 48e3) < 0.02);
    }

    #[test]
    fn fading_at_another_speed_shifts_the_pitch_for_good() {
        // Long after the strip was rewritten at 0.5x, plain taps are back at pitch and faded
        // ones, reading at the acoustic rate, are an octave up.
        let input = sine(144_000, 500.0, SR, 0.5);
        let mut s = tap(0.25);
        set(&mut s, k::SPEED, 0.5);
        let run = |s: &SlotScene| {
            let out = render(&mut Tape::new(SR), &frame(s), &context(SR), &input);
            left(&out)[96_000..].to_vec()
        };
        let plain = run(&s);
        assert!(tone(&plain, 500.0, 48e3) > 0.4);
        set(&mut s, k::FADE, 60.0);
        let faded = run(&s);
        let around = |hz: f64| {
            (-20..=20)
                .map(|d| tone(&faded, hz + f64::from(d), 48e3).powi(2))
                .sum::<f64>()
        };
        assert!(around(1000.0) > 20.0 * around(500.0));
    }

    #[test]
    fn full_feedback_with_all_taps_stays_bounded() {
        let mut s = tap(0.05);
        s.bank.active_count = 32;
        for i in 0..32 {
            s.bank.x[i] = 0.2 + 0.015 * i as f32;
        }
        set(&mut s, k::FEEDBACK, 110.0);
        set(&mut s, k::ROTATE, 0.4);
        set(&mut s, k::Q, 12.0);
        let out = render(
            &mut Tape::new(SR),
            &frame(&s),
            &context(SR),
            &noise(96_000, 2),
        );
        assert!(
            out.iter()
                .flatten()
                .all(|v| v.is_finite() && v.abs() < 40.0)
        );
    }
}
