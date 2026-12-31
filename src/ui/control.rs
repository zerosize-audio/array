//! What every page shares: reading and writing any destination, the controls bound to one,
//! typed values and expressions, and modulators carried from the dock to a control.

use egui::{
    Align2, Color32, CornerRadius, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Ui, vec2,
};
use nice_plug::prelude::{Enum, EnumParam, FloatParam, Param, ParamSetter};
use zerosize_ui::text::{ellipsize, mono, resolve_in};
use zerosize_ui::{Knob, KnobSize, Skin, Slider, Stepper, Type, entry, metrics, paint_tracked};

use super::State;
use crate::dsp::Telemetry;
use crate::dsp::expr_vm::Program;
use crate::dsp::mod_dag::{
    Connection, Dest, MAX_CONNECTIONS, MAX_PROGRAMS, Origin, Target, spec_of,
};
use crate::dsp::scene::Scene;
use crate::dsp::spec::{Engine, Map, Spec};
use crate::params::{ArrayParams, SLOT_NAMES, gesture};
use crate::shared::Package;
use crate::state::Patch;

/// Small text: axis labels, units, marks.
pub const TINY: Type = Type {
    mono: true,
    size: 11.0,
    tracking: 0.5,
};
/// Resolution of the kit's integer controls over a continuous range.
const FINE: i32 = 1000;
/// How deep a freshly dropped modulator reaches.
pub const DROP_AMOUNT: f32 = 0.25;

/// One frame's view of the plugin.
pub struct Cx<'a> {
    pub params: &'a ArrayParams,
    pub set: ParamSetter<'a>,
    pub now: &'a Telemetry,
    /// The patch as it was when the frame began.
    pub patch: &'a Patch,
    pub skin: Skin,
}

impl Cx<'_> {
    pub fn engine(&self, slot: usize) -> Engine {
        self.params.slots[slot].engine.value()
    }

    /// The scene as the host and the patch hold it.
    pub fn scene(&self) -> Scene {
        self.params.scene(&Package::from(self.patch))
    }

    pub fn spec(&self, to: Dest) -> Option<&'static Spec> {
        let engine = match to {
            Dest::Slot { slot, .. } => self.engine(slot.into()),
            _ => Engine::default(),
        };
        spec_of(to, engine)
    }

    fn param(&self, to: Dest) -> Option<&FloatParam> {
        match to {
            Dest::Slot { slot, target, .. } => {
                let s = &self.params.slots[usize::from(slot)];
                match target {
                    Target::Knob(k) => s.knobs.get(usize::from(k)).map(|k| &k.value),
                    Target::Mix => Some(&s.mix),
                    Target::Spread => Some(&s.spread),
                    _ => None,
                }
            }
            Dest::Control { index, param } => self.params.macros[usize::from(index)]
                .all()
                .get(usize::from(param))
                .copied(),
            Dest::Agitate { .. } | Dest::Peak { .. } => None,
        }
    }

    /// The value set by hand, normalised.
    pub fn value(&self, to: Dest) -> f32 {
        if let Some(p) = self.param(to) {
            return p.unmodulated_normalized_value();
        }
        match to {
            Dest::Slot { slot, target, lane } => {
                let bank = &self.patch.banks[usize::from(slot)];
                let i = lane.map_or(0, usize::from);
                match target {
                    Target::X => bank.x[i],
                    Target::Y => bank.y[i],
                    Target::Z => bank.z[i],
                    _ => 0.0,
                }
            }
            Dest::Agitate { index, param } => *self.patch.mods.agitate[usize::from(index)]
                .knobs
                .get(usize::from(param))
                .unwrap_or(&0.0),
            Dest::Peak { index, param } => {
                self.patch.mods.peak[usize::from(index)].knobs[usize::from(param)]
            }
            Dest::Control { .. } => 0.0,
        }
    }

    fn begin(&self, to: Dest) {
        if let Some(p) = self.param(to) {
            self.set.begin_set_parameter(p);
        }
    }

    fn end(&self, to: Dest) {
        if let Some(p) = self.param(to) {
            self.set.end_set_parameter(p);
        }
    }

    /// Within a gesture.
    fn put(&self, to: Dest, v: f32) {
        if let Some(p) = self.param(to) {
            self.set.set_parameter_normalized(p, v);
            return;
        }
        self.params.shared.edit(|patch| match to {
            Dest::Slot { slot, target, lane } => {
                let bank = &mut patch.banks[usize::from(slot)];
                let lanes = lane.map_or(0..bank.active_count, |l| l.into()..usize::from(l) + 1);
                let axis = match target {
                    Target::X => &mut bank.x,
                    Target::Y => &mut bank.y,
                    Target::Z => &mut bank.z,
                    _ => return,
                };
                axis.0[lanes].fill(v);
            }
            Dest::Agitate { index, param } => {
                if let Some(k) = patch.mods.agitate[usize::from(index)]
                    .knobs
                    .get_mut(usize::from(param))
                {
                    *k = v;
                }
            }
            Dest::Peak { index, param } => {
                patch.mods.peak[usize::from(index)].knobs[usize::from(param)] = v;
            }
            Dest::Control { .. } => {}
        });
    }

    /// Set in one gesture.
    pub fn write(&self, to: Dest, v: f32) {
        self.begin(to);
        self.put(to, v);
        self.end(to);
    }

    /// Write what a kit control did with `to`.
    fn commit(&self, to: Dest, resp: &Response, v: f32) {
        if resp.drag_started() {
            self.begin(to);
        }
        if resp.changed() {
            if resp.dragged() || resp.drag_stopped() {
                self.put(to, v);
            } else {
                self.write(to, v);
            }
        }
        if resp.drag_stopped() {
            self.end(to);
        }
    }

    /// The live values of `to` on the lanes in use, if modulation moves it.
    fn live(&self, to: Dest) -> Option<Vec<f32>> {
        let Dest::Slot { slot, target, .. } = to else {
            return None;
        };
        let f = &self.now.slots[usize::from(slot)].frame;
        let lanes = match target {
            Target::Knob(k) => &f.knobs[usize::from(k)],
            Target::Mix => &f.mix,
            Target::Spread => &f.spread,
            _ => return None,
        };
        let m = &self.patch.mods;
        let driven = m.connections.iter().any(|c| c.to == to)
            || m.expression(to).is_some()
            || m.auto_of(to).is_some();
        driven.then(|| lanes.0[..f.lanes.clamp(1, 16)].to_vec())
    }

    /// Connect `from` to `to`. Dropping the same modulator again adds another copy.
    pub fn connect(&self, from: Origin, to: Dest, amount: f32) -> bool {
        let room = to.accepts(from) && self.patch.mods.connections.len() < MAX_CONNECTIONS;
        if room {
            self.params.shared.edit(|p| {
                p.mods.connections.push(Connection { from, to, amount });
            });
        }
        room
    }
}

