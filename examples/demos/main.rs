//! Render the sound demos: phrases made here, played dry and then through the plugin. Next to
//! each demo with a patch of its own goes the patch, for LOAD FILE in the list of presets.
//!
//! `cargo run --release --example demos -- <directory> [part of a name]`

#[path = "../support/headless.rs"]
mod headless;
mod patches;
mod sources;

use std::f32::consts::TAU;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use array::dsp::Event;
use array::presets::{BANKS, Bank, Factory, find};
use array::state::wav;
use headless::{Rig, SR};
use patches::PATCHES;
use sources::{
    Audio, BEAT, arpeggio, bass, bells, chords, drums, flute, over, piano, samples, stabs, sticks,
    strum, voice, wind,
};

/// The host sets a macro this often, in samples. Notes and recalls fall on the same grid.
const STEP: usize = 480;
const BAR: f32 = 4.0 * BEAT;
const BARS: usize = 8;
/// Bars of the source that are heard dry first.
const DRY: f32 = 2.0;

/// What a demo does with the first macro over its length, from 0 to 1.
type Gesture = fn(f32) -> f32;

struct Demo {
    file: &'static str,
    patch: &'static Factory,
    source: fn(usize) -> Audio,
    side: Option<fn(usize) -> Audio>,
    gesture: Gesture,
    /// A note for each bar, over and over.
    notes: &'static [u8],
    /// Go to the next cell of GRID every two bars.
    is_touring: bool,
}

impl Demo {
    fn new(file: &'static str, patch: &str, source: fn(usize) -> Audio) -> Self {
        Self {
            file,
            patch: named(patch),
            source,
            side: None,
            gesture: |_| 0.0,
            notes: &[],
            is_touring: false,
        }
    }

    fn side(self, side: fn(usize) -> Audio) -> Self {
        Self {
            side: Some(side),
            ..self
        }
    }

    fn gesture(self, gesture: Gesture) -> Self {
        Self { gesture, ..self }
    }

    fn notes(self, notes: &'static [u8]) -> Self {
        Self { notes, ..self }
    }

    fn touring(self) -> Self {
        Self {
            is_touring: true,
            ..self
        }
    }

    /// Two bars of the source, half a beat of silence, then all of it through the patch with
    /// its tail.
    fn render(&self) -> Audio {
        let mut rig = Rig::new();
        let patch = self.patch.make();
        rig.params.apply(&rig.gui.param_setter(), patch);
        let mut source = (self.source)(BARS);
        // The last notes would go on.
        fade_out(&mut source, 0.02);
        let played = source.len();
        let with_tail = |mut x: Audio| {
            x.resize(played + samples(4.0), [0.0; 2]);
            x
        };
        let x = with_tail(source.clone());
        let side = self.side.map(|side| {
            // As loud as what it plays with.
            let mut side = side(BARS);
            level(&mut side, 0.11);
            with_tail(side)
        });
        let mut wet = Vec::with_capacity(x.len());
        let mut bar = None;
        for (i, block) in x.chunks(STEP).enumerate() {
            let from = i * STEP;
            let now = (from as f32 / SR / BAR) as usize;
            if bar != Some(now) && now < BARS {
                self.begin(&mut rig, now);
                bar = Some(now);
            }
            let at = (from as f32 / played as f32).min(1.0);
            let set = rig.gui.param_setter();
            set.set_parameter(&rig.params.macros[0].value, (self.gesture)(at));
            let side = side.as_ref().map(|s| &s[from..from + block.len()]);
            wet.extend(rig.run_with(block, side));
        }
        fade_out(&mut wet, 1.5);
        let mut dry = source[..samples(DRY * BAR)].to_vec();
        fade_out(&mut dry, 0.05);
        // Both at the same loudness: a louder one always seems better.
        level(&mut dry, 0.11);
        level(&mut wet, 0.11);
        dry.resize(dry.len() + samples(BEAT / 2.0), [0.0; 2]);
        dry.extend(wet);
        dry
    }

