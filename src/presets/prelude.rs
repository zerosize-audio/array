//! What a factory preset is written with: parts for the slots, a path through them, and what
//! moves them, all in the units of the editor.

use crate::dsp::cursor::Point;
use crate::dsp::mod_dag::{AGITATE, Connection, Dest, PEAK, Target, agitate};
use crate::dsp::scene::{SLOTS, SlotScene};
use crate::dsp::spec::{Engine, LatencyRegime, Topology};
use crate::state::Preset;

pub use crate::dsp::mod_dag::Origin::{Amp, Pressure, Slide, Velocity};
pub use crate::dsp::mod_dag::Target::{Flag, X, Y, Z};
pub use crate::dsp::mod_dag::{Origin, Trigger, peak};
pub use crate::dsp::spec::Source;
pub use crate::dsp::spec::knob::{chisel, grain, loris, reson, space, tape};

/// One preset of the menu, or of the demos.
pub struct Factory {
    pub name: &'static str,
    /// What it does, in a few words.
    pub about: &'static str,
    /// dB before the last stage's limiter and dB after it. `examples/levels.rs` finds them: a
    /// preset is about as loud as what goes in, and does not drive the limiter.
    pub trim: (f32, f32),
    make: fn() -> Preset,
}

impl Factory {
    #[must_use]
    pub const fn new(
        name: &'static str,
        about: &'static str,
        trim: (f32, f32),
        make: fn() -> Preset,
    ) -> Self {
        Self {
            name,
            about,
            trim,
            make,
        }
    }

    #[must_use]
    pub fn make(&self) -> Preset {
        let mut p = (self.make)();
        self.name.clone_into(&mut p.name);
        trim(&mut p, self.trim.0);
        let gain = crate::params::GAIN.map;
        p.gain = gain.norm(gain.value(p.gain) * linear(self.trim.1));
        p
    }
}

fn linear(db: f32) -> f32 {
    10.0_f32.powf(db / 20.0)
}

/// Turn what the last limiter hears up or down by `db`, with the cursors of the last slot that
/// everything goes through. That is none that folds, because its level is its sound, and none
/// that a formula sets the level of. In a loop it is the first slot, because the others decide
/// how long it rings. What is more than the cursors can give comes from the slots before.
pub fn trim(p: &mut Preset, db: f32) {
    let is_set = std::array::from_fn::<_, SLOTS, _>(|s| {
        p.mods.expression(Dest::slot(s, Target::Z)).is_some()
    });
    let scenes = std::iter::once(&mut p.scene).chain(p.grid.iter_mut().flatten().map(|s| &mut **s));
    for scene in scenes {
        let is_loop = scene.topology == Topology::FeedbackLoop;
        let mut left = db;
        for (i, s) in scene.slots.iter_mut().enumerate().rev() {
            let folds = s.engine == Engine::Space && s.knobs[space::FOLD] > 0.0;
            let passes = i > 0 && s.mix < 1.0;
            if !s.on || folds || passes || is_set[i] || (is_loop && i > 0) {
                continue;
            }
            let gain = s.engine.axes()[2].map;
            let count = s.bank.active_count;
            let own = &mut s.bank.z.0[..count];
            let most = own.iter().fold(0.0_f32, |m, z| m.max(gain.value(*z)));
            let step = left.min(20.0 * (gain.value(1.0) / most.max(1e-3)).log10());
            for z in own {
                *z = gain.norm(gain.value(*z) * linear(step));
            }
            left -= step;
            if left <= 0.01 {
                break;
            }
        }
    }
}

/// The frequency of a MIDI note.
pub fn hz(note: f32) -> f32 {
    440.0 * ((note - 69.0) / 12.0).exp2()
}

/// Cursors on MIDI notes, all with the same Y.
pub fn notes(notes: &[f32], y: f32) -> Vec<[f32; 3]> {
    notes.iter().map(|&n| [hz(n), y, 1.0]).collect()
}

/// `n` cursors, each from its number.
pub fn each(n: usize, cursor: impl Fn(f32) -> [f32; 3]) -> Vec<[f32; 3]> {
    (0..n).map(|i| cursor(i as f32)).collect()
}

/// A slot on its way into a preset.
pub struct Part(pub SlotScene);

/// Cursors in the units of the axes.
fn part(engine: Engine, cursors: impl IntoIterator<Item = [f32; 3]>) -> Part {
    let [x, y, z] = engine.axes();
    let bank: Vec<_> = cursors
        .into_iter()
        .map(|p| Point {
            x: x.map.norm(p[0]),
            y: y.map.norm(p[1]),
            z: z.map.norm(p[2]),
            flag: false,
        })
        .collect();
    Part(SlotScene {
        bank: bank.into(),
        ..SlotScene::new(engine)
    })
}

macro_rules! engines {
    ($($name:ident $engine:ident,)*) => {$(
        pub fn $name(cursors: impl IntoIterator<Item = [f32; 3]>) -> Part {
            part(Engine::$engine, cursors)
        }
    )*};
}
engines! {
    chisel Chisel,
    reson Reson,
    loris Loris,
    grain Grain,
    taps Tape,
    space Space,
}

/// The highest treble that a worn tape loses.
const BRIGHT: f32 = 12_000.0;

/// Taps of a worn tape: each has some of a wide band around its cutoff and some of everything.
/// If they are all bright, there is no filter.
pub fn tape(cursors: impl IntoIterator<Item = [f32; 3]>) -> Part {
    let cursors: Vec<_> = cursors.into_iter().collect();
    let q = if cursors.iter().all(|p| p[1] >= BRIGHT) {
        0.0
    } else {
        0.35
    };
    taps(cursors.into_iter().map(|[x, y, z]| [x, y / 2.5, z])).set(tape::Q, q)
}

