//! The pad: every cursor of a slot on a plane, over a picture of what its engine does.
//!
//! X runs to the right and Y up. Z is the size of a cursor's halo and turns with the wheel.
//! With Y/Z swapped, the plane shows Z and the wheel turns Y; the stored values keep their
//! meaning.

use egui::{
    Align2, CornerRadius, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, Vec2, pos2, vec2,
};
use zerosize_ui::{Button, Capsule, Stepper, Type, metrics, translucent};

use super::State;
use super::analyzer;
use super::control::{Cx, TINY, Typed, clipped, is_locked, label, row, target};
use super::scales::{ROOTS, SCALES, Spread, Tones, distribute, scatter};
use crate::dsp::cursor::{Point, SlotBank};
use crate::dsp::engines::{Frame, chisel};
use crate::dsp::mod_dag::{Dest, Target};
use crate::dsp::spec::{Engine, KNOBS, Map, Source, knob};

/// Radius of a cursor's ring, and how near counts as on it.
const RING: f32 = 9.0;
const GRAB: f32 = 13.0;
/// The strip of axis labels under the plane.
const AXES_H: f32 = 28.0;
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
    tools(ui, cx, st, top);
    let bottom = at.with_min_y(at.bottom() - metrics::BUTTON_H);
    distributors(ui, cx, st, bottom, engine, &tones);
    let canvas = Rect::from_min_max(
        pos2(at.left(), top.bottom() + 8.0),
        pos2(at.right(), bottom.top() - 8.0),
    );
    plane(ui, cx, st, canvas, engine, &tones);
}

/// What the cursors snap to, and which way round the plane is.
fn tools(ui: &mut Ui, cx: &Cx, st: &mut State, at: Rect) {
    let s = st.slot;
    let shared = &cx.params.shared;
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
    let mut swap = cx.patch.swap[s];
    let w = Capsule::width_for(ui, "SWAP Y/Z");
    let place = at.with_min_x(at.right() - w);
    row(ui, place, 0.0, |ui| {
        let resp = ui.add(Capsule::new(&mut swap, "SWAP Y/Z"));
        if resp.hovered() {
            st.info = "Shows the third axis up the side, and turns the second with the wheel.";
        }
        if resp.changed() {
            shared.edit(|p| p.swap[s] = swap);
        }
    });
}

