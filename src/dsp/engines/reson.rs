//! RESON: sixteen dispersive waveguide combs.
//!
//! Each cursor is a delay loop: a fractional delay line, two all-pass sections (Warp), a
//! one-pole low-pass (Damp) and the loop gain. The delay line is shortened by exactly the phase
//! delay of the other parts at the fundamental, so the pitch stays put while Warp and Damp turn.
//!
//! The fraction of the delay is a first-order all-pass (Thiran) and not a Lagrange
//! interpolator: that one loses treble on every pass, which would let HOLD die within a second
//! at the top of the range. The all-pass keeps its last output across a change of the whole
//! part, so gliding does not click.

use std::f32::consts::{LN_10, TAU};

use super::{Context, Frame, Process, Stereo};
use crate::dsp::cursor::{Givens, MAX_CURSORS, SUB_BLOCK, SimdLanes};
use crate::dsp::filter::{DcBlock, Glide, Ramp, one_pole, soft_bound};
use crate::dsp::ring::Ring;
use crate::dsp::spec::{Engine, knob::reson as k};

const N: usize = MAX_CURSORS;
const E: Engine = Engine::Reson;
/// The lowest fundamental the lines are long enough for.
const MIN_HZ: f32 = 2.0;
/// The part of the period Warp may move from the line into the all-passes.
const WARP_SHARE: f32 = 0.55;

/// How long a followed pitch takes to a new one, as two time constants in seconds. At once, the
/// delay lines would jump, which clicks.
const FOLLOW: f32 = 0.012;

/// A line whose length changes faster than this, in samples per sample, is read by a straight
/// line between its samples: the all-pass cannot settle there and would tick.
const FAST: f32 = 0.01;

/// Sixteen delay lines written in step, one row per sample.
struct LaneRing {
    rows: Box<[SimdLanes]>,
    index: usize,
    written: usize,
}

impl LaneRing {
    fn new(len: usize) -> Self {
        Self {
            rows: vec![SimdLanes::ZERO; len].into_boxed_slice(),
            index: 0,
            written: 0,
        }
    }

    #[inline(always)]
    fn back(&self, lane: usize, delay: usize) -> f32 {
        if delay > self.written {
            return 0.0;
        }
        let i = if self.index >= delay {
            self.index - delay
        } else {
            self.index + self.rows.len() - delay
        };
        self.rows[i][lane]
    }

    #[inline(always)]
    fn push(&mut self, row: SimdLanes) {
        self.rows[self.index] = row;
        self.index += 1;
        if self.index == self.rows.len() {
            self.index = 0;
        }
        self.written = (self.written + 1).min(self.rows.len());
    }
}

/// What the loop of one cursor needs for a given pitch, decay and colour.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Tuning {
    /// Delay line length, including the fraction, as it is at the fundamental.
    delay: f32,
    /// How far the fraction's all-pass must lean to be exact there: see [`thiran`].
    lean: f32,
    half: f32,
    warp: f32,
    damp: f32,
    gain: f32,
}

/// Phase delay in samples at `w` of the all-pass `(c + z^-1) / (1 + c z^-1)`.
fn allpass_delay(c: f64, w: f64) -> f64 {
    1.0 - 2.0 * (c * w.sin()).atan2(1.0 + c * w.cos()) / w
}

/// The coefficient of the all-pass that is `p` samples late at a fundamental of `w` radians per
/// sample, for `lean = w * w / 6`. This is `sin((1 - p) w / 2) / sin((1 + p) w / 2)` to the
/// second order, which is good to a few hundredths of a cent up to an eighth of the sample rate.
#[inline(always)]
fn thiran(p: f32, lean: f32) -> f32 {
    (1.0 - p) / (1.0 + p) * (1.0 + p * lean)
}

