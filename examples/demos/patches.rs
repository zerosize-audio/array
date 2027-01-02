//! The patches of the demos that no factory preset covers. Each shows one thing that ARRAY can do.

use array::dsp::mod_dag::{Dest, Origin, Target, Trigger, agitate, peak};
use array::dsp::spec::{Engine, LatencyRegime, Source, Topology, knob};
use array::presets::{Factory, off, preset, slot, wire};
use array::state::Preset;

pub const PATCHES: [Factory; 20] = [
    Factory::new(
        "PIANO HALO",
        "Strings that nobody plays, ringing along with a piano.",
        (-6.2, 2.7),
        piano_halo,
    ),
    Factory::new(
        "DRUM HARP",
        "Strings tuned by notes and struck by drums.",
        (-10.7, 4.6),
        drum_harp,
    ),
    Factory::new(
        "ROBOT CHOIR",
        "A voice opens the partials of a chord.",
        (0.6, 5.8),
        robot_choir,
    ),
    Factory::new(
        "DRUM GATE",
        "Bands of a pad, each opened by what the drums on the sidechain do there.",
        (-7.3, 4.9),
        drum_gate,
    ),
    Factory::new(
        "VOICE TO GUITAR",
        "The partials of a voice turn into those of a guitar.",
        (-9.3, 5.1),
        voice_to_guitar,
    ),
    Factory::new(
        "FROZEN BELLS",
        "Heads that catch a moment of a bell and hold on to it, each for a while of its own.",
        (0.3, 3.9),
        frozen_bells,
    ),
    Factory::new(
        "SHIMMER",
        "A loop that climbs an octave each time round, behind a piano.",
        (-2.1, 4.2),
        shimmer,
    ),
    Factory::new(
        "TAPE STOP",
        "Drums on a tape that somebody holds with a finger.",
        (-4.7, 5.1),
        tape_stop,
    ),
    Factory::new(
        "DUB STABS",
        "Echoes that feed on themselves, through a filter that opens by hand.",
        (2.3, 5.9),
        dub_stabs,
    ),
    Factory::new(
        "FLUTE ORBIT",
        "A flute, its fifth and its lower octave, wandering around the listener.",
        (2.5, 5.7),
        flute_orbit,
    ),
    Factory::new(
        "FOLD BASS",
        "A folder that each note of the bass opens anew.",
        (-12.9, 6.3),
        fold_bass,
    ),
    Factory::new(
        "BAND FAN",
        "Sixteen narrow bands that spread out of one place.",
        (-18.1, 6.3),
        band_fan,
    ),
    Factory::new(
        "INSIDE OUT",
        "A voice whose spectrum stands on its head, more and more.",
        (-2.9, 5.1),
        inside_out,
    ),
    Factory::new(
        "BROKEN DRUMS",
        "Drums cut into pieces that land in other places.",
        (-1.6, 5.5),
        broken_drums,
    ),
    Factory::new(
        "BACKWARDS",
        "A guitar whose strokes swell backwards, beside itself.",
        (0.8, 6.3),
        backwards,
    ),
    Factory::new(
        "METAL BARS",
        "Sticks on bars of metal: stiff strings, tuned to no piano.",
        (-4.8, 5.0),
        metal_bars,
    ),
    Factory::new(
        "LOW SHADOW",
        "Low strings that follow the pitch of a flute, an octave and two below.",
        (-1.2, 3.9),
        low_shadow,
    ),
    Factory::new(
        "WIND HARP",
        "Wind through strings. Four scenes, one chord each, and a slow way from one to the next.",
        (-10.1, 3.3),
        wind_harp,
    ),
    Factory::new(
        "SIXTEEN HEADS",
        "Sixteen heads on one tape, drawn together by hand until they are one.",
        (4.1, 6.5),
        sixteen_heads,
    ),
    Factory::new(
        "TWO STREAMS",
        "Drums and bass in one slot, a pad from the sidechain in the other, stepping back for them.",
        (1.3, 5.1),
        two_streams,
    ),
];

