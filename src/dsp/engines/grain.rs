//! GRAIN: eight pitch-shifting delay heads, each two overlapping grains.
//!
//! When a grain starts, Detect looks for the splice point that lines it up with the grain
//! already sounding (normalised cross-correlation), so a sustained tone shifts without beating.
//! Without it, short windows stamp their own rate on the sound.

use super::{Context, Frame, Process, Stereo};
use crate::dsp::cursor::{Givens, Lanes};
use crate::dsp::filter::{Cutoff, Glide, Ramp, Steep, sin_turns, soft_clip};
use crate::dsp::ring::{Ring, hermite, mix_at_cubic};
use crate::dsp::spec::{Engine, knob::grain as k};

const N: usize = 8;
const E: Engine = Engine::Grain;
/// The longest delay.
const REACH: f32 = 10.0;
/// The longest stretch of audio one grain may cover.
const SPAN: f32 = 2.0;
/// What a frozen head keeps to itself.
const FROZEN: f32 = SPAN + 0.1;
/// Frames copied into a frozen head per sub-block, so freezing never causes a spike.
const COPY: usize = 4096;
/// Samples compared per splice candidate.
const MATCH: usize = 64;
/// Grains faster than this are read in smaller steps and filtered, so that what they push past
/// the top does not fold back.
const DENSE: f64 = 1.1;
/// The fastest: four octaves up at a RATE of 200 %.
const MOST: usize = 32;

#[derive(Clone, Copy, Debug, Default)]
struct Grain {
    pos: f64,
    /// 0..1 through the window; 1 is over.
    phase: f32,
    step: f32,
    rate: f64,
    /// Reads per sample.
    reads: usize,
    limit: Steep,
    /// Reads the frozen loop. A grain ends on what it began on, whatever happens to FREEZE: the
    /// loop has nothing after its end, and what it was copied from is overwritten in time.
    is_held: bool,
}

/// One head's private copy of the audio it froze.
struct Frozen {
    data: Box<[Stereo]>,
    /// Absolute position of `data[0]` on the live ring.
    from: i64,
    copied: usize,
    on: bool,
}

impl Frozen {
    fn new(len: usize) -> Self {
        Self {
            data: vec![[0.0; 2]; len].into_boxed_slice(),
            from: 0,
            copied: 0,
            on: false,
        }
    }
}

pub struct GrainHeads {
    sr: f32,
    live: [Ring; 2],
    frozen: [Frozen; N],
    grains: [[Grain; 2]; N],
    turn: [usize; N],
    /// By the number of reads per sample.
    cutoffs: [Cutoff; MOST + 1],
    delay: Lanes<N>,
    rate: Lanes<N>,
    stalled: [bool; N],
    window: Lanes<N>,
    detect: f32,
    level: Ramp<N>,
    stereo: [Stereo; N],
    feedback: Glide,
    headroom: Glide,
    rotate: Givens,
    back: Stereo,
    lanes: usize,
    fresh: bool,
}

