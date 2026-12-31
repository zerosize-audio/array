//! The slot in view: its engine, a fixed 2x5 grid of knobs, and an inspector that lists
//! everything that drives the control in focus.

use egui::{Align2, Pos2, Rect, Sense, Ui, pos2, vec2};
use zerosize_ui::{Capsule, Slider, Stepper, Type, metrics};

use super::State;
use super::control::{
    Cx, TINY, can_lock, choice, clipped, is_locked, knob, label, name_of, outline, row, target,
    toggle_lock,
};
use crate::dsp::expr_vm::AUTOS;
use crate::dsp::mod_dag::{Dest, Target};
use crate::dsp::scene::SlotScene;
use crate::dsp::spec::{Engine, KNOBS};
use crate::params::gesture;

const ROW: f32 = 122.0;

pub fn show(ui: &mut Ui, cx: &Cx, st: &mut State, at: Rect) {
    let s = st.slot;
    let p = &cx.params.slots[s];
    let head = at.with_max_y(at.top() + metrics::BUTTON_H);
    row(ui, head, 24.0, |ui| {
        let mut on = p.on.value();
        let resp = ui.add(Capsule::new(&mut on, "ON"));
        if resp.changed() {
            gesture(&cx.set, &p.on, on);
        }
        target(ui, cx, st, resp.rect, Dest::slot(s, Target::On));
        if let Some(engine) = choice(ui, &cx.set, &p.engine, "ENGINE") {
            start(cx, s, engine);
            st.pad.forget();
            st.focus = Dest::slot(s, Target::Knob(0));
        }
        choice(ui, &cx.set, &p.source, "SOURCE");
    });

    let engine = cx.engine(s);
    let used = engine.knobs().len().min(KNOBS);
    let w = at.width() / 5.0;
    let targets = (0..used)
        .map(|k| (k, Target::Knob(k as u8)))
        // Always in the same place, whatever the engine.
        .chain([(8, Target::Spread), (9, Target::Mix)]);
    for (i, t) in targets {
        let cell = Rect::from_min_size(
            pos2(
                at.left() + w * (i % 5) as f32,
                head.bottom() + 16.0 + ROW * (i / 5) as f32,
            ),
            vec2(w, ROW - 8.0),
        );
        knob(ui, cx, st, cell, Dest::slot(s, t));
    }
    let below = at.with_min_y(head.bottom() + 16.0 + 2.0 * ROW);
    inspector(ui, cx, st, below);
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

/// What drives the control in focus, and by how much.
pub fn inspector(ui: &mut Ui, cx: &Cx, st: &mut State, at: Rect) {
    let to = st.focus;
    let skin = cx.skin;
    outline(ui, at, skin.line());
    let inner = at.shrink2(vec2(14.0, 8.0));
    let head = inner.with_max_y(inner.top() + 28.0);
    let shared = &cx.params.shared;
    let mods = &cx.patch.mods;

    inspector_head(ui, cx, head, to);
    let list = inner.with_min_y(head.bottom() + 4.0);
    let mut lines = list;
    if let Some(text) = mods.expression(to) {
        let line = list.with_max_y(list.top() + 20.0);
        let cut = cross(ui, cx, line, "expression");
        clipped(
            ui,
            line.left_center(),
            line.width() - 30.0,
            text,
            Type::VALUE_SM,
            skin.accent,
        );
        if cut {
            shared.edit(|p| p.mods.set_expression(to, None));
        }
        lines.min.y += 22.0;
    }
    let wired: Vec<usize> = (0..mods.connections.len())
        .filter(|i| mods.connections[*i].to == to)
        .collect();
    if wired.is_empty() && mods.expression(to).is_none() {
        let hint = "Drag a modulator here. Double-click types a value or = f0 + m1";
        label(
            ui,
            lines.left_top() + vec2(0.0, 10.0),
            Align2::LEFT_CENTER,
            hint,
            TINY,
            skin.ink_3(),
        );
        routes(ui, cx, st, lines.with_min_y(lines.top() + 26.0), to);
        return;
    }
    let mut scroll = ui.new_child(egui::UiBuilder::new().max_rect(lines));
    egui::ScrollArea::vertical()
        .id_salt(("wired", to))
        .auto_shrink(false)
        .show(&mut scroll, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for pair in wired.chunks(2) {
                let (r, _) = ui.allocate_exact_size(vec2(lines.width(), 26.0), Sense::hover());
                for (k, i) in pair.iter().enumerate() {
                    let half = r.width() / 2.0;
                    let r = Rect::from_min_size(
                        r.min + vec2(half * k as f32, 0.0),
                        vec2(half - 12.0, r.height()),
                    );
                    wire(ui, cx, r, *i);
                }
            }
        });
}