    /// What happens on the first beat of `bar`.
    fn begin(&self, rig: &mut Rig, bar: usize) {
        if !self.notes.is_empty() {
            let note = |bar: usize| self.notes[bar % self.notes.len()];
            if let Some(last) = bar.checked_sub(1) {
                rig.event(Event::NoteOff(note(last)));
            }
            rig.event(Event::NoteOn {
                note: note(bar),
                velocity: 0.8,
            });
        }
        if self.is_touring && bar > 0 && bar.is_multiple_of(2) {
            rig.params.shared.recall(bar / 2);
        }
    }
}

fn named(name: &str) -> &'static Factory {
    let own = || PATCHES.iter().find(|f| f.name == name);
    find(name).or_else(own).expect("a patch")
}

/// All presets of a bank one after another, two bars each. MACRO 1 stays down for the first,
/// and goes all the way up over the second.
fn reel(bank: &Bank) -> Audio {
    let bars = 2;
    let mut reel = Vec::new();
    for (i, factory) in bank.presets.iter().enumerate() {
        let source = match (bank.name, i % 3) {
            ("DIRT", 0) => bass,
            ("VOICES", _) | ("FILTERS" | "PLAYED", 2) => voice,
            ("STRINGS" | "PLAYED", 0) | (_, 1) => drums,
            ("ECHOES" | "RHYTHM", _) => stabs,
            ("GRAINS" | "LOOPS", 0) => piano,
            (_, 0) => chords,
            _ => arpeggio,
        };
        let fit = |mut x: Audio, to: f32| {
            x.resize(samples((bars as f32 + 0.5) * BAR), [0.0; 2]);
            level(&mut x, to);
            x
        };
        let (x, side) = (fit(source(bars), 0.11), fit(drums(bars), 0.11));
        let mut rig = Rig::new();
        rig.params.apply(&rig.gui.param_setter(), factory.make());
        let bar = samples(BAR);
        let mut out = Vec::with_capacity(x.len());
        for (i, (x, side)) in x.chunks(STEP).zip(side.chunks(STEP)).enumerate() {
            let from = i * STEP;
            if from.is_multiple_of(bar) {
                let note = [57, 60, 52][from / bar];
                rig.event(Event::NoteOn {
                    note,
                    velocity: 0.8,
                });
            }
            let at = (from as f32 / bar as f32 - 1.0).clamp(0.0, 1.0);
            rig.gui
                .param_setter()
                .set_parameter(&rig.params.macros[0].value, at);
            out.extend(rig.run_with(x, Some(side)));
        }
        fade_out(&mut out, 0.6);
        level(&mut out, 0.11);
        reel.extend(out);
    }
    reel
}

