//! TAPE: a varispeed loop with up to 32 taps.
//!
//! The memory is a strip of cells. Speed moves the write head: at 0.5x two samples go by per
//! cell, so the strip holds half the bandwidth and every tap comes back an octave down and at
//! half tempo until the strip is rewritten. A tap's delay is a distance on the strip.
//!
//! The loop gives back at most FEEDBACK of any frequency: every tap feeds it through a filter
//! whose peak is 1, and together they are one average of projections, which adds nothing.

use super::{Context, Frame, Process, Stereo};
use crate::dsp::cursor::{Lanes, MAX_TAPS, TapLanes};
use crate::dsp::filter::{Glide, Ramp, Svf, one_pole, soft_clip, svf_g};
use crate::dsp::ring::{CAPTURE_SECONDS, Ring, mix_at_cubic};
use crate::dsp::spec::{Engine, knob::tape as k};
use std::f32::consts::PI;

const N: usize = MAX_TAPS;
const E: Engine = Engine::Tape;
/// How long a tap takes to follow its cursor when it repitches.
const SLEW: f32 = 0.08;
/// The input is filtered fully below the first of these speeds and not at all above the second:
/// there is hardly anything to fold back, and SPEED may wobble around 1x.
const FILTERED: [f32; 2] = [0.85, 0.92];
/// Seconds to go from crossfading heads to sliding ones, which may be elsewhere.
const HAND_OVER: f32 = 0.01;

/// An eighth-order Butterworth low-pass that stays smooth while its cutoff moves.
#[derive(Clone, Debug, Default)]
struct Limit {
    sections: [Svf<2>; 4],
    g: Glide,
}

impl Limit {
    /// `cutoff` as a share of the sample rate.
    fn aim(&mut self, cutoff: f32, jump: bool) {
        self.g.aim((PI * cutoff).tan(), jump);
    }

    #[inline(always)]
    fn tick(&mut self, x: Stereo) -> Stereo {
        /// `2 cos` of the angles of the poles.
        const DAMP: [f32; 4] = [1.961_570_6, 1.662_939_2, 1.111_140_5, 0.390_180_65];
        let g = Lanes::splat(self.g.tick());
        let mut v = Lanes(x);
        for (section, damp) in self.sections.iter_mut().zip(DAMP) {
            (v, _) = section.tick(&v, &g, &Lanes::splat(damp));
        }
        v.0
    }
}

/// Lets each channel over to the other: 0 keeps them, 0.5 makes them equal, 1 swaps them. What
/// both have in common keeps its level at every setting.
#[inline(always)]
fn cross([l, r]: Stereo, amount: f32) -> Stereo {
    let over = (r - l) * amount;
    [l + over, r - over]
}

/// What goes back on the tape of `fed`, which is heard as `heard`. A narrow filter is heard
/// louder than it is fed, so it must saturate by what is heard.
#[inline(always)]
fn saturate(fed: f32, heard: f32) -> f32 {
    let peak = fed.abs().max(heard.abs());
    if peak > 0.5 {
        fed * (soft_clip(peak) / peak)
    } else {
        fed
    }
}

pub struct Tape {
    sr: f32,
    strip: [Ring; 2],
    /// Where the write head is, in cells.
    head: f64,
    last: Stereo,
    /// Takes out what the strip cannot hold at a low speed.
    limit: Limit,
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
    /// How much of the crossfading reads is heard instead of the sliding ones.
    fading: f32,
    filters: Svf<N>,
    g: Ramp<N>,
    damp: Ramp<N>,
    wet: Ramp<N>,
    level: Ramp<N>,
    /// How every tap couples to the channels.
    stereo: [Ramp<N>; 2],
    /// A tap on its own has a second ear, for what the first one does not take in of the two
    /// channels. So the sound stays as wide as it was.
    ear: Glide,
    ear_filter: Svf<1>,
    feedback: Glide,
    headroom: Glide,
    rotate: Glide,
    back: Stereo,
    lanes: usize,
    /// Lanes to run until the next update, with those that fade to nothing by then.
    heard: usize,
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
            limit: Limit::default(),
            filtered: Glide::default(),
            speed: Glide::default(),
            target: TapLanes::ZERO,
            delay: TapLanes::ZERO,
            slew: one_pole(SLEW, sr),
            grains: [[0.0; N]; 2],
            fade: 0.0,
            turn: 0,
            fade_len: 0.0,
            fading: 0.0,
            filters: Svf::default(),
            g: Ramp::default(),
            damp: Ramp::default(),
            wet: Ramp::default(),
            level: Ramp::default(),
            stereo: Default::default(),
            ear: Glide::default(),
            ear_filter: Svf::default(),
            feedback: Glide::default(),
            headroom: Glide::default(),
            rotate: Glide::default(),
            back: [0.0; 2],
            lanes: 1,
            heard: 1,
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

