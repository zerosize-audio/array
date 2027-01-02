//! SPACE: places, and the way between them.

use super::prelude::*;

pub const PRESETS: [Factory; 10] = [
    Factory::new(
        "SMALL ROOM",
        "First reflections of a wooden room. M1: a larger one.",
        (14.0, 4.5),
        || {
            serial([
                space([
                    [1.0, -40.0, 1.0],
                    [2.2, 60.0, 0.9],
                    [3.7, -80.0, 0.8],
                    [5.3, 30.0, 0.7],
                ])
                .set(space::AIR, 55.0),
                tape(each(8, |i| {
                    [0.011 * 1.37_f32.powf(i), 7000.0 * 0.85_f32.powf(i), 0.9]
                }))
                .set(tape::FEEDBACK, 30.0)
                .mix(60.0)
                .wide(100.0),
                room(0.6, 1.1),
            ])
            .m1(b(X), 0.14)
            .m1(b(tape::FEEDBACK), 0.3)
            .mix(40.0)
            .done()
        },
    ),
    Factory::new(
        "ORBIT",
        "Goes around your head every five seconds. M1: faster steps.",
        (-0.1, 5.1),
        || {
            serial([
                tape([[0.012, 9000.0, 1.0]]).set(tape::FEEDBACK, 0.0),
                none(),
                space([[2.0, 0.0, 1.4]]).set(space::DOPPLER, 60.0),
            ])
            .swing(0, 0.2, c(Y), 0.48)
            .drift(1, 1.5, c(X), 0.02)
            .m1(c(X), 0.12)
            .done()
        },
    ),
    Factory::new(
        "FLY BY",
        "Each attack passes you at speed. M1: from further away.",
        (-3.4, 5.2),
        || {
            serial([
                space([[0.5, -30.0, 1.3], [1.0, 30.0, 1.3]])
                    .set(space::DOPPLER, 120.0)
                    .set(space::AIR, 60.0),
                none(),
                none(),
            ])
            .hit(0, Trigger::Flux, 1.6, a(X), 0.12)
            .m1(a(X), 0.3)
            .swing(1, 0.3, a(Y), 0.25)
            .mix(90.0)
            .done()
        },
    ),
    Factory::new(
        "WIDE DOUBLE",
        "The same take twice, left and right. M1: a looser double.",
        (-0.7, 5.8),
        || {
            serial([
                grain([[0.018, -0.12, 1.0], [0.027, 0.12, 1.0]])
                    .set(grain::WINDOW, 60.0)
                    .wide(100.0),
                room(0.3, 0.6),
                none(),
            ])
            .m1(a(X), 0.05)
            .drift(0, 2.5, a(X), 0.008)
            .mix(60.0)
            .done()
        },
    ),
    Factory::new(
        "FAR FIELD",
        "Across a valley. M1: across two.",
        (18.0, 5.0),
        || {
            serial([
                tape([
                    [0.31, 2800.0, 1.0],
                    [0.52, 2000.0, 0.8],
                    [0.83, 1400.0, 0.7],
                ])
                .set(tape::FEEDBACK, 38.0)
                .wide(100.0),
                space([[12.0, -50.0, 1.8], [22.0, 70.0, 1.9], [34.0, -20.0, 2.0]])
                    .set(space::AIR, 85.0),
                none(),
            ])
            .m1(b(X), 0.3)
            .mix(45.0)
            .done()
        },
    ),
    Factory::new(
        "ROTOR",
        "A horn that turns in a cabinet. M1: brakes and speeds up.",
        (-2.5, 5.1),
        || {
            serial([
                chisel([[150.0, 32.0, 1.0], [1700.0, 34.0, 1.3]]).set(chisel::PHASE_MODE, 1.0),
                space([[0.8, 0.0, 1.0]]).set(space::FOLD, 8.0),
                space([[0.6, -20.0, 1.2], [0.9, 20.0, 1.2]]).set(space::DOPPLER, 12.0),
            ])
            .formula(c(Y), "= 0.5 + 0.4 * (ag1 * (1 - m1) + ag2 * m1)")
            .formula(c(X), "= 0.018 + 0.006 * (ag1 * (1 - m1) + ag2 * m1)")
            .swing_only(0, 0.9)
            .swing_only(1, 6.2)
            .done()
        },
    ),
    Factory::new(
        "TWO ROOMS",
        "A dry room on the left, a wet one on the right. M1: the door.",
        (0.9, 4.6),
        || {
            parallel([
                space([[0.6, -80.0, 1.3]]),
                tape(each(10, |i| {
                    [0.017 * 1.4_f32.powf(i), 6000.0 * 0.82_f32.powf(i), 1.0]
                }))
                .set(tape::FEEDBACK, 50.0),
                space([[1.0, -45.0, 1.4], [2.0, 45.0, 1.4]]),
            ])
            .m1(b(Z), -0.4)
            .m1(a(Z), 0.1)
            .mix(70.0)
            .done()
        },
    ),
    Factory::new(
        "TREMOLO WALK",
        "Comes and goes as it wanders. M1: walks away.",
        (-5.2, 4.5),
        || {
            serial([
                tape([[0.008, 12_000.0, 1.0]]).set(tape::FEEDBACK, 0.0),
                none(),
                space([[1.5, -30.0, 1.2], [2.0, 30.0, 1.2]]),
            ])
            .swing(0, 4.5, c(Z), 0.18)
            .drift(1, 0.5, c(Y), 0.3)
            .m1(c(X), 0.35)
            .done()
        },
    ),
    Factory::new(
        "BATHROOM TILE",
        "Hard walls close by. M1: harder.",
        (9.1, 3.6),
        || {
            serial([
                reson(each(10, |i| [47.0 * 1.31_f32.powf(i), 0.5, 1.0]))
                    .set(reson::DAMP, 28.0)
                    .set(reson::WARP, 35.0)
                    .wide(100.0),
                tape(each(5, |i| [0.007 * 1.6_f32.powf(i), 8000.0, 1.0]))
                    .set(tape::FEEDBACK, 35.0)
                    .mix(50.0),
                room(0.8, 1.5),
            ])
            .m1(a(Y), 0.2)
            .mix(35.0)
            .done()
        },
    ),
    Factory::new(
        "WEIGHTLESS",
        "Eight copies float without a floor. M1: lets go.",
        (12.5, 5.9),
        || {
            serial([
                tape(each(8, |i| [0.05 * 1.6_f32.powf(i), 5000.0, 1.0]))
                    .set(tape::FEEDBACK, 45.0)
                    .set(tape::ROTATE, 40.0)
                    .wide(100.0),
                space([
                    [2.0, -80.0, 1.2],
                    [4.0, -20.0, 1.2],
                    [6.0, 30.0, 1.2],
                    [9.0, 80.0, 1.2],
                ])
                .set(space::DOPPLER, 700.0),
                none(),
            ])
            .drift(0, 0.3, b(X), 0.05)
            .drift(1, 0.25, b(Y), 0.35)
            .m1(a(tape::FEEDBACK), 0.35)
            .m1(a(X), 0.12)
            .mix(55.0)
            .done()
        },
    ),
];
