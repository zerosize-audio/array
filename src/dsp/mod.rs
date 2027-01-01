//! The signal processor. Nothing here knows about hosts or windows.
//!
//! Audio arrives in blocks of any size, but parameters, modulators and scenes advance on a
//! clock of their own, every [`SUB_BLOCK`] samples: the output does not depend on the host's
//! buffer size.

pub mod cursor;
pub mod engines;
pub mod expr_vm;
pub mod extract;
pub mod filter;
pub mod mod_dag;
pub mod patchbay;
pub mod recast;
pub mod ring;
pub mod scene;
pub mod spec;
pub mod stft;
pub mod topology;

use std::f32::consts::FRAC_PI_2;
use std::sync::Arc;

use cursor::{SUB_BLOCK, SimdLanes, TapLanes};
use engines::{Context, Frame, Stereo};
use extract::{Extract, Features};
use filter::{Glide, sin_turns};
use mod_dag::{Brain, MODS, ModPatch, Origin, Performance};
use patchbay::{Heard, Input, Patchbay, plus};
use ring::{SharedRing, StereoDelay};
use scene::{SLOTS, Scene, blend, smoothstep};
use spec::{LatencyRegime, Source};
use topology::{Inputs, Voice};

/// GRID cells.
pub const CELLS: usize = 16;
/// Seconds in which the end of a captured loop fades into its beginning.
const SEAM: f32 = 0.01;
/// Crossfade when an engine or topology is changed by hand.
const QUICK_FADE: f32 = 0.03;
/// A crossfade another change is waiting for ends this fast.
const HURRY: f32 = 0.01;
/// The loudest that others can turn the output: 12 dB.
const LOUDEST: f32 = 4.0;
/// GRID's times, however others stretch them.
const TIMES: std::ops::RangeInclusive<f32> = 0.001..=120.0;

/// What the audio thread needs of a patch besides the host's parameters.
#[derive(Clone, Copy, Debug, Default)]
pub struct AudioPatch {
    pub mods: ModPatch,
    pub cells: [Option<Scene>; CELLS],
}

/// The host's parameters at the start of a block.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Live {
    pub scene: Scene,
    pub play: Performance,
    pub mix: f32,
    /// Linear.
    pub gain: f32,
    pub morph_seconds: f32,
    pub glide_seconds: f32,
    pub regime: LatencyRegime,
    pub listen: Source,
    /// Notes from here on, sixteen of them, recall GRID cells instead of playing.
    pub grid_note: Option<u8>,
}

impl Default for Live {
    fn default() -> Self {
        Self {
            scene: Scene::default(),
            play: Performance::default(),
            mix: 1.0,
            gain: 1.0,
            morph_seconds: 1.0,
            glide_seconds: 0.5,
            regime: LatencyRegime::Realtime,
            listen: Source::Main,
            grid_note: None,
        }
    }
}

impl Live {
    /// The GRID cell that `note` recalls instead of playing.
    #[must_use]
    pub fn cell_of(&self, note: u8) -> Option<usize> {
        cell_of(self.grid_note, note)
    }
}

fn cell_of(first: Option<u8>, note: u8) -> Option<usize> {
    let cell = usize::from(note.checked_sub(first?)?);
    (cell < CELLS).then_some(cell)
}

/// Something that happens between two samples.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    NoteOn {
        note: u8,
        velocity: f32,
    },
    NoteOff(u8),
    /// The note's tuning in semitones, bend included.
    Tuning(f32),
    Pressure(f32),
    Slide(f32),
    Recall(usize),
    Fire(usize),
}

/// The three capture rings, shared with the editor.
#[derive(Clone)]
pub struct Rings {
    pub main: Arc<SharedRing>,
    pub side: Arc<SharedRing>,
    /// The output. CAPTURE freezes it, and slots can then play it.
    pub resample: Arc<SharedRing>,
}

impl Rings {
    /// Rings for `seconds` at up to `sample_rate`.
    #[must_use]
    pub fn new(seconds: f32, sample_rate: f32) -> Self {
        let ring = || Arc::new(SharedRing::new((seconds * sample_rate) as usize));
        Self {
            main: ring(),
            side: ring(),
            resample: ring(),
        }
    }

    /// Before processing starts at `sr`. A frozen capture keeps its audio.
    pub fn prepare(&self, sr: f32) {
        self.main.prepare(sr);
        self.side.prepare(sr);
        if !self.resample.is_frozen() {
            self.resample.prepare(sr);
        }
    }
}

