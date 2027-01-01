//! Everything that Array shares, and why it does not share the rest.
//!
//! Projects store the ids, so they never change. `ids.txt` lists them. Those of
//! host parameters are the host's.

use std::sync::Arc;

use nice_plug::prelude::Params;
use serde_json::Value;
use zerosize_xmod::{DestInfo, Fold, PortId, Rate, Scope, Share, SourceInfo, Unit, ports};

use crate::dsp::mod_dag::{self, AGITATE, CONTROL, MODS, Origin, PEAK, Target};
use crate::dsp::patchbay::{Input, Offsets};
use crate::dsp::scene::SLOTS;
use crate::dsp::spec::KNOBS;
use crate::params::ArrayParams;
use crate::shared::Shared;
use crate::state::{Mods, Patch};

ports! {
    /// What the others hear. The page offers the first one first.
    pub enum Source {
        Agitate1, Agitate2, Agitate3, Agitate4,
        Peak1, Peak2, Peak3, Peak4,
        Macro1, Macro2, Macro3, Macro4,
        Amp, Flux, F0, Conf, Bright,
        Pressure, Slide,
        AOut, BOut, COut,
    }
}

/// Where the processor has a source.
#[derive(Clone, Copy, Debug)]
pub(super) enum Signal {
    Mod(Origin),
    Slot(usize),
}

impl Source {
    pub(super) const fn signal(self) -> Signal {
        match self {
            Self::Agitate1 => Signal::Mod(Origin::Agitate(0)),
            Self::Agitate2 => Signal::Mod(Origin::Agitate(1)),
            Self::Agitate3 => Signal::Mod(Origin::Agitate(2)),
            Self::Agitate4 => Signal::Mod(Origin::Agitate(3)),
            Self::Peak1 => Signal::Mod(Origin::Peak(0)),
            Self::Peak2 => Signal::Mod(Origin::Peak(1)),
            Self::Peak3 => Signal::Mod(Origin::Peak(2)),
            Self::Peak4 => Signal::Mod(Origin::Peak(3)),
            Self::Macro1 => Signal::Mod(Origin::Control(0)),
            Self::Macro2 => Signal::Mod(Origin::Control(1)),
            Self::Macro3 => Signal::Mod(Origin::Control(2)),
            Self::Macro4 => Signal::Mod(Origin::Control(3)),
            Self::Amp => Signal::Mod(Origin::Amp),
            Self::Flux => Signal::Mod(Origin::Flux),
            Self::F0 => Signal::Mod(Origin::F0),
            Self::Conf => Signal::Mod(Origin::Conf),
            Self::Bright => Signal::Mod(Origin::Bright),
            Self::Pressure => Signal::Mod(Origin::Pressure),
            Self::Slide => Signal::Mod(Origin::Slide),
            Self::AOut => Signal::Slot(0),
            Self::BOut => Signal::Slot(1),
            Self::COut => Signal::Slot(2),
        }
    }
}

const SLOT_GROUPS: [&str; SLOTS] = ["SLOT A", "SLOT B", "SLOT C"];
const MACRO_GROUPS: [&str; MODS] = ["MACRO 1", "MACRO 2", "MACRO 3", "MACRO 4"];
const AGITATE_GROUPS: [&str; MODS] = ["AGITATE 1", "AGITATE 2", "AGITATE 3", "AGITATE 4"];
const PEAK_GROUPS: [&str; MODS] = ["PEAK 1", "PEAK 2", "PEAK 3", "PEAK 4"];
const KNOB_NAMES: [&str; KNOBS] = [
    "KNOB 1", "KNOB 2", "KNOB 3", "KNOB 4", "KNOB 5", "KNOB 6", "KNOB 7", "KNOB 8", "KNOB 9",
    "KNOB 10", "KNOB 11", "KNOB 12", "KNOB 13",
];

