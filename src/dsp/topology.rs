//! A voice: three slots wired in one of five ways, with every path the same length.

use super::cursor::{MAX_TAPS, SUB_BLOCK, SimdLanes, TapLanes};
use super::engines::{Context, EngineSet, Frame, Stereo};
use super::filter::{DcBlock, Glide, one_pole, soft_bound};
use super::mod_dag::{Brain, ModPatch};
use super::patchbay::plus;
use super::ring::StereoDelay;
use super::scene::{SLOTS, Scene, SlotScene, Structure};
use super::spec::{Source, Topology};
use super::stft;

/// Seconds the base parameters take to follow the user or a morph.
const SMOOTH: f32 = 0.008;
/// Seconds a cursor takes to appear or disappear.
const APPEAR: f32 = 0.012;

type Block = [Stereo; SUB_BLOCK];
const SILENCE: Block = [[0.0; 2]; SUB_BLOCK];

/// The audio a voice may take in: equally long slices of at most a sub-block.
#[derive(Clone, Copy)]
pub struct Inputs<'a> {
    pub main: &'a [Stereo],
    /// The sidechain, or `main` again when none is connected.
    pub side: &'a [Stereo],
    /// The frozen capture, playing.
    pub resample: &'a [Stereo],
}

impl<'a> Inputs<'a> {
    fn of(&self, source: Source) -> &'a [Stereo] {
        match source {
            Source::Main => self.main,
            Source::Sidechain => self.side,
            Source::Resample => self.resample,
        }
    }
}

/// One engine position of a voice.
struct Slot {
    engines: EngineSet,
    /// The scene's values, smoothed, before modulation.
    base: Frame,
    /// The same with modulation applied: what the engine and the editor see.
    frame: Frame,
    on: bool,
    mix: Glide,
    /// The engine stands still because the slot is off.
    asleep: bool,
    source: Source,
    dry: StereoDelay,
}

impl Slot {
    fn new(sr: f32) -> Self {
        Self {
            engines: EngineSet::new(sr),
            base: Frame::default(),
            frame: Frame::default(),
            on: true,
            mix: Glide::default(),
            asleep: false,
            source: Source::Main,
            dry: StereoDelay::new(stft::size(sr)),
        }
    }

    /// Move the smoothed base toward `s`, or onto it if `jump`.
    fn follow(&mut self, s: &SlotScene, weights: &TapLanes, jump: bool, rate: f32) {
        let share = if jump { 1.0 } else { one_pole(SMOOTH, rate) };
        let step = if jump { 1.0 } else { 1.0 / (APPEAR * rate) };
        let b = &mut self.base;
        let ease = |now: &mut f32, to: f32| *now += (to - *now) * share;
        for i in 0..MAX_TAPS {
            let target = weights[i];
            if target > 0.0 && b.weight[i] == 0.0 {
                (b.x[i], b.y[i], b.z[i]) = (s.bank.x[i], s.bank.y[i], s.bank.z[i]);
            } else if target > 0.0 {
                ease(&mut b.x[i], s.bank.x[i]);
                ease(&mut b.y[i], s.bank.y[i]);
                ease(&mut b.z[i], s.bank.z[i]);
            }
            b.weight[i] += (target - b.weight[i]).clamp(-step, step);
        }
        b.flag = s.bank.flag;
        b.lanes = (0..MAX_TAPS)
            .rev()
            .find(|&i| weights[i] > 0.0 || b.weight[i] > 0.0)
            .map_or(1, |i| i + 1)
            .min(s.engine.max_cursors());
        for (k, spec) in s.engine.knobs().iter().enumerate() {
            let mut v = b.knobs[k][0];
            if spec.map.is_stepped() {
                v = s.knobs[k];
            } else {
                ease(&mut v, s.knobs[k]);
            }
            b.knobs[k] = SimdLanes::splat(v);
        }
        for (lanes, to) in [(&mut b.mix, s.mix), (&mut b.spread, s.spread)] {
            let mut v = lanes[0];
            ease(&mut v, to);
            *lanes = SimdLanes::splat(v);
        }
        self.source = s.source;
        self.on = s.on;
    }
}