/// `color` that covers `alpha` of what is under it. The kit's `translucent` is made for glows on
/// dark grounds, and changes the hue on a light one.
pub fn tint(color: Color32, alpha: u8) -> Color32 {
    let by = f32::from(alpha) / 255.0;
    let [r, g, b, _] = color.to_array().map(|c| (f32::from(c) * by).round() as u8);
    Color32::from_rgba_premultiplied(r, g, b, alpha)
}

/// Tracked text at `at`.
pub fn label(ui: &Ui, at: Pos2, align: Align2, text: &str, style: Type, color: Color32) {
    paint_tracked(ui.painter(), at, align, text, style, color);
}

/// Like [`label`], from the left and cut to `width`.
pub fn clipped(ui: &Ui, at: Pos2, width: f32, text: &str, style: Type, color: Color32) {
    let text = ellipsize(ui.painter(), style, text, width);
    label(ui, at, Align2::LEFT_CENTER, &text, style, color);
}

/// A sentence, from the left.
pub fn prose(ui: &Ui, at: Pos2, text: &str, color: Color32) {
    label(ui, at, Align2::LEFT_CENTER, text, Type::BODY, color);
}

/// A hairline between two parts of a page.
pub fn rule(ui: &Ui, cx: &Cx, x: egui::Rangef, y: f32) {
    ui.painter()
        .hline(x, y, Stroke::new(1.0_f32, cx.skin.line()));
}