/// One loop through all the scenes of GRID, one after another.
fn tour() -> Audio {
    // Without INIT.
    let scenes = &BANKS[0].presets[1..];
    let mut rig = Rig::new();
    let set = rig.gui.param_setter();
    rig.params.apply(&set, scenes[0].make());
    set.set_parameter(&rig.params.mix, 0.7);
    for (cell, factory) in scenes.iter().enumerate() {
        let scene = Box::new(factory.make().scene);
        rig.params.shared.edit(|p| p.grid[cell] = Some(scene));
    }
    let bars = 2 * scenes.len();
    let mut x = over(arpeggio(bars), &drums(bars));
    x.resize(x.len() + samples(4.0), [0.0; 2]);
    let mut out = Vec::with_capacity(x.len());
    for (i, two_bars) in x.chunks(samples(8.0 * BEAT)).enumerate() {
        if i > 0 && i < scenes.len() {
            rig.params.shared.recall(i);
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

/// The demos in the order of their numbers, but for the tour.
fn demos() -> Vec<Demo> {
    vec![
        // The macro bends the strings away from their harmonics.
        Demo::new("01-glass-swarm-arpeggio", "GLASS SWARM", arpeggio)
            .gesture(|t| (t * 2.0 - 1.0).max(0.0)),
        Demo::new("02-tape-choir-chords", "TAPE CHOIR", chords),
        // Every head follows this one after another.
        Demo::new("03-canon-grains-arpeggio", "CANON GRAINS", arpeggio)
            .gesture(|t| 0.5 - 0.5 * (t * 3.0 * TAU).cos()),
        Demo::new("04-comb-vowels-voice", "COMB VOWELS", voice),
        Demo::new("05-red-spiral-drums", "RED SPIRAL", drums),
        Demo::new("06-carved-air-chords-and-drums", "CARVED AIR", |bars| {
            over(chords(bars), &drums(bars))
        }),
        Demo::new("08-piano-halo", "PIANO HALO", piano),
        Demo::new("09-drum-harp", "DRUM HARP", drums).notes(&[57, 53, 60, 55]),
        Demo::new("10-robot-choir", "ROBOT CHOIR", voice),
        Demo::new("11-drum-gate", "DRUM GATE", chords).side(drums),
        // From one to the other and halfway back.
        Demo::new("12-voice-to-guitar", "VOICE TO GUITAR", voice)
            .side(strum)
            .gesture(|t| (t * 1.6 - 0.2).clamp(0.0, 1.0) - (t * 4.0 - 3.4).clamp(0.0, 0.5)),
        Demo::new("13-frozen-bells", "FROZEN BELLS", bells),
        Demo::new("14-shimmer-piano", "SHIMMER", piano),
        // A finger on the tape at the end of every other bar.
        Demo::new("15-tape-stop", "TAPE STOP", drums).gesture(|t| {
            let bars = (t * BARS as f32) % 2.0;
            ((bars - 1.4) * 2.5).clamp(0.0, 1.0)
        }),
        Demo::new("16-dub-stabs", "DUB STABS", stabs)
            .gesture(|t| 0.5 - 0.5 * (t * 2.0 * TAU).cos()),
        Demo::new("17-flute-orbit", "FLUTE ORBIT", flute),
        Demo::new("18-fold-bass", "FOLD BASS", bass).gesture(|t| t),
        Demo::new("19-band-fan", "BAND FAN", |bars| {
            over(chords(bars), &drums(bars))
        })
        .gesture(|t| 0.5 - 0.5 * (t * 2.0 * TAU).cos()),
        Demo::new("20-inside-out-voice", "INSIDE OUT", voice)
            .gesture(|t| (t * 1.4 - 0.2).clamp(0.0, 1.0)),
        Demo::new("21-broken-drums", "BROKEN DRUMS", drums),
        Demo::new("22-backwards-guitar", "BACKWARDS", strum),
        Demo::new("23-metal-bars", "METAL BARS", sticks),
        Demo::new("24-low-shadow", "LOW SHADOW", flute),
        Demo::new("25-wind-harp", "WIND HARP", wind).touring(),
        Demo::new("26-sixteen-heads", "SIXTEEN HEADS", arpeggio)
            .gesture(|t| (t * 1.8 - 0.4).clamp(0.0, 1.0) - (t * 8.0 - 7.0).max(0.0)),
        Demo::new("27-two-streams", "TWO STREAMS", |bars| {
            over(drums(bars), &bass(bars))
        })
        .side(chords),
    ]
}

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = PathBuf::from(args.next().unwrap_or_else(|| "target/demos".to_owned()));
    let wanted = args.next().unwrap_or_default();
    std::fs::create_dir_all(&dir).expect("the directory");
    let save = &|file: &str, audio: &Audio| {
        let path = dir.join(format!("{file}.wav"));
        std::fs::write(&path, wav(audio, SR as u32)).expect("the file");
        println!("{}", path.display());
    };
    let demos: Vec<_> = demos()
        .into_iter()
        .filter(|demo| demo.file.contains(&wanted))
        .collect();
    let next = AtomicUsize::new(0);
    let workers = std::thread::available_parallelism().map_or(1, usize::from);
    std::thread::scope(|s| {
        for _ in 0..workers {
            s.spawn(|| {
                while let Some(demo) = demos.get(next.fetch_add(1, Ordering::Relaxed)) {
                    save(demo.file, &demo.render());
                    let patch = demo.patch.make();
                    if find(&patch.name).is_none() {
                        let path = dir.join(format!("{}.array.json", demo.file));
                        let text = patch.to_json().expect("a patch as text");
                        std::fs::write(path, text).expect("the file");
                    }
                }
            });
        }
        // Without the originals, which have demos of their own.
        for (i, bank) in BANKS.iter().enumerate().skip(1) {
            let file = format!("presets-{i:02}-{}", bank.name.to_lowercase());
            if file.contains(&wanted) {
                s.spawn(move || save(&file, &reel(bank)));
            }
        }
        if "07-grid-tour".contains(&wanted) {
            s.spawn(|| save("07-grid-tour", &tour()));
        }
    });
}
