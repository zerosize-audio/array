//! The pad: every cursor of a slot on a plane, over a picture of what its engine does.
//!
//! X runs to the right and Y up. Z is the size of a cursor's halo and turns with the wheel. The
//! name on the upright axis chooses which of the two stands there: with them swapped, the plane
//! shows Z and the wheel turns Y; the stored values keep their meaning.

use egui::{
    Align2, CornerRadius, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, Vec2, pos2, vec2,
};
use zerosize_ui::{Button, Capsule, Icon, PopupList, Stepper, Type, metrics};

use super::State;
use super::analyzer;
use super::control::{
    Cx, Pressed, TINY, Typed, clipped, fader, frame_if_hot, label, reach, row, slide, target, tint,
    wants_typing,
};
use super::scales::{ROOTS, SCALES, Spread, Tones, distribute};
use crate::dsp::cursor::{Point, SlotBank};
use crate::dsp::engines::{Frame, chisel};
use crate::dsp::mod_dag::{Dest, Target};
use crate::dsp::spec::{Engine, Map, Source, Spec, knob};

/// Radius of a cursor, and how near counts as on it.
const DOT: f32 = 6.0;
const GRAB: f32 = 13.0;
/// The values along the lower edge of the plane.
const FOOT_H: f32 = 28.0;
/// The values of the cursors under the plane.
const STRIP_H: f32 = 42.0;
/// Seconds in which a cursor on the rubber band covers most of the way.
const ELASTIC: f32 = 0.7;
/// One notch of the wheel, on Z.
const NOTCH: f32 = 0.02;

enum Drag {
    /// The selected cursors and where they were, how far the pointer has gone, and how far
    /// they have followed.
    Move {
        from: Vec<(usize, Point)>,
        to: Vec2,
        by: Vec2,
    },
    Marquee {
        from: Pos2,
    },
}

#[derive(Default)]
pub struct Pad {
    /// One bit per cursor of the slot in view.
    selected: u32,
    slot: usize,
    drag: Option<Drag>,
    /// Where the cursors were when a slider under the plane was taken hold of.
    held: Option<SlotBank>,
    pressed: Pressed<SlotBank>,
    /// When a click last added a cursor, so that its double-click does not remove it again.
    added: f64,
    /// Where LORIS partials were, newest last.
    trails: Vec<Vec<[f32; 3]>>,
}

impl Pad {
    /// The one selected cursor, if it is one.
    fn single(&self) -> Option<u8> {
        (self.selected.is_power_of_two()).then(|| self.selected.trailing_zeros() as u8)
    }

    pub fn forget(&mut self) {
        self.selected = 0;
        self.drag = None;
    }
}

/// A point on the plane for a value pair, and back.
#[derive(Clone, Copy)]
struct Plane(Rect);

impl Plane {
    fn at(self, x: f32, y: f32) -> Pos2 {
        pos2(
            egui::lerp(self.0.x_range(), x),
            egui::lerp(self.0.bottom()..=self.0.top(), y),
        )
    }

    fn read(self, p: Pos2) -> [f32; 2] {
        [
            ((p.x - self.0.left()) / self.0.width()).clamp(0.0, 1.0),
            ((self.0.bottom() - p.y) / self.0.height()).clamp(0.0, 1.0),
        ]
    }
}

/// `p` with Y and Z the way the pad shows them, and back: it is its own inverse.
fn turned(p: Point, swap: bool) -> Point {
    if swap {
        Point {
            y: p.z,
            z: p.y,
            ..p
        }
    } else {
        p
    }
}

pub fn show(ui: &mut Ui, cx: &Cx, st: &mut State, at: Rect) {
    let s = st.slot;
    if st.pad.slot != s {
        st.pad = Pad {
            slot: s,
            ..Pad::default()
        };
    }
    let engine = cx.engine(s);
    let tones = Tones::new(&cx.patch.scale, cx.patch.root, cx.now.chord);
    let top = at.with_max_y(at.top() + metrics::BUTTON_H);
    tools(ui, cx, st, top, engine, &tones);
    let strip = at.with_min_y(at.bottom() - STRIP_H);
    let canvas = Rect::from_min_max(
        pos2(at.left(), top.bottom() + 8.0),
        pos2(at.right(), strip.top() - 14.0),
    );
    plane(ui, cx, st, canvas, engine, &tones);
    values(ui, cx, st, strip, engine, &tones);
}

/// What the axes of slot `s` are in the form it runs in.
fn axes(cx: &Cx, s: usize) -> &'static [Spec; 3] {
    cx.engine(s).axes_in(cx.latency_plan().spectral[s])
}

