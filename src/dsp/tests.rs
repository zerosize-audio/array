//! The whole processor: alignment, morphs, crossfades, and independence of block sizes.

use super::engines::testing::{left, noise, rms, sine, tone};
use super::mod_dag::{Connection, Dest, Target};
use super::spec::{Engine, Topology, knob};
use super::*;

/// How late a spectral stage is at `SR`.
const FRAME: usize = 2048;
const SR: f32 = 48_000.0;

fn processor() -> Processor {
    Processor::new(SR, Rings::new(1.0, SR))
}

fn run_in(
    p: &mut Processor,
    live: &Live,
    patch: &AudioPatch,
    x: &[Stereo],
    block: usize,
) -> Vec<Stereo> {
    let mut out = vec![[0.0; 2]; x.len()];
    for (x, out) in x.chunks(block).zip(out.chunks_mut(block)) {
        p.process(live, patch, x, None, out);
    }
    out
}

fn run(p: &mut Processor, live: &Live, x: &[Stereo]) -> Vec<Stereo> {
    run_in(p, live, &AudioPatch::default(), x, 256)
}

fn with(topology: Topology, engines: [Engine; 3]) -> Live {
    let mut live = Live::default();
    live.scene.topology = topology;
    live.scene.slots = engines.map(scene::SlotScene::new);
    live
}

const TOPOLOGIES: [Topology; 5] = [
    Topology::Serial,
    Topology::ParallelMerge,
    Topology::SplitDual,
    Topology::CrossExcite,
    Topology::FeedbackLoop,
];

/// With every slot dry, the wet path is a pure delay. It must cancel against the dry path
/// exactly, whichever slots run their spectral form.
#[test]
fn dry_and_wet_paths_null_in_the_spectral_regime() {
    let input = noise(9600, 11);
    for topology in TOPOLOGIES {
        for spectral in 0..8 {
            let engines = std::array::from_fn(|s| {
                if spectral >> s & 1 == 1 {
                    Engine::Chisel
                } else {
                    Engine::Tape
                }
            });
            let mut live = with(topology, engines);
            live.regime = LatencyRegime::Spectral;
            live.scene.feedback = 0.0;
            for s in &mut live.scene.slots {
                s.mix = 0.0;
            }
            let out = run(&mut processor(), &live, &input);
            for i in FRAME..input.len() {
                let want = input[i - FRAME];
                let error = (out[i][0] - want[0]).abs().max((out[i][1] - want[1]).abs());
                assert!(error < 1e-6, "{topology:?} {spectral:03b} at {i}: {error}");
            }
        }
    }
}

/// The same with the engines really working: CHISEL without any band passes its spectrum
/// through the transforms, next to a branch that is only delayed.
#[test]
fn a_transparent_spectral_branch_nulls_against_a_plain_one() {
    let input = noise(14_400, 12);
    for topology in [Topology::ParallelMerge, Topology::SplitDual] {
        for spectral in [0, 1, 2] {
            let mut engines = [Engine::Tape; 3];
            engines[spectral] = Engine::Chisel;
            let mut live = with(topology, engines);
            live.regime = LatencyRegime::Spectral;
            for (s, slot) in live.scene.slots.iter_mut().enumerate() {
                if s == spectral {
                    slot.bank.active_count = 0;
                } else {
                    slot.on = false;
                }
            }
            let out = run(&mut processor(), &live, &input);
            let residue: Vec<f32> = (6000..input.len())
                .map(|i| out[i][0] - input[i - FRAME][0])
                .collect();
            let db = 20.0 * (rms(&residue) / rms(&left(&input))).log10();
            assert!(db < -100.0, "{topology:?} slot {spectral}: {db} dB");
        }
    }
}

#[test]
fn realtime_has_no_latency() {
    let input = noise(4800, 13);
    for topology in TOPOLOGIES {
        let mut live = with(topology, [Engine::Chisel, Engine::Chisel, Engine::Loris]);
        live.scene.feedback = 0.0;
        for s in &mut live.scene.slots {
            s.mix = 0.0;
        }
        let out = run(&mut processor(), &live, &input);
        assert!(
            out.iter()
                .zip(&input)
                .all(|(a, b)| (a[0] - b[0]).abs() < 1e-6)
        );
    }
}