/// Ways to place all the cursors at once.
fn distributors(ui: &mut Ui, cx: &Cx, st: &mut State, at: Rect, engine: Engine, tones: &Tones) {
    let s = st.slot;
    let shared = &cx.params.shared;
    row(ui, at, metrics::SPACE_2, |ui| {
        for (name, how, about) in [
            (
                "EVEN",
                Spread::Even,
                "Places the cursors at even distances along X.",
            ),
            (
                "HARMONIC",
                Spread::Harmonic,
                "Places the cursors on the overtones of the lowest one.",
            ),
            (
                "CHORD",
                Spread::Chord,
                "Places the cursors on the notes of the scale, or of the chord that is played.",
            ),
        ] {
            let resp = ui.add(Button::new(name));
            if resp.hovered() {
                st.info = about;
            }
            if resp.clicked() {
                shared.edit(|p| distribute(&mut p.banks[s], engine, how, tones));
            }
        }
        ui.add_space(metrics::SPACE_2);
        let random = ui.add(Button::new("RANDOM"));
        if random.hovered() {
            st.info =
                "Moves every cursor and every knob that is not locked, as far as the slider says.";
        }
        if random.clicked() {
            let amount = st.amount;
            let rng = &mut st.rng;
            shared.edit(|p| scatter(&mut p.banks[s], engine, amount, tones, rng));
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
        ui.add_space(metrics::SPACE_3);
        ui.add(zerosize_ui::AmountSlider::new(&mut st.amount).track(38.0));
        st.amount = st.amount.max(0.1);
    });
}

fn plane(ui: &mut Ui, cx: &Cx, st: &mut State, canvas: Rect, engine: Engine, tones: &Tones) {
    let s = st.slot;
    let skin = cx.skin;
    let bank = cx.patch.banks[s];
    let n = bank.active_count.min(engine.max_cursors());
    let swap = cx.patch.swap[s];
    let field = canvas.with_max_y(canvas.bottom() - AXES_H);
    // A margin, so a cursor at an edge can still be grabbed.
    let plane = Plane(field.shrink(14.0));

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
    for i in 0..=20 {
        // The top row is the scale's.
        for j in 0..10 {
            clip.circle_filled(plane.at(i as f32 / 20.0, j as f32 / 10.0), 0.8, skin.grid());
        }
    }
    if matches!(engine, Engine::Chisel | Engine::Loris) {
        // What there is to carve from or to follow.
        let heard = st.analyzer.input(cx.params.rings());
        spectrum(&clip, cx, plane, engine.axes()[0].map, heard);
    }
    backdrop(&clip, cx, &mut st.pad.trails, plane, engine, s);
    scale(&clip, cx, plane, field, engine);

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
        tones,
    };
    drag(ui, cx, st, &resp, &hits);
    let full = engine.max_cursors();
    label(
        ui,
        field.right_bottom() + vec2(-14.0, -26.0),
        Align2::RIGHT_CENTER,
        &format!("{n} of {full}"),
        TINY,
        skin.ink_3(),
    );
    if let Some(over) = resp.hover_pos().filter(|p| field.contains(*p)) {
        st.info = if hits.hit(over).is_some() {
            "Drag to move: Shift is fine, Alt keeps one axis, Ctrl or Cmd pulls on a rubber band. The wheel turns the third axis. Double-click removes."
        } else {
            "Click to add a cursor. Drag to select several."
        };
        click(ui, cx, st, &resp, &hits, over);
        turn(ui, cx, st, &hits, over);
    }

    // Under all the rings, so that no cursor hides behind the glow of another.
    for i in 0..n {
        aura(&clip, cx, plane, s, i, n);
    }
    for (i, at) in base.iter().enumerate() {
        let on = st.pad.selected >> i & 1 == 1;
        cursor(&clip, cx, plane, s, i, on);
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
    axes(ui, cx, st, canvas.with_min_y(field.bottom()), engine, swap);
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
            translucent(skin.accent, 24),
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
        let color = translucent(cx.skin.accent, share.max(3.0) as u8);
        for k in 1..=STEPS {
            let r = (12.0 + 22.0 * glow) * k as f32 / STEPS as f32;
            p.circle_filled(there, r, color);
        }
    }
    let halo = RING + 3.0 + 24.0 * live.z;
    p.circle_stroke(there, halo, Stroke::new(1.0_f32, cx.skin.grid()));
}

/// Cursor `i` of slot `s`: a numbered ring where it was put, joined to a dot where modulation
/// has it.
fn cursor(p: &egui::Painter, cx: &Cx, plane: Plane, s: usize, i: usize, on: bool) {
    let skin = cx.skin;
    let (own, live) = points(cx, s, i);
    let (at, there) = (plane.at(own.x, own.y), plane.at(live.x, live.y));
    if there.distance(at) > 2.0 {
        p.line_segment([at, there], Stroke::new(1.0_f32, skin.ink_3()));
    }
    p.circle_filled(there, 3.5, skin.accent);
    let (color, width) = if on {
        (skin.accent, 2.0_f32)
    } else {
        (skin.ink, 1.2)
    };
    p.circle_filled(at, RING, skin.well());
    p.circle_stroke(at, RING, Stroke::new(width, color));
    let number = (i + 1).to_string();
    let style = Type {
        tracking: 0.0,
        ..TINY
    };
    zerosize_ui::paint_tracked(p, at, Align2::CENTER_CENTER, &number, style, color);
    if live.flag && cx.engine(s) == Engine::Grain {
        // Frozen: a box around the ring.
        let r = Rect::from_center_size(at, Vec2::splat(RING * 2.0 + 8.0));
        let line = Stroke::new(1.0_f32, skin.accent);
        p.rect_stroke(r, 0.0, line, StrokeKind::Inside);
    }
}

