//! The phrases that the demos play: all of it made here, so nothing in it belongs to anyone.

use std::f32::consts::TAU;

use array::dsp::cursor::Rng;

use crate::headless::SR;

pub type Audio = Vec<[f32; 2]>;

/// One beat at 100 BPM, in seconds.
pub const BEAT: f32 = 0.6;

pub fn samples(seconds: f32) -> usize {
    (seconds * SR) as usize
}

pub fn hz(note: f32) -> f32 {
    440.0 * 2.0_f32.powf((note - 69.0) / 12.0)
}

/// Add `sound(t)` for `length` seconds from `at`, panned (-1 left, 1 right).
fn add(out: &mut Audio, at: f32, length: f32, pan: f32, mut sound: impl FnMut(f32) -> f32) {
    let angle = (pan + 1.0) * TAU / 8.0;
    let (l, r) = (angle.cos() * 1.414, angle.sin() * 1.414);
    let from = samples(at);
    let n = samples(length);
    for i in 0..n {
        let Some(o) = out.get_mut(from + i) else {
            break;
        };
        // No clicks at either end.
        let edge = (i as f32 / 48.0).min((n - i) as f32 / 240.0).min(1.0);
        let v = sound(i as f32 / SR) * edge;
        o[0] += v * l;
        o[1] += v * r;
    }
}

/// A plucked string: sines that die sooner the higher they are.
pub fn pluck(out: &mut Audio, at: f32, note: f32, level: f32, pan: f32) {
    let f = hz(note);
    add(out, at, 1.6, pan, |t| {
        (1..=12)
            .map(|h| {
                let h = h as f32;
                (TAU * f * h * t).sin() / h.powf(1.3) * (-t * (1.8 + 1.1 * h)).exp()
            })
            .sum::<f32>()
            * level
    });
}

/// An arpeggio over four chords.
pub fn arpeggio(bars: usize) -> Audio {
    let chords = [
        [57.0, 64.0, 69.0, 72.0],
        [53.0, 60.0, 69.0, 72.0],
        [48.0, 64.0, 67.0, 72.0],
        [55.0, 62.0, 67.0, 71.0],
    ];
    let order = [0, 2, 1, 3, 2, 1, 3, 2];
    let mut out = vec![[0.0; 2]; samples(bars as f32 * 4.0 * BEAT)];
    for step in 0..bars * 8 {
        let note = chords[step / 8 % 4][order[step % 8]];
        let accent = if step % 4 == 0 { 0.3 } else { 0.2 };
        let pan = if step % 2 == 0 { -0.3 } else { 0.3 };
        pluck(&mut out, step as f32 * BEAT / 2.0, note, accent, pan);
    }
    out
}

/// Soft chords of detuned saws, darker than they start.
pub fn chords(bars: usize) -> Audio {
    let chords = [
        [45.0, 60.0, 64.0, 67.0],
        [41.0, 57.0, 60.0, 64.0],
        [48.0, 55.0, 62.0, 64.0],
        [43.0, 59.0, 62.0, 66.0],
    ];
    let mut out = vec![[0.0; 2]; samples(bars as f32 * 4.0 * BEAT)];
    for bar in 0..bars {
        for (k, note) in chords[bar % 4].into_iter().enumerate() {
            for (cents, pan) in [(-7.0, -0.7), (7.0, 0.7)] {
                let f = hz(note + cents / 100.0);
                add(&mut out, bar as f32 * 4.0 * BEAT, 4.0 * BEAT, pan, |t| {
                    let swell = (t * 5.0).min(1.0) * ((4.0 * BEAT - t) * 4.0).min(1.0);
                    let bright = 0.35 + 0.65 * (-t * 1.5).exp();
                    (1..=18)
                        .map(|h| {
                            let h = h as f32;
                            (TAU * f * h * t + k as f32).sin() / h
                                * (-(h - 1.0) * 0.22 / bright).exp()
                        })
                        .sum::<f32>()
                        * swell
                        * 0.07
                });
            }
        }
    }
    out
}