/// `what` of slot `slot` follows a formula.
fn formula(p: &mut Preset, slot: usize, what: Target, text: &str) {
    let text = Some(text.to_owned());
    p.mods.set_expression(Dest::slot(slot, what), text);
}

const fn at(knob: usize) -> Target {
    Target::Knob(knob as u8)
}

fn piano_halo() -> Preset {
    let strings =
        [110.0, 164.81, 220.0, 261.63, 329.63, 392.0, 493.88, 587.33].map(|hz| [hz, 7.0, 0.9]);
    let mut p = preset(
        "PIANO HALO",
        Topology::Serial,
        &[
            slot(Engine::Reson, &strings, &[(knob::reson::DAMP, 35.0)]),
            slot(Engine::Space, &[[3.0, -70.0, 1.4], [6.0, 70.0, 1.4]], &[]),
            off(Engine::Tape),
        ],
    );
    p.scene.slots[0].spread = 1.0;
    p.mix = 0.6;
    p.mods.agitate[0].knobs[agitate::FREQ] = 0.18;
    wire(&mut p, Origin::Agitate(0), Dest::slot(0, Target::Z), 0.25);
    p
}

fn drum_harp() -> Preset {
    // Around middle C; the note moves them all.
    let strings = [130.81, 196.0, 261.63, 311.13, 392.0, 523.25, 784.0].map(|hz| [hz, 0.9, 1.2]);
    let mut p = preset(
        "DRUM HARP",
        Topology::Serial,
        &[
            slot(
                Engine::Reson,
                &strings,
                &[(knob::reson::TRACK, 1.0), (knob::reson::DAMP, 22.0)],
            ),
            slot(Engine::Space, &[[1.5, -50.0, 1.2], [2.5, 50.0, 1.2]], &[]),
            off(Engine::Tape),
        ],
    );
    p.scene.slots[0].spread = 0.9;
    p.mix = 0.75;
    p
}

fn robot_choir() -> Preset {
    let chord = [
        110.0, 164.81, 220.0, 261.63, 329.63, 440.0, 523.25, 659.26, 880.0, 1318.5, 1760.0, 2637.0,
    ]
    .map(|hz| [hz, 3.0, 1.2]);
    let mut p = preset(
        "ROBOT CHOIR",
        Topology::Serial,
        &[
            slot(
                Engine::Loris,
                &chord,
                &[
                    (knob::loris::SHAPE, 55.0),
                    (knob::loris::REACT, 14.0),
                    (knob::loris::SELECT, 45.0),
                ],
            ),
            slot(Engine::Space, &[[2.0, -65.0, 1.3], [3.0, 65.0, 1.3]], &[]),
            off(Engine::Tape),
        ],
    );
    p.scene.slots[0].spread = 0.8;
    p.mix = 0.95;
    p
}

fn drum_gate() -> Preset {
    // The higher, the less there is of the pad and the louder its band.
    let bands = [90.0, 220.0, 480.0, 1000.0, 2100.0, 4200.0]
        .map(|hz: f32| [hz, 12.0, 1.2 * (hz / 90.0).powf(0.45)]);
    let mut p = preset(
        "DRUM GATE",
        Topology::Serial,
        &[
            slot(
                Engine::Chisel,
                &bands,
                &[
                    (knob::chisel::PHASE_MODE, 1.0),
                    (knob::chisel::X_ENV, 100.0),
                ],
            ),
            slot(
                Engine::Tape,
                &[[0.45, 3500.0, 1.0]],
                &[(knob::tape::FEEDBACK, 45.0)],
            ),
            off(Engine::Space),
        ],
    );
    p.scene.slots[0].spread = 0.9;
    p.scene.slots[1].mix = 0.3;
    p.mix = 1.0;
    p
}