impl Default for Rings {
    fn default() -> Self {
        Self::new(ring::CAPTURE_SECONDS, ring::MAX_SAMPLE_RATE)
    }
}

/// One slot as it sounds now, for the editor.
#[derive(Clone, Copy, Debug, Default)]
pub struct SlotView {
    pub frame: Frame,
    pub on: bool,
    pub spectral: bool,
    pub energy: SimdLanes,
}

/// What the editor shows of the running processor.
#[derive(Clone, Copy, Debug, Default)]
pub struct Telemetry {
    pub slots: [SlotView; SLOTS],
    pub features: Features,
    /// The notes of the last chord played, one bit each.
    pub chord: u128,
    pub controls: [SimdLanes; MODS],
    pub agitate: [SimdLanes; MODS],
    pub peak: [SimdLanes; MODS],
    /// Velocity, pressure and slide of the last note.
    pub note: [f32; 3],
    /// Peak levels of input, sidechain and output.
    pub levels: [f32; 3],
    pub cell: Option<u8>,
    /// Counts recalls, so the editor notices one that repeats a cell.
    pub recalls: u32,
    /// How far the running morph or crossfade is.
    pub progress: Option<f32>,
}

struct Morph {
    from: Scene,
    to: Scene,
    t: f32,
    step: f32,
}

struct Fade {
    t: f32,
    step: f32,
}

pub struct Processor {
    sr: f32,
    rings: Rings,
    voices: [Voice; 2],
    /// What each voice plays.
    scenes: [Scene; 2],
    weights: [[TapLanes; SLOTS]; 2],
    active: usize,
    fade: Option<Fade>,
    /// What should be playing, and the crossfade time if it takes the other voice.
    wanted: Scene,
    wanted_weights: [TapLanes; SLOTS],
    fade_seconds: f32,
    morph: Option<Morph>,
    /// The host's parameters at the last tick; `None` before the first.
    last: Option<Scene>,
    brain: Brain,
    extract: Extract,
    dry: StereoDelay,
    totals: [usize; 2],
    mix: Glide,
    gain: Glide,
    /// Samples into the current sub-block.
    phase: usize,
    note: f32,
    tuning: f32,
    velocity: f32,
    pressure: f32,
    slide: f32,
    /// Keys held now, and the notes of the chord they belong to; one bit each.
    held: u128,
    chord: u128,
    note_on: bool,
    fired: [bool; MODS],
    recall: Option<usize>,
    play_at: f64,
    levels: [f32; 3],
    cell: Option<u8>,
    recalls: u32,
}

fn mix_in(to: &mut [Stereo; SUB_BLOCK], more: &[f32]) {
    for (to, v) in to.iter_mut().zip(more) {
        *to = to.map(|x| x + v);
    }
}

/// `seconds`, longer by `octaves`.
fn stretch(seconds: f32, octaves: f32) -> f32 {
    if octaves == 0.0 {
        seconds.max(*TIMES.start())
    } else {
        (seconds * octaves.exp2()).clamp(*TIMES.start(), *TIMES.end())
    }
}

fn full_weights(scene: &Scene) -> [TapLanes; SLOTS] {
    std::array::from_fn(|s| TapLanes::from_fn(|i| f32::from(i < scene.slots[s].count())))
}

impl Processor {
    /// Allocates everything the processor will ever need at this sample rate.
    #[must_use]
    pub fn new(sr: f32, rings: Rings) -> Self {
        let scene = Scene::default();
        let structure = scene.structure(LatencyRegime::Realtime);
        Self {
            sr,
            rings,
            voices: [0, 1].map(|_| Voice::new(sr, structure)),
            scenes: [scene; 2],
            weights: [full_weights(&scene); 2],
            active: 0,
            fade: None,
            wanted: scene,
            wanted_weights: full_weights(&scene),
            fade_seconds: QUICK_FADE,
            morph: None,
            last: None,
            brain: Brain::new(sr),
            extract: Extract::new(sr),
            dry: StereoDelay::new(stft::size(sr)),
            totals: [0; 2],
            mix: Glide::default(),
            gain: Glide::default(),
            phase: 0,
            note: 60.0,
            tuning: 0.0,
            velocity: 0.0,
            pressure: 0.0,
            slide: 0.0,
            held: 0,
            chord: 0,
            note_on: false,
            fired: [false; MODS],
            recall: None,
            play_at: 0.0,
            levels: [0.0; 3],
            cell: None,
            recalls: 0,
        }
    }

