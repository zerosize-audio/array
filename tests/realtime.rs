//! The audio thread neither allocates nor frees, whatever happens to the patch meanwhile.

use std::sync::Arc;

use array::dsp::engines::Stereo;
use array::dsp::mod_dag::{Connection, Dest, Origin, Target, Trigger};
use array::dsp::spec::{Engine, LatencyRegime, Topology, knob};
use array::dsp::{Event, Processor, Telemetry};
use array::params::ArrayParams;
use array::shared::Shared;
use array::state::Patch;
use nice_assert_no_alloc::assert_no_alloc;
use nice_plug::prelude::Params;

const SR: f32 = 48_000.0;

fn busy(patch: &mut Patch) {
    for s in 0..3 {
        patch.banks[s].active_count = 7;
        for i in 0..7 {
            patch.banks[s].x[i] = i as f32 / 7.0;
        }
    }
    for from in Origin::FEATURES
        .into_iter()
        .chain((0..4).map(Origin::Agitate))
        .chain((0..4).map(Origin::Peak))
    {
        for (slot, target) in [(0, Target::X), (1, Target::Y), (2, Target::Knob(1))] {
            patch.mods.connections.push(Connection {
                from,
                to: Dest::slot(slot, target),
                amount: 0.1,
            });
        }
    }
    patch.mods.peak[1].trigger = Trigger::Agitate(0);
    for (slot, text) in [
        "trk + spread(i) * 0.1",
        "slew(amp, 5, 100)",
        "sah(ag1, pk2)",
    ]
    .into_iter()
    .enumerate()
    {
        patch
            .mods
            .set_expression(Dest::slot(slot, Target::Z), Some(text.to_owned()));
    }
}

/// The framework installs the watching allocator, which ends the process. Make sure it does,
/// in a process of its own.
#[test]
#[cfg(debug_assertions)]
fn the_watch_is_on() {
    const CHILD: &str = "ARRAY_ALLOCATE_ON_PURPOSE";
    if std::env::var_os(CHILD).is_some() {
        assert_no_alloc(|| drop(std::hint::black_box(vec![1_u8])));
        return;
    }
    let child = std::process::Command::new(std::env::current_exe().expect("this test"))
        .args(["--exact", "the_watch_is_on"])
        .env(CHILD, "1")
        .output()
        .expect("runs");
    assert!(!child.status.success());
}

#[test]
fn processing_never_allocates() {
    let (shared, mut ends) = Shared::new();
    let shared = Arc::new(shared);
    let params = ArrayParams::new(shared.clone());
    shared.prepare(SR);
    shared.edit(busy);
    let mut processor = Processor::new(SR, params.rings().clone());
    processor.reset();
    let mut seed = array::dsp::cursor::Rng::new(1);
    let input: Vec<Stereo> = (0..777).map(|_| [seed.bipolar(), seed.bipolar()]).collect();
    let mut out = vec![[0.0; 2]; input.len()];
    let mut telemetry = Telemetry::default();

    // Every engine in every topology and regime, with a crossfade in between each time.
    for regime in [LatencyRegime::Realtime, LatencyRegime::Spectral] {
        for topology in [
            Topology::Serial,
            Topology::ParallelMerge,
            Topology::SplitDual,
            Topology::CrossExcite,
            Topology::FeedbackLoop,
        ] {
            for shift in 0..Engine::ALL.len() {
                let mut live = params.live(ends.patch.read());
                live.regime = regime;
                live.scene.topology = topology;
                for (s, slot) in live.scene.slots.iter_mut().enumerate() {
                    slot.engine = Engine::ALL[(s * 2 + shift) % Engine::ALL.len()];
                    slot.knobs = slot.engine.default_knobs();
                    if slot.engine == Engine::Loris && shift % 2 == 1 {
                        // The input moves in one piece.
                        slot.knobs[knob::loris::TIMBRE] = 1.0;
                    }
                }
                if shift == 3 {
                    shared.edit(|p| p.grid[4] = Some(Box::new(live.scene)));
                }
                assert_no_alloc(|| {
                    let package = ends.patch.read();
                    let same = params.live(package);
                    std::hint::black_box(&same);
                    processor.event(
                        Event::NoteOn {
                            note: 60,
                            velocity: 0.8,
                        },
                        None,
                    );
                    for _ in 0..6 {
                        processor.process(&live, &package.audio, &input, Some(&input), &mut out);
                    }
                    processor.event(Event::Recall(4), None);
                    processor.process(&live, &package.audio, &input, None, &mut out);
                    processor.report(&mut telemetry);
                    processor.reset();
                });
                assert!(out.iter().flatten().all(|v| v.is_finite()));
            }
        }
    }
}

#[test]
fn a_project_comes_back_as_it_was() {
    let make = || {
        let shared = Arc::new(Shared::new().0);
        shared.prepare(SR);
        ArrayParams::new(shared)
    };
    let a = make();
    a.shared.edit(busy);
    let stored = a.serialize_fields();
    let b = make();
    b.deserialize_fields(&stored);
    // As text, because lanes without a cursor are not stored.
    assert_eq!(b.serialize_fields(), stored);
    assert_eq!(b.shared.read(|p| p.mods.connections.len()), 48);
}

#[test]
fn the_parameter_tree_is_fixed_and_its_ids_are_unique() {
    let params = ArrayParams::new(Arc::new(Shared::new().0));
    let ids: Vec<String> = params.param_map().into_iter().map(|p| p.0).collect();
    let mut unique = ids.clone();
    unique.sort();
    unique.dedup();
    assert_eq!(unique.len(), ids.len());
    // Projects depend on these. Add to them, but never rename or remove one.
    for id in [
        "mix",
        "gain",
        "topology",
        "feedback",
        "morph",
        "glide",
        "regime",
        "listen",
        "grid_octave",
        "engine_1",
        "on_2",
        "source_3",
        "knob_1_1",
        "knob_8_3",
        "knob_13_3",
        "slot_mix_1",
        "spread_3",
        "macro_1",
        "smooth_2",
        "delay_3",
        "loop_4",
        "auto_1",
        "auto_64",
    ] {
        assert!(ids.iter().any(|i| i == id), "{id} is missing from {ids:?}");
    }
    assert_eq!(ids.len(), 9 + 3 * 18 + 4 * 4 + 64);
}
