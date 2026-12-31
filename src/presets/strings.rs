//! RESON: strings, bars and plates that ring along.

use super::prelude::*;

pub const PRESETS: [Factory; 10] = [
    Factory::new(
        "SYMPATHY",
        "Twelve open strings ring along with you. M1: how long.",
        (-3.7, 2.5),
        || {
            let open = notes(
                &[
                    36.0, 43.0, 48.0, 52.0, 55.0, 60.0, 62.0, 64.0, 67.0, 72.0, 76.0, 79.0,
                ],
                2.5,
            );
            serial([
                reson(open).set(reson::DAMP, 30.0).wide(100.0),
                room(2.0, 4.5),
                none(),
            ])
            .m1(a(Y), 0.25)
            .drift(0, 0.4, a(Z), 0.15)
            .mix(55.0)
            .done()
        },
    ),
    Factory::new(
        "TWELVE STRING",
        "Six pairs, each a little apart. M1: further apart.",
        (-8.2, 2.6),
        || {
            let pairs = each(12, |i| {
                let note = [40.0, 45.0, 50.0, 55.0, 59.0, 64.0][i as usize / 2];
                [
                    hz(note + if i % 2.0 == 0.0 { -0.05 } else { 0.05 }),
                    2.0,
                    1.0,
                ]
            });
            serial([
                reson(pairs).set(reson::DAMP, 12.0).wide(90.0),
                room(1.0, 2.0),
                none(),
            ])
            .wire(Origin::Control(0), a(X), 0.004)
            .formula(a(reson::WARP), "= 0.05 + m1 * 0.35")
            .mix(60.0)
            .done()
        },
    ),
    Factory::new(
        "BOWED GLASS",
        "High plates that take their time. M1: bends the glass.",
        (13.8, 8.6),
        || {
            serial([
                reson(notes(&[72.0, 76.0, 79.0, 83.0, 86.0, 91.0], 9.0))
                    .set(reson::DAMP, 45.0)
                    .set(reson::WARP, 30.0)
                    .wide(100.0),
                room(4.0, 8.0),
                none(),
            ])
            .m1(a(reson::WARP), 0.5)
            .drift(0, 0.3, a(X), 0.002)
            .mix(65.0)
            .done()
        },
    ),
    Factory::new(
        "TUBULAR",
        "Long pipes struck by what you play. M1: larger pipes.",
        (0.2, 3.2),
        || {
            serial([
                reson(notes(&[41.0, 48.0, 56.0, 60.0, 65.0], 4.0))
                    .set(reson::WARP, 82.0)
                    .set(reson::DAMP, 18.0)
                    .wide(70.0),
                room(3.0, 5.0),
                none(),
            ])
            .m1(a(X), -0.091)
            .mix(60.0)
            .done()
        },
    ),
    Factory::new(
        "BUZZING BRIDGE",
        "Bright strings against a fretboard. M1: more buzz.",
        (-7.7, 2.0),
        || {
            serial([
                reson(notes(&[45.0, 52.0, 57.0, 64.0], 3.0))
                    .set(reson::DAMP, 4.0)
                    .set(reson::PHASE, 35.0),
                space([[0.5, 0.0, 1.0]])
                    .set(space::FOLD, 22.0)
                    .set(space::SYMMETRY, 40.0),
                room(1.0, 1.7).mix(100.0),
            ])
            .m1(b(space::FOLD), 0.35)
            .mix(60.0)
            .done()
        },
    ),
    Factory::new(
        "PREPARED",
        "Every string has something else stuck in it. M1: more of it.",
        (3.8, 4.8),
        || {
            serial([
                reson(notes(
                    &[43.0, 47.0, 50.0, 54.0, 59.0, 62.0, 66.0, 71.0],
                    0.7,
                ))
                .wide(80.0),
                room(0.8, 1.4),
                none(),
            ])
            .formula(
                a(reson::WARP),
                "= clamp(abs(sin(i * 5.3)) * (0.5 + m1 * 0.5), 0, 1)",
            )
            .formula(a(reson::DAMP), "= 0.1 + abs(sin(i * 3.1)) * 0.5")
            .mix(75.0)
            .done()
        },
    ),
    Factory::new(
        "OCTAVE TOWER",
        "One note in seven octaves. M1: climbs a fifth.",
        (0.8, 3.0),
        || {
            serial([
                reson(each(7, |i| [hz(24.0 + 12.0 * i), 4.0 - 0.45 * i, 1.0]))
                    .set(reson::DAMP, 25.0)
                    .set(reson::ROTATE, 30.0)
                    .wide(80.0),
                room(2.5, 4.0),
                none(),
            ])
            .m1(a(X), 0.0532)
            .mix(55.0)
            .done()
        },
    ),
    Factory::new(
        "SLACK STRINGS",
        "Loud notes pull the pitch down. M1: how far.",
        (-5.5, 7.1),
        || {
            serial([
                reson(notes(&[48.0, 55.0, 60.0, 63.0, 67.0, 70.0], 1.6))
                    .set(reson::DAMP, 20.0)
                    .wide(90.0),
                room(1.5, 2.5),
                none(),
            ])
            .wire(Amp, a(X), -0.03)
            .m1(a(X), -0.05)
            .mix(70.0)
            .done()
        },
    ),
    Factory::new(
        "MUTED MINOR",
        "A ninth chord under the palm of the hand. M1: lifts it.",
        (-6.8, 6.4),
        || {
            serial([
                reson(notes(&[45.0, 52.0, 55.0, 59.0, 60.0, 64.0], 0.18))
                    .set(reson::DAMP, 50.0)
                    .wide(70.0),
                room(0.8, 1.5),
                none(),
            ])
            .m1(a(Y), 0.45)
            .m1(a(reson::DAMP), -0.35)
            .mix(75.0)
            .done()
        },
    ),
    Factory::new(
        "HOLLOW REEDS",
        "Pipes without their even overtones. M1: opens them.",
        (2.6, 6.0),
        || {
            serial([
                reson(notes(&[50.0, 57.0, 62.0, 65.0, 69.0], 1.4))
                    .set(reson::PHASE, 100.0)
                    .set(reson::DAMP, 35.0)
                    .wide(85.0),
                tape([[0.31, 2600.0, 0.8]]).mix(35.0),
                room(2.0, 3.5),
            ])
            .m1(a(reson::PHASE), -1.0)
            .drift(0, 1.5, a(X), 0.0015)
            .mix(70.0)
            .done()
        },
    ),
];
