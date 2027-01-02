//! Presets that need notes or a sidechain.

use super::prelude::*;

pub const PRESETS: [Factory; 10] = [
    Factory::new(
        "KEY STRINGS",
        "Notes tune the strings, the input strikes them. M1: longer.",
        (-5.8, 3.7),
        || {
            serial([
                reson(notes(&[48.0, 55.0, 60.0, 64.0, 67.0, 72.0], 1.2))
                    .set(reson::TRACK, 1.0)
                    .set(reson::DAMP, 20.0)
                    .wide(80.0),
                room(1.0, 2.0),
                none(),
            ])
            .m1(a(Y), 0.3)
            .mix(80.0)
            .done()
        },
    ),
    Factory::new(
        "PLUCK GATE",
        "A note lets a pluck of the input through, at its pitch. M1: longer.",
        (-1.8, 5.1),
        || {
            serial([
                reson(notes(&[60.0, 60.07, 72.0, 48.0], 1.5))
                    .set(reson::TRACK, 1.0)
                    .set(reson::EXCITER, 2.0)
                    .set(reson::DAMP, 15.0)
                    .wide(70.0),
                tape([[0.375, 4500.0, 0.8]]).mix(30.0),
                room(0.8, 1.5),
            ])
            .m1(a(Y), 0.3)
            .done()
        },
    ),
    Factory::new(
        "STRUCK BY SIDE",
        "The sidechain strikes the strings of a chord. M1: brighter.",
        (4.4, 6.9),
        || {
            serial([
                reson(notes(&[45.0, 52.0, 57.0, 60.0, 64.0, 69.0, 71.0], 1.0))
                    .set(reson::EXCITER, 1.0)
                    .set(reson::DAMP, 45.0)
                    .wide(90.0),
                room(1.0, 1.8),
                none(),
            ])
            .follow_side()
            // Something that goes on and on would pile up in the strings.
            .formula(a(Z), "= clamp(0.85 - 4 * amp, 0.2, 1)")
            .m1(a(reson::DAMP), -0.4)
            .mix(75.0)
            .done()
        },
    ),
    Factory::new(
        "SPLICED TWINS",
        "Partials between the input and the sidechain. M1: from one to the other.",
        (-1.7, 5.1),
        || {
            serial([
                loris(each(16, |_| [632.46, 50.0, 1.0]))
                    .set(loris::MODE, 1.0)
                    .set(loris::PARTIALS, 0.0)
                    .set(loris::MORPH, 25.0)
                    .wide(60.0),
                room(0.8, 1.5),
                none(),
            ])
            .spectral()
            .m1(a(loris::MORPH), 0.75)
            .done()
        },
    ),
    Factory::new(
        "SIDE TALKER",
        "The sidechain opens the bands of the input. M1: ducks them.",
        (0.3, 3.1),
        || {
            serial([
                chisel(each(12, |i| [160.0 * 1.42_f32.powf(i), 5.0, 1.4]))
                    .set(chisel::X_ENV, 100.0)
                    .set(chisel::PHASE_MODE, 1.0)
                    .wide(40.0),
                room(0.5, 0.9),
                none(),
            ])
            .m1(a(chisel::X_ENV), -1.0)
            .done()
        },
    ),
    Factory::new(
        "MAKE WAY",
        "Echoes step back when the sidechain plays. M1: further back.",
        (18.0, 7.5),
        || {
            serial([
                tape([
                    [0.25, 5000.0, 1.0],
                    [0.375, 4000.0, 0.9],
                    [0.5, 3000.0, 0.8],
                ])
                .set(tape::FEEDBACK, 45.0)
                .wide(100.0),
                room(1.5, 2.5).mix(100.0),
                none(),
            ])
            .follow_side()
            .formula(b(Z), "= clamp(0.62 - amp * (1.2 + 9 * m1), 0, 1)")
            .mix(60.0)
            .done()
        },
    ),
    Factory::new(
        "HARDER IS OLDER",
        "Velocity folds the sound, pressure opens it. M1: folds all.",
        (-6.2, 6.2),
        || {
            serial([
                space([[0.0, 0.0, 1.2]]).set(space::FOLD, 6.0),
                chisel([[20.0, 40.0, 1.0]])
                    .set(chisel::PHASE_MODE, 1.0)
                    .set(chisel::BUMP, 25.0),
                room(0.4, 0.8),
            ])
            .wire(Velocity, a(space::FOLD), 0.45)
            .wire(Pressure, b(Y), 0.15)
            .m1(a(space::FOLD), 0.4)
            .mix(85.0)
            .done()
        },
    ),
    Factory::new(
        "NOTE ECHO",
        "Every note throws the input into the tape. M1: a shorter tape.",
        (1.7, 5.5),
        || {
            serial([
                chisel([[1000.0, 60.0, 0.05]]).set(chisel::PHASE_MODE, 1.0),
                tape([[0.375, 4500.0, 1.0], [0.5, 3500.0, 0.9]])
                    .set(tape::FEEDBACK, 85.0)
                    .set(tape::ROTATE, 40.0)
                    .wide(100.0),
                room(1.0, 2.0),
            ])
            .hit(0, Trigger::Midi, 0.4, a(Z), 0.55)
            .m1(b(X), -0.15)
            .mix(50.0)
            .done()
        },
    ),
    Factory::new(
        "SIDE CLOUD",
        "Grains of the sidechain around the dry input. M1: higher.",
        (10.2, 4.3),
        || {
            serial([
                grain(each(6, |i| [0.09 + 0.1 * i, 0.0, 1.0]))
                    .set(grain::WINDOW, 200.0)
                    .set(grain::FEEDBACK, 30.0)
                    .wide(100.0)
                    .hears(Source::Sidechain),
                room(2.0, 4.0),
                none(),
            ])
            .drift(0, 2.0, a(X), 0.04)
            .m1(a(Y), 0.1225)
            .mix(45.0)
            .done()
        },
    ),
    Factory::new(
        "SLIDE GUITAR",
        "Slide bends the strings, notes tune them. M1: bends too.",
        (-2.1, 3.7),
        || {
            serial([
                reson(notes(&[48.0, 55.0, 60.0, 64.0], 2.5))
                    .set(reson::TRACK, 1.0)
                    .set(reson::DAMP, 12.0)
                    .wide(60.0),
                tape([[0.11, 4000.0, 0.8]]).mix(30.0),
                room(1.0, 1.8),
            ])
            .wire(Slide, a(X), 0.0152)
            .m1(a(X), 0.0152)
            .mix(75.0)
            .done()
        },
    ),
];
