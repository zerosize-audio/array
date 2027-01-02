//! CHISEL: bands that pass, cut and mirror.

use super::prelude::*;

pub const PRESETS: [Factory; 10] = [
    Factory::new(
        "MOUTH",
        "Three formants. M1: closes the lips.",
        (-9.3, 5.1),
        || {
            serial([
                chisel([[700.0, 7.0, 3.9], [1200.0, 6.0, 3.4], [2600.0, 6.0, 3.0]])
                    .set(chisel::PHASE_MODE, 1.0)
                    .set(chisel::BUMP, 40.0),
                room(0.5, 1.0),
                none(),
            ])
            .m1(a(X), -0.12)
            .drift(0, 1.2, a(X), 0.02)
            .mix(100.0)
            .done()
        },
    ),
    Factory::new(
        "NOTCH FOREST",
        "Twelve narrow cuts that wander. M1: wider cuts.",
        (1.2, 5.6),
        || {
            serial([
                chisel(each(12, |i| [140.0 * 1.45_f32.powf(i), -3.0, 3.5]))
                    .set(chisel::PHASE_MODE, 1.0)
                    .wide(100.0),
                room(0.7, 1.2),
                none(),
            ])
            .drift(0, 0.35, a(X), 0.05)
            .m1(a(Y), -0.04)
            .done()
        },
    ),
    Factory::new(
        "TELEPHONE",
        "A small speaker in a small box. M1: a smaller one.",
        (-4.0, 4.9),
        || {
            serial([
                chisel([[1100.0, 30.0, 1.5]])
                    .set(chisel::SLOPE, 2.0)
                    .set(chisel::PHASE_MODE, 1.0),
                space([[0.2, 0.0, 1.2]]).set(space::FOLD, 18.0),
                room(0.4, 0.6).mix(100.0),
            ])
            .m1(a(Y), -0.16)
            .m1(b(space::FOLD), 0.2)
            .done()
        },
    ),
    Factory::new(
        "SLOW SWEEP",
        "A resonant low-pass on a six second swing. M1: opens it.",
        (-3.5, 5.1),
        || {
            serial([
                chisel([[20.0, 36.0, 1.0]])
                    .set(chisel::BUMP, 70.0)
                    .set(chisel::PHASE_MODE, 1.0),
                room(0.6, 1.0),
                none(),
            ])
            .swing(0, 0.16, a(Y), 0.13)
            .m1(a(Y), 0.15)
            .done()
        },
    ),
    Factory::new(
        "SPECTRUM LADDER",
        "Bands carried up the spectrum. M1: how far up.",
        (4.5, 4.4),
        || {
            serial([
                chisel(each(6, |i| [180.0 * 2.0_f32.powf(i), 8.0, 1.6]))
                    .set(chisel::SLOPE, 3.0)
                    .set(chisel::TRANSPOSE, 7.0)
                    .wide(90.0),
                tape([[0.24, 5200.0, 0.8], [0.36, 3000.0, 0.8]]).mix(35.0),
                room(1.0, 2.0),
            ])
            .spectral()
            .m1(a(chisel::TRANSPOSE), 0.35)
            .mix(75.0)
            .done()
        },
    ),
    Factory::new(
        "HALF MIRROR",
        "Half of each band stands on its head. M1: the rest.",
        (0.5, 4.7),
        || {
            serial([
                chisel([[220.0, 16.0, 1.2], [900.0, 18.0, 1.4], [3800.0, 20.0, 1.6]])
                    .set(chisel::FLIP, 50.0)
                    .set(chisel::SLOPE, 4.0)
                    .wide(60.0),
                room(0.8, 1.5),
                none(),
            ])
            .spectral()
            .m1(a(chisel::FLIP), 0.5)
            .mix(80.0)
            .done()
        },
    ),
    Factory::new(
        "THREE WAY DANCE",
        "Low, middle and high take turns. M1: a wilder dance.",
        (-6.3, 5.1),
        || {
            serial([
                chisel([[90.0, 30.0, 1.6], [800.0, 26.0, 2.2], [5000.0, 30.0, 2.4]])
                    .set(chisel::PHASE_MODE, 1.0)
                    .wide(70.0),
                room(0.6, 1.1).mix(100.0),
                none(),
            ])
            .drift_only(0, 3.0)
            .formula(a(Z), "= 0.45 + ag1 * (0.12 + m1 * 0.3)")
            .done()
        },
    ),
    Factory::new(
        "OPEN ON HIT",
        "Each attack throws the filter open. M1: always open.",
        (-2.4, 5.1),
        || {
            serial([
                chisel([[20.0, 24.0, 1.1]])
                    .set(chisel::BUMP, 45.0)
                    .set(chisel::PHASE_MODE, 1.0),
                room(0.5, 0.9),
                none(),
            ])
            .hit(0, Trigger::Flux, 0.35, a(Y), 0.3)
            .m1(a(Y), 0.3)
            .done()
        },
    ),
    Factory::new(
        "OTHER THROAT",
        "Moves the formants and leaves the timing. M1: from large to small.",
        (-0.9, 5.1),
        || {
            serial([
                chisel([[300.0, 24.0, 1.1], [1500.0, 24.0, 1.4], [6000.0, 24.0, 1.4]])
                    .set(chisel::TRANSPOSE, -5.0),
                room(0.5, 1.0),
                none(),
            ])
            .spectral()
            .m1(a(chisel::TRANSPOSE), 0.45)
            .done()
        },
    ),
    Factory::new(
        "HARMONIC COMB",
        "Bands on the overtones of what you play. M1: narrower.",
        (-4.2, 5.5),
        || {
            serial([
                chisel(each(8, |i| [hz(60.0) * (2.0 * i + 1.0), 4.0, 2.2]))
                    .set(chisel::TRACK, 1.0)
                    .set(chisel::PHASE_MODE, 1.0)
                    .wide(80.0),
                room(1.0, 1.8),
                none(),
            ])
            .m1(a(Y), -0.025)
            .mix(85.0)
            .done()
        },
    ),
];
