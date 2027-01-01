//! The host's parameters: a fixed tree, whatever the engines and the patch are.

use std::collections::BTreeMap;
use std::sync::Arc;

use nice_plug::prelude::*;
use serde::de::DeserializeOwned;

use crate::dsp::expr_vm::AUTOS;
use crate::dsp::mod_dag::{CONTROL, MODS, Performance, control};
use crate::dsp::scene::{SLOTS, Scene, SlotScene};
use crate::dsp::spec::{Engine, KNOBS, LATER, LatencyRegime, Map, Source, Spec, Topology};
use crate::dsp::{Live, Rings};
use crate::shared::{Package, Shared};
use crate::state::{Capture, Patch, Preset};
use crate::xmod::Seat;

pub const SLOT_NAMES: [&str; SLOTS] = ["A", "B", "C"];

/// Output gain.
pub static GAIN: Spec = Spec {
    name: "OUTPUT",
    map: Map::Gain {
        unity: 0.7,
        max_db: 12.0,
    },
    default: 0.7,
};
/// GRID's morph time.
pub static MORPH: Spec = Spec {
    name: "MORPH TIME",
    map: Map::Exp {
        lo: 0.01,
        hi: 60.0,
        unit: "s",
    },
    default: 0.53,
};
/// GRID's crossfade time.
pub static GLIDE: Spec = Spec {
    name: "GLIDE",
    map: Map::Exp {
        lo: 0.01,
        hi: 4.0,
        unit: "s",
    },
    default: 0.65,
};
/// Any amount from none to all.
pub static UNIT: Spec = Spec {
    name: "",
    map: Map::Lin {
        lo: 0.0,
        hi: 100.0,
        unit: "%",
    },
    default: 0.0,
};

/// A normalised parameter shown through whatever `map` says now.
fn normal(
    name: impl Into<String>,
    default: f32,
    map: impl Fn() -> Option<Map> + Clone + Send + Sync + 'static,
) -> FloatParam {
    let read = map.clone();
    FloatParam::new(name, default, FloatRange::Linear { min: 0.0, max: 1.0 })
        .with_value_to_string(Arc::new(move |v| {
            map().map_or_else(|| "-".to_owned(), |m| m.text(v))
        }))
        .with_string_to_value(Arc::new(move |t| read()?.read(t)))
}

fn of(name: impl Into<String>, spec: &'static Spec) -> FloatParam {
    normal(name, spec.default, || Some(spec.map))
}

#[derive(Params)]
pub struct KnobParam {
    #[id = "knob"]
    pub value: FloatParam,
}

#[derive(Params)]
pub struct SlotParams {
    #[id = "engine"]
    pub engine: EnumParam<Engine>,
    #[id = "on"]
    pub on: BoolParam,
    #[id = "source"]
    pub source: EnumParam<Source>,
    #[nested(array)]
    pub knobs: [KnobParam; KNOBS],
    #[id = "slot_mix"]
    pub mix: FloatParam,
    #[id = "spread"]
    pub spread: FloatParam,
}

impl SlotParams {
    fn new(s: usize, shared: &Arc<Shared>) -> Self {
        let slot = SLOT_NAMES[s];
        let start = Scene::default().slots[s];
        let told = shared.clone();
        Self {
            engine: EnumParam::new(format!("{slot} Engine"), start.engine)
                .with_callback(Arc::new(move |e| told.set_engine(s, e))),
            on: BoolParam::new(format!("{slot} On"), true),
            source: EnumParam::new(format!("{slot} Source"), Source::Main),
            knobs: std::array::from_fn(|k| {
                let shared = shared.clone();
                KnobParam {
                    value: normal(
                        format!("{slot} Knob {}", k + 1),
                        start.knobs[k],
                        move || Some(shared.engine(s).knobs().get(k)?.map),
                    ),
                }
            }),
            mix: normal(format!("{slot} Mix"), start.mix, || Some(UNIT.map)),
            spread: normal(format!("{slot} Spread"), start.spread, || Some(UNIT.map)),
        }
    }
}

#[derive(Params)]
pub struct MacroParams {
    #[id = "macro"]
    pub value: FloatParam,
    #[id = "smooth"]
    pub smooth: FloatParam,
    #[id = "delay"]
    pub delay: FloatParam,
    #[id = "loop"]
    pub looped: FloatParam,
}

impl MacroParams {
    fn new(m: usize) -> Self {
        let named = |k: usize, suffix: &str| of(format!("M{}{suffix}", m + 1), &CONTROL[k]);
        Self {
            value: named(control::VALUE, ""),
            smooth: named(control::SMOOTH, " Smooth"),
            delay: named(control::DELAY, " Delay"),
            looped: named(control::LOOP, " Loop"),
        }
    }