fn voice_to_guitar() -> Preset {
    let mut p = preset(
        "VOICE TO GUITAR",
        Topology::Serial,
        &[
            slot(
                Engine::Loris,
                &[[0.0, 0.0, 1.4]; 16],
                &[(knob::loris::MODE, 1.0), (knob::loris::PARTIALS, 0.0)],
            ),
            slot(Engine::Space, &[[1.5, -45.0, 1.2], [2.0, 45.0, 1.2]], &[]),
            off(Engine::Tape),
        ],
    );
    // In MORPH, a partial in the middle of the pad stays as it was found.
    p.scene.slots[0].bank.x.0.fill(0.5);
    p.scene.slots[0].bank.y.0.fill(0.5);
    p.scene.slots[0].spread = 0.7;
    formula(&mut p, 0, at(knob::loris::MORPH), "= m1");
    // The guitar dies away where the voice holds on.
    wire(&mut p, Origin::Control(0), Dest::slot(0, Target::Z), 0.15);
    p.regime = LatencyRegime::Spectral;
    p.mix = 1.0;
    p
}

fn frozen_bells() -> Preset {
    let heads = [
        [0.4, 0.0, 1.2],
        [0.7, -12.0, 1.0],
        [1.1, 12.0, 0.7],
        [1.6, 0.0, 1.0],
        [0.9, 7.0, 0.7],
    ];
    let mut p = preset(
        "FROZEN BELLS",
        Topology::Serial,
        &[
            slot(Engine::Grain, &heads, &[(knob::grain::WINDOW, 420.0)]),
            slot(Engine::Space, &[[2.0, -80.0, 1.6], [4.0, 80.0, 1.6]], &[]),
            off(Engine::Tape),
        ],
    );
    p.scene.slots[0].spread = 1.0;
    p.mix = 0.85;
    // Above the middle, FREEZE is on.
    p.mods.agitate[0].knobs[agitate::FREQ] = 0.19;
    p.mods.agitate[0].knobs[agitate::JITTER] = 0.5;
    formula(&mut p, 0, Target::Flag, "= 0.6 + ag1");
    p
}

fn shimmer() -> Preset {
    let mut p = preset(
        "SHIMMER",
        Topology::FeedbackLoop,
        &[
            slot(
                Engine::Grain,
                &[[0.18, 12.0, 1.3], [0.31, 7.0, 0.8], [0.43, 12.0, 1.0]],
                &[(knob::grain::WINDOW, 220.0), (knob::grain::ROTATE, 50.0)],
            ),
            slot(
                Engine::Tape,
                &[[0.21, 5000.0, 0.9], [0.37, 3500.0, 0.8]],
                &[(knob::tape::FEEDBACK, 40.0), (knob::tape::ROTATE, 50.0)],
            ),
            slot(Engine::Space, &[[2.0, -80.0, 1.7], [3.5, 80.0, 1.7]], &[]),
        ],
    );
    p.scene.feedback = 0.75;
    p.scene.slots[0].spread = 1.0;
    p.mix = 0.8;
    p
}

fn tape_stop() -> Preset {
    let mut p = preset(
        "TAPE STOP",
        Topology::Serial,
        &[
            slot(
                Engine::Tape,
                &[[0.012, 14_000.0, 1.0]],
                &[(knob::tape::FEEDBACK, 0.0)],
            ),
            off(Engine::Reson),
            off(Engine::Space),
        ],
    );
    // At 0.4737 the tape runs at its own speed.
    formula(&mut p, 0, at(knob::tape::SPEED), "= 0.4737 * (1 - m1)");
    p.macros[0][array::dsp::mod_dag::control::SMOOTH] = 0.15;
    p.mix = 1.0;
    p
}

fn dub_stabs() -> Preset {
    let mut p = preset(
        "DUB STABS",
        Topology::Serial,
        &[
            slot(
                Engine::Tape,
                &[[0.45, 700.0, 1.3], [0.9, 1200.0, 1.0]],
                &[
                    (knob::tape::FEEDBACK, 72.0),
                    (knob::tape::Q, 3.0),
                    (knob::tape::ROTATE, 60.0),
                ],
            ),
            slot(Engine::Space, &[[2.0, -60.0, 1.4], [4.0, 60.0, 1.4]], &[]),
            off(Engine::Reson),
        ],
    );
    p.scene.slots[0].spread = 1.0;
    p.mix = 0.75;
    p.scene.slots[0].mix = 0.9;
    wire(&mut p, Origin::Control(0), Dest::slot(0, Target::Y), 0.4);
    p.mods.agitate[0].knobs[agitate::FREQ] = 0.3;
    wire(&mut p, Origin::Agitate(0), Dest::slot(0, Target::Y), 0.08);
    p
}

