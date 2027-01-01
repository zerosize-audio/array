//! MODULATION: every source with its curve, and below them the chosen one in full: its settings,
//! and what it moves.

use egui::{Align2, CornerRadius, Rect, Sense, Shape, Stroke, StrokeKind, Ui, pos2, vec2};
use zerosize_ui::{Button, Capsule, Stepper, Type, metrics};

use super::State;
use super::control::{
    Cx, TINY, arm, card, choice, clipped, cross, handle, label, name_of, param, prose, row, target,
    tint, wire,
};
use super::sources::bar;
use crate::dsp::cursor::SimdLanes;
use crate::dsp::mod_dag::{AGITATE, CONTROL, Dest, MODS, Origin, PEAK, Trigger, agitate};

const GAP: f32 = 16.0;
const CARD_H: f32 = 80.0;
/// Inputs have no curve.
const SMALL_H: f32 = 36.0;
/// A line of settings, and one of what a source moves.
const ROW: f32 = 30.0;

/// The kinds of source with settings of their own, in the order they are computed.
const KINDS: [fn(u8) -> Origin; 3] = [Origin::Control, Origin::Agitate, Origin::Peak];

/// What `from` puts out now, 0..=1.
pub fn level(cx: &Cx, from: Origin) -> f32 {
    let f = &cx.now.features;
    let [velocity, pressure, slide] = cx.now.note;
    match from {
        Origin::Amp => f.amp,
        Origin::Flux => f.flux,
        Origin::F0 => f.pitch(),
        Origin::Conf => f.confidence,
        Origin::Bright => f.bright,
        Origin::Velocity => velocity,
        Origin::Pressure => pressure,
        Origin::Slide => slide,
        Origin::Control(i) => cx.now.controls[usize::from(i)][0],
        Origin::Agitate(i) => cx.now.agitate[usize::from(i)][0] * 0.5 + 0.5,
        Origin::Peak(i) => cx.now.peak[usize::from(i)][0],
    }
}

/// Where the sources were, newest last.
#[derive(Default)]
pub struct Traces([[Vec<SimdLanes>; MODS]; 3]);

impl Traces {
    /// Frames kept: about five seconds.
    const KEPT: usize = 300;

    pub fn push(&mut self, cx: &Cx) {
        let now = [&cx.now.controls, &cx.now.agitate, &cx.now.peak];
        for (trace, lanes) in self
            .0
            .iter_mut()
            .flatten()
            .zip(now.into_iter().flat_map(|kind| kind.iter()))
        {
            let extra = (trace.len() + 1).saturating_sub(Self::KEPT);
            trace.drain(..extra);
            trace.push(*lanes);
        }
    }

    fn of(&self, from: Origin) -> &[SimdLanes] {
        match from {
            Origin::Control(i) => &self.0[0][usize::from(i)],
            Origin::Agitate(i) => &self.0[1][usize::from(i)],
            Origin::Peak(i) => &self.0[2][usize::from(i)],
            _ => &[],
        }
    }
}

/// Its name in an expression.
fn symbol(from: Origin) -> String {
    match from {
        Origin::Control(i) => format!("m{}", i + 1),
        Origin::Agitate(i) => format!("ag{}", i + 1),
        Origin::Peak(i) => format!("pk{}", i + 1),
        _ => from.label().to_lowercase(),
    }
}

/// What `from` is, in a sentence.
pub fn about(from: Origin) -> &'static str {
    match from {
        Origin::Amp => "How loud the input is.",
        Origin::Flux => "How much in the input is new: its attacks.",
        Origin::F0 => "The pitch of the input.",
        Origin::Conf => "How clear the pitch of the input is.",
        Origin::Bright => "How bright the input is.",
        Origin::Velocity => "How hard the last MIDI note was struck.",
        Origin::Pressure => "The pressure on a held MIDI key.",
        Origin::Slide => "The slide along a MIDI key (MPE).",
        Origin::Control(_) => {
            "A control for you or the host. SMOOTH rounds it off, DELAY and LOOP repeat it."
        }
        Origin::Agitate(_) => {
            "Wanders by itself. CYCLIC makes it repeat, JITTER makes its steps uneven."
        }
        Origin::Peak(_) => "Rises and falls once each time it is triggered.",
    }
}