    /// What tap `i` plays into an ear that takes in `ear` of the channels.
    #[inline(always)]
    fn read(&self, i: usize, ear: Stereo) -> f32 {
        // Position 0 is the start of the first sample; the ring counts whole cells from 1.
        let at = |pos: f64| mix_at_cubic(&self.strip, ear, pos - 1.0);
        let mut v = 0.0;
        if self.fading > 0.0 {
            let (new, old) = (self.grains[self.turn][i], self.grains[self.turn ^ 1][i]);
            v = at(new);
            if new != old {
                v = v * self.fade + at(old) * (1.0 - self.fade);
            }
        }
        if self.fading < 1.0 {
            let sliding = at(self.head - f64::from(self.delay[i]));
            v = sliding + (v - sliding) * self.fading;
        }
        v
    }

    /// Move every head by one sample.
    #[inline(always)]
    fn advance(&mut self) {
        let n = self.heard;
        if self.fade_len > 0.0 {
            self.fading = (self.fading + 1.0 / (HAND_OVER * self.sr)).min(1.0);
            self.fade += 1.0 / self.fade_len;
            if self.fade >= 1.0 {
                self.fade -= 1.0;
                self.turn ^= 1;
                for i in 0..n {
                    self.grains[self.turn][i] = self.grain_start(i);
                }
                if self.fading == 1.0 {
                    self.delay = self.target;
                }
            }
        } else {
            self.fading = (self.fading - 1.0 / (HAND_OVER * self.sr)).max(0.0);
        }
        if self.fading < 1.0 {
            for i in 0..n {
                self.delay[i] += (self.target[i] - self.delay[i]) * self.slew;
            }
        }
    }
}

impl Process for Tape {
    fn reset(&mut self) {
        self.strip.iter_mut().for_each(Ring::reset);
        self.head = 0.0;
        self.last = [0.0; 2];
        self.limit = Limit::default();
        self.back = [0.0; 2];
        self.filters = Svf::default();
        self.ear_filter = Svf::default();
        (self.fade, self.fading, self.fade_len) = (0.0, 0.0, 0.0);
        self.fresh = true;
    }

    fn control(&mut self, f: &Frame, _: &Context) {
        let axes = E.axes();
        let speed = f.knob(E, k::SPEED);
        self.speed.aim(speed, self.fresh);
        self.limit.aim(0.42 * speed.min(1.0), self.fresh);
        let [full, none] = FILTERED;
        let share = ((none - speed) / (none - full)).clamp(0.0, 1.0);
        self.filtered.aim(share, self.fresh);
        self.fade_len = f.knob(E, k::FADE) * 0.001 * self.sr;
        if self.fade_len < 16.0 {
            self.fade_len = 0.0;
        }
        let longest = CAPTURE_SECONDS * self.sr;
        // A lane that has just ended keeps its filter while it fades to nothing.
        let (mut g, mut damp, mut wet) = (self.g.now, self.damp.now, self.wet.now);
        let mut level = TapLanes::ZERO;
        let mut stereo = [0, 1].map(|c| self.stereo[c].now);
        let mut total = 0.0;
        for i in 0..f.lanes {
            self.target[i] = (axes[0].map.value(f.x[i]) * self.sr).clamp(1.0, longest);
            g[i] = svf_g(axes[1].map.value(f.y[i]), self.sr);
            let q = f.lane_knob(E, k::Q, i);
            damp[i] = 1.0 / (0.5 + q * q);
            wet[i] = (q * 2.0).min(1.0);
            level[i] = f.gain(E, i);
            total += level[i];
            [stereo[0][i], stereo[1][i]] = f.stereo(i);
        }
        let started = if self.fresh { 0 } else { self.lanes };
        for i in started..f.lanes {
            self.delay[i] = self.target[i];
            g_now(&mut self.g, &g, i);
            g_now(&mut self.damp, &damp, i);
            g_now(&mut self.wet, &wet, i);
            for c in 0..2 {
                g_now(&mut self.stereo[c], &stereo[c], i);
            }
            for grain in 0..2 {
                self.grains[grain][i] = self.grain_start(i);
            }
        }
        if self.fade_len > 0.0 && self.fading == 0.0 {
            // Both reads start where the head slides, so they can take over at once. The strip
            // moves once more before they are heard.
            let head = self.head + f64::from(self.speed.now);
            for i in 0..f.lanes {
                let at = head - f64::from(self.delay[i]);
                self.grains.iter_mut().for_each(|grain| grain[i] = at);
            }
            self.fading = 1.0;
        }
        self.heard = f.lanes.max(if self.fresh { 0 } else { self.lanes });
        self.lanes = f.lanes;
        self.g.aim(&g, self.fresh);
        self.damp.aim(&damp, self.fresh);
        self.wet.aim(&wet, self.fresh);
        self.level.aim(&level, self.fresh);
        for (now, stereo) in self.stereo.iter_mut().zip(&stereo) {
            now.aim(stereo, self.fresh);
        }
        // It closes as a second tap fades in.
        self.ear.aim(1.0 - f.weight[1], self.fresh);
        self.headroom.aim(f.headroom(), self.fresh);
        // All taps together feed back what one would, so adding taps cannot start a howl.
        self.feedback
            .aim(f.knob(E, k::FEEDBACK) * 0.01 / total.max(1.0), self.fresh);
        self.rotate
            .aim(f.knobs[k::ROTATE][0].clamp(0.0, 1.0), self.fresh);
        self.fresh = false;
    }