fn flute_orbit() -> Preset {
    let mut p = preset(
        "FLUTE ORBIT",
        Topology::Serial,
        &[
            slot(
                Engine::Grain,
                &[[0.05, 0.0, 1.1], [0.09, 7.0, 0.8], [0.13, -12.0, 0.8]],
                &[(knob::grain::WINDOW, 90.0)],
            ),
            slot(
                Engine::Space,
                &[[4.0, -60.0, 1.4], [7.0, 0.0, 1.4], [10.0, 60.0, 1.4]],
                &[(knob::space::DOPPLER, 60.0)],
            ),
            off(Engine::Tape),
        ],
    );
    p.mix = 0.9;
    p.mods.agitate[0].knobs[agitate::FREQ] = 0.24;
    p.mods.agitate[1].knobs[agitate::FREQ] = 0.2;
    wire(&mut p, Origin::Agitate(0), Dest::slot(1, Target::Y), 0.6);
    wire(&mut p, Origin::Agitate(1), Dest::slot(1, Target::X), 0.12);
    p
}

fn fold_bass() -> Preset {
    let mut p = preset(
        "FOLD BASS",
        Topology::Serial,
        &[
            slot(
                Engine::Space,
                &[[0.3, -12.0, 1.9], [0.3, 12.0, 1.9]],
                &[(knob::space::FOLD, 20.0), (knob::space::SYMMETRY, 25.0)],
            ),
            slot(
                Engine::Chisel,
                &[[110.0, 26.0, 1.2], [900.0, 20.0, 1.3], [3200.0, 14.0, 1.0]],
                &[(knob::chisel::PHASE_MODE, 1.0)],
            ),
            off(Engine::Tape),
        ],
    );
    p.mods.peak[0].trigger = Trigger::Flux;
    p.mods.peak[0].knobs[peak::TIME] = 0.5;
    p.mods.peak[0].knobs[peak::SLANT] = 0.05;
    wire(
        &mut p,
        Origin::Peak(0),
        Dest::slot(0, at(knob::space::FOLD)),
        0.55,
    );
    wire(&mut p, Origin::Control(0), Dest::slot(0, Target::Z), 0.2);
    p.mix = 0.85;
    p
}

fn band_fan() -> Preset {
    let bands: Vec<[f32; 3]> = (0..16)
        .map(|i| [90.0 * 1.42_f32.powi(i), 2.5, 2.4])
        .collect();
    let mut p = preset(
        "BAND FAN",
        Topology::Serial,
        &[
            slot(Engine::Chisel, &bands, &[(knob::chisel::SLOPE, 1.5)]),
            slot(Engine::Space, &[[1.0, -70.0, 1.3], [1.6, 70.0, 1.3]], &[]),
            off(Engine::Tape),
        ],
    );
    p.scene.slots[0].spread = 1.0;
    p.regime = LatencyRegime::Spectral;
    formula(
        &mut p,
        0,
        Target::X,
        "= clamp(0.45 + spread(i) * (0.03 + 0.42 * m1), 0, 1)",
    );
    p.mix = 0.9;
    p
}

fn inside_out() -> Preset {
    let mut p = preset(
        "INSIDE OUT",
        Topology::Serial,
        &[
            slot(
                Engine::Chisel,
                &[[700.0, 40.0, 1.4]],
                &[(knob::chisel::SLOPE, 3.0)],
            ),
            slot(
                Engine::Tape,
                &[[0.3, 3000.0, 1.0], [0.45, 2200.0, 0.9]],
                &[(knob::tape::FEEDBACK, 40.0), (knob::tape::ROTATE, 40.0)],
            ),
            off(Engine::Space),
        ],
    );
    formula(&mut p, 0, at(knob::chisel::FLIP), "= m1");
    p.regime = LatencyRegime::Spectral;
    p.scene.slots[1].mix = 0.3;
    p.mix = 1.0;
    p
}