pub fn show(ui: &mut Ui, cx: &Cx, st: &mut State, at: Rect) {
    let w = (at.width() - 3.0 * GAP) / 4.0;
    for (k, kind) in KINDS.into_iter().enumerate() {
        for i in 0..MODS {
            let min = at.min + vec2((w + GAP) * i as f32, (CARD_H + GAP) * k as f32);
            let r = Rect::from_min_size(min, vec2(w, CARD_H));
            source(ui, cx, st, r, kind(i as u8));
        }
    }
    let top = at.top() + 3.0 * (CARD_H + GAP);
    let n = Origin::FEATURES.len() as f32;
    let small = (at.width() - (n - 1.0) * GAP) / n;
    for (i, from) in Origin::FEATURES.into_iter().enumerate() {
        let min = pos2(at.left() + (small + GAP) * i as f32, top);
        source(
            ui,
            cx,
            st,
            Rect::from_min_size(min, vec2(small, SMALL_H)),
            from,
        );
    }
    let detail = at.with_min_y(top + SMALL_H + GAP);
    card(ui, cx, detail);
    let detail = detail.shrink2(vec2(16.0, 12.0));
    let half = (detail.width() - 64.0) / 2.0;
    settings(ui, cx, st, detail.with_max_x(detail.left() + half));
    moves(
        ui,
        cx,
        st,
        detail.with_min_x(detail.right() - half),
        st.source,
    );
}

/// One source: its handle, its name and what it gives. A click shows it below.
fn source(ui: &Ui, cx: &Cx, st: &mut State, r: Rect, from: Origin) {
    let skin = cx.skin;
    let id = ui.scope_id().with(("card", from));
    let resp = ui.interact(r, id, Sense::click());
    if resp.hovered() {
        st.info = about(from);
    }
    if resp.clicked() {
        st.source = from;
    }
    let is_shown = st.source == from;
    let edge = match (is_shown, resp.hovered()) {
        (true, _) => skin.accent,
        (_, true) => skin.ink,
        _ => skin.line_hi(),
    };
    let corner = CornerRadius::same(metrics::RADIUS_LG);
    let line = Stroke::new(1.0_f32, edge);
    ui.painter()
        .rect(r, corner, skin.well(), line, StrokeKind::Inside);
    let y = if r.height() > SMALL_H {
        r.top() + 16.0
    } else {
        r.center().y
    };
    handle(ui, cx, st, pos2(r.left() + 18.0, y), from);
    let ink = if is_shown { skin.ink } else { skin.ink_2() };
    let name = pos2(r.left() + 34.0, y);
    label(
        ui,
        name,
        Align2::LEFT_CENTER,
        &from.label(),
        Type::VALUE_SM,
        ink,
    );
    if r.height() > SMALL_H {
        let screen = Rect::from_min_max(
            pos2(r.left() + 12.0, r.top() + 32.0),
            r.max - vec2(12.0, 8.0),
        );
        curve(ui, cx, st, screen, from, true);
    } else {
        let v = level(cx, from);
        bar(ui, cx, pos2(r.left() + 92.0, y), r.right() - 14.0, v);
    }
}

/// The last seconds of a source, a line for every lane that has a value of its own.
pub fn curve(ui: &Ui, cx: &Cx, st: &State, r: Rect, from: Origin, has_scale: bool) {
    let p = ui.painter();
    let trace = st.traces.of(from);
    let mods = &cx.patch.mods;
    // Walks run around zero; the others from zero up.
    let (low, poly) = match from {
        Origin::Agitate(i) => (-1.0, mods.agitate[usize::from(i)].poly),
        Origin::Peak(i) => (0.0, mods.peak[usize::from(i)].poly),
        Origin::Control(i) => (0.0, mods.control_poly[usize::from(i)]),
        _ => return,
    };
    let y = |v: f32| egui::remap(v.clamp(low, 1.0), low..=1.0, r.bottom()..=r.top());
    p.hline(r.x_range(), y(0.0), Stroke::new(1.0_f32, cx.skin.line_hi()));
    if has_scale {
        for v in [low, 1.0] {
            p.hline(r.x_range(), y(v), Stroke::new(1.0_f32, cx.skin.line()));
        }
    }
    let lanes = if poly { SimdLanes::ZERO.0.len() } else { 1 };
    // The first lane last, over the others.
    for i in (0..lanes).rev() {
        let line = trace.iter().rev().enumerate().map(|(age, lanes)| {
            let x = r.right() - r.width() * age as f32 / (Traces::KEPT - 1) as f32;
            pos2(x, y(lanes[i]))
        });
        let color = if i == 0 {
            cx.skin.ink
        } else {
            tint(cx.skin.ink, 30)
        };
        p.add(Shape::line(line.collect(), Stroke::new(1.3_f32, color)));
    }
}

