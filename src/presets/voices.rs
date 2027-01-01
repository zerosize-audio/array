//! LORIS: oscillators that the input plays.

use super::prelude::*;

pub const PRESETS: [Factory; 10] = [
    Factory::new(
        "SINE GHOST",
        "What you play, in a few pure tones. M1: breath.",
        (2.1, 6.2),
        || {
            serial([
                loris(notes(
                    &[57.0, 60.0, 64.0, 67.0, 69.0, 72.0, 76.0, 81.0],
                    4.0,
                ))
                .set(loris::REACT, 60.0)
                .wide(80.0),
                tape([[0.42, 3500.0, 0.8]]).mix(35.0),
                room(3.0, 5.0),
            ])
            .m1(a(Y), 0.7)
            .mix(75.0)
            .done()
        },
    ),
    Factory::new(
        "CHORD MACHINE",
        "Sixteen tones of one chord, opened by your sound. M1: slower.",
        (5.7, 5.5),
        || {
            // Wide below and close above, over five octaves. More noise than this, in so many
            // tones, is a cloud.
            let chord = notes(
                &[
                    41.0, 48.0, 53.0, 57.0, 60.0, 64.0, 67.0, 69.0, 72.0, 76.0, 79.0, 81.0, 84.0,
                    88.0, 91.0, 96.0,
                ],
                1.0,
            );
            serial([
                loris(chord)
                    .set(loris::REACT, 20.0)
                    .set(loris::SELECT, 60.0)
                    .wide(90.0),
                room(1.5, 2.5).mix(25.0),
                none(),
            ])
            .m1(a(loris::REACT), 0.7)
            .mix(85.0)
            .done()
        },
    ),
    Factory::new(
        "OCTAVE CHOIR",
        "Voices an octave above the tones they hear. M1: two octaves.",
        (2.7, 6.1),
        || {
            serial([
                loris(each(12, |i| [hz(48.0 + 3.0 * i), 20.0, 1.0]))
                    .set(loris::RATIO, 2.0)
                    .set(loris::REACT, 80.0)
                    .wide(100.0),
                room(4.0, 7.0),
                none(),
            ])
            .m1(a(loris::RATIO), 0.5)
            .drift(0, 4.0, a(X), 0.001)
            .mix(55.0)
            .done()
        },
    ),
    Factory::new(
        "BREATH ORGAN",
        "Tuned air. M1: from air to tone.",
        (2.7, 8.3),
        || {
            serial([
                loris(notes(
                    &[43.0, 50.0, 55.0, 59.0, 62.0, 66.0, 71.0, 74.0],
                    75.0,
                ))
                .set(loris::REACT, 120.0)
                .wide(90.0),
                room(3.0, 6.0),
                none(),
            ])
            .m1(a(Y), -0.75)
            .drift(0, 0.8, a(Z), 0.15)
            .mix(80.0)
            .done()
        },
    ),
    Factory::new(
        "LOWER PARTNER",
        "Someone hums an octave below. M1: how loud.",
        (4.4, 6.0),
        || {
            serial([
                loris(each(12, |i| [hz(50.0 + 2.0 * i), 6.0, 0.5]))
                    .set(loris::RATIO, 0.5)
                    .set(loris::SELECT, 80.0)
                    .set(loris::REACT, 30.0)
                    .wide(20.0),
                room(0.5, 0.9),
                none(),
            ])
            .m1(a(Z), 0.25)
            .mix(50.0)
            .done()
        },
    ),
    Factory::new(
        "BELL FOUNDRY",
        "The crooked partials of a church bell. M1: a smaller bell.",
        (6.8, 6.0),
        || {
            let partials = [
                0.5, 1.0, 1.183, 1.506, 2.0, 2.514, 2.662, 3.011, 4.166, 5.433,
            ];
            serial([
                loris(partials.map(|r| [r * 262.0, 1.0, 1.0 / (0.6 + 0.4 * r)]))
                    .set(loris::REACT, 180.0)
                    .set(loris::SELECT, 30.0)
                    .wide(70.0),
                room(4.0, 7.0),
                none(),
            ])
            .m1(a(X), 0.06)
            .mix(75.0)
            .done()
        },
    ),
    Factory::new(
        "CLARINET CLUB",
        "Odd harmonics only, over one low note. M1: fuller tones.",
        (12.6, 11.0),
        || {
            serial([
                loris(each(8, |i| {
                    [hz(50.0) * (2.0 * i + 1.0), 6.0, 1.0 / (1.0 + 0.3 * i)]
                }))
                .set(loris::REACT, 25.0)
                .set(loris::SHAPE, 20.0),
                room(1.0, 2.0),
                none(),
            ])
            .m1(a(loris::SHAPE), 0.7)
            .mix(80.0)
            .done()
        },
    ),
    Factory::new(
        "WHISPERER",
        "Everything said again without a voice. M1: some voice.",
        (-0.9, 5.1),
        || {
            serial([
                loris(each(16, |i| [180.0 * 1.32_f32.powf(i), 100.0, 1.2]))
                    .set(loris::REACT, 8.0)
                    .set(loris::SELECT, 55.0)
                    .wide(50.0),
                room(0.6, 1.1),
                none(),
            ])
            .m1(a(Y), -0.8)
            .done()
        },
    ),
    Factory::new(
        "PARTIAL DRIFT",
        "Your sound rebuilt from sixteen partials that come loose. M1: looser.",
        (2.0, 5.2),
        || {
            serial([
                loris(each(16, |_| [632.46, 50.0, 1.0]))
                    .set(loris::MODE, 1.0)
                    .set(loris::PARTIALS, 0.0)
                    .wide(100.0),
                tape([[0.35, 4200.0, 0.8]]).mix(30.0),
                room(2.0, 3.5),
            ])
            .spectral()
            .drift_only(0, 1.0)
            // The middle leaves a partial where it was found.
            .formula(
                a(X),
                "= 0.5 + ag1 * (0.003 + m1 * 0.02) + spread(i) * m1 * 0.04",
            )
            .mix(80.0)
            .done()
        },
    ),
    Factory::new(
        "FIFTH SHADOW",
        "A fifth above, late and soft. M1: turns up the light.",
        (13.7, 5.3),
        || {
            serial([
                loris(each(14, |i| [hz(45.0 + 2.5 * i), 12.0, 1.0]))
                    .set(loris::RATIO, 1.5)
                    .set(loris::REACT, 200.0)
                    .wide(100.0),
                tape([[0.28, 1400.0, 1.0], [0.47, 1000.0, 0.9]]).set(tape::FEEDBACK, 35.0),
                room(3.0, 6.0),
            ])
            .m1(b(Y), 0.35)
            .mix(50.0)
            .done()
        },
    ),
];