pub(super) fn source(source: Source) -> Share<SourceInfo> {
    let info = |id, group, name, rate, bipolar| {
        Share::Shared(SourceInfo {
            id: PortId(id),
            group,
            name,
            rate,
            scope: Scope::Global,
            fold: Fold::Sum,
            glide_ms: 0.0,
            bipolar,
        })
    };
    let walk = |id, name| info(id, "AGITATE", name, Rate::Control, true);
    let hump = |id, name| info(id, "PEAK", name, Rate::Control, false);
    // The SDK sends the knobs themselves. This is what SMOOTH, DELAY and LOOP make of them.
    let gesture = |id, name| info(id, "GESTURE", name, Rate::Control, false);
    let heard = |id, name| info(id, "INPUT", name, Rate::Control, false);
    let audio = |id, group| info(id, group, "OUT", Rate::Audio, true);
    match source {
        Source::Agitate1 => walk("agitate_1.out", "AGITATE 1"),
        Source::Agitate2 => walk("agitate_2.out", "AGITATE 2"),
        Source::Agitate3 => walk("agitate_3.out", "AGITATE 3"),
        Source::Agitate4 => walk("agitate_4.out", "AGITATE 4"),
        Source::Peak1 => hump("peak_1.out", "PEAK 1"),
        Source::Peak2 => hump("peak_2.out", "PEAK 2"),
        Source::Peak3 => hump("peak_3.out", "PEAK 3"),
        Source::Peak4 => hump("peak_4.out", "PEAK 4"),
        Source::Macro1 => gesture("macro_1.out", "GESTURE 1"),
        Source::Macro2 => gesture("macro_2.out", "GESTURE 2"),
        Source::Macro3 => gesture("macro_3.out", "GESTURE 3"),
        Source::Macro4 => gesture("macro_4.out", "GESTURE 4"),
        Source::Amp => heard("input.amp", "AMP"),
        Source::Flux => heard("input.flux", "FLUX"),
        Source::F0 => heard("input.f0", "F0"),
        Source::Conf => heard("input.conf", "CONF"),
        Source::Bright => heard("input.bright", "BRIGHT"),
        Source::Pressure => heard("note.pressure", "PRESSURE"),
        Source::Slide => heard("note.slide", "SLIDE"),
        Source::AOut => audio("slot_1.out", SLOT_GROUPS[0]),
        Source::BOut => audio("slot_2.out", SLOT_GROUPS[1]),
        Source::COut => audio("slot_3.out", SLOT_GROUPS[2]),
    }
}

/// Controls that belong to no slot and no modulator.
#[derive(Clone, Copy, Debug)]
pub(super) enum Whole {
    Mix,
    Gain,
    Feedback,
    Morph,
    Glide,
}