/// What a destination is called where its context is not in view.
pub fn name_of(to: Dest, spec: Option<&Spec>) -> String {
    let what = spec.map_or("SWITCH", |s| s.name);
    match to {
        Dest::Slot { slot, target, lane } => {
            let what = match target {
                Target::Flag => "FREEZE",
                Target::On => "ON",
                _ => what,
            };
            let lane = lane.map(|l| format!(" #{}", l + 1)).unwrap_or_default();
            format!("{} {what}{lane}", SLOT_NAMES[usize::from(slot)])
        }
        Dest::Control { index, .. } => format!("MACRO {} {what}", index + 1),
        Dest::Agitate { index, .. } => format!("AGITATE {} {what}", index + 1),
        Dest::Peak { index, .. } => format!("PEAK {} {what}", index + 1),
    }
}

/// The open field for a value or an expression.
pub struct Typed {
    to: Dest,
    text: String,
    at: Rect,
    error: Option<String>,
    fresh: bool,
}

impl Typed {
    pub fn open(cx: &Cx, to: Dest, at: Rect) -> Option<Self> {
        let spec = cx.spec(to)?;
        let text = cx
            .patch
            .mods
            .expression(to)
            .map_or_else(|| spec.map.text(cx.value(to)), str::to_owned);
        Some(Self {
            to,
            text,
            at,
            error: None,
            fresh: true,
        })
    }

    /// Open the field with an expression to go on from.
    pub fn formula(cx: &Cx, to: Dest, at: Rect) -> Option<Self> {
        let mut field = Self::open(cx, to, at)?;
        if !field.text.starts_with('=') {
            field.text = format!("= {:.2}", cx.value(to));
        }
        Some(field)
    }

    /// Take the text: a value, `= expression`, or nothing to remove an expression.
    fn accept(&self, cx: &Cx) -> Result<(), String> {
        let text = self.text.trim();
        let shared = &cx.params.shared;
        if text.is_empty() {
            shared.edit(|p| p.mods.set_expression(self.to, None));
        } else if text.starts_with('=') {
            let program = Program::parse(text).map_err(|e| e.to_string())?;
            if !self.to.accepts_program(&program) {
                return Err("only modulators that come before this one".to_owned());
            }
            let mods = &cx.patch.mods;
            if mods.expression(self.to).is_none() && mods.expressions.len() >= MAX_PROGRAMS {
                return Err(format!("at most {MAX_PROGRAMS} expressions"));
            }
            shared.edit(|p| p.mods.set_expression(self.to, Some(text.to_owned())));
        } else {
            let v = cx
                .spec(self.to)
                .and_then(|s| s.map.read(text))
                .ok_or("not a value: try 440 Hz or = f0 + m1")?;
            shared.edit(|p| p.mods.set_expression(self.to, None));
            cx.write(self.to, v);
        }
        Ok(())
    }

    /// Draw the field over the page. `false` when it is done.
    pub fn show(&mut self, ui: &mut Ui, cx: &Cx) -> bool {
        const SIZE: egui::Vec2 = vec2(300.0, 34.0);
        let skin = cx.skin;
        let screen = ui.ctx().content_rect().shrink(20.0);
        let mut field = Rect::from_center_size(self.at.center(), SIZE);
        let shift = |lo: f32, hi: f32, a: f32, b: f32| (lo - a).max(0.0) + (hi - b).min(0.0);
        field = field.translate(vec2(
            shift(screen.left(), screen.right(), field.left(), field.right()),
            shift(
                screen.top(),
                screen.bottom() - 24.0,
                field.top(),
                field.bottom(),
            ),
        ));
        let id = egui::Id::unique("array-typed");
        let layer = egui::LayerId::new(egui::Order::Foreground, id);
        let mut top = ui.new_child(egui::UiBuilder::new().layer_id(layer).max_rect(field));
        let bad = self.error.is_some();
        let box_ = if bad {
            field.with_max_y(field.max.y + 24.0)
        } else {
            field
        };
        top.painter()
            .rect_filled(box_, CornerRadius::same(metrics::RADIUS_MD), skin.press());
        top.painter().rect_stroke(
            box_,
            CornerRadius::same(metrics::RADIUS_MD),
            Stroke::new(1.0_f32, if bad { skin.danger } else { skin.accent }),
            StrokeKind::Inside,
        );
        if let Some(e) = &self.error {
            let at = Pos2::new(field.left() + 10.0, field.bottom() + 8.0);
            clipped(&top, at, SIZE.x - 20.0, e, TINY, skin.danger);
        }
        let edit = id.with("edit");
        let resp = top.put(
            field.shrink2(vec2(10.0, 0.0)),
            egui::TextEdit::singleline(&mut self.text)
                .id(edit)
                .font(resolve_in(ui.ctx(), mono(14.0)))
                .text_color(skin.ink)
                .align(Align2::LEFT_CENTER)
                .min_size(vec2(SIZE.x - 20.0, SIZE.y))
                .char_limit(160)
                .frame(egui::Frame::NONE),
        );
        if resp.changed() {
            self.error = None;
        }
        let was_fresh = std::mem::take(&mut self.fresh);
        if was_fresh {
            select_all(ui, edit, self.text.chars().count());
            resp.request_focus();
        }
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
            return false;
        }
        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            self.error = self.accept(cx).err();
            // A mistake stays open to be corrected.
            self.fresh = self.error.is_some();
            return self.fresh;
        }
        was_fresh || resp.has_focus()
    }
}

