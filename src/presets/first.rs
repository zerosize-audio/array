//! The first six: one for each way through the slots, and every engine at least once.

use super::prelude::Factory;
use super::{off, preset, slot, wire};
use crate::dsp::mod_dag::{Dest, Origin, Target, Trigger, agitate, control, peak};
use crate::dsp::spec::{Engine, Topology, knob};
use crate::state::Preset;

/// The presets that show what each engine is for.
pub const PRESETS: [Factory; 7] = [
    Factory::new(
        "INIT",
        "One string, one tape, one room. A place to begin.",
        (0.0, 0.0),
        Preset::default,
    ),
    Factory::new(
        "GLASS SWARM",
        "Detuned strings that drift apart, in a tape's echoes.",
        (-2.8, 6.0),
        glass_swarm,
    ),
    Factory::new(
        "TAPE CHOIR",
        "Eight taps with filters that open with the playing.",
        (-1.5, 4.8),
        tape_choir,
    ),
    Factory::new(
        "CANON GRAINS",
        "Six heads that follow MACRO 1, one after another.",
        (-4.0, 6.8),
        canon_grains,
    ),
    Factory::new(
        "COMB VOWELS",
        "Combs that ring on the pitch they hear.",
        (-1.4, 5.5),
        comb_vowels,
    ),
    Factory::new(
        "RED SPIRAL",
        "A loop that shifts a little further each time.",
        (-6.3, 7.1),
        red_spiral,
    ),
    Factory::new(
        "CARVED AIR",
        "Bands that open and close beside pure partials.",
        (-7.5, 5.1),
        carved_air,
    ),
];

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