    /// Forget all audio and restart the modulators; the scene in play stays.
    pub fn reset(&mut self) {
        let structure = *self.voices[self.active].structure();
        self.voices[self.active].load(structure);
        self.fade = None;
        self.brain.reset();
        self.extract.reset();
        self.dry.reset();
        self.phase = 0;
        self.play_at = 0.0;
        self.levels = [0.0; 3];
        self.note_on = false;
        self.held = 0;
        self.fired = [false; MODS];
    }

    /// The latency the host must be told in `regime` at `sr`.
    #[must_use]
    pub fn latency(regime: LatencyRegime, sr: f32) -> usize {
        match regime {
            LatencyRegime::Realtime => 0,
            LatencyRegime::Spectral => stft::size(sr),
        }
    }

    /// Takes effect at the next tick, at most a sub-block away.
    pub fn event(&mut self, event: Event, grid_note: Option<u8>) {
        match event {
            Event::NoteOn { note, velocity } => {
                if let Some(cell) = cell_of(grid_note, note) {
                    self.recall = Some(cell);
                } else {
                    (self.note, self.velocity) = (note.into(), velocity);
                    self.tuning = 0.0;
                    self.note_on = true;
                    let bit = 1 << note.min(127);
                    // The first key after all were up starts a new chord.
                    self.chord = if self.held == 0 {
                        bit
                    } else {
                        self.chord | bit
                    };
                    self.held |= bit;
                }
            }
            Event::NoteOff(note) => self.held &= !(1 << note.min(127)),
            Event::Tuning(v) => self.tuning = v,
            Event::Pressure(v) => self.pressure = v,
            Event::Slide(v) => self.slide = v,
            Event::Recall(cell) => self.recall = Some(cell),
            Event::Fire(m) => {
                if let Some(f) = self.fired.get_mut(m) {
                    *f = true;
                }
            }
        }
    }

    /// Process a block of any length. `side` is `None` when nothing is connected.
    pub fn process(
        &mut self,
        live: &Live,
        patch: &AudioPatch,
        main: &[Stereo],
        side: Option<&[Stereo]>,
        out: &mut [Stereo],
    ) {
        self.process_with(live, patch, main, side, out, &mut ());
    }

    /// The same, with others plugged in.
    pub fn process_with(
        &mut self,
        live: &Live,
        patch: &AudioPatch,
        main: &[Stereo],
        side: Option<&[Stereo]>,
        out: &mut [Stereo],
        bay: &mut impl Patchbay,
    ) {
        let mut at = 0;
        while at < main.len() {
            if self.phase == 0 {
                let moved = bay.offsets(at);
                self.brain.is_moved = moved.is_some();
                self.brain.moved = moved.unwrap_or_default();
                self.tick(live, patch);
            }
            let n = (SUB_BLOCK - self.phase).min(main.len() - at);
            let span = at..at + n;
            self.run(
                live.listen,
                &main[span.clone()],
                side.map(|s| &s[span.clone()]),
                &mut out[span],
                at,
                bay,
            );
            self.phase = (self.phase + n) % SUB_BLOCK;
            at += n;
        }
    }

    /// Bring `wanted` up to date with the host, GRID and a running morph.
    fn follow(&mut self, live: &Live, patch: &AudioPatch) {
        let last = self.last.replace(live.scene).unwrap_or_else(|| {
            // The first tick: the host's state is what plays.
            self.wanted = live.scene;
            live.scene
        });
        // Before the parameters: the editor sends the recall and then writes the cell to them, and
        // both may arrive in one block.
        if let Some(cell) = self.recall.take()
            && let Some(target) = patch.cells.get(cell).copied().flatten()
        {
            self.cell = Some(cell as u8);
            self.recalls = self.recalls.wrapping_add(1);
            if target.structure(live.regime) == self.wanted.structure(live.regime) {
                self.morph = Some(Morph {
                    from: self.wanted,
                    to: target,
                    t: 0.0,
                    step: SUB_BLOCK as f32
                        / (stretch(live.morph_seconds, self.brain.moved.morph) * self.sr),
                });
            } else {
                self.morph = None;
                self.wanted = target;
                self.fade_seconds = stretch(live.glide_seconds, self.brain.moved.glide);
            }
        }

        if let Some(m) = &mut self.morph {
            // The editor writes a recalled cell to the host's parameters while the morph to it
            // runs. That changes nothing here; a control the user really moves counts at once.
            let before = m.to;
            m.to.follow(&live.scene, &last);
            m.from.follow(&m.to, &before);
        } else {
            self.wanted.follow(&live.scene, &last);
        }
        if let Some(m) = &mut self.morph {
            m.t += m.step;
            (self.wanted, self.wanted_weights) = blend(&m.from, &m.to, smoothstep(m.t));
            // By hand, an engine can change in the middle of a morph.
            if m.t >= 1.0 || m.from.structure(live.regime) != m.to.structure(live.regime) {
                self.wanted = m.to;
                self.morph = None;
            }
        }
        if self.morph.is_none() {
            self.wanted_weights = full_weights(&self.wanted);
        }
    }

