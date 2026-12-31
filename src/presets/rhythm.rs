//! AGITATE and PEAK: what keeps time by itself.

use super::prelude::*;

pub const PRESETS: [Factory; 10] = [
    Factory::new(
        "CHOPPER",
        "Cuts everything into eighths at 120. M1: twice as fast.",
        (-4.4, 5.1),
        || {
            serial([
                tape([[0.004, 14_000.0, 1.0]]).set(tape::FEEDBACK, 0.0),
                none(),
                room(0.4, 0.7).mix(100.0),
            ])
            .formula(a(Z), "= 0.7 * clamp(40 * max(ag1, ag2 * m1), 0, 1)")
            .swing_only(0, 4.0)
            .swing_only(1, 8.0)
            .done()
        },
    ),
    Factory::new(
        "FOUR TREMOLOS",
        "Four bands, four speeds. M1: deeper.",
        (-0.2, 5.1),
        || {
            serial([
                chisel([
                    [110.0, 22.0, 1.4],
                    [440.0, 22.0, 1.4],
                    [1700.0, 22.0, 1.5],
                    [7000.0, 26.0, 1.6],
                ])
                .set(chisel::PHASE_MODE, 1.0)
                .wide(80.0),
                room(0.5, 0.9).mix(100.0),
                none(),
            ])
            .formula(
                a(Z),
                "= 0.52 + sin(i * 9 + ag1 * 0.5) * ag2 * (0.08 + 0.3 * m1)",
            )
            .swing_only(0, 0.5)
            .drift_only(1, 5.0)
            .done()
        },
    ),
    Factory::new(
        "RATCHET",
        "Each attack repeats five times. M1: how loud.",
        (2.3, 6.9),
        || {
            serial([
                tape([[0.07, 6000.0, 0.9]]).set(tape::FEEDBACK, 60.0),
                none(),
                room(0.6, 1.0),
            ])
            .hit(0, Trigger::Flux, 0.07, a(Z), 0.3)
            .peak(0, peak::REPEAT, 4.0)
            .m1(a(Z), 0.2)
            .mix(60.0)
            .done()
        },
    ),
    Factory::new(
        "WALKING FILTER",
        "Another band on every beat. M1: longer strides.",
        (-8.9, 5.3),
        || {
            serial([
                chisel([[800.0, 12.0, 2.2]])
                    .set(chisel::PHASE_MODE, 1.0)
                    .set(chisel::BUMP, 40.0),
                tape([[0.25, 5000.0, 0.8]]).mix(35.0),
                room(0.6, 1.1),
            ])
            .formula(a(X), "= 0.5 + sah(ag1, ag2) * (0.15 + 0.2 * m1)")
            .drift_only(0, 6.0)
            .swing_only(1, 4.0)
            .mix(90.0)
            .done()
        },
    ),
    Factory::new(
        "HIT THE ECHO",
        "Only the attacks reach the tape. M1: all of it does.",
        (-7.1, 6.0),
        || {
            serial([
                chisel([[1000.0, 60.0, 0.05]]).set(chisel::PHASE_MODE, 1.0),
                tape([[0.1875, 5000.0, 1.0], [0.375, 3500.0, 1.0]])
                    .set(tape::FEEDBACK, 55.0)
                    .set(tape::ROTATE, 40.0)
                    .wide(100.0),
                room(1.0, 2.0),
            ])
            .hit(0, Trigger::Flux, 0.12, a(Z), 0.55)
            .m1(a(Z), 0.4)
            .mix(50.0)
            .done()
        },
    ),
    Factory::new(
        "BREATHING PAD",
        "Swells between the notes. M1: a longer wash.",
        (17.1, 6.3),
        || {
            serial([
                grain([[0.2, 0.0, 1.0], [0.37, 12.0, 0.7], [0.6, 0.0, 0.9]])
                    .set(grain::WINDOW, 350.0)
                    .set(grain::FEEDBACK, 45.0)
                    .wide(100.0),
                tape(each(6, |i| [0.06 * 1.5_f32.powf(i), 4000.0, 1.0]))
                    .set(tape::FEEDBACK, 45.0)
                    .wide(100.0),
                room(2.0, 4.0).mix(100.0),
            ])
            .wire(Amp, c(Z), -0.35)
            .m1(b(tape::FEEDBACK), 0.5)
            .m1(b(X), 0.08)
            .mix(60.0)
            .done()
        },
    ),
    Factory::new(
        "COIN TOSS",
        "Half of the attacks jump an octave. M1: louder jumps.",
        (3.1, 7.1),
        || {
            serial([
                grain([[0.03, 0.0, 1.0], [0.03, 12.0, 0.4]])
                    .set(grain::WINDOW, 40.0)
                    .wide(60.0),
                tape([[0.25, 4500.0, 0.8]]).mix(30.0),
                room(0.8, 1.4),
            ])
            .hit(0, Trigger::Flux, 0.3, a(Y), 0.123)
            .peak(0, peak::CHANCE, 50.0)
            .m1(a(Z), 0.2)
            .mix(80.0)
            .done()
        },
    ),
    Factory::new(
        "THREE AGAINST 4",
        "Two strings struck in three, two in four. M1: longer strings.",
        (3.6, 7.1),
        || {
            serial([
                reson(notes(&[48.0, 55.0, 63.0, 70.0], 0.5))
                    .set(reson::DAMP, 20.0)
                    .wide(90.0),
                room(0.8, 1.4).mix(100.0),
                none(),
            ])
            .formula(
                a(Z),
                "= 0.55 * clamp(40 * (ag1 + (ag2 - ag1) * clamp(9 * (i - 0.4), 0, 1) - 0.3), 0, 1)",
            )
            .swing_only(0, 3.0)
            .swing_only(1, 4.0)
            .m1(a(Y), 0.3)
            .mix(75.0)
            .done()
        },
    ),
    Factory::new(
        "PULSE COMB",
        "A comb that knocks sixteen times a bar. M1: tunes it up.",
        (7.8, 8.1),
        || {
            serial([
                tape([[0.0045, 9000.0, 1.0], [0.009, 6000.0, 0.8]])
                    .set(tape::FEEDBACK, 70.0)
                    .wide(50.0),
                room(0.5, 0.9).mix(100.0),
                none(),
            ])
            .formula(a(Z), "= 0.25 + 0.4 * max(ag1, 0)")
            .swing_only(0, 8.0)
            .m1(a(X), -0.13)
            .mix(65.0)
            .done()
        },
    ),
    Factory::new(
        "STEP SHIFTER",
        "Changes key on every beat. M1: larger steps.",
        (1.8, 7.0),
        || {
            serial([
                grain([[0.05, 0.0, 1.0], [0.05, 0.0, 0.8]])
                    .set(grain::WINDOW, 60.0)
                    .wide(80.0),
                tape([[0.375, 4500.0, 0.8]]).mix(30.0),
                room(0.8, 1.4),
            ])
            .formula(a(Y), "= 0.51 + quant(sah(ag1, ag2) * (0.1 + 0.2 * m1), 49)")
            .drift_only(0, 7.0)
            .swing_only(1, 2.0)
            .mix(65.0)
            .done()
        },
    ),
];