/// What the pointer can meet on the pad.
struct Hits<'a> {
    plane: Plane,
    field: Rect,
    /// The rings.
    base: &'a [Pos2],
    engine: Engine,
    tones: &'a Tones,
}

impl Hits<'_> {
    /// The cursor at `p`, the nearest where rings overlap.
    fn hit(&self, p: Pos2) -> Option<usize> {
        let distance = |i: &usize| self.base[*i].distance(p);
        (0..self.base.len())
            .filter(|i| distance(i) < GRAB)
            .min_by(|a, b| distance(a).total_cmp(&distance(b)))
    }

    fn snap(&self, p: Point) -> Point {
        Point {
            x: self.tones.snap_x(self.engine, p.x),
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
        && h.engine == Engine::Grain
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

/// The names, ranges and values of the axes. Each is a place to type and to drop on.
fn axes(ui: &mut Ui, cx: &Cx, st: &mut State, at: Rect, engine: Engine, swap: bool) {
    let s = st.slot;
    ui.painter()
        .hline(at.x_range(), at.top(), Stroke::new(1.0_f32, cx.skin.line()));
    let several = cx.patch.banks[s].active_count > 1;
    let lane = st.pad.single().filter(|_| several);
    let style = Type::VALUE_SM.sized(12.0);
    let mut cells = vec![Target::X, Target::Y, Target::Z];
    if swap {
        cells.swap(1, 2);
    }
    if engine == Engine::Grain {
        cells.push(Target::Flag);
    }
    let w = at.width() / cells.len() as f32;
    for (k, t) in cells.into_iter().enumerate() {
        let r = Rect::from_min_size(
            pos2(at.left() + w * k as f32, at.top()),
            vec2(w, at.height()),
        );
        let to = Dest::Slot {
            slot: s as u8,
            target: t,
            lane,
        };
        let resp = ui.interact(r, ui.scope_id().with(("axis", k)), Sense::click());
        let letter = ["X", "Y", "Z", ""][k];
        let text = match cx.spec(to) {
            // One cursor's value, or what the axis spans.
            Some(spec) if lane.is_some() || !several => {
                format!("{} {}", spec.name, spec.map.text(cx.value(to)))
            }
            Some(spec) => format!("{} {}", spec.name, span(spec.map)),
            None => "FREEZE".to_owned(),
        };
        let x = r.left() + 12.0;
        label(
            ui,
            pos2(x, r.center().y),
            Align2::LEFT_CENTER,
            letter,
            style,
            cx.skin.ink_3(),
        );
        let color = if st.focus == to {
            cx.skin.accent
        } else if resp.hovered() {
            cx.skin.ink
        } else {
            cx.skin.ink_2()
        };
        let indent = if k == 3 { 0.0 } else { 16.0 };
        clipped(
            ui,
            pos2(x + indent, r.center().y),
            w - indent - 18.0,
            &text,
            style,
            color,
        );
        if resp.hovered() {
            st.info = if t == Target::Flag {
                "Right-click a cursor to freeze it. Drop a source here to freeze them with it."
            } else {
                "Click to see what moves it, double-click to type a value or a formula."
            };
        }
        if resp.double_clicked() {
            st.typed = Typed::open(cx, to, r);
        }
        if resp.clicked() {
            st.focus = to;
        }
        target(ui, cx, st, r.shrink(2.0), to);
    }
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
        Engine::Chisel => response(p, cx, plane, f),
        Engine::Reson => combs(p, cx, plane, f, energy),
        Engine::Loris => partials(p, cx, trails, plane, f, energy),
        Engine::Grain => echoes(p, cx, plane, f, s),
        Engine::Tape => tape(p, cx, plane, f, s),
        Engine::Space => room(p, cx, plane, f),
    }
}

/// CHISEL: the gain of all cursors together over the spectrum, -24 to +18 dB.
fn response(p: &egui::Painter, cx: &Cx, plane: Plane, f: &Frame) {
    const POINTS: usize = 240;
    let map = Engine::Chisel.axes()[0].map;
    let pitch = (0..=POINTS).map(|i| 12.0 * map.value(i as f32 / POINTS as f32).log2());
    let line: Vec<Pos2> = chisel::response(f, cx.now.features.hz, pitch)
        .enumerate()
        .map(|(i, gain)| {
            let db = 20.0 * gain.max(1e-4).log10();
            plane.at(
                i as f32 / POINTS as f32,
                ((db + 24.0) / 42.0).clamp(0.0, 1.0),
            )
        })
        .collect();
    let zero = plane.at(0.0, 24.0 / 42.0).y;
    p.hline(
        plane.0.x_range(),
        zero,
        Stroke::new(1.0_f32, cx.skin.line()),
    );
    let floor = plane.0.bottom();
    p.add(under(&line, floor, translucent(cx.skin.accent, 9)));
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
    p.add(under(&line, plane.0.bottom(), translucent(cx.skin.ink, 5)));
}

/// Round values of the X axis along the upper edge.
fn scale(p: &egui::Painter, cx: &Cx, plane: Plane, field: Rect, engine: Engine) {
    let marks: &[f32] = match engine {
        Engine::Chisel | Engine::Loris => &[50.0, 100.0, 200.0, 500.0, 1e3, 2e3, 5e3, 10e3],
        Engine::Reson => &[5.0, 10.0, 20.0, 50.0, 100.0, 200.0, 500.0, 1e3, 2e3],
        Engine::Grain => &[0.05, 0.2, 0.5, 1.0, 2.0, 3.0, 5.0, 7.0],
        Engine::Tape => &[0.003, 0.01, 0.03, 0.1, 0.3, 1.0, 3.0, 10.0],
        Engine::Space => &[10.0, 20.0, 30.0, 40.0],
    };
    let map = engine.axes()[0].map;
    let style = Type {
        tracking: 0.0,
        ..TINY
    };
    for v in marks {
        let n = map.norm(*v);
        let x = plane.at(n, 0.0).x;
        let edge = field.top() + 1.0;
        let tick = Stroke::new(1.0_f32, cx.skin.ink_3());
        p.vline(x, edge..=edge + 4.0, tick);
        zerosize_ui::paint_tracked(
            p,
            pos2(x, edge + 12.0),
            Align2::CENTER_CENTER,
            // A hair up, so that 1 kHz is not 999.99 Hz.
            &round(&map.text(n + 1e-5)),
            style,
            cx.skin.ink_3(),
        );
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

/// What `map` spans, with the unit once where both ends have the same.
fn span(map: Map) -> String {
    let [from, to] = [0.0, 1.0].map(|n| round(&map.text(n)));
    let unit = |t: &str| t.split_once(' ').map(|(_, u)| u.to_owned());
    let from = match from.split_once(' ') {
        Some((number, u)) if unit(&to).as_deref() == Some(u) => number.to_owned(),
        _ => from,
    };
    format!("{from}..{to}")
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
                Stroke::new(1.0_f32, translucent(cx.skin.ink_3(), alpha)),
            );
        }
    }
}

/// LORIS: each partial's track over the last seconds, rising, as wide as its noise band.
fn partials(
    p: &egui::Painter,
    cx: &Cx,
    trails: &mut Vec<Vec<[f32; 3]>>,
    plane: Plane,
    f: &Frame,
    energy: &crate::dsp::cursor::SimdLanes,
) {
    const KEPT: usize = 90;
    trails.push(
        (0..f.lanes.min(16))
            .map(|i| [f.x[i], f.y[i], (energy[i].sqrt() * 2.0).min(1.0)])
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
                Stroke::new(1.0_f32, translucent(cx.skin.ink_3(), alpha)),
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
    fn an_axis_names_its_ends_shortly() {
        let ends = |e: Engine| e.axes().map(|a| span(a.map));
        assert_eq!(
            ends(Engine::Chisel),
            ["20 Hz..20 kHz", "-60..60 st", "-inf..+18 dB"]
        );
        assert_eq!(ends(Engine::Grain)[1], "STALL..+48 st");
        assert_eq!(round("10 ms"), "10 ms");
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
