//! FOLD and what gets it dirty.

use super::prelude::*;

pub const PRESETS: [Factory; 10] = [
    Factory::new(
        "WARM CREASE",
        "A little weight and a little edge. M1: more.",
        (-6.1, 6.0),
        || {
            serial([
                space([[0.0, 0.0, 1.2]])
                    .set(space::FOLD, 14.0)
                    .set(space::SYMMETRY, 25.0),
                chisel([[20.0, 52.0, 1.0]]).set(chisel::PHASE_MODE, 1.0),
                room(0.3, 0.5),
            ])
            .m1(a(space::FOLD), 0.35)
            .mix(75.0)
            .done()
        },
    ),
    Factory::new(
        "HARD CREASE",
        "Folds the wave many times over. M1: once more.",
        (-7.0, 5.4),
        || {
            serial([
                space([[0.0, 0.0, 1.4]]).set(space::FOLD, 55.0),
                chisel([[20.0, 48.0, 1.0]]).set(chisel::PHASE_MODE, 1.0),
                room(0.3, 0.6),
            ])
            .m1(a(space::FOLD), 0.38)
            .mix(70.0)
            .done()
        },
    ),
    Factory::new(
        "LEANING TUBE",
        "Bends one side of the wave only. M1: leans further.",
        (-6.6, 5.8),
        || {
            serial([
                space([[0.0, 0.0, 1.3]])
                    .set(space::FOLD, 24.0)
                    .set(space::SYMMETRY, 45.0),
                chisel([[20.0, 50.0, 1.0]]).set(chisel::PHASE_MODE, 1.0),
                room(0.3, 0.6),
            ])
            .m1(a(space::SYMMETRY), 0.55)
            .m1(a(space::FOLD), 0.15)
            .mix(80.0)
            .done()
        },
    ),
    Factory::new(
        "MIDDLE BURNS",
        "Dirt in the middle, the rest stays clean. M1: hotter.",
        (-1.3, 3.2),
        || {
            serial([
                chisel([[750.0, 18.0, 1.4]]).set(chisel::PHASE_MODE, 1.0),
                space([[0.0, 0.0, 1.4]]).set(space::FOLD, 34.0),
                room(0.4, 0.8).mix(100.0),
            ])
            .m1(b(space::FOLD), 0.45)
            .mix(45.0)
            .done()
        },
    ),
    Factory::new(
        "TOUCH TO TEAR",
        "Clean when soft, torn when loud. M1: tears sooner.",
        (-5.3, 5.1),
        || {
            serial([
                space([[0.0, 0.0, 1.2]]).set(space::FOLD, 2.0),
                chisel([[20.0, 50.0, 1.0]]).set(chisel::PHASE_MODE, 1.0),
                room(0.3, 0.6),
            ])
            .wire(Amp, a(space::FOLD), 0.5)
            .m1(a(space::FOLD), 0.3)
            .done()
        },
    ),
    Factory::new(
        "RUSTY CHIMES",
        "Struck metal, then sandpaper. M1: coarser.",
        (-1.2, 4.2),
        || {
            serial([
                reson(notes(&[60.0, 67.0, 70.0, 74.0, 81.0], 1.8))
                    .set(reson::WARP, 70.0)
                    .wide(80.0),
                space([[0.0, -40.0, 1.0], [0.0, 40.0, 1.0]]).set(space::FOLD, 28.0),
                room(1.5, 2.5).mix(100.0),
            ])
            .m1(b(space::FOLD), 0.45)
            .mix(60.0)
            .done()
        },
    ),
    Factory::new(
        "LOW GROWL",
        "An animal under the floor. M1: it wakes up.",
        (-8.2, 6.1),
        || {
            serial([
                grain([[0.02, -12.0, 1.2]])
                    .set(grain::WINDOW, 45.0)
                    .set(grain::DETECT, 10.0),
                space([[0.0, 0.0, 1.3]])
                    .set(space::FOLD, 20.0)
                    .set(space::SYMMETRY, 30.0),
                chisel([[20.0, 32.0, 1.0]])
                    .set(chisel::BUMP, 35.0)
                    .set(chisel::PHASE_MODE, 1.0),
            ])
            .m1(b(space::FOLD), 0.4)
            .m1(c(Y), 0.12)
            .mix(60.0)
            .done()
        },
    ),
    Factory::new(
        "LOST STATION",
        "Radio from far away, fading in and out. M1: loses the signal.",
        (2.6, 4.5),
        || {
            serial([
                chisel([[1300.0, 22.0, 1.5]])
                    .set(chisel::PHASE_MODE, 1.0)
                    .set(chisel::BUMP, 25.0),
                space([[0.0, 0.0, 1.3]]).set(space::FOLD, 25.0),
                tape([[0.03, 4000.0, 1.0]]).set(tape::FEEDBACK, 0.0),
            ])
            .drift(0, 2.0, a(X), 0.03)
            .drift(1, 5.0, c(Z), 0.2)
            .drift(2, 7.0, c(X), 0.004)
            .m1(a(Y), -0.12)
            .m1(c(Z), -0.2)
            .done()
        },
    ),
    Factory::new(
        "OCTAVE DIRT",
        "One octave up and one down, crushed together. M1: crushes.",
        (-6.6, 5.1),
        || {
            serial([
                grain([[0.016, 12.0, 0.9], [0.016, -12.0, 1.1]])
                    .set(grain::WINDOW, 32.0)
                    .wide(20.0),
                space([[0.0, 0.0, 1.2]]).set(space::FOLD, 18.0),
                room(0.4, 0.7).mix(100.0),
            ])
            .m1(b(space::FOLD), 0.5)
            .mix(55.0)
            .done()
        },
    ),
    Factory::new(
        "SCORCHED TAPE",
        "The echoes are more broken than the sound. M1: repeats.",
        (-5.3, 5.1),
        || {
            serial([
                space([[0.0, 0.0, 1.2]]).set(space::FOLD, 32.0),
                taps([[0.23, 1900.0, 1.0], [0.46, 1300.0, 0.9]])
                    .set(tape::FEEDBACK, 50.0)
                    .set(tape::Q, 1.0)
                    .wide(90.0),
                room(1.0, 2.0),
            ])
            .m1(b(tape::FEEDBACK), 0.5)
            .m1(b(Z), 0.25)
            .mix(45.0)
            .done()
        },
    ),
];
