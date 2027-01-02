//! FEEDBACK: slots that hear themselves.

use super::prelude::*;

pub const PRESETS: [Factory; 10] = [
    Factory::new(
        "RISING FIFTHS",
        "Climbs by a fifth on every round. M1: more rounds.",
        (3.5, 5.2),
        || {
            around(
                45.0,
                [
                    grain([[0.3, 7.0, 1.0]]).set(grain::WINDOW, 160.0),
                    tape([[0.15, 5000.0, 0.9]]).set(tape::FEEDBACK, 0.0),
                    room(1.5, 2.5),
                ],
            )
            .m1(c(Z), 0.12)
            .mix(50.0)
            .done()
        },
    ),
    Factory::new(
        "SINKING HALL",
        "Each round is a step lower. M1: sinks faster.",
        (18.0, 5.9),
        || {
            around(
                50.0,
                [
                    grain([[0.22, -2.0, 0.9], [0.37, -2.0, 0.9]])
                        .set(grain::WINDOW, 240.0)
                        .wide(100.0),
                    tape(each(5, |i| [0.05 * 1.5_f32.powf(i), 3800.0, 0.9]))
                        .set(tape::FEEDBACK, 20.0)
                        .wide(100.0),
                    room(3.0, 5.0),
                ],
            )
            .m1(a(Y), -0.052)
            .mix(50.0)
            .done()
        },
    ),
    Factory::new(
        "RINGING PIPE",
        "A comb inside a loop. M1: tunes the pipe.",
        (-1.0, 5.9),
        || {
            around(
                35.0,
                [
                    reson(notes(&[50.0, 57.0], 0.5)).set(reson::DAMP, 35.0),
                    tape([[0.021, 5000.0, 0.9]]).set(tape::FEEDBACK, 0.0),
                    room(0.5, 0.9),
                ],
            )
            .m1(a(X), 0.091)
            .mix(60.0)
            .done()
        },
    ),
    Factory::new(
        "SLOW BLOOM",
        "Grows long after you stop. M1: grows longer.",
        (18.0, 5.5),
        || {
            around(
                58.0,
                [
                    tape(each(6, |i| [0.19 * 1.35_f32.powf(i), 2600.0, 0.95]))
                        .set(tape::FEEDBACK, 60.0)
                        .wide(100.0),
                    chisel([[700.0, 40.0, 1.0]]).set(chisel::PHASE_MODE, 1.0),
                    room(4.0, 7.0),
                ],
            )
            .m1(a(X), 0.12)
            .mix(50.0)
            .done()
        },
    ),
    Factory::new(
        "WHISTLER",
        "A narrow band that nearly takes off. M1: its pitch.",
        (3.4, 4.5),
        || {
            around(
                30.0,
                [
                    chisel([[880.0, 10.0, 2.0]])
                        .set(chisel::PHASE_MODE, 1.0)
                        .set(chisel::BUMP, 20.0),
                    tape([[0.012, 9000.0, 0.9]]).set(tape::FEEDBACK, 0.0),
                    room(0.8, 1.4),
                ],
            )
            .m1(a(X), 0.12)
            .drift(0, 0.6, a(X), 0.02)
            .mix(45.0)
            .done()
        },
    ),
    Factory::new(
        "PALE COPY",
        "Every repeat is made of fewer partials. M1: more breath.",
        (3.5, 7.6),
        || {
            around(
                45.0,
                [
                    loris(notes(&[52.0, 57.0, 59.0, 64.0, 69.0, 71.0, 76.0], 10.0))
                        .set(loris::REACT, 90.0)
                        .wide(80.0),
                    tape([[0.34, 3000.0, 1.0]]).set(tape::FEEDBACK, 0.0),
                    room(2.0, 4.0),
                ],
            )
            .m1(a(Y), 0.6)
            .mix(60.0)
            .done()
        },
    ),
    Factory::new(
        "MELTING CLOCK",
        "Repeats lose their grip on pitch. M1: all of it.",
        (8.9, 5.3),
        || {
            around(
                52.0,
                [
                    tape([[0.4, 4500.0, 1.0]]).set(tape::FEEDBACK, 0.0),
                    grain([[0.09, 0.0, 1.0], [0.13, 0.0, 0.9]])
                        .set(grain::WINDOW, 180.0)
                        .wide(80.0),
                    room(1.5, 2.5),
                ],
            )
            .drift(0, 0.7, b(Y), 0.012)
            .m1(b(Y), -0.03)
            .mix(50.0)
            .done()
        },
    ),
    Factory::new(
        "STAIR OF FOURTHS",
        "Up a fourth, down an octave, again. M1: in reverse.",
        (3.6, 4.5),
        || {
            around(
                50.0,
                [
                    grain([[0.25, 5.0, 1.0], [0.5, -12.0, 0.8]])
                        .set(grain::WINDOW, 200.0)
                        .wide(100.0),
                    chisel([[20.0, 50.0, 1.0]]).set(chisel::PHASE_MODE, 1.0),
                    room(1.5, 2.5),
                ],
            )
            .m1(a(grain::RATE), -0.5)
            .mix(50.0)
            .done()
        },
    ),
    Factory::new(
        "THIN ICE",
        "Loses its bass on every round and starts to glitter. M1: thinner.",
        (6.8, 5.1),
        || {
            around(
                55.0,
                [
                    chisel([[4200.0, 36.0, 1.1]]).set(chisel::PHASE_MODE, 1.0),
                    grain([[0.17, 12.0, 0.9], [0.26, 0.0, 0.9]])
                        .set(grain::WINDOW, 90.0)
                        .wide(100.0),
                    room(2.0, 4.0),
                ],
            )
            .m1(a(X), 0.12)
            .mix(45.0)
            .done()
        },
    ),
    Factory::new(
        "LONG MEMORY",
        "Three seconds later it all comes back. M1: sooner.",
        (12.6, 5.1),
        || {
            around(
                65.0,
                [
                    tape([[1.5, 7000.0, 1.0], [3.0, 5000.0, 1.0]])
                        .set(tape::FEEDBACK, 0.0)
                        .wide(90.0),
                    space([[0.2, 0.0, 1.0]]).set(space::FOLD, 5.0),
                    room(1.0, 2.0),
                ],
            )
            .m1(a(X), -0.15)
            .mix(45.0)
            .done()
        },
    ),
];
