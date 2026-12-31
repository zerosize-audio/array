//! The factory presets.

use crate::dsp::cursor::{Point, SlotBank};
use crate::dsp::mod_dag::{Connection, Dest, Origin, Target, Trigger, agitate, control, peak};
use crate::dsp::scene::{SLOTS, SlotScene};
use crate::dsp::spec::{Engine, Topology, knob};
use crate::state::Preset;

/// A name and what makes the preset.
pub type Factory = (&'static str, fn() -> Preset);

/// Their names, in the order of the menu, with what makes them.
pub const FACTORY: [Factory; 7] = [
    ("INIT", Preset::default),
    ("GLASS SWARM", glass_swarm),
    ("TAPE CHOIR", tape_choir),
    ("CANON GRAINS", canon_grains),
    ("COMB VOWELS", comb_vowels),
    ("RED SPIRAL", red_spiral),
    ("CARVED AIR", carved_air),
];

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

/// Detuned glass strings that drift apart, in a tape's echoes and a wide room.
fn glass_swarm() -> Preset {
    let strings: Vec<[f32; 3]> = [220.0, 261.63, 329.63, 392.0, 440.0, 523.25, 659.26, 783.99]
        .into_iter()
        .enumerate()
        .map(|(i, hz)| [hz, 2.5 - 0.2 * i as f32, 1.3])
        .collect();
    let mut p = preset(
        "GLASS SWARM",
        Topology::Serial,
        &[
            slot(
                Engine::Reson,
                &strings,
                &[(knob::reson::DAMP, 25.0), (knob::reson::WARP, 45.0)],
            ),
            slot(
                Engine::Tape,
                &[[0.375, 4000.0, 1.1], [0.5, 2500.0, 0.9]],
                &[(knob::tape::FEEDBACK, 45.0), (knob::tape::ROTATE, 30.0)],
            ),
            slot(Engine::Space, &[[2.5, -60.0, 1.6], [5.0, 60.0, 1.6]], &[]),
        ],
    );
    p.scene.slots[0].spread = 0.9;
    p.scene.slots[1].mix = 0.45;
    p.mix = 0.8;
    p.mods.agitate[0].knobs[agitate::FREQ] = 0.2;
    wire(&mut p, Origin::Agitate(0), Dest::slot(0, Target::X), 0.006);
    wire(&mut p, Origin::Agitate(0), Dest::slot(0, Target::Z), 0.2);
    p.mods.set_expression(
        Dest::slot(0, Target::Knob(knob::reson::WARP as u8)),
        Some("= 0.45 + bright * 0.4 + m1 * 0.3".to_owned()),
    );
    p
}

/// Eight taps of a slow tape, each with a filter that opens with the playing.
fn tape_choir() -> Preset {
    let taps: Vec<[f32; 3]> = (0..8)
        .map(|i| {
            let i = i as f32;
            [
                0.11 * (i + 1.0) * 1.07_f32.powf(i),
                280.0 * 1.45_f32.powf(i),
                1.9,
            ]
        })
        .collect();
    let mut p = preset(
        "TAPE CHOIR",
        Topology::Serial,
        &[
            slot(
                Engine::Tape,
                &taps,
                &[
                    (knob::tape::FEEDBACK, 55.0),
                    (knob::tape::Q, 0.7),
                    (knob::tape::ROTATE, 50.0),
                ],
            ),
            slot(Engine::Space, &[[1.5, -70.0, 1.6], [2.5, 70.0, 1.6]], &[]),
            off(Engine::Reson),
        ],
    );
    p.scene.slots[0].spread = 1.0;
    p.mix = 0.65;
    p.mods.agitate[0].knobs[agitate::FREQ] = 0.22;
    wire(&mut p, Origin::Agitate(0), Dest::slot(0, Target::X), 0.004);
    wire(&mut p, Origin::Amp, Dest::slot(0, Target::Y), 0.2);
    p
}

/// Grains that follow one macro, one after another.
fn canon_grains() -> Preset {
    let heads: Vec<[f32; 3]> = [0.0, 7.0, 12.0, -12.0, 19.0, -5.0]
        .into_iter()
        .enumerate()
        .map(|(i, st)| [0.12 + 0.13 * i as f32, st, 1.2])
        .collect();
    let mut p = preset(
        "CANON GRAINS",
        Topology::ParallelMerge,
        &[
            slot(
                Engine::Grain,
                &heads,
                &[
                    (knob::grain::WINDOW, 120.0),
                    (knob::grain::FEEDBACK, 35.0),
                    (knob::grain::ROTATE, 40.0),
                ],
            ),
            slot(
                Engine::Reson,
                &[[110.0, 1.2, 1.0], [165.0, 1.0, 1.0]],
                &[(knob::reson::TRACK, 2.0)],
            ),
            slot(Engine::Space, &[[1.5, -50.0, 1.6], [2.5, 50.0, 1.6]], &[]),
        ],
    );
    p.scene.slots[0].spread = 0.85;
    p.mix = 0.75;
    p.mods.control_poly[0] = true;
    p.macros[0][control::DELAY] = 0.5;
    p.macros[0][control::SMOOTH] = 0.3;
    wire(&mut p, Origin::Control(0), Dest::slot(0, Target::X), 0.4);
    p.mods.set_expression(
        Dest::Control {
            index: 0,
            param: control::DELAY as u8,
        },
        Some("= 0.3 + i * 0.4".to_owned()),
    );
    p
}

/// Two combs that ring on the pitch they hear and fall back to noise on consonants.
fn comb_vowels() -> Preset {
    let mut p = preset(
        "COMB VOWELS",
        Topology::CrossExcite,
        &[
            slot(
                Engine::Chisel,
                &[[500.0, 12.0, 2.6], [1000.0, 9.0, 2.2], [2200.0, 9.0, 1.8]],
                &[(knob::chisel::PHASE_MODE, 1.0), (knob::chisel::X_ENV, 60.0)],
            ),
            slot(
                Engine::Reson,
                &[[261.63, 0.35, 0.7], [392.0, 0.3, 0.6], [523.25, 0.25, 0.5]],
                &[(knob::reson::TRACK, 2.0)],
            ),
            slot(Engine::Space, &[[1.5, -60.0, 1.4], [3.0, 60.0, 1.4]], &[]),
        ],
    );
    p.mix = 0.8;
    wire(&mut p, Origin::Conf, Dest::slot(1, Target::Mix), 0.3);
    wire(&mut p, Origin::Bright, Dest::slot(0, Target::X), 0.15);
    p
}

/// A loop that shifts what it hears a little further each time.
fn red_spiral() -> Preset {
    let mut p = preset(
        "RED SPIRAL",
        Topology::FeedbackLoop,
        &[
            slot(
                Engine::Grain,
                &[[0.25, 7.0, 0.7], [0.4, -5.0, 0.6]],
                &[(knob::grain::WINDOW, 180.0)],
            ),
            slot(
                Engine::Tape,
                &[[0.33, 3000.0, 0.7]],
                &[(knob::tape::FEEDBACK, 20.0)],
            ),
            slot(
                Engine::Space,
                &[[2.0, -70.0, 0.9], [3.0, 70.0, 0.9]],
                &[(knob::space::FOLD, 25.0)],
            ),
        ],
    );
    p.scene.feedback = 0.45;
    p.scene.slots[0].spread = 1.0;
    p.scene.slots[2].spread = 1.0;
    p.mix = 0.6;
    p.mods.peak[0].trigger = Trigger::Flux;
    p.mods.peak[0].knobs[peak::TIME] = 0.6;
    wire(
        &mut p,
        Origin::Peak(0),
        Dest::slot(2, Target::Knob(knob::space::FOLD as u8)),
        0.35,
    );
    p
}

/// Bands that open and close by themselves, beside a few pure partials.
fn carved_air() -> Preset {
    let bands: Vec<[f32; 3]> = [160.0, 340.0, 720.0, 1500.0, 3200.0, 6800.0]
        .into_iter()
        .map(|hz| [hz, 5.0, 1.3])
        .collect();
    let mut p = preset(
        "CARVED AIR",
        Topology::ParallelMerge,
        &[
            slot(Engine::Chisel, &bands, &[(knob::chisel::PHASE_MODE, 1.0)]),
            slot(
                Engine::Loris,
                &[[220.0, 5.0, 0.5], [330.0, 8.0, 0.4], [495.0, 12.0, 0.35]],
                &[],
            ),
            slot(Engine::Space, &[[3.0, -80.0, 1.6], [5.0, 80.0, 1.6]], &[]),
        ],
    );
    p.scene.slots[0].spread = 1.0;
    p.mods.agitate[0].knobs[agitate::FREQ] = 0.35;
    p.mods.agitate[0].knobs[agitate::CYCLIC] = 1.0;
    // Twice the same walk: its copies are independent, and their sum gathers in the middle.
    for _ in 0..2 {
        wire(&mut p, Origin::Agitate(0), Dest::slot(0, Target::Z), 0.3);
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::engines::testing::{noise, rms, sine};
    use crate::dsp::{Live, Processor, Rings};
    use crate::params::GAIN;
    use crate::state::Patch;

    #[test]
    fn every_preset_loads_as_it_was_made() {
        for (name, make) in FACTORY {
            let p = make();
            assert_eq!(p.name, name);
            let text = p.to_json().expect("serialises");
            let back = Preset::from_json(&text).expect("reads");
            // Nothing was refused as impossible.
            assert_eq!(back.to_json().expect("serialises"), text, "{name}");
        }
    }

    #[test]
    fn every_preset_sounds_and_stays_in_bounds() {
        const SR: f32 = 48_000.0;
        let mut x = sine(48_000, 220.0, SR, 0.3);
        x.extend(noise(48_000, 3).iter().map(|v| v.map(|v| v * 0.3)));
        for (name, make) in FACTORY {
            let p = make();
            let patch = Patch {
                mods: p.mods.clone(),
                ..Patch::default()
            };
            let mut live = Live {
                scene: p.scene,
                mix: 1.0,
                gain: GAIN.map.value(p.gain),
                ..Live::default()
            };
            live.play.controls = p.macros;
            let mut engine = Processor::new(SR, Rings::new(2.0, SR));
            let mut out = vec![[0.0; 2]; x.len()];
            engine.process(&live, &patch.compile(), &x, None, &mut out);
            let left: Vec<f32> = out.iter().map(|v| v[0]).collect();
            let peak = out.iter().flatten().fold(0.0_f32, |m, v| m.max(v.abs()));
            let level = rms(&left[24_000..]);
            assert!(level > 0.005, "{name} is silent: {level}");
            assert!(peak < 4.0, "{name} peaks at {peak}");
        }
    }
}
