//! TAPE: up to 32 heads on one tape.

use super::prelude::*;

pub const PRESETS: [Factory; 10] = [
    Factory::new(
        "SLAP",
        "One short echo on worn tape. M1: later.",
        (7.7, 4.2),
        || {
            serial([
                tape([[0.095, 4200.0, 1.0]]).set(tape::FEEDBACK, 12.0),
                room(0.5, 0.9),
                none(),
            ])
            .m1(a(X), 0.08)
            .mix(40.0)
            .done()
        },
    ),
    Factory::new(
        "PING PONG",
        "From side to side, a little darker each time. M1: faster.",
        (3.0, 4.7),
        || {
            serial([
                tape([[0.25, 5000.0, 1.0], [0.5, 3800.0, 0.95]])
                    .set(tape::FEEDBACK, 85.0)
                    .set(tape::ROTATE, 100.0)
                    .wide(100.0),
                none(),
                none(),
            ])
            .m1(a(X), -0.12)
            .mix(45.0)
            .done()
        },
    ),
    Factory::new(
        "MIDNIGHT DUB",
        "Dark echoes with a resonant edge. M1: opens the filter.",
        (7.3, 4.2),
        || {
            serial([
                taps([[0.375, 520.0, 1.0], [0.75, 760.0, 0.9]])
                    .set(tape::FEEDBACK, 95.0)
                    .set(tape::Q, 4.0)
                    .wide(80.0),
                space([[0.5, 0.0, 0.9]]).set(space::FOLD, 10.0),
                room(2.0, 3.5).mix(100.0),
            ])
            .m1(a(Y), 0.4)
            .swing(0, 0.2, a(Y), 0.05)
            .mix(50.0)
            .done()
        },
    ),
    Factory::new(
        "SEASICK",
        "A motor on its last legs. M1: worse.",
        (9.2, 4.6),
        || {
            serial([
                tape([[0.06, 6000.0, 1.0], [0.21, 3000.0, 0.7]])
                    .set(tape::FEEDBACK, 20.0)
                    .wide(60.0),
                room(0.8, 1.4),
                none(),
            ])
            .swing(0, 0.7, a(X), 0.006)
            .drift(1, 6.0, a(X), 0.002)
            .formula(a(tape::SPEED), "= 0.4737 + ag1 * 0.03 * m1")
            .mix(75.0)
            .done()
        },
    ),
    Factory::new(
        "THREE HEADS",
        "The old machine: three heads, one loop. M1: tape speed.",
        (11.7, 4.3),
        || {
            serial([
                tape([
                    [0.125, 5500.0, 1.0],
                    [0.25, 4200.0, 0.9],
                    [0.375, 3200.0, 0.8],
                ])
                .set(tape::FEEDBACK, 42.0)
                .set(tape::ROTATE, 40.0)
                .wide(80.0),
                room(1.0, 2.0),
                none(),
            ])
            .m1(a(tape::SPEED), -0.2)
            .mix(42.0)
            .done()
        },
    ),
    Factory::new(
        "GOLDEN TAPS",
        "Sixteen taps that never fall together. M1: crowds them.",
        (12.3, 5.3),
        || {
            serial([
                tape(each(16, |i| {
                    [0.045 * 1.236_f32.powf(i), 9000.0 * 0.86_f32.powf(i), 1.0]
                }))
                .set(tape::FEEDBACK, 18.0)
                .wide(100.0),
                room(1.5, 3.0),
                none(),
            ])
            .m1(a(X), -0.12)
            .mix(50.0)
            .done()
        },
    ),
    Factory::new(
        "CELLAR ECHO",
        "Only the bass comes back. M1: more of the rest.",
        (-0.3, 4.7),
        || {
            serial([
                taps([[0.3, 180.0, 1.4], [0.45, 260.0, 1.2]])
                    .set(tape::FEEDBACK, 85.0)
                    .set(tape::Q, 1.5)
                    .wide(30.0),
                room(3.0, 5.0),
                none(),
            ])
            .m1(a(Y), 0.35)
            .mix(50.0)
            .done()
        },
    ),
    Factory::new(
        "HALF SPEED",
        "Fresh takes on a tape that runs too slow. M1: faster again.",
        (8.1, 6.4),
        || {
            serial([
                tape([[0.2, 7000.0, 1.0], [0.5, 5000.0, 0.9]])
                    .set(tape::SPEED, 0.5)
                    .set(tape::FADE, 60.0)
                    .set(tape::FEEDBACK, 30.0)
                    .wide(80.0),
                room(1.5, 2.5),
                none(),
            ])
            .m1(a(tape::SPEED), 0.263)
            .mix(60.0)
            .done()
        },
    ),
    Factory::new(
        "ENSEMBLE",
        "Six short lines that never agree. M1: agree less.",
        (-0.0, 6.2),
        || {
            serial([
                tape(each(6, |i| [0.009 + 0.0035 * i, 14_000.0, 1.0]))
                    .set(tape::FEEDBACK, 0.0)
                    .wide(100.0),
                room(0.5, 0.8),
                none(),
            ])
            .drift(0, 1.2, a(X), 0.007)
            .formula(a(Y), "= 0.95")
            .m1(a(X), 0.12)
            .mix(60.0)
            .done()
        },
    ),
    Factory::new(
        "JET WASH",
        "Two machines run against each other. M1: feeds the jet.",
        (1.8, 4.8),
        || {
            serial([
                tape([[0.004, 16_000.0, 1.0], [0.0072, 16_000.0, 0.9]])
                    .set(tape::FEEDBACK, 45.0)
                    .wide(60.0),
                room(0.4, 0.8),
                none(),
            ])
            .swing(0, 0.13, a(X), 0.07)
            .m1(a(tape::FEEDBACK), 0.35)
            .mix(50.0)
            .done()
        },
    ),
];
