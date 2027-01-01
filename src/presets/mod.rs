//! The factory presets, in banks.

mod dirt;
mod echoes;
mod filters;
mod first;
mod grains;
mod loops;
mod played;
mod prelude;
mod rhythm;
mod rooms;
mod strings;
mod voices;

use std::sync::LazyLock;

use crate::dsp::cursor::{Point, SlotBank};
use crate::dsp::mod_dag::{Connection, Dest, Origin};
use crate::dsp::scene::{SLOTS, SlotScene};
use crate::dsp::spec::{Engine, Topology};
use crate::state::Preset;

pub use prelude::{Factory, trim};

/// A page of the menu.
pub struct Bank {
    pub name: &'static str,
    pub presets: &'static [Factory],
}

pub const BANKS: [Bank; 11] = [
    Bank {
        name: "START",
        presets: &first::PRESETS,
    },
    Bank {
        name: "STRINGS",
        presets: &strings::PRESETS,
    },
    Bank {
        name: "FILTERS",
        presets: &filters::PRESETS,
    },
    Bank {
        name: "VOICES",
        presets: &voices::PRESETS,
    },
    Bank {
        name: "GRAINS",
        presets: &grains::PRESETS,
    },
    Bank {
        name: "ECHOES",
        presets: &echoes::PRESETS,
    },
    Bank {
        name: "ROOMS",
        presets: &rooms::PRESETS,
    },
    Bank {
        name: "DIRT",
        presets: &dirt::PRESETS,
    },
    Bank {
        name: "LOOPS",
        presets: &loops::PRESETS,
    },
    Bank {
        name: "RHYTHM",
        presets: &rhythm::PRESETS,
    },
    Bank {
        name: "PLAYED",
        presets: &played::PRESETS,
    },
];

/// All of them, in the order of the menu.
pub static FACTORY: LazyLock<Vec<&'static Factory>> =
    LazyLock::new(|| BANKS.iter().flat_map(|b| b.presets).collect());

/// The preset of this name.
#[must_use]
pub fn find(name: &str) -> Option<&'static Factory> {
    FACTORY.iter().find(|f| f.name == name).copied()
}

/// Values in the units of the engine's axes.
fn bank(engine: Engine, points: &[[f32; 3]]) -> SlotBank {
    let [x, y, z] = engine.axes();
    points
        .iter()
        .map(|p| Point {
            x: x.map.norm(p[0]),
            y: y.map.norm(p[1]),
            z: z.map.norm(p[2]),
            flag: false,
        })
        .collect::<Vec<_>>()
        .into()
}

/// A slot with cursors at `points`, in the units of the engine's axes, and the default knobs but
/// for `knobs`: which one, and its value in its unit.
#[must_use]
pub fn slot(engine: Engine, points: &[[f32; 3]], knobs: &[(usize, f32)]) -> SlotScene {
    let mut s = SlotScene {
        bank: bank(engine, points),
        ..SlotScene::new(engine)
    };
    for (k, v) in knobs {
        s.knobs[*k] = engine.knobs()[*k].map.norm(*v);
    }
    s
}

/// An empty place.
#[must_use]
pub fn off(engine: Engine) -> SlotScene {
    SlotScene {
        on: false,
        ..SlotScene::new(engine)
    }
}

/// A preset without modulation.
#[must_use]
pub fn preset(name: &str, topology: Topology, slots: &[SlotScene; SLOTS]) -> Preset {
    let mut p = Preset {
        name: name.to_owned(),
        ..Preset::default()
    };
    (p.scene.topology, p.scene.slots) = (topology, *slots);
    p
}