/// What the cursors snap to, and ways to place them all at once.
fn tools(ui: &mut Ui, cx: &Cx, st: &mut State, at: Rect, engine: Engine, tones: &Tones) {
    const WAYS: [(&str, Spread); 3] = [
        ("EVENLY", Spread::Even),
        ("HARMONICS", Spread::Harmonic),
        ("CHORD", Spread::Chord),
    ];
    let shared = &cx.params.shared;
    let is_pitch = engine.x_is_pitch();
    if is_pitch {
        row(ui, at, 28.0, |ui| {
            let now = SCALES.iter().position(|q| q.name == cx.patch.scale);
            let mut scale = now.unwrap_or(0) as i32;
            let name = |i: i32| SCALES[i as usize].name.to_owned();
            let quant = Stepper::new(&mut scale, 0..=SCALES.len() as i32 - 1)
                .caption("SNAP TO")
                .format(&name)
                .style(Type::VALUE_SM)
                .list(SCALES.len());
            if ui.add(quant).changed() {
                shared.edit(|p| name(scale).clone_into(&mut p.scale));
            }
            // Nothing and all twelve notes have no root, and a played chord brings its own.
            if matches!(SCALES[scale as usize].name, "OFF" | "CHROM" | "MIDI") {
                return;
            }
            let mut root = i32::from(cx.patch.root);
            let note = |i: i32| ROOTS[i as usize].to_owned();
            let stepper = Stepper::new(&mut root, 0..=11)
                .caption("ROOT")
                .format(&note)
                .style(Type::VALUE_SM)
                .wrap(true)
                .list(12);
            if ui.add(stepper).changed() {
                shared.edit(|p| p.root = root as u8);
            }
        });
    }
    let place = Rect::from_center_size(at.center(), vec2(at.width(), 28.0));
    let place = place.with_min_x(at.right() - 100.0);
    let id = egui::Id::unique("array-arrange");
    let is_open = PopupList::is_open(ui.ctx(), id);
    let button = Button::new("ARRANGE").height(28.0).width(100.0);
    let resp = ui.put(place, button.active(is_open));
    if resp.hovered() {
        st.info = "Places all the cursors along X, from the lowest one up.";
    }
    if resp.clicked() {
        PopupList::set_open(ui.ctx(), id, !is_open);
    }
    if PopupList::is_open(ui.ctx(), id) {
        let names = WAYS.map(|(name, _)| name);
        // Where X is no pitch there are no chords.
        let names = if is_pitch { &names[..] } else { &names[..2] };
        let list = PopupList::new(id, names).show(ui, resp.rect);
        if let Some(i) = list.picked {
            let s = st.slot;
            let axes = axes(cx, s);
            shared.edit(|p| distribute(&mut p.banks[s], engine, axes, WAYS[i].1, tones));
        }
        if list.close {
            PopupList::set_open(ui.ctx(), id, false);
        }
    }
}

fn plane(ui: &mut Ui, cx: &Cx, st: &mut State, canvas: Rect, engine: Engine, tones: &Tones) {
    let s = st.slot;
    let skin = cx.skin;
    let bank = cx.patch.banks[s];
    let n = bank.active_count.min(engine.max_cursors());
    let swap = cx.patch.swap[s];
    let field = canvas;
    // A margin, so a cursor at an edge can still be grabbed, and room for the values of X.
    let plane = Plane(field.shrink(14.0).with_max_y(field.bottom() - FOOT_H));

    let resp = ui.interact(canvas, ui.scope_id().with("pad"), Sense::click_and_drag());
    ui.painter().rect(
        canvas,
        CornerRadius::same(metrics::RADIUS_LG),
        skin.well(),
        Stroke::new(
            1.0_f32,
            if resp.hovered() {
                skin.ink_3()
            } else {
                skin.line_hi()
            },
        ),
        StrokeKind::Inside,
    );
    let clip = ui.painter().with_clip_rect(field.shrink(1.0));
    let axes = axes(cx, s);
    // In MORPH the plane of LORIS has no pitches for it.
    if matches!(axes[0].map, Map::Exp { unit: "Hz", .. })
        && matches!(engine, Engine::Chisel | Engine::Loris)
    {
        // What there is to carve from or to follow.
        let heard = st.analyzer.input(cx.params.rings());
        spectrum(&clip, cx, plane, axes[0].map, heard);
    }
    backdrop(&clip, cx, &mut st.pad.trails, plane, engine, s);
    lines(&clip, cx, plane, field, engine, axes, swap);

    let base: Vec<Pos2> = (0..n)
        .map(|i| {
            let p = turned(bank.point(i), swap);
            plane.at(p.x, p.y)
        })
        .collect();
    let hits = Hits {
        plane,
        field,
        base: &base,
        engine,
        axes,
        tones,
    };
    drag(ui, cx, st, &resp, &hits);
    let mut near = None;
    if let Some(over) = resp.hover_pos().filter(|p| field.contains(*p)) {
        near = hits.hit(over);
        st.info = if near.is_some() {
            "Drag to move: Shift is fine, Alt keeps one axis, Ctrl or Cmd pulls on a rubber band. The wheel turns the halo. Double-click removes."
        } else {
            "Click to add a cursor. Drag to select several."
        };
        click(ui, cx, st, &resp, &hits, over);
        turn(ui, cx, st, &hits, over);
    }

    // Under all the cursors, so that no cursor hides behind the glow of another.
    for i in 0..n {
        aura(&clip, cx, plane, s, i, n);
    }
    for (i, at) in base.iter().enumerate() {
        let on = st.pad.selected >> i & 1 == 1;
        let one = on && st.pad.single().is_some();
        cursor(&clip, cx, plane, s, i, on, one || near == Some(i));
        let near = Rect::from_center_size(*at, Vec2::splat(2.0 * GRAB));
        let over = || {
            ui.input(|i| i.pointer.latest_pos())
                .is_some_and(|p| near.contains(p))
        };
        if n > 1 && st.carry.is_some() && over() {
            let to = Dest::Slot {
                slot: s as u8,
                target: Target::X,
                lane: Some(i as u8),
            };
            target(ui, cx, st, near, to);
        }
    }
    pull(&clip, cx, st, &resp, &base);
    upright(ui, cx, st, field, axes, swap);
}

/// The rubber band or the box that is being drawn.
fn pull(clip: &egui::Painter, cx: &Cx, st: &State, resp: &egui::Response, base: &[Pos2]) {
    let skin = cx.skin;
    if let Some(Drag::Move { from, to, by }) = &st.pad.drag
        && (*to - *by).length() > 2.0
        && let Some(end) = resp.interact_pointer_pos()
        && let Some((i, _)) = from.first()
    {
        clip.line_segment([base[*i], end], Stroke::new(1.0_f32, skin.accent));
    }
    if let Some(Drag::Marquee { from }) = st.pad.drag
        && let Some(to) = resp.interact_pointer_pos()
    {
        clip.rect(
            Rect::from_two_pos(from, to),
            0.0,
            tint(skin.accent, 24),
            Stroke::new(1.0_f32, skin.accent),
            StrokeKind::Inside,
        );
    }
}

