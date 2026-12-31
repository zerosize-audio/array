//! What the SDK asks of every plugin, with patches that together use every port.

use triple_buffer::triple_buffer;
use zerosize_xmod::conformance::{Conformance, id_list};

use super::*;
use crate::dsp::cursor::Rng;
use crate::dsp::mod_dag::{Connection, Dest as To, MODS, Origin, Target, Trigger};
use crate::dsp::scene::{Scene, SlotScene};
use crate::dsp::spec::{Engine, Source as From, Topology};
use crate::dsp::{Event, Rings};
use crate::state::Mods;

const SR: f32 = 48_000.0;
const FRAMES: usize = 24_000;
/// Tests that the conformance check is split into.
const PARTS: usize = 6;

fn scene(turn: usize) -> Scene {
    let mut scene = Scene {
        topology: if turn.is_multiple_of(2) {
            Topology::FeedbackLoop
        } else {
            Topology::ParallelMerge
        },
        feedback: 0.5,
        slots: std::array::from_fn(|s| SlotScene::new(Engine::ALL[(turn + 2 * s) % 6])),
    };
    for (s, slot) in scene.slots.iter_mut().enumerate() {
        slot.mix = 0.7;
        slot.bank.active_count = 3;
        for i in 0..3 {
            slot.bank.x[i] = 0.3 + 0.1 * i as f32;
        }
        // Not at the ends, where a move would be cut off.
        for (k, spec) in slot.engine.knobs().iter().enumerate() {
            if !spec.map.is_stepped() {
                slot.knobs[k] = 0.4;
            }
        }
        if s == 1 {
            slot.source = From::Sidechain;
        }
    }
    scene
}

/// The modulators all move something, in a way that every setting of theirs matters to.
fn mods() -> Mods {
    let mut mods = Mods::default();
    for m in 0..MODS as u8 {
        let i = usize::from(m);
        mods.agitate[i].knobs = [0.7, 0.4, 0.4, 0.4, 0.4];
        mods.peak[i].knobs = [0.3, 0.3, 0.4, 0.2, 0.2, 0.9];
        mods.peak[i].trigger = Trigger::Midi;
        mods.peak[i].poly = true;
        for (from, target) in [
            (Origin::Control(m), Target::Z),
            (Origin::Agitate(m), Target::X),
            (Origin::Peak(m), Target::Knob(0)),
        ] {
            mods.connections.push(Connection {
                from,
                to: To::slot(i % 3, target),
                amount: 0.2,
            });
        }
    }
    mods
}

fn rack(turn: usize) -> Rack {
    let scene = scene(turn);
    let mut package = Package::default();
    package.audio.mods = mods().compile();
    let mut near = scene;
    near.slots.iter_mut().for_each(|s| s.bank.y[0] = 0.4);
    let mut far = scene;
    far.slots[2] = SlotScene::new(Engine::ALL[(turn + 1) % 6]);
    (package.audio.cells[0], package.audio.cells[1]) = (Some(near), Some(far));
    let mut rack = Rack::new(triple_buffer(&package).1);
    let mut processor = Processor::new(SR, Rings::new(0.1, SR));
    processor.reset();
    rack.processor = Some(Box::new(processor));
    rack.live = Live {
        scene,
        mix: 0.8,
        morph_seconds: 0.1,
        glide_seconds: 0.1,
        ..Live::default()
    };
    // Every block hears the same, so it is a tone with an overtone or two.
    let mut noise = Rng::new(3);
    rack.main = std::array::from_fn(|i| {
        let saw = i as f32 / CHUNK as f32 - 0.5;
        [saw * 0.4 + 0.05 * noise.bipolar(), saw * 0.3]
    });
    rack.side = Some(rack.main.map(|[l, r]| [r, -l]));
    rack
}

fn play(rack: &mut Rack, key: u8, on: bool) {
    let Some(processor) = &mut rack.processor else {
        return;
    };
    if !on {
        processor.event(Event::NoteOff(key), None);
        return;
    }
    processor.event(
        Event::NoteOn {
            note: key,
            velocity: 0.7,
        },
        None,
    );
    processor.event(Event::Pressure(0.5), None);
    processor.event(Event::Slide(0.4), None);
    // The second key morphs, the third one fades to another engine.
    match key {
        55 => processor.event(Event::Recall(0), None),
        64 => processor.event(Event::Recall(1), None),
        _ => {}
    }
    for k in &mut rack.live.play.controls {
        *k = [f32::from(key) / 100.0, 0.15, 0.25, 0.5];
    }
}

fn conforms(part: usize) {
    let mut check = Conformance::new(|| rack(0), play);
    for turn in 1..6 {
        check = check.also(move || rack(turn));
    }
    check
        .length(FRAMES, CHUNK)
        .ids(include_str!("ids.txt"))
        .share(part, PARTS)
        .check()
        .unwrap_or_else(|problems| panic!("\n{problems}\nThe ids now:\n{}", id_list::<Rack>()));
}

#[test]
fn conforms_1() {
    conforms(0);
}

#[test]
fn conforms_2() {
    conforms(1);
}

#[test]
fn conforms_3() {
    conforms(2);
}

#[test]
fn conforms_4() {
    conforms(3);
}

#[test]
fn conforms_5() {
    conforms(4);
}

#[test]
fn conforms_6() {
    conforms(5);
}