impl GrainHeads {
    #[must_use]
    pub fn new(sr: f32) -> Self {
        // A grain starts up to one span behind the delay and searches a little further.
        let len = ((REACH + 2.0 * SPAN + 0.1) * sr) as usize;
        Self {
            sr,
            live: [0, 1].map(|_| Ring::new(len)),
            frozen: std::array::from_fn(|_| Frozen::new((FROZEN * sr) as usize)),
            grains: [[Grain::default(); 2]; N],
            turn: [0; N],
            cutoffs: std::array::from_fn(|reads| Cutoff::new(0.42 / reads.max(1) as f32)),
            delay: Lanes::ZERO,
            rate: Lanes::ZERO,
            stalled: [false; N],
            window: Lanes::splat(1.0),
            detect: 0.0,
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

    /// The mono pickup of head `i` at `pos`: a live ring position, or an offset into the frozen
    /// loop if it `is_held`.
    #[inline(always)]
    fn read(&self, i: usize, is_held: bool, pos: f64) -> f32 {
        let [l, r] = self.stereo[i];
        let frozen = &self.frozen[i];
        if !is_held {
            return mix_at_cubic(&self.live, [l, r], pos);
        }
        let base = pos.floor();
        let len = frozen.data.len() as i64;
        let p: [f32; 4] = std::array::from_fn(|j| {
            let at = (base as i64 + j as i64 - 1).rem_euclid(len);
            let [a, b] = if (at as usize) < frozen.copied {
                frozen.data[at as usize]
            } else {
                [0, 1].map(|c| self.live[c].at(frozen.from + at))
            };
            l * a + r * b
        });
        hermite(p, (pos - base) as f32)
    }

    fn freeze(&mut self, i: usize, on: bool) {
        let f = &mut self.frozen[i];
        if on == f.on {
            return;
        }
        if on {
            // A grain of the last freeze is still reading the loop: let it finish.
            if self.grains[i].iter().any(|g| g.is_held && g.phase < 1.0) {
                return;
            }
            let len = f.data.len() as i64;
            let behind = i64::from(self.delay[i] as i32).max(len);
            f.from = self.live[0].head() - behind;
            f.copied = 0;
        }
        f.on = on;
    }

    /// Start the next grain of head `i`.
    fn launch(&mut self, i: usize) {
        let window = f64::from(self.window[i]);
        let rate = if self.stalled[i] {
            0.0
        } else {
            f64::from(self.rate[i])
        };
        let span = window * rate.abs();
        let mut pos = if self.frozen[i].on {
            let len = self.frozen[i].data.len() as f64;
            let delay = f64::from(self.delay[i]).min(len);
            len - delay.max(span + 4.0)
        } else {
            // A grain faster than real time must start far enough back not to catch the head.
            let lead = (window * (rate - 1.0)).max(0.0) + 4.0;
            self.live[0].head() as f64 - f64::from(self.delay[i]).max(lead)
        };
        let sounding = self.grains[i][self.turn[i]];
        if self.detect > 0.0 && sounding.phase < 1.0 {
            pos += self.splice(i, sounding, pos, rate) * f64::from(self.detect);
        }
        self.turn[i] ^= 1;
        self.grains[i][self.turn[i]] = Grain {
            pos,
            phase: 0.0,
            step: 1.0 / self.window[i],
            rate,
            reads: if rate.abs() > DENSE {
                (rate.abs().ceil() as usize).min(MOST)
            } else {
                1
            },
            limit: Steep::default(),
            is_held: self.frozen[i].on,
        };
    }

    /// The offset from `pos`, at most a quarter window or 12 ms, where the audio looks most
    /// like what `old` is about to play.
    fn splice(&self, i: usize, old: Grain, pos: f64, rate: f64) -> f64 {
        let reach = (self.window[i] * 0.25).min(0.012 * self.sr) as i32;
        if reach < 4 {
            return 0.0;
        }
        // Compare over a stretch as long as the search, sparsely: enough to line up the
        // strongest period without costing more than a few microseconds.
        let stride = (reach as usize * 2 / MATCH).max(1);
        let is_held = self.frozen[i].on;
        let at = |held: bool, from: f64, j: usize| self.read(i, held, from + (j * stride) as f64);
        let reference: [f32; MATCH] = std::array::from_fn(|j| at(old.is_held, old.pos, j));
        // Read backwards in time when the grains do.
        let score = |offset: i32| {
            let (mut dot, mut energy) = (0.0_f32, 1e-9_f32);
            for (j, r) in reference.iter().enumerate() {
                let v = at(is_held, pos + f64::from(offset), j);
                dot += r * v;
                energy += v * v;
            }
            dot / energy.sqrt()
        };
        // Look back only: ahead may be the write head.
        let forward = if rate <= 1.0 && self.delay[i] > reach as f32 * 2.0 {
            reach
        } else {
            0
        };
        let coarse = (reach / 48).max(1);
        let best = |home: i32, from: i32, to: i32, step: i32| {
            // Equal candidates (silence, a steady level) leave the grain where it was asked for.
            let mut top = (score(home) + 1e-6, home);
            let mut o = from;
            while o <= to {
                let s = score(o);
                if s > top.0 {
                    top = (s, o);
                }
                o += step;
            }
            top.1
        };
        let rough = best(0, -reach, forward, coarse);
        f64::from(best(
            rough,
            (rough - coarse).max(-reach),
            (rough + coarse).min(forward),
            1,
        ))
    }
}

impl Process for GrainHeads {
    fn reset(&mut self) {
        self.live.iter_mut().for_each(Ring::reset);
        self.back = [0.0; 2];
        for i in 0..N {
            self.frozen[i].on = false;
            // Staggered, so the heads do not all search for splices in the same sub-block.
            self.turn[i] = 0;
            self.grains[i] = [
                Grain {
                    phase: 0.5 - i as f32 / 16.0,
                    ..Grain::default()
                },
                Grain {
                    phase: 1.0,
                    ..Grain::default()
                },
            ];
        }
        self.fresh = true;
    }

    fn control(&mut self, f: &Frame, cx: &Context) {
        let axes = E.axes();
        let lanes = f.lanes.min(N);
        let synced = f.step(E, k::PSI) == 1 && cx.confidence > 0.3;
        let mut level = Lanes::ZERO;
        let mut total = 0.0;
        for i in 0..lanes {
            self.delay[i] = axes[0].map.value(f.x[i]) * self.sr;
            let shift = axes[1].map.value(f.y[i]);
            self.stalled[i] = shift.is_infinite();
            self.rate[i] = f.lane_knob(E, k::RATE, i) * 0.01 * (shift.max(-48.0) / 12.0).exp2();
            // Two grains overlap, so a window of two periods starts one grain per period.
            let window = if synced {
                2.0 * self.sr / cx.f0.max(20.0)
            } else {
                f.lane_knob(E, k::WINDOW, i) * 0.001 * self.sr
            };
            let most = SPAN * self.sr / self.rate[i].abs().max(1.0);
            self.window[i] = window.clamp(16.0, most.max(16.0));
            level[i] = f.gain(E, i);
            total += level[i];
            self.stereo[i] = f.stereo(i);
            self.freeze(i, f.flag[i]);
            let frozen = &mut self.frozen[i];
            if frozen.on {
                let end = (frozen.copied + COPY).min(frozen.data.len());
                for at in frozen.copied..end {
                    frozen.data[at] = [0, 1].map(|c| self.live[c].at(frozen.from + at as i64));
                }
                frozen.copied = end;
            }
        }
        self.lanes = lanes;
        self.detect = f.knobs[k::DETECT][0];
        self.level.aim(&level, self.fresh);
        self.headroom.aim(f.headroom(), self.fresh);
        self.feedback
            .aim(f.knob(E, k::FEEDBACK) * 0.01 / total.max(1.0), self.fresh);
        self.rotate = Givens::new(f.knobs[k::ROTATE][0]);
        self.fresh = false;
    }

    fn process(&mut self, main: &[Stereo], _side: &[Stereo], out: &mut [Stereo]) {
        for (x, out) in main.iter().zip(out) {
            for c in 0..2 {
                self.live[c].push(x[c] + self.back[c]);
            }
            self.level.tick();
            let mut sum = [0.0; 2];
            for i in 0..self.lanes {
                if self.grains[i][self.turn[i]].phase >= 0.5 {
                    self.launch(i);
                }
                let mut v = 0.0;
                for j in 0..2 {
                    let g = self.grains[i][j];
                    if g.phase >= 1.0 {
                        continue;
                    }
                    // Hann: two grains half a window apart sum to 1.
                    let w = sin_turns(0.5 * g.phase);
                    let heard = if g.reads > 1 {
                        let step = g.rate / g.reads as f64;
                        let (mut limit, cutoff) = (g.limit, &self.cutoffs[g.reads]);
                        let mut heard = 0.0;
                        // From behind, because ahead may be the write head.
                        for back in (0..g.reads).rev() {
                            let pos = g.pos - step * back as f64;
                            heard = limit.tick(self.read(i, g.is_held, pos), cutoff);
                        }
                        self.grains[i][j].limit = limit;
                        heard
                    } else {
                        self.read(i, g.is_held, g.pos)
                    };
                    v += w * w * heard;
                    let g = &mut self.grains[i][j];
                    g.pos += g.rate;
                    g.phase += g.step;
                }
                v *= self.level.now[i];
                sum[0] += v * self.stereo[i][0];
                sum[1] += v * self.stereo[i][1];
            }
            let fb = self.feedback.tick();
            self.back = self.rotate.apply(sum.map(|v| soft_clip(v * fb)));
            let head = self.headroom.tick();
            *out = sum.map(|v| v * head);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::*;
    use super::*;
    use crate::dsp::cursor::SUB_BLOCK;
    use crate::dsp::scene::SlotScene;

    const SR: f32 = 48_000.0;

    fn head(delay: f32, shift: f32) -> SlotScene {
        let mut s = SlotScene::new(E);
        let [x, y, _] = E.axes();
        s.bank.x[0] = x.map.norm(delay);
        s.bank.y[0] = y.map.norm(shift);
        s.spread = 0.0;
        s.knobs[k::WINDOW] = E.knobs()[k::WINDOW].map.norm(80.0);
        s
    }

    fn fresh() -> GrainHeads {
        let mut g = GrainHeads::new(SR);
        g.reset();
        g
    }

    fn run(s: &SlotScene, input: &[Stereo]) -> Vec<f32> {
        left(&render(&mut fresh(), &frame(s), &context(SR), input))
    }

    #[test]
    fn detect_shifts_a_tone_without_beating() {
        let input = sine(96_000, 440.0, SR, 0.5);
        let mut s = head(0.2, 7.0);
        let want = 440.0 * 2f64.powf(7.0 / 12.0);
        let clean = run(&s, &input);
        let at_pitch = tone(&clean[48_000..], want, 48e3);
        assert!(at_pitch > 0.45, "aligned: {at_pitch}");
        s.knobs[k::DETECT] = 0.0;
        s.knobs[k::WINDOW] = E.knobs()[k::WINDOW].map.norm(13.7);
        let rough = run(&s, &input);
        assert!(tone(&rough[48_000..], want, 48e3) < 0.8 * at_pitch);
    }

    #[test]
    fn unshifted_heads_are_plain_delays() {
        let input = noise(24_000, 4);
        let out = run(&head(0.05, 0.0), &input);
        let input = both(&input);
        // The knob's curve puts 0 st within a hair of unity, so compare energy, not samples.
        let err: Vec<f32> = (9600..24_000).map(|i| out[i] - input[i - 2400]).collect();
        let near: Vec<f32> = (9600..24_000).map(|i| out[i] - input[i - 2399]).collect();
        assert!(
            rms(&err).min(rms(&near)) < 0.05,
            "{} {}",
            rms(&err),
            rms(&near)
        );
    }

    #[test]
    fn freeze_loops_what_it_heard() {
        let mut input = sine(144_000, 330.0, SR, 0.5);
        input[72_000..].fill([0.0; 2]);
        let mut s = head(0.1, 0.0);
        let open = frame(&s);
        s.bank.flag[0] = true;
        let shut = frame(&s);
        let out = left(&render_with(&mut fresh(), &input, &input, |b| {
            (if b < 2000 { open } else { shut }, context(SR))
        }));
        assert!(tone(&out[120_000..], 330.0, 48e3) > 0.4);
        assert!(rms(&run(&head(0.1, 0.0), &input)[120_000..]) < 1e-3);
    }

    #[test]
    fn a_long_freeze_ends_without_a_click() {
        // Longer than the live ring remembers, and no whole number of periods in its length.
        let input = sine(48_000 * 20, 97.0, SR, 0.5);
        let mut s = head(0.1, 0.0);
        s.knobs[k::WINDOW] = E.knobs()[k::WINDOW].map.norm(420.0);
        let open = frame(&s);
        s.bank.flag[0] = true;
        let shut = frame(&s);
        let (from, to) = (48_000 * 3 / SUB_BLOCK, 48_000 * 19 / SUB_BLOCK);
        let out = left(&render_with(&mut fresh(), &input, &input, |b| {
            let is_shut = (from..to).contains(&b);
            (if is_shut { shut } else { open }, context(SR))
        }));
        let steps = out[24_000..].windows(2).map(|w| (w[1] - w[0]).abs());
        let steepest = steps.fold(0.0, f32::max);
        // The sine itself moves by 0.0065 per sample.
        assert!(steepest < 0.02, "{steepest}");
    }

    #[test]
    fn what_is_pushed_past_the_top_does_not_fold_back() {
        // An octave up, 15 kHz would come back as 18 kHz. What is below 12 kHz still gets there.
        for (hz, shift, comes) in [
            (15_000.0, 12.0, false),
            (7000.0, 24.0, false),
            (3000.0, 12.0, true),
        ] {
            let out = run(&head(0.1, shift), &sine(48_000, hz, SR, 0.5));
            let level = rms(&out[24_000..]);
            assert_eq!(level > 0.3, comes, "{hz} Hz by {shift} st: {level}");
            assert!(comes || level < 0.05, "{hz} Hz by {shift} st: {level}");
        }
    }

    #[test]
    fn echoes_at_normal_levels_come_back_clean() {
        let mut s = head(0.05, 0.0);
        s.knobs[k::FEEDBACK] = E.knobs()[k::FEEDBACK].map.norm(70.0);
        let out = run(&s, &sine(96_000, 200.0, SR, 0.1));
        let out = &out[48_000..];
        assert!(tone(out, 600.0, 48e3) < 0.002 * tone(out, 200.0, 48e3));
    }

    #[test]
    fn reverse_plays_backwards() {
        let input = noise(96_000, 6);
        let mut s = head(0.4, 0.0);
        s.knobs[k::RATE] = 0.25;
        s.knobs[k::DETECT] = 0.0;
        s.knobs[k::WINDOW] = E.knobs()[k::WINDOW].map.norm(400.0);
        let out = run(&s, &input);
        let input = both(&input);
        // A grain starts every 0.2 s; around its middle it sounds alone, reading back from
        // 0.4 s before its start.
        let (start, middle) = (48_000, 48_000 + 9600);
        let likeness = |lag: usize| {
            let (mut dot, mut a, mut b) = (0.0, 0.0, 0.0);
            for j in 0..800 {
                let y = out[middle + j];
                let x = input[start - 19_200 - 9600 - j + lag];
                (dot, a, b) = (dot + x * y, a + x * x, b + y * y);
            }
            dot / (a * b).sqrt()
        };
        let best = (0..12).map(likeness).fold(f32::MIN, f32::max);
        assert!(best > 0.9, "{best}");
    }

    #[test]
    fn extremes_stay_bounded() {
        let mut s = head(0.3, 48.0);
        s.bank.active_count = 8;
        s.knobs[k::FEEDBACK] = 1.0;
        s.knobs[k::RATE] = 1.0;
        s.knobs[k::WINDOW] = 1.0;
        for i in 0..8 {
            s.bank.x[i] = i as f32 / 7.0;
            s.bank.y[i] = 1.0 - i as f32 / 7.0;
        }
        let out = run(&s, &noise(96_000, 8));
        assert!(out.iter().all(|v| v.is_finite() && v.abs() < 20.0));
    }
}
