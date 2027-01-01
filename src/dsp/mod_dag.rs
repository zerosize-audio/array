//! The modulation graph: EXTRACT, then CONTROL 1-4, AGITATE 1-4, PEAK 1-4, then the slots.
//!
//! Everything runs once per sub-block, on sixteen lanes. A modulator may drive any that comes
//! later in that order, so there are no loops to resolve. A connection adds to its destination,
//! and the same modulator may be connected to it several times: each copy then reads the lanes
//! shifted by five, so the copies are independent and their sum tends to a bell curve.

use serde::{Deserialize, Serialize};

use super::cursor::{Lanes, MAX_CURSORS, MAX_TAPS, Rng, SUB_BLOCK, SimdLanes, TapLanes};
use super::engines::Frame;
use super::expr_vm::{AUTOS, Memory, Place, Program, Var, Vars};
use super::extract::Features;
use super::filter::one_pole;
use super::patchbay::{Offsets, plus};
use super::scene::{SLOTS, SlotScene};
use super::spec::{Engine, KNOBS, Map, Spec};

/// Modulators of each kind.
pub const MODS: usize = 4;
pub const MAX_CONNECTIONS: usize = 64;
pub const MAX_PROGRAMS: usize = 32;
/// Lanes that copies of one connection are apart. Coprime to 16, so 16 copies all differ.
const COPY_SHIFT: usize = 5;

const fn percent(name: &'static str, default: f32) -> Spec {
    Spec {
        name,
        map: Map::Lin {
            lo: 0.0,
            hi: 100.0,
            unit: "%",
        },
        default,
    }
}

const fn bipolar(name: &'static str, default: f32) -> Spec {
    Spec {
        name,
        map: Map::Lin {
            lo: -100.0,
            hi: 100.0,
            unit: "%",
        },
        default,
    }
}

const fn cubic_seconds(name: &'static str, max: f32, default: f32) -> Spec {
    Spec {
        name,
        map: Map::Pow {
            max,
            exp: 3.0,
            unit: "s",
        },
        default,
    }
}

pub mod agitate {
    pub const FREQ: usize = 0;
    pub const EASE: usize = 1;
    pub const SLANT: usize = 2;
    pub const CYCLIC: usize = 3;
    pub const JITTER: usize = 4;
    /// Not a knob: the RUNNING switch.
    pub const RUNNING: usize = 5;
}

pub mod peak {
    pub const TIME: usize = 0;
    pub const SLANT: usize = 1;
    pub const EASE: usize = 2;
    pub const DELAY: usize = 3;
    pub const REPEAT: usize = 4;
    pub const CHANCE: usize = 5;
}

pub mod control {
    pub const VALUE: usize = 0;
    pub const SMOOTH: usize = 1;
    pub const DELAY: usize = 2;
    pub const LOOP: usize = 3;
}

pub static AGITATE: [Spec; 5] = [
    Spec {
        name: "FREQ",
        map: Map::Pow {
            max: 40.0,
            exp: 3.0,
            unit: "Hz",
        },
        default: 0.25,
    },
    bipolar("EASE", 0.5),
    bipolar("SLANT", 0.5),
    percent("CYCLIC", 0.0),
    percent("JITTER", 0.0),
];

pub static PEAK: [Spec; 6] = [
    Spec {
        name: "TIME",
        map: Map::Exp {
            lo: 0.005,
            hi: 10.0,
            unit: "s",
        },
        default: 0.5,
    },
    percent("SLANT", 0.1),
    bipolar("EASE", 0.5),
    Spec {
        name: "DELAY",
        map: Map::Pow {
            max: 2.0,
            exp: 2.0,
            unit: "s",
        },
        default: 0.0,
    },
    Spec {
        name: "REPEAT",
        map: Map::Steps(&[
            "1", "2", "3", "4", "5", "6", "7", "8", "9", "10", "11", "12", "13", "14", "15", "16",
        ]),
        default: 0.0,
    },
    percent("CHANCE", 1.0),
];

pub static CONTROL: [Spec; 4] = [
    percent("VALUE", 0.0),
    cubic_seconds("SMOOTH", 10.0, 0.15),
    cubic_seconds("DELAY", 4.0, 0.0),
    percent("LOOP", 0.0),
];

/// A signal the graph can route.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    Amp,
    Flux,
    F0,
    Conf,
    Bright,
    Velocity,
    Pressure,
    Slide,
    Control(u8),
    Agitate(u8),
    Peak(u8),
}

impl Origin {
    pub const FEATURES: [Self; 8] = [
        Self::Amp,
        Self::Flux,
        Self::F0,
        Self::Conf,
        Self::Bright,
        Self::Velocity,
        Self::Pressure,
        Self::Slide,
    ];

    #[must_use]
    pub fn var(self) -> Var {
        let within = |i: u8| usize::from(i) % MODS;
        match self {
            Self::Amp => Var::AMP,
            Self::Flux => Var::FLUX,
            Self::F0 => Var::F0,
            Self::Conf => Var::CONF,
            Self::Bright => Var::BRIGHT,
            Self::Velocity => Var::VEL,
            Self::Pressure => Var::PRESS,
            Self::Slide => Var::SLIDE,
            Self::Control(i) => Var::control(within(i)),
            Self::Agitate(i) => Var::agitate(within(i)),
            Self::Peak(i) => Var::peak(within(i)),
        }
    }

