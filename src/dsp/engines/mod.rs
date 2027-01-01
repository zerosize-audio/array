//! The six processing engines behind one interface.

pub mod chisel;
pub mod grain;
pub mod loris;
pub mod reson;
pub mod space_fold;
pub mod tape;

use super::cursor::{MAX_CURSORS, SimdLanes, TapLanes};
use super::spec::{Engine, KNOBS};

/// One stereo sample.
pub type Stereo = [f32; 2];

/// What an engine sees at a control update: every parameter with its modulation applied, per
/// lane, normalised. Y and Z already have their meaning back (the pad's swap is undone).
#[derive(Clone, Copy, Debug)]
pub struct Frame {
    /// Lanes that must run, counting those still fading out.
    pub lanes: usize,
    pub x: TapLanes,
    pub y: TapLanes,
    pub z: TapLanes,
    pub flag: [bool; super::cursor::MAX_TAPS],
    /// 0..=1: fades a cursor in when it is added and out when it is removed.
    pub weight: TapLanes,
    pub knobs: [SimdLanes; KNOBS],
    pub mix: SimdLanes,
    pub spread: SimdLanes,
}

impl Default for Frame {
    fn default() -> Self {
        Self {
            lanes: 1,
            x: TapLanes::ZERO,
            y: TapLanes::ZERO,
            z: TapLanes::ZERO,
            flag: [false; super::cursor::MAX_TAPS],
            weight: TapLanes::ZERO,
            knobs: [SimdLanes::ZERO; KNOBS],
            mix: SimdLanes::ZERO,
            spread: SimdLanes::ZERO,
        }
    }
}

impl Frame {
    /// A slot-wide knob in engineering units (lane 0).
    #[inline]
    #[must_use]
    pub fn knob(&self, engine: Engine, k: usize) -> f32 {
        self.lane_knob(engine, k, 0)
    }

    /// A polyadic knob in engineering units, for cursor `i`.
    #[inline]
    #[must_use]
    pub fn lane_knob(&self, engine: Engine, k: usize, i: usize) -> f32 {
        engine.knobs()[k].map.value(self.knobs[k][i % MAX_CURSORS])
    }

    #[inline]
    #[must_use]
    pub fn step(&self, engine: Engine, k: usize) -> usize {
        engine.knobs()[k].map.step(self.knobs[k][0])
    }

    /// Cursor `i`'s linear gain, with its fade.
    #[inline]
    #[must_use]
    pub fn gain(&self, engine: Engine, i: usize) -> f32 {
        engine.axes()[2].map.value(self.z[i]) * self.weight[i]
    }

    /// How cursor `i` couples to the channels. A cursor without a second one to balance it is
    /// in the middle, and moves aside as that one fades in.
    #[inline]
    #[must_use]
    pub fn stereo(&self, i: usize) -> Stereo {
        let spread = self.spread[i % MAX_CURSORS];
        let alone = if i == 0 { 1.0 - self.weight[1] } else { 0.0 };
        super::cursor::stereo_gains(i, spread + (1.0 - spread) * alone)
    }

    /// Output scale for the number of cursors: uncorrelated voices keep their loudness.
    #[must_use]
    pub fn headroom(&self) -> f32 {
        let sum: f32 = self.weight.0[..self.lanes].iter().sum();
        sum.max(1.0).sqrt().recip()
    }
}

/// What the rest of the plugin tells the engines at a control update.
#[derive(Clone, Copy, Debug)]
pub struct Context {
    pub sample_rate: f32,
    /// The last played note, fractional with bend.
    pub note: f32,
    /// EXTRACT's pitch in Hz (the last valid one), and how sure it is.
    pub f0: f32,
    pub confidence: f32,
    /// EXTRACT saw an onset since the last update.
    pub onset: bool,
    /// The slot runs its 2048-sample form.
    pub spectral: bool,
}

/// An engine. All memory is allocated by its constructor; no other call allocates or blocks.
pub trait Process {
    /// Forget all audio, in constant or small time. The next `control` jumps to its values.
    fn reset(&mut self);
    /// Once every [`SUB_BLOCK`](super::cursor::SUB_BLOCK) samples.
    fn control(&mut self, frame: &Frame, cx: &Context);
    /// At most a sub-block. `side` is the exciter or modulator, the same length as `main`.
    fn process(&mut self, main: &[Stereo], side: &[Stereo], out: &mut [Stereo]);
}

/// All engines of one slot, allocated together so that switching needs no memory.
pub struct EngineSet {
    chisel: chisel::Chisel,
    reson: reson::Reson,
    loris: loris::Loris,
    grain: grain::GrainHeads,
    tape: tape::Tape,
    space: space_fold::SpaceFold,
}

impl EngineSet {
    #[must_use]
    pub fn new(sample_rate: f32) -> Self {
        Self {
            chisel: chisel::Chisel::new(sample_rate),
            reson: reson::Reson::new(sample_rate),
            loris: loris::Loris::new(sample_rate),
            grain: grain::GrainHeads::new(sample_rate),
            tape: tape::Tape::new(sample_rate),
            space: space_fold::SpaceFold::new(sample_rate),
        }
    }

    #[inline]
    pub fn get(&mut self, engine: Engine) -> &mut dyn Process {
        match engine {
            Engine::Chisel => &mut self.chisel,
            Engine::Reson => &mut self.reson,
            Engine::Loris => &mut self.loris,
            Engine::Grain => &mut self.grain,
            Engine::Tape => &mut self.tape,
            Engine::Space => &mut self.space,
        }
    }