fn select_all(ui: &Ui, edit: egui::Id, len: usize) {
    use egui::text::{CCursor, CCursorRange};
    if let Some(mut state) = egui::text_edit::TextEditState::load(ui.ctx(), edit) {
        let all = CCursorRange::two(CCursor::new(0), CCursor::new(len));
        state.cursor.set_char_range(Some(all));
        state.store(ui.ctx(), edit);
    }
}

/// Offer `rect` to a carried modulator, and show whether it may land there.
pub fn target(ui: &Ui, cx: &Cx, st: &mut State, rect: Rect, to: Dest) {
    let Some(from) = st.carry.filter(|f| to.accepts(*f)) else {
        return;
    };
    let over = ui
        .input(|i| i.pointer.latest_pos())
        .is_some_and(|p| rect.contains(p));
    let color = if over {
        cx.skin.accent
    } else {
        tint(cx.skin.accent, 90)
    };
    ui.painter().rect(
        rect,
        CornerRadius::same(metrics::RADIUS_LG),
        tint(cx.skin.accent, if over { 40 } else { 0 }),
        Stroke::new(1.0_f32, color),
        StrokeKind::Inside,
    );
    st.targets.push((rect, from, to));
}

/// What a chip shows.
pub struct Chip<'a> {
    pub text: &'a str,
    /// What the source puts out now, 0..=1.
    pub level: Option<f32>,
}

/// The look of a chip: its name over its level.
pub fn face(ui: &Ui, cx: &Cx, rect: Rect, look: &Chip, hot: bool, on: bool) {
    let skin = cx.skin;
    let corner = CornerRadius::same(metrics::RADIUS_MD);
    // Short names stand in a row and need an edge; those of a list do not.
    let short = rect.width() < 100.0;
    let border = match (on, hot) {
        (true, _) if short => skin.accent,
        (_, true) => skin.ink,
        _ if short => skin.line_hi(),
        _ => Color32::TRANSPARENT,
    };
    ui.painter().rect_stroke(
        rect,
        corner,
        Stroke::new(1.0_f32, border),
        StrokeKind::Inside,
    );
    if let Some(v) = look.level.filter(|_| short) {
        let track = Rect::from_min_max(
            Pos2::new(rect.left() + 1.0, rect.bottom() - 3.0),
            rect.max - vec2(1.0, 1.0),
        );
        let lit = track.with_max_x(track.left() + track.width() * v.clamp(0.0, 1.0));
        ui.painter().rect_filled(lit, 0.0, skin.ink_3());
    }
    let color = if on || hot { skin.ink } else { skin.ink_2() };
    let style = Type::VALUE_SM;
    if short {
        label(
            ui,
            rect.center(),
            Align2::CENTER_CENTER,
            look.text,
            style,
            color,
        );
    } else {
        let at = Pos2::new(rect.left() + 12.0, rect.center().y);
        clipped(ui, at, rect.width() - 24.0, look.text, style, color);
        if let Some(v) = look.level {
            let start = Pos2::new(rect.left() + 124.0, rect.center().y - 1.0);
            let track = Rect::from_min_size(start, vec2(84.0, 2.0));
            ui.painter().rect_filled(track, 0.0, skin.line());
            let lit = track.with_max_x(track.left() + track.width() * v.clamp(0.0, 1.0));
            ui.painter().rect_filled(lit, 0.0, skin.ink_2());
        }
    }
}