/// The settings of the chosen source.
fn settings(ui: &mut Ui, cx: &Cx, st: &mut State, at: Rect) {
    let from = st.source;
    let head = at.with_max_y(at.top() + metrics::BUTTON_H);
    row(ui, head, 0.0, |ui| {
        ui.add(zerosize_ui::Label::section(&from.label()).ink());
    });
    let (count, to): (usize, fn(u8, u8) -> Dest) = match from {
        Origin::Control(_) => (CONTROL.len(), |index, param| Dest::Control { index, param }),
        Origin::Agitate(_) => (AGITATE.len(), |index, param| Dest::Agitate { index, param }),
        Origin::Peak(_) => (PEAK.len(), |index, param| Dest::Peak { index, param }),
        _ => {
            let text = head.left_bottom() + vec2(0.0, 24.0);
            prose(ui, text, about(from), cx.skin.ink_2());
            if !matches!(from, Origin::Velocity | Origin::Pressure | Origin::Slide) {
                let line = head.translate(vec2(0.0, 56.0 + 28.0));
                row(ui, line, 0.0, |ui| {
                    choice(ui, &cx.set, &cx.params.listen, "LISTENS TO", Type::VALUE_SM);
                });
            }
            return;
        }
    };
    let (Origin::Control(index) | Origin::Agitate(index) | Origin::Peak(index)) = from else {
        return;
    };
    let top = head.bottom() + 8.0;
    for k in 0..count {
        let min = pos2(at.left(), top + ROW * k as f32);
        let r = Rect::from_min_size(min, vec2(at.width(), ROW));
        param(ui, cx, st, r, 116.0, to(index, k as u8));
    }
    let y = top + ROW * count as f32 + 14.0;
    let line = Rect::from_min_size(pos2(at.left(), y), vec2(at.width(), metrics::BUTTON_H));
    row(ui, line, 12.0, |ui| {
        each(ui, cx, from);
        match from {
            Origin::Agitate(i) => running(ui, cx, st, i),
            Origin::Peak(i) => looped(ui, cx, i),
            _ => {}
        }
    });
    if let Origin::Peak(i) = from {
        let line = line.translate(vec2(0.0, metrics::BUTTON_H + 10.0));
        row(ui, line, 24.0, |ui| trigger(ui, cx, i));
    }
}

/// Whether every cursor gets a value of its own.
fn each(ui: &mut Ui, cx: &Cx, from: Origin) {
    let mods = &cx.patch.mods;
    let mut poly = match from {
        Origin::Control(i) => mods.control_poly[usize::from(i)],
        Origin::Agitate(i) => mods.agitate[usize::from(i)].poly,
        Origin::Peak(i) => mods.peak[usize::from(i)].poly,
        _ => return,
    };
    let resp = ui
        .add(Capsule::new(&mut poly, "PER CURSOR"))
        .on_hover_text("Every cursor gets a value of its own instead of sharing one");
    if resp.changed() {
        cx.params.shared.edit(|p| match from {
            Origin::Control(i) => p.mods.control_poly[usize::from(i)] = poly,
            Origin::Agitate(i) => p.mods.agitate[usize::from(i)].poly = poly,
            Origin::Peak(i) => p.mods.peak[usize::from(i)].poly = poly,
            _ => {}
        });
    }
}

fn running(ui: &mut Ui, cx: &Cx, st: &mut State, index: u8) {
    let m = usize::from(index);
    let mut on = cx.patch.mods.agitate[m].running;
    let resp = ui.add(Capsule::new(&mut on, "RUNNING"));
    if resp.changed() {
        cx.params.shared.edit(|p| p.mods.agitate[m].running = on);
    }
    let to = Dest::Agitate {
        index,
        param: agitate::RUNNING as u8,
    };
    target(ui, cx, st, resp.rect, to);
}

fn looped(ui: &mut Ui, cx: &Cx, index: u8) {
    let m = usize::from(index);
    let mut looped = cx.patch.mods.peak[m].looped;
    if ui.add(Capsule::new(&mut looped, "LOOP")).changed() {
        cx.params.shared.edit(|p| p.mods.peak[m].looped = looped);
    }
}