impl Tuning {
    fn new(hz: f32, decay: f32, damp: f32, warp: f32, sr: f32) -> Self {
        let period = f64::from(sr) / f64::from(hz);
        let w = std::f64::consts::TAU / period;

        // Warp: two equal sections whose delay at DC is a share of the period. They pass high
        // partials sooner than the fundamental, which sharpens them like a stiff bar.
        let dc = 1.0 + f64::from(warp) * (period * f64::from(WARP_SHARE) * 0.5 - 1.0).max(0.0);
        let c = (1.0 - dc) / (1.0 + dc);
        let warp_delay = 2.0 * allpass_delay(c, w);

        // Damp: the cutoff falls from Nyquist to the fundamental, so it sounds alike over the
        // keyboard. At 0 the filter is exactly out of the way.
        let cutoff = hz * (0.45 * sr / hz).powf(1.0 - damp);
        let d = f64::from((-TAU * cutoff / sr).exp() * (damp * 10.0).min(1.0));
        let (sin, cos) = w.sin_cos();
        let damp_delay = (d * sin).atan2(1.0 - d * cos) / w;
        let damp_gain = (1.0 - d) / (1.0 - 2.0 * d * cos + d * d).sqrt();

        let line = (period - warp_delay - damp_delay).max(1.5);

        // -60 dB after `decay`, making up for what Damp takes at the fundamental. More than
        // unity would let DC grow.
        let per_pass =
            (-3.0 * f64::from(LN_10) * period / (f64::from(decay) * f64::from(sr))).exp();
        Self {
            delay: line as f32,
            lean: (w * w / 6.0) as f32,
            half: (period * 0.5) as f32,
            warp: c as f32,
            damp: d as f32,
            gain: (per_pass / damp_gain).min(1.0) as f32,
        }
    }
}

#[derive(Default)]
struct Loops {
    delay: Ramp<N>,
    lean: Ramp<N>,
    half: Ramp<N>,
    warp: Ramp<N>,
    damp: Ramp<N>,
    gain: Ramp<N>,
    drive: Ramp<N>,
    level: Ramp<N>,
    predelay: Ramp<N>,
    // Filter memories.
    line: SimdLanes,
    ap_x: [SimdLanes; 2],
    ap_y: [SimdLanes; 2],
    low: SimdLanes,
}

pub struct Reson {
    sr: f32,
    lines: LaneRing,
    input: [Ring; 2],
    /// A loop that hardly loses anything piles up whatever is steady in the input.
    dc: DcBlock,
    loops: Loops,
    stereo: [Stereo; N],
    phase: Glide,
    headroom: Glide,
    rotate: Givens,
    exciter: usize,
    /// The followed pitch, in octaves from C4. Smoothed twice, the last being the one in use, so
    /// that it sets off as gently as it arrives.
    shift: [f32; 2],
    /// Lanes on their way to another pitch: see [`FAST`].
    fast: [bool; N],
    gate: f32,
    gate_fall: f32,
    lanes: usize,
    energy: SimdLanes,
    fresh: bool,
}

impl Reson {
    #[must_use]
    pub fn new(sr: f32) -> Self {
        // One and a half periods of the lowest note, for the pickup half a period behind.
        let longest = (1.5 * sr / MIN_HZ) as usize + 8;
        let mut dc = DcBlock::default();
        dc.set(5.0, sr);
        Self {
            sr,
            lines: LaneRing::new(longest),
            input: [0, 1].map(|_| Ring::new((0.26 * sr) as usize + 8)),
            dc,
            loops: Loops::default(),
            stereo: [[1.0, 0.0]; N],
            phase: Glide::default(),
            headroom: Glide::default(),
            rotate: Givens::new(0.0),
            exciter: 0,
            shift: [0.0; 2],
            fast: [false; N],
            gate: 0.0,
            gate_fall: one_pole(0.03, sr),
            lanes: 1,
            energy: SimdLanes::ZERO,
            fresh: true,
        }
    }

    /// Smoothed output level per cursor.
    pub fn energy(&self) -> SimdLanes {
        self.energy
    }
}