/// A source to drag onto a control. Whether it was clicked instead.
pub fn chip(ui: &Ui, cx: &Cx, st: &mut State, rect: Rect, from: Origin, look: &Chip) -> bool {
    let id = ui.scope_id().with(("chip", from));
    let resp = ui
        .interact(rect, id, Sense::click_and_drag())
        .on_hover_cursor(egui::CursorIcon::Grab);
    if resp.drag_started() {
        st.carry = Some(from);
        st.armed = false;
    }
    if resp.hovered() {
        st.lit = Some(from);
        st.info = "Drag it onto a knob, an axis or a cursor. Click it to set it up. What it moves is ringed.";
    }
    // In accent where it drives the control in focus.
    let mods = &cx.patch.mods;
    let drives = mods
        .connections
        .iter()
        .any(|c| c.from == from && c.to == st.focus);
    face(
        ui,
        cx,
        rect,
        look,
        resp.hovered(),
        drives || st.carry == Some(from),
    );
    resp.clicked()
}

/// The carried modulator under the pointer, and what happens when it is let go.
pub fn finish_carry(ui: &Ui, cx: &Cx, st: &mut State) {
    let targets = std::mem::take(&mut st.targets);
    let Some(from) = st.carry else { return };
    let at = ui.input(|i| i.pointer.latest_pos());
    if let Some(at) = at {
        let layer = egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("array-carry"));
        let p = ui.ctx().layer_painter(layer);
        let label = from.label();
        let w = zerosize_ui::tracked_width(&p, TINY, &label) + 24.0;
        let r = Rect::from_min_size(at + vec2(12.0, 6.0), vec2(w, 22.0));
        p.rect(
            r,
            CornerRadius::same(u8::MAX),
            cx.skin.press(),
            Stroke::new(1.0_f32, cx.skin.accent),
            StrokeKind::Inside,
        );
        paint_tracked(
            &p,
            r.center(),
            Align2::CENTER_CENTER,
            &label,
            TINY,
            cx.skin.accent,
        );
    }
    if st.armed && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        st.carry = None;
        st.armed = false;
        return;
    }
    let picked = std::mem::take(&mut st.picked);
    let done = ui.input(|i| {
        let released = i.pointer.any_released();
        if st.armed {
            // Carried without a button held: the next click puts it down.
            released && !picked
        } else {
            released || !i.pointer.any_down()
        }
    });
    if done {
        st.carry = None;
        st.armed = false;
        // The last one drawn lies on top: a cursor over the pad.
        let hit = at.and_then(|at| targets.iter().rev().find(|(r, ..)| r.contains(at)));
        if let Some((_, from, to)) = hit {
            let quiet = ui.input(|i| i.modifiers.command);
            if cx.connect(*from, *to, if quiet { 0.0 } else { DROP_AMOUNT }) {
                st.focus = *to;
            } else {
                st.say(ui, format!("AT MOST {MAX_CONNECTIONS} CONNECTIONS"));
            }
        }
    }
}

fn steps_of(map: Map, fine: i32) -> i32 {
    match map {
        Map::Steps(names) => names.len() as i32 - 1,
        _ => fine,
    }
}

/// Where a bipolar value has its zero.
fn origin_of(map: Map, last: i32) -> i32 {
    match map {
        Map::Lin { lo, .. } if lo < 0.0 => (map.norm(0.0) * last as f32).round() as i32,
        _ => 0,
    }
}

/// Whether `add` opened the kit's own field, which is closed again: ours takes expressions.
fn wants_typing<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> (R, bool) {
    let before = entry::open_text(ui.ctx()).is_some();
    let r = add(ui);
    let opened = !before && entry::open_text(ui.ctx()).is_some();
    if opened {
        entry::close(ui.ctx());
    }
    (r, opened)
}

/// A kit knob bound to `to`, with the live value of every cursor on its ring.
pub fn knob(ui: &mut Ui, cx: &Cx, st: &mut State, at: Rect, to: Dest) {
    ring(ui, cx, st, at, to, KnobSize::Medium);
}

/// A small one without a caption.
pub fn knob_small(ui: &mut Ui, cx: &Cx, st: &mut State, at: Rect, to: Dest) {
    ring(ui, cx, st, at, to, KnobSize::Small);
}