/// Cursor `i` of slot `s` as it was put, and as it is heard, the way the pad shows them.
fn points(cx: &Cx, s: usize, i: usize) -> (Point, Point) {
    let f = &cx.now.slots[s].frame;
    let swap = cx.patch.swap[s];
    let own = turned(cx.patch.banks[s].point(i), swap);
    let live = if i < f.lanes {
        let heard = Point {
            x: f.x[i],
            y: f.y[i],
            z: f.z[i],
            flag: f.flag[i],
        };
        turned(heard, swap)
    } else {
        own
    };
    (own, live)
}

/// A halo for the Z of cursor `i` and a glow for its sound, one of `n`.
fn aura(p: &egui::Painter, cx: &Cx, plane: Plane, s: usize, i: usize, n: usize) {
    /// Discs on top of each other, for a glow that fades outward.
    const STEPS: usize = 8;
    let (_, live) = points(cx, s, i);
    let there = plane.at(live.x, live.y);
    let energy = cx.now.slots[s].energy.0.get(i).copied().unwrap_or(0.0);
    let glow = (energy.sqrt() * 1.6).min(1.0);
    if glow > 0.02 {
        // A crowd adds up to about as much light as a few.
        let share = 26.0 * glow / (n as f32).sqrt();
        let color = tint(cx.skin.accent, share.max(3.0) as u8);
        for k in 1..=STEPS {
            let r = (12.0 + 22.0 * glow) * k as f32 / STEPS as f32;
            p.circle_filled(there, r, color);
        }
    }
    let halo = DOT + 4.0 + 24.0 * live.z;
    p.circle_filled(there, halo, tint(cx.skin.accent, 22));
}

/// Cursor `i` of slot `s`: a dot where it was put, joined to a small one where modulation has it.
fn cursor(p: &egui::Painter, cx: &Cx, plane: Plane, s: usize, i: usize, on: bool, named: bool) {
    let skin = cx.skin;
    let (own, live) = points(cx, s, i);
    let (at, there) = (plane.at(own.x, own.y), plane.at(live.x, live.y));
    let color = if on { skin.accent } else { skin.ink };
    if there.distance(at) > 2.0 {
        p.line_segment([at, there], Stroke::new(1.0_f32, skin.ink_3()));
        p.circle_filled(there, 3.0, skin.accent);
    }
    // A seam, so that two that overlap stay two.
    p.circle(at, DOT, color, Stroke::new(1.5_f32, skin.well()));
    if on {
        p.circle_stroke(at, DOT + 3.5, Stroke::new(1.2_f32, color));
    }
    if named {
        let text = (i + 1).to_string();
        let style = Type {
            tracking: 0.0,
            ..TINY
        };
        let place = at + vec2(12.0, -12.0);
        zerosize_ui::paint_tracked(p, place, Align2::LEFT_CENTER, &text, style, color);
    }
    if live.flag && cx.engine(s).freezes() {
        // Frozen: a box around the dot.
        let r = Rect::from_center_size(at, Vec2::splat(DOT * 2.0 + 10.0));
        let line = Stroke::new(1.0_f32, skin.accent);
        p.rect_stroke(r, 0.0, line, StrokeKind::Inside);
    }
}

/// What the pointer can meet on the pad.
struct Hits<'a> {
    plane: Plane,
    field: Rect,
    /// The cursors.
    base: &'a [Pos2],
    engine: Engine,
    axes: &'static [Spec; 3],
    tones: &'a Tones,
}

impl Hits<'_> {
    /// The cursor at `p`, the nearest where they overlap.
    fn hit(&self, p: Pos2) -> Option<usize> {
        let distance = |i: &usize| self.base[*i].distance(p);
        (0..self.base.len())
            .filter(|i| distance(i) < GRAB)
            .min_by(|a, b| distance(a).total_cmp(&distance(b)))
    }

    fn snap(&self, p: Point) -> Point {
        Point {
            x: self.tones.snap_x(self.engine, self.axes, p.x),
            ..p
        }
    }
}

/// Move the selected cursors, or select with a box.
fn drag(ui: &Ui, cx: &Cx, st: &mut State, resp: &egui::Response, h: &Hits) {
    let s = st.slot;
    let bank = cx.patch.banks[s];
    let swap = cx.patch.swap[s];
    let (shift, alt) = ui.input(|i| (i.modifiers.shift, i.modifiers.alt));
    if resp.drag_started()
        && let Some(from) = ui
            .input(|i| i.pointer.press_origin())
            .filter(|p| h.field.contains(*p))
    {
        st.pad.drag = Some(if let Some(i) = h.hit(from) {
            if st.pad.selected >> i & 1 == 0 {
                st.pad.selected = 1 << i;
            }
            let from = (0..h.base.len())
                .filter(|i| st.pad.selected >> i & 1 == 1)
                .map(|i| (i, turned(bank.point(i), swap)))
                .collect();
            Drag::Move {
                from,
                to: Vec2::ZERO,
                by: Vec2::ZERO,
            }
        } else {
            Drag::Marquee { from }
        });
    }
    if resp.dragged() {
        match &mut st.pad.drag {
            Some(Drag::Move { from, to, by }) => {
                *to += resp.drag_delta() * if shift { 0.1 } else { 1.0 };
                let (elastic, dt) = ui.input(|i| (i.modifiers.command, i.stable_dt.min(0.1)));
                *by = if elastic {
                    // On a rubber band: they come after the pointer, slower the nearer they are.
                    *by + (*to - *by) * (1.0 - (-dt / ELASTIC).exp())
                } else {
                    *to
                };
                let mut by = *by;
                if alt {
                    // Along the axis it has moved further on.
                    if by.x.abs() > by.y.abs() {
                        by.y = 0.0;
                    } else {
                        by.x = 0.0;
                    }
                }
                let size = h.plane.0.size();
                cx.params.shared.edit(|p| {
                    for (i, start) in from {
                        let moved = Point {
                            x: (start.x + by.x / size.x).clamp(0.0, 1.0),
                            y: (start.y - by.y / size.y).clamp(0.0, 1.0),
                            ..*start
                        };
                        p.banks[s].place(*i, h.snap(turned(moved, swap)));
                    }
                });
            }
            Some(Drag::Marquee { from }) => {
                if let Some(to) = resp.interact_pointer_pos() {
                    let area = Rect::from_two_pos(*from, to);
                    st.pad.selected = (0..h.base.len())
                        .filter(|i| area.contains(h.base[*i]))
                        .fold(0, |bits, i| bits | 1 << i);
                }
            }
            None => {}
        }
    }
    if resp.drag_stopped() {
        st.pad.drag = None;
    }
}

