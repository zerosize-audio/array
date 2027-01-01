//! The editor's gestures, driven by the events a window would send.

#[path = "../examples/support/headless.rs"]
mod headless;

use array::dsp::mod_dag::{Dest, Origin, Target};
use array::dsp::spec::{Engine, LatencyRegime, knob::loris};
use array::params::{MORPH, gesture};
use array::presets::{BANKS, FACTORY, find};
use array::ui::{DESIGN, LIGHT, SKIN, TABS, View, guide};
use egui::{Event, Key, Modifiers, PointerButton, Pos2, Rect, pos2, vec2};
use headless::Rig;
use zerosize_ui::Skin;

/// The plane of the pad: the canvas without its margin and the values of X.
const PLANE: Rect = Rect::from_min_max(pos2(54.0, 214.0), pos2(706.0, 584.0));

struct Desk {
    rig: Rig,
    view: View,
    ctx: egui::Context,
    time: f64,
    modifiers: Modifiers,
    /// The pages the last frame asked the browser for.
    opened: Vec<String>,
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
            opened: Vec::new(),
        };
        // egui needs a frame to learn where things are.
        desk.frame(vec![]);
        desk.frame(vec![]);
        desk
    }

    fn preset(&mut self, name: &str) {
        let preset = find(name).expect("a preset").make();
        self.rig.params.apply(&self.rig.gui.param_setter(), preset);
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
        self.opened = (out.platform_output.commands.into_iter())
            .filter_map(|c| match c {
                egui::OutputCommand::OpenUrl(to) => Some(to.url),
                _ => None,
            })
            .collect();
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

    /// The slider of knob `i`, in an engine whose first ones are no choices.
    fn knob(i: usize) -> Pos2 {
        pos2(1000.0, 312.0 + 28.0 * i as f32)
    }
}

/// The slider of SPREAD.
const SPREAD: Pos2 = pos2(1000.0, 272.0);
/// The handles of two sources, the curve of one, and some buttons.
const FLUX: Pos2 = pos2(959.0, 760.0);
const AGITATE_2: Pos2 = pos2(351.0, 760.0);
const AGITATE_2_CURVE: Pos2 = pos2(460.0, 760.0);
const RANDOM: Pos2 = pos2(1078.0, 174.0);
/// In the last column of the list that it opens.
const HOST_LANE: Pos2 = pos2(1202.0, 606.0);
const ADD_SOURCE: Pos2 = pos2(1174.0, 534.0);
const UNDO: Pos2 = pos2(1066.0, 30.0);
const HELP: Pos2 = pos2(1222.0, 30.0);

/// The middle of a snapshot in the header, and how far down the slider is.
fn snap(i: usize) -> Pos2 {
    pos2(422.0 + 40.0 * i as f32, 30.0)
}
const SNAP_SLIDER: f32 = 21.0;

/// The slider of an axis under the pad, `t` of the way along.
fn axis(k: usize, t: f32) -> Pos2 {
    // 92 for the name of the cursor, and 24 between two.
    let w = (680.0 - 92.0 - 48.0) / 3.0;
    pos2(40.0 + 92.0 + (w + 24.0) * k as f32 + w * t, 655.0)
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
        (x - 40.0 / PLANE.width()).abs() < 0.01 && (y - (1.0 - 30.0 / PLANE.height())).abs() < 0.01,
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
    d.drag(
        from,
        from + vec2(0.1 * PLANE.width(), -0.1 * PLANE.height()),
    );
    let [x1, y1, z1] = d.cursor(0);
    assert!((x1 - x - 0.1).abs() < 0.01 && (y1 - y - 0.1).abs() < 0.01 && z1 == z);

    d.modifiers = Modifiers::SHIFT;
    let from = d.place(0);
    d.drag(from, from + vec2(0.1 * PLANE.width(), 0.0));
    let [x2, ..] = d.cursor(0);
    assert!((x2 - x1 - 0.01).abs() < 0.002, "{}", x2 - x1);

    d.modifiers = Modifiers::ALT;
    let from = d.place(0);
    d.drag(from, from + vec2(0.1 * PLANE.width(), 20.0));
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
    d.drag(from, from + vec2(0.05 * PLANE.width(), 0.0));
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
    let flux = FLUX;
    d.drag(flux, Desk::knob(1));
    d.drag(flux, Desk::knob(1));
    // On nothing, nothing.
    d.drag(flux, pos2(660.0, 850.0));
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
    d.click(RANDOM);
    let after = knobs(&d);
    assert_eq!(before[0], after[0]);
    assert_ne!(before[1..], after[1..]);
}