fn ring(ui: &mut Ui, cx: &Cx, st: &mut State, at: Rect, to: Dest, size: KnobSize) {
    let Some(spec) = cx.spec(to) else { return };
    let last = steps_of(spec.map, FINE);
    let mut v = (cx.value(to) * last as f32).round() as i32;
    let format = |v: i32| spec.map.text(v as f32 / last as f32);
    let name = if size == KnobSize::Medium {
        spec.name
    } else {
        ""
    };
    let ring = Rect::from_center_size(
        Pos2::new(at.center().x, at.top() + size.diameter() / 2.0),
        vec2(size.diameter(), size.diameter()),
    );
    let (resp, typing) = wants_typing(ui, |ui| {
        Knob::new(&mut v, 0..=last)
            .label(name)
            .size(size)
            .format(&format)
            .default((spec.default * last as f32).round() as i32)
            .origin(origin_of(spec.map, last))
            .wheel_step((last / 100).max(1))
            .id_salt(to)
            .show_at(ui, at)
    });
    cx.commit(to, &resp, v as f32 / last as f32);
    if resp.drag_started() || resp.clicked() || resp.changed() {
        st.focus = to;
    }
    if typing {
        st.focus = to;
        st.typed = Typed::open(cx, to, ring);
    }
    if resp.secondary_clicked() {
        toggle_lock(cx, to);
    }
    if resp.hovered() {
        st.info = if can_lock(to) {
            "Drag or turn the wheel. Double-click types a value or a formula. R makes it random, right-click locks it."
        } else {
            "Drag or turn the wheel. Double-click types a value or a formula. R makes it random."
        };
        if st.typed.is_none() && ui.input(|i| i.key_pressed(egui::Key::R)) {
            let v = cx.value(to);
            cx.write(to, v + (st.rng.unit() - v) * st.amount);
            st.focus = to;
        }
    }
    for v in cx.live(to).unwrap_or_default() {
        // The kit's sweep: 270 degrees from the bottom left.
        let angle = std::f32::consts::PI * (0.75 + 1.5 * v);
        let d = egui::Vec2::angled(angle);
        let r = size.diameter() / 2.0;
        ui.painter().line_segment(
            [ring.center() + d * (r + 4.0), ring.center() + d * (r + 9.0)],
            Stroke::new(2.0_f32, cx.skin.ink_3()),
        );
    }
    marks(ui, cx, st, ring, name, to);
    target(
        ui,
        cx,
        st,
        ring.expand2(vec2(10.0, 4.0)).with_max_y(at.bottom()),
        to,
    );
}

/// A dot where something moves `to`, a line under the name of the one in focus, and its lock.
fn marks(ui: &Ui, cx: &Cx, st: &State, ring: Rect, name: &str, to: Dest) {
    let m = &cx.patch.mods;
    let p = ui.painter();
    let moved = m.expression(to).is_some()
        || m.auto_of(to).is_some()
        || m.connections.iter().any(|c| c.to == to);
    if moved {
        let at = ring.center() + egui::Vec2::angled(-0.7) * (ring.width() / 2.0 + 10.0);
        p.circle_filled(at, 3.0, cx.skin.accent);
    }
    // The source under the pointer shows where it goes.
    if m.connections
        .iter()
        .any(|c| c.to == to && Some(c.from) == st.hot)
    {
        let around = Stroke::new(1.0_f32, cx.skin.accent);
        p.circle_stroke(ring.center(), ring.width() / 2.0 + 5.0, around);
    }
    if is_locked(cx, to) {
        let at = ring.center() + vec2(0.0, 24.0);
        label(ui, at, Align2::CENTER_CENTER, "LOCK", TINY, cx.skin.ink_3());
    }
    if st.focus == to && !name.is_empty() {
        let w = zerosize_ui::tracked_width(p, Type::CAPTION, name);
        let at = ring.center_bottom() + vec2(0.0, 28.0);
        p.rect_filled(
            Rect::from_center_size(at, vec2(w, 2.0)),
            0.0,
            cx.skin.accent,
        );
    }
}

fn lock_bit(to: Dest) -> Option<(usize, u16)> {
    let Dest::Slot { slot, target, .. } = to else {
        return None;
    };
    let bit = match target {
        Target::Knob(k) => k,
        Target::Mix => 8,
        Target::Spread => 9,
        _ => return None,
    };
    Some((slot.into(), 1 << bit))
}

pub fn can_lock(to: Dest) -> bool {
    lock_bit(to).is_some()
}