/// What drives anything else in the slot of `to`: a click leads there.
fn routes(ui: &Ui, cx: &Cx, st: &mut State, at: Rect, to: Dest) {
    const COLUMNS: usize = 2;
    const H: f32 = 22.0;
    let Dest::Slot { slot, .. } = to else { return };
    let mods = &cx.patch.mods;
    let here = |d: &Dest| matches!(d, Dest::Slot { slot: s, .. } if *s == slot);
    let mut found: Vec<(String, Dest)> = mods
        .expressions
        .iter()
        .map(|e| (e.text.clone(), e.to))
        .chain(mods.connections.iter().map(|c| (c.from.label(), c.to)))
        .filter(|(_, d)| here(d))
        .collect();
    // Copies of one modulator read as one.
    found.dedup();
    let room = COLUMNS * (at.height() / H) as usize;
    let more = found.len().saturating_sub(room);
    if more > 0 {
        found.truncate(room - 1);
    }
    let w = at.width() / COLUMNS as f32;
    let place = |i: usize| {
        Rect::from_min_size(
            at.min + vec2(w * (i % COLUMNS) as f32, H * (i / COLUMNS) as f32),
            vec2(w - 12.0, H),
        )
    };
    for (i, (from, to)) in found.iter().enumerate() {
        let r = place(i);
        let id = ui.scope_id().with(("route", i));
        let resp = ui.interact(r, id, Sense::click());
        let [ink, name] = if resp.hovered() {
            [cx.skin.ink; 2]
        } else {
            [cx.skin.ink_2(), cx.skin.accent]
        };
        let half = r.width() * 0.36;
        clipped(
            ui,
            r.left_center(),
            half - 8.0,
            &name_of(*to, cx.spec(*to)),
            TINY,
            name,
        );
        clipped(
            ui,
            r.left_center() + vec2(half, 0.0),
            r.width() - half,
            from,
            TINY,
            ink,
        );
        if resp.clicked() {
            st.focus = *to;
        }
    }
    if more > 0 {
        let r = place(found.len());
        let text = format!("+{} MORE", more + 1);
        label(
            ui,
            r.left_center(),
            Align2::LEFT_CENTER,
            &text,
            TINY,
            cx.skin.ink_3(),
        );
    }
}

/// One connection: its source, its depth, and a cross to cut it.
fn wire(ui: &mut Ui, cx: &Cx, r: Rect, i: usize) {
    let shared = &cx.params.shared;
    let c = cx.patch.mods.connections[i];
    clipped(
        ui,
        r.left_center(),
        76.0,
        &c.from.label(),
        TINY,
        cx.skin.ink_2(),
    );
    let mut amount = (c.amount * 100.0).round() as i32;
    let format = |v: i32| format!("{v:+}");
    row(ui, r.with_min_x(r.left() + 80.0), 0.0, |ui| {
        let slider = Slider::new(&mut amount, -100..=100)
            .origin(0)
            .default(0)
            .track(r.width() - 80.0 - 24.0 - 46.0)
            .readout(40.0)
            .format(&format)
            .id_salt(("wire", i));
        if ui.add(slider).changed() {
            shared.edit(|p| p.mods.connections[i].amount = amount as f32 / 100.0);
        }
    });
    if cross(ui, cx, r, i) {
        // Not `swap_remove`: copies of one source count in their order.
        shared.edit(|p| p.mods.connections.remove(i));
    }
}

/// A cross at the right end of `r`; whether it was clicked.
fn cross(ui: &Ui, cx: &Cx, r: Rect, id: impl std::hash::Hash + std::fmt::Debug) -> bool {
    let c = Pos2::new(r.right() - 8.0, r.center().y);
    let hit = Rect::from_center_size(c, vec2(20.0, 20.0));
    let resp = ui.interact(
        hit,
        ui.scope_id().with(egui::Id::unique(("cut", id))),
        Sense::click(),
    );
    let color = if resp.hovered() {
        cx.skin.ink
    } else {
        cx.skin.ink_3()
    };
    zerosize_ui::Icon::Close.paint_sized(ui.painter(), c, color, 7.0);
    resp.clicked()
}

/// The name of `to`, its host automation lane and its lock.
fn inspector_head(ui: &mut Ui, cx: &Cx, head: Rect, to: Dest) {
    let shared = &cx.params.shared;
    let mods = &cx.patch.mods;
    row(ui, head, 20.0, |ui| {
        let title = name_of(to, cx.spec(to));
        ui.add(zerosize_ui::Label::section(&title).ink());
        let lane = mods.auto_of(to);
        let mut auto = lane.map_or(0, |k| i32::from(k) + 1);
        let name = |k: i32| match k {
            0 => "OFF".to_owned(),
            k => format!("{k:02}"),
        };
        let stepper = Stepper::new(&mut auto, 0..=AUTOS as i32)
            .caption("AUTO")
            .format(&name)
            .style(Type::VALUE_SM);
        if ui.add(stepper).changed() {
            shared.edit(|p| {
                p.mods.autos.retain(|_, d| *d != to);
                if auto > 0 {
                    p.mods.autos.insert(auto as u8 - 1, to);
                }
            });
        }
        if can_lock(to) {
            let locked = is_locked(cx, to);
            let (text, color) = if locked {
                ("LOCKED", cx.skin.accent)
            } else {
                ("LOCK", cx.skin.ink_2())
            };
            let (r, resp) = ui.allocate_exact_size(vec2(56.0, 24.0), Sense::click());
            label(
                ui,
                r.left_center(),
                Align2::LEFT_CENTER,
                text,
                Type::CAPTION,
                color,
            );
            if resp
                .on_hover_text("RND leaves a locked control alone")
                .clicked()
            {
                toggle_lock(cx, to);
            }
        }
    });
}
