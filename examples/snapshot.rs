//! Draw every page of the editor to PNG files, with a sound running through the plugin.
//!
//! `cargo run --example snapshot -- <directory> [scale]`

#[path = "support/headless.rs"]
mod headless;
#[path = "support/station.rs"]
mod station;
mod support;

use station::Draft;
use std::path::PathBuf;

use array::presets::{BANKS, FACTORY};
use array::ui::{DESIGN, LIGHT, SKIN, TABS, View};
use headless::{Rig, SR};
use zerosize_ui::Chrome;
use zerosize_xmod::{Address, Panel, Studio};

/// Samples between two frames.
const FRAME: usize = 800;

/// A plucked line, so that every page has something to show.
fn music(seconds: f32) -> Vec<[f32; 2]> {
    let notes = [220.0_f32, 329.63, 440.0, 261.63];
    let mut phase = 0.0_f32;
    (0..(seconds * SR) as usize)
        .map(|i| {
            let beat = i as f32 / SR * 3.0;
            phase = (phase + notes[beat as usize % notes.len()] / SR).fract();
            let v = (2.0 * phase - 1.0) * 0.5 * (-5.0 * beat.fract()).exp();
            [v, v * 0.8]
        })
        .collect()
}

/// The page that needs company.
const XMOD: usize = 2;

fn connect(rig: &Rig, others: &[Rig]) {
    let panels = [&others[0], rig, &others[1]].map(|r| r.params.xmod.panel().expect("a place"));
    let meet = || {
        for _ in 0..3 {
            panels.iter().for_each(Panel::tick);
        }
    };
    meet();
    let routes = [
        (0, "agitate_1.out", 1, "x_1", 0.4),
        (0, "slot_1.out", 1, "input.side", 0.8),
        (0, "input.amp", 1, "feedback", -0.5),
        (1, "peak_2.out", 0, "knob_1_1", 0.3),
        (1, "input.flux", 0, "agitate_1.freq", 0.6),
        (0, "macro_1.out", 2, "morph", 2.0),
    ];
    for (from, source, to, dest, depth) in routes {
        let port = |i: usize, port: &str| Address {
            instance: panels[i].id(),
            port: port.to_owned(),
        };
        panels[1]
            .connect(port(from, source), port(to, dest), depth)
            .expect("a route");
    }
    meet();
}

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = PathBuf::from(args.next().unwrap_or_else(|| "target/snapshots".to_owned()));
    let scale: f32 = args.next().map_or(1.0, |s| s.parse().expect("a scale"));
    std::fs::create_dir_all(&dir).expect("the directory");
    let music = music(4.0);
    // One preset, page and slot per picture; together they show every engine and page.
    let shots = [
        ("glass", 1, 0, 0),
        ("tape", 2, 3, 0),
        ("grain", 3, 4, 0),
        ("canon", 3, 1, 0),
        ("chisel", 4, 0, 0),
        ("space", 5, 5, 2),
        ("loris", 6, 0, 1),
        ("space", 5, 2, 0),
        ("light", 1, 0, 0),
    ];
    for (name, preset, tab, slot) in shots {
        let is_light = name == "light";
        let mut rig = Rig::new();
        let set = rig.gui.param_setter();
        rig.params.apply(&set, FACTORY[preset].make());
        for (cell, factory) in BANKS[0].presets.iter().enumerate().skip(1) {
            let scene = Box::new(factory.make().scene);
            rig.params.shared.edit(|p| p.grid[cell - 1] = Some(scene));
        }
        rig.params.shared.edit(|p| p.is_light = is_light);
        rig.run(&music);
        // Two more for the XMOD page, and routes in both directions.
        let studio = Studio::loopback();
        let others = vec![Rig::new(), Rig::new()];
        rig.join(&studio);
        for other in &others {
            other.join(&studio);
        }
        if tab == XMOD {
            connect(&rig, &others);
        }
        let mut view = View::new(rig.params.clone());
        view.open(tab, slot);
        let size = egui::vec2(DESIGN.0 as f32, DESIGN.1 as f32);
        let mut station = Draft {
            shot: view.shot(),
            size,
            scale,
            texture: None,
        };
        let mut at = 0;
        let image = support::render(if is_light { LIGHT } else { SKIN }, size, scale, |ui| {
            if view.is_opaque() {
                zerosize_ui::chrome_with(ui, Chrome::Rules, tab, &mut []);
            } else {
                zerosize_ui::chrome_with(ui, Chrome::Rules, tab, &mut [&mut station]);
            }
            view.draw(ui, &rig.gui);
            // Time passes between frames: the tracks and levels need some.
            rig.run(&music[at..at + FRAME]);
            at = (at + FRAME) % (music.len() - FRAME);
            if name == "canon" {
                // A gesture for the cursors to follow.
                let turn = (at as f32 / SR * 3.0).sin() * 0.4 + 0.5;
                let macros = &rig.params.macros[0];
                rig.gui.param_setter().set_parameter(&macros.value, turn);
            }
        });
        let path = dir.join(format!("{name}-{}.png", TABS[tab].to_lowercase()));
        image.save(&path);
        println!("{}", path.display());
    }
}