pub fn is_locked(cx: &Cx, to: Dest) -> bool {
    lock_bit(to).is_some_and(|(s, bit)| cx.patch.locks[s] & bit != 0)
}

pub fn toggle_lock(cx: &Cx, to: Dest) {
    if let Some((s, bit)) = lock_bit(to) {
        cx.params.shared.edit(|p| p.locks[s] ^= bit);
    }
}

/// Connection `i`: `name` at its other end, its depth, and a cross to cut it.
pub fn wire(ui: &mut Ui, cx: &Cx, r: Rect, i: usize, name: &str) {
    const NAME: f32 = 160.0;
    const VALUE: f32 = 48.0;
    let shared = &cx.params.shared;
    let c = cx.patch.mods.connections[i];
    clipped(
        ui,
        r.left_center(),
        NAME - 10.0,
        name,
        Type::VALUE_SM,
        cx.skin.ink,
    );
    let mut amount = (c.amount * 100.0).round() as i32;
    let format = |v: i32| format!("{v:+} %");
    // The kit's slider is taller than a row, and centred on it.
    let track = r.with_min_x(r.left() + NAME).expand2(vec2(0.0, 4.0));
    row(ui, track, 0.0, |ui| {
        let slider = Slider::new(&mut amount, -100..=100)
            .origin(0)
            .default(0)
            .track(r.width() - NAME - VALUE - Slider::GAP - 32.0)
            .readout(VALUE)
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
pub fn cross(ui: &Ui, cx: &Cx, r: Rect, id: impl std::hash::Hash + std::fmt::Debug) -> bool {
    let c = Pos2::new(r.right() - 8.0, r.center().y);
    let hit = Rect::from_center_size(c, vec2(24.0, 24.0));
    let id = ui.scope_id().with(egui::Id::unique(("cut", id)));
    let resp = ui.interact(hit, id, Sense::click()).on_hover_text("Remove");
    let color = if resp.hovered() {
        cx.skin.ink
    } else {
        cx.skin.ink_3()
    };
    zerosize_ui::Icon::Close.paint_sized(ui.painter(), c, color, 7.0);
    resp.clicked()
}

/// `ui` laid out along `rect`, left to right.
pub fn row<R>(ui: &mut Ui, rect: Rect, gap: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    let mut ui = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    ui.spacing_mut().item_spacing.x = gap;
    add(&mut ui)
}

/// A stepper over an enumerated parameter. Returns the new value when it changes.
pub fn choice<E: Enum + PartialEq + Copy + 'static>(
    ui: &mut Ui,
    set: &ParamSetter,
    param: &EnumParam<E>,
    caption: &str,
) -> Option<E> {
    let names = E::variants();
    let mut i = param.value().to_index() as i32;
    let before = i;
    let name = |i: i32| names[i as usize].to_owned();
    ui.add(
        Stepper::new(&mut i, 0..=names.len() as i32 - 1)
            .caption(caption)
            .format(&name)
            .style(Type::VALUE_SM)
            .wrap(true)
            .fit_value(true)
            .list(names.len())
            .id_salt(param.name()),
    );
    (i != before).then(|| {
        let v = E::from_index(i as usize);
        gesture(set, param, v);
        v
    })
}

/// A stepper over a normalised parameter with a curve.
pub fn stepper(ui: &mut Ui, set: &ParamSetter, param: &FloatParam, spec: &Spec, caption: &str) {
    let mut v = (param.unmodulated_normalized_value() * 100.0).round() as i32;
    let before = v;
    let exact = param.unmodulated_normalized_value();
    let format = |i: i32| {
        // The host may hold a value between two steps.
        let n = if i == before { exact } else { i as f32 / 100.0 };
        spec.map.text(n)
    };
    let typed = std::cell::Cell::new(None);
    let parse = |t: &str| {
        let n = spec.map.read(t)?;
        typed.set(Some(n));
        Some((n * 100.0).round() as i32)
    };
    ui.add(
        Stepper::new(&mut v, 0..=100)
            .caption(caption)
            .format(&format)
            .parse(&parse)
            .default((spec.default * 100.0).round() as i32)
            .style(Type::VALUE_SM)
            .id_salt(param.name()),
    );
    if let Some(n) = typed.get() {
        gesture(set, param, n);
    } else if v != before {
        gesture(set, param, v as f32 / 100.0);
    }
}