/// Kick, snare and hats.
pub fn drums(bars: usize) -> Audio {
    let mut out = vec![[0.0; 2]; samples(bars as f32 * 4.0 * BEAT)];
    let mut rng = Rng::new(9);
    for step in 0..bars * 16 {
        let at = step as f32 * BEAT / 4.0;
        if matches!(step % 16, 0 | 6 | 10) {
            add(&mut out, at, 0.35, 0.0, |t| {
                let phase = 48.0 * t + 4.5 * (1.0 - (-t * 38.0).exp());
                (TAU * phase).sin() * (-t * 11.0).exp() * 0.75
            });
        }
        if matches!(step % 16, 4 | 12 | 15) {
            let level = if step % 16 == 15 { 0.12 } else { 0.35 };
            add(&mut out, at, 0.25, 0.05, |t| {
                let body = (TAU * 185.0 * t).sin() * (-t * 28.0).exp();
                (rng.bipolar() * (-t * 20.0).exp() + body) * level
            });
        }
        let mut before = 0.0;
        let level = [0.12, 0.05, 0.09, 0.05][step % 4];
        add(&mut out, at, 0.08, 0.35, |t| {
            let v = rng.bipolar();
            let high = v - before;
            before = v;
            high * (-t * 70.0).exp() * level
        });
    }
    out
}

/// A sung line without words: a pulse through three formants that glide between vowels, with
/// a breath of noise before each note.
pub fn voice(bars: usize) -> Audio {
    const VOWELS: [[f32; 3]; 4] = [
        [730.0, 1090.0, 2440.0],
        [530.0, 1840.0, 2480.0],
        [300.0, 870.0, 2240.0],
        [570.0, 840.0, 2410.0],
    ];
    let line = [57.0, 60.0, 64.0, 62.0, 60.0, 55.0, 57.0, 52.0];
    let mut out = vec![[0.0; 2]; samples(bars as f32 * 4.0 * BEAT)];
    let mut rng = Rng::new(4);
    let mut state = [[0.0_f32; 2]; 3];
    let mut phase = 0.0_f32;
    for n in 0..bars * 2 {
        let note = line[n % line.len()];
        let (from, to) = (VOWELS[n % 4], VOWELS[(n + 1) % 4]);
        let length = 2.0 * BEAT - 0.08;
        add(&mut out, n as f32 * 2.0 * BEAT, length, 0.0, |t| {
            let vibrato = 0.25 * (t * 1.5).min(1.0) * (TAU * 5.3 * t).sin();
            phase = (phase + hz(note + vibrato) / SR).fract();
            let breath = (-t * 26.0).exp();
            let pulse = (1.0 - phase * 5.0).max(0.0) - 0.1;
            let x = pulse * (t * 14.0).min(1.0) + rng.bipolar() * (0.02 + 0.6 * breath);
            let glide = (t / length).powi(2);
            let mut y = 0.0;
            for (k, s) in state.iter_mut().enumerate() {
                // A resonator for each formant.
                let f = from[k] + (to[k] - from[k]) * glide;
                let r = (-std::f32::consts::PI * (70.0 + 30.0 * k as f32) / SR).exp();
                let v = x * (1.0 - r) * 2.0 + 2.0 * r * (TAU * f / SR).cos() * s[0] - r * r * s[1];
                (s[1], s[0]) = (s[0], v);
                y += v * [1.0, 0.7, 0.45][k];
            }
            y * 1.1 * ((length - t) * 9.0).min(1.0)
        });
    }
    out
}

/// One note of an instrument: where it goes, in seconds, its pitch, level and pan.
type Note = fn(&mut Audio, f32, f32, f32, f32);

/// Play `notes`, each a beat, a pitch and a level, over and over for `bars` of `per` bars.
fn sequence(bars: usize, per: usize, play: Note, notes: &[(f32, f32, f32)]) -> Audio {
    let mut out = silence(bars);
    for round in 0..bars.div_ceil(per) {
        for (i, (beat, note, level)) in notes.iter().enumerate() {
            let at = (round * per * 4) as f32 + beat;
            let pan = if i % 2 == 0 { -0.25 } else { 0.25 };
            play(&mut out, at * BEAT, *note, *level, pan);
        }
    }
    out
}

fn silence(bars: usize) -> Audio {
    vec![[0.0; 2]; samples(bars as f32 * 4.0 * BEAT)]
}

