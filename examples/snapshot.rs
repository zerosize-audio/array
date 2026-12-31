//! Draw every page of the editor to PNG files, with a sound running through the plugin.
//!
//! `cargo run --example snapshot -- <directory> [scale]`

#[path = "support/headless.rs"]
mod headless;
mod support;

use std::path::PathBuf;

use array::presets::FACTORY;
use array::ui::{DESIGN, SKIN, TABS, View};
use headless::{Rig, SR};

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

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = PathBuf::from(args.next().unwrap_or_else(|| "target/snapshots".to_owned()));
    let scale: f32 = args.next().map_or(1.0, |s| s.parse().expect("a scale"));
    std::fs::create_dir_all(&dir).expect("the directory");
    let music = music(4.0);
    // One preset, page and slot per picture; together they show every engine and page.
    let shots = [
        ("glass", 1, 0, 0),
        ("tape", 2, 1, 0),
        ("grain", 3, 2, 0),
        ("canon", 3, 0, 0),
        ("chisel", 4, 0, 0),
        ("space", 5, 3, 2),
        ("loris", 6, 0, 1),
    ];
    for (name, preset, tab, slot) in shots {
        let mut rig = Rig::new();
        let set = rig.gui.param_setter();
        rig.params.apply(&set, FACTORY[preset].1());
        for (cell, (_, make)) in FACTORY.iter().enumerate().skip(1) {
            let scene = Box::new(make().scene);
            rig.params.shared.edit(|p| p.grid[cell - 1] = Some(scene));
        }
        rig.run(&music);
        let mut view = View::new(rig.params.clone());
        view.open(tab, slot);
        let size = egui::vec2(DESIGN.0 as f32, DESIGN.1 as f32);
        let mut at = 0;
        let image = support::render(SKIN, size, scale, |ui| {
            zerosize_ui::faceplate(ui);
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