/// What sets a PEAK off, and a button that does.
fn trigger(ui: &mut Ui, cx: &Cx, index: u8) {
    let m = usize::from(index);
    let shared = &cx.params.shared;
    let mut by = match cx.patch.mods.peak[m].trigger {
        Trigger::Manual => 0,
        Trigger::Midi => 1,
        Trigger::Flux => 2,
        Trigger::Agitate(i) => 3 + i32::from(i),
    };
    let name = |i: i32| match i {
        0 => "BUTTON ONLY".to_owned(),
        1 => "MIDI NOTES".to_owned(),
        2 => "ATTACKS".to_owned(),
        i => format!("AGITATE {}", i - 2),
    };
    if ui.add(Button::new("TRIGGER")).clicked() {
        shared.fire(m);
    }
    let stepper = Stepper::new(&mut by, 0..=2 + MODS as i32)
        .caption("TRIGGERED BY")
        .format(&name)
        .style(Type::VALUE_SM)
        .list(7)
        .id_salt(("trigger", m));
    if ui.add(stepper).changed() {
        let trigger = match by {
            0 => Trigger::Manual,
            1 => Trigger::Midi,
            2 => Trigger::Flux,
            i => Trigger::Agitate(i as u8 - 3),
        };
        shared.edit(|p| p.mods.peak[m].trigger = trigger);
    }
}

/// Everything `from` moves, with how far, and the formulas that name it.
fn moves(ui: &mut Ui, cx: &Cx, st: &mut State, at: Rect, from: Origin) {
    let mods = &cx.patch.mods;
    let symbol = symbol(from);
    let head = at.with_max_y(at.top() + metrics::BUTTON_H);
    row(ui, head, 0.0, |ui| {
        ui.add(zerosize_ui::Label::section("MOVES").ink());
    });
    let place = head.with_min_x(head.right() - 132.0);
    row(ui, place, 0.0, |ui| {
        let connect = Button::new("CONNECT TO").height(28.0).width(132.0);
        let resp = ui.add(connect);
        if resp.hovered() {
            st.info = "Then click a control, an axis or a cursor on SOUND.";
        }
        if resp.clicked() {
            arm(st, from);
        }
    });
    let names_it = |text: &str| {
        text.split(|c: char| !c.is_ascii_alphanumeric())
            .any(|word| word.eq_ignore_ascii_case(&symbol))
    };
    let wired = (0..mods.connections.len()).filter(|i| mods.connections[*i].from == from);
    let formulas = mods.expressions.iter().filter(|e| names_it(&e.text));
    let foot = at.with_min_y(at.bottom() - 20.0);
    label(
        ui,
        foot.left_center(),
        Align2::LEFT_CENTER,
        &format!("{symbol} in formulas"),
        TINY,
        cx.skin.ink_3(),
    );
    let lines = Rect::from_min_max(pos2(at.left(), head.bottom() + 8.0), foot.right_top());
    let mut scroll = ui.new_child(egui::UiBuilder::new().max_rect(lines));
    egui::ScrollArea::vertical()
        .id_salt(("moves", from))
        .auto_shrink(false)
        .show(&mut scroll, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let mut any = false;
            let size = vec2(lines.width(), ROW);
            for i in wired {
                any = true;
                let (r, _) = ui.allocate_exact_size(size, Sense::hover());
                let to = mods.connections[i].to;
                wire(ui, cx, r, i, &name_of(to, cx.spec(to)));
            }
            for e in formulas {
                any = true;
                let (r, _) = ui.allocate_exact_size(size, Sense::hover());
                let name = name_of(e.to, cx.spec(e.to));
                let style = Type::VALUE_SM;
                clipped(ui, r.left_center(), 150.0, &name, style, cx.skin.ink);
                let text = r.left_center() + vec2(160.0, 0.0);
                clipped(ui, text, size.x - 200.0, &e.text, style, cx.skin.ink_2());
                if cross(ui, cx, r, e.to) {
                    let to = e.to;
                    cx.params.shared.edit(|p| p.mods.set_expression(to, None));
                }
            }
            if !any {
                let (r, _) = ui.allocate_exact_size(size, Sense::hover());
                prose(ui, r.left_center(), "Nothing yet.", cx.skin.ink_3());
            }
        });
}