/// Connect a modulator. `amount` is a share of the whole range.
pub fn wire(p: &mut Preset, from: Origin, to: Dest, amount: f32) {
    p.mods.connections.push(Connection { from, to, amount });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::engines::testing::{noise, rms};
    use crate::dsp::spec::{Engine, knob};
    use crate::dsp::{Event, Live, Processor, Rings};
    use crate::state::Patch;

    const SR: f32 = 48_000.0;

    #[test]
    fn every_preset_loads_as_it_was_made() {
        for &factory in FACTORY.iter() {
            let (name, p) = (factory.name, factory.make());
            assert_eq!(p.name, name);
            let text = p.to_json().expect("serialises");
            let back = Preset::from_json(&text).expect("reads");
            // Nothing was refused as impossible.
            assert_eq!(back.to_json().expect("serialises"), text, "{name}");
        }
    }

    /// Two seconds of a sound with much in it: a low saw, its fifth, and some noise, at -19 dB.
    fn rich() -> Vec<[f32; 2]> {
        let saw = |hz: f32, i: usize| (i as f32 * hz / SR).fract() * 2.0 - 1.0;
        let mut x: Vec<_> = noise(96_000, 3)
            .iter()
            .enumerate()
            .map(|(i, n)| {
                let (tone, on) = (
                    saw(110.0, i) + saw(164.8, i),
                    1.0 - (i % 12_000) as f32 / 12e3,
                );
                n.map(|n| (tone + n * 0.3) * on * on)
            })
            .collect();
        let level = rms(&x.iter().map(|v| v[0]).collect::<Vec<_>>());
        x.iter_mut().flatten().for_each(|v| *v *= 0.11 / level);
        x
    }

    /// What `p` makes of it without the dry signal and without limiters, while a note is held.
    fn wet(p: &Preset, macro_1: f32, x: &[[f32; 2]], side: Option<&[[f32; 2]]>) -> Vec<[f32; 2]> {
        let patch = Patch {
            mods: p.mods.clone(),
            ..Patch::default()
        };
        let mut live = Live {
            scene: p.scene,
            mix: 1.0,
            regime: p.regime,
            listen: p.listen,
            ..Live::default()
        };
        for s in &mut live.scene.slots {
            if s.engine == Engine::Space {
                s.knobs[knob::space::LIMITER] = 0.0;
            }
        }
        live.play.controls = p.macros;
        live.play.controls[0][0] = macro_1;
        let mut engine = Processor::new(SR, Rings::new(2.0, SR));
        let (note, velocity) = (57, 0.8);
        engine.event(Event::NoteOn { note, velocity }, None);
        let mut out = vec![[0.0; 2]; x.len()];
        engine.process(&live, &patch.compile(), x, side, &mut out);
        out
    }

    fn peak(x: impl IntoIterator<Item = f32>) -> f32 {
        x.into_iter().fold(0.0, |m, v| m.max(v.abs()))
    }

    /// Everything that can go wrong with the level of `factory`.
    fn check(factory: &Factory, x: &[[f32; 2]], is_original: bool) {
        let (name, p) = (factory.name, factory.make());
        // Without a sidechain first: the main input stands in for it.
        let alone = peak(wet(&p, 0.0, x, None).into_iter().flatten());
        assert!(
            alone > 0.02,
            "{name} is silent without a sidechain: {alone}"
        );
        let side = noise(x.len(), 5);
        let out = wet(&p, 0.0, x, Some(&side));
        let loudest = peak(out.iter().copied().flatten());
        assert!(loudest > 0.02, "{name} is silent: {loudest}");
        // The limiter begins at 0.7, and has to take no more than the very last of it.
        assert!(loudest < 1.0, "{name} overloads: {loudest}");
        if is_original {
            return;
        }
        let other = wet(&p, 1.0, x, Some(&side));
        let apart = out
            .iter()
            .zip(&other)
            .flat_map(|(a, b)| [a[0] - b[0], a[1] - b[1]]);
        let change = peak(apart) / loudest;
        assert!(change > 0.1, "MACRO 1 does nothing in {name}: {change}");
    }

    #[test]
    fn every_preset_sounds_none_overloads_and_macro_1_is_heard() {
        let x = rich();
        std::thread::scope(|s| {
            for (i, bank) in BANKS.iter().enumerate() {
                let x = &x;
                // The originals came before there was anything on MACRO 1.
                s.spawn(move || {
                    for factory in bank.presets {
                        check(factory, x, i == 0);
                    }
                });
            }
        });
    }
}
