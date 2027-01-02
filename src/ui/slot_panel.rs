//! The slot in view: its engine, a line for each of its controls, and below them what drives the
//! control that was touched last.

use egui::{Align2, CornerRadius, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use nice_plug::prelude::Enum;
use zerosize_ui::{Button, PopupList, Stepper, Type, metrics};

use super::State;
use super::control::{
    Cx, DROP_AMOUNT, Typed, can_lock, choice, clipped, cross, is_locked, label, name_of, options,
    param, prose, row, rule, slide, target, toggle_lock, wire,
};
use super::scales::{Tones, scatter};
use crate::dsp::expr_vm::AUTOS;
use crate::dsp::mod_dag::{Dest, MAX_CONNECTIONS, MODS, Origin, Target};
use crate::dsp::scene::SlotScene;
use crate::dsp::spec::{Engine, KNOBS, Map, PERCENT_SPEC, Source, Spec};
use crate::params::{SLOT_NAMES, gesture};

/// How far RANDOM goes.
static AMOUNT: Spec = Spec {
    name: "AMOUNT",
    map: PERCENT_SPEC.map,
    default: 0.5,
};

const ROW: f32 = 28.0;
const LINE: f32 = 28.0;
/// RANDOM and how far it goes, in one frame.
const CHANCE_W: f32 = 212.0;
const NAME_W: f32 = 120.0;
/// Of what drives the control in focus.
const DRIVERS_H: f32 = 160.0;

pub fn show(ui: &mut Ui, cx: &Cx, st: &mut State, at: Rect) {
    let s = st.slot;
    let p = &cx.params.slots[s];
    let head = at.with_max_y(at.top() + metrics::BUTTON_H);
    let letter = head.left_center();
    let blue = cx.skin.accent;
    label(
        ui,
        letter,
        Align2::LEFT_CENTER,
        SLOT_NAMES[s],
        Type::VALUE_SM,
        blue,
    );
    row(ui, head.with_min_x(letter.x + 18.0), 0.0, |ui| {
        let picked = choice(ui, &cx.set, &p.engine, "", Type::READOUT);
        if let Some(engine) = picked {
            start(cx, s, engine);
            st.pad.forget();
            st.focus = Dest::slot(s, Target::Knob(0));
        }
    });
    let place = Rect::from_center_size(head.center(), vec2(head.width(), LINE));
    chance(ui, cx, st, place.with_min_x(head.right() - CHANCE_W));

    // In the order of the sound: what it hears, how much of it, and what the engine does.
    let line = |y: f32| Rect::from_min_size(pos2(at.left(), y), vec2(at.width(), ROW));
    let mut y = head.bottom() + 10.0;
    let hears = line(y);
    let ink = cx.skin.ink_2();
    let left = hears.left_center();
    label(ui, left, Align2::LEFT_CENTER, "HEARS", Type::CAPTION, ink);
    let now = p.source.value().to_index();
    let mut i = now;
    let body = hears.with_min_x(hears.left() + NAME_W);
    options(ui, body, Source::variants(), &mut i, "hears");
    if i != now {
        gesture(&cx.set, &p.source, Source::from_index(i));
    }
    if ui.rect_contains_pointer(hears) {
        st.info = "MAIN is the path, SIDE the sidechain, RESAMPLE what CAPTURE on GRID holds.";
    }
    y += ROW;
    for t in [Target::Mix, Target::Spread] {
        param(ui, cx, st, line(y), NAME_W, Dest::slot(s, t));
        y += ROW;
    }
    y += 12.0;
    let engine = cx.engine(s);
    let knobs = &engine.knobs()[..engine.knobs().len().min(KNOBS)];
    let is_choice = |k: &usize| matches!(knobs[*k].map, Map::Steps(_));
    let is_spectral = cx.latency_plan().spectral[s];
    let used = (0..knobs.len()).filter(|k| engine.uses(*k, is_spectral));
    // What is turned, then what is chosen.
    let (chosen, turned): (Vec<_>, Vec<_>) = used.partition(is_choice);
    for k in turned.into_iter().chain(chosen) {
        let to = Dest::slot(s, Target::Knob(k as u8));
        param(ui, cx, st, line(y), NAME_W, to);
        y += ROW;
    }
    // The engine with the most controls leaves less room below them.
    let y = (at.bottom() - DRIVERS_H).max(y + 12.0);
    rule(ui, cx, at.x_range(), y);
    drivers(ui, cx, st, at.with_min_y(y + 12.0));
}

/// RANDOM, and how far it goes.
fn chance(ui: &mut Ui, cx: &Cx, st: &mut State, at: Rect) {
    const BUTTON_W: f32 = 92.0;
    let skin = cx.skin;
    let button = at.with_max_x(at.left() + BUTTON_W);
    let resp = ui.interact(button, ui.scope_id().with("random"), Sense::click());
    if resp.hovered() {
        st.info = "Moves the cursors and every control of this slot that is not locked, as far as the slider says.";
    }
    if resp.clicked() {
        randomize(cx, st);
    }
    let corner = CornerRadius::same(metrics::RADIUS_MD);
    let p = ui.painter();
    if resp.is_pointer_button_down_on() {
        p.rect_filled(button, corner, skin.press());
    }
    let (edge, ink) = if resp.hovered() {
        (skin.ink, skin.ink)
    } else {
        (skin.line_hi(), skin.ink_2())
    };
    p.rect_stroke(at, corner, Stroke::new(1.0_f32, edge), StrokeKind::Inside);
    let line = Stroke::new(1.0_f32, skin.line());
    p.vline(button.right(), at.y_range().shrink(8.0), line);
    let middle = button.center();
    label(
        ui,
        middle,
        Align2::CENTER_CENTER,
        "RANDOM",
        Type::BUTTON,
        ink,
    );

    let mut v = st.amount;
    let track = at
        .with_min_x(at.right() - 68.0)
        .with_max_x(at.right() - 12.0);
    slide(ui, cx, track, 0.0, &mut v, &AMOUNT, "amount");
    st.amount = v.max(0.1);
    let value = AMOUNT.map.text(st.amount);
    let end = track.left_center() - vec2(10.0, 0.0);
    label(
        ui,
        end,
        Align2::RIGHT_CENTER,
        &value,
        Type::VALUE_SM,
        skin.ink,
    );
}

fn randomize(cx: &Cx, st: &mut State) {
    let s = st.slot;
    let engine = cx.engine(s);
    let tones = Tones::new(&cx.patch.scale, cx.patch.root, cx.now.chord);
    let amount = st.amount;
    let axes = engine.axes_in(cx.latency_plan().spectral[s]);
    let rng = &mut st.rng;
    cx.params
        .shared
        .edit(|p| scatter(&mut p.banks[s], engine, axes, amount, &tones, rng));
    let knobs = (0..engine.knobs().len().min(KNOBS)).map(|k| Target::Knob(k as u8));
    for t in knobs.chain([Target::Spread, Target::Mix]) {
        let to = Dest::slot(s, t);
        if !is_locked(cx, to) {
            let v = cx.value(to);
            // A silent slot is no surprise worth having.
            let low = if t == Target::Mix { 0.4 } else { 0.0 };
            let there = low + (1.0 - low) * st.rng.unit();
            cx.write(to, v + (there - v) * amount);
        }
    }
}

/// `engine` was chosen for slot `s`: give it its own defaults. The cursors keep their places.
fn start(cx: &Cx, s: usize, engine: Engine) {
    let new = SlotScene::new(engine);
    for (p, v) in cx.params.slots[s].knobs.iter().zip(new.knobs) {
        gesture(&cx.set, &p.value, v);
    }
    cx.params.shared.edit(|p| {
        let old = p.banks[s];
        p.banks[s] = new.bank;
        p.banks[s].active_count = old.active_count.clamp(1, engine.max_cursors());
        if old.active_count > 1 {
            p.banks[s].x = old.x;
        }
    });
}

/// What drives the control in focus, by how much, and the ways to add to it.
fn drivers(ui: &mut Ui, cx: &Cx, st: &mut State, at: Rect) {
    let to = st.focus;
    let skin = cx.skin;
    let shared = &cx.params.shared;
    let mods = &cx.patch.mods;
    let head = at.with_max_y(at.top() + LINE);
    actions(ui, cx, st, head, to);

    let lines = at.with_min_y(head.bottom() + 6.0);
    let formula = mods.expression(to);
    let wired: Vec<usize> = (0..mods.connections.len())
        .filter(|i| mods.connections[*i].to == to)
        .collect();
    let auto = mods.auto_of(to);
    if wired.is_empty() && formula.is_none() && auto.is_none() {
        prose(
            ui,
            lines.left_top() + vec2(0.0, 14.0),
            "Nothing moves it. Add a source, or drag one here from below.",
            skin.ink_3(),
        );
    }
    let mut scroll = ui.new_child(egui::UiBuilder::new().max_rect(lines));
    egui::ScrollArea::vertical()
        .id_salt(("wired", to))
        .auto_shrink(false)
        .show(&mut scroll, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            if let Some(text) = formula {
                let (r, _) = ui.allocate_exact_size(vec2(lines.width(), LINE), Sense::hover());
                let place = r.with_max_x(r.right() - 30.0);
                let resp = ui.interact(place, ui.scope_id().with("formula"), Sense::click());
                let ink = if resp.hovered() {
                    skin.ink
                } else {
                    skin.ink_2()
                };
                clipped(
                    ui,
                    r.left_center(),
                    place.width(),
                    text,
                    Type::VALUE_SM,
                    ink,
                );
                if resp.clicked() {
                    st.typed = Typed::open(cx, to, place);
                }
                if cross(ui, cx, r, "formula") {
                    shared.edit(|p| p.mods.set_expression(to, None));
                }
            }
            if let Some(k) = auto {
                let (r, _) = ui.allocate_exact_size(vec2(lines.width(), LINE), Sense::hover());
                lane(ui, cx, r, to, k.into());
            }
            for i in wired {
                let (r, _) = ui.allocate_exact_size(vec2(lines.width(), LINE), Sense::hover());
                wire(ui, cx, r, i, &mods.connections[i].from.label());
            }
        });
    // What touches the pad or the list itself lands on the control shown.
    target(ui, cx, st, at, to);
}