    /// In the order of [`control`]'s constants.
    #[must_use]
    pub fn all(&self) -> [&FloatParam; CONTROL.len()] {
        [&self.value, &self.smooth, &self.delay, &self.looped]
    }
}

#[derive(Params)]
pub struct AutoParam {
    #[id = "auto"]
    pub value: FloatParam,
}

/// Notes that recall GRID cells: 0 is off, then the octaves from MIDI note 0 up.
const GRID_OCTAVES: i32 = 9;

#[derive(Params)]
pub struct ArrayParams {
    #[persist = "patch"]
    pub shared: Arc<Shared>,
    /// The place among the other plugins, with the routes to this one. No preset holds it.
    #[persist = "xmod"]
    pub xmod: Seat,

    #[id = "mix"]
    pub mix: FloatParam,
    #[id = "gain"]
    pub gain: FloatParam,
    #[id = "topology"]
    pub topology: EnumParam<Topology>,
    #[id = "feedback"]
    pub feedback: FloatParam,
    #[id = "morph"]
    pub morph: FloatParam,
    #[id = "glide"]
    pub glide: FloatParam,
    #[id = "regime"]
    pub regime: EnumParam<LatencyRegime>,
    #[id = "listen"]
    pub listen: EnumParam<Source>,
    #[id = "grid_octave"]
    pub grid_octave: IntParam,

    #[nested(array, group = "Slot")]
    pub slots: [SlotParams; SLOTS],
    #[nested(array, group = "Macro")]
    pub macros: [MacroParams; MODS],
    #[nested(array, group = "Auto")]
    pub autos: [AutoParam; AUTOS],
}

/// Give a project from before the ninth knob the ones it lacks, where they do nothing. The host
/// would leave them as they are. `V` is the wrapper's type for a value, which it does not name.
pub fn complete<V: DeserializeOwned>(params: &mut BTreeMap<String, V>) {
    for s in 1..=SLOTS {
        for (k, v) in (KNOBS - LATER.len() + 1..).zip(LATER) {
            if let Ok(v) = serde_json::from_value(serde_json::json!({ "f32": v })) {
                params.entry(format!("knob_{k}_{s}")).or_insert(v);
            }
        }
    }
}

impl ArrayParams {
    #[must_use]
    pub fn new(shared: Arc<Shared>) -> Self {
        let scene = Scene::default();
        let octave = |v: i32| match v {
            0 => "OFF".to_owned(),
            v => format!("C{}", v - 3),
        };
        Self {
            mix: normal("Mix", 1.0, || Some(UNIT.map)),
            gain: of("Output", &GAIN),
            topology: EnumParam::new("Topology", scene.topology),
            feedback: normal("Feedback", scene.feedback, || Some(UNIT.map)),
            morph: of("Morph Time", &MORPH),
            glide: of("Glide Time", &GLIDE),
            // It changes the latency, so it is a setting and nothing to automate.
            regime: EnumParam::new("Latency Regime", LatencyRegime::Realtime).non_automatable(),
            listen: EnumParam::new("Extract Source", Source::Main),
            grid_octave: IntParam::new(
                "Grid Octave",
                0,
                IntRange::Linear {
                    min: 0,
                    max: GRID_OCTAVES,
                },
            )
            .with_value_to_string(Arc::new(octave))
            .with_string_to_value(Arc::new(move |t| {
                (0..=GRID_OCTAVES).find(|v| octave(*v).eq_ignore_ascii_case(t.trim()))
            })),
            slots: std::array::from_fn(|s| SlotParams::new(s, &shared)),
            macros: std::array::from_fn(MacroParams::new),
            autos: std::array::from_fn(|k| AutoParam {
                value: of(format!("AUTO_{:02}", k + 1), &UNIT),
            }),
            shared,
            xmod: Seat::default(),
        }
    }

    /// The host's side of the scene, with the cursors given.
    #[must_use]
    pub fn scene(&self, package: &Package) -> Scene {
        Scene {
            topology: self.topology.value(),
            feedback: self.feedback.value(),
            slots: std::array::from_fn(|s| {
                let p = &self.slots[s];
                SlotScene {
                    engine: p.engine.value(),
                    on: p.on.value(),
                    source: p.source.value(),
                    swap: package.swap[s],
                    knobs: std::array::from_fn(|k| p.knobs[k].value.value()),
                    mix: p.mix.value(),
                    spread: p.spread.value(),
                    bank: package.banks[s],
                }
            }),
        }
    }

    /// The latency in frames, with what XMOD adds. For the editor.
    #[must_use]
    pub fn latency(&self) -> usize {
        crate::dsp::Processor::latency(self.regime.value(), self.shared.sample_rate())
            + self.xmod.wait() as usize
    }