    #[must_use]
    pub fn label(self) -> String {
        match self {
            Self::Amp => "AMP".into(),
            Self::Flux => "FLUX".into(),
            Self::F0 => "F0".into(),
            Self::Conf => "CONF".into(),
            Self::Bright => "BRIGHT".into(),
            Self::Velocity => "VEL".into(),
            Self::Pressure => "PRESS".into(),
            Self::Slide => "SLIDE".into(),
            Self::Control(i) => format!("MACRO {}", i + 1),
            Self::Agitate(i) => format!("AGITATE {}", i + 1),
            Self::Peak(i) => format!("PEAK {}", i + 1),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Target {
    X,
    Y,
    Z,
    /// FREEZE, on engines that have it.
    Flag,
    Knob(u8),
    Mix,
    Spread,
    /// The slot's ON switch.
    On,
}

/// Where a modulation, an automation lane or an expression goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Dest {
    Slot {
        slot: u8,
        target: Target,
        /// One cursor alone; all of them if absent.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        lane: Option<u8>,
    },
    Control {
        index: u8,
        param: u8,
    },
    Agitate {
        index: u8,
        param: u8,
    },
    Peak {
        index: u8,
        param: u8,
    },
}

impl Dest {
    #[must_use]
    pub const fn slot(slot: usize, target: Target) -> Self {
        Self::Slot {
            slot: slot as u8,
            target,
            lane: None,
        }
    }

    /// Its place in the order of evaluation; slots come last.
    #[must_use]
    pub fn rank(self) -> u8 {
        match self {
            Self::Control { index, .. } => Var::control(index.into()).rank(),
            Self::Agitate { index, .. } => Var::agitate(index.into()).rank(),
            Self::Peak { index, .. } => Var::peak(index.into()).rank(),
            Self::Slot { .. } => u8::MAX,
        }
    }

    /// Whether the place exists. A stored patch may come from anywhere.
    #[must_use]
    pub fn is_valid(self) -> bool {
        let within = |i: u8, n: usize| usize::from(i) < n;
        match self {
            Self::Slot { slot, target, lane } => {
                within(slot, SLOTS)
                    && lane.is_none_or(|l| within(l, MAX_TAPS))
                    && !matches!(target, Target::Knob(k) if !within(k, KNOBS))
            }
            Self::Control { index, param } => within(index, MODS) && within(param, CONTROL.len()),
            Self::Agitate { index, param } => {
                within(index, MODS) && within(param, AGITATE.len() + 1)
            }
            Self::Peak { index, param } => within(index, MODS) && within(param, PEAK.len()),
        }
    }

    /// Whether `from` may drive it: only what is computed before it.
    #[must_use]
    pub fn accepts(self, from: Origin) -> bool {
        self.is_valid() && from.var().rank() < self.rank()
    }

    /// Whether `program` may set it.
    #[must_use]
    pub fn accepts_program(self, program: &Program) -> bool {
        self.is_valid() && program.rank() < self.rank()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Connection {
    pub from: Origin,
    pub to: Dest,
    /// -1..=1 of the destination's range.
    pub amount: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AgitateParams {
    pub knobs: [f32; AGITATE.len()],
    pub running: bool,
    /// Every cursor gets its own walk.
    pub poly: bool,
}

impl Default for AgitateParams {
    fn default() -> Self {
        Self {
            knobs: std::array::from_fn(|k| AGITATE[k].default),
            running: true,
            poly: true,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Trigger {
    /// Only the TRIG button (which always works).
    Manual,
    Midi,
    /// Each lane when the AGITATE's lane crosses zero upward.
    Agitate(u8),
    /// EXTRACT's onsets.
    #[default]
    Flux,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PeakParams {
    pub knobs: [f32; PEAK.len()],
    pub trigger: Trigger,
    pub looped: bool,
    pub poly: bool,
}

impl Default for PeakParams {
    fn default() -> Self {
        Self {
            knobs: std::array::from_fn(|k| PEAK[k].default),
            trigger: Trigger::default(),
            looped: false,
            poly: false,
        }
    }
}

/// The modulation part of a patch, as the audio thread uses it. Everything in it is valid:
/// build it with [`ModPatch::connect`] and its siblings.
#[derive(Clone, Copy, Debug)]
pub struct ModPatch {
    pub agitate: [AgitateParams; MODS],
    pub peak: [PeakParams; MODS],
    /// Every cursor gets its own delay of the control.
    pub control_poly: [bool; MODS],
    connections: [Option<Wire>; MAX_CONNECTIONS],
    autos: [Option<Dest>; AUTOS],
    programs: [Option<(Dest, Program)>; MAX_PROGRAMS],
}

#[derive(Clone, Copy, Debug)]
struct Wire {
    from: Origin,
    to: Dest,
    amount: f32,
    /// Which copy of the same connection this is.
    copy: u8,
}

impl Default for ModPatch {
    fn default() -> Self {
        Self {
            agitate: [AgitateParams::default(); MODS],
            peak: [PeakParams::default(); MODS],
            control_poly: [false; MODS],
            connections: [None; MAX_CONNECTIONS],
            autos: [None; AUTOS],
            programs: [None; MAX_PROGRAMS],
        }
    }
}

impl ModPatch {
    /// The destinations programs set, in the order they were added.
    pub fn computed(&self) -> impl Iterator<Item = Dest> + '_ {
        self.programs.iter().flatten().map(|p| p.0)
    }

    /// Add a connection. `false` if it would close a loop or there is no room.
    pub fn connect(&mut self, c: Connection) -> bool {
        if !c.to.accepts(c.from) || !c.amount.is_finite() {
            return false;
        }
        let copy = self
            .connections
            .iter()
            .flatten()
            .filter(|w| w.from == c.from && w.to == c.to)
            .count() as u8;
        let Some(free) = self.connections.iter_mut().find(|w| w.is_none()) else {
            return false;
        };
        *free = Some(Wire {
            from: c.from,
            to: c.to,
            amount: c.amount.clamp(-1.0, 1.0),
            copy,
        });
        true
    }

    /// Let host automation lane `k` set `to`.
    pub fn automate(&mut self, k: usize, to: Dest) -> bool {
        let ok = to.is_valid() && k < AUTOS;
        if ok {
            self.autos[k] = Some(to);
        }
        ok
    }

    /// Let `program` set `to`.
    pub fn compute(&mut self, to: Dest, program: Program) -> bool {
        let free = self.programs.iter_mut().find(|p| p.is_none());
        match free {
            Some(slot) if to.accepts_program(&program) => {
                *slot = Some((to, program));
                true
            }
            _ => false,
        }
    }
}

/// What the player and the host are doing now.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Performance {
    /// VALUE, SMOOTH, DELAY and LOOP of M1 to M4, normalised.
    pub controls: [[f32; CONTROL.len()]; MODS],
    pub autos: [f32; AUTOS],
    pub velocity: f32,
    pub pressure: f32,
    pub slide: f32,
    /// A note began since the last tick.
    pub note_on: bool,
    /// TRIG was pressed since the last tick.
    pub fired: [bool; MODS],
}

impl Default for Performance {
    fn default() -> Self {
        Self {
            controls: std::array::from_fn(|_| std::array::from_fn(|k| CONTROL[k].default)),
            autos: [0.0; AUTOS],
            velocity: 0.0,
            pressure: 0.0,
            slide: 0.0,
            note_on: false,
            fired: [false; MODS],
        }
    }
}

/// One bit for each parameter of a modulator, and none for those of slots.
fn bit(to: Dest) -> u128 {
    let (kind, index, param) = match to {
        Dest::Slot { .. } => return 0,
        Dest::Control { index, param } => (0, index, param),
        Dest::Agitate { index, param } => (1, index, param),
        Dest::Peak { index, param } => (2, index, param),
    };
    const { assert!(MODS == 4 && CONTROL.len() <= 8 && agitate::RUNNING < 8 && PEAK.len() <= 8) };
    1 << (kind * 32 + (index % 4) * 8 + param % 8)
}

/// Bends 0..=1 by `ease` -1..=1: late at -1, straight at 0, at once at 1.
fn bend(t: f32, ease: f32) -> f32 {
    if ease == 0.0 {
        return t;
    }
    if ease >= 0.999 {
        return 1.0;
    }
    if ease <= -0.999 {
        return if t >= 1.0 { 1.0 } else { 0.0 };
    }
    let power = 1.0 / (1.0 - ease.abs()).powi(2);
    if ease >= 0.0 {
        1.0 - (1.0 - t).powf(power)
    } else {
        t.powf(power)
    }
}

/// A walk between random targets.
#[derive(Clone, Copy, Debug)]
struct Walk {
    phase: f32,
    from: f32,
    to: f32,
    /// This step's speed, for Jitter.
    pace: f32,
    now: f32,
    step: usize,
    memory: [f32; 16],
    rng: Rng,
}

impl Walk {
    fn new(seed: u32) -> Self {
        let mut rng = Rng::new(seed);
        let memory = std::array::from_fn(|_| rng.bipolar());
        Self {
            // Staggered, so the lanes do not turn together.
            phase: rng.unit(),
            from: rng.bipolar(),
            to: memory[0],
            pace: 1.0,
            now: 0.0,
            step: 0,
            memory,
            rng,
        }
    }

    /// Advance by `turns` of the frequency; `true` when crossing zero upward.
    fn tick(&mut self, turns: f32, k: &[f32; AGITATE.len()]) -> bool {
        self.phase += turns * self.pace;
        // At most a few steps per tick: 40 Hz with full jitter is 0.2 turns.
        if self.phase >= 1.0 {
            self.phase = self.phase.fract();
            self.from = self.to;
            self.step = (self.step + 1) % 16;
            // CYCLIC is the chance that a step of the pattern stays as it was.
            if self.rng.unit() >= k[agitate::CYCLIC] {
                self.memory[self.step] = self.rng.bipolar();
            }
            self.to = self.memory[self.step];
            self.pace = (2.0 * k[agitate::JITTER] * self.rng.bipolar()).exp2();
        }
        // SLANT shortens the way up or the way down.
        let share = if self.to > self.from {
            2.0 * k[agitate::SLANT]
        } else {
            2.0 * (1.0 - k[agitate::SLANT])
        };
        let t = (self.phase / share.clamp(0.01, 1.0)).min(1.0);
        let t = bend(t, k[agitate::EASE] * 2.0 - 1.0);
        let eased = 0.5 - 0.5 * (std::f32::consts::PI * t).cos();
        let last = std::mem::replace(&mut self.now, self.from + (self.to - self.from) * eased);
        last < 0.0 && self.now >= 0.0
    }
}

/// One lane of an envelope.
#[derive(Clone, Copy, Debug, Default)]
struct Hump {
    /// Seconds until it starts.
    wait: f32,
    /// Position in the current repeat; `None` when at rest.
    phase: Option<f32>,
    left: u32,
}

impl Hump {
    fn fire(&mut self, k: &[f32; PEAK.len()]) {
        self.wait = PEAK[peak::DELAY].map.value(k[peak::DELAY]);
        self.phase = Some(0.0);
        self.left = PEAK[peak::REPEAT].map.step(k[peak::REPEAT]) as u32;
    }

    fn tick(&mut self, dt: f32, k: &[f32; PEAK.len()], looped: bool) -> f32 {
        let Some(phase) = &mut self.phase else {
            return 0.0;
        };
        if self.wait > 0.0 {
            self.wait -= dt;
            return 0.0;
        }
        let at = *phase;
        *phase += dt / PEAK[peak::TIME].map.value(k[peak::TIME]);
        if *phase >= 1.0 {
            if looped || self.left > 0 {
                self.left = self.left.saturating_sub(1);
                *phase = phase.fract();
            } else {
                self.phase = None;
            }
        }
        // SLANT is where the top is: 0 starts there, 1 ends there.
        let slant = k[peak::SLANT];
        let ease = k[peak::EASE] * 2.0 - 1.0;
        if at < slant {
            bend(at / slant, ease)
        } else {
            // The fall is the rise in reverse, so EASE keeps it fat or thin on both sides.
            bend((1.0 - at) / (1.0 - slant).max(1e-3), ease)
        }
    }
}

/// A macro with its memory.
struct Follower {
    smooth: f32,
    /// One value per tick, four seconds long.
    past: Box<[f32]>,
    at: usize,
    primed: bool,
}

impl Follower {
    /// The memory `ticks` ago, 0 being the newest value.
    fn back(&self, ticks: f32) -> f32 {
        let len = self.past.len();
        let whole = (ticks as usize).min(len - 2);
        let at = |d: usize| self.past[(self.at + len - d) % len];
        let a = at(whole);
        a + (at(whole + 1) - a) * (ticks - whole as f32).clamp(0.0, 1.0)
    }

    fn tick(&mut self, k: &[f32; CONTROL.len()], poly: bool, rate: f32) -> SimdLanes {
        if !self.primed {
            self.primed = true;
            self.smooth = k[control::VALUE];
            self.past.fill(self.smooth);
        }
        let smooth = CONTROL[control::SMOOTH].map.value(k[control::SMOOTH]);
        self.smooth += (k[control::VALUE] - self.smooth) * one_pole(smooth, rate);
        let len = self.past.len();
        let delay = CONTROL[control::DELAY].map.value(k[control::DELAY]) * rate;
        // LOOP feeds the memory with itself: a gesture as long as DELAY repeats.
        let heard = self.back((delay - 1.0).max(0.0));
        let next = if delay < 1.0 {
            self.smooth
        } else {
            self.smooth + (heard - self.smooth) * k[control::LOOP]
        };
        self.at = (self.at + 1) % len;
        self.past[self.at] = next;
        if poly {
            SimdLanes::from_fn(|i| self.back(delay * (i + 1) as f32 / MAX_CURSORS as f32))
        } else {
            SimdLanes::splat(self.back(delay))
        }
    }
}

/// The running graph.
pub struct Brain {
    sr: f32,
    vars: Vars,
    walks: [[Walk; MAX_CURSORS]; MODS],
    crossed: [[bool; MAX_CURSORS]; MODS],
    humps: [[Hump; MAX_CURSORS]; MODS],
    chance: Rng,
    followers: [Follower; MODS],
    memory: Box<[Memory]>,
    /// Results of the programs, for lanes 0 to 15 and 16 to 31.
    results: [[SimdLanes; 2]; MAX_PROGRAMS],
    autos: [f32; AUTOS],
    /// The parameters of modulators that anything is connected to or sets, as [`bit`]s.
    touched: u128,
    /// What others add, from now on.
    pub moved: Offsets,
    /// Whether they add anything at all.
    pub is_moved: bool,
}

impl Brain {
    #[must_use]
    pub fn new(sr: f32) -> Self {
        let ticks = (4.0 * sr) as usize / SUB_BLOCK + 4;
        let mut brain = Self {
            sr,
            vars: Vars::default(),
            walks: [[Walk::new(0); MAX_CURSORS]; MODS],
            crossed: [[false; MAX_CURSORS]; MODS],
            humps: [[Hump::default(); MAX_CURSORS]; MODS],
            chance: Rng::new(0),
            followers: [(); MODS].map(|()| Follower {
                smooth: 0.0,
                past: vec![0.0; ticks].into_boxed_slice(),
                at: 0,
                primed: false,
            }),
            memory: vec![Memory::default(); MAX_PROGRAMS].into_boxed_slice(),
            results: [[SimdLanes::ZERO; 2]; MAX_PROGRAMS],
            autos: [0.0; AUTOS],
            touched: 0,
            moved: Offsets::default(),
            is_moved: false,
        };
        brain.reset();
        brain
    }

    /// Start over with the same random walks: a bounce repeats exactly.
    pub fn reset(&mut self) {
        for (m, walks) in self.walks.iter_mut().enumerate() {
            for (i, w) in walks.iter_mut().enumerate() {
                *w = Walk::new((m * MAX_CURSORS + i) as u32);
            }
        }
        self.crossed = [[false; MAX_CURSORS]; MODS];
        self.humps = [[Hump::default(); MAX_CURSORS]; MODS];
        self.chance = Rng::new(4711);
        for f in &mut self.followers {
            f.primed = false;
        }
        self.memory.fill(Memory::default());
        self.vars = Vars::default();
    }

    /// The value of every signal, for the editor's meters.
    #[must_use]
    pub fn signal(&self, from: Origin) -> &SimdLanes {
        self.vars.get(from.var())
    }

    /// What automation or an expression sets `to` to, if either does.
    fn held(&self, patch: &ModPatch, to: Dest) -> Option<f32> {
        if self.touched & bit(to) == 0 {
            return None;
        }
        let program = patch
            .programs
            .iter()
            .position(|p| p.is_some_and(|p| p.0 == to));
        let auto = || patch.autos.iter().position(|d| *d == Some(to));
        program
            .map(|k| self.results[k][0][0])
            .or_else(|| auto().map(|k| self.autos[k]))
    }

    /// The sum of what is connected to a modulator's parameter.
    fn moved(&self, patch: &ModPatch, to: Dest) -> f32 {
        if self.touched & bit(to) == 0 {
            return 0.0;
        }
        patch
            .connections
            .iter()
            .flatten()
            .filter(|w| w.to == to)
            .map(|w| {
                let lane = usize::from(w.copy) * COPY_SHIFT % MAX_CURSORS;
                w.amount * self.vars.get(w.from.var())[lane]
            })
            .sum()
    }

    /// A modulator parameter with automation, expression and modulation applied.
    fn param(&self, patch: &ModPatch, to: Dest, base: f32, others: f32) -> f32 {
        let own = self.held(patch, to).unwrap_or(base) + self.moved(patch, to);
        plus(own, others).clamp(0.0, 1.0)
    }

    /// A switch: a positive sum of modulation flips it.
    fn switch(&self, patch: &ModPatch, to: Dest, base: bool) -> bool {
        self.held(patch, to).map_or(base, |v| v > 0.5) ^ (self.moved(patch, to) > 0.0)
    }

    /// Run the programs that set parameters of the modulator at `rank`.
    fn programs_at(&mut self, patch: &ModPatch, rank: u8, f0: f32) {
        for (k, entry) in patch.programs.iter().enumerate() {
            if let Some((to, program)) = entry
                && to.rank() == rank
            {
                let place = Place {
                    bank: 0,
                    count: MAX_CURSORS,
                    track: f0,
                    sample_rate: self.sr,
                };
                self.results[k][0] = program.run(&self.vars, &mut self.memory[k], &place);
            }
        }
    }

    /// Advance the whole graph by one sub-block. `slots` are what is on now.
    pub fn tick(
        &mut self,
        patch: &ModPatch,
        play: &Performance,
        heard: &Features,
        slots: &[SlotScene; SLOTS],
    ) {
        let rate = self.sr / SUB_BLOCK as f32;
        let dt = rate.recip();
        let f0 = heard.pitch();
        self.autos = play.autos;
        self.touched = patch
            .connections
            .iter()
            .flatten()
            .map(|w| w.to)
            .chain(patch.programs.iter().flatten().map(|p| p.0))
            .chain(patch.autos.iter().copied().flatten())
            .fold(0, |all, to| all | bit(to));
        for (var, v) in [
            (Var::AMP, heard.amp),
            (Var::FLUX, heard.flux),
            (Var::F0, f0),
            (Var::CONF, heard.confidence),
            (Var::BRIGHT, heard.bright),
            (Var::VEL, play.velocity),
            (Var::PRESS, play.pressure),
            (Var::SLIDE, play.slide),
        ] {
            self.vars.set(var, SimdLanes::splat(v));
        }
        for (k, v) in play.autos.iter().enumerate() {
            self.vars.set(Var::auto(k), SimdLanes::splat(*v));
        }

        for m in 0..MODS {
            let index = m as u8;
            self.programs_at(patch, Var::control(m).rank(), f0);
            let k = std::array::from_fn(|p| {
                let to = Dest::Control {
                    index,
                    param: p as u8,
                };
                self.param(patch, to, play.controls[m][p], self.moved.controls[m][p])
            });
            let lanes = self.followers[m].tick(&k, patch.control_poly[m], rate);
            self.vars.set(Var::control(m), lanes);
        }
        for m in 0..MODS {
            self.programs_at(patch, Var::agitate(m).rank(), f0);
            self.agitate(patch, m, dt);
        }
        for m in 0..MODS {
            self.programs_at(patch, Var::peak(m).rank(), f0);
            self.peak(patch, m, play, heard, dt);
        }
        for (k, entry) in patch.programs.iter().enumerate() {
            let Some((Dest::Slot { slot, target, .. }, program)) = entry else {
                continue;
            };
            let s = &slots[usize::from(*slot)];
            let pitch_axis = s.engine.x_is_pitch() && *target == Target::X;
            let place = |bank| Place {
                bank,
                count: s.count(),
                track: if pitch_axis {
                    s.engine.axes()[0].map.norm(heard.hz)
                } else {
                    f0
                },
                sample_rate: self.sr,
            };
            self.results[k][0] = program.run(&self.vars, &mut self.memory[k], &place(0));
            if s.count() > MAX_CURSORS {
                self.results[k][1] = program.run(&self.vars, &mut self.memory[k], &place(1));
            }
        }
    }

    fn agitate(&mut self, patch: &ModPatch, m: usize, dt: f32) {
        let p = &patch.agitate[m];
        let dest = |param: usize| Dest::Agitate {
            index: m as u8,
            param: param as u8,
        };
        let k: [f32; AGITATE.len()] = std::array::from_fn(|i| {
            self.param(patch, dest(i), p.knobs[i], self.moved.agitate[m][i])
        });
        let running = self.switch(patch, dest(agitate::RUNNING), p.running);
        let turns = if running {
            AGITATE[agitate::FREQ].map.value(k[agitate::FREQ]) * dt
        } else {
            0.0
        };
        let lanes = if p.poly { MAX_CURSORS } else { 1 };
        let mut out = SimdLanes::ZERO;
        for i in 0..MAX_CURSORS {
            // Lanes that are not heard still walk: MULTIPLICITY can come back at any time.
            let crossed = self.walks[m][i].tick(turns, &k);
            self.crossed[m][i] = crossed && running;
            out[i] = self.walks[m][i % lanes].now;
        }
        if !p.poly {
            self.crossed[m] = [self.crossed[m][0]; MAX_CURSORS];
        }
        self.vars.set(Var::agitate(m), out);
    }

    fn peak(&mut self, patch: &ModPatch, m: usize, play: &Performance, heard: &Features, dt: f32) {
        let p = &patch.peak[m];
        let k: [f32; PEAK.len()] = std::array::from_fn(|i| {
            let to = Dest::Peak {
                index: m as u8,
                param: i as u8,
            };
            self.param(patch, to, p.knobs[i], self.moved.peak[m][i])
        });
        let all = play.fired[m]
            || match p.trigger {
                Trigger::Midi => play.note_on,
                Trigger::Flux => heard.onset,
                Trigger::Manual | Trigger::Agitate(_) => false,
            };
        let lanes = if p.poly { MAX_CURSORS } else { 1 };
        let mut out = SimdLanes::ZERO;
        for i in 0..lanes {
            let fires = all
                || matches!(p.trigger, Trigger::Agitate(a) if self.crossed[usize::from(a) % MODS][i]);
            if fires && self.chance.unit() < k[peak::CHANCE] {
                self.humps[m][i].fire(&k);
            }
            out[i] = self.humps[m][i].tick(dt, &k, p.looped);
        }
        for i in lanes..MAX_CURSORS {
            out[i] = out[0];
        }
        self.vars.set(Var::peak(m), out);
    }

    /// The parameters of slot `s` with everything applied. `base` holds the smoothed values;
    /// `on` comes back as the slot's switch.
    pub fn frame(&self, patch: &ModPatch, s: usize, base: &Frame, on: &mut bool) -> Frame {
        let mut f = *base;
        // Overrides first, then what adds to them.
        let mut flips = TapLanes::ZERO;
        let mut flip_on = 0.0;
        let here = |to: Dest| match to {
            Dest::Slot { slot, target, lane } if usize::from(slot) == s => Some((target, lane)),
            _ => None,
        };
        for (k, to) in patch.autos.iter().enumerate() {
            if let Some((target, lane)) = to.and_then(here) {
                let v = self.autos[k];
                set(&mut f, on, target, lane, |_| v);
            }
        }
        for (k, entry) in patch.programs.iter().enumerate() {
            if let Some((target, lane)) = entry.and_then(|(to, _)| here(to)) {
                let r = &self.results[k];
                set(&mut f, on, target, lane, |i| {
                    r[i / MAX_CURSORS][i % MAX_CURSORS]
                });
            }
        }
        for w in patch.connections.iter().flatten() {
            let Some((target, lane)) = here(w.to) else {
                continue;
            };
            let signal = self.vars.get(w.from.var());
            let shift = usize::from(w.copy) * COPY_SHIFT;
            let v = |i: usize| w.amount * signal[(i + shift) % MAX_CURSORS];
            match target {
                Target::X => add(&mut f.x, lane, v),
                Target::Y => add(&mut f.y, lane, v),
                Target::Z => add(&mut f.z, lane, v),
                Target::Flag => add(&mut flips, lane, v),
                Target::Knob(k) => add(&mut f.knobs[usize::from(k)], lane, v),
                Target::Mix => add(&mut f.mix, lane, v),
                Target::Spread => add(&mut f.spread, lane, v),
                Target::On => flip_on += v(0),
            }
        }
        let others = &self.moved.slots[s];
        for (lanes, v) in [&mut f.x, &mut f.y, &mut f.z].into_iter().zip(others.axes) {
            if v != 0.0 {
                add(lanes, None, |_| v);
            }
            lanes.clamp_unit();
        }
        let rest = others.knobs.into_iter().chain([others.mix, others.spread]);
        for (lanes, v) in f
            .knobs
            .iter_mut()
            .chain([&mut f.mix, &mut f.spread])
            .zip(rest)
        {
            if v != 0.0 {
                add(lanes, None, |_| v);
            }
            lanes.clamp_unit();
        }
        for i in 0..MAX_TAPS {
            f.flag[i] ^= flips[i] > 0.0;
        }
        *on ^= flip_on > 0.0;
        f
    }
}

fn add<const N: usize>(to: &mut Lanes<N>, lane: Option<u8>, v: impl Fn(usize) -> f32) {
    match lane {
        Some(i) => to[usize::from(i) % N] += v(i.into()),
        None => (0..N).for_each(|i| to[i] += v(i)),
    }
}

fn set(f: &mut Frame, on: &mut bool, target: Target, lane: Option<u8>, v: impl Fn(usize) -> f32) {
    fn each<const N: usize>(to: &mut Lanes<N>, lane: Option<u8>, v: impl Fn(usize) -> f32) {
        match lane {
            Some(i) => to[usize::from(i) % N] = v(i.into()),
            None => *to = Lanes::from_fn(v),
        }
    }
    match target {
        Target::X => each(&mut f.x, lane, v),
        Target::Y => each(&mut f.y, lane, v),
        Target::Z => each(&mut f.z, lane, v),
        Target::Flag => {
            for i in lane.map_or(0..MAX_TAPS, |l| usize::from(l)..usize::from(l) + 1) {
                f.flag[i] = v(i) > 0.5;
            }
        }
        Target::Knob(k) => each(&mut f.knobs[usize::from(k)], lane, v),
        Target::Mix => each(&mut f.mix, lane, v),
        Target::Spread => each(&mut f.spread, lane, v),
        Target::On => *on = v(0) > 0.5,
    }
}

/// The spec a destination is shown with, for a slot running `engine`. Switches have none.
#[must_use]
pub fn spec_of(to: Dest, engine: Engine) -> Option<&'static Spec> {
    use super::spec::{PERCENT_SPEC, SPREAD_SPEC};
    match to {
        Dest::Slot { target, .. } => match target {
            Target::X => Some(&engine.axes()[0]),
            Target::Y => Some(&engine.axes()[1]),
            Target::Z => Some(&engine.axes()[2]),
            Target::Knob(k) => engine.knobs().get(usize::from(k)),
            Target::Mix => Some(&PERCENT_SPEC),
            Target::Spread => Some(&SPREAD_SPEC),
            Target::Flag | Target::On => None,
        },
        Dest::Control { param, .. } => CONTROL.get(usize::from(param)),
        Dest::Agitate { param, .. } => AGITATE.get(usize::from(param)),
        Dest::Peak { param, .. } => PEAK.get(usize::from(param)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_parameter_of_a_modulator_has_its_own_bit() {
        let mut all = 0_u128;
        for index in 0..MODS as u8 {
            let of = |n: usize, make: fn(u8, u8) -> Dest| (0..n as u8).map(move |p| make(index, p));
            let dests = of(CONTROL.len(), |index, param| Dest::Control { index, param })
                .chain(of(agitate::RUNNING + 1, |index, param| Dest::Agitate {
                    index,
                    param,
                }))
                .chain(of(PEAK.len(), |index, param| Dest::Peak { index, param }));
            for to in dests {
                assert!(bit(to) != 0 && all & bit(to) == 0, "{to:?}");
                all |= bit(to);
            }
        }
    }
    use crate::dsp::scene::Scene;

    const SR: f32 = 48_000.0;
    const X0: Dest = Dest::slot(0, Target::X);

    struct Rig {
        brain: Brain,
        patch: ModPatch,
        play: Performance,
        heard: Features,
        slots: [SlotScene; SLOTS],
    }

    impl Rig {
        fn new() -> Self {
            Self {
                brain: Brain::new(SR),
                patch: ModPatch::default(),
                play: Performance::default(),
                heard: Features::default(),
                slots: Scene::default().slots,
            }
        }

        fn tick(&mut self) {
            self.brain
                .tick(&self.patch, &self.play, &self.heard, &self.slots);
        }

        fn frame(&self) -> (Frame, bool) {
            let base = Frame {
                lanes: 16,
                x: Lanes::splat(0.5),
                ..Frame::default()
            };
            let mut on = true;
            let f = self.brain.frame(&self.patch, 0, &base, &mut on);
            (f, on)
        }

        fn wire(&mut self, from: Origin, to: Dest, amount: f32) -> bool {
            self.patch.connect(Connection { from, to, amount })
        }

        /// The value of `from` over `seconds`.
        fn watch(&mut self, from: Origin, seconds: f32) -> Vec<SimdLanes> {
            (0..(seconds * SR) as usize / SUB_BLOCK)
                .map(|_| {
                    self.tick();
                    *self.brain.signal(from)
                })
                .collect()
        }
    }

    fn agitate_knob(p: usize) -> Dest {
        Dest::Agitate {
            index: 1,
            param: p as u8,
        }
    }

    #[test]
    fn loops_are_refused() {
        let mut r = Rig::new();
        assert!(r.wire(Origin::Agitate(0), agitate_knob(0), 0.5));
        assert!(!r.wire(Origin::Agitate(1), agitate_knob(0), 0.5));
        assert!(!r.wire(Origin::Agitate(2), agitate_knob(0), 0.5));
        assert!(!r.wire(Origin::Peak(0), agitate_knob(0), 0.5));
        assert!(r.wire(Origin::Peak(3), X0, 0.5));
        let late = Program::parse("pk1").expect("valid");
        assert!(!r.patch.compute(agitate_knob(0), late));
        assert!(!r.wire(Origin::Amp, Dest::slot(3, Target::X), 0.5));
        assert!(!r.wire(Origin::Amp, Dest::slot(0, Target::Knob(KNOBS as u8)), 0.5));
        assert!(!r.wire(Origin::Amp, X0, f32::NAN));
    }

    #[test]
    fn connections_add_up_and_stay_in_range() {
        let mut r = Rig::new();
        r.heard.amp = 0.5;
        r.wire(Origin::Amp, X0, 0.2);
        r.wire(Origin::Amp, X0, 0.2);
        r.tick();
        assert!((r.frame().0.x[9] - 0.7).abs() < 1e-6);
        for _ in 0..10 {
            r.wire(Origin::Amp, X0, 1.0);
        }
        assert_eq!(r.frame().0.x[9], 1.0);
    }

    #[test]
    fn copies_of_a_polyadic_walk_are_independent() {
        let spread = |copies: usize| {
            let mut r = Rig::new();
            r.patch.agitate[0].knobs[agitate::FREQ] = 0.8;
            for _ in 0..copies {
                r.wire(Origin::Agitate(0), X0, 0.1);
            }
            let (mut sum, mut n) = (0.0, 0);
            for _ in 0..6000 {
                r.tick();
                let x = r.frame().0.x[3] - 0.5;
                sum += x * x;
                n += 1;
            }
            (sum / n as f32).sqrt()
        };
        // Independent walks add their variances; one walk twice would double the deviation.
        let ratio = spread(4) / spread(1);
        assert!((1.6..2.4).contains(&ratio), "{ratio}");
    }

    #[test]
    fn multiplicity_off_moves_all_cursors_together() {
        let mut r = Rig::new();
        r.patch.agitate[0].poly = false;
        r.tick();
        let v = *r.brain.signal(Origin::Agitate(0));
        assert!(v.0.iter().all(|x| *x == v[0]));
        r.patch.agitate[0].poly = true;
        r.tick();
        let v = *r.brain.signal(Origin::Agitate(0));
        assert!(v.0.iter().any(|x| *x != v[0]));
    }

    #[test]
    fn cyclic_locks_a_pattern_of_sixteen() {
        let mut r = Rig::new();
        let k = &mut r.patch.agitate[0].knobs;
        k[agitate::FREQ] = AGITATE[agitate::FREQ].map.norm(15.0);
        k[agitate::CYCLIC] = 1.0;
        // 15 Hz are 100 ticks per step, so the pattern repeats after 1600.
        let v = r.watch(Origin::Agitate(0), 4.0);
        let worst = (2000..4000)
            .map(|i| (v[i][5] - v[i + 1600][5]).abs())
            .fold(0.0, f32::max);
        assert!(worst < 0.05, "{worst}");
    }

    #[test]
    fn a_stopped_agitate_stands_still_and_modulation_starts_it() {
        let mut r = Rig::new();
        r.patch.agitate[1].running = false;
        let v = r.watch(Origin::Agitate(1), 0.5);
        assert_eq!(v[3], v[700]);
        r.play.controls[0][control::VALUE] = 1.0;
        r.wire(Origin::Control(0), agitate_knob(agitate::RUNNING), 0.5);
        let v = r.watch(Origin::Agitate(1), 0.5);
        assert_ne!(v[3], v[700]);
    }

    #[test]
    fn ease_steps_or_holds() {
        assert_eq!(
            (bend(0.01, 1.0), bend(0.99, -1.0), bend(1.0, -1.0)),
            (1.0, 0.0, 1.0)
        );
        assert_eq!(bend(0.3, 0.0), 0.3);
        assert!(bend(0.3, 0.5) > 0.6 && bend(0.7, -0.5) < 0.4);
    }

    #[test]
    fn a_peak_takes_its_time_delays_and_repeats() {
        let mut r = Rig::new();
        r.patch.peak[0].trigger = Trigger::Midi;
        let k = &mut r.patch.peak[0].knobs;
        k[peak::TIME] = PEAK[peak::TIME].map.norm(0.1);
        k[peak::DELAY] = PEAK[peak::DELAY].map.norm(0.2);
        k[peak::REPEAT] = 2.0 / 15.0;
        k[peak::SLANT] = 0.5;
        r.play.note_on = true;
        r.tick();
        r.play.note_on = false;
        let v: Vec<f32> = r.watch(Origin::Peak(0), 0.8).iter().map(|l| l[0]).collect();
        let at = |s: f32| v[(s * SR) as usize / SUB_BLOCK];
        assert_eq!(at(0.15), 0.0);
        for top in [0.25, 0.35, 0.45] {
            assert!(at(top) > 0.9, "{top}: {}", at(top));
        }
        assert!(at(0.3) < 0.1 && at(0.55) == 0.0);
    }

    #[test]
    fn chance_drops_lanes() {
        let mut r = Rig::new();
        r.patch.peak[2].poly = true;
        r.patch.peak[2].knobs[peak::CHANCE] = 0.5;
        r.patch.peak[2].knobs[peak::SLANT] = 0.0;
        r.play.fired[2] = true;
        r.tick();
        let lit = r
            .brain
            .signal(Origin::Peak(2))
            .0
            .iter()
            .filter(|v| **v > 0.5)
            .count();
        assert!((3..=13).contains(&lit), "{lit}");
    }

    #[test]
    fn a_control_smooths_delays_and_loops() {
        let mut r = Rig::new();
        let c = &mut r.play.controls[1];
        c[control::SMOOTH] = 0.0;
        c[control::DELAY] = CONTROL[control::DELAY].map.norm(0.5);
        r.tick();
        r.play.controls[1][control::VALUE] = 1.0;
        let v = r.watch(Origin::Control(1), 1.0);
        assert!(v[700][0] < 0.01 && v[800][0] > 0.99);
        // Polyadic: the first cursors hear it first.
        r.patch.control_poly[1] = true;
        r.play.controls[1][control::VALUE] = 0.0;
        let v = r.watch(Origin::Control(1), 0.25);
        let end = v.last().expect("ticks");
        assert!(end[0] < 0.01 && end[15] > 0.99);
        // A pulse caught in a full loop comes back.
        r.patch.control_poly[1] = false;
        r.watch(Origin::Control(1), 1.0);
        r.play.controls[1][control::VALUE] = 1.0;
        r.watch(Origin::Control(1), 0.1);
        r.play.controls[1][control::VALUE] = 0.0;
        r.watch(Origin::Control(1), 0.05);
        r.play.controls[1][control::LOOP] = 1.0;
        let v = r.watch(Origin::Control(1), 3.0);
        let lit = v.iter().filter(|l| l[0] > 0.9).count() as f32 / v.len() as f32;
        assert!((0.15..0.25).contains(&lit), "{lit}");
    }

    #[test]
    fn switches_flip_while_the_sum_is_positive() {
        let mut r = Rig::new();
        r.wire(Origin::Control(0), Dest::slot(0, Target::Flag), 0.5);
        r.wire(Origin::Control(0), Dest::slot(0, Target::On), 0.5);
        r.tick();
        assert_eq!((r.frame().0.flag[2], r.frame().1), (false, true));
        r.play.controls[0] = [1.0, 0.0, 0.0, 0.0];
        r.tick();
        assert_eq!((r.frame().0.flag[2], r.frame().1), (true, false));
    }

    #[test]
    fn automation_and_expressions_replace_the_base() {
        let mut r = Rig::new();
        r.play.autos[63] = 0.2;
        assert!(r.patch.automate(63, X0));
        r.tick();
        assert_eq!(r.frame().0.x[4], 0.2);
        let p = Program::parse("= a64 + i * 0.01").expect("valid");
        assert!(r.patch.compute(X0, p));
        r.tick();
        assert!((r.frame().0.x[4] - 0.24).abs() < 1e-6);
        // One cursor alone, on top of it.
        let lane = Dest::Slot {
            slot: 0,
            target: Target::X,
            lane: Some(4),
        };
        r.play.velocity = 1.0;
        r.wire(Origin::Velocity, lane, 0.5);
        r.tick();
        assert!((r.frame().0.x[4] - 0.74).abs() < 1e-6);
        assert!((r.frame().0.x[5] - 0.25).abs() < 1e-6);
    }

    #[test]
    fn track_lands_on_the_pitch_of_the_axis() {
        let mut r = Rig::new();
        r.heard.hz = 440.0;
        r.patch.compute(X0, Program::parse("trk").expect("valid"));
        r.tick();
        let hz = Engine::Reson.axes()[0].map.value(r.frame().0.x[0]);
        assert!((hz - 440.0).abs() < 0.5, "{hz}");
    }
}
