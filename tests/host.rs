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
fn the_parameters_are_fixed() {
    clap::alone();
    let p = Instance::new(FX, 48_000.0);
    let params: &clap_plugin_params = p.extension(CLAP_EXT_PARAMS).expect("params");
    // SAFETY: the extension belongs to the living plugin.
    let count = || unsafe { params.count.expect("count")(p.0) };
    let before = count();
    // The global nine, three slots of thirteen, four macros of four and the lanes; the wrapper
    // adds Bypass where a plugin has none.
    assert!((128..=129).contains(&before), "{before}");
    play(&p, 5, None);
    assert_eq!(count(), before);
}