#[test]
fn cells_store_and_recall_a_scene() {
    let mut d = Desk::new();
    d.preset("GLASS SWARM");
    let snap = snap(0);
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

#[test]
fn undo_takes_back_one_gesture_at_a_time() {
    let mut d = Desk::new();
    let settle = |d: &mut Desk| {
        d.wait();
        d.frame(vec![]);
    };
    let start = d.count();
    let [x, ..] = d.cursor(0);
    d.click(PLANE.min + vec2(40.0, 30.0));
    settle(&mut d);
    let from = d.place(0);
    d.drag(from, from + vec2(50.0, 0.0));
    settle(&mut d);
    assert!(d.cursor(0)[0] > x + 0.05);
    // By the button, and by the key.
    d.click(UNDO);
    settle(&mut d);
    assert_eq!((d.cursor(0)[0], d.count()), (x, start + 1));
    d.modifiers = Modifiers::COMMAND;
    d.key(Key::Z);
    settle(&mut d);
    assert_eq!(d.count(), start);
    d.modifiers = Modifiers::COMMAND | Modifiers::SHIFT;
    d.key(Key::Z);
    settle(&mut d);
    assert_eq!(d.count(), start + 1);
    d.modifiers = Modifiers::NONE;
    // What the host moves is not the editor's to take back.
    let param = &d.rig.params.slots[0].knobs[0].value;
    d.rig.gui.param_setter().set_parameter(param, 0.77);
    settle(&mut d);
    d.click(UNDO);
    settle(&mut d);
    assert_eq!(d.count(), start);
}

#[test]
fn a_slider_morphs_between_snapshots() {
    let mut d = Desk::new();
    let start = d.cursor(0)[0];
    d.click(snap(0));
    d.wait();
    let from = d.place(0);
    d.drag(from, from + vec2(-0.2 * PLANE.width(), 0.0));
    let end = d.cursor(0)[0];
    d.click(snap(1));
    d.wait();
    let down = vec2(0.0, SNAP_SLIDER);
    d.drag(snap(0) + down, (snap(0) + down).lerp(snap(1) + down, 0.5));
    let mid = d.cursor(0)[0];
    assert!(
        (mid - (start + end) / 2.0).abs() < 0.02,
        "{start} {mid} {end}"
    );
}

#[test]
fn a_cursor_on_the_rubber_band_comes_after_the_pointer() {
    let mut d = Desk::new();
    let [x, ..] = d.cursor(0);
    d.modifiers = Modifiers::COMMAND;
    let from = d.place(0);
    let to = from - vec2(0.4 * PLANE.width(), 0.0);
    d.frame(vec![Event::PointerMoved(from)]);
    d.button(from, PointerButton::Primary, true);
    d.frame(vec![Event::PointerMoved(to)]);
    let near = d.cursor(0)[0];
    assert!((x - 0.15..x).contains(&near), "{near}");
    for _ in 0..200 {
        d.frame(vec![]);
    }
    assert!((d.cursor(0)[0] - (x - 0.4)).abs() < 0.02);
}

#[test]
fn a_source_connects_by_clicks_alone() {
    // Its handle, or its page and CONNECT TO; then the control.
    for by_page in [false, true] {
        let mut d = Desk::new();
        if by_page {
            d.click(AGITATE_2_CURVE);
            d.wait();
            d.click(pos2(1174.0, 462.0));
        } else {
            d.click(AGITATE_2);
        }
        d.wait();
        d.click(Desk::knob(1));
        d.frame(vec![]);
        let c = d.rig.params.shared.read(|p| p.mods.connections.clone());
        assert_eq!(c.len(), 1, "{by_page} {c:?}");
        assert_eq!((c[0].from, c[0].to), (Origin::Agitate(1), KNOB(1)));
    }
}

#[test]
fn the_list_of_sources_offers_a_formula_and_a_host_lane() {
    let mut d = Desk::new();
    d.click(ADD_SOURCE);
    d.frame(vec![]);
    d.key(Key::Escape);
    d.frame(vec![]);
    assert!(d.rig.params.shared.read(|p| p.mods.autos.is_empty()));
    // Columns of four: twelve sources, eight features, and these two.
    d.wait();
    d.click(ADD_SOURCE);
    d.frame(vec![]);
    d.click(HOST_LANE);
    d.frame(vec![]);
    let autos = d.rig.params.shared.read(|p| p.mods.autos.clone());
    assert_eq!(autos.into_iter().collect::<Vec<_>>(), [(0, KNOB(0))]);
}

#[test]
fn a_slider_moves_all_cursors_or_the_selected_one() {
    let mut d = Desk::new();
    d.preset("TAPE CHOIR");
    let n = d.count();
    let all = |d: &Desk| (0..n).map(|i| d.cursor(i)).collect::<Vec<_>>();
    let before = all(&d);
    let middle = before.iter().map(|c| c[1]).sum::<f32>() / n as f32;
    d.drag(axis(1, middle), axis(1, middle - 0.1));
    for (was, is) in before.iter().zip(all(&d)) {
        assert!((is[1] - was[1] + 0.1).abs() < 0.01, "{was:?} {is:?}");
        assert_eq!((is[0], is[2]), (was[0], was[2]));
    }
    // As far as the first one gets, and no cursor comes nearer to another.
    d.drag(axis(1, middle - 0.1), axis(1, 0.0));
    let low = all(&d);
    let gap = |c: &[[f32; 3]]| c[1][1] - c[0][1];
    assert!((gap(&low) - gap(&before)).abs() < 1e-4);
    assert!(low.iter().any(|c| c[1] < 1e-4));

    d.click(d.place(0));
    d.wait();
    let before = all(&d);
    d.click(axis(2, 0.25));
    let after = all(&d);
    assert!((after[0][2] - 0.25).abs() < 0.01);
    assert_eq!(after[1..], before[1..]);
}

#[test]
fn a_double_click_to_type_leaves_the_value_alone() {
    let mut d = Desk::new();
    d.preset("TAPE CHOIR");
    let knob = |d: &Desk| d.rig.params.slots[0].knobs[1].value.value();
    d.rig
        .gui
        .param_setter()
        .set_parameter(&d.rig.params.slots[0].knobs[1].value, 0.1234);
    let bank = d.rig.params.shared.read(|p| p.banks[0]);
    for at in [Desk::knob(1), axis(0, 0.9)] {
        d.double_click(at);
        d.frame(vec![]);
        d.key(Key::Escape);
        d.frame(vec![]);
    }
    assert!((knob(&d) - 0.1234).abs() < 1e-6, "{}", knob(&d));
    assert_eq!(d.rig.params.shared.read(|p| p.banks[0]), bank);
}

#[test]
fn the_times_of_the_grid_are_typed() {
    let mut d = Desk::new();
    d.click(pos2(743.0, 925.0));
    d.double_click(pos2(950.0, 100.0));
    d.enter("3 s");
    let seconds = MORPH.map.value(d.rig.params.morph.value());
    assert!((seconds - 3.0).abs() < 0.05, "{seconds}");
}

#[test]
fn the_editor_is_dark_until_setup_says_light() {
    let mut d = Desk::new();
    assert_eq!(Skin::current(&d.ctx), SKIN);
    d.click(pos2(1210.0, 925.0));
    d.click(pos2(266.0, 244.0));
    d.frame(vec![]);
    assert_eq!(Skin::current(&d.ctx), LIGHT);
    // It is the project's, and a preset leaves it alone.
    d.preset("TAPE CHOIR");
    d.frame(vec![]);
    assert_eq!(Skin::current(&d.ctx), LIGHT);
}

#[test]
fn readable_in_both_colours() {
    for s in [SKIN, LIGHT] {
        for ground in [s.ground, s.well()] {
            assert!(Skin::contrast(ground, s.ink_3()) >= 4.5);
            assert!(Skin::contrast(ground, s.accent) >= 4.5);
        }
    }
}

#[test]
fn the_upright_axis_shows_either_value() {
    let mut d = Desk::new();
    let swapped = |d: &Desk| d.rig.params.shared.read(|p| p.swap[0]);
    let name = pos2(75.0, 220.0);
    for (row, want) in [(1.0, true), (0.0, false)] {
        d.wait();
        d.click(name);
        d.frame(vec![]);
        d.click(pos2(75.0, 262.0 + 26.0 * row));
        assert_eq!(swapped(&d), want);
    }
    // And that placed no cursor.
    assert_eq!(d.count(), 1);
}

/// The tab of the routes between plugins, and its first cell with another plugin.
const XMOD_TAB: Pos2 = pos2(553.0, 925.0);
const SOUND_TAB: Pos2 = pos2(70.0, 925.0);

#[test]
fn the_xmod_page_leaves_the_sound_alone() {
    let mut desk = Desk::new();
    // Drawn before the host has started anything, too.
    desk.click(XMOD_TAB);
    desk.frame(vec![]);
    desk.click(SOUND_TAB);
    desk.double_click(SPREAD);
    desk.enter("30 %");
    let sound = desk.rig.params.sound();

    let studio = zerosize_xmod::Studio::loopback();
    let other = Rig::new();
    desk.rig.join(&studio);
    other.join(&studio);
    let [here, there] = [&desk.rig, &other].map(|r| r.params.xmod.panel().expect("a place"));
    let port = |panel: &zerosize_xmod::Panel, port: &str| zerosize_xmod::Address {
        instance: panel.id(),
        port: port.to_owned(),
    };
    here.tick();
    there.tick();
    here.connect(port(&there, "agitate_1.out"), port(&here, "mix"), 0.5)
        .expect("a route");
    assert_eq!(here.routes().len(), 1);

    // Undo takes back the route here, and the knob on the other pages.
    desk.click(XMOD_TAB);
    desk.modifiers = Modifiers::COMMAND;
    desk.key(Key::Z);
    assert_eq!(here.routes().len(), 0);
    assert_eq!(desk.rig.params.sound(), sound);
    desk.modifiers = Modifiers::NONE;
    desk.click(SOUND_TAB);
    desk.modifiers = Modifiers::COMMAND;
    desk.key(Key::Z);
    assert_ne!(desk.rig.params.sound(), sound);
}

/// The name in the header, and the first row of the list under it.
const PRESET: Pos2 = pos2(247.0, 30.0);

#[test]
fn a_preset_is_chosen_from_a_bank() {
    let mut d = Desk::new();
    let name = |d: &Desk| d.rig.params.shared.read(|p| p.name.clone());
    let next = PRESET + vec2(82.0, 0.0);
    d.click(next);
    assert_eq!(name(&d), FACTORY[1].name);
    d.click(PRESET);
    d.frame(vec![]);
    // Rows of the kit's lists: the banks, then the presets beside them.
    let row = |x: f32, i: f32| pos2(x, 62.0 + 26.0 * (i + 0.5));
    let (banks, presets) = (200.0, 330.0);
    d.click(row(banks, 2.0));
    assert_eq!(name(&d), FACTORY[1].name);
    d.click(row(presets, 3.0));
    assert_eq!(name(&d), BANKS[2].presets[3].name);
    // That closed the lists.
    d.click(row(presets, 4.0));
    assert_eq!(name(&d), BANKS[2].presets[3].name);
    // So do Escape and a click beside them.
    for leave in [true, false] {
        d.click(PRESET);
        d.frame(vec![]);
        if leave {
            d.key(Key::Escape);
        } else {
            d.click(pos2(100.0, 800.0));
        }
        d.frame(vec![]);
        d.click(row(presets, 5.0));
        assert_eq!(name(&d), BANKS[2].presets[3].name);
    }
}

#[test]
fn help_opens_the_guide_at_what_is_in_view() {
    let mut d = Desk::new();
    for tab in 0..TABS.len() {
        for slot in 0..3 {
            d.view.open(tab, slot);
            d.wait();
            d.click(HELP);
            let engine = d.rig.params.slots[slot].engine.value();
            assert_eq!(d.opened, [guide(tab, engine)], "page {tab}, slot {slot}");
        }
    }
}

#[test]
fn loris_shows_what_its_mode_uses() {
    let mut d = Desk::new();
    d.preset("PARTIAL DRIFT");
    let value = |d: &Desk, k: usize| d.rig.params.slots[0].knobs[k].value.value();
    // Five are turned, then MODE, PARTIALS and the others chosen. The first choice is EACH.
    d.click(Desk::knob(1));
    assert!(value(&d, loris::MORPH) > 0.2);
    let set = |d: &mut Desk, v: f32| {
        let param = &d.rig.params.slots[0].knobs[loris::PARTIALS].value;
        gesture(&d.rig.gui.param_setter(), param, v);
        d.frame(vec![]);
    };
    set(&mut d, 1.0);
    let first = pos2(892.0, Desk::knob(6).y);
    d.click(first);
    assert_eq!(value(&d, loris::PARTIALS), 0.0);

    // Without the spectrum it plays GEN, whose controls take the place of PARTIALS.
    let regime = &d.rig.params.regime;
    gesture(&d.rig.gui.param_setter(), regime, LatencyRegime::Realtime);
    d.frame(vec![]);
    set(&mut d, 1.0);
    d.click(first);
    assert_eq!(value(&d, loris::PARTIALS), 1.0);
}