fn broken_drums() -> Preset {
    let mut p = preset(
        "BROKEN DRUMS",
        Topology::Serial,
        &[
            slot(
                Engine::Grain,
                &[[0.15, 0.0, 1.1], [0.3, 12.0, 0.7], [0.45, -7.0, 0.9]],
                &[
                    (knob::grain::WINDOW, 75.0),
                    (knob::grain::DETECT, 0.0),
                    (knob::grain::FEEDBACK, 40.0),
                ],
            ),
            off(Engine::Reson),
            slot(Engine::Space, &[[0.8, -40.0, 1.3], [1.2, 40.0, 1.3]], &[]),
        ],
    );
    p.scene.slots[0].spread = 1.0;
    p.mods.agitate[0].knobs = [0.55, 0.0, 0.5, 0.0, 0.6];
    wire(&mut p, Origin::Agitate(0), Dest::slot(0, Target::X), 0.12);
    // A step up or down now and then, with a random hit.
    p.mods.peak[0].trigger = Trigger::Flux;
    p.mods.peak[0].poly = true;
    p.mods.peak[0].knobs[peak::TIME] = 0.45;
    p.mods.peak[0].knobs[peak::REPEAT] = 0.2;
    p.mods.peak[0].knobs[peak::CHANCE] = 0.4;
    wire(&mut p, Origin::Peak(0), Dest::slot(0, Target::Y), 0.125);
    p.mix = 0.8;
    p
}

fn backwards() -> Preset {
    let mut p = preset(
        "BACKWARDS",
        Topology::Serial,
        &[
            slot(
                Engine::Grain,
                &[[1.2, 0.0, 1.2], [1.8, 12.0, 0.6], [2.4, 0.0, 0.8]],
                &[
                    (knob::grain::WINDOW, 1200.0),
                    (knob::grain::RATE, -100.0),
                    (knob::grain::DETECT, 0.0),
                ],
            ),
            slot(Engine::Space, &[[3.0, -70.0, 1.5], [4.5, 70.0, 1.5]], &[]),
            off(Engine::Tape),
        ],
    );
    p.scene.slots[0].spread = 1.0;
    p.mix = 0.9;
    p
}

fn metal_bars() -> Preset {
    let bars = [
        146.0, 159.0, 178.0, 219.0, 232.0, 292.0, 318.0, 356.0, 438.0, 584.0,
    ]
    .map(|hz| [hz, 2.8, 1.3]);
    let mut p = preset(
        "METAL BARS",
        Topology::Serial,
        &[
            slot(
                Engine::Reson,
                &bars,
                &[
                    (knob::reson::WARP, 82.0),
                    (knob::reson::DAMP, 12.0),
                    (knob::reson::PHASE, 35.0),
                ],
            ),
            slot(Engine::Space, &[[1.5, -60.0, 1.3], [3.0, 60.0, 1.3]], &[]),
            off(Engine::Tape),
        ],
    );
    p.scene.slots[0].spread = 1.0;
    // Each stroke finds other bars awake.
    p.mods.agitate[0].knobs = [0.42, 0.2, 0.5, 0.0, 0.3];
    for _ in 0..2 {
        wire(&mut p, Origin::Agitate(0), Dest::slot(0, Target::Z), 0.35);
    }
    p.mix = 0.8;
    p
}

fn low_shadow() -> Preset {
    let mut p = preset(
        "LOW SHADOW",
        Topology::ParallelMerge,
        &[
            slot(
                Engine::Reson,
                &[[65.41, 0.8, 1.3], [130.81, 0.8, 1.3], [196.0, 0.5, 0.9]],
                &[(knob::reson::TRACK, 2.0), (knob::reson::DAMP, 30.0)],
            ),
            slot(
                Engine::Grain,
                &[[0.08, -12.0, 1.3], [0.12, -24.0, 1.1]],
                &[(knob::grain::WINDOW, 110.0)],
            ),
            slot(Engine::Space, &[[1.5, -45.0, 1.4], [2.2, 45.0, 1.4]], &[]),
        ],
    );
    p.mix = 0.75;
    p
}

