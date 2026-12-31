//! The editor's gestures, driven by the events a window would send.

#[path = "../examples/support/headless.rs"]
mod headless;

use array::dsp::mod_dag::{Dest, Origin, Target};
use array::dsp::spec::Engine;
use array::params::gesture;
use array::presets::FACTORY;
use array::ui::{DESIGN, SKIN, View};
use egui::{Event, Key, Modifiers, PointerButton, Pos2, Rect, pos2, vec2};
use headless::Rig;

/// The plane of the pad: the canvas without the axis strip and the margin.
const PLANE: Rect = Rect::from_min_max(pos2(54.0, 182.0), pos2(626.0, 482.0));

struct Desk {
    rig: Rig,
    view: View,
    ctx: egui::Context,
    time: f64,
    modifiers: Modifiers,
}

impl Desk {
    fn new() -> Self {
        let rig = Rig::new();
        let ctx = egui::Context::default();
        zerosize_ui::install(&ctx, SKIN);
        let mut desk = Self {
            view: View::new(rig.params.clone()),
            rig,
            ctx,
            time: 1.0,
            modifiers: Modifiers::NONE,
        };
        // egui needs a frame to learn where things are.
        desk.frame(vec![]);
        desk.frame(vec![]);
        desk
    }

    fn preset(&mut self, name: &str) {
        let (_, make) = FACTORY.iter().find(|(n, _)| *n == name).expect("a preset");
        self.rig.params.apply(&self.rig.gui.param_setter(), make());
        self.frame(vec![]);
    }

    fn frame(&mut self, events: Vec<Event>) {
        self.time += 0.016;
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(
                Pos2::ZERO,
                vec2(DESIGN.0 as f32, DESIGN.1 as f32),
            )),
            time: Some(self.time),
            events: std::iter::once(Event::ModifiersChanged(self.modifiers))
                .chain(events)
                .collect(),
            ..Default::default()
        };
        let mut out = self.ctx.run_ui(input, |ui| {
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE)
                .show(ui, |ui| self.view.draw(ui, &self.rig.gui));
        });
        out.textures_delta.clear();
    }

    fn button(&mut self, at: Pos2, button: PointerButton, pressed: bool) {
        self.frame(vec![Event::PointerButton {
            pos: at,
            button,
            pressed,
            modifiers: self.modifiers,
        }]);
    }

    fn click(&mut self, at: Pos2) {
        self.frame(vec![Event::PointerMoved(at)]);
        self.button(at, PointerButton::Primary, true);
        self.button(at, PointerButton::Primary, false);
    }

    /// Clicks far enough apart not to be a double-click.
    fn wait(&mut self) {
        self.time += 1.0;
        self.frame(vec![]);
    }

    fn double_click(&mut self, at: Pos2) {
        self.wait();
        self.click(at);
        self.click(at);
    }

    fn drag(&mut self, from: Pos2, to: Pos2) {
        self.wait();
        self.frame(vec![Event::PointerMoved(from)]);
        self.button(from, PointerButton::Primary, true);
        for t in [0.25, 0.5, 0.75, 1.0] {
            self.frame(vec![Event::PointerMoved(from.lerp(to, t))]);
        }
        self.button(to, PointerButton::Primary, false);
        self.frame(vec![]);
    }

    /// Replace the text of the open field and accept it.
    fn enter(&mut self, text: &str) {
        self.frame(vec![Event::Text(text.to_owned())]);
        self.key(Key::Enter);
        self.frame(vec![]);
    }

    fn key(&mut self, key: Key) {
        for pressed in [true, false] {
            self.frame(vec![Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: self.modifiers,
            }]);
        }
    }

    fn count(&self) -> usize {
        self.rig.params.shared.read(|p| p.banks[0].active_count)
    }

    fn cursor(&self, i: usize) -> [f32; 3] {
        let p = self.rig.params.shared.read(|p| p.banks[0].point(i));
        [p.x, p.y, p.z]
    }

    /// Where cursor `i` of the first slot is on the screen.
    fn place(&self, i: usize) -> Pos2 {
        let [x, y, _] = self.cursor(i);
        pos2(
            egui::lerp(PLANE.x_range(), x),
            egui::lerp(PLANE.bottom()..=PLANE.top(), y),
        )
    }

    /// The centre of a knob of the 2x5 grid.
    fn knob(i: usize) -> Pos2 {
        pos2(
            664.0 + 115.2 * (i % 5) as f32 + 57.6,
            176.0 + 122.0 * (i / 5) as f32 + 44.0,
        )
    }
}

