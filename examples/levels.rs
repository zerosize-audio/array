//! Find the levels of the presets and of the patches of the demos: how far to turn each down
//! before its last limiter, so that the limiter has nothing to do, and how far up after it, so
//! that it is as loud as what goes in. They go into the tables as `trim`.
//!
//! `cargo run --release --example levels -- [parts of names]`

#[path = "support/headless.rs"]
mod headless;
#[path = "demos/patches.rs"]
mod patches;
#[path = "demos/sources.rs"]
#[allow(dead_code, reason = "a few of them are enough here")]
mod sources;

use std::sync::atomic::{AtomicUsize, Ordering};

use array::dsp::Event;
use array::dsp::scene::SPECTRAL_LATENCY;
use array::dsp::spec::{Engine, LatencyRegime, knob};
use array::params::GAIN;
use array::presets::{FACTORY, Factory, trim};
use array::state::Preset;
use headless::{Rig, SR};
use sources::{Audio, arpeggio, chords, drums, voice};

/// Sources come at this RMS, about -19 dB.
const LEVEL: f32 = 0.11;
/// The limiter begins at 0.7. This leaves room for louder ones.
const PEAK: f32 = 0.5;
const BARS: usize = 2;

struct Heard {
    /// Before the last limiter, without the dry signal.
    raw: f32,
    /// At the output.
    peak: f32,
    /// How much louder the wet signal is than the input, in dB.
    wet: f32,
    /// The same of the output, in dB, bass counting less.
    gain: f32,
    /// How much of the output MACRO 1 changes.
    change: f32,
}

/// Hard attacks of a low fifth, four a second: whatever repeats or freezes piles them up.
fn bursts(bars: usize) -> Audio {
    let saw = |hz: f32, i: usize| (i as f32 * hz / SR).fract() * 2.0 - 1.0;
    (0..bars * 96_000)
        .map(|i| {
            let on = 1.0 - (i % 12_000) as f32 / 12e3;
            [(saw(110.0, i) + saw(164.8, i)) * on * on; 2]
        })
        .collect()
}

fn db(v: f32) -> f32 {
    20.0 * v.max(1e-9).log10()
}

fn peak(x: &[[f32; 2]]) -> f32 {
    x.iter().flatten().fold(0.0, |m, v| m.max(v.abs()))
}

fn loudness(x: &[[f32; 2]]) -> f32 {
    let mut low = [0.0; 2];
    let k = std::f32::consts::TAU * 200.0 / SR;
    let sum: f32 = x
        .iter()
        .map(|x| {
            (0..2)
                .map(|c| {
                    low[c] += (x[c] - low[c]) * k;
                    (x[c] - low[c]).powi(2)
                })
                .sum::<f32>()
        })
        .sum();
    (sum / x.len() as f32 / 2.0).sqrt()
}

fn play(p: Preset, macro_1: f32, x: &Audio, side: &Audio) -> Audio {
    let mut rig = Rig::new();
    let set = rig.gui.param_setter();
    rig.params.apply(&set, p);
    set.set_parameter(&rig.params.macros[0].value, macro_1);
    let bar = x.len() / BARS;
    let mut out = Vec::with_capacity(x.len());
    for (i, (x, side)) in x.chunks(bar).zip(side.chunks(bar)).enumerate() {
        let note = [57, 60, 52][i % 3];
        rig.event(Event::NoteOn {
            note,
            velocity: 0.8,
        });
        out.extend(rig.run_with(x, Some(side)));
        rig.event(Event::NoteOff(note));
    }
    out
}

/// The preset `by` its own levels and this much, without limiters.
fn turned(factory: &Factory, by: (f32, f32)) -> Preset {
    let mut p = factory.make();
    trim(&mut p, by.0);
    p.gain = GAIN
        .map
        .norm(GAIN.map.value(p.gain) * 10.0_f32.powf(by.1 / 20.0));
    for s in &mut p.scene.slots {
        if s.engine == Engine::Space {
            s.knobs[knob::space::LIMITER] = 0.0;
        }
    }
    p
}

