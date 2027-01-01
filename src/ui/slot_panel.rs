//! The slot in view: its engine, a fixed 2x5 grid of knobs, and below them what drives the
//! control that was touched last.

use egui::{Align2, Rect, Sense, Ui, pos2, vec2};
use zerosize_ui::{Button, Capsule, PopupList, Stepper, Type, metrics};

use super::State;
use super::control::{
    Cx, DROP_AMOUNT, Typed, can_lock, choice, clipped, cross, is_locked, knob, label, name_of,
    prose, row, rule, target, toggle_lock, wire,
};
use crate::dsp::expr_vm::AUTOS;
use crate::dsp::mod_dag::{Dest, MAX_CONNECTIONS, MODS, Origin, Target};
use crate::dsp::scene::SlotScene;
use crate::dsp::spec::{Engine, KNOBS};
use crate::params::gesture;

const ROW: f32 = 128.0;
const LINE: f32 = 28.0;

pub fn show(ui: &mut Ui, cx: &Cx, st: &mut State, at: Rect) {
    let s = st.slot;
    let p = &cx.params.slots[s];
    let head = at.with_max_y(at.top() + metrics::BUTTON_H);
    row(ui, head, 28.0, |ui| {
        if let Some(engine) = choice(ui, &cx.set, &p.engine, "ENGINE") {
            start(cx, s, engine);
            st.pad.forget();
            st.focus = Dest::slot(s, Target::Knob(0));
        }
        choice(ui, &cx.set, &p.source, "HEARS");
    });
    let mut on = p.on.value();
    let width = Capsule::width_for(ui, "ON");
    let place = Rect::from_min_max(pos2(head.right() - width, head.top()), head.max);
    row(ui, place, 0.0, |ui| {
        let resp = ui.add(Capsule::new(&mut on, "ON"));
        if resp.changed() {
            gesture(&cx.set, &p.on, on);
        }
        target(ui, cx, st, resp.rect, Dest::slot(s, Target::On));
    });

    let engine = cx.engine(s);
    let used = engine.knobs().len().min(KNOBS);
    let w = at.width() / 5.0;
    let targets = (0..used)
        .map(|k| (k, Target::Knob(k as u8)))
        // Always in the same place, whatever the engine.
        .chain([(8, Target::Spread), (9, Target::Mix)]);
    let top = head.bottom() + 18.0;
    for (i, t) in targets {
        let cell = Rect::from_min_size(
            pos2(at.left() + w * (i % 5) as f32, top + ROW * (i / 5) as f32),
            vec2(w, ROW - 12.0),
        );
        knob(ui, cx, st, cell, Dest::slot(s, t));
    }
    let y = top + 2.0 * ROW;
    rule(ui, cx, at.x_range(), y);
    drivers(ui, cx, st, at.with_min_y(y + 10.0));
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

    let foot = at.with_min_y(at.bottom() - 24.0);
    let lines = Rect::from_min_max(pos2(at.left(), head.bottom() + 6.0), foot.right_top());
    let formula = mods.expression(to);
    let wired: Vec<usize> = (0..mods.connections.len())
        .filter(|i| mods.connections[*i].to == to)
        .collect();
    if wired.is_empty() && formula.is_none() {
        prose(
            ui,
            lines.left_top() + vec2(0.0, 14.0),
            "Nothing moves it yet. Add a source, or drag one here from below.",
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
            for i in wired {
                let (r, _) = ui.allocate_exact_size(vec2(lines.width(), LINE), Sense::hover());
                wire(ui, cx, r, i, &mods.connections[i].from.label());
            }
        });
    // What touches the pad or the list itself lands on the control shown.
    target(ui, cx, st, at, to);
    lane(ui, cx, foot, to);
}

/// The name of `to`, and buttons for what can be done with it.
fn actions(ui: &mut Ui, cx: &Cx, st: &mut State, head: Rect, to: Dest) {
    const NAMES: [(&str, f32); 3] = [("ADD SOURCE", 132.0), ("FORMULA", 104.0), ("LOCK", 76.0)];
    let mut x = head.right();
    let mut button = |ui: &mut Ui, (name, w): (&str, f32), active: bool| {
        let r = Rect::from_min_max(pos2(x - w, head.top()), pos2(x, head.bottom()));
        x -= w + 8.0;
        let button = Button::new(name).height(LINE).width(w).active(active);
        ui.put(r, button)
    };
    if can_lock(to) {
        let resp = button(ui, NAMES[2], is_locked(cx, to));
        if resp.on_hover_text("RANDOM leaves it alone").clicked() {
            toggle_lock(cx, to);
        }
    }
    let formula = button(ui, NAMES[1], false);
    if formula
        .on_hover_text("Compute it: = 0.5 + m1 * 0.3")
        .clicked()
    {
        st.typed = Typed::formula(cx, to, head);
    }
    let id = egui::Id::unique("array-add-source");
    let add = button(ui, NAMES[0], PopupList::is_open(ui.ctx(), id));
    if add.clicked() {
        PopupList::set_open(ui.ctx(), id, !PopupList::is_open(ui.ctx(), id));
    }
    if PopupList::is_open(ui.ctx(), id) {
        let all: Vec<Origin> = [Origin::Control, Origin::Agitate, Origin::Peak]
            .into_iter()
            .flat_map(|kind| (0..MODS as u8).map(kind))
            .chain(Origin::FEATURES)
            .filter(|from| to.accepts(*from))
            .collect();
        let names: Vec<String> = all.iter().map(|o| o.label()).collect();
        let list = PopupList::new(id, &names).rows(MODS).show(ui, add.rect);
        if let Some(i) = list.picked
            && !cx.connect(all[i], to, DROP_AMOUNT)
        {
            st.say(ui, format!("AT MOST {MAX_CONNECTIONS} CONNECTIONS"));
        }
        if list.close {
            PopupList::set_open(ui.ctx(), id, false);
        }
    }
    clipped(
        ui,
        head.left_center(),
        x - head.left() - 8.0,
        &name_of(to, cx.spec(to)),
        Type::CAPTION,
        cx.skin.ink,
    );
}

/// The host automation lane of `to`.
fn lane(ui: &mut Ui, cx: &Cx, at: Rect, to: Dest) {
    let mut auto = cx.patch.mods.auto_of(to).map_or(0, |k| i32::from(k) + 1);
    let name = |k: i32| match k {
        0 => "NONE".to_owned(),
        k => format!("AUTO {k:02}"),
    };
    row(ui, at, 0.0, |ui| {
        let stepper = Stepper::new(&mut auto, 0..=AUTOS as i32)
            .caption("HOST LANE")
            .format(&name)
            .style(Type::VALUE_SM)
            .list(PopupList::ROWS);
        if ui.add(stepper).changed() {
            cx.params.shared.edit(|p| {
                p.mods.autos.retain(|_, d| *d != to);
                if auto > 0 {
                    p.mods.autos.insert(auto as u8 - 1, to);
                }
            });
        }
    });
    if auto > 0 {
        label(
            ui,
            at.right_center(),
            Align2::RIGHT_CENTER,
            "The host sets it",
            Type::BODY.sized(13.0),
            cx.skin.ink_3(),
        );
    }
}