fn busy_patch() -> AudioPatch {
    let mut patch = AudioPatch::default();
    for (from, slot, target) in [
        (Origin::Agitate(0), 0, Target::X),
        (Origin::Agitate(0), 0, Target::X),
        (Origin::Peak(0), 1, Target::Knob(1)),
        (Origin::Bright, 2, Target::Y),
        (Origin::F0, 1, Target::X),
    ] {
        let to = Dest::slot(slot, target);
        assert!(patch.mods.connect(Connection {
            from,
            to,
            amount: 0.3
        }));
    }
    patch.mods.peak[0].trigger = mod_dag::Trigger::Flux;
    patch
}

#[test]
fn the_block_size_does_not_matter() {
    let input = noise(9600, 14);
    let mut live = with(
        Topology::FeedbackLoop,
        [Engine::Reson, Engine::Grain, Engine::Loris],
    );
    live.scene.slots[0].bank.active_count = 5;
    let patch = busy_patch();
    let reference = run_in(&mut processor(), &live, &patch, &input, 32);
    for block in [1, 7, 64, 480, 9600] {
        let out = run_in(&mut processor(), &live, &patch, &input, block);
        assert_eq!(out, reference, "blocks of {block}");
    }
}

#[test]
fn a_reset_repeats_the_render() {
    let input = noise(9600, 15);
    let mut live = with(
        Topology::Serial,
        [Engine::Chisel, Engine::Grain, Engine::Space],
    );
    live.regime = LatencyRegime::Spectral;
    let patch = busy_patch();
    let mut p = processor();
    run_in(&mut p, &live, &patch, &input, 512);
    p.reset();
    let a = run_in(&mut p, &live, &patch, &input, 512);
    p.reset();
    let b = run_in(&mut p, &live, &patch, &input, 512);
    assert_eq!(a, b);
}

/// The biggest step between neighbouring samples.
fn jump(x: &[f32]) -> f32 {
    x.array_windows()
        .map(|[a, b]| (a - b).abs())
        .fold(0.0, f32::max)
}

/// How loud a tone of [`tuned`] is, for one of 1.
const DRONE: f32 = 0.18;

/// LORIS alone, which plays a tone by itself.
fn tuned(hz: f32) -> Scene {
    let mut s = with(
        Topology::Serial,
        [Engine::Loris, Engine::Tape, Engine::Space],
    )
    .scene;
    s.slots[1].on = false;
    s.slots[2].on = false;
    s.slots[0].bank.x[0] = Engine::Loris.axes()[0].map.norm(hz);
    s.slots[0].bank.y[0] = 0.0;
    s.slots[0].knobs[knob::loris::FOLLOW] = 0.5;
    s.slots[0].spread = 0.0;
    s
}

#[test]
fn a_cell_of_the_same_structure_morphs() {
    let mut patch = AudioPatch::default();
    patch.cells[5] = Some(tuned(800.0));
    let live = Live {
        scene: tuned(200.0),
        morph_seconds: 1.0,
        ..Live::default()
    };
    let mut p = processor();
    let silence = vec![[0.0; 2]; 24_000];
    let play = |p: &mut Processor| left(&run_in(p, &live, &patch, &silence, 128));
    let level = f64::from(DRONE);
    assert!(tone(&play(&mut p)[4800..], 200.0, 48e3) > 0.6 * level);
    p.event(Event::Recall(5), None);
    let first_half = play(&mut p);
    let second_half = play(&mut p);
    // Halfway in time it is halfway in pitch: 400 Hz.
    assert!(tone(&second_half[..960], 420.0, 48e3) > 0.6 * level);
    let steepest = 0.12 * DRONE; // An 800 Hz sine moves 0.105 per sample.
    assert!(jump(&first_half) < steepest && jump(&second_half) < steepest);
    assert!(tone(&play(&mut p)[2400..], 800.0, 48e3) > 0.6 * level);
    assert_eq!(p.cell, Some(5));
}