/// What a destination is.
#[derive(Clone, Copy, Debug)]
pub(super) enum Place {
    Mod(mod_dag::Dest),
    Whole(Whole),
    Audio(Input),
    /// Not shared, and why.
    Kept(&'static str),
}

const CHOICE: &str = "a choice, with nothing in between";
const SWITCH: &str = "a switch, with nothing in between";
const LATENCY: &str = "it changes the latency, so the host would restart the plugin";
const NOTES: &str = "it decides which notes recall cells, not how anything sounds";
const LANES: &str = "64 lanes for the host's automation; what they move is a port of its own";
const STORED: &str = "stored sound, not a control";
const WIRES: &str = "the patch's own wiring; what it leads to is a port of its own";

const fn slot(slot: usize, target: Target) -> Place {
    Place::Mod(mod_dag::Dest::slot(slot, target))
}

const fn control(index: u8, param: u8) -> Place {
    Place::Mod(mod_dag::Dest::Control { index, param })
}

const fn agitate(index: u8, param: u8) -> Place {
    Place::Mod(mod_dag::Dest::Agitate { index, param })
}

const fn peak(index: u8, param: u8) -> Place {
    Place::Mod(mod_dag::Dest::Peak { index, param })
}

/// One line for each destination: its name here, its id for ever, and what it is.
macro_rules! dests {
    ($($port:ident $id:literal => $place:expr,)*) => {
        ports! {
            /// What the others can move, then what they cannot.
            pub enum Dest { $($port),* }
        }

        impl Dest {
            #[allow(clippy::too_many_lines, reason = "one line for each port")]
            pub(super) const fn id(self) -> PortId {
                match self { $(Self::$port => PortId($id),)* }
            }

            #[allow(clippy::too_many_lines, reason = "one line for each port")]
            pub(super) const fn place(self) -> Place {
                match self { $(Self::$port => $place,)* }
            }
        }
    };
}

dests! {
    // The slots: what a cursor is, for all of them at once, and the knobs.
    AX "x_1" => slot(0, Target::X),
    AY "y_1" => slot(0, Target::Y),
    AZ "z_1" => slot(0, Target::Z),
    AKnob1 "knob_1_1" => slot(0, Target::Knob(0)),
    AKnob2 "knob_2_1" => slot(0, Target::Knob(1)),
    AKnob3 "knob_3_1" => slot(0, Target::Knob(2)),
    AKnob4 "knob_4_1" => slot(0, Target::Knob(3)),
    AKnob5 "knob_5_1" => slot(0, Target::Knob(4)),
    AKnob6 "knob_6_1" => slot(0, Target::Knob(5)),
    AKnob7 "knob_7_1" => slot(0, Target::Knob(6)),
    AKnob9 "knob_9_1" => slot(0, Target::Knob(8)),
    AKnob10 "knob_10_1" => slot(0, Target::Knob(9)),
    AKnob12 "knob_12_1" => slot(0, Target::Knob(11)),
    AMix "slot_mix_1" => slot(0, Target::Mix),
    ASpread "spread_1" => slot(0, Target::Spread),
    BX "x_2" => slot(1, Target::X),
    BY "y_2" => slot(1, Target::Y),
    BZ "z_2" => slot(1, Target::Z),
    BKnob1 "knob_1_2" => slot(1, Target::Knob(0)),
    BKnob2 "knob_2_2" => slot(1, Target::Knob(1)),
    BKnob3 "knob_3_2" => slot(1, Target::Knob(2)),
    BKnob4 "knob_4_2" => slot(1, Target::Knob(3)),
    BKnob5 "knob_5_2" => slot(1, Target::Knob(4)),
    BKnob6 "knob_6_2" => slot(1, Target::Knob(5)),
    BKnob7 "knob_7_2" => slot(1, Target::Knob(6)),
    BKnob9 "knob_9_2" => slot(1, Target::Knob(8)),
    BKnob10 "knob_10_2" => slot(1, Target::Knob(9)),
    BKnob12 "knob_12_2" => slot(1, Target::Knob(11)),
    BMix "slot_mix_2" => slot(1, Target::Mix),
    BSpread "spread_2" => slot(1, Target::Spread),
    CX "x_3" => slot(2, Target::X),
    CY "y_3" => slot(2, Target::Y),
    CZ "z_3" => slot(2, Target::Z),
    CKnob1 "knob_1_3" => slot(2, Target::Knob(0)),
    CKnob2 "knob_2_3" => slot(2, Target::Knob(1)),
    CKnob3 "knob_3_3" => slot(2, Target::Knob(2)),
    CKnob4 "knob_4_3" => slot(2, Target::Knob(3)),
    CKnob5 "knob_5_3" => slot(2, Target::Knob(4)),
    CKnob6 "knob_6_3" => slot(2, Target::Knob(5)),
    CKnob7 "knob_7_3" => slot(2, Target::Knob(6)),
    CKnob9 "knob_9_3" => slot(2, Target::Knob(8)),
    CKnob10 "knob_10_3" => slot(2, Target::Knob(9)),
    CKnob12 "knob_12_3" => slot(2, Target::Knob(11)),
    CMix "slot_mix_3" => slot(2, Target::Mix),
    CSpread "spread_3" => slot(2, Target::Spread),

    // The whole.
    MainIn "input.main" => Place::Audio(Input::Main),
    SideIn "input.side" => Place::Audio(Input::Side),
    Mix "mix" => Place::Whole(Whole::Mix),
    Gain "gain" => Place::Whole(Whole::Gain),
    Feedback "feedback" => Place::Whole(Whole::Feedback),
    Morph "morph" => Place::Whole(Whole::Morph),
    Glide "glide" => Place::Whole(Whole::Glide),

    // Our own modulators, which carry it on to every cursor.
    Macro1 "macro_1" => control(0, 0),
    Smooth1 "smooth_1" => control(0, 1),
    Delay1 "delay_1" => control(0, 2),
    Loop1 "loop_1" => control(0, 3),
    Macro2 "macro_2" => control(1, 0),
    Smooth2 "smooth_2" => control(1, 1),
    Delay2 "delay_2" => control(1, 2),
    Loop2 "loop_2" => control(1, 3),
    Macro3 "macro_3" => control(2, 0),
    Smooth3 "smooth_3" => control(2, 1),
    Delay3 "delay_3" => control(2, 2),
    Loop3 "loop_3" => control(2, 3),
    Macro4 "macro_4" => control(3, 0),
    Smooth4 "smooth_4" => control(3, 1),
    Delay4 "delay_4" => control(3, 2),
    Loop4 "loop_4" => control(3, 3),
    Agitate1Freq "agitate_1.freq" => agitate(0, 0),
    Agitate1Ease "agitate_1.ease" => agitate(0, 1),
    Agitate1Slant "agitate_1.slant" => agitate(0, 2),
    Agitate1Cyclic "agitate_1.cyclic" => agitate(0, 3),
    Agitate1Jitter "agitate_1.jitter" => agitate(0, 4),
    Agitate2Freq "agitate_2.freq" => agitate(1, 0),
    Agitate2Ease "agitate_2.ease" => agitate(1, 1),
    Agitate2Slant "agitate_2.slant" => agitate(1, 2),
    Agitate2Cyclic "agitate_2.cyclic" => agitate(1, 3),
    Agitate2Jitter "agitate_2.jitter" => agitate(1, 4),
    Agitate3Freq "agitate_3.freq" => agitate(2, 0),
    Agitate3Ease "agitate_3.ease" => agitate(2, 1),
    Agitate3Slant "agitate_3.slant" => agitate(2, 2),
    Agitate3Cyclic "agitate_3.cyclic" => agitate(2, 3),
    Agitate3Jitter "agitate_3.jitter" => agitate(2, 4),
    Agitate4Freq "agitate_4.freq" => agitate(3, 0),
    Agitate4Ease "agitate_4.ease" => agitate(3, 1),
    Agitate4Slant "agitate_4.slant" => agitate(3, 2),
    Agitate4Cyclic "agitate_4.cyclic" => agitate(3, 3),
    Agitate4Jitter "agitate_4.jitter" => agitate(3, 4),
    Peak1Time "peak_1.time" => peak(0, 0),
    Peak1Slant "peak_1.slant" => peak(0, 1),
    Peak1Ease "peak_1.ease" => peak(0, 2),
    Peak1Delay "peak_1.delay" => peak(0, 3),
    Peak1Repeat "peak_1.repeat" => peak(0, 4),
    Peak1Chance "peak_1.chance" => peak(0, 5),
    Peak2Time "peak_2.time" => peak(1, 0),
    Peak2Slant "peak_2.slant" => peak(1, 1),
    Peak2Ease "peak_2.ease" => peak(1, 2),
    Peak2Delay "peak_2.delay" => peak(1, 3),
    Peak2Repeat "peak_2.repeat" => peak(1, 4),
    Peak2Chance "peak_2.chance" => peak(1, 5),
    Peak3Time "peak_3.time" => peak(2, 0),
    Peak3Slant "peak_3.slant" => peak(2, 1),
    Peak3Ease "peak_3.ease" => peak(2, 2),
    Peak3Delay "peak_3.delay" => peak(2, 3),
    Peak3Repeat "peak_3.repeat" => peak(2, 4),
    Peak3Chance "peak_3.chance" => peak(2, 5),
    Peak4Time "peak_4.time" => peak(3, 0),
    Peak4Slant "peak_4.slant" => peak(3, 1),
    Peak4Ease "peak_4.ease" => peak(3, 2),
    Peak4Delay "peak_4.delay" => peak(3, 3),
    Peak4Repeat "peak_4.repeat" => peak(3, 4),
    Peak4Chance "peak_4.chance" => peak(3, 5),

    // What is not shared.
    Topology "topology" => Place::Kept(CHOICE),
    Regime "regime" => Place::Kept(LATENCY),
    Listen "listen" => Place::Kept(CHOICE),
    GridOctave "grid_octave" => Place::Kept(NOTES),
    AEngine "engine_1" => Place::Kept(CHOICE),
    AOn "on_1" => Place::Kept(SWITCH),
    ASource "source_1" => Place::Kept(CHOICE),
    AKnob8 "knob_8_1" => Place::Kept(CHOICE),
    AKnob11 "knob_11_1" => Place::Kept(CHOICE),
    AKnob13 "knob_13_1" => Place::Kept(CHOICE),
    BEngine "engine_2" => Place::Kept(CHOICE),
    BOn "on_2" => Place::Kept(SWITCH),
    BSource "source_2" => Place::Kept(CHOICE),
    BKnob8 "knob_8_2" => Place::Kept(CHOICE),
    BKnob11 "knob_11_2" => Place::Kept(CHOICE),
    BKnob13 "knob_13_2" => Place::Kept(CHOICE),
    CEngine "engine_3" => Place::Kept(CHOICE),
    COn "on_3" => Place::Kept(SWITCH),
    CSource "source_3" => Place::Kept(CHOICE),
    CKnob8 "knob_8_3" => Place::Kept(CHOICE),
    CKnob11 "knob_11_3" => Place::Kept(CHOICE),
    CKnob13 "knob_13_3" => Place::Kept(CHOICE),
    Auto "auto" => Place::Kept(LANES),
    PatchCursors "patch.cursors" => Place::Kept(CHOICE),
    PatchFreeze "patch.freeze" => Place::Kept(SWITCH),
    PatchSwap "patch.swap" => Place::Kept(SWITCH),
    PatchGrid "patch.grid" => Place::Kept(STORED),
    PatchCapture "patch.capture" => Place::Kept(STORED),
    ModsConnections "mods.connections" => Place::Kept(WIRES),
    ModsAutos "mods.autos" => Place::Kept(WIRES),
    ModsExpressions "mods.expressions" => Place::Kept(WIRES),
    ModsControlPoly "mods.control_poly" => Place::Kept(SWITCH),
    AgitateRunning "agitate.running" => Place::Kept(SWITCH),
    AgitatePoly "agitate.poly" => Place::Kept(SWITCH),
    PeakTrigger "peak.trigger" => Place::Kept(CHOICE),
    PeakLooped "peak.looped" => Place::Kept(SWITCH),
    PeakPoly "peak.poly" => Place::Kept(SWITCH),
}

pub(super) fn dest(dest: Dest) -> Share<DestInfo> {
    let info = |group, name, unit, max_depth| {
        Share::Shared(DestInfo {
            id: dest.id(),
            group,
            name,
            rate: Rate::Control,
            scope: Scope::Global,
            unit,
            max_depth,
        })
    };
    let part = |group, name| info(group, name, Unit::Normalized, 1.0);
    match dest.place() {
        Place::Kept(why) => Share::NotShared { id: dest.id(), why },
        Place::Audio(input) => {
            let name = match input {
                Input::Main => "MAIN",
                Input::Side => "SIDE",
            };
            Share::Shared(DestInfo {
                id: dest.id(),
                group: "INPUT",
                name,
                rate: Rate::Audio,
                scope: Scope::Global,
                unit: Unit::Sample,
                max_depth: 1.0,
            })
        }
        Place::Whole(whole) => match whole {
            Whole::Mix => part("OUTPUT", "MIX"),
            Whole::Gain => info("OUTPUT", "GAIN", Unit::Gain, 2.0),
            Whole::Feedback => part("ROUTE", "FEEDBACK"),
            Whole::Morph => info("GRID", "MORPH TIME", Unit::Octaves, 6.0),
            Whole::Glide => info("GRID", "CROSSFADE TIME", Unit::Octaves, 6.0),
        },
        Place::Mod(to) => {
            let of = |i: u8| usize::from(i);
            match to {
                mod_dag::Dest::Slot { slot, target, .. } => {
                    let name = match target {
                        Target::X => "PAD X",
                        Target::Y => "PAD Y",
                        Target::Z => "PAD Z",
                        Target::Knob(k) => KNOB_NAMES[of(k)],
                        Target::Mix => "MIX",
                        Target::Spread => "SPREAD",
                        Target::Flag => "FREEZE",
                        Target::On => "ON",
                    };
                    part(SLOT_GROUPS[of(slot)], name)
                }
                mod_dag::Dest::Control { index, param } => {
                    part(MACRO_GROUPS[of(index)], CONTROL[of(param)].name)
                }
                mod_dag::Dest::Agitate { index, param } => {
                    part(AGITATE_GROUPS[of(index)], AGITATE[of(param)].name)
                }
                mod_dag::Dest::Peak { index, param } => {
                    part(PEAK_GROUPS[of(index)], PEAK[of(param)].name)
                }
            }
        }
    }
}

/// Puts what arrives at `dest` where the processor takes it.
pub(super) fn plug(to: &mut Offsets, dest: Dest, offset: f32) {
    let to = match dest.place() {
        Place::Mod(dest) => to.at(dest),
        Place::Whole(Whole::Mix) => Some(&mut to.mix),
        Place::Whole(Whole::Gain) => Some(&mut to.gain),
        Place::Whole(Whole::Feedback) => Some(&mut to.feedback),
        Place::Whole(Whole::Morph) => Some(&mut to.morph),
        Place::Whole(Whole::Glide) => Some(&mut to.glide),
        Place::Audio(_) | Place::Kept(_) => None,
    };
    if let Some(to) = to {
        *to = offset;
    }
}

/// Every setting there is, by the names that the host and the project file give them.
pub(super) fn inventory() -> Vec<String> {
    let keys = |v: Value| match v {
        Value::Object(map) => map.into_iter().map(|(key, _)| key).collect(),
        _ => Vec::new(),
    };
    let mut all: Vec<String> = Vec::new();
    let params = ArrayParams::new(Arc::new(Shared::new().0));
    for (id, _, _) in params.param_map() {
        // The host's lanes are one port.
        if id.starts_with("auto_") {
            all.push("auto".to_owned());
        } else {
            all.push(id);
        }
    }
    for key in keys(serde_json::to_value(Patch::default()).unwrap_or_default()) {
        match key.as_str() {
            // How the editor is used, of which nothing can be heard. The modulators follow below.
            "mods" | "version" | "name" | "locks" | "scale" | "root" | "zoom" | "has_station"
            | "is_light" => {}
            "banks" => {
                all.extend(["patch.cursors", "patch.freeze"].map(str::to_owned));
                for slot in 1..=SLOTS {
                    all.extend(["x", "y", "z"].map(|axis| format!("{axis}_{slot}")));
                }
            }
            _ => all.push(format!("patch.{key}")),
        }
    }
    let mods = Mods::default();
    let mut kind = |name: &str, settings: Value, knobs: &[crate::dsp::spec::Spec]| {
        for key in keys(settings) {
            if key == "knobs" {
                for i in 1..=MODS {
                    let id = |s: &crate::dsp::spec::Spec| {
                        format!("{name}_{i}.{}", s.name.to_lowercase())
                    };
                    all.extend(knobs.iter().map(id));
                }
            } else {
                all.push(format!("{name}.{key}"));
            }
        }
    };
    let value = |v: Result<Value, _>| v.unwrap_or_default();
    kind(
        "agitate",
        value(serde_json::to_value(mods.agitate[0])),
        &AGITATE,
    );
    kind("peak", value(serde_json::to_value(mods.peak[0])), &PEAK);
    for key in keys(value(serde_json::to_value(mods))) {
        if key != "agitate" && key != "peak" {
            all.push(format!("mods.{key}"));
        }
    }
    all
}