/// Add, remove and select cursors, and freeze them.
fn click(ui: &Ui, cx: &Cx, st: &mut State, resp: &egui::Response, h: &Hits, over: Pos2) {
    let s = st.slot;
    let shared = &cx.params.shared;
    let bank = cx.patch.banks[s];
    let swap = cx.patch.swap[s];
    let max = h.engine.max_cursors();
    let (shift, time) = ui.input(|i| (i.modifiers.shift, i.time));
    let hit = h.hit(over);
    if resp.double_clicked() {
        if let Some(i) = hit.filter(|_| time - st.pad.added > 0.6 && bank.active_count > 1) {
            shared.edit(|p| {
                p.banks[s].remove(i);
                p.mods.drop_lane(s, i);
            });
            st.pad.forget();
        }
    } else if resp.clicked() {
        match hit {
            Some(i) if shift => st.pad.selected ^= 1 << i,
            Some(i) => st.pad.selected = 1 << i,
            None => {
                let [x, y] = h.plane.read(over);
                let z = turned(bank.point(0), swap).z;
                let new = h.snap(turned(
                    Point {
                        x,
                        y,
                        z,
                        flag: false,
                    },
                    swap,
                ));
                if shared.edit(|p| p.banks[s].add(new, max)) {
                    st.pad.selected = 1 << (bank.active_count.min(max - 1));
                    st.pad.added = time;
                } else {
                    st.say(ui, format!("AT MOST {max} CURSORS"));
                }
            }
        }
        if let Some(lane) = st.pad.single() {
            st.focus = Dest::Slot {
                slot: s as u8,
                target: Target::X,
                lane: (h.base.len() > 1).then_some(lane),
            };
        }
    }
    if resp.secondary_clicked()
        && h.engine.freezes()
        && let Some(i) = hit
    {
        shared.edit(|p| p.banks[s].flag[i] ^= true);
    }
}

/// The wheel over a cursor turns its third axis, and that of a selection it belongs to.
fn turn(ui: &Ui, cx: &Cx, st: &State, h: &Hits, over: Pos2) {
    let Some(i) = h.hit(over) else { return };
    let step = notches(ui) * NOTCH * ui.input(|i| if i.modifiers.shift { 0.1 } else { 1.0 });
    if step == 0.0 {
        return;
    }
    let s = st.slot;
    let swap = cx.patch.swap[s];
    let selected = st.pad.selected;
    let group = selected >> i & 1 == 1;
    cx.params.shared.edit(|p| {
        let bank: &mut SlotBank = &mut p.banks[s];
        for j in 0..h.base.len() {
            if j == i || group && selected >> j & 1 == 1 {
                let mut q = turned(bank.point(j), swap);
                q.z += step;
                bank.place(j, turned(q, swap));
            }
        }
    });
}

/// How far the wheel turned in this frame. From the events: egui's own figure is smoothed over
/// several frames.
fn notches(ui: &Ui) -> f32 {
    ui.input(|i| {
        i.events
            .iter()
            .map(|e| match e {
                // Shift turns a wheel sideways on some systems.
                egui::Event::MouseWheel { unit, delta, .. } => {
                    (delta.x + delta.y)
                        * match unit {
                            // Touchpads.
                            egui::MouseWheelUnit::Point => 1.0 / 40.0,
                            egui::MouseWheelUnit::Line => 1.0,
                            egui::MouseWheelUnit::Page => 10.0,
                        }
                }
                _ => 0.0,
            })
            .sum()
    })
}