fn wind_harp() -> Preset {
    const CHORDS: [[f32; 8]; 4] = [
        [110.0, 164.81, 220.0, 261.63, 329.63, 493.88, 659.26, 880.0],
        [87.31, 174.61, 220.0, 261.63, 349.23, 523.25, 659.26, 880.0],
        [130.81, 196.0, 261.63, 329.63, 392.0, 493.88, 587.33, 783.99],
        [98.0, 146.83, 246.94, 293.66, 392.0, 440.0, 587.33, 739.99],
    ];
    let harp = |chord: [f32; 8]| {
        let mut p = preset(
            "WIND HARP",
            Topology::Serial,
            &[
                slot(
                    Engine::Reson,
                    &chord.map(|hz| [hz, 5.0, 1.0]),
                    &[(knob::reson::DAMP, 15.0)],
                ),
                slot(Engine::Space, &[[3.0, -75.0, 1.4], [5.0, 75.0, 1.4]], &[]),
                off(Engine::Tape),
            ],
        );
        p.scene.slots[0].spread = 1.0;
        p
    };
    let mut p = harp(CHORDS[0]);
    for (cell, chord) in p.grid.iter_mut().zip(CHORDS) {
        *cell = Some(Box::new(harp(chord).scene));
    }
    p.mods.agitate[0].knobs[agitate::FREQ] = 0.25;
    wire(&mut p, Origin::Agitate(0), Dest::slot(0, Target::Z), 0.3);
    p.mix = 0.95;
    p
}

fn sixteen_heads() -> Preset {
    let heads: Vec<[f32; 3]> = (0..16)
        .map(|i| {
            let i = i as f32;
            [0.075 * (i + 1.0), 600.0 * 1.2_f32.powf(i), 1.2]
        })
        .collect();
    let mut p = preset(
        "SIXTEEN HEADS",
        Topology::Serial,
        &[
            slot(
                Engine::Tape,
                &heads,
                &[(knob::tape::FEEDBACK, 25.0), (knob::tape::Q, 1.5)],
            ),
            slot(Engine::Space, &[[1.5, -60.0, 1.3], [2.5, 60.0, 1.3]], &[]),
            off(Engine::Reson),
        ],
    );
    p.scene.slots[0].spread = 1.0;
    formula(
        &mut p,
        0,
        Target::X,
        "= 0.42 + (0.26 * i + 0.01) * (1 - m1)",
    );
    // Together they are louder than apart.
    wire(&mut p, Origin::Control(0), Dest::slot(0, Target::Z), -0.2);
    p.mix = 0.8;
    p
}

fn two_streams() -> Preset {
    let mut p = preset(
        "TWO STREAMS",
        Topology::ParallelMerge,
        &[
            slot(
                Engine::Chisel,
                &[[70.0, 24.0, 0.7], [420.0, 18.0, 1.0], [3600.0, 26.0, 1.6]],
                &[(knob::chisel::PHASE_MODE, 1.0)],
            ),
            slot(
                Engine::Grain,
                &[[0.12, 12.0, 1.4], [0.24, 0.0, 1.9], [0.36, 7.0, 1.1]],
                &[(knob::grain::WINDOW, 160.0), (knob::grain::FEEDBACK, 35.0)],
            ),
            slot(Engine::Space, &[[1.0, -70.0, 1.3], [1.6, 70.0, 1.3]], &[]),
        ],
    );
    p.scene.slots[1].source = Source::Sidechain;
    p.scene.slots[1].spread = 1.0;
    // The pad steps back when the drums are loud.
    wire(&mut p, Origin::Amp, Dest::slot(1, Target::Z), -0.3);
    p.mix = 0.85;
    p
}
