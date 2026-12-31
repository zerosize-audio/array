//! Render the sound demos: phrases made here, played dry and then through the plugin.
//!
//! `cargo run --release --example demos -- <directory>`

#[path = "support/headless.rs"]
mod headless;

use std::f32::consts::TAU;
use std::path::PathBuf;

use array::dsp::cursor::Rng;
use array::params::GAIN;
use array::presets::FACTORY;
use array::state::wav;
use headless::{Rig, SR};

type Audio = Vec<[f32; 2]>;

/// One beat at 100 BPM, in seconds.
const BEAT: f32 = 0.6;
/// The host sets a macro this often, in samples.
const STEP: usize = 480;

fn samples(seconds: f32) -> usize {
    (seconds * SR) as usize
}

fn hz(note: f32) -> f32 {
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
fn pluck(out: &mut Audio, at: f32, note: f32, level: f32, pan: f32) {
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
fn arpeggio(bars: usize) -> Audio {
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
fn chords(bars: usize) -> Audio {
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
fn drums(bars: usize) -> Audio {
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
fn voice(bars: usize) -> Audio {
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

/// `a` with `b` over it.
fn over(mut a: Audio, b: &Audio) -> Audio {
    for (x, y) in a.iter_mut().zip(b) {
        x[0] += y[0];
        x[1] += y[1];
    }
    a
}

/// What a demo does with the first macro over its length, from 0 to 1.
type Gesture = fn(f32) -> f32;

struct Demo {
    file: &'static str,
    preset: &'static str,
    source: Audio,
    /// How much of the source is heard dry first, in seconds.
    dry: f32,
    gesture: Gesture,
}

/// `dry` seconds of the source, half a beat of silence, then all of it through the preset with
/// its tail.
fn render(demo: &Demo) -> Audio {
    let mut rig = Rig::new();
    let make = FACTORY
        .iter()
        .find(|(name, _)| *name == demo.preset)
        .expect("a factory preset")
        .1;
    rig.params.apply(&rig.gui.param_setter(), make());
    let mut x = demo.source.clone();
    let played = x.len();
    x.resize(played + samples(4.0), [0.0; 2]);
    let mut wet = Vec::with_capacity(x.len());
    for (i, block) in x.chunks(STEP).enumerate() {
        let at = (i * STEP) as f32 / played as f32;
        let set = rig.gui.param_setter();
        set.set_parameter(&rig.params.macros[0].value, (demo.gesture)(at.min(1.0)));
        wet.extend(rig.run(block));
    }
    fade_out(&mut wet, 1.5);
    let mut dry = demo.source[..samples(demo.dry)].to_vec();
    fade_out(&mut dry, 0.05);
    // Both at the same loudness: a louder one always seems better.
    level(&mut dry, 0.11);
    level(&mut wet, 0.11);
    dry.resize(dry.len() + samples(BEAT / 2.0), [0.0; 2]);
    dry.extend(wet);
    dry
}

/// OUT for each scene of the tour, in dB: they answer the same loop at very different levels.
const TRIM: [f32; 6] = [0.0, 1.0, 1.0, -8.0, 3.0, -5.0];

/// One loop through all the scenes of GRID, one after another.
fn tour() -> Audio {
    let mut rig = Rig::new();
    let set = rig.gui.param_setter();
    rig.params.apply(&set, FACTORY[1].1());
    set.set_parameter(&rig.params.mix, 0.7);
    for (cell, (_, make)) in FACTORY.iter().enumerate().skip(1) {
        let scene = Box::new(make().scene);
        rig.params.shared.edit(|p| p.grid[cell - 1] = Some(scene));
    }
    let bars = 2 * (FACTORY.len() - 1);
    let mut x = over(arpeggio(bars), &drums(bars));
    x.resize(x.len() + samples(4.0), [0.0; 2]);
    let mut out = Vec::with_capacity(x.len());
    for (i, two_bars) in x.chunks(samples(8.0 * BEAT)).enumerate() {
        if i > 0 && i < FACTORY.len() - 1 {
            rig.params.shared.recall(i);
        }
        if let Some(trim) = TRIM.get(i) {
            rig.gui
                .param_setter()
                .set_parameter(&rig.params.gain, GAIN.map.norm(10.0_f32.powf(trim / 20.0)));
        }
        out.extend(rig.run(two_bars));
    }
    fade_out(&mut out, 1.5);
    level(&mut out, 0.11);
    out
}

fn fade_out(x: &mut Audio, seconds: f32) {
    let n = samples(seconds);
    for (i, v) in x.iter_mut().rev().take(n).enumerate() {
        let g = i as f32 / n as f32;
        *v = v.map(|v| v * g);
    }
}

/// Bring `x` to an RMS of `to`, or less if its peaks would pass -1 dB.
fn level(x: &mut Audio, to: f32) {
    let n = x.len() as f32 * 2.0;
    let rms = (x.iter().flatten().map(|v| v * v).sum::<f32>() / n).sqrt();
    let peak = x.iter().flatten().fold(0.0_f32, |m, v| m.max(v.abs()));
    let gain = (to / rms.max(1e-6)).min(0.89 / peak.max(1e-6));
    for v in x.iter_mut().flatten() {
        *v *= gain;
    }
}

fn main() {
    let dir = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "target/demos".to_owned());
    let dir = PathBuf::from(dir);
    std::fs::create_dir_all(&dir).expect("the directory");
    let bar = 4.0 * BEAT;
    let demos = [
        Demo {
            file: "1-glass-swarm-arpeggio",
            preset: "GLASS SWARM",
            source: arpeggio(8),
            dry: 2.0 * bar,
            // The macro bends the strings away from their harmonics.
            gesture: |t| (t * 2.0 - 1.0).max(0.0),
        },
        Demo {
            file: "2-tape-choir-chords",
            preset: "TAPE CHOIR",
            source: chords(8),
            dry: 2.0 * bar,
            gesture: |_| 0.0,
        },
        Demo {
            file: "3-canon-grains-arpeggio",
            preset: "CANON GRAINS",
            source: arpeggio(8),
            dry: 2.0 * bar,
            // Every head follows this one after another.
            gesture: |t| 0.5 - 0.5 * (t * 3.0 * TAU).cos(),
        },
        Demo {
            file: "4-comb-vowels-voice",
            preset: "COMB VOWELS",
            source: voice(8),
            dry: 2.0 * bar,
            gesture: |_| 0.0,
        },
        Demo {
            file: "5-red-spiral-drums",
            preset: "RED SPIRAL",
            source: drums(8),
            dry: 2.0 * bar,
            gesture: |_| 0.0,
        },
        Demo {
            file: "6-carved-air-chords-and-drums",
            preset: "CARVED AIR",
            source: over(chords(8), &drums(8)),
            dry: 2.0 * bar,
            gesture: |_| 0.0,
        },
    ];
    let save = |file: &str, audio: &Audio| {
        let path = dir.join(format!("{file}.wav"));
        std::fs::write(&path, wav(audio, SR as u32)).expect("the file");
        println!("{}", path.display());
    };
    std::thread::scope(|s| {
        for demo in &demos {
            s.spawn(move || save(demo.file, &render(demo)));
        }
        s.spawn(move || save("7-grid-tour", &tour()));
    });
}