/// The name of the axis that runs up: a click chooses between the two that may.
fn upright(ui: &mut Ui, cx: &Cx, st: &mut State, field: Rect, axes: &[Spec; 3], swap: bool) {
    let names = [axes[1].name, axes[2].name];
    let style = Type::VALUE_SM.sized(12.0);
    let name = names[usize::from(swap)];
    let w = zerosize_ui::tracked_width(ui.painter(), style, name);
    let r = Rect::from_min_size(field.min + vec2(8.0, 8.0), vec2(w + 32.0, 24.0));
    let resp = ui.interact(r, ui.scope_id().with("upright"), Sense::click());
    let ink = if resp.hovered() {
        cx.skin.ink
    } else {
        cx.skin.ink_2()
    };
    let p = ui.painter();
    p.rect_filled(r, CornerRadius::same(metrics::RADIUS_MD), cx.skin.well());
    let left = r.left_center() + vec2(8.0, 0.0);
    label(ui, left, Align2::LEFT_CENTER, name, style, ink);
    Icon::Down.paint_sized(ui.painter(), r.right_center() - vec2(10.0, 0.0), ink, 7.0);
    if resp.hovered() {
        st.info =
            "Which of the two runs up the plane. The other is the halo, and turns with the wheel.";
    }
    let id = egui::Id::unique("array-upright");
    if resp.clicked() {
        PopupList::set_open(ui.ctx(), id, !PopupList::is_open(ui.ctx(), id));
    }
    if PopupList::is_open(ui.ctx(), id) {
        let list = PopupList::new(id, &names)
            .current(Some(usize::from(swap)))
            .show(ui, r);
        if let Some(i) = list.picked {
            let s = st.slot;
            cx.params.shared.edit(|p| p.swap[s] = i == 1);
        }
        if list.close {
            PopupList::set_open(ui.ctx(), id, false);
        }
    }
    let at = field.right_bottom() + vec2(-10.0, -13.0);
    let name = axes[0].name;
    let w = zerosize_ui::tracked_width(ui.painter(), style, name);
    let under = Rect::from_min_max(at - vec2(w + 6.0, 9.0), at + vec2(6.0, 9.0));
    ui.painter().rect_filled(under, 0.0, cx.skin.well());
    label(ui, at, Align2::RIGHT_CENTER, name, style, cx.skin.ink_2());
}

/// What the sliders under the plane belong to, and out of how many.
fn who(engine: Engine, n: usize, bits: u32, lane: Option<u8>) -> (String, String) {
    let count = bits.count_ones() as usize;
    let who = match lane {
        Some(i) => format!("CURSOR {}", i + 1),
        None if n == 1 => "CURSOR".to_owned(),
        None if count < n => format!("{count} CURSORS"),
        None => "ALL".to_owned(),
    };
    // Of those there are, or of those there may be.
    let of = if count < n { n } else { engine.max_cursors() };
    (
        who,
        if count < n {
            format!("of {of}")
        } else {
            format!("{n} of {of}")
        },
    )
}

/// The selected cursors, or all of them, and a slider for each of their values.
fn values(ui: &mut Ui, cx: &Cx, st: &mut State, at: Rect, engine: Engine, tones: &Tones) {
    const NAME_W: f32 = 92.0;
    const GAP: f32 = 24.0;
    let s = st.slot;
    let bank = cx.patch.banks[s];
    let n = bank.active_count.min(engine.max_cursors());
    let all = u32::MAX >> (32 - n.clamp(1, 32));
    let bits = match st.pad.selected & all {
        0 => all,
        some => some,
    };
    let lane = st.pad.single().filter(|_| n > 1);
    let (who, more) = who(engine, n, bits, lane);
    let (up, down) = (at.top() + 8.0, at.top() + 29.0);
    let style = Type::VALUE_SM.sized(12.0);
    let left = at.left();
    label(
        ui,
        pos2(left, up),
        Align2::LEFT_CENTER,
        &who,
        style,
        cx.skin.ink,
    );
    label(
        ui,
        pos2(left, down),
        Align2::LEFT_CENTER,
        &more,
        TINY,
        cx.skin.ink_3(),
    );

    let has_flag = engine.freezes();
    let right = if has_flag {
        at.right() - Capsule::width_for(ui, "FREEZE") - GAP
    } else {
        at.right()
    };
    let w = (right - left - NAME_W - 2.0 * GAP) / 3.0;
    for (k, t) in [Target::X, Target::Y, Target::Z].into_iter().enumerate() {
        let x = left + NAME_W + (w + GAP) * k as f32;
        let r = Rect::from_min_size(pos2(x, at.top()), vec2(w, at.height()));
        let to = Dest::Slot {
            slot: s as u8,
            target: t,
            lane,
        };
        let track = Rect::from_center_size(pos2(r.center().x, down), vec2(w, 20.0));
        let spec = &axes(cx, s)[k];
        let name = ui.interact(r, ui.scope_id().with(("value", k)), Sense::click());
        let mut v = if n > 1 && lane.is_none() {
            group(ui, cx, st, track, to, spec, bits, tones)
        } else {
            fader(ui, cx, st, track, 0.0, to);
            cx.value(to)
        };
        v = v.clamp(0.0, 1.0);
        if name.clicked() {
            st.focus = to;
        }
        if name.double_clicked() {
            st.typed = Typed::open(cx, to, track);
        }
        if ui.rect_contains_pointer(r) && st.carry.is_none() {
            st.info = if lane.is_some() || n == 1 {
                "Double-click types a value or a formula."
            } else {
                "Moves them together, and keeps their distances. Double-click gives all of them one value or a formula."
            };
        }
        let ink = if st.focus == to {
            cx.skin.accent
        } else {
            cx.skin.ink_2()
        };
        clipped(ui, pos2(x, up), w - 70.0, spec.name, style, ink);
        let value = spec.map.text(v);
        let end = pos2(r.right(), up);
        label(ui, end, Align2::RIGHT_CENTER, &value, style, cx.skin.ink);
        frame_if_hot(ui, cx, st, r.expand(6.0), to);
        target(ui, cx, st, r.expand(6.0), to);
    }
    if has_flag {
        freeze(ui, cx, st, at.with_min_x(right + GAP), bits, n, lane);
    }
}

/// Whether the chosen cursors are held.
fn freeze(ui: &mut Ui, cx: &Cx, st: &mut State, at: Rect, bits: u32, n: usize, lane: Option<u8>) {
    let s = st.slot;
    let flags = cx.patch.banks[s].flag;
    let chosen = |i: &usize| bits >> i & 1 == 1;
    let mut frozen = (0..n).filter(chosen).all(|i| flags[i]);
    let resp = row(ui, at, 0.0, |ui| {
        ui.add(Capsule::new(&mut frozen, "FREEZE"))
    });
    if resp.hovered() {
        st.info = "Holds what these cursors play. Right-click freezes one on the plane.";
    }
    if resp.changed() {
        cx.params.shared.edit(|p| {
            for i in (0..n).filter(chosen) {
                p.banks[s].flag[i] = frozen;
            }
        });
    }
    let to = Dest::Slot {
        slot: s as u8,
        target: Target::Flag,
        lane,
    };
    target(ui, cx, st, resp.rect, to);
}