/// One of the two processing graphs the plugin fades between.
pub struct Voice {
    rate: f32,
    /// How many samples late a spectral stage is.
    stage: usize,
    slots: [Slot; SLOTS],
    structure: Structure,
    branch: [StereoDelay; 2],
    wet: StereoDelay,
    /// C's last sub-block, on its way back to A.
    back: Block,
    back_at: usize,
    back_gain: Glide,
    back_dc: DcBlock,
    fresh: bool,
    /// Whether other plugins move our controls.
    guarded: bool,
    /// What each slot put out last.
    outs: [Block; SLOTS],
}

/// The highest level that an engine puts out as it is while others move its controls: 12 dB
/// over full scale. Above it, the level bends towards twice as much. A narrow, resonant and
/// boosted band, swept over a loud tone, would otherwise be a hundred times louder than its
/// input. Our own patches may do that, and sound as they always have.
const HOT: f32 = 4.0;

#[inline]
fn ceiling(v: f32) -> f32 {
    if v.abs() > HOT {
        HOT * soft_bound(v / HOT)
    } else {
        v
    }
}

impl Voice {
    #[must_use]
    pub fn new(sr: f32, structure: Structure) -> Self {
        let mut back_dc = DcBlock::default();
        back_dc.set(20.0, sr);
        Self {
            rate: sr / SUB_BLOCK as f32,
            stage: stft::size(sr),
            slots: std::array::from_fn(|_| Slot::new(sr)),
            structure,
            branch: [0, 1].map(|_| StereoDelay::new(stft::size(sr))),
            wet: StereoDelay::new(stft::size(sr)),
            back: SILENCE,
            back_at: 0,
            back_gain: Glide::default(),
            back_dc,
            fresh: true,
            guarded: false,
            outs: [SILENCE; SLOTS],
        }
    }

    /// What each slot put out in the last `process`.
    pub fn outs(&self) -> &[Block; SLOTS] {
        &self.outs
    }

    pub fn structure(&self) -> &Structure {
        &self.structure
    }

    /// Become an empty graph of this structure. The next `control` jumps to its values.
    pub fn load(&mut self, structure: Structure) {
        self.structure = structure;
        for (slot, engine) in self.slots.iter_mut().zip(structure.engines) {
            slot.engines.get(engine).reset();
            slot.dry.reset();
            slot.asleep = false;
        }
        self.branch.iter_mut().for_each(StereoDelay::reset);
        self.wet.reset();
        self.back = SILENCE;
        self.back_dc.reset();
        self.fresh = true;
    }

    /// Once per sub-block: smooth, modulate, and hand the result to the engines.
    pub fn control(
        &mut self,
        scene: &Scene,
        weights: &[TapLanes; SLOTS],
        brain: &Brain,
        patch: &ModPatch,
        cx: &Context,
    ) {
        for (s, slot) in self.slots.iter_mut().enumerate() {
            slot.follow(&scene.slots[s], &weights[s], self.fresh, self.rate);
            let mut on = slot.on;
            slot.frame = brain.frame(patch, s, &slot.base, &mut on);
            slot.on = on;
            let level = if on { slot.frame.mix[0] } else { 0.0 };
            slot.mix.aim(level, self.fresh);
            let engine = slot.engines.get(self.structure.engines[s]);
            if !on && slot.mix.now < 1e-5 {
                slot.asleep = true;
                continue;
            }
            if slot.asleep {
                slot.asleep = false;
                engine.reset();
            }
            let cx = Context {
                spectral: self.structure.latency.spectral[s],
                ..*cx
            };
            engine.control(&slot.frame, &cx);
        }
        self.guarded = brain.is_moved;
        let feedback = plus(scene.feedback, brain.moved.feedback).clamp(0.0, 1.0);
        self.back_gain.aim(feedback, self.fresh);
        self.fresh = false;
    }

