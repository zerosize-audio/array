//! MODULATION: every source in a list on the left, and the one chosen in full on the right.

use egui::{Align2, CornerRadius, Rect, Sense, Shape, Stroke, Ui, pos2, vec2};
use zerosize_ui::{Button, Capsule, Skin, Stepper, Type, metrics, translucent};

use super::State;
use super::control::{
    Chip, Cx, chip, choice, clipped, cross, knob, label, name_of, prose, row, rule, target, wire,
};
use crate::dsp::cursor::SimdLanes;
use crate::dsp::mod_dag::{AGITATE, CONTROL, Dest, MODS, Origin, PEAK, Trigger, agitate};

const LIST_W: f32 = 248.0;
const LINE: f32 = 38.0;
/// Rows of the list of what a source moves.
const ROW: f32 = 30.0;

/// The kinds of source with settings of their own, in the order they are computed.
const KINDS: [fn(u8) -> Origin; 3] = [Origin::Control, Origin::Agitate, Origin::Peak];

/// What `from` puts out now, 0..=1. Notes are not reported back to the editor.
pub fn level(cx: &Cx, from: Origin) -> Option<f32> {
    let f = &cx.now.features;
    Some(match from {
        Origin::Amp => f.amp,
        Origin::Flux => f.flux,
        Origin::F0 => f.pitch(),
        Origin::Conf => f.confidence,
        Origin::Bright => f.bright,
        Origin::Velocity | Origin::Pressure | Origin::Slide => return None,
        Origin::Control(i) => cx.now.controls[usize::from(i)][0],
        Origin::Agitate(i) => cx.now.agitate[usize::from(i)][0] * 0.5 + 0.5,
        Origin::Peak(i) => cx.now.peak[usize::from(i)][0],
    })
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

fn is_heard(from: Origin) -> bool {
    Origin::FEATURES.contains(&from)
}

pub fn show(ui: &mut Ui, cx: &Cx, st: &mut State, at: Rect) {
    list(ui, cx, st, at.with_max_x(at.left() + LIST_W));
    let x = at.left() + LIST_W + 24.0;
    ui.painter()
        .vline(x, at.y_range(), Stroke::new(1.0_f32, cx.skin.line()));
    let page = at.with_min_x(x + 32.0);
    if is_heard(st.source) {
        heard(ui, cx, st, page);
    } else {
        detail(ui, cx, st, page, st.source);
    }
}

fn list(ui: &mut Ui, cx: &Cx, st: &mut State, at: Rect) {
    let mut y = at.top();
    let mut line = |ui: &mut Ui, st: &mut State, from: Origin, text: &str| {
        let r = Rect::from_min_size(pos2(at.left(), y), vec2(at.width(), LINE - 6.0));
        // The kinds stand apart: four of each.
        let last = matches!(
            from,
            Origin::Amp | Origin::Control(3) | Origin::Agitate(3) | Origin::Peak(3)
        );
        y += LINE + if last { 14.0 } else { 0.0 };
        let heard = is_heard(from);
        let on = if heard {
            is_heard(st.source)
        } else {
            st.source == from
        };
        let look = Chip {
            text,
            level: level(cx, from).filter(|_| !heard),
        };
        // INPUT is a page and not one signal: there is nothing to drag.
        let clicked = if heard {
            let resp = ui.interact(r, ui.scope_id().with("heard"), Sense::click());
            super::control::face(ui, cx, r, &look, resp.hovered(), false);
            resp.clicked()
        } else {
            chip(ui, cx, st, r, from, &look)
        };
        if clicked {
            st.source = from;
        }
        if on {
            let mark = Rect::from_min_size(r.min - vec2(10.0, 0.0), vec2(2.0, r.height()));
            ui.painter().rect_filled(mark, 0.0, cx.skin.accent);
        }
        let moves = cx
            .patch
            .mods
            .connections
            .iter()
            .filter(|c| c.from == from || heard && is_heard(c.from))
            .count();
        if moves > 0 {
            label(
                ui,
                r.right_center() - vec2(12.0, 0.0),
                Align2::RIGHT_CENTER,
                &moves.to_string(),
                Type::VALUE_SM,
                cx.skin.ink_2(),
            );
        }
    };
    line(ui, st, Origin::Amp, "INPUT & MIDI");
    for kind in KINDS {
        for i in 0..MODS {
            let from = kind(i as u8);
            line(ui, st, from, &from.label());
        }
    }
    y += 6.0;
    prose(
        ui,
        pos2(at.left(), y),
        "The number is how many it moves.",
        cx.skin.ink_3(),
    );
}

fn title(ui: &Ui, cx: &Cx, at: Rect, name: &str, about: &str) {
    label(
        ui,
        at.left_top() + vec2(0.0, 16.0),
        Align2::LEFT_CENTER,
        name,
        Type::TITLE.sized(34.0),
        cx.skin.ink,
    );
    let below = at.left_top() + vec2(0.0, 50.0);
    prose(ui, below, about, cx.skin.ink_2());
}

/// One source in full: what it does, its settings, and what it moves.
fn detail(ui: &mut Ui, cx: &Cx, st: &mut State, at: Rect, from: Origin) {
    let shared = &cx.params.shared;
    let mods = &cx.patch.mods;
    let (name, about, poly) = match from {
        Origin::Control(i) => (
            format!("Macro {}", i + 1),
            "A knob for you or the host to turn. SMOOTH rounds it off, DELAY and LOOP repeat it.",
            mods.control_poly[usize::from(i)],
        ),
        Origin::Agitate(i) => (
            format!("Agitate {}", i + 1),
            "Wanders by itself. CYCLIC makes it repeat, JITTER makes its steps uneven.",
            mods.agitate[usize::from(i)].poly,
        ),
        Origin::Peak(i) => (
            format!("Peak {}", i + 1),
            "Rises and falls once each time it is triggered.",
            mods.peak[usize::from(i)].poly,
        ),
        _ => return,
    };
    title(ui, cx, at, &name, about);

    let screen = Rect::from_min_size(at.min + vec2(0.0, 84.0), vec2(at.width(), 170.0));
    history(ui, &cx.skin, screen, st.traces.of(from), from, poly);

    let to = |param: usize| {
        let param = param as u8;
        match from {
            Origin::Control(index) => Dest::Control { index, param },
            Origin::Agitate(index) => Dest::Agitate { index, param },
            Origin::Peak(index) => Dest::Peak { index, param },
            _ => unreachable!("only the kinds with settings get here"),
        }
    };
    let count = match from {
        Origin::Control(_) => CONTROL.len(),
        Origin::Agitate(_) => AGITATE.len(),
        _ => PEAK.len(),
    };
    let knobs = screen.bottom() + 28.0;
    for k in 0..count {
        let cell = Rect::from_min_size(
            pos2(at.left() + 124.0 * k as f32, knobs),
            vec2(104.0, 114.0),
        );
        knob(ui, cx, st, cell, to(k));
    }

    let switches = Rect::from_min_size(
        pos2(at.left(), knobs + 134.0),
        vec2(at.width(), metrics::BUTTON_H),
    );
    row(ui, switches, 12.0, |ui| {
        match from {
            Origin::Agitate(i) => running(ui, cx, st, i),
            Origin::Peak(i) => trigger(ui, cx, i),
            _ => {}
        }
        let mut each = poly;
        let resp = ui
            .add(Capsule::new(&mut each, "PER CURSOR"))
            .on_hover_text("Every cursor gets a value of its own instead of sharing one");
        if resp.changed() {
            shared.edit(|p| match from {
                Origin::Control(i) => p.mods.control_poly[usize::from(i)] = each,
                Origin::Agitate(i) => p.mods.agitate[usize::from(i)].poly = each,
                Origin::Peak(i) => p.mods.peak[usize::from(i)].poly = each,
                _ => {}
            });
        }
    });
    let y = switches.bottom() + 22.0;
    rule(ui, cx, at.x_range(), y);
    moves(ui, cx, st, at.with_min_y(y + 14.0), from);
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

fn trigger(ui: &mut Ui, cx: &Cx, index: u8) {
    let m = usize::from(index);
    let e = cx.patch.mods.peak[m];
    let shared = &cx.params.shared;
    if ui.add(Button::new("TRIGGER")).clicked() {
        shared.fire(m);
    }
    let mut looped = e.looped;
    if ui.add(Capsule::new(&mut looped, "LOOP")).changed() {
        shared.edit(|p| p.mods.peak[m].looped = looped);
    }
    let mut by = match e.trigger {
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
    ui.add_space(12.0);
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
    ui.add_space(12.0);
}

/// The last seconds of a source, a line for every lane that has a value of its own.
fn history(ui: &Ui, skin: &Skin, r: Rect, trace: &[SimdLanes], from: Origin, poly: bool) {
    let p = ui.painter();
    p.rect_filled(r, CornerRadius::same(metrics::RADIUS_LG), skin.well());
    let inner = r.shrink2(vec2(0.0, 12.0));
    // Walks run around zero; the others from zero up.
    let low = if matches!(from, Origin::Agitate(_)) {
        -1.0
    } else {
        0.0
    };
    for v in [low, (low + 1.0) / 2.0, 1.0] {
        let y = egui::remap(v, low..=1.0, inner.bottom()..=inner.top());
        p.hline(r.x_range(), y, Stroke::new(1.0_f32, skin.line()));
        let text = format!("{:.0} %", v * 100.0);
        let at = pos2(r.right() - 10.0, y - 8.0);
        if v < 1.0 {
            label(
                ui,
                at,
                Align2::RIGHT_CENTER,
                &text,
                super::control::TINY,
                skin.ink_3(),
            );
        }
    }
    let lanes = if poly { SimdLanes::ZERO.0.len() } else { 1 };
    // The first lane last, over the others.
    for i in (0..lanes).rev() {
        let line = trace.iter().rev().enumerate().map(|(age, lanes)| {
            let x = r.right() - r.width() * age as f32 / (Traces::KEPT - 1) as f32;
            let v = lanes[i].clamp(low, 1.0);
            pos2(x, egui::remap(v, low..=1.0, inner.bottom()..=inner.top()))
        });
        let color = if i == 0 {
            skin.accent
        } else {
            translucent(skin.ink, 12)
        };
        p.add(Shape::line(line.collect(), Stroke::new(1.5_f32, color)));
    }
}

/// Everything `from` moves, with how far, and the formulas that name it.
fn moves(ui: &mut Ui, cx: &Cx, st: &mut State, at: Rect, from: Origin) {
    let mods = &cx.patch.mods;
    let symbol = symbol(from);
    let head = at.with_max_y(at.top() + metrics::BUTTON_H);
    row(ui, head, 16.0, |ui| {
        ui.add(zerosize_ui::Label::section("MOVES").ink());
        let connect = ui
            .add(Button::new("CONNECT TO...").height(28.0))
            .on_hover_text("Then click a knob, an axis or a cursor on SOUND");
        if connect.clicked() {
            st.carry = Some(from);
            st.armed = true;
            st.picked = true;
            st.tab = super::SOUND;
        }
        prose_after(ui, cx, &format!("In formulas its name is {symbol}."));
    });
    let names_it = |text: &str| {
        text.split(|c: char| !c.is_ascii_alphanumeric())
            .any(|word| word.eq_ignore_ascii_case(&symbol))
    };
    let wired = (0..mods.connections.len()).filter(|i| mods.connections[*i].from == from);
    let formulas = mods.expressions.iter().filter(|e| names_it(&e.text));
    let lines = at.with_min_y(head.bottom() + 10.0);
    let mut scroll = ui.new_child(egui::UiBuilder::new().max_rect(lines));
    egui::ScrollArea::vertical()
        .id_salt(("moves", from))
        .auto_shrink(false)
        .show(&mut scroll, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            let mut any = false;
            let width = lines.width().min(620.0);
            for i in wired {
                any = true;
                let (r, _) = ui.allocate_exact_size(vec2(width, ROW), Sense::hover());
                let to = mods.connections[i].to;
                wire(ui, cx, r, i, &name_of(to, cx.spec(to)));
            }
            for e in formulas {
                any = true;
                let (r, _) = ui.allocate_exact_size(vec2(width, ROW), Sense::hover());
                let name = name_of(e.to, cx.spec(e.to));
                clipped(
                    ui,
                    r.left_center(),
                    150.0,
                    &name,
                    Type::VALUE_SM,
                    cx.skin.ink,
                );
                clipped(
                    ui,
                    r.left_center() + vec2(160.0, 0.0),
                    width - 200.0,
                    &e.text,
                    Type::VALUE_SM,
                    cx.skin.ink_2(),
                );
                if cross(ui, cx, r, e.to) {
                    let to = e.to;
                    cx.params.shared.edit(|p| p.mods.set_expression(to, None));
                }
            }
            if !any {
                let (r, _) = ui.allocate_exact_size(vec2(width, ROW), Sense::hover());
                prose(ui, r.left_center(), "Nothing yet.", cx.skin.ink_3());
            }
        });
}

fn prose_after(ui: &mut Ui, cx: &Cx, text: &str) {
    let (r, _) = ui.allocate_exact_size(vec2(260.0, 20.0), Sense::hover());
    prose(ui, r.left_center(), text, cx.skin.ink_3());
}

/// What the input and the played notes give, each with a handle.
fn heard(ui: &mut Ui, cx: &Cx, st: &mut State, at: Rect) {
    const STEP: f32 = 48.0;
    title(
        ui,
        cx,
        at,
        "Input & MIDI",
        "Measured from the sound and the notes that arrive. They need no settings: drag or connect them.",
    );
    let head = Rect::from_min_size(
        at.min + vec2(0.0, 84.0),
        vec2(at.width(), metrics::BUTTON_H),
    );
    row(ui, head, 0.0, |ui| {
        choice(ui, &cx.set, &cx.params.listen, "LISTENS TO");
    });
    let f = &cx.now.features;
    let percent = |v: f32| format!("{:.0} %", v * 100.0);
    let pitch = if f.confidence > 0.3 {
        format!("{:.0} Hz", f.hz)
    } else {
        "-".to_owned()
    };
    let lines = [
        (Origin::Amp, "How loud it is", percent(f.amp)),
        (Origin::Flux, "How much is new: attacks", percent(f.flux)),
        (Origin::F0, "The pitch", pitch),
        (
            Origin::Conf,
            "How clear the pitch is",
            percent(f.confidence),
        ),
        (Origin::Bright, "How bright it is", percent(f.bright)),
        (Origin::Velocity, "How hard a note is struck", String::new()),
        (Origin::Pressure, "Pressure on a held key", String::new()),
        (Origin::Slide, "Slide along a key (MPE)", String::new()),
    ];
    for (i, (from, about, value)) in lines.into_iter().enumerate() {
        let gap = if is_note(from) { 24.0 } else { 0.0 };
        let r = Rect::from_min_size(
            pos2(at.left(), head.bottom() + 20.0 + STEP * i as f32 + gap),
            vec2(at.width(), 28.0),
        );
        let text = from.label();
        let look = Chip {
            text: &text,
            level: None,
        };
        chip(ui, cx, st, r.with_max_x(r.left() + 92.0), from, &look);
        prose(
            ui,
            r.left_center() + vec2(112.0, 0.0),
            about,
            cx.skin.ink_2(),
        );
        if let Some(v) = level(cx, from) {
            let track = Rect::from_min_size(
                pos2(r.left() + 340.0, r.center().y - 1.0),
                vec2(r.width() - 440.0, 2.0),
            );
            ui.painter().rect_filled(track, 0.0, cx.skin.line());
            let lit = track.with_max_x(track.left() + track.width() * v.clamp(0.0, 1.0));
            ui.painter().rect_filled(lit, 0.0, cx.skin.ink);
        }
        label(
            ui,
            r.right_center(),
            Align2::RIGHT_CENTER,
            &value,
            Type::VALUE_SM,
            cx.skin.ink,
        );
    }
    let y = head.bottom() + 20.0 + STEP * 8.0 + 40.0;
    wired(ui, cx, at.with_min_y(y));
}

/// Everything that the input and the notes move.
fn wired(ui: &mut Ui, cx: &Cx, at: Rect) {
    let y = at.top();
    rule(ui, cx, at.x_range(), y);
    let list = at.with_min_y(y + 14.0);
    label(
        ui,
        list.left_top() + vec2(0.0, 10.0),
        Align2::LEFT_CENTER,
        "MOVES",
        Type::CAPTION,
        cx.skin.ink,
    );
    let mods = &cx.patch.mods;
    let wired: Vec<usize> = (0..mods.connections.len())
        .filter(|i| is_heard(mods.connections[*i].from))
        .collect();
    if wired.is_empty() {
        let at = list.left_top() + vec2(0.0, 42.0);
        prose(ui, at, "Nothing yet.", cx.skin.ink_3());
    }
    let lines = list.with_min_y(list.top() + 28.0);
    let mut scroll = ui.new_child(egui::UiBuilder::new().max_rect(lines));
    egui::ScrollArea::vertical()
        .id_salt("moves-heard")
        .auto_shrink(false)
        .show(&mut scroll, |ui| {
            ui.spacing_mut().item_spacing.y = 0.0;
            for i in wired {
                let width = lines.width().min(620.0);
                let (r, _) = ui.allocate_exact_size(vec2(width, ROW), Sense::hover());
                let c = mods.connections[i];
                let name = format!("{} > {}", c.from.label(), name_of(c.to, cx.spec(c.to)));
                wire(ui, cx, r, i, &name);
            }
        });
}

fn is_note(from: Origin) -> bool {
    matches!(from, Origin::Velocity | Origin::Pressure | Origin::Slide)
}
