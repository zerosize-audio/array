//! RESON: sixteen dispersive waveguide combs.
//!
//! Each cursor is a delay loop: a fractional delay line, two all-pass sections (Warp), a
//! one-pole low-pass (Damp), a one-pole high-pass that braces it, and the loop gain. The delay
//! line is shortened by exactly the phase delay of the other parts at the fundamental, so the
//! pitch stays put while Warp and Damp turn.
//!
//! The brace is there for the gain. What Damp takes at the fundamental has to be made up for, or
//! a damped string dies long before its Decay, and the low-pass alone would then pass DC at more
//! than unity. The brace stops DC. It sits as low as it can, because it pulls the fundamental
//! away from the overtones. Strings that pass their sound to each other can ring below their
//! own notes too, so there it sits where both filters together pass the fundamental best of all.
//!
//! A lone cursor has a second string for the other channel: see [`V`].
//!
//! The fraction of the delay is a first-order all-pass (Thiran) and not a Lagrange
//! interpolator: that one loses treble on every pass, which would let HOLD die within a second
//! at the top of the range. The all-pass keeps its last output across a change of the whole
//! part, so gliding does not click.

use std::f32::consts::{FRAC_1_SQRT_2, LN_10, PI, SQRT_2, TAU};
use std::f64::consts::FRAC_PI_2;
use std::ops::Range;

use super::{Context, Frame, Process, Stereo};
use crate::dsp::cursor::{Givens, Lanes, MAX_CURSORS, SUB_BLOCK, SimdLanes, stereo_gains};
use crate::dsp::filter::{DcBlock, Glide, Ramp, one_pole, soft_bound};
use crate::dsp::ring::Ring;
use crate::dsp::spec::{Engine, knob::reson as k};

const N: usize = MAX_CURSORS;
/// The strings: the right channel's of a lone cursor, then the cursors', and room to run them
/// eight at a time.
const V: usize = N + 8;
type Voices = Lanes<V>;
const E: Engine = Engine::Reson;
/// The lowest fundamental the lines are long enough for.
const MIN_HZ: f32 = 2.0;
/// The part of the period Warp may move from the line into the all-passes.
const WARP_SHARE: f32 = 0.55;
/// Where Damp at 0 % would put its cutoff, in Hz. The same at every sample rate that has room.
const BRIGHTEST: f32 = 21_600.0;
/// The slowest brace, per sample, that single precision carries.
const SLACK: f32 = 1e-6;
/// The power at which a string takes half of what strikes it, and how long that is weighed, in
/// seconds. A tone on the string's own note piles up far beyond full scale. Holding back what
/// comes in keeps that clean, and leaves a string that rings out alone.
const FULL: f32 = 0.14;
const WEIGHING: f32 = 0.1;
/// How far below the string's note ROTATE starts to swap the sides of a lone cursor at 100 %.
const SWAP_BELOW: f32 = 16.0;

/// How long a followed pitch takes to a new one, as two time constants in seconds. At once, the
/// delay lines would jump, which clicks.
const FOLLOW: f32 = 0.012;

/// A line whose length changes faster than this, in samples per sample, is read by a straight
/// line between its samples: the all-pass cannot settle there and would tick.
const FAST: f32 = 0.01;

/// The delay lines, written in step, one row per sample.
struct LaneRing {
    rows: Box<[Voices]>,
    index: usize,
    written: usize,
}