#[test]
fn another_structure_crossfades_without_a_click_or_a_gap() {
    let mut patch = AudioPatch::default();
    let mut other = tuned(300.0);
    other.topology = Topology::SplitDual;
    patch.cells[2] = Some(other);
    let live = Live {
        scene: tuned(300.0),
        glide_seconds: 0.2,
        ..Live::default()
    };
    let mut p = processor();
    let silence = vec![[0.0; 2]; 24_000];
    run_in(&mut p, &live, &patch, &silence, 128);
    p.event(
        Event::NoteOn {
            note: 38,
            velocity: 1.0,
        },
        Some(36),
    );
    let out = left(&run_in(&mut p, &live, &patch, &silence, 128));
    assert!(jump(&out) < 0.07 * DRONE, "{}", jump(&out));
    for part in out.chunks(1600) {
        assert!(rms(part) > 0.3 * DRONE, "{}", rms(part));
    }
    assert!(p.fade.is_none());
    let now = p.voices[p.active].structure();
    assert_eq!(now.topology, Topology::SplitDual);
}

#[test]
fn an_unused_cell_does_nothing() {
    let mut p = processor();
    let live = Live::default();
    p.event(Event::Recall(3), None);
    run(&mut p, &live, &noise(960, 1));
    assert_eq!((p.cell, p.recalls, p.fade.is_none()), (None, 0, true));
}

#[test]
fn the_host_following_a_morph_does_not_cut_it_short() {
    let mut patch = AudioPatch::default();
    patch.cells[0] = Some(tuned(800.0));
    let mut live = Live {
        scene: tuned(200.0),
        ..Live::default()
    };
    let mut p = processor();
    let silence = vec![[0.0; 2]; 4800];
    run_in(&mut p, &live, &patch, &silence, 128);
    p.event(Event::Recall(0), None);
    // The editor writes the cell to the parameters right away.
    live.scene = tuned(800.0);
    run_in(&mut p, &live, &patch, &silence, 128);
    let x = p.wanted.slots[0].bank.x[0];
    assert!(x < 0.5 * (tuned(200.0).slots[0].bank.x[0] + tuned(800.0).slots[0].bank.x[0]));
    // A knob that is really turned counts now.
    live.scene.slots[0].mix = 0.25;
    run_in(&mut p, &live, &patch, &silence[..64], 32);
    assert!((p.wanted.slots[0].mix - 0.25).abs() < 1e-6);
}

#[test]
fn changes_during_a_crossfade_arrive_in_the_end() {
    let mut p = processor();
    let mut live = Live::default();
    let input = noise(2400, 20);
    for topology in TOPOLOGIES.into_iter().rev() {
        live.scene.topology = topology;
        run(&mut p, &live, &input[..100]);
    }
    run(&mut p, &live, &input);
    run(&mut p, &live, &input);
    assert_eq!(p.voices[p.active].structure().topology, Topology::Serial);
    assert!(p.fade.is_none());
}

#[test]
fn the_latency_of_a_regime_never_moves() {
    let mut live = Live {
        regime: LatencyRegime::Spectral,
        ..Live::default()
    };
    let mut p = processor();
    let input = noise(4800, 21);
    for engine in Engine::ALL {
        for topology in TOPOLOGIES {
            live.scene.slots[0].engine = engine;
            live.scene.slots[0].knobs = engine.default_knobs();
            live.scene.topology = topology;
            live.mix = 0.0;
            run(&mut p, &live, &input);
            let out = run(&mut p, &live, &input);
            for i in FRAME..input.len() {
                assert!((out[i][0] - input[i - FRAME][0]).abs() < 1e-6);
            }
        }
    }
}

#[test]
fn a_frozen_capture_plays_in_a_loop() {
    let mut p = processor();
    let mut live = Live {
        mix: 0.0,
        ..Live::default()
    };
    run(&mut p, &live, &sine(48_000, 500.0, SR, 0.5));
    p.rings.resample.set_frozen(true);
    live.scene.slots[0].source = Source::Resample;
    for s in &mut live.scene.slots {
        s.mix = 0.0;
    }
    live.mix = 1.0;
    let silence = vec![[0.0; 2]; 96_000];
    let out = left(&run(&mut p, &live, &silence));
    assert!(tone(&out[24_000..], 500.0, 48e3) > 0.45);
}