/// Where the first cursor of INIT is.
const INIT_X: f32 = 0.6;

const KNOB: fn(u8) -> Dest = |k| Dest::slot(0, Target::Knob(k));

#[test]
fn clicks_add_and_double_clicks_remove_cursors() {
    let mut d = Desk::new();
    let start = d.count();
    d.click(PLANE.min + vec2(40.0, 30.0));
    assert_eq!(d.count(), start + 1);
    let [x, y, _] = d.cursor(start);
    assert!(
        (x - 40.0 / 572.0).abs() < 0.01 && (y - 0.9).abs() < 0.01,
        "{x} {y}"
    );
    d.double_click(d.place(start));
    assert_eq!(d.count(), start);
    // Two quick clicks on nothing add one, and do not take it away again.
    d.double_click(PLANE.min + vec2(40.0, 30.0));
    assert_eq!(d.count(), start + 1);
}

#[test]
fn the_last_cursor_stays() {
    let mut d = Desk::new();
    for _ in 0..40 {
        d.double_click(d.place(0));
    }
    assert_eq!(d.count(), 1);
}

#[test]
fn drags_move_a_cursor_finely_or_along_one_axis() {
    let mut d = Desk::new();
    d.preset("TAPE CHOIR");
    let from = d.place(0);
    let [x, y, z] = d.cursor(0);
    d.drag(from, from + vec2(57.2, -30.0));
    let [x1, y1, z1] = d.cursor(0);
    assert!((x1 - x - 0.1).abs() < 0.01 && (y1 - y - 0.1).abs() < 0.01 && z1 == z);

    d.modifiers = Modifiers::SHIFT;
    let from = d.place(0);
    d.drag(from, from + vec2(57.2, 0.0));
    let [x2, ..] = d.cursor(0);
    assert!((x2 - x1 - 0.01).abs() < 0.002, "{}", x2 - x1);

    d.modifiers = Modifiers::ALT;
    let from = d.place(0);
    d.drag(from, from + vec2(57.2, 20.0));
    let [x3, y3, _] = d.cursor(0);
    assert!((x3 - x2 - 0.1).abs() < 0.01 && y3 == y1);
}