impl LaneRing {
    fn new(len: usize) -> Self {
        Self {
            rows: vec![Voices::ZERO; len].into_boxed_slice(),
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
    fn push(&mut self, row: Voices) {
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
    brace: f32,
    gain: f32,
    /// What a pass leaves of the fundamental.
    keep: f32,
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
    /// `coupled` is 0 for a string on its own and 1 for one that others play into.
    fn new(hz: f32, decay: f32, [damp, warp]: [f32; 2], coupled: f32, sr: f32) -> Self {
        let period = f64::from(sr) / f64::from(hz);
        let w = std::f64::consts::TAU / period;

        // Warp: two equal sections whose delay at DC is a share of the period. They pass high
        // partials sooner than the fundamental, which sharpens them like a stiff bar.
        let dc = 1.0 + f64::from(warp) * (period * f64::from(WARP_SHARE) * 0.5 - 1.0).max(0.0);
        // Each coefficient is rounded first and then reckoned with, so that the sum is exact.
        let c = f64::from(((1.0 - dc) / (1.0 + dc)) as f32);
        let warp_delay = 2.0 * allpass_delay(c, w);

        // Damp: the cutoff falls from Nyquist to the fundamental, so it sounds alike over the
        // keyboard. At 0 the filter is exactly out of the way.
        let cutoff = hz * (BRIGHTEST.min(0.45 * sr) / hz).powf(1.0 - damp);
        let d = f64::from((-TAU * cutoff / sr).exp() * (damp * 10.0).min(1.0));
        let (sin, cos) = w.sin_cos();
        let damp_delay = (d * sin).atan2(1.0 - d * cos) / w;
        let damp_power = 1.0 - 2.0 * d * cos + d * d;
        let damp_gain = (1.0 - d) / damp_power.sqrt();
        let damp_group = d * (cos - d) / damp_power;

        // Brace. On its own it only has to outdo, near DC, what the gain makes up for. Coupled,
        // its pole is where the slope of both filters together is level at the fundamental.
        let lost = 1.0 / damp_gain - 1.0;
        let slope = 2.0 * d * (1.0 - cos) / damp_power;
        let m = 2.0 * (1.0 - cos) * slope / (1.0 - slope);
        let level = (m + 0.25 * m * m).sqrt() - 0.5 * m;
        let low = (lost * w).max(f64::from(SLACK));
        let speed = low + (level.max(low) - low) * f64::from(coupled);
        let (mut brace, mut brace_delay, mut brace_gain, mut brace_group) = (0.0, 0.0, 1.0, 0.0);
        // Where next to nothing is lost, it would take more from the fundamental than it gives.
        if low * low < 4.0 * lost * w * w {
            let speed = f64::from(speed as f32);
            let pole = 1.0 - speed;
            let power = 1.0 - 2.0 * pole * cos + pole * pole;
            brace = speed;
            brace_delay = 0.5 + ((pole * sin).atan2(1.0 - pole * cos) - FRAC_PI_2) / w;
            brace_gain = pole * (2.0 * (1.0 - cos) / power).sqrt();
            brace_group = 0.5 + pole * (cos - pole) / power;
        }

        let line = (period - warp_delay - damp_delay - brace_delay).max(1.5);
        // A loop that falls with frequency is as loud as its pitch is exact, and HOLD adds up
        // the smallest error. So make up for what `thiran` leaves.
        let lean = (w * w / 6.0) as f32;
        let fraction = line - (line - 0.5).floor();
        let line = line + fraction - allpass_delay(thiran(fraction as f32, lean).into(), w);

        // -60 dB after `decay`. The filters hold the envelope back for longer than the wave.
        let pass = period - damp_delay - brace_delay + damp_group + brace_group;
        let keep = (-3.0 * f64::from(LN_10) * pass / (f64::from(decay) * f64::from(sr))).exp();
        let gain = keep / (damp_gain * brace_gain);
        Self {
            delay: line as f32,
            lean,
            half: (period * 0.5) as f32,
            warp: c as f32,
            damp: d as f32,
            brace: brace as f32,
            // Without a brace, more than unity would let DC grow.
            gain: if brace > 0.0 {
                (gain as f32).next_down()
            } else {
                gain.min(1.0) as f32
            },
            keep: keep as f32,
        }
    }
}

/// The coefficient of the all-pass through which ROTATE sends the difference of a lone cursor's
/// two strings. Above its corner the difference changes sign, which is the sides swapping; the
/// corner comes down from the top as `amount` rises. An all-pass loses nothing on the way, and
/// what the sides have in common is not touched.
fn swap(amount: f32, hz: f32, sr: f32) -> f32 {
    let top = BRIGHTEST.min(0.45 * sr);
    let t = (PI * top * (hz / SWAP_BELOW / top).powf(amount) / sr).tan();
    (t - 1.0) / (t + 1.0)
}

#[derive(Default)]
struct Loops {
    delay: Ramp<V>,
    lean: Ramp<V>,
    half: Ramp<V>,
    warp: Ramp<V>,
    damp: Ramp<V>,
    brace: Ramp<V>,
    gain: Ramp<V>,
    drive: Ramp<V>,
    level: Ramp<V>,
    predelay: Ramp<V>,
    /// How each string takes from the channels, and gives to them.
    pickup: [Ramp<V>; 2],
    pan: [Ramp<V>; 2],
    /// How far each pair of neighbours is turned into one another.
    cos: Ramp<PAIRS>,
    sin: Ramp<PAIRS>,
    swap: Glide,
    swapped: Glide,
    swap_keep: Glide,
    // Filter memories.
    line: Voices,
    ap_x: [Voices; 2],
    ap_y: [Voices; 2],
    low: Voices,
    base: Voices,
    power: Voices,
    swap_x: f32,
    swap_y: f32,
}

const PAIRS: usize = N / 2;

impl Loops {
    /// Strings that rested were not run down. Empty what is left in them.
    fn wake(&mut self, strings: Range<usize>) {
        for memory in [
            &mut self.line,
            &mut self.low,
            &mut self.base,
            &mut self.power,
        ]
        .into_iter()
        .chain(&mut self.ap_x)
        .chain(&mut self.ap_y)
        {
            for v in strings.clone() {
                memory[v] = 0.0;
            }
        }
    }

    #[inline(always)]
    fn tick(&mut self, placing: bool) {
        for r in [
            &mut self.delay,
            &mut self.half,
            &mut self.warp,
            &mut self.damp,
            &mut self.gain,
            &mut self.drive,
            &mut self.level,
            &mut self.predelay,
            &mut self.lean,
            &mut self.brace,
        ] {
            r.tick();
        }
        if placing {
            self.pickup
                .iter_mut()
                .chain(&mut self.pan)
                .for_each(Ramp::tick);
        }
    }

    /// Pass what comes round from string to string, and between the sides of a lone cursor.
    #[inline(always)]
    fn turn(&mut self, back: &mut Voices, turning: bool) {
        if turning {
            self.cos.tick();
            self.sin.tick();
            for p in 0..PAIRS {
                let turn = Givens {
                    cos: self.cos.now[p],
                    sin: self.sin.now[p],
                };
                [back[2 * p + 1], back[2 * p + 2]] = turn.apply([back[2 * p + 1], back[2 * p + 2]]);
            }
        }
        let both = 0.5 * (back[1] + back[0]);
        let apart = 0.5 * (back[1] - back[0]);
        self.swap_y = self.swap.tick() * (apart - self.swap_y) + self.swap_x;
        self.swap_x = apart;
        let apart = apart + self.swapped.tick() * (self.swap_y * self.swap_keep.tick() - apart);
        (back[1], back[0]) = (both + apart, both - apart);
    }
}

pub struct Reson {
    sr: f32,
    lines: LaneRing,
    input: [Ring; 2],
    /// A loop that hardly loses anything piles up whatever is steady in the input.
    dc: DcBlock,
    loops: Loops,
    /// A string is on its way to another place between the channels.
    placing: bool,
    phase: Glide,
    headroom: Glide,
    turning: bool,
    exciter: usize,
    /// The followed pitch, in octaves from C4. Smoothed twice, the last being the one in use, so
    /// that it sets off as gently as it arrives.
    shift: [f32; 2],
    /// How far Damp moves each string's cutoff in one pass, at most 1. Falls slowly.
    stir: Voices,
    /// Lanes on their way to another pitch: see [`FAST`].
    fast: [bool; V],
    gate: f32,
    gate_fall: f32,
    weigh: f32,
    voices: usize,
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
            placing: false,
            phase: Glide::default(),
            headroom: Glide::default(),
            turning: false,
            exciter: 0,
            shift: [0.0; 2],
            stir: Voices::ZERO,
            fast: [false; V],
            gate: 0.0,
            gate_fall: one_pole(0.03, sr),
            weigh: one_pole(WEIGHING, sr),
            voices: 2,
            energy: SimdLanes::ZERO,
            fresh: true,
        }
    }

    /// Smoothed output level per cursor.
    pub fn energy(&self) -> SimdLanes {
        self.energy
    }

    /// Keep strings in HOLD from growing while their tuning moves to `t`.
    fn steady(&mut self, t: &mut [Voices; 10], voices: usize) {
        let l = &self.loops;
        let settle = one_pole(0.3, self.sr / SUB_BLOCK as f32);
        let running = if self.fresh {
            0
        } else {
            self.voices.min(voices)
        };
        self.fast = [false; V];
        for v in 0..running {
            let change = (t[3][v] - l.damp.now[v]).abs() / (1.0 - t[3][v]);
            let passes = SUB_BLOCK as f32 / (2.0 * t[1][v]);
            self.stir[v] = (change / passes)
                .min(1.0)
                .max(self.stir[v] * (1.0 - settle));
            // Between two updates filter and gain move in straight lines, which together is a
            // little too loud.
            t[4][v] *= 1.0 - (0.25 * change * change).min(0.1);
            let speed = (t[0][v] - l.delay.now[v]).abs() / SUB_BLOCK as f32;
            self.fast[v] = speed > FAST;
        }
    }

    /// Where the strings are between the channels.
    fn place(&mut self, pickup: &[Stereo; V], pan: &[Stereo; V], voices: usize) {
        let l = &mut self.loops;
        self.placing = false;
        for (ramps, target) in [(&mut l.pickup, pickup), (&mut l.pan, pan)] {
            for (c, ramp) in ramps.iter_mut().enumerate() {
                let target = Lanes::from_fn(|v| target[v][c]);
                for v in self.voices..voices {
                    ramp.now[v] = target[v];
                }
                self.placing |= ramp.now != target;
                // Without a way to go it lands exactly, and can rest.
                let near = (0..V).all(|v| (ramp.now[v] - target[v]).abs() < 1e-5);
                ramp.aim(&target, self.fresh || near);
            }
        }
    }

    /// What ROTATE passes between neighbours, or between the sides of a lone cursor whose string
    /// is at `hz` with a loop gain of `gain`.
    fn turn(&mut self, f: &Frame, rotate: f32, alone: f32, [hz, gain]: [f32; 2]) {
        let l = &mut self.loops;
        // Neighbours turn into one another only as far as both are there.
        let (mut cos, mut sin) = (Lanes::splat(1.0), Lanes::ZERO);
        for pair in 0..f.lanes.min(N) / 2 {
            let turn = Givens::new(rotate * f.weight[2 * pair + 1]);
            (cos[pair], sin[pair]) = (turn.cos, turn.sin);
        }
        self.turning = (0..PAIRS).any(|p| sin[p].max(l.sin.now[p]) > 1e-4);
        l.cos.aim(&cos, self.fresh);
        l.sin.aim(&sin, self.fresh);
        l.swap.aim(swap(rotate * alone, hz, self.sr), self.fresh);
        // The sides can ring below the note, where nothing may pass at more than unity.
        l.swap_keep.aim(gain.max(1.0).recip(), self.fresh);
        l.swapped.aim((rotate * alone * 20.0).min(1.0), self.fresh);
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
        self.stir = Voices::ZERO;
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
        let lanes = f.lanes.min(N);
        let voices = lanes + 1;
        let mut t = [Voices::ZERO; 10];
        let rotate = f.knobs[k::ROTATE][0].clamp(0.0, 1.0);
        let coupled = (rotate * f.weight[1] * 20.0).min(1.0);
        let mut first = MIN_HZ;
        let mut pickup = [[0.0; 2]; V];
        for i in 0..lanes {
            let v = i + 1;
            let hz = axes[0].map.value(f.x[i]) * shift.exp2();
            let hz = hz.clamp(MIN_HZ, self.sr * 0.125);
            if i == 0 {
                first = hz;
            }
            let tune = Tuning::new(
                hz,
                axes[1].map.value(f.y[i]),
                [f.knobs[k::DAMP][i], f.knobs[k::WARP][i]],
                // The low brace cannot follow a Damp that swings from pass to pass.
                coupled.max(self.stir[v]),
                self.sr,
            );
            t[0][v] = tune.delay;
            t[1][v] = tune.half;
            t[2][v] = tune.warp;
            t[3][v] = tune.damp;
            t[4][v] = tune.gain;
            // Long decays build up more; bring them part of the way back.
            t[5][v] = (1.0 - tune.keep * tune.keep).max(1e-4).powf(0.35);
            t[6][v] = f.gain(E, i);
            t[7][v] = 1.0 + f.lane_knob(E, k::PREDELAY, i) * 0.001 * self.sr;
            t[8][v] = tune.lean;
            t[9][v] = tune.brace;
            pickup[v] = stereo_gains(i, f.spread[i]);
        }
        // A cursor on its own has a string for each channel, so that the sound stays as wide as
        // it was. As a second cursor fades in, the first one goes over to what SPREAD gives it,
        // and its other string falls silent.
        let alone = 1.0 - f.weight[1];
        for t in &mut t {
            t[0] = t[1];
        }
        let over = |paired: Stereo, lone: f32| {
            [
                paired[0] + (lone - paired[0]) * alone,
                paired[1] * (1.0 - alone),
            ]
        };
        let (paired, mut pan) = (pickup[1], pickup);
        (pickup[0], pickup[1]) = ([0.0, SQRT_2], over(paired, SQRT_2));
        (pan[0], pan[1]) = ([0.0, FRAC_1_SQRT_2 * alone], over(paired, FRAC_1_SQRT_2));

        self.steady(&mut t, voices);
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
            &mut l.brace,
        ];
        for (ramp, target) in ramps.into_iter().zip(&t) {
            // A string that was not running has nothing to glide from.
            for v in self.voices..voices {
                ramp.now[v] = target[v];
            }
            ramp.aim(target, self.fresh);
        }
        l.wake(self.voices..voices);
        self.place(&pickup, &pan, voices);
        self.turn(f, rotate, alone, [first, t[4][1]]);
        self.voices = voices;
        self.phase.aim(f.knob(E, k::PHASE) * 0.01, self.fresh);
        self.headroom.aim(f.headroom(), self.fresh);
        self.exciter = f.step(E, k::EXCITER);
        if cx.onset {
            self.gate = 1.0;
        }
        self.fresh = false;
    }