/// Slow broken chords on a soft piano.
pub fn piano(bars: usize) -> Audio {
    let felt: Note = |out, at, note, level, pan| {
        let f = hz(note);
        add(out, at, 3.2, pan, |t| {
            let hammer = (t * 300.0).min(1.0);
            (1..=10)
                .map(|h| {
                    let h = h as f32;
                    // A stiff string: the higher, the sharper.
                    let stretched = f * h * (1.0 + 0.0004 * h * h).sqrt();
                    (TAU * stretched * t).sin() / h.powf(1.9) * (-t * (0.7 + 0.8 * h)).exp()
                })
                .sum::<f32>()
                * hammer
                * level
        });
    };
    sequence(
        bars,
        4,
        felt,
        &[
            (0.0, 45.0, 0.45),
            (0.05, 60.0, 0.3),
            (1.5, 64.0, 0.3),
            (2.5, 71.0, 0.35),
            (4.0, 41.0, 0.45),
            (4.05, 57.0, 0.3),
            (5.5, 64.0, 0.3),
            (6.5, 72.0, 0.3),
            (8.0, 48.0, 0.45),
            (8.05, 55.0, 0.3),
            (9.5, 62.0, 0.3),
            (10.5, 64.0, 0.35),
            (12.0, 43.0, 0.45),
            (12.05, 59.0, 0.3),
            (13.5, 62.0, 0.3),
            (14.5, 69.0, 0.3),
        ],
    )
}

/// Bells far apart: one sine that bends another.
pub fn bells(bars: usize) -> Audio {
    let bell: Note = |out, at, note, level, pan| {
        let f = hz(note);
        add(out, at, 4.0, pan * 2.0, |t| {
            let bend = 2.4 * (-t * 2.2).exp() * (TAU * f * 3.51 * t).sin();
            let low = 0.5 * (TAU * f * 0.5 * t).sin() * (-t * 1.8).exp();
            ((TAU * f * t + bend).sin() * (-t * 1.3).exp() + low) * level
        });
    };
    sequence(
        bars,
        4,
        bell,
        &[
            (0.0, 76.0, 0.3),
            (3.0, 72.0, 0.25),
            (5.0, 81.0, 0.2),
            (8.0, 79.0, 0.3),
            (9.5, 71.0, 0.25),
            (13.0, 74.0, 0.25),
        ],
    )
}

/// A bass line of saws that close after each stroke.
pub fn bass(bars: usize) -> Audio {
    let saw: Note = |out, at, note, level, _| {
        let f = hz(note);
        add(out, at, 0.42 * BEAT, 0.0, |t| {
            let open = 2.0 + 14.0 * (-t * 14.0).exp();
            (1..=24)
                .map(|h| {
                    let h = h as f32;
                    (TAU * f * h * t).sin() / h / (1.0 + (h / open).powi(4))
                })
                .sum::<f32>()
                * level
        });
    };
    let roots = [33.0, 29.0, 36.0, 31.0];
    let pattern = [
        (0.0, 0.0),
        (0.75, 0.0),
        (1.5, 12.0),
        (2.0, 0.0),
        (2.75, 7.0),
        (3.5, 10.0),
    ];
    let notes: Vec<_> = roots
        .iter()
        .enumerate()
        .flat_map(|(bar, root)| pattern.map(|(beat, up)| (bar as f32 * 4.0 + beat, root + up, 0.4)))
        .collect();
    sequence(bars, 4, saw, &notes)
}

/// A breathy line, one tone long.
pub fn flute(bars: usize) -> Audio {
    let mut out = silence(bars);
    let mut rng = Rng::new(12);
    let line = [
        (0.0, 3.0, 69.0),
        (3.0, 1.0, 72.0),
        (4.0, 4.0, 76.0),
        (8.0, 2.0, 74.0),
        (10.0, 2.0, 72.0),
        (12.0, 4.0, 67.0),
    ];
    for round in 0..bars.div_ceil(4) {
        for (beat, beats, note) in line {
            let length = beats * BEAT - 0.05;
            let mut phase = 0.0_f32;
            let mut air = 0.0;
            let at = (round as f32 * 16.0 + beat) * BEAT;
            add(&mut out, at, length, 0.0, |t| {
                let vibrato = 0.2 * (t * 0.8).min(1.0) * (TAU * 4.8 * t).sin();
                phase = (phase + hz(note + vibrato) / SR).fract();
                air += (rng.bipolar() - air) * 0.25;
                let blown = (t * 12.0).min(1.0) * ((length - t) * 8.0).min(1.0);
                let p = TAU * phase;
                let tone = p.sin() + 0.3 * (2.0 * p).sin() + 0.12 * (3.0 * p).sin();
                (tone * 0.25 + air * (0.06 + 0.3 * (-t * 18.0).exp())) * blown
            });
        }
    }
    out
}

