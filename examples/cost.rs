//! What the sound costs: every engine alone, then whole presets, as a share of one core at 48 kHz.
//!
//! `cargo run --release --example cost -- [folder]`
//!
//! With a folder it also writes what each engine and preset played, as raw stereo `f32`. Keep two
//! folders, from before and after a change, to see that it only changed the speed:
//! `cargo run --release --example cost -- compare <before> <after>`

#[path = "support/headless.rs"]
mod headless;

use std::path::Path;
use std::time::{Duration, Instant};

use array::dsp::cursor::{SUB_BLOCK, SimdLanes};
use array::dsp::engines::{Context, EngineSet, Frame, Stereo};
use array::dsp::scene::SlotScene;
use array::dsp::spec::{Engine, knob};
use array::presets::FACTORY;
use headless::{Rig, SR};

/// The quickest of this many runs counts: the others were interrupted.
const RUNS: usize = 5;
const SECONDS: usize = 2;

struct Case {
    name: &'static str,
    engine: Engine,
    spectral: bool,
    /// Knobs away from their defaults, normalised.
    knobs: &'static [(usize, f32)],
}

const CASES: [Case; 15] = [
    case("chisel", Engine::Chisel, false, &[]),
    case("chisel-linear", Engine::Chisel, true, &[]),
    case("reson", Engine::Reson, false, &[]),
    case("loris", Engine::Loris, false, &[]),
    case(
        "loris-morph",
        Engine::Loris,
        true,
        &[(knob::loris::MORPH, 0.5), (knob::loris::PARTIALS, 0.0)],
    ),
    case(
        "loris-64",
        Engine::Loris,
        true,
        &[(knob::loris::MORPH, 0.5), (knob::loris::PARTIALS, 0.67)],
    ),
    case(
        "loris-128",
        Engine::Loris,
        true,
        &[(knob::loris::MORPH, 0.5), (knob::loris::PARTIALS, 1.0)],
    ),
    case(
        "loris-tools",
        Engine::Loris,
        true,
        &[
            (knob::loris::PARTIALS, 0.67),
            (knob::loris::STRETCH, 0.55),
            (knob::loris::SMEAR, 0.6),
            (knob::loris::KEEP, 0.25),
        ],
    ),
    case(
        "loris-whole",
        Engine::Loris,
        true,
        &[(knob::loris::PARTIALS, 0.67)],
    ),
    case(
        "loris-formant",
        Engine::Loris,
        true,
        &[
            (knob::loris::PARTIALS, 0.67),
            (knob::loris::FORMANT, 0.7),
            (knob::loris::TIMBRE, 1.0),
        ],
    ),
    case("grain", Engine::Grain, false, &[]),
    case("tape", Engine::Tape, false, &[]),
    case("tape-fade", Engine::Tape, false, &[(knob::tape::FADE, 0.5)]),
    case("space", Engine::Space, false, &[(knob::space::FOLD, 0.0)]),
    case(
        "space-fold",
        Engine::Space,
        false,
        &[(knob::space::FOLD, 0.5)],
    ),
];

const fn case(
    name: &'static str,
    engine: Engine,
    spectral: bool,
    knobs: &'static [(usize, f32)],
) -> Case {
    Case {
        name,
        engine,
        spectral,
        knobs,
    }
}

/// Decaying saws over a little noise: attacks, pitches and nothing that ends in silence.
fn input() -> Vec<Stereo> {
    let mut seed = 1_u32;
    (0..SECONDS * SR as usize)
        .map(|i| {
            let fall = 1.0 - (i % 12_000) as f32 / 12e3;
            let saw = |hz: f32| (i as f32 * hz / SR).fract() - 0.5;
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let noise = (seed >> 16) as f32 / 65_536.0 - 0.5;
            let v = (saw(110.0) + saw(164.8)) * fall * fall * 0.3;
            [v + noise * 0.02, v * 0.8 - noise * 0.02]
        })
        .collect()
}

fn frame(case: &Case, cursors: usize) -> Frame {
    let mut s = SlotScene::new(case.engine);
    for &(k, v) in case.knobs {
        s.knobs[k] = v;
    }
    let mut f = Frame {
        lanes: cursors,
        knobs: s.knobs.map(SimdLanes::splat),
        mix: SimdLanes::splat(1.0),
        spread: SimdLanes::splat(0.5),
        ..Frame::default()
    };
    for i in 0..cursors {
        let t = (i as f32 + 0.5) / cursors as f32;
        (f.x[i], f.y[i], f.z[i]) = (0.2 + 0.6 * t, 0.7 - 0.4 * t, 0.5);
        f.weight[i] = 1.0;
    }
    f
}