#[test]
fn the_seam_of_a_loop_does_not_click() {
    let mut p = processor();
    let mut live = Live::default();
    // Its end and its beginning are half a turn apart.
    run(&mut p, &live, &sine(48_000, 313.5, SR, 0.5));
    p.rings.resample.set_frozen(true);
    live.scene.slots[0] = crate::dsp::scene::SlotScene::new(Engine::Tape);
    live.scene.slots[0].source = Source::Resample;
    live.scene.slots[1].on = false;
    live.scene.slots[2].on = false;
    let out = left(&run(&mut p, &live, &vec![[0.0; 2]; 144_000]));
    let own = 0.5 * std::f32::consts::TAU * 313.5 / SR;
    assert!(jump(&out[24_000..]) < 2.0 * own, "{}", jump(&out[24_000..]));
}

#[test]
fn a_spectral_stage_is_as_late_as_reported_at_every_rate() {
    for sr in [44.1e3, 96e3, 192e3] {
        let late = Processor::latency(LatencyRegime::Spectral, sr);
        let input = noise(4 * late, 23);
        let mut live = with(
            Topology::ParallelMerge,
            [Engine::Chisel, Engine::Tape, Engine::Tape],
        );
        live.regime = LatencyRegime::Spectral;
        live.scene.slots[0].bank.active_count = 0;
        live.scene.slots[1].on = false;
        live.scene.slots[2].on = false;
        let out = run(&mut Processor::new(sr, Rings::new(1.0, sr)), &live, &input);
        let rest: Vec<f32> = (2 * late + 2000..input.len())
            .map(|i| out[i][0] - input[i - late][0])
            .collect();
        assert!(
            rms(&rest) < 1e-4 * rms(&left(&input)),
            "{sr}: {}",
            rms(&rest)
        );
    }
}

#[test]
fn broken_input_leaves_no_trace() {
    let mut x = noise(4800, 22);
    x[100] = [f32::NAN, f32::INFINITY];
    x[101] = [1e30, -1e30];
    for topology in TOPOLOGIES {
        let mut live = with(topology, [Engine::Reson, Engine::Tape, Engine::Chisel]);
        live.regime = LatencyRegime::Spectral;
        let out = run(&mut processor(), &live, &x);
        assert!(out.iter().flatten().all(|v| v.is_finite()));
    }
}

#[test]
fn the_loop_keeps_itself_in_check() {
    let mut live = with(
        Topology::FeedbackLoop,
        [Engine::Tape, Engine::Grain, Engine::Reson],
    );
    live.scene.feedback = 1.0;
    for s in &mut live.scene.slots {
        s.bank.active_count = 8;
        s.bank.z.0.fill(1.0);
    }
    let out = run(&mut processor(), &live, &noise(96_000, 23));
    assert!(out.iter().flatten().all(|v| v.abs() < 60.0));
}

#[test]
fn cross_excite_rings_a_with_b() {
    let mut live = with(
        Topology::CrossExcite,
        [Engine::Reson, Engine::Tape, Engine::Space],
    );
    live.scene.slots[0].knobs[knob::reson::EXCITER] = 0.5;
    live.scene.slots[1].source = Source::Sidechain;
    live.scene.slots[2].on = false;
    let (main, side) = (vec![[0.0; 2]; 24_000], noise(24_000, 24));
    let mut out = vec![[0.0; 2]; main.len()];
    processor().process(&live, &AudioPatch::default(), &main, Some(&side), &mut out);
    assert!(rms(&left(&out)[12_000..]) > 0.01);
}

#[test]
fn a_chord_is_the_keys_held_together() {
    let mut p = Processor::new(SR, Rings::new(0.1, SR));
    let on = |note| Event::NoteOn {
        note,
        velocity: 1.0,
    };
    let chord = |p: &Processor| {
        let mut t = Telemetry::default();
        p.report(&mut t);
        t.chord
    };
    p.event(on(60), None);
    p.event(on(64), None);
    p.event(Event::NoteOff(60), None);
    p.event(Event::NoteOff(64), None);
    assert_eq!(chord(&p), 1 << 60 | 1 << 64);
    p.event(on(50), None);
    assert_eq!(chord(&p), 1 << 50);
    // Keys that recall cells are not notes.
    p.event(on(3), Some(0));
    assert_eq!(chord(&p), 1 << 50);
}