/// Wind: noise through two resonances that wander.
pub fn wind(bars: usize) -> Audio {
    let mut out = silence(bars);
    let length = out.len() as f32 / SR;
    for (seed, pan, low) in [(21, -0.6, 260.0), (22, 0.6, 520.0)] {
        let mut rng = Rng::new(seed);
        let mut s = [0.0_f32; 2];
        let slow = 0.07 + 0.013 * (seed % 5) as f32;
        add(&mut out, 0.0, length, pan, |t| {
            let gust = 0.55 - 0.45 * (TAU * slow * t).cos();
            let f = low * (1.0 + 2.2 * gust);
            let r = 0.985_f32;
            let v = rng.bipolar() * 0.05 + 2.0 * r * (TAU * f / SR).cos() * s[0] - r * r * s[1];
            s = [v, s[0]];
            v * (0.15 + 0.6 * gust)
        });
    }
    out
}

/// Short chords between the beats.
pub fn stabs(bars: usize) -> Audio {
    let stab: Note = |out, at, note, level, pan| {
        let f = hz(note);
        add(out, at, 0.22, pan, |t| {
            (1..=14)
                .map(|h| {
                    let h = h as f32;
                    (TAU * f * h * t).sin() / h * (-t * (6.0 + 1.6 * h)).exp()
                })
                .sum::<f32>()
                * level
        });
    };
    let chords = [
        [57.0, 60.0, 64.0, 67.0],
        [57.0, 60.0, 65.0, 69.0],
        [55.0, 60.0, 64.0, 71.0],
        [55.0, 59.0, 62.0, 69.0],
    ];
    let notes: Vec<_> = chords
        .iter()
        .enumerate()
        .flat_map(|(bar, chord)| {
            chord.map(|note| {
                let hits: &[f32] = if bar % 2 == 0 { &[0.5] } else { &[0.5, 2.75] };
                hits.iter()
                    .map(|beat| (bar as f32 * 4.0 + beat, note, 0.2))
                    .collect::<Vec<_>>()
            })
        })
        .flatten()
        .collect();
    sequence(bars, 4, stab, &notes)
}

/// Sticks on wood: hardly a tone, all attack.
pub fn sticks(bars: usize) -> Audio {
    let stick: Note = |out, at, note, level, pan| {
        let f = hz(note);
        let mut rng = Rng::new((at * 1000.0) as u32);
        add(out, at, 0.06, pan, |t| {
            let click = rng.bipolar() * (-t * 420.0).exp();
            (click + 0.5 * (TAU * f * t).sin() * (-t * 110.0).exp()) * level
        });
    };
    let hits = [0, 3, 6, 8, 10, 11, 14, 16, 19, 22, 24, 27, 29, 30];
    let notes: Vec<_> = hits
        .iter()
        .map(|step| {
            let level = if step % 8 == 0 { 0.8 } else { 0.5 };
            (*step as f32 / 4.0, 84.0 + (step % 5) as f32 * 3.0, level)
        })
        .collect();
    sequence(bars, 2, stick, &notes)
}

/// A strummed guitar, down and up.
pub fn strum(bars: usize) -> Audio {
    let shapes = [
        [45.0, 52.0, 57.0, 60.0, 64.0],
        [41.0, 53.0, 57.0, 60.0, 65.0],
        [48.0, 52.0, 55.0, 60.0, 64.0],
        [43.0, 50.0, 55.0, 59.0, 67.0],
    ];
    let mut out = silence(bars);
    for bar in 0..bars {
        for (beat, is_down) in [(0.0, true), (1.5, false), (2.0, true), (3.5, false)] {
            for (k, note) in shapes[bar % 4].iter().enumerate() {
                let order = if is_down { k } else { 4 - k };
                let at = (bar as f32 * 4.0 + beat) * BEAT + order as f32 * 0.018;
                let level = if is_down { 0.17 } else { 0.11 };
                pluck(&mut out, at, *note, level, k as f32 * 0.2 - 0.4);
            }
        }
    }
    out
}

/// `a` with `b` over it.
pub fn over(mut a: Audio, b: &Audio) -> Audio {
    for (x, y) in a.iter_mut().zip(b) {
        x[0] += y[0];
        x[1] += y[1];
    }
    a
}