impl Process for Reson {
    fn reset(&mut self) {
        self.lines.written = 0;
        self.input.iter_mut().for_each(Ring::reset);
        self.dc.reset();
        self.loops = Loops::default();
        self.energy = SimdLanes::ZERO;
        self.gate = 0.0;
        self.fresh = true;
    }

    fn control(&mut self, f: &Frame, cx: &Context) {
        let wanted = match f.step(E, k::TRACK) {
            1 => (cx.note - 60.0) / 12.0,
            2 => (cx.f0 / 261.626).log2(),
            _ => 0.0,
        };
        if self.fresh {
            self.shift = [wanted; 2];
        }
        let share = one_pole(FOLLOW, self.sr / SUB_BLOCK as f32);
        self.shift[0] += (wanted - self.shift[0]) * share;
        self.shift[1] += (self.shift[0] - self.shift[1]) * share;
        let shift = self.shift[1];
        let axes = E.axes();
        let mut t = [SimdLanes::ZERO; 9];
        for i in 0..f.lanes {
            let hz = axes[0].map.value(f.x[i]) * shift.exp2();
            let tune = Tuning::new(
                hz.clamp(MIN_HZ, self.sr * 0.125),
                axes[1].map.value(f.y[i]),
                f.knobs[k::DAMP][i],
                f.knobs[k::WARP][i],
                self.sr,
            );
            t[0][i] = tune.delay;
            t[1][i] = tune.half;
            t[2][i] = tune.warp;
            t[3][i] = tune.damp;
            t[4][i] = tune.gain;
            // Long decays build up more; bring them part of the way back.
            t[5][i] = (1.0 - tune.gain * tune.gain).max(1e-4).powf(0.35);
            t[6][i] = f.gain(E, i);
            t[7][i] = 1.0 + f.lane_knob(E, k::PREDELAY, i) * 0.001 * self.sr;
            t[8][i] = tune.lean;
            self.stereo[i] = f.stereo(i);
        }
        let l = &mut self.loops;
        let ramps = [
            &mut l.delay,
            &mut l.half,
            &mut l.warp,
            &mut l.damp,
            &mut l.gain,
            &mut l.drive,
            &mut l.level,
            &mut l.predelay,
            &mut l.lean,
        ];
        for (ramp, target) in ramps.into_iter().zip(&t) {
            // A lane that was not running has nothing to glide from.
            for i in self.lanes..f.lanes {
                ramp.now[i] = target[i];
            }
            ramp.aim(target, self.fresh);
        }
        for i in 0..f.lanes {
            let speed = (t[0][i] - l.delay.now[i]).abs() / SUB_BLOCK as f32;
            self.fast[i] = speed > FAST;
        }
        self.lanes = f.lanes;
        self.phase.aim(f.knob(E, k::PHASE) * 0.01, self.fresh);
        self.headroom.aim(f.headroom(), self.fresh);
        self.rotate = Givens::new(f.knobs[k::ROTATE][0]);
        self.exciter = f.step(E, k::EXCITER);
        if cx.onset {
            self.gate = 1.0;
        }
        self.fresh = false;
    }

