//! The signal path: the three slots between IN and OUT, wired the way they are heard.

use egui::{Align2, CornerRadius, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, pos2, vec2};
use zerosize_ui::{Type, metrics};

use super::State;
use super::control::{Cx, TINY, choice, label, row, stepper, target, tint};
use crate::dsp::mod_dag::{Dest, Target};
use crate::dsp::scene::SLOTS;
use crate::dsp::spec::Topology;
use crate::params::{SLOT_NAMES, UNIT, gesture};

const BOX: egui::Vec2 = vec2(160.0, 28.0);
/// Between two boxes side by side.
const GAP: f32 = 32.0;
/// How far a branch lies from the middle.
const FORK: f32 = 17.0;
/// Room for IN and OUT.
const END: f32 = 36.0;

/// What the route does, in a sentence.
fn meaning(t: Topology) -> &'static str {
    match t {
        Topology::Serial => "Each slot hears the one before it.",
        Topology::ParallelMerge => "A and B side by side, both into C.",
        Topology::SplitDual => "A into both B and C, heard together.",
        Topology::CrossExcite => "A and B multiplied, then into C.",
        Topology::FeedbackLoop => "In a row, and C back into A.",
    }
}

/// Column and branch (-1 up, 1 down) of every slot.
fn places(t: Topology) -> [(f32, f32); SLOTS] {
    match t {
        Topology::Serial | Topology::FeedbackLoop => [(0.0, 0.0), (1.0, 0.0), (2.0, 0.0)],
        Topology::ParallelMerge | Topology::CrossExcite => [(0.5, -1.0), (0.5, 1.0), (2.0, 0.0)],
        Topology::SplitDual => [(0.0, 0.0), (1.5, -1.0), (1.5, 1.0)],
    }
}

/// Which slot feeds which; `None` is IN or OUT.
fn wires(t: Topology) -> &'static [(Option<usize>, Option<usize>)] {
    const A: Option<usize> = Some(0);
    const B: Option<usize> = Some(1);
    const C: Option<usize> = Some(2);
    match t {
        Topology::Serial | Topology::FeedbackLoop => &[(None, A), (A, B), (B, C), (C, None)],
        Topology::ParallelMerge | Topology::CrossExcite => {
            &[(None, A), (None, B), (A, C), (B, C), (C, None)]
        }
        Topology::SplitDual => &[(None, A), (A, B), (A, C), (B, None), (C, None)],
    }
}

pub fn show(ui: &mut Ui, cx: &Cx, st: &mut State, at: Rect, side: Rect) {
    let p = cx.params;
    let t = p.topology.value();
    let y = at.center().y;
    let left = at.left() + END + GAP * 0.5;
    let boxes = places(t).map(|(column, branch)| {
        let min = pos2(
            left + (BOX.x + GAP) * column,
            y + FORK * branch - BOX.y / 2.0,
        );
        Rect::from_min_size(min, BOX)
    });
    let ends = [
        pos2(at.left() + 20.0, y),
        pos2(left + (BOX.x + GAP) * 3.0 - GAP * 0.5, y),
    ];
    let line = Stroke::new(1.0_f32, cx.skin.line_hi());
    for (from, to) in wires(t) {
        let a = from.map_or(ends[0], |s| boxes[s].right_center());
        let b = to.map_or(ends[1], |s| boxes[s].left_center());
        // Square corners, at the end nearer to the single box.
        let turn = if from.is_none() || a.y == y {
            a.x + GAP * 0.4
        } else {
            b.x - GAP * 0.4
        };
        let path = vec![a, pos2(turn, a.y), pos2(turn, b.y), b];
        ui.painter().add(Shape::line(path, line));
    }
    match t {
        Topology::FeedbackLoop => {
            let [a, c] = [boxes[0].left_center(), boxes[2].right_center()];
            let low = y + BOX.y / 2.0 + 10.0;
            let [from, to] = [c.x + GAP * 0.3, a.x - GAP * 0.3];
            let path = vec![pos2(from, y), pos2(from, low), pos2(to, low), pos2(to, y)];
            ui.painter().add(Shape::line(path, line));
        }
        Topology::CrossExcite => {
            let c = pos2(boxes[2].left() - GAP * 0.4, y);
            ui.painter().circle(c, 8.0, cx.skin.well(), line);
            label(ui, c, Align2::CENTER_CENTER, "x", TINY, cx.skin.ink_2());
        }
        _ => {}
    }
    for (at, text, align) in [
        (pos2(at.left(), y), "IN", Align2::LEFT_CENTER),
        (ends[1] + vec2(6.0, 0.0), "OUT", Align2::LEFT_CENTER),
    ] {
        label(ui, at, align, text, Type::SUBLABEL, cx.skin.ink_2());
    }
    for (s, r) in boxes.into_iter().enumerate() {
        slot(ui, cx, st, r, s);
    }

    row(ui, side, 28.0, |ui| {
        choice(ui, &cx.set, &p.topology, "ROUTE", Type::VALUE_SM);
        if t == Topology::FeedbackLoop {
            stepper(ui, &cx.set, &p.feedback, &UNIT, "FEEDBACK");
        }
    });
    if ui.rect_contains_pointer(side) {
        st.info = meaning(t);
    }
}

/// A slot: a click shows it, its lamp switches it.
fn slot(ui: &mut Ui, cx: &Cx, st: &mut State, r: Rect, s: usize) {
    let skin = cx.skin;
    let resp = ui.interact(r, ui.scope_id().with(("slot", s)), Sense::click());
    if resp.clicked() && st.slot != s {
        st.slot = s;
        st.focus = super::first(cx.patch, s);
    }
    if resp.hovered() {
        st.info = "Click to work on this slot. Its lamp switches it on and off.";
    }
    let on = cx.params.slots[s].on.value();
    let shown = st.slot == s;
    let border = match (shown, resp.hovered()) {
        (true, _) => skin.accent,
        (_, true) => skin.ink,
        _ => skin.line_hi(),
    };
    // Over the wires that end behind it.
    ui.painter().rect(
        r,
        CornerRadius::same(metrics::RADIUS_LG),
        skin.well(),
        Stroke::new(1.0_f32, border),
        StrokeKind::Inside,
    );
    if shown {
        let corner = CornerRadius::same(metrics::RADIUS_LG);
        ui.painter().rect_filled(r, corner, tint(skin.accent, 30));
    }
    let led = Pos2::new(r.left() + 16.0, r.center().y);
    let lamp = Rect::from_center_size(led, vec2(28.0, r.height()));
    let switch = ui.interact(lamp, ui.scope_id().with(("lamp", s)), Sense::click());
    if switch.clicked() {
        gesture(&cx.set, &cx.params.slots[s].on, !on);
    }
    let to = Dest::slot(s, Target::On);
    target(ui, cx, st, lamp, to);
    if on {
        ui.painter().circle_filled(led, 4.0, skin.accent);
    } else {
        let line = Stroke::new(1.0_f32, skin.ink_3());
        ui.painter().circle_stroke(led, 3.5, line);
    }
    let color = match (shown, on) {
        (true, _) => skin.ink,
        (_, true) => skin.ink_2(),
        _ => skin.ink_3(),
    };
    let text = format!("{}  {}", SLOT_NAMES[s], cx.engine(s).name());
    label(
        ui,
        pos2(r.left() + 32.0, r.center().y),
        Align2::LEFT_CENTER,
        &text,
        Type::VALUE_SM,
        color,
    );
}