    /// Ring energy per cursor, for the pad's glow. Engines without one report zero.
    #[must_use]
    pub fn energy(&self, engine: Engine) -> SimdLanes {
        match engine {
            Engine::Reson => self.reson.energy(),
            Engine::Loris => self.loris.levels(),
            _ => SimdLanes::ZERO,
        }
    }
}

#[cfg(test)]
pub(crate) mod testing {
    use super::*;
    use crate::dsp::cursor::SUB_BLOCK;
    use crate::dsp::scene::SlotScene;

    /// A frame with nothing modulated.
    pub fn frame(s: &SlotScene) -> Frame {
        let n = s.count();
        let mut f = Frame {
            lanes: n,
            x: s.bank.x,
            y: s.bank.y,
            z: s.bank.z,
            flag: s.bank.flag,
            knobs: s.knobs.map(SimdLanes::splat),
            mix: SimdLanes::splat(s.mix),
            spread: SimdLanes::splat(s.spread),
            ..Frame::default()
        };
        f.weight.0[..n].fill(1.0);
        f
    }

    pub fn context(sample_rate: f32) -> Context {
        Context {
            sample_rate,
            note: 60.0,
            f0: 261.63,
            confidence: 0.0,
            onset: false,
            spectral: false,
        }
    }

    /// Render `input` through `p` with fixed parameters.
    pub fn render(p: &mut dyn Process, f: &Frame, cx: &Context, input: &[Stereo]) -> Vec<Stereo> {
        render_with(p, input, &vec![[0.0; 2]; input.len()], |_| (*f, *cx))
    }

    pub fn render_with(
        p: &mut dyn Process,
        input: &[Stereo],
        side: &[Stereo],
        mut at: impl FnMut(usize) -> (Frame, Context),
    ) -> Vec<Stereo> {
        let mut out = vec![[0.0; 2]; input.len()];
        for (block, ((i, s), o)) in input
            .chunks(SUB_BLOCK)
            .zip(side.chunks(SUB_BLOCK))
            .zip(out.chunks_mut(SUB_BLOCK))
            .enumerate()
        {
            let (f, cx) = at(block);
            p.control(&f, &cx);
            p.process(i, s, o);
        }
        out
    }

    pub fn left(x: &[Stereo]) -> Vec<f32> {
        x.iter().map(|s| s[0]).collect()
    }

    /// What a lone cursor hears of `x`.
    pub fn both(x: &[Stereo]) -> Vec<f32> {
        x.iter().map(|[l, r]| 0.5 * (l + r)).collect()
    }

    pub fn rms(x: &[f32]) -> f32 {
        (x.iter().map(|v| v * v).sum::<f32>() / x.len().max(1) as f32).sqrt()
    }

    /// Magnitude of `x` at `hz` (a windowed single-bin transform in f64; a sine of amplitude 1
    /// reads 1).
    pub fn tone(x: &[f32], hz: f64, sr: f64) -> f64 {
        let n = x.len() as f64;
        let (mut re, mut im, mut sum) = (0.0, 0.0, 0.0);
        for (i, v) in x.iter().enumerate() {
            let t = i as f64;
            let w = 0.5 - 0.5 * (std::f64::consts::TAU * (t + 0.5) / n).cos();
            let (s, c) = (std::f64::consts::TAU * hz * t / sr).sin_cos();
            re += f64::from(*v) * w * c;
            im += f64::from(*v) * w * s;
            sum += w;
        }
        2.0 * re.hypot(im) / sum
    }

    /// The frequency of the strongest partial within `cents` of `near`, to a hundredth of a cent.
    pub fn peak_near(x: &[f32], near: f64, cents: f64, sr: f64) -> f64 {
        let at = |c: f64| near * 2f64.powf(c / 1200.0);
        let (mut lo, mut hi) = (-cents, cents);
        for _ in 0..4 {
            let step = (hi - lo) / 40.0;
            let best = (0..=40)
                .map(|i| lo + step * f64::from(i))
                .max_by(|a, b| tone(x, at(*a), sr).total_cmp(&tone(x, at(*b), sr)))
                .expect("a non-empty grid");
            (lo, hi) = (best - step, best + step);
        }
        at(f64::midpoint(lo, hi))
    }

    pub fn noise(n: usize, seed: u32) -> Vec<Stereo> {
        let mut r = crate::dsp::cursor::Rng::new(seed);
        (0..n)
            .map(|_| [r.bipolar() * 0.5, r.bipolar() * 0.5])
            .collect()
    }

    pub fn sine(n: usize, hz: f32, sr: f32, amp: f32) -> Vec<Stereo> {
        (0..n)
            .map(|i| {
                let v = (f64::from(i as u32) * f64::from(hz) / f64::from(sr)
                    * std::f64::consts::TAU)
                    .sin() as f32
                    * amp;
                [v, v]
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;
    use crate::dsp::scene::SlotScene;

    #[test]
    fn a_lone_cursor_is_in_the_middle_until_another_balances_it() {
        for spread in [0.0, 0.5, 1.0] {
            let mut s = SlotScene::new(Engine::Tape);
            s.spread = spread;
            let mut f = frame(&s);
            let [l, r] = f.stereo(0);
            assert!((l - r).abs() < 1e-6);
            // The second fades in, and the first moves aside without a jump.
            f.lanes = 2;
            let mut last = f.stereo(0);
            for step in 1..=100 {
                f.weight[1] = step as f32 / 100.0;
                let now = f.stereo(0);
                assert!((now[1] - last[1]).abs() < 0.02);
                last = now;
            }
            let [l, r] = f.stereo(1);
            assert!((last[0] - r).abs() + (last[1] - l).abs() < 1e-6);
        }
    }
}
