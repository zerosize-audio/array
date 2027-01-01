//! Both plugins, loaded the way a CLAP host loads them.

#[path = "../examples/support/clap.rs"]
mod clap;

use clap::{Instance, ids};
use clap_sys::ext::gui::{CLAP_EXT_GUI, clap_plugin_gui};
use clap_sys::ext::note_ports::{CLAP_EXT_NOTE_PORTS, clap_plugin_note_ports};
use clap_sys::ext::params::{CLAP_EXT_PARAMS, clap_plugin_params};

const FX: &std::ffi::CStr = c"com.zerosize-audio.array";
const MIDI: &std::ffi::CStr = c"com.zerosize-audio.array-midi";

/// A saw on the main input and silence on the sidechain, in blocks of uneven sizes.
fn play(p: &Instance, blocks: usize, note: Option<i16>) -> f32 {
    let mut phase = 0.0_f32;
    let mut peak = 0.0_f32;
    for b in 0..blocks {
        let n = [512, 1, 37, 256, 480][b % 5];
        let saw: Vec<f32> = (0..n)
            .map(|_| {
                phase = (phase + 220.0 / 48_000.0).fract();
                phase - 0.5
            })
            .collect();
        let mut main = [saw.clone(), saw];
        p.process(
            &mut main,
            &mut [vec![0.0; n], vec![0.0; n]],
            note.filter(|_| b == 0),
        );
        for v in main.iter().flatten() {
            assert!(v.is_finite());
            peak = peak.max(v.abs());
        }
    }
    peak
}

#[test]
fn the_binary_holds_both_plugins() {
    assert_eq!(ids(), [FX, MIDI]);
}

#[test]
fn both_plugins_play() {
    clap::alone();
    for id in ids() {
        let p = Instance::new(id, 48_000.0);
        let peak = play(&p, 200, (id == MIDI).then_some(60));
        assert!((0.01..8.0).contains(&peak), "{id:?} peaks at {peak}");
        assert!(p.extension::<clap_plugin_gui>(CLAP_EXT_GUI).is_some());
        // Only one of them asks for notes.
        let notes = p.extension::<clap_plugin_note_ports>(CLAP_EXT_NOTE_PORTS);
        let ports = notes.map_or(0, |n| {
            // SAFETY: the extension belongs to the living plugin.
            unsafe { n.count.expect("count")(p.0, true) }
        });
        assert_eq!(ports, u32::from(id == MIDI), "{id:?}");
    }
}

#[test]
fn state_survives_and_carries_over() {
    clap::alone();
    let a = Instance::new(FX, 44_100.0);
    play(&a, 10, None);
    let state = a.save();
    assert_ne!(state, Vec::<u8>::new());
    let b = Instance::new(FX, 96_000.0);
    b.load(&state);
    play(&b, 10, None);
    assert_eq!(b.save(), state);
}

#[test]
fn a_project_with_eight_knobs_gets_the_others_where_they_rest() {
    clap::alone();
    let p = Instance::new(FX, 48_000.0);
    // The length of the JSON comes first.
    let saved = || -> serde_json::Value { serde_json::from_slice(&p.save()[8..]).expect("JSON") };
    let load = |state: &serde_json::Value| {
        let text = state.to_string();
        let mut bytes = (text.len() as u64).to_le_bytes().to_vec();
        bytes.extend(text.bytes());
        p.load(&bytes);
    };
    let mut state = saved();
    let late = ["knob_9_1", "knob_10_2", "knob_12_3"];
    for id in late {
        state["params"][id]["f32"] = 0.25.into();
    }
    load(&state);
    assert_eq!(
        late.map(|id| saved()["params"][id]["f32"].as_f64()),
        [Some(0.25); 3]
    );
    let params = state["params"].as_object_mut().expect("parameters");
    params.retain(|id, _| {
        !["knob_9_", "knob_10_", "knob_11_", "knob_12_", "knob_13_"]
            .iter()
            .any(|k| id.starts_with(k))
    });
    load(&state);
    assert_eq!(
        late.map(|id| saved()["params"][id]["f32"].as_f64()),
        [Some(0.5), Some(0.0), Some(0.5)]
    );
}

#[test]
fn the_parameters_are_fixed() {
    clap::alone();
    let p = Instance::new(FX, 48_000.0);
    let params: &clap_plugin_params = p.extension(CLAP_EXT_PARAMS).expect("params");
    // SAFETY: the extension belongs to the living plugin.
    let count = || unsafe { params.count.expect("count")(p.0) };
    let before = count();
    // The global nine, three slots of eighteen, four macros of four and the lanes; the wrapper
    // adds Bypass where a plugin has none.
    assert!((143..=144).contains(&before), "{before}");
    play(&p, 5, None);
    assert_eq!(count(), before);
}

/// How loud the end is of a second of a saw and of `side`, 440 Hz or silence, in blocks of 480.
fn end_of(p: &Instance, side: bool) -> f32 {
    let wave = |hz: f32, i: usize| ((i as f32 * hz / 48_000.0).fract() - 0.5) * 0.5;
    let mut peak = 0.0_f32;
    for b in 0..100 {
        let of = |hz| {
            (b * 480..(b + 1) * 480)
                .map(move |i| wave(hz, i))
                .collect::<Vec<_>>()
        };
        let mut main = [of(220.0), of(220.0)];
        let other = if side { of(440.0) } else { vec![0.0; 480] };
        p.process(&mut main, &mut [other.clone(), other], None);
        if b >= 90 {
            peak = main.iter().flatten().fold(peak, |m, v| m.max(v.abs()));
        }
    }
    peak
}

#[test]
fn the_input_stands_in_for_a_sidechain_that_never_plays() {
    clap::alone();
    let p = Instance::new(FX, 48_000.0);
    let mut state: serde_json::Value = serde_json::from_slice(&p.save()[8..]).expect("JSON");
    // The first slot takes the sidechain and passes it on; the others are off.
    for (id, value) in [("source_1", "side"), ("engine_1", "chisel")] {
        state["params"][id] = serde_json::json!({ "string": value });
    }
    for id in ["on_2", "on_3"] {
        state["params"][id]["bool"] = false.into();
    }
    state["params"]["mix"]["f32"] = 1.0.into();
    let text = state.to_string();
    let mut bytes = (text.len() as u64).to_le_bytes().to_vec();
    bytes.extend(text.bytes());
    p.load(&bytes);
    let unconnected = end_of(&p, false);
    assert!(unconnected > 0.02, "silent: {unconnected}");
    let plays = end_of(&p, true);
    assert!(plays > 0.02, "silent: {plays}");
    // Now that it has played, its pauses are silence.
    end_of(&p, false);
    let pauses = end_of(&p, false);
    assert!(pauses < 1e-3, "the input is heard: {pauses}");
}