/// What can be added to a control besides the sources.
const HOST: &str = "HOST LANE";
const FORMULA: &str = "FORMULA";

/// The name of `to`, and buttons for what can be done with it.
fn actions(ui: &mut Ui, cx: &Cx, st: &mut State, head: Rect, to: Dest) {
    const ADD_W: f32 = 132.0;
    const LOCK_W: f32 = 76.0;
    let mut x = head.right();
    let mut button = |ui: &mut Ui, name: &str, w: f32, active: bool| {
        let r = Rect::from_min_max(pos2(x - w, head.top()), pos2(x, head.bottom()));
        x -= w + 8.0;
        ui.put(r, Button::new(name).height(LINE).width(w).active(active))
    };
    let id = egui::Id::unique("array-add-source");
    let is_open = PopupList::is_open(ui.ctx(), id);
    let add = button(ui, "ADD SOURCE", ADD_W, is_open);
    if add.clicked() {
        PopupList::set_open(ui.ctx(), id, !is_open);
    }
    if can_lock(to) {
        let resp = button(ui, "LOCK", LOCK_W, is_locked(cx, to));
        if resp.on_hover_text("RANDOM leaves it alone").clicked() {
            toggle_lock(cx, to);
        }
    }
    if PopupList::is_open(ui.ctx(), id) {
        let all: Vec<Origin> = [Origin::Control, Origin::Agitate, Origin::Peak]
            .into_iter()
            .flat_map(|kind| (0..MODS as u8).map(kind))
            .chain(Origin::FEATURES)
            .filter(|from| to.accepts(*from))
            .collect();
        let mut names: Vec<String> = all.iter().map(|o| o.label()).collect();
        names.push(FORMULA.to_owned());
        let autos = &cx.patch.mods.autos;
        let free = (0..AUTOS as u8).find(|k| !autos.contains_key(k));
        if cx.patch.mods.auto_of(to).is_none() && free.is_some() {
            names.push(HOST.to_owned());
        }
        let list = PopupList::new(id, &names).rows(MODS).show(ui, add.rect);
        match list.picked.map(|i| (all.get(i), names[i].as_str())) {
            Some((Some(from), _)) => {
                if !cx.connect(*from, to, DROP_AMOUNT) {
                    st.say(ui, format!("AT MOST {MAX_CONNECTIONS} CONNECTIONS"));
                }
            }
            Some((None, FORMULA)) => st.typed = Typed::formula(cx, to, head),
            Some(_) => cx.params.shared.edit(|p| {
                if let Some(k) = free {
                    p.mods.autos.insert(k, to);
                }
            }),
            None => {}
        }
        if list.close {
            PopupList::set_open(ui.ctx(), id, false);
        }
    }
    let (name, width) = (name_of(to, cx.spec(to)), x - head.left() - 8.0);
    let at = head.left_center();
    clipped(ui, at, width, &name, Type::CAPTION, cx.skin.ink);
    if let Dest::Slot { slot, .. } = to {
        let letter = SLOT_NAMES[usize::from(slot)];
        clipped(ui, at, width, letter, Type::CAPTION, cx.skin.accent);
    }
}

/// The lane `k` through which the host sets `to`.
fn lane(ui: &mut Ui, cx: &Cx, r: Rect, to: Dest, k: i32) {
    let shared = &cx.params.shared;
    let mut lane = k;
    let name = |k: i32| format!("AUTO {:02}", k + 1);
    row(ui, r, 0.0, |ui| {
        let stepper = Stepper::new(&mut lane, 0..=AUTOS as i32 - 1)
            .caption(HOST)
            .format(&name)
            .style(Type::VALUE_SM)
            .list(PopupList::ROWS);
        if ui.add(stepper).changed() {
            shared.edit(|p| {
                p.mods.autos.retain(|_, d| *d != to);
                p.mods.autos.insert(lane as u8, to);
            });
        }
    });
    if cross(ui, cx, r, "lane") {
        shared.edit(|p| p.mods.autos.retain(|_, d| *d != to));
    }
}