    fn process(&mut self, main: &[Stereo], side: &[Stereo], out: &mut [Stereo]) {
        let n = self.lanes;
        let l = &mut self.loops;
        let glow = 32.0 / (0.05 * self.sr);
        let mut peak = SimdLanes::ZERO;
        for (t, out) in out.iter_mut().enumerate() {
            let excite = match self.exciter {
                1 => side[t],
                2 => {
                    self.gate -= self.gate * self.gate_fall;
                    main[t].map(|v| v * self.gate)
                }
                _ => main[t],
            };
            let excite = self.dc.tick(excite);
            for c in 0..2 {
                self.input[c].push(excite[c]);
            }
            for r in [
                &mut l.delay,
                &mut l.half,
                &mut l.warp,
                &mut l.damp,
                &mut l.gain,
                &mut l.drive,
                &mut l.level,
                &mut l.predelay,
                &mut l.lean,
            ] {
                r.tick();
            }
            let phase = self.phase.tick();
            let head = self.headroom.tick();

            // Gather: everything that reads the lines, one lane at a time.
            let (mut near, mut far) = (SimdLanes::ZERO, SimdLanes::ZERO);
            let (mut mid, mut x) = (SimdLanes::ZERO, SimdLanes::ZERO);
            let mut frac = SimdLanes::ZERO;
            for i in 0..n {
                let whole = (l.delay.now[i] - 0.5) as usize;
                frac[i] = l.delay.now[i] - whole as f32;
                near[i] = self.lines.back(i, whole);
                far[i] = self.lines.back(i, whole + 1);
                if self.fast[i] {
                    let at = l.delay.now[i] as usize;
                    let (a, b) = (self.lines.back(i, at), self.lines.back(i, at + 1));
                    far[i] = a + (b - a) * (l.delay.now[i] - at as f32);
                    // Nothing for the all-pass to add.
                    near[i] = l.line[i];
                }
                let half = l.delay.now[i] + l.half.now[i];
                let h = half as usize;
                let a = self.lines.back(i, h);
                mid[i] = a + (self.lines.back(i, h + 1) - a) * (half - h as f32);
                let [gl, gr] = self.stereo[i];
                let pre = l.predelay.now[i];
                x[i] = gl * self.input[0].back_linear(pre) + gr * self.input[1].back_linear(pre);
            }

            // The loops, all lanes at once.
            let mut back = SimdLanes::ZERO;
            for i in 0..N {
                let a = thiran(frac[i], l.lean.now[i]);
                let v = a * (near[i] - l.line[i]) + far[i];
                l.line[i] = v;
                let c = l.warp.now[i];
                let v1 = c * (v - l.ap_y[0][i]) + l.ap_x[0][i];
                l.ap_x[0][i] = v;
                l.ap_y[0][i] = v1;
                let v2 = c * (v1 - l.ap_y[1][i]) + l.ap_x[1][i];
                l.ap_x[1][i] = v1;
                l.ap_y[1][i] = v2;
                l.low[i] = v2 + l.damp.now[i] * (l.low[i] - v2);
                back[i] = l.low[i] * l.gain.now[i];
                // Half a period later, odd harmonics are inverted and even ones are not.
                x[i] *= l.drive.now[i];
                mid[i] = (v - phase * mid[i]) / (1.0 + phase) * l.level.now[i];
            }
            if self.rotate.sin > 1e-4 {
                for pair in back.0[..n / 2 * 2].as_chunks_mut::<2>().0 {
                    *pair = self.rotate.apply(*pair);
                }
            }
            let mut sum = [0.0; 2];
            for i in 0..n {
                back[i] = soft_bound(back[i] + x[i]);
                peak[i] = peak[i].max(mid[i].abs());
                sum[0] += mid[i] * self.stereo[i][0];
                sum[1] += mid[i] * self.stereo[i][1];
            }
            self.lines.push(back);
            *out = sum.map(|v| v * head);
        }
        for i in 0..N {
            self.energy[i] +=
                (peak[i] - self.energy[i]) * if peak[i] > self.energy[i] { 1.0 } else { glow };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::*;
    use super::*;
    use crate::dsp::scene::SlotScene;

    fn string(hz: f32, decay: f32, warp: f32, damp: f32) -> SlotScene {
        let mut s = SlotScene::new(E);
        let [x, y, _] = E.axes();
        s.bank.x[0] = x.map.norm(hz);
        s.bank.y[0] = y.map.norm(decay);
        s.knobs[k::WARP] = warp;
        s.knobs[k::DAMP] = damp;
        s.spread = 0.0;
        s
    }

    fn impulse(n: usize) -> Vec<Stereo> {
        let mut x = vec![[0.0; 2]; n];
        x[0] = [1.0; 2];
        x
    }

    fn ring(s: &SlotScene, sr: f32, seconds: f32) -> Vec<f32> {
        let mut r = Reson::new(sr);
        left(&render(
            &mut r,
            &frame(s),
            &context(sr),
            &impulse((sr * seconds) as usize),
        ))
    }

    #[test]
    fn stays_in_tune_over_the_whole_warp_range_at_44k() {
        stays_in_tune(44_100.0);
    }

    #[test]
    fn stays_in_tune_over_the_whole_warp_range_at_48k() {
        stays_in_tune(48_000.0);
    }

    #[test]
    fn stays_in_tune_over_the_whole_warp_range_at_96k() {
        stays_in_tune(96_000.0);
    }

    fn stays_in_tune(sr: f32) {
        {
            for hz in [55.0, 220.0, 880.0, 2500.0, 4000.0] {
                for warp in [0.0, 0.25, 0.5, 0.75, 1.0] {
                    let out = ring(&string(hz, 8.0, warp, 0.0), sr, 0.6);
                    let from = (sr * 0.1) as usize;
                    let got = peak_near(&out[from..], f64::from(hz), 60.0, f64::from(sr));
                    let cents = 1200.0 * (got / f64::from(hz)).log2();
                    assert!(
                        cents.abs() < 1.0,
                        "{hz} Hz, warp {warp}, {sr}: {cents:.2} cents"
                    );
                }
            }
        }
    }

    /// Damp makes high notes die within milliseconds, too soon to measure a pitch. So check
    /// the loop itself: at the fundamental its phase must be a whole number of turns.
    #[test]
    fn damp_does_not_detune() {
        use realfft::num_complex::Complex64;
        for sr in [44_100.0_f32, 48_000.0, 96_000.0] {
            for hz in [55.0_f32, 220.0, 880.0, 2500.0, 4000.0] {
                for warp in [0.0, 0.5, 1.0] {
                    for damp in [0.0, 0.05, 0.3, 0.7, 1.0] {
                        let t = Tuning::new(hz, 8.0, damp, warp, sr);
                        let w = std::f64::consts::TAU * f64::from(hz) / f64::from(sr);
                        let z = |n: f64| Complex64::from_polar(1.0, -w * n);
                        let allpass = |a: f64| (a + z(1.0)) / (1.0 + a * z(1.0));
                        let whole = (t.delay - 0.5).floor();
                        let a = thiran(t.delay - whole, t.lean);
                        let d = f64::from(t.damp);
                        let turn = z(f64::from(whole))
                            * allpass(f64::from(a))
                            * allpass(f64::from(t.warp)).powi(2)
                            * ((1.0 - d) / (1.0 - d * z(1.0)));
                        // A phase error of `e` moves the pitch by e / 2 pi of a period.
                        let cents = 1200.0 * (turn.arg() / std::f64::consts::TAU).ln_1p()
                            / std::f64::consts::LN_2;
                        assert!(cents.abs() < 0.5, "{hz} {warp} {damp} {sr}: {cents}");
                    }
                }
            }
        }
    }

    /// EXTRACT's pitch jumps from note to note; the strings that follow it must not.
    #[test]
    fn following_a_pitch_does_not_click() {
        const SR: f32 = 48_000.0;
        let mut s = string(261.63, 0.5, 0.0, 0.0);
        s.knobs[k::TRACK] = 1.0;
        let edge = |notes: [f32; 2]| {
            let mut r = Reson::new(SR);
            r.reset();
            let f = frame(&s);
            let mut out = Vec::new();
            for (i, x) in sine(48_000, 220.0, SR, 0.01).chunks(SUB_BLOCK).enumerate() {
                let mut cx = context(SR);
                cx.f0 = notes[i / 100 % 2];
                r.control(&f, &cx);
                let mut y = vec![[0.0; 2]; x.len()];
                r.process(x, x, &mut y);
                out.extend(y.iter().map(|v| v[0]));
            }
            // What four differences leave of a smooth wave is next to nothing.
            let rough = out[4800..]
                .windows(5)
                .map(|w| (w[0] - 4.0 * w[1] + 6.0 * w[2] - 4.0 * w[3] + w[4]).abs())
                .fold(0.0_f32, f32::max);
            rough / rms(&out)
        };
        let moving = edge([110.0, 311.0]);
        assert!(moving < 0.01, "{moving}");
    }

    #[test]
    fn warp_stretches_the_overtones() {
        let second = |warp| {
            let out = ring(&string(220.0, 8.0, warp, 0.0), 48_000.0, 1.0);
            (380..600)
                .step_by(2)
                .map(f64::from)
                .max_by(|a, b| {
                    tone(&out[4800..], *a, 48e3).total_cmp(&tone(&out[4800..], *b, 48e3))
                })
                .expect("a partial")
        };
        assert!((second(0.0) - 440.0).abs() < 3.0);
        assert!(second(0.5) > 450.0 && second(1.0) > second(0.5) + 10.0);
    }

    #[test]
    fn hold_keeps_ringing_and_decay_decays() {
        let sr = 48_000.0;
        let level = |out: &[f32], at: f32| rms(&out[(at * sr) as usize..][..4800]);
        let held = ring(&string(1000.0, 100.0, 0.3, 0.0), sr, 6.0);
        let ratio = level(&held, 5.5) / level(&held, 0.5);
        assert!((0.97..1.03).contains(&ratio), "HOLD drifted by {ratio}");
        let dying = ring(&string(1000.0, 1.0, 0.0, 0.0), sr, 1.5);
        let db = 20.0 * (level(&dying, 1.0) / level(&dying, 0.0)).log10();
        assert!((-66.0..-52.0).contains(&db), "{db} dB after a second");
    }

    #[test]
    fn full_phase_cancels_even_harmonics() {
        let mut s = string(200.0, 4.0, 0.0, 0.0);
        let ratio = |s: &SlotScene| {
            let out = ring(s, 48_000.0, 1.0);
            tone(&out[4800..], 400.0, 48e3) / tone(&out[4800..], 200.0, 48e3)
        };
        assert!(ratio(&s) > 0.5);
        s.knobs[k::PHASE] = 1.0;
        assert!(ratio(&s) < 0.02, "{}", ratio(&s));
    }

    #[test]
    fn a_held_bank_stays_bounded_under_full_drive_and_wild_modulation() {
        let mut s = string(110.0, 100.0, 0.5, 0.0);
        s.bank.active_count = 16;
        s.knobs[k::ROTATE] = 0.35;
        let base = frame(&s);
        let mut rng = crate::dsp::cursor::Rng::new(3);
        let mut r = Reson::new(48_000.0);
        let input = noise(96_000, 1);
        let out = render_with(&mut r, &input, &input, |_| {
            let mut f = base;
            for i in 0..16 {
                f.x[i] = rng.unit();
                f.knobs[k::WARP][i] = rng.unit();
            }
            (f, context(48_000.0))
        });
        assert!(
            out.iter()
                .flatten()
                .all(|v| v.is_finite() && v.abs() < 24.0)
        );
    }

    #[test]
    fn predelay_moves_the_onset() {
        let mut s = string(500.0, 1.0, 0.0, 0.0);
        s.knobs[k::PREDELAY] = E.knobs()[k::PREDELAY].map.norm(100.0);
        let out = ring(&s, 48_000.0, 0.3);
        let first = out.iter().position(|v| v.abs() > 1e-3).expect("sound");
        assert!((4800..5000).contains(&first), "{first}");
    }

    #[test]
    fn a_steady_offset_does_not_pile_up() {
        let s = string(220.0, 20.0, 0.0, 0.0);
        let input = vec![[0.02; 2]; 192_000];
        let out = render(&mut Reson::new(48e3), &frame(&s), &context(48e3), &input);
        let end = &left(&out)[144_000..];
        let mean = end.iter().sum::<f32>() / end.len() as f32;
        assert!(mean.abs() < 0.05, "{mean}");
    }
}