    /// Give `wanted` to the running voice, or start a crossfade to the other one.
    fn stage(&mut self, live: &Live) {
        let structure = self.wanted.structure(live.regime);
        if structure != *self.voices[self.active].structure() {
            if let Some(fade) = &mut self.fade {
                // One more voice there is not: finish this fade first, soon.
                fade.step = fade.step.max(1.0 / (HURRY * self.sr));
                return;
            }
            self.active ^= 1;
            self.voices[self.active].load(structure);
            self.totals[self.active] = structure.latency.total * stft::size(self.sr);
            let seconds = std::mem::replace(&mut self.fade_seconds, QUICK_FADE);
            self.fade = Some(Fade {
                t: 0.0,
                step: 1.0 / (seconds * self.sr),
            });
        }
        self.scenes[self.active] = self.wanted;
        self.weights[self.active] = self.wanted_weights;
    }

    fn tick(&mut self, live: &Live, patch: &AudioPatch) {
        let first = self.last.is_none();
        self.follow(live, patch);
        self.stage(live);
        if first {
            // Nothing has sounded yet, so there is nothing to fade from.
            self.fade = None;
        }
        let heard = self.extract.tick();
        let play = Performance {
            velocity: self.velocity,
            pressure: self.pressure,
            slide: self.slide,
            note_on: std::mem::take(&mut self.note_on),
            fired: std::mem::take(&mut self.fired),
            ..live.play
        };
        self.brain
            .tick(&patch.mods, &play, &heard, &self.scenes[self.active].slots);
        let cx = Context {
            sample_rate: self.sr,
            note: self.note + self.tuning,
            f0: heard.hz,
            confidence: heard.confidence,
            onset: heard.onset,
            spectral: false,
        };
        for v in 0..2 {
            if v == self.active || self.fade.is_some() {
                self.voices[v].control(
                    &self.scenes[v],
                    &self.weights[v],
                    &self.brain,
                    &patch.mods,
                    &cx,
                );
            }
        }
        let moved = &self.brain.moved;
        self.mix
            .aim(plus(live.mix, moved.mix).clamp(0.0, 1.0), first);
        self.gain
            .aim(plus(live.gain, moved.gain).clamp(0.0, LOUDEST), first);
        let fall = 1.0 - SUB_BLOCK as f32 / (0.15 * self.sr);
        for l in &mut self.levels {
            *l *= fall;
        }
    }

    /// The next `n` samples of the frozen capture, in a loop.
    fn replay(&mut self, out: &mut [Stereo]) {
        let ring = &self.rings.resample;
        let len = ring.filled();
        if !ring.is_frozen() || len < 2 {
            out.fill([0.0; 2]);
            return;
        }
        // Its end fades into its beginning, which would click if they just met.
        let fade = ((SEAM * ring.sample_rate()) as usize).min(len / 4);
        let period = len - fade;
        let read = |i: usize, t: f32| {
            let (a, b) = (ring.back(len - i), ring.back(len - (i + 1).min(len - 1)));
            [0, 1].map(|c| a[c] + (b[c] - a[c]) * t)
        };
        let step = f64::from(ring.sample_rate() / self.sr);
        for out in out {
            self.play_at %= period as f64;
            let i = self.play_at as usize;
            let t = self.play_at.fract() as f32;
            *out = read(i, t);
            if i < fade {
                let (new, old) = (FRAC_PI_2 * (i as f32 + t) / fade as f32).sin_cos();
                let end = read(period + i, t);
                *out = [0, 1].map(|c| out[c] * new + end[c] * old);
            }
            self.play_at += step;
        }
    }