fn play(case: &Case, cursors: usize, input: &[Stereo]) -> (Vec<Stereo>, Duration) {
    let mut engines = EngineSet::new(SR);
    let engine = engines.get(case.engine);
    engine.reset();
    let f = frame(case, cursors);
    let cx = Context {
        sample_rate: SR,
        note: 60.0,
        f0: 110.0,
        confidence: 1.0,
        onset: false,
        spectral: case.spectral,
    };
    let mut out = vec![[0.0; 2]; input.len()];
    let start = Instant::now();
    for (x, out) in input.chunks(SUB_BLOCK).zip(out.chunks_mut(SUB_BLOCK)) {
        engine.control(&f, &cx);
        engine.process(x, x, out);
    }
    (out, start.elapsed())
}

fn quickest(mut run: impl FnMut() -> (Vec<Stereo>, Duration)) -> (Vec<Stereo>, f64) {
    let (out, first) = run();
    let best = (1..RUNS).map(|_| run().1).fold(first, Duration::min);
    (out, best.as_secs_f64() / SECONDS as f64 * 100.0)
}

fn keep(folder: Option<&Path>, name: &str, out: &[Stereo]) {
    let Some(folder) = folder else { return };
    let bytes: Vec<u8> = out.iter().flatten().flat_map(|v| v.to_le_bytes()).collect();
    std::fs::write(folder.join(name.to_lowercase().replace(' ', "-")), bytes)
        .expect("a folder to write to");
}

fn samples(file: &Path) -> Vec<f32> {
    let bytes = std::fs::read(file).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
    let (samples, _) = bytes.as_chunks::<4>();
    samples.iter().map(|b| f32::from_le_bytes(*b)).collect()
}

/// How far below the sound the difference between two recordings is, the worst first.
fn compare(before: &Path, after: &Path) {
    let power = |x: &mut dyn Iterator<Item = f32>| x.map(|v| f64::from(v).powi(2)).sum::<f64>();
    let mut apart: Vec<(f64, String)> = std::fs::read_dir(before)
        .expect("a folder")
        .map(|file| {
            let name = file.expect("a file").file_name();
            let (a, b) = (samples(&before.join(&name)), samples(&after.join(&name)));
            assert_eq!(a.len(), b.len(), "{}", name.display());
            let off = power(&mut a.iter().zip(&b).map(|(a, b)| a - b));
            let db = 10.0 * (off / power(&mut a.iter().copied()).max(1e-30)).log10();
            (db, name.to_string_lossy().into_owned())
        })
        .collect();
    apart.sort_by(|a, b| b.0.total_cmp(&a.0));
    let same = apart.iter().filter(|a| a.0 == f64::NEG_INFINITY).count();
    println!("{same} of {} are the same to the last bit", apart.len());
    for (db, name) in apart.iter().filter(|a| a.0 > f64::NEG_INFINITY) {
        println!("{db:7.1} dB  {name}");
    }
}

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if let [word, before, after] = &args[..]
        && word == "compare"
    {
        compare(before.as_ref(), after.as_ref());
        return;
    }
    let folder = args.first().map(Path::new);
    if let Some(folder) = folder {
        std::fs::create_dir_all(folder).expect("a folder");
    }
    let input = input();

    println!("{:16}{:>9}{:>9}", "% of a core", "4", "all");
    for case in &CASES {
        print!("{:16}", case.name);
        for cursors in [4, case.engine.max_cursors()] {
            let (out, cost) = quickest(|| play(case, cursors, &input));
            print!("{cost:9.2}");
            keep(folder, &format!("{}-{cursors}", case.name), &out);
        }
        println!();
    }

    let mut costs: Vec<(f64, &str)> = FACTORY
        .iter()
        .map(|preset| {
            let (out, cost) = quickest(|| {
                let mut rig = Rig::new();
                rig.params.apply(&rig.gui.param_setter(), preset.make());
                let start = Instant::now();
                let out = rig.run(&input);
                (out, start.elapsed())
            });
            keep(folder, preset.name, &out);
            (cost, preset.name)
        })
        .collect();
    costs.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mean = costs.iter().map(|c| c.0).sum::<f64>() / costs.len() as f64;
    println!(
        "\n{} presets: {mean:.2} on average, and the dearest",
        costs.len()
    );
    for (cost, name) in &costs[..CASES.len()] {
        println!("{name:16}{cost:9.2}");
    }
}