    /// Everything the processor needs for a block. Allocation-free.
    #[must_use]
    pub fn live(&self, package: &Package) -> Live {
        Live {
            scene: self.scene(package),
            play: Performance {
                controls: std::array::from_fn(|m| self.macros[m].all().map(FloatParam::value)),
                autos: std::array::from_fn(|k| self.autos[k].value.value()),
                ..Performance::default()
            },
            mix: self.mix.value(),
            gain: GAIN.map.value(self.gain.value()),
            morph_seconds: MORPH.map.value(self.morph.value()),
            glide_seconds: GLIDE.map.value(self.glide.value()),
            regime: self.regime.value(),
            listen: self.listen.value(),
            grid_note: (self.grid_octave.value() as u8)
                .checked_sub(1)
                .map(|o| o * 12),
        }
    }

    pub fn rings(&self) -> &Rings {
        &self.shared.rings
    }

    /// The whole sound as it is now, with a frozen capture.
    #[must_use]
    pub fn preset(&self) -> Preset {
        Preset {
            capture: Capture::of(&self.shared.rings.resample),
            ..self.sound()
        }
    }

    /// The whole sound but for the capture, which takes long to encode.
    #[must_use]
    pub fn sound(&self) -> Preset {
        let patch = self.shared.read(Patch::clone);
        let live = self.live(&Package::from(&patch));
        Preset {
            name: patch.name,
            scene: live.scene,
            macros: live.play.controls,
            autos: (0_u8..)
                .zip(live.play.autos)
                .filter(|(_, v)| *v != 0.0)
                .collect(),
            mix: live.mix,
            gain: self.gain.value(),
            morph: self.morph.value(),
            glide: self.glide.value(),
            regime: live.regime,
            listen: live.listen,
            mods: patch.mods,
            grid: patch.grid,
            ..Preset::default()
        }
    }

    /// Set the host's parameters of a scene. The cursors are the patch's.
    pub fn apply_scene(&self, set: &ParamSetter, scene: &Scene) {
        gesture(set, &self.topology, scene.topology);
        gesture(set, &self.feedback, scene.feedback);
        for (p, s) in self.slots.iter().zip(&scene.slots) {
            gesture(set, &p.engine, s.engine);
            gesture(set, &p.on, s.on);
            gesture(set, &p.source, s.source);
            for (p, v) in p.knobs.iter().zip(s.knobs) {
                gesture(set, &p.value, v);
            }
            gesture(set, &p.mix, s.mix);
            gesture(set, &p.spread, s.spread);
        }
    }

    /// Go back to an earlier [`sound`](Self::sound) of this project. The capture stays.
    pub fn restore(&self, set: &ParamSetter, sound: &Preset) {
        self.apply_values(set, sound);
        self.shared.edit(|p| {
            p.name.clone_from(&sound.name);
            p.banks = sound.scene.slots.map(|s| s.bank);
            p.swap = sound.scene.slots.map(|s| s.swap);
            p.mods.clone_from(&sound.mods);
            p.grid.clone_from(&sound.grid);
        });
    }

    /// Set the host's parameters to those of a preset.
    fn apply_values(&self, set: &ParamSetter, preset: &Preset) {
        self.apply_scene(set, &preset.scene);
        for (p, values) in self.macros.iter().zip(preset.macros) {
            for (p, v) in p.all().into_iter().zip(values) {
                gesture(set, p, v);
            }
        }
        for (k, p) in (0_u8..).zip(&self.autos) {
            gesture(set, &p.value, preset.autos.get(&k).copied().unwrap_or(0.0));
        }
        gesture(set, &self.mix, preset.mix);
        gesture(set, &self.gain, preset.gain);
        gesture(set, &self.morph, preset.morph);
        gesture(set, &self.glide, preset.glide);
        gesture(set, &self.regime, preset.regime);
        gesture(set, &self.listen, preset.listen);
    }

    /// Load a preset.
    pub fn apply(&self, set: &ParamSetter, preset: Preset) {
        self.apply_values(set, &preset);
        // How the user works stays; what is heard is replaced.
        let own = self.shared.read(|p| Patch {
            scale: p.scale.clone(),
            root: p.root,
            has_station: p.has_station,
            is_light: p.is_light,
            ..Patch::default()
        });
        self.shared.load(Patch {
            name: preset.name,
            banks: preset.scene.slots.map(|s| s.bank),
            swap: preset.scene.slots.map(|s| s.swap),
            mods: preset.mods,
            grid: preset.grid,
            capture: preset.capture,
            ..own
        });
    }
}

/// Set `param` in one gesture, if it changes.
pub fn gesture<P: Param>(set: &ParamSetter, param: &P, value: P::Plain) {
    if param.unmodulated_plain_value() != value {
        set.begin_set_parameter(param);
        set.set_parameter(param, value);
        set.end_set_parameter(param);
    }
}