    /// At most the rest of the current sub-block, which begins `at` samples into the block.
    fn run(
        &mut self,
        listen: Source,
        main: &[Stereo],
        side: Option<&[Stereo]>,
        out: &mut [Stereo],
        at: usize,
        bay: &mut impl Patchbay,
    ) {
        let n = main.len();
        // A host may send anything. NaN would live in the delay lines for good.
        let clean = |x: &[Stereo]| {
            let mut b = [[0.0; 2]; SUB_BLOCK];
            for (b, x) in b.iter_mut().zip(x) {
                *b = x.map(|v| {
                    if v.is_finite() {
                        v.clamp(-64.0, 64.0)
                    } else {
                        0.0
                    }
                });
            }
            b
        };
        let silence = [[0.0; 2]; SUB_BLOCK];
        let mut main = clean(main);
        let mut side = side.map(clean);
        if let Some(more) = bay.audio(Input::Main) {
            mix_in(&mut main, &more[at..at + n]);
        }
        if let Some(more) = bay.audio(Input::Side) {
            // It counts as something connected there.
            mix_in(side.get_or_insert(silence), &more[at..at + n]);
        }
        let main = &main[..n];
        let heard = side.unwrap_or(silence);
        for i in 0..n {
            self.rings.main.push(main[i]);
            self.rings.side.push(heard[i]);
        }
        let side = side.as_ref().map_or(main, |s| &s[..n]);
        let mut replay = silence;
        self.replay(&mut replay[..n]);
        let inputs = Inputs {
            main,
            side,
            resample: &replay[..n],
        };
        self.extract.feed(match listen {
            Source::Main => main,
            Source::Sidechain => side,
            Source::Resample => inputs.resample,
        });

        let mut wet = [silence; 2];
        for v in 0..2 {
            if v != self.active && self.fade.is_none() {
                continue;
            }
            wet[v] = self.voices[v].process(&inputs);
            if !wet[v][..n].iter().flatten().all(|x| x.is_finite()) {
                let structure = *self.voices[v].structure();
                self.voices[v].load(structure);
                wet[v] = silence;
            }
        }

        let (new, old) = (self.active, self.active ^ 1);
        let mut slots = [[0.0; SUB_BLOCK]; SLOTS];
        let listens = bay.listens();
        for i in 0..n {
            let (gain_new, gain_old, t) = match &mut self.fade {
                Some(f) => {
                    f.t = (f.t + f.step).min(1.0);
                    (sin_turns(f.t * 0.25), sin_turns(0.25 - f.t * 0.25), f.t)
                }
                None => (1.0, 0.0, 1.0),
            };
            if listens {
                let mono = |v: usize, s: usize| {
                    let [l, r] = self.voices[v].outs()[s][i];
                    0.5 * (l + r)
                };
                for (s, out) in slots.iter_mut().enumerate() {
                    out[i] = mono(new, s) * gain_new;
                    if gain_old > 0.0 {
                        out[i] += mono(old, s) * gain_old;
                    }
                }
            }
            let mut dry = self.dry.tick(main[i], self.totals[new]);
            if t < 1.0 && self.totals[new] != self.totals[old] {
                let before = self.dry.peek(self.totals[old]);
                dry = [0, 1].map(|c| before[c] + (dry[c] - before[c]) * t);
            }
            let (mix, gain) = (self.mix.tick(), self.gain.tick());
            out[i] = [0, 1].map(|c| {
                let wet = wet[new][i][c] * gain_new + wet[old][i][c] * gain_old;
                (dry[c] + (wet - dry[c]) * mix) * gain
            });
            self.rings.resample.push(out[i]);
            for (l, x) in self.levels.iter_mut().zip([main[i], heard[i], out[i]]) {
                *l = l.max(x[0].abs()).max(x[1].abs());
            }
        }
        if self.fade.as_ref().is_some_and(|f| f.t >= 1.0) {
            self.fade = None;
        }
        if listens {
            let signal = |from| self.brain.signal(from)[0];
            bay.hear(at, &Heard::new(n, &slots, &signal));
        }
    }

    /// Fill in what the editor shows.
    pub fn report(&self, t: &mut Telemetry) {
        let voice = &self.voices[self.active];
        for (s, view) in t.slots.iter_mut().enumerate() {
            let (frame, on, energy) = voice.view(s);
            *view = SlotView {
                frame: *frame,
                on,
                spectral: voice.structure().latency.spectral[s],
                energy,
            };
        }
        t.features = self.extract.now();
        t.chord = self.chord;
        t.note = [self.velocity, self.pressure, self.slide];
        for m in 0..MODS {
            let i = m as u8;
            t.controls[m] = *self.brain.signal(Origin::Control(i));
            t.agitate[m] = *self.brain.signal(Origin::Agitate(i));
            t.peak[m] = *self.brain.signal(Origin::Peak(i));
        }
        t.levels = self.levels;
        t.cell = self.cell;
        t.recalls = self.recalls;
        t.progress = self
            .morph
            .as_ref()
            .map(|m| m.t)
            .or_else(|| self.fade.as_ref().map(|f| f.t));
    }
}

#[cfg(test)]
mod tests;