    fn process(&mut self, main: &[Stereo], side: &[Stereo], out: &mut [Stereo]) {
        let n = self.voices.min(V);
        // As many as fill the vector units.
        let wide = n.next_multiple_of(8).min(V);
        let l = &mut self.loops;
        let glow = 32.0 / (0.05 * self.sr);
        let mut peak = Voices::ZERO;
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
            l.tick(self.placing);
            let phase = self.phase.tick();
            let head = self.headroom.tick();

            // Gather: everything that reads the lines, one lane at a time.
            let (mut near, mut far) = (Voices::ZERO, Voices::ZERO);
            let (mut mid, mut x) = (Voices::ZERO, Voices::ZERO);
            let mut frac = Voices::ZERO;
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
                let [gl, gr] = [l.pickup[0].now[i], l.pickup[1].now[i]];
                let pre = l.predelay.now[i];
                x[i] = gl * self.input[0].back_linear(pre) + gr * self.input[1].back_linear(pre);
            }

            // The loops, all lanes at once.
            let mut back = Voices::ZERO;
            for i in 0..wide {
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
                let brace = l.brace.now[i];
                let base = l.base[i] + brace * (l.low[i] - l.base[i]);
                l.base[i] = if brace > 0.5 * SLACK { base } else { 0.0 };
                back[i] = (l.low[i] - l.base[i]) * l.gain.now[i];
                l.power[i] += (v * v - l.power[i]) * self.weigh;
                let full = l.power[i] * (1.0 / FULL);
                x[i] *= l.drive.now[i] / (1.0 + full * full);
                // Half a period later, odd harmonics are inverted and even ones are not.
                mid[i] = (v - phase * mid[i]) / (1.0 + phase) * l.level.now[i];
            }
            l.turn(&mut back, self.turning);
            let mut sum = [0.0; 2];
            for i in 0..n {
                back[i] = soft_bound(back[i] + x[i]);
                peak[i] = peak[i].max(mid[i].abs());
                sum[0] += mid[i] * l.pan[0].now[i];
                sum[1] += mid[i] * l.pan[1].now[i];
            }
            self.lines.push(back);
            *out = sum.map(|v| v * head);
        }
        // A lone cursor glows with both its strings.
        peak[1] = peak[1].max(peak[0] * l.pan[1].now[0] * SQRT_2);
        for (energy, &peak) in self.energy.0.iter_mut().zip(&peak.0[1..=N]) {
            *energy += (peak - *energy) * if peak > *energy { 1.0 } else { glow };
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
                    for (damp, coupled) in [
                        (0.0, 0.0),
                        (0.05, 0.0),
                        (0.3, 0.0),
                        (0.7, 0.0),
                        (1.0, 0.0),
                        (0.3, 1.0),
                        (1.0, 1.0),
                    ] {
                        let t = Tuning::new(hz, 8.0, [damp, warp], coupled, sr);
                        let w = std::f64::consts::TAU * f64::from(hz) / f64::from(sr);
                        let z = |n: f64| Complex64::from_polar(1.0, -w * n);
                        let allpass = |a: f64| (a + z(1.0)) / (1.0 + a * z(1.0));
                        let whole = (t.delay - 0.5).floor();
                        let a = thiran(t.delay - whole, t.lean);
                        let d = f64::from(t.damp);
                        let mut turn = z(f64::from(whole))
                            * allpass(f64::from(a))
                            * allpass(f64::from(t.warp)).powi(2)
                            * ((1.0 - d) / (1.0 - d * z(1.0)));
                        let r = 1.0 - f64::from(t.brace);
                        if r < 1.0 {
                            turn *= (1.0 - z(1.0)) / (1.0 - r * z(1.0));
                        }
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

    /// How far the note of a struck string falls from `from` to `to` seconds, in dB.
    fn fallen(s: &SlotScene, hz: f32, sr: f32, from: f32, to: f32) -> f64 {
        let out = ring(s, sr, to + 0.11);
        let level = |at: f32| {
            let part = &out[(at * sr) as usize..][..(0.1 * sr) as usize];
            tone(part, f64::from(hz), f64::from(sr))
        };
        20.0 * (level(to) / level(from)).log10()
    }

    #[test]
    fn damp_leaves_the_decay_of_the_note_alone() {
        for hz in [55.0, 440.0, 2000.0, 4000.0] {
            for damp in [0.2, 0.5, 1.0] {
                let s = string(hz, 1.0, 0.0, damp);
                let after = fallen(&s, hz, 48e3, 0.05, 0.55);
                assert!((after + 30.0).abs() < 1.0, "{hz} Hz, {damp}: {after} dB");
                let s = string(hz, 100.0, 0.0, damp);
                let held = fallen(&s, hz, 48e3, 0.05, 4.0);
                assert!(held.abs() < 0.2, "{hz} Hz, {damp}: {held} dB in HOLD");
            }
        }
    }

    #[test]
    fn damp_leaves_the_overtones_in_tune() {
        for (hz, damp) in [(110.0, 0.3), (191.0, 0.5), (440.0, 0.3)] {
            let out = ring(&string(hz, 4.0, 0.0, damp), 48e3, 0.6);
            for n in [2.0, 3.0] {
                let at = f64::from(hz) * n;
                let got = peak_near(&out[2400..], at, 60.0, 48e3);
                let cents = 1200.0 * (got / at).log2();
                assert!(cents.abs() < 4.0, "{hz} Hz x {n}, {damp}: {cents} cents");
            }
        }
    }

    #[test]
    fn damp_is_not_a_volume_knob() {
        let input = noise(96_000, 5);
        let level = |damp| {
            let s = string(191.0, 1.0, 0.0, damp);
            let f = frame(&s);
            let out = render(&mut Reson::new(48e3), &f, &context(48e3), &input);
            20.0 * rms(&left(&out)[24_000..]).log10()
        };
        let open = level(0.4);
        for damp in [0.6, 0.8, 1.0] {
            let change = level(damp) - open;
            assert!(change.abs() < 5.0, "{damp}: {change} dB");
        }
    }

    /// The gain of a string for a sine at `hz`, and how much of what comes out is overtones.
    fn sung(s: &SlotScene, sr: f32, hz: f32, amp: f32) -> (f64, f64) {
        let input = sine((3.0 * sr) as usize, hz, sr, amp);
        let out = left(&render(
            &mut Reson::new(sr),
            &frame(s),
            &context(sr),
            &input,
        ));
        let end = &out[(2.0 * sr) as usize..];
        let partial = |n: u32| tone(end, f64::from(hz) * f64::from(n), f64::from(sr));
        let over = (2..8).map(|n| partial(n).powi(2)).sum::<f64>().sqrt();
        (partial(1) / f64::from(amp), over / partial(1))
    }

    #[test]
    fn a_tone_on_the_strings_own_note_stays_clean() {
        for hz in [110.0, 191.0, 440.0, 1000.0] {
            for decay in [0.5, 1.7, 20.0] {
                let s = string(hz, decay, 0.0, 0.2);
                // -19 dB, a usual level.
                let (_, over) = sung(&s, 48e3, hz, 0.159);
                assert!(over < 0.05, "{hz} Hz, {decay} s: {over}");
            }
        }
        // Beside the note nothing is held back.
        let s = string(191.0, 1.7, 0.0, 0.2);
        let (soft, loud) = (
            sung(&s, 48e3, 300.0, 0.001).0,
            sung(&s, 48e3, 300.0, 0.159).0,
        );
        assert!((loud / soft - 1.0).abs() < 0.02, "{soft} {loud}");
    }

    #[test]
    fn a_string_that_was_held_back_rings_out_evenly() {
        let s = string(220.0, 2.0, 0.0, 0.2);
        let mut input = sine(144_000, 220.0, 48e3, 0.5);
        input[48_000..].fill([0.0; 2]);
        let out = left(&render(
            &mut Reson::new(48e3),
            &frame(&s),
            &context(48e3),
            &input,
        ));
        let level = |i: usize| 20.0 * rms(&out[52_800 + i * 4800..][..4800]).log10();
        for i in 0..15 {
            let step = level(i + 1) - level(i);
            assert!((step + 3.0).abs() < 0.4, "{i}: {step} dB in a tenth");
        }
    }

    #[test]
    fn damp_sounds_alike_at_every_sample_rate() {
        for (hz, partial, damp) in [(191.0, 16.0, 0.2), (191.0, 4.0, 0.5), (1000.0, 2.0, 0.5)] {
            let s = string(hz, 0.5, 0.0, damp);
            let gain = |sr| 20.0 * sung(&s, sr, hz * partial, 0.01).0.log10();
            let usual = gain(48e3);
            for sr in [44_100.0, 96_000.0, 192_000.0] {
                let off = gain(sr) - usual;
                assert!(
                    off.abs() < 1.5,
                    "{hz} Hz x {partial}, {damp}, {sr}: {off} dB"
                );
            }
        }
    }

    /// Two tones, one in each channel.
    fn wide(n: usize, amp: f32) -> Vec<Stereo> {
        let (a, b) = (sine(n, 300.0, 48e3, amp), sine(n, 500.0, 48e3, amp));
        a.iter().zip(b).map(|(a, b)| [a[0], b[0]]).collect()
    }

    #[test]
    fn a_lone_string_keeps_the_width() {
        let mut s = string(191.0, 0.5, 0.0, 0.2);
        for spread in [0.0, 0.5, 1.0] {
            s.spread = spread;
            let f = frame(&s);
            let out = render(
                &mut Reson::new(48e3),
                &f,
                &context(48e3),
                &wide(48_000, 0.1),
            );
            let hears = |c: usize, hz: f64| {
                let side: Vec<f32> = out[24_000..].iter().map(|v| v[c]).collect();
                tone(&side, hz, 48e3)
            };
            assert!(hears(0, 300.0) > 100.0 * hears(0, 500.0));
            assert!(hears(1, 500.0) > 100.0 * hears(1, 300.0));
        }
    }

    #[test]
    fn rotate_swaps_the_sides_of_a_lone_string_and_leaves_the_middle() {
        let mut s = string(200.0, 1.0, 0.0, 0.2);
        let run = |rotate: f32, s: &mut SlotScene, input: &[Stereo]| {
            s.knobs[k::ROTATE] = rotate;
            render(&mut Reson::new(48e3), &frame(s), &context(48e3), input)
        };
        let middle = noise(24_000, 4)
            .iter()
            .map(|v| [v[0] * 0.2; 2])
            .collect::<Vec<_>>();
        let still = run(0.0, &mut s, &middle);
        for rotate in [0.3, 0.5, 1.0] {
            let out = run(rotate, &mut s, &middle);
            let same = |(a, b): (&Stereo, &Stereo)| {
                (a[0] - b[0]).abs() < 1e-3 && (a[1] - b[1]).abs() < 1e-3
            };
            assert!(out.iter().zip(&still).all(same), "{rotate}");
        }
        // One hit on the left goes back and forth, a period each.
        let mut hit = vec![[0.0; 2]; 4800];
        hit[0] = [1.0, 0.0];
        let out = run(1.0, &mut s, &hit);
        let power = |c: usize, pass: usize| {
            out[pass * 240 + 120..][..240]
                .iter()
                .map(|v| v[c] * v[c])
                .sum::<f32>()
        };
        assert!(power(0, 0) > 20.0 * power(1, 0));
        assert!(
            power(1, 1) > 5.0 * power(0, 1),
            "{} {}",
            power(0, 1),
            power(1, 1)
        );
        assert!(
            power(0, 2) > 2.0 * power(1, 2),
            "{} {}",
            power(0, 2),
            power(1, 2)
        );
        // Nothing is lost on the way.
        let sum = |out: &[Stereo]| out.iter().flatten().map(|v| v * v).sum::<f32>();
        let kept = sum(&out) / sum(&run(0.0, &mut s, &hit));
        assert!((0.9..1.1).contains(&kept), "{kept}");
    }

    #[test]
    fn a_second_string_comes_and_goes_without_a_jump() {
        let mut s = string(200.0, 1.0, 0.0, 0.2);
        s.bank.active_count = 2;
        (s.bank.x[1], s.bank.y[1]) = (s.bank.x[0] + 0.1, s.bank.y[0]);
        s.knobs[k::ROTATE] = 0.4;
        let base = frame(&s);
        let input = sine(96_000, 200.0, 48e3, 0.05);
        let out = render_with(&mut Reson::new(48e3), &input, &input, |block| {
            let mut f = base;
            // 20 ms each way.
            f.weight[1] = match block {
                0..1000 => 0.0,
                1000..2000 => ((block - 1000) as f32 / 30.0).min(1.0),
                _ => (1.0 - (block - 2000) as f32 / 30.0).max(0.0),
            };
            f.lanes = if f.weight[1] > 0.0 { 2 } else { 1 };
            (f, context(48e3))
        });
        for c in 0..2 {
            let rough = out[24_000..]
                .windows(5)
                .map(|w| {
                    w.iter()
                        .zip([1.0, -4.0, 6.0, -4.0, 1.0])
                        .map(|(v, k)| v[c] * k)
                        .sum()
                })
                .fold(0.0_f32, |m, v: f32| m.max(v.abs()));
            assert!(rough < 0.03 * rms(&left(&out)), "{rough}");
        }
    }

    /// Nothing may pass the loop of a coupled string louder than its fundamental does, at any
    /// frequency: then none can grow, whatever its neighbours do to the phase.
    #[test]
    fn the_fundamental_is_the_peak_of_the_loop() {
        for sr in [44_100.0_f32, 48_000.0, 96_000.0, 192_000.0] {
            for hz in [2.0_f32, 20.0, 191.0, 1000.0, 4000.0] {
                for damp in [0.0, 0.03, 0.2, 0.5, 0.8, 1.0] {
                    let t = Tuning::new(hz, f32::INFINITY, [damp, 0.0], 1.0, sr);
                    let (d, r) = (f64::from(t.damp), 1.0 - f64::from(t.brace));
                    let gain = |w: f64| {
                        let pole = |p: f64| (1.0 - 2.0 * p * w.cos() + p * p).sqrt();
                        let brace = if r < 1.0 {
                            r * 2.0 * (0.5 * w).sin() / pole(r)
                        } else {
                            1.0
                        };
                        f64::from(t.gain) * (1.0 - d) / pole(d) * brace
                    };
                    let w = std::f64::consts::TAU * f64::from(hz / sr);
                    assert!(
                        (gain(w) - 1.0).abs() < 1e-4,
                        "{hz} {damp} {sr}: {}",
                        gain(w)
                    );
                    for i in 0..2000 {
                        let at =
                            w * 0.01 * (std::f64::consts::PI / w * 100.0).powf(f64::from(i) / 2e3);
                        assert!(
                            gain(at) < 1.0 + 2e-6,
                            "{hz} {damp} {sr} at {at}: {}",
                            gain(at)
                        );
                    }
                }
            }
        }
    }

    /// HOLD with everything else in motion: no growth, no offset.
    fn held(sr: f32, n: usize, seconds: f32, moving: bool, hz: f32, set: [f32; 3]) {
        let mut s = string(hz, 100.0, set[1], set[0]);
        s.bank.active_count = n;
        for i in 0..n {
            s.bank.x[i] = (s.bank.x[0] + i as f32 * 0.013).min(1.0);
            s.bank.y[i] = 1.0;
        }
        s.knobs[k::ROTATE] = set[2];
        let base = frame(&s);
        let total = (seconds * sr) as usize;
        let mut input = noise(total, 7);
        // Hits for a while, then the strings are on their own.
        for (i, x) in input.iter_mut().enumerate() {
            let hit = (-((i % (sr as usize / 4)) as f32) / (0.02 * sr)).exp();
            *x = x.map(|v| if i < total / 4 { v * hit } else { 0.0 });
        }
        let out = render_with(&mut Reson::new(sr), &input, &input, |block| {
            let mut f = base;
            if moving {
                let t = (block * SUB_BLOCK) as f32 / sr;
                for i in 0..n {
                    let wave = |rate: f32| 0.5 + 0.5 * (TAU * rate * t + i as f32).sin();
                    f.x[i] = (f.x[i] + 0.1 * wave(3.1) - 0.05).clamp(0.0, 1.0);
                    f.knobs[k::DAMP][i] = wave(5.3);
                }
            }
            (f, context(sr))
        });
        let case = format!("{n} at {hz} Hz, {set:?}, moving {moving}, {sr}");
        let peak = |x: &[Stereo]| x.iter().flatten().fold(0.0_f32, |m, v| m.max(v.abs()));
        assert!(out.iter().flatten().all(|v| v.is_finite()), "{case}");
        let power = |x: &[Stereo]| rms(x.as_flattened());
        let (early, late) = (
            power(&out[total / 4..total / 2]),
            power(&out[total / 4 * 3..]),
        );
        assert!(
            peak(&out) < 1.5 * (n as f32).sqrt().max(1.5),
            "{case}: {}",
            peak(&out)
        );
        assert!(late < 1.2 * early + 1e-4, "{case}: {early} grows to {late}");
        if hz >= 20.0 {
            let end = &out[total - (sr as usize / 2).min(total / 4)..];
            let mean = end.iter().map(|v| v[0]).sum::<f32>() / end.len() as f32;
            assert!(mean.abs() < 0.02, "{case}: an offset of {mean}");
        }
    }

    #[test]
    fn hold_neither_grows_nor_drifts_while_everything_moves() {
        for n in [1, 2, 16] {
            for (hz, set) in [
                (55.0, [0.2, 0.0, 0.5]),
                (440.0, [0.0, 0.5, 1.0]),
                (3000.0, [0.7, 1.0, 0.3]),
            ] {
                held(48e3, n, 8.0, false, hz, set);
                held(48e3, n, 8.0, true, hz, set);
            }
        }
    }
}
