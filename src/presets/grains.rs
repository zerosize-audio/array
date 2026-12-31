//! GRAIN: heads that read at any pitch and in any direction.

use super::prelude::*;

pub const PRESETS: [Factory; 10] = [
    Factory::new(
        "CLOUD NINE",
        "Eight heads scattered over a second. M1: further back.",
        (8.0, 5.1),
        || {
            serial([
                grain(each(8, |i| {
                    [
                        0.12 + 0.13 * i,
                        if i % 3.0 == 0.0 { 12.0 } else { 0.0 },
                        1.0,
                    ]
                }))
                .set(grain::WINDOW, 220.0)
                .set(grain::FEEDBACK, 30.0)
                .wide(100.0),
                room(3.0, 5.0),
                none(),
            ])
            .drift(0, 2.0, a(X), 0.04)
            .m1(a(X), 0.2)
            .mix(60.0)
            .done()
        },
    ),
    Factory::new(
        "OCTAVE HAZE",
        "A soft octave above, over and over. M1: feeds it.",
        (13.2, 5.5),
        || {
            serial([
                grain([[0.18, 12.0, 1.0], [0.33, 12.0, 0.9], [0.5, 0.0, 0.8]])
                    .set(grain::WINDOW, 300.0)
                    .set(grain::FEEDBACK, 40.0)
                    .wide(90.0),
                tape([[0.27, 3000.0, 1.0], [0.41, 2200.0, 0.9]]).set(tape::FEEDBACK, 40.0),
                room(4.0, 7.0),
            ])
            .m1(a(grain::FEEDBACK), 0.35)
            .mix(50.0)
            .done()
        },
    ),
    Factory::new(
        "REVERSE HALO",
        "The last half second, backwards. M1: longer pieces.",
        (0.7, 5.5),
        || {
            serial([
                grain([[0.5, 0.0, 1.1], [0.9, 0.0, 0.9]])
                    .set(grain::RATE, -100.0)
                    .set(grain::WINDOW, 500.0)
                    .set(grain::DETECT, 0.0)
                    .wide(90.0),
                room(3.0, 6.0),
                none(),
            ])
            .m1(a(grain::WINDOW), 0.2)
            .m1(a(X), 0.1)
            .mix(55.0)
            .done()
        },
    ),
    Factory::new(
        "STUTTER GLASS",
        "Tiny grains with their own buzz. M1: further apart.",
        (-2.5, 7.0),
        || {
            serial([
                grain([[0.08, 0.0, 1.0], [0.16, 7.0, 0.8], [0.24, 12.0, 0.7]])
                    .set(grain::WINDOW, 28.0)
                    .set(grain::DETECT, 0.0)
                    .set(grain::FEEDBACK, 45.0)
                    .wide(80.0),
                room(1.0, 1.8),
                none(),
            ])
            .m1(a(X), 0.12)
            .m1(a(grain::FEEDBACK), 0.3)
            .mix(70.0)
            .done()
        },
    ),
    Factory::new(
        "SLOW MOTION",
        "Every moment lasts four times as long. M1: stands still.",
        (5.1, 5.3),
        || {
            serial([
                grain([[0.2, 0.0, 1.0], [0.6, 0.0, 1.0], [1.1, 0.0, 1.0]])
                    .set(grain::RATE, 25.0)
                    .set(grain::WINDOW, 420.0)
                    .wide(100.0),
                room(3.0, 5.0),
                none(),
            ])
            .m1(a(grain::RATE), -0.0625)
            .mix(75.0)
            .done()
        },
    ),
    Factory::new(
        "STACKED FIFTHS",
        "Four voices, a fifth between each. M1: pulls them together.",
        (1.8, 5.4),
        || {
            serial([
                grain([
                    [0.03, -12.0, 0.9],
                    [0.03, -5.0, 0.9],
                    [0.03, 7.0, 0.8],
                    [0.03, 14.0, 0.6],
                ])
                .set(grain::WINDOW, 90.0)
                .wide(80.0),
                room(1.0, 2.0),
                none(),
            ])
            .formula(a(Y), "= 0.51 + spread(i) * 0.14 * (1 - m1)")
            .mix(55.0)
            .done()
        },
    ),
    Factory::new(
        "SKIPPING DISC",
        "Each attack throws the needle somewhere else. M1: further.",
        (-2.6, 6.9),
        || {
            serial([
                grain([[0.1, 0.0, 1.0], [0.2, 0.0, 0.9]])
                    .set(grain::WINDOW, 70.0)
                    .set(grain::FEEDBACK, 20.0)
                    .wide(70.0),
                room(0.7, 1.2),
                none(),
            ])
            .formula(
                a(X),
                "= 0.15 + (0.25 + m1 * 0.2) * abs(sah(ag1, flux - 0.3))",
            )
            .drift_only(0, 8.0)
            .mix(75.0)
            .done()
        },
    ),
    Factory::new(
        "SLOW TWIN",
        "Someone larger, an octave down, always behind. M1: closer.",
        (0.1, 5.3),
        || {
            serial([
                grain([[0.35, -12.0, 1.1], [0.7, -12.0, 0.8]])
                    .set(grain::WINDOW, 380.0)
                    .wide(60.0),
                chisel([[20.0, 42.0, 1.0]]).set(chisel::PHASE_MODE, 1.0),
                room(2.0, 4.0),
            ])
            .m1(a(X), -0.2)
            .mix(50.0)
            .done()
        },
    ),
    Factory::new(
        "FREEZE FRAME",
        "M1 past the middle holds what is sounding.",
        (4.6, 4.8),
        || {
            serial([
                grain([
                    [0.15, 0.0, 1.0],
                    [0.27, 0.0, 1.0],
                    [0.41, 0.0, 1.0],
                    [0.58, 0.0, 1.0],
                ])
                .set(grain::WINDOW, 260.0)
                .wide(100.0),
                room(2.5, 4.5),
                none(),
            ])
            .formula(a(Flag), "= m1")
            .drift(0, 0.5, a(Z), 0.15)
            .mix(65.0)
            .done()
        },
    ),
    Factory::new(
        "PITCH RAIN",
        "Drops that fall on the notes of a scale. M1: heavier rain.",
        (12.2, 5.0),
        || {
            serial([
                grain(each(6, |i| [0.1 + 0.11 * i, 0.0, 1.0]))
                    .set(grain::WINDOW, 130.0)
                    .set(grain::FEEDBACK, 25.0)
                    .wide(100.0),
                tape([[0.375, 5000.0, 0.8]]).mix(30.0),
                room(3.0, 5.0),
            ])
            // Whole steps of 5 semitones from the middle: fourths, fifths and octaves of them.
            .formula(a(Y), "= 0.51 + quant(ag1 * (0.13 + m1 * 0.2), 19.6)")
            .drift_only(0, 3.0)
            .mix(55.0)
            .done()
        },
    ),
];