/// One slider for several cursors, at the middle of them. It moves them all by as much, as far as
/// the first one gets. Returns where the middle is.
#[expect(
    clippy::too_many_arguments,
    reason = "a slider with what it stands for and what it moves"
)]
fn group(
    ui: &mut Ui,
    cx: &Cx,
    st: &mut State,
    track: Rect,
    to: Dest,
    spec: &Spec,
    bits: u32,
    tones: &Tones,
) -> f32 {
    let Dest::Slot { target: t, .. } = to else {
        return 0.0;
    };
    let s = st.slot;
    let engine = cx.engine(s);
    let now = cx.patch.banks[s];
    let chosen = (0..now.active_count).filter(|i| bits >> i & 1 == 1);
    let axis = |bank: &SlotBank, i: usize| match t {
        Target::X => bank.x[i],
        Target::Y => bank.y[i],
        _ => bank.z[i],
    };
    let middle = |bank: &SlotBank| {
        chosen.clone().map(|i| axis(bank, i)).sum::<f32>() / chosen.clone().count().max(1) as f32
    };
    let axes = axes(cx, s);
    let mut v = middle(&now);
    let (resp, typing) = wants_typing(ui, |ui| slide(ui, cx, track, 0.0, &mut v, spec, to));
    if resp.drag_started() {
        st.pad.held = Some(now);
    }
    let before = st.pad.pressed.before(ui, &resp, to, now);
    if let Some(before) = before.filter(|_| typing) {
        cx.params.shared.edit(|p| p.banks[s] = before);
        st.typed = Typed::with(cx, to, track, middle(&before));
        st.focus = to;
        return middle(&before);
    }
    if typing || resp.drag_started() || resp.clicked() || resp.changed() {
        st.focus = to;
    }
    if resp.changed() {
        // From where they were, or snapping would add up.
        let from = st.pad.held.unwrap_or(now);
        let (low, high) = chosen.clone().fold((1.0_f32, 0.0_f32), |(low, high), i| {
            let v = axis(&from, i);
            (low.min(v), high.max(v))
        });
        let by = (v - middle(&from)).clamp(-low, 1.0 - high);
        cx.params.shared.edit(|p| {
            for i in chosen.clone() {
                let mut q = from.point(i);
                match t {
                    Target::X => q.x = tones.snap_x(engine, axes, q.x + by),
                    Target::Y => q.y += by,
                    _ => q.z += by,
                }
                p.banks[s].place(i, q);
            }
        });
    }
    if resp.drag_stopped() {
        st.pad.held = None;
    }
    reach(ui, cx, track, to, v);
    v
}

fn backdrop(
    p: &egui::Painter,
    cx: &Cx,
    trails: &mut Vec<Vec<[f32; 3]>>,
    plane: Plane,
    engine: Engine,
    s: usize,
) {
    let f = &cx.now.slots[s].frame;
    let energy = &cx.now.slots[s].energy;
    match engine {
        Engine::Chisel => response(p, cx, plane, f, s),
        Engine::Reson => combs(p, cx, plane, f, energy),
        Engine::Loris => partials(p, cx, trails, plane, s),
        Engine::Grain => echoes(p, cx, plane, f, s),
        Engine::Tape => tape(p, cx, plane, f, s),
        Engine::Space => room(p, cx, plane, f),
    }
}

/// CHISEL: the gain of all cursors together over the spectrum, -24 to +18 dB.
fn response(p: &egui::Painter, cx: &Cx, plane: Plane, f: &Frame, s: usize) {
    const POINTS: usize = 240;
    let map = Engine::Chisel.axes()[0].map;
    let pitch = (0..=POINTS).map(|i| 12.0 * map.value(i as f32 / POINTS as f32).log2());
    let spectral = cx.now.slots[s].spectral;
    let sr = cx.params.shared.sample_rate();
    let line: Vec<Pos2> = chisel::response(f, cx.now.features.hz, spectral, sr, pitch)
        .enumerate()
        .map(|(i, gain)| {
            let db = 20.0 * gain.max(1e-4).log10();
            plane.at(
                i as f32 / POINTS as f32,
                ((db + 24.0) / 42.0).clamp(0.0, 1.0),
            )
        })
        .collect();
    let floor = plane.0.bottom();
    p.add(under(&line, floor, tint(cx.skin.accent, 9)));
    p.add(Shape::line(line, Stroke::new(1.5_f32, cx.skin.ink_2())));
}

/// The area between `line` and `floor`.
pub fn under(line: &[Pos2], floor: f32, color: egui::Color32) -> Shape {
    let mut mesh = egui::Mesh::default();
    for p in line {
        mesh.colored_vertex(*p, color);
        mesh.colored_vertex(pos2(p.x, floor), color);
    }
    for i in 0..(line.len() as u32).saturating_sub(1) * 2 {
        mesh.add_triangle(i, i + 1, i + 2);
    }
    Shape::mesh(mesh)
}

/// The spectrum of the input, faint, on a pad whose X is a pitch.
fn spectrum(p: &egui::Painter, cx: &Cx, plane: Plane, map: Map, heard: &[f32]) {
    let line: Vec<Pos2> = heard
        .iter()
        .enumerate()
        .map(|(i, db)| {
            let x = map.norm(analyzer::hz(i as f32));
            plane.at(x, 1.0 - (db / analyzer::FLOOR).clamp(0.0, 1.0))
        })
        .collect();
    p.add(under(&line, plane.0.bottom(), tint(cx.skin.ink, 5)));
}