/// A clean last stage: two places in a room, so many metres away. What comes from there is
/// mono, so half of the sound goes past it.
pub fn room(near: f32, far: f32) -> Part {
    space([[near, -65.0, 1.4], [far, 65.0, 1.4]]).mix(50.0)
}

/// An empty place.
pub fn none() -> Part {
    Part(SlotScene {
        on: false,
        ..SlotScene::new(Engine::Tape)
    })
}

impl Part {
    /// A knob, in its unit.
    pub fn set(mut self, knob: usize, value: f32) -> Self {
        self.0.knobs[knob] = self.0.engine.knobs()[knob].map.norm(value);
        self
    }

    /// How far the cursors are apart, in percent: at 100 each has a side to itself. That is
    /// SPREAD the other way round, which is how much of its other side a cursor has.
    pub fn wide(mut self, apart: f32) -> Self {
        self.0.spread = 1.0 - apart / 100.0;
        self
    }

    /// Percent.
    pub fn mix(mut self, mix: f32) -> Self {
        self.0.mix = mix / 100.0;
        self
    }

    pub fn hears(mut self, source: Source) -> Self {
        self.0.source = source;
        self
    }
}

impl From<usize> for Target {
    fn from(knob: usize) -> Self {
        Self::Knob(knob as u8)
    }
}

/// Something of slot A.
pub fn a(what: impl Into<Target>) -> Dest {
    Dest::slot(0, what.into())
}

/// Something of slot B.
pub fn b(what: impl Into<Target>) -> Dest {
    Dest::slot(1, what.into())
}

/// Something of slot C.
pub fn c(what: impl Into<Target>) -> Dest {
    Dest::slot(2, what.into())
}

pub struct Build(Preset);

fn path(topology: Topology, parts: [Part; SLOTS]) -> Build {
    let mut p = Preset::default();
    (p.scene.topology, p.scene.slots) = (topology, parts.map(|p| p.0));
    Build(p)
}

/// One after another.
pub fn serial(parts: [Part; SLOTS]) -> Build {
    path(Topology::Serial, parts)
}

/// A beside B, both into C.
pub fn parallel(parts: [Part; SLOTS]) -> Build {
    path(Topology::ParallelMerge, parts)
}

/// A, B, C and back to A, by so many percent.
pub fn around(feedback: f32, parts: [Part; SLOTS]) -> Build {
    let mut p = path(Topology::FeedbackLoop, parts);
    p.0.scene.feedback = feedback / 100.0;
    p.0.scene.slots[2].mix = 1.0;
    p
}

impl Build {
    /// Percent.
    pub fn mix(mut self, mix: f32) -> Self {
        self.0.mix = mix / 100.0;
        self
    }

    /// Let slots work on the spectrum.
    pub fn spectral(mut self) -> Self {
        self.0.regime = LatencyRegime::Spectral;
        self
    }

    /// Take level, onsets and pitch from the sidechain.
    pub fn follow_side(mut self) -> Self {
        self.0.listen = Source::Sidechain;
        self
    }

    pub fn wire(mut self, from: Origin, to: Dest, amount: f32) -> Self {
        self.0
            .mods
            .connections
            .push(Connection { from, to, amount });
        self
    }

    /// MACRO 1 moves this by a share of its range.
    pub fn m1(self, to: Dest, amount: f32) -> Self {
        self.wire(Origin::Control(0), to, amount)
    }

    /// AGITATE `i` walks at random, `hz` steps a second, each cursor its own way.
    pub fn drift(self, i: u8, hz: f32, to: Dest, amount: f32) -> Self {
        self.drift_only(i, hz).wire(Origin::Agitate(i), to, amount)
    }

    /// The same, for formulas to use.
    pub fn drift_only(mut self, i: u8, hz: f32) -> Self {
        let knobs = &mut self.0.mods.agitate[usize::from(i)].knobs;
        knobs[agitate::FREQ] = AGITATE[agitate::FREQ].map.norm(hz);
        self
    }

    /// AGITATE `i` swings evenly, `hz` times a second, all cursors together.
    pub fn swing(self, i: u8, hz: f32, to: Dest, amount: f32) -> Self {
        self.swing_only(i, hz).wire(Origin::Agitate(i), to, amount)
    }

    /// The same, for formulas to use.
    pub fn swing_only(mut self, i: u8, hz: f32) -> Self {
        let own = &mut self.0.mods.agitate[usize::from(i)];
        own.knobs[agitate::CYCLIC] = 1.0;
        own.poly = false;
        self.drift_only(i, hz)
    }

    /// PEAK `i` rises and falls within `seconds` when `on` happens.
    pub fn hit(mut self, i: u8, on: Trigger, seconds: f32, to: Dest, amount: f32) -> Self {
        let own = &mut self.0.mods.peak[usize::from(i)];
        own.trigger = on;
        own.knobs[peak::TIME] = PEAK[peak::TIME].map.norm(seconds);
        self.wire(Origin::Peak(i), to, amount)
    }

    /// A knob of PEAK `i`, in its unit.
    pub fn peak(mut self, i: usize, knob: usize, value: f32) -> Self {
        self.0.mods.peak[i].knobs[knob] = PEAK[knob].map.norm(value);
        self
    }

    pub fn formula(mut self, to: Dest, text: &str) -> Self {
        self.0.mods.set_expression(to, Some(text.to_owned()));
        self
    }

    pub fn done(self) -> Preset {
        self.0
    }
}