#[test]
fn a_box_selects_cursors_that_move_and_turn_together() {
    let mut d = Desk::new();
    d.preset("TAPE CHOIR");
    let n = d.count();
    let before: Vec<_> = (0..n).map(|i| d.cursor(i)).collect();
    d.drag(PLANE.min + vec2(2.0, 2.0), PLANE.max - vec2(2.0, 2.0));
    let from = d.place(0);
    d.drag(from, from + vec2(28.6, 0.0));
    d.frame(vec![Event::PointerMoved(d.place(0))]);
    d.frame(vec![Event::MouseWheel {
        unit: egui::MouseWheelUnit::Line,
        delta: vec2(0.0, -2.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Wheel,
        modifiers: Modifiers::NONE,
    }]);
    for (i, was) in before.iter().enumerate() {
        let is = d.cursor(i);
        assert!((is[0] - was[0] - 0.05).abs() < 0.01, "cursor {i}");
        assert!((is[2] - was[2] + 0.04).abs() < 0.001, "cursor {i}");
    }
}

#[test]
fn a_modulator_drops_onto_a_knob_more_than_once() {
    let mut d = Desk::new();
    let flux = pos2(1000.0, 670.0);
    d.drag(flux, Desk::knob(1));
    d.drag(flux, Desk::knob(1));
    // On nothing, nothing.
    d.drag(flux, pos2(700.0, 590.0));
    let c = d.rig.params.shared.read(|p| p.mods.connections.clone());
    assert_eq!(c.len(), 2, "{c:?}");
    assert!(c.iter().all(|c| c.from == Origin::Flux && c.to == KNOB(1)));
}

#[test]
fn values_and_expressions_are_typed() {
    let mut d = Desk::new();
    gesture(
        &d.rig.gui.param_setter(),
        &d.rig.params.slots[0].engine,
        Engine::Reson,
    );
    let expression = |d: &Desk| {
        d.rig
            .params
            .shared
            .read(|p| p.mods.expression(KNOB(0)).map(str::to_owned))
    };
    d.double_click(Desk::knob(0));
    d.enter("30 %");
    let v = d.rig.params.slots[0].knobs[0].value.value();
    assert!((v - 0.3).abs() < 1e-4, "{v}");

    d.double_click(Desk::knob(0));
    d.enter("= 0.2 + i * m1");
    assert_eq!(expression(&d).as_deref(), Some("= 0.2 + i * m1"));

    // A mistake keeps the field open and changes nothing.
    d.double_click(Desk::knob(0));
    d.enter("= 0.2 + nonsense");
    assert_eq!(expression(&d).as_deref(), Some("= 0.2 + i * m1"));
    d.key(Key::Escape);

    // A plain value replaces the expression.
    d.double_click(Desk::knob(0));
    d.enter("10 %");
    assert_eq!(expression(&d), None);
}

#[test]
fn a_locked_knob_is_left_alone_by_rnd() {
    let mut d = Desk::new();
    let at = Desk::knob(0);
    d.frame(vec![Event::PointerMoved(at)]);
    d.button(at, PointerButton::Secondary, true);
    d.button(at, PointerButton::Secondary, false);
    assert_eq!(d.rig.params.shared.read(|p| p.locks[0]), 1);
    let knobs = |d: &Desk| -> Vec<f32> {
        let slot = &d.rig.params.slots[0];
        slot.knobs.iter().map(|k| k.value.value()).collect()
    };
    let before = knobs(&d);
    d.click(pos2(336.0, 550.0));
    let after = knobs(&d);
    assert_eq!(before[0], after[0]);
    assert_ne!(before[1..], after[1..]);
}

#[test]
fn cells_store_and_recall_a_scene() {
    let mut d = Desk::new();
    d.preset("GLASS SWARM");
    let snap = pos2(422.0, 40.0);
    d.click(snap);
    let stored = d
        .rig
        .params
        .shared
        .read(|p| p.grid[0].as_deref().copied())
        .expect("a stored scene");
    assert_eq!(stored.slots[0].engine, Engine::Reson);
    d.preset("INIT");
    d.rig
        .params
        .shared
        .edit(|p| p.grid[0] = Some(Box::new(stored)));
    d.wait();
    d.click(snap);
    let silence = vec![[0.0; 2]; 4800];
    d.rig.run(&silence);
    d.frame(vec![]);
    assert_eq!(d.rig.params.slots[0].engine.value(), Engine::Reson);
    let banks = d.rig.params.shared.read(|p| p.banks);
    assert_eq!(banks[0].x, stored.slots[0].bank.x);
    // The controls are there at once, and the sound on its way: the morph takes a second.
    let now = d.rig.params.shared.telemetry();
    let progress = now.progress.expect("a running morph");
    assert!((0.05..0.2).contains(&progress), "{progress}");
    let [from, heard, to] = [INIT_X, now.slots[0].frame.x[0], stored.slots[0].bank.x[0]];
    assert!(
        (heard - from).abs() < 0.2 * (to - from).abs() + 0.02,
        "{heard}"
    );
    d.rig.run(&vec![[0.0; 2]; 72_000]);
    let now = d.rig.params.shared.telemetry();
    assert!((now.slots[0].frame.x[0] - to).abs() < 0.02 && now.progress.is_none());
}