    fn process(&mut self, main: &[Stereo], _side: &[Stereo], out: &mut [Stereo]) {
        let n = self.heard;
        for (x, out) in main.iter().zip(out) {
            let speed = self.speed.tick();
            let mut x = [x[0] + self.back[0], x[1] + self.back[1]];
            let share = self.filtered.tick();
            // It always listens, so that it can fade in at any time.
            let limited = self.limit.tick(x);
            for (x, limited) in x.iter_mut().zip(limited) {
                *x += (limited - *x) * share;
            }
            self.record(x, f64::from(speed));
            self.advance();

            for r in [&mut self.g, &mut self.damp, &mut self.wet, &mut self.level] {
                r.tick();
            }
            self.stereo.iter_mut().for_each(Ramp::tick);
            let mut tap = TapLanes::ZERO;
            for i in 0..n {
                tap[i] = self.read(i, [0, 1].map(|c| self.stereo[c].now[i]));
            }
            let (_, band) = self.filters.tick(&tap, &self.g.now, &self.damp.now);
            let mut fed = TapLanes::ZERO;
            for i in 0..N {
                let calm = self.damp.now[i].sqrt().min(1.0);
                let shaped = band[i] * calm;
                tap[i] = (tap[i] + (shaped - tap[i]) * self.wet.now[i]) * self.level.now[i];
                // A narrow filter is louder at its peak. The loop must not be.
                fed[i] = tap[i] * calm;
            }
            let (mut sum, mut back) = ([0.0; 2], [0.0; 2]);
            for c in 0..2 {
                for i in 0..n {
                    sum[c] += tap[i] * self.stereo[c].now[i];
                    back[c] += fed[i] * self.stereo[c].now[i];
                }
            }
            let ear = self.ear.tick();
            if ear > 0.0 {
                let [l, r] = [0, 1].map(|c| self.stereo[c].now[0]);
                let side = [-r, l];
                let (d, v) = (self.damp.now[0], self.read(0, side));
                let calm = d.sqrt().min(1.0);
                let (_, band) = self.ear_filter.tick_one(0, v, self.g.now[0], d);
                let v = (v + (band * calm - v) * self.wet.now[0]) * self.level.now[0] * ear;
                for c in 0..2 {
                    sum[c] += v * side[c];
                    back[c] += v * calm * side[c];
                }
            } else {
                self.ear_filter = Svf::default();
            }
            // Grains run at the acoustic rate whatever the head does. Against a slower or faster
            // head that shifts the pitch again and again: the barber pole. Once they are on
            // their way out they keep their distance to the head instead.
            let step = if self.fade_len > 0.0 { 1.0 } else { speed };
            for grain in &mut self.grains {
                grain[..n].iter_mut().for_each(|at| *at += f64::from(step));
            }

            let fb = self.feedback.tick();
            let back = [0, 1].map(|c| saturate(back[c] * fb, sum[c] * fb));
            self.back = cross(back, self.rotate.tick());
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
            for i in 5000..20_000 {
                for c in 0..2 {
                    let d = (out[i][c] - input[i - 4800][c]).abs();
                    assert!(d < 0.02, "fade {fade}, sample {i}: off by {d}");
                }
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

    /// `n` taps at these delays, with the same filter.
    fn taps(delays: &[f32], hz: f32) -> SlotScene {
        let mut s = tap(delays[0]);
        s.bank.active_count = delays.len();
        for (i, d) in delays.iter().enumerate() {
            s.bank.x[i] = E.axes()[0].map.norm(*d);
            s.bank.y[i] = E.axes()[1].map.norm(hz);
            s.bank.z[i] = E.axes()[2].map.norm(1.0);
        }
        s
    }

    #[test]
    fn up_to_full_feedback_every_echo_dies_away() {
        let mut input = noise(192_000, 3);
        input[4800..].fill([0.0; 2]);
        let near = [0.05, 0.05, 0.05, 0.05];
        for q in [0.35, 0.7, 2.0, 12.0] {
            for (speed, fade) in [(1.0, 0.0), (0.5, 0.0), (0.97, 0.0), (1.6, 20.0)] {
                for delays in [&near[..1], &near[..], &[0.03, 0.05, 0.08]] {
                    let mut s = taps(delays, 700.0);
                    // Their peaks are close enough to add up.
                    for (i, y) in s.bank.y.0.iter_mut().take(delays.len()).enumerate() {
                        *y += 0.002 * i as f32;
                    }
                    s.spread = 1.0;
                    set(&mut s, k::FEEDBACK, 100.0);
                    set(&mut s, k::Q, q);
                    set(&mut s, k::SPEED, speed);
                    set(&mut s, k::FADE, fade);
                    let out = left(&render(
                        &mut Tape::new(SR),
                        &frame(&s),
                        &context(SR),
                        &input,
                    ));
                    let (early, late) = (rms(&out[48_000..96_000]), rms(&out[144_000..]));
                    assert!(
                        late <= early * 1.001 + 1e-6,
                        "Q {q}, speed {speed}, {} taps: {early} became {late}",
                        delays.len()
                    );
                }
            }
        }
    }

    #[test]
    fn a_howl_is_no_louder_through_a_narrow_filter() {
        let mut s = taps(&[0.05], 1000.0);
        set(&mut s, k::FEEDBACK, 110.0);
        set(&mut s, k::Q, 12.0);
        let mut input = sine(480_000, 1000.0, SR, 0.1);
        input[48_000..].fill([0.0; 2]);
        let out = left(&render(
            &mut Tape::new(SR),
            &frame(&s),
            &context(SR),
            &input,
        ));
        let howl = out[432_000..].iter().fold(0.0_f32, |m, v| m.max(v.abs()));
        assert!((0.3..1.2).contains(&howl), "{howl}");
    }

    /// The peak of each channel in round `i` of echoes 0.1 s apart.
    fn echo(out: &[Stereo], i: usize) -> Stereo {
        let near = &out[i * 4800 - 20..i * 4800 + 20];
        [0, 1].map(|c| near.iter().fold(0.0, |m, x| x[c].abs().max(m)))
    }

    #[test]
    fn rotate_takes_nothing_from_the_echoes() {
        let mut input = vec![[0.0; 2]; 48_000];
        input[0] = [0.4; 2];
        for (delays, spread) in [(&[0.1][..], 0.5), (&[0.1, 0.1], 0.5), (&[0.1, 0.1], 1.0)] {
            let last = |rotate: f32| {
                let mut s = taps(delays, 700.0);
                s.spread = spread;
                set(&mut s, k::FEEDBACK, 80.0);
                set(&mut s, k::ROTATE, rotate);
                echo(
                    &render(&mut Tape::new(SR), &frame(&s), &context(SR), &input),
                    5,
                )
            };
            let plain = last(0.0);
            assert!(plain[0] > 0.01);
            for rotate in [25.0, 50.0, 100.0] {
                for (v, plain) in last(rotate).into_iter().zip(plain) {
                    assert!(
                        (v - plain).abs() < 0.01 * plain,
                        "{rotate}: {v}, not {plain}"
                    );
                }
            }
        }
    }

    #[test]
    fn full_rotate_is_ping_pong() {
        let mut input = vec![[0.0; 2]; 48_000];
        input[0] = [0.4, 0.0];
        for delays in [&[0.1][..], &[0.1, 0.1]] {
            let mut s = taps(delays, 700.0);
            set(&mut s, k::FEEDBACK, 80.0);
            set(&mut s, k::ROTATE, 100.0);
            let out = render(&mut Tape::new(SR), &frame(&s), &context(SR), &input);
            for round in 1..6 {
                let [l, r] = echo(&out, round);
                let (here, there) = if round % 2 == 1 { (l, r) } else { (r, l) };
                assert!(here > 0.001 && there < 0.01 * here, "{round}: {l} {r}");
            }
        }
    }

    #[test]
    fn a_tap_on_its_own_keeps_the_width() {
        let input = noise(20_000, 8);
        let mut s = taps(&[0.1], 700.0);
        for q in [0.0, 3.0] {
            set(&mut s, k::Q, q);
            let run =
                |input: &[Stereo]| render(&mut Tape::new(SR), &frame(&s), &context(SR), input);
            let wide = run(&input);
            for c in 0..2 {
                // Each channel comes out as if the other one were the same.
                let alone: Vec<_> = input.iter().map(|x| [x[c]; 2]).collect();
                let alone = run(&alone);
                for (a, b) in wide.iter().zip(&alone) {
                    assert!((a[c] - b[c]).abs() < 1e-4);
                    assert!((b[0] - b[1]).abs() < 1e-6);
                }
            }
        }
    }

    /// The largest fourth difference in `out`: next to nothing for a low note, a lot for a tick.
    fn kink(out: &[Stereo]) -> f32 {
        left(out)
            .windows(5)
            .map(|w| (w[0] - 4.0 * w[1] + 6.0 * w[2] - 4.0 * w[3] + w[4]).abs())
            .fold(0.0, f32::max)
    }

    #[test]
    fn nothing_ticks_when_speed_fade_or_the_taps_change() {
        let input = sine(96_000, 300.0, SR, 0.5);
        // From one scene to the other as the plugin does it: eased, not at once.
        let change = |from: &SlotScene, to: &SlotScene| {
            let mut f = frame(from);
            let end = frame(to);
            let out = render_with(&mut Tape::new(SR), &input, &input, |b| {
                if b >= 1000 {
                    for (now, end) in f.knobs.iter_mut().zip(&end.knobs) {
                        let v = now[0] + (end[0] - now[0]) * 0.08;
                        *now = crate::dsp::cursor::Lanes::splat(v);
                    }
                    for i in 0..N {
                        let way = end.weight[i] - f.weight[i];
                        f.weight[i] += way.clamp(-1.0 / 18.0, 1.0 / 18.0);
                        if end.weight[i] > 0.0 {
                            (f.x[i], f.y[i], f.z[i]) = (end.x[i], end.y[i], end.z[i]);
                        }
                    }
                    f.lanes = (0..N)
                        .rev()
                        .find(|i| f.weight[*i] > 0.0)
                        .map_or(1, |i| i + 1);
                }
                (f, context(SR))
            });
            kink(&out[30_000..])
        };
        let with = |knobs: &[(usize, f32)], delays: &[f32]| {
            let mut s = taps(delays, 700.0);
            for (knob, v) in knobs {
                set(&mut s, *knob, *v);
            }
            s
        };
        let plain = with(&[], &[0.1]);
        let slow = with(&[(k::SPEED, 0.5)], &[0.1]);
        let two = with(&[], &[0.1, 0.23]);
        let faded = with(&[(k::FADE, 60.0)], &[0.1]);
        for (what, from, to) in [
            ("slower", &plain, &slow),
            ("faster", &slow, &plain),
            ("fade on", &plain, &faded),
            ("fade off", &faded, &plain),
            ("one more", &plain, &two),
            ("one less", &two, &plain),
        ] {
            let kink = change(from, to);
            assert!(kink < 0.008, "{what}: {kink}");
        }
    }

    #[test]
    fn leaving_the_crossfade_at_another_speed_does_not_jump() {
        // With a low note and long grains, all that could jump is the change to sliding heads.
        let input = sine(96_000, 60.0, SR, 0.5);
        let mut s = taps(&[0.1], 700.0);
        set(&mut s, k::SPEED, 0.5);
        let sliding = frame(&s);
        set(&mut s, k::FADE, 60.0);
        let fading = frame(&s);
        let out = render_with(&mut Tape::new(SR), &input, &input, |b| {
            (if b < 1000 { fading } else { sliding }, context(SR))
        });
        let step = left(&out[31_900..32_200])
            .windows(2)
            .map(|w| (w[1] - w[0]).abs())
            .fold(0.0, f32::max);
        assert!(step < 0.02, "{step}");
    }
}