    fn slot(&mut self, s: usize, x: &[Stereo], side: &[Stereo]) -> Block {
        let slot = &mut self.slots[s];
        let late = if self.structure.latency.spectral[s] {
            self.stage
        } else {
            0
        };
        let mut out = SILENCE;
        let n = x.len();
        if !slot.asleep {
            slot.engines
                .get(self.structure.engines[s])
                .process(x, side, &mut out[..n]);
            if self.guarded {
                for v in out[..n].iter_mut().flatten() {
                    *v = ceiling(*v);
                }
            }
        }
        for (x, out) in x.iter().zip(&mut out) {
            let dry = slot.dry.tick(*x, late);
            let m = slot.mix.tick();
            for c in 0..2 {
                out[c] = dry[c] + (out[c] - dry[c]) * m;
            }
        }
        self.outs[s] = out;
        out
    }

    /// Half the sum of two branches, each delayed to match the other. Two copies of the same
    /// signal come out as they went in.
    fn merge(&mut self, a: &Block, b: &Block, n: usize) -> Block {
        let late = self
            .structure
            .latency
            .branch
            .map(|stages| stages * self.stage);
        let mut out = SILENCE;
        for i in 0..n {
            let a = self.branch[0].tick(a[i], late[0]);
            let b = self.branch[1].tick(b[i], late[1]);
            out[i] = [0, 1].map(|c| 0.5 * (a[c] + b[c]));
        }
        out
    }

    /// Run at most a sub-block. Returns the wet signal, late by the plan's `total`.
    pub fn process(&mut self, inputs: &Inputs) -> Block {
        let n = inputs.main.len();
        let side = inputs.side;
        let feed = |v: &Self, s: usize| inputs.of(v.slots[s].source);
        let mut out = match self.structure.topology {
            Topology::Serial => {
                let a = self.slot(0, feed(self, 0), side);
                let b = self.slot(1, &a[..n], side);
                self.slot(2, &b[..n], side)
            }
            Topology::ParallelMerge => {
                let a = self.slot(0, feed(self, 0), side);
                let b = self.slot(1, feed(self, 1), side);
                let sum = self.merge(&a, &b, n);
                self.slot(2, &sum[..n], side)
            }
            Topology::SplitDual => {
                let a = self.slot(0, feed(self, 0), side);
                let b = self.slot(1, &a[..n], side);
                let c = self.slot(2, &a[..n], side);
                self.merge(&b, &c, n)
            }
            Topology::CrossExcite => {
                let b = self.slot(1, feed(self, 1), side);
                let a = self.slot(0, feed(self, 0), &b[..n]);
                self.slot(2, &a[..n], side)
            }
            Topology::FeedbackLoop => {
                let mut x = SILENCE;
                for (i, (x, new)) in x.iter_mut().zip(feed(self, 0)).enumerate() {
                    let old = self.back[(self.back_at + i) % SUB_BLOCK];
                    let gain = self.back_gain.tick();
                    let old = self.back_dc.tick(old.map(|v| (v * gain).tanh()));
                    *x = [new[0] + old[0], new[1] + old[1]];
                }
                let a = self.slot(0, &x[..n], side);
                let b = self.slot(1, &a[..n], side);
                let c = self.slot(2, &b[..n], side);
                for v in &c[..n] {
                    self.back[self.back_at] = *v;
                    self.back_at = (self.back_at + 1) % SUB_BLOCK;
                }
                c
            }
        };
        let late = self.structure.latency.wet * self.stage;
        for v in &mut out[..n] {
            *v = self.wet.tick(*v, late);
        }
        out
    }

    /// The modulated parameters of slot `s`, whether it is on, and its cursors' energy.
    pub fn view(&self, s: usize) -> (&Frame, bool, SimdLanes) {
        let slot = &self.slots[s];
        let energy = slot.engines.energy(self.structure.engines[s]);
        (&slot.frame, slot.on, energy)
    }
}