/// Round values of `axis`, which runs along X or up.
fn marks(engine: Engine, axes: &[Spec; 3], axis: usize) -> &'static [f32] {
    const HZ: &[f32] = &[50.0, 100.0, 200.0, 500.0, 1e3, 2e3, 5e3, 10e3];
    const PERCENT: &[f32] = &[25.0, 50.0, 75.0];
    /// -24, -12, -6, 0 and +6 dB.
    const GAIN: &[f32] = &[0.063_1, 0.251_2, 0.501_2, 1.0, 1.995_3];
    match (engine, axis) {
        // In MORPH both are distances from the middle.
        (Engine::Loris, 0 | 1) if matches!(axes[axis].map, Map::Lin { lo: -24.0, .. }) => {
            &[-12.0, 0.0, 12.0]
        }
        (Engine::Chisel | Engine::Loris, 0) | (Engine::Tape, 1) => HZ,
        (Engine::Reson, 0) => &[5.0, 10.0, 20.0, 50.0, 100.0, 200.0, 500.0, 1e3, 2e3],
        (Engine::Grain, 0) => &[0.05, 0.2, 0.5, 1.0, 2.0, 3.0, 5.0],
        (Engine::Tape, 0) => &[0.003, 0.01, 0.03, 0.1, 0.3, 1.0, 3.0],
        (Engine::Space, 0) => &[10.0, 20.0, 30.0, 40.0],
        (Engine::Chisel, 1) => &[-48.0, -24.0, -12.0, 0.0, 12.0, 24.0, 48.0],
        (Engine::Reson, 1) => &[0.03, 0.1, 0.3, 1.0, 3.0, 10.0],
        (Engine::Loris, 1) => PERCENT,
        (Engine::Grain, 1) => &[-36.0, -24.0, -12.0, 0.0, 12.0, 24.0, 36.0],
        (Engine::Space, 1) => &[-50.0, 0.0, 50.0],
        _ => GAIN,
    }
}

/// The grid: lines at round values, which stand along the left and the lower edge.
fn lines(
    p: &egui::Painter,
    cx: &Cx,
    plane: Plane,
    field: Rect,
    engine: Engine,
    axes: &[Spec; 3],
    swap: bool,
) {
    /// Between an edge and the values along it.
    const EDGE: f32 = 13.0;
    let style = Type {
        tracking: 0.0,
        ..TINY
    };
    let (ink, line) = (cx.skin.ink_3(), Stroke::new(1.0_f32, cx.skin.line()));
    // The names of the axes stand in two corners.
    let name_w = zerosize_ui::tracked_width(p, Type::VALUE_SM.sized(12.0), axes[0].name);
    let end = field.right() - name_w - 44.0;
    let name = |map: Map, n: f32| {
        // A hair up, so that 1 kHz is not 999.99 Hz.
        round(&map.text(n + 1e-5))
    };
    let map = axes[0].map;
    for v in marks(engine, axes, 0) {
        let n = map.norm(*v);
        let x = plane.at(n, 0.0).x;
        p.vline(x, field.y_range(), line);
        if x < end {
            let at = pos2(x + 4.0, field.bottom() - EDGE);
            zerosize_ui::paint_tracked(p, at, Align2::LEFT_CENTER, &name(map, n), style, ink);
        }
    }
    let up = if swap { 2 } else { 1 };
    let map = axes[up].map;
    for v in marks(engine, axes, up) {
        let n = map.norm(*v);
        let y = plane.at(0.0, n).y;
        if n <= 0.0 || n >= 1.0 {
            continue;
        }
        p.hline(field.x_range(), y, line);
        if y > field.top() + 46.0 && y < field.bottom() - 30.0 {
            let at = pos2(field.left() + 10.0, y - 8.0);
            zerosize_ui::paint_tracked(p, at, Align2::LEFT_CENTER, &name(map, n), style, ink);
        }
    }
}

/// `text` without the zeros after its point: `2.00 kHz` as `2 kHz`.
fn round(text: &str) -> String {
    let (number, unit) = text.split_once(' ').unwrap_or((text, ""));
    let number = if number.contains('.') {
        number.trim_end_matches('0').trim_end_matches('.')
    } else {
        number
    };
    format!("{number} {unit}").trim_end().to_owned()
}

/// RESON: the overtones of every string, as bright as it rings.
fn combs(
    p: &egui::Painter,
    cx: &Cx,
    plane: Plane,
    f: &Frame,
    energy: &crate::dsp::cursor::SimdLanes,
) {
    let map = Engine::Reson.axes()[0].map;
    for i in 0..f.lanes.min(16) {
        let hz = map.value(f.x[i]);
        let ring = (energy[i].sqrt() * 2.0).min(1.0);
        for h in 1..=24 {
            let x = map.norm(hz * h as f32);
            if x >= 1.0 {
                break;
            }
            let fade = 1.0 / (h as f32).sqrt();
            let top = plane.at(x, 0.0);
            let height = plane.0.height() * 0.5 * fade;
            let alpha = (fade * (50.0 + 150.0 * ring)) as u8;
            p.line_segment(
                [top, top - vec2(0.0, height)],
                Stroke::new(1.0_f32, tint(cx.skin.ink_3(), alpha)),
            );
        }
    }
}