/// What comes out for `wet`, at the levels of `p`.
fn mixed(p: &Preset, wet: &Audio, x: &Audio) -> Audio {
    let late = if p.regime == LatencyRegime::Spectral {
        SPECTRAL_LATENCY
    } else {
        0
    };
    let gain = GAIN.map.value(p.gain);
    let dry = std::iter::repeat_n(&[0.0; 2], late).chain(x);
    wet.iter()
        .zip(dry)
        .map(|(wet, dry)| [0, 1].map(|c| (dry[c] + (wet[c] - dry[c]) * p.mix) * gain))
        .collect()
}

fn measure(factory: &Factory, by: (f32, f32), inputs: &[Audio], side: &Audio) -> Heard {
    let p = turned(factory, by);
    let mut heard = Heard {
        raw: 0.0,
        peak: 0.0,
        wet: 0.0,
        gain: 0.0,
        change: 0.0,
    };
    let share = (inputs.len() as f32).recip();
    for x in inputs {
        let [a, b] = [0.0, 1.0].map(|macro_1| {
            let alone = Preset {
                mix: 1.0,
                gain: GAIN.map.norm(1.0),
                ..p.clone()
            };
            let wet = play(alone, macro_1, x, side);
            if macro_1 == 0.0 {
                heard.wet += db(loudness(&wet) / loudness(x)) * share;
            }
            let out = mixed(&p, &wet, x);
            heard.raw = heard.raw.max(peak(&wet));
            heard.peak = heard.peak.max(peak(&out));
            out
        });
        heard.gain += db(loudness(&a) / loudness(x)) * share;
        let apart: Audio = a
            .iter()
            .zip(&b)
            .map(|(a, b)| [a[0] - b[0], a[1] - b[1]])
            .collect();
        heard.change += loudness(&apart) / loudness(&a).max(1e-6) * share;
    }
    heard
}

fn main() {
    let wanted: Vec<_> = std::env::args().skip(1).collect();
    let inputs = [arpeggio, chords, drums, voice, bursts].map(|make| {
        let mut x = make(BARS);
        let rms = (x.iter().flatten().map(|v| v * v).sum::<f32>() / x.len() as f32 / 2.0).sqrt();
        x.iter_mut().flatten().for_each(|v| *v *= LEVEL / rms);
        x
    });
    let side = &inputs[2];
    let all: Vec<&Factory> = FACTORY
        .iter()
        .copied()
        .chain(&patches::PATCHES)
        .filter(|f| wanted.is_empty() || wanted.iter().any(|w| f.name.contains(w)))
        .collect();
    let next = AtomicUsize::new(0);
    let workers = std::thread::available_parallelism().map_or(1, usize::from);
    std::thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| {
                while let Some(factory) = all.get(next.fetch_add(1, Ordering::Relaxed)) {
                    let was = measure(factory, (0.0, 0.0), &inputs, side);
                    // The gain on both sides of the limiter is linear, unless something folds.
                    // Then, once the result is in the table, the next run is closer.
                    let limit = |v: f32, own: f32, lo: f32, hi: f32| v.clamp(lo - own, hi - own);
                    let pre = limit(db(PEAK / was.raw).min(1.0 - was.wet), factory.trim.0, -30.0, 18.0);
                    let mut pre = pre;
                    let mut turned = measure(factory, (pre, 0.0), &inputs, side);
                    // A loop answers with more than it is given.
                    while turned.raw > PEAK * 1.12 {
                        pre -= db(turned.raw / PEAK).max(1.0) * 0.7;
                        turned = measure(factory, (pre, 0.0), &inputs, side);
                    }
                    // As loud as the input, unless its peaks would clip then.
                    let post = (-turned.gain).min(db(0.9 / turned.peak));
                    let post = limit(post, factory.trim.1, -12.0, 11.0);
                    let by = (pre, post);
                    let times = 10.0_f32.powf(post / 20.0);
                    let now = Heard {
                        peak: turned.peak * times,
                        gain: turned.gain + post,
                        ..turned
                    };
                    println!(
                        "{:18} ({:.1}, {:.1})  was {:5.2} {:+5.1} dB  now {:4.2} {:+5.1} dB, out {:4.2} {:+5.1} dB, M1 {:3.0} %",
                        factory.name,
                        factory.trim.0 + by.0,
                        factory.trim.1 + by.1,
                        was.raw,
                        was.wet,
                        now.raw,
                        now.wet,
                        now.peak,
                        now.gain,
                        now.change * 100.0,
                    );
                }
            });
        }
    });
}