/// LORIS: each partial's track over the last seconds, rising, as wide as its noise band in GEN.
fn partials(p: &egui::Painter, cx: &Cx, trails: &mut Vec<Vec<[f32; 3]>>, plane: Plane, s: usize) {
    const KEPT: usize = 90;
    let f = &cx.now.slots[s].frame;
    let energy = &cx.now.slots[s].energy;
    let is_morph = axes(cx, s)[1].name != Engine::Loris.axes()[1].name;
    trails.push(
        (0..f.lanes.min(16))
            .map(|i| {
                [
                    f.x[i],
                    if is_morph { 0.0 } else { f.y[i] },
                    (energy[i].sqrt() * 2.0).min(1.0),
                ]
            })
            .collect(),
    );
    let extra = trails.len().saturating_sub(KEPT);
    trails.drain(..extra);
    for (age, lanes) in trails.iter().rev().enumerate() {
        let y = age as f32 / KEPT as f32;
        for [x, noise, level] in lanes {
            let half = 2.0 + 26.0 * noise;
            let at = plane.at(*x, y);
            let alpha = ((1.0 - y) * (30.0 + 190.0 * level)) as u8;
            p.hline(
                at.x - half..=at.x + half,
                at.y,
                Stroke::new(1.0_f32, tint(cx.skin.ink_3(), alpha)),
            );
        }
    }
}

/// GRAIN: the repeats that feedback makes of every head.
fn echoes(p: &egui::Painter, cx: &Cx, plane: Plane, f: &Frame, s: usize) {
    let map = Engine::Grain.axes()[0].map;
    let swap = cx.patch.swap[s];
    for i in 0..f.lanes.min(8) {
        let feedback = f.lane_knob(Engine::Grain, knob::grain::FEEDBACK, i) / 100.0;
        let seconds = map.value(f.x[i]);
        let y = if swap { f.z[i] } else { f.y[i] };
        let mut level = 1.0;
        for k in 2..=24 {
            level *= feedback;
            let x = map.norm(seconds * k as f32);
            if level < 0.03 || x >= 1.0 {
                break;
            }
            p.circle_filled(plane.at(x, y), 1.0 + 2.0 * level.min(1.0), cx.skin.ink_3());
        }
    }
}

/// TAPE: the recording under the heads. The newest sound is on the left.
fn tape(p: &egui::Painter, cx: &Cx, plane: Plane, f: &Frame, s: usize) {
    /// Frames read per column: enough to see the envelope, few enough for every frame.
    const LOOKS: usize = 24;
    let rings = cx.params.rings();
    let ring = match cx.params.slots[s].source.value() {
        Source::Main => &rings.main,
        Source::Sidechain => &rings.side,
        Source::Resample => &rings.resample,
    };
    let map = Engine::Tape.axes()[0].map;
    let sr = ring.sample_rate();
    let columns = (plane.0.width() / 2.0) as usize;
    let middle = plane.0.center().y;
    for c in 0..columns {
        let from = map.value(c as f32 / columns as f32) * sr;
        let to = map.value((c + 1) as f32 / columns as f32) * sr;
        let step = ((to - from) / LOOKS as f32).max(1.0);
        let peak = (0..LOOKS)
            .map(|k| ring.back((from + step * k as f32) as usize))
            .fold(0.0_f32, |m, [l, r]| m.max(l.abs()).max(r.abs()));
        let h = (peak.min(1.0) * plane.0.height() * 0.4).max(0.5);
        let x = plane.0.left() + c as f32 * 2.0;
        p.vline(
            x,
            middle - h..=middle + h,
            Stroke::new(1.0_f32, cx.skin.grid()),
        );
    }
    for i in 0..f.lanes {
        let x = plane.at(f.x[i], 0.0).x;
        p.vline(
            x,
            plane.0.bottom() - 10.0..=plane.0.bottom(),
            Stroke::new(1.0_f32, cx.skin.accent),
        );
    }
}

/// SPACE: every source and its path to the listener at the left edge.
fn room(p: &egui::Painter, cx: &Cx, plane: Plane, f: &Frame) {
    let ear = plane.at(0.0, 0.5);
    for k in 1..=5 {
        let r = plane.0.width() * k as f32 / 5.0;
        p.circle_stroke(ear, r, Stroke::new(1.0_f32, cx.skin.line()));
    }
    for i in 0..f.lanes.min(8) {
        p.line_segment(
            [ear, plane.at(f.x[i], f.y[i])],
            Stroke::new(1.0_f32, cx.skin.line()),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_plane_reads_back_what_it_shows() {
        let plane = Plane(Rect::from_min_size(pos2(10.0, 20.0), vec2(300.0, 200.0)));
        let [x, y] = plane.read(plane.at(0.25, 0.75));
        assert!((x - 0.25).abs() < 1e-5 && (y - 0.75).abs() < 1e-5);
        assert_eq!(plane.read(pos2(-99.0, 999.0)), [0.0, 0.0]);
    }

    #[test]
    fn the_grid_has_round_values_within_every_axis() {
        for e in Engine::ALL {
            for (axes, axis) in [e.axes(), e.axes_in(true)]
                .into_iter()
                .flat_map(|axes| (0..3).map(move |axis| (axes, axis)))
            {
                let spec = &axes[axis];
                for v in marks(e, axes, axis) {
                    let back = spec.map.value(spec.map.norm(*v));
                    assert!(
                        (back - v).abs() < 0.02 * v.abs() + 1e-3,
                        "{e:?} {axis} {v} {back}"
                    );
                }
            }
        }
        assert_eq!(round("10 ms"), "10 ms");
        assert_eq!(round("2.00 kHz"), "2 kHz");
    }

    #[test]
    fn swapping_twice_changes_nothing() {
        let p = Point {
            x: 0.1,
            y: 0.2,
            z: 0.3,
            flag: true,
        };
        assert_eq!(turned(p, true).y, 0.3);
        assert_eq!(turned(turned(p, true), true), p);
    }
}
