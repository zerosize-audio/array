//! What every page shares: reading and writing any destination, the controls bound to one,
//! typed values and expressions, and modulators carried from the dock to a control.

use egui::{
    Align2, Color32, CornerRadius, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Ui, vec2,
};
use nice_plug::prelude::{Enum, EnumParam, FloatParam, Param, ParamSetter};
use zerosize_ui::text::{ellipsize, mono, resolve_in};
use zerosize_ui::{
    Knob, KnobSize, Skin, Slider, Stepper, Type, entry, metrics, paint_tracked, translucent,
};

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
    size: 10.0,
    tracking: 1.0,
};
/// Resolution of the kit's integer controls over a continuous range.
const FINE: i32 = 1000;
/// How deep a freshly dropped modulator reaches.
const DROP_AMOUNT: f32 = 0.25;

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
    pub fn connect(&self, from: Origin, to: Dest) -> bool {
        let room = to.accepts(from) && self.patch.mods.connections.len() < MAX_CONNECTIONS;
        if room {
            self.params.shared.edit(|p| {
                p.mods.connections.push(Connection {
                    from,
                    to,
                    amount: DROP_AMOUNT,
                });
            });
        }
        room
    }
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

/// The frame of a panel.
pub fn outline(ui: &Ui, rect: Rect, color: Color32) {
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(metrics::RADIUS_LG),
        Stroke::new(1.0_f32, color),
        StrokeKind::Inside,
    );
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
        Dest::Control { index, .. } => format!("M{} {what}", index + 1),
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
        translucent(cx.skin.accent, 90)
    };
    ui.painter().rect(
        rect,
        CornerRadius::same(metrics::RADIUS_LG),
        translucent(cx.skin.accent, if over { 40 } else { 0 }),
        Stroke::new(1.0_f32, color),
        StrokeKind::Inside,
    );
    st.targets.push((rect, from, to));
}

/// A chip to drag a modulator from. A click shows nothing: it is only a handle.
pub fn pill(ui: &mut Ui, cx: &Cx, st: &mut State, rect: Rect, from: Origin, label: &str) {
    let id = ui
        .scope_id()
        .with(("pill", from, rect.min.x as i32, rect.min.y as i32));
    let resp = ui
        .interact(rect, id, Sense::drag())
        .on_hover_cursor(egui::CursorIcon::Grab)
        .on_hover_text("Drag onto a knob, an axis or a cursor");
    if resp.drag_started() {
        st.carry = Some(from);
    }
    let on = st.carry == Some(from);
    let color = if on {
        cx.skin.accent
    } else if resp.hovered() {
        cx.skin.ink
    } else {
        cx.skin.ink_2()
    };
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(u8::MAX),
        Stroke::new(
            1.0_f32,
            if on {
                cx.skin.accent
            } else {
                cx.skin.line_hi()
            },
        ),
        StrokeKind::Inside,
    );
    let dot = Pos2::new(rect.right() - 11.0, rect.center().y);
    ui.painter().circle_filled(dot, 3.0, color);
    let at = Pos2::new(rect.left() + 10.0, rect.center().y);
    clipped(ui, at, rect.width() - 30.0, label, TINY, color);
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
    if ui.input(|i| i.pointer.any_released() || !i.pointer.any_down()) {
        st.carry = None;
        // The last one drawn lies on top: a cursor over the pad.
        let hit = at.and_then(|at| targets.iter().rev().find(|(r, ..)| r.contains(at)));
        if let Some((_, from, to)) = hit {
            if cx.connect(*from, *to) {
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
    let Some(spec) = cx.spec(to) else { return };
    let last = steps_of(spec.map, FINE);
    let mut v = (cx.value(to) * last as f32).round() as i32;
    let format = |v: i32| spec.map.text(v as f32 / last as f32);
    let size = KnobSize::Medium;
    let ring = Rect::from_center_size(
        Pos2::new(at.center().x, at.top() + size.diameter() / 2.0),
        vec2(size.diameter(), size.diameter()),
    );
    let (resp, typing) = wants_typing(ui, |ui| {
        Knob::new(&mut v, 0..=last)
            .label(spec.name)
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
    marks(
        ui,
        cx,
        st,
        Pos2::new(ring.right() - 6.0, ring.top() + 4.0),
        to,
    );
    target(
        ui,
        cx,
        st,
        ring.expand2(vec2(10.0, 4.0)).with_max_y(at.bottom()),
        to,
    );
}

/// A small bare knob bound to `to`, centred on `c`.
pub fn mini(ui: &mut Ui, cx: &Cx, st: &mut State, c: Pos2, to: Dest) {
    let Some(spec) = cx.spec(to) else { return };
    let mut v = (cx.value(to) * FINE as f32).round() as i32;
    let format = |v: i32| spec.map.text(v as f32 / FINE as f32);
    let d = KnobSize::Mini.diameter();
    let ring = Rect::from_center_size(c, vec2(d, d));
    let (resp, typing) = wants_typing(ui, |ui| {
        Knob::new(&mut v, 0..=FINE)
            .size(KnobSize::Mini)
            .format(&format)
            .default((spec.default * FINE as f32).round() as i32)
            .wheel_step(FINE / 100)
            .id_salt(("mini", to))
            .show_at(ui, ring)
    });
    cx.commit(to, &resp, v as f32 / FINE as f32);
    if resp.drag_started() || resp.clicked() {
        st.focus = to;
    }
    if typing {
        st.focus = to;
        st.typed = Typed::open(cx, to, ring);
    }
}

/// What drives `to`, in short: `=` an expression, `A12` a lane, `+2` connections.
fn marks(ui: &Ui, cx: &Cx, st: &State, at: Pos2, to: Dest) {
    let m = &cx.patch.mods;
    let mut text = String::new();
    if m.expression(to).is_some() {
        text.push('=');
    } else if let Some(k) = m.auto_of(to) {
        text = format!("A{}", k + 1);
    }
    let n = m.connections.iter().filter(|c| c.to == to).count();
    if n > 0 {
        text = format!("{text}+{n}");
    }
    if is_locked(cx, to) {
        text.push('L');
    }
    let color = if text.contains(['=', '+']) {
        cx.skin.accent
    } else {
        cx.skin.ink_2()
    };
    label(ui, at, Align2::LEFT_CENTER, &text, TINY, color);
    if st.focus == to {
        // The parameter the inspector shows.
        let p = Pos2::new(at.x - 82.0, at.y);
        ui.painter().circle_filled(p, 2.5, cx.skin.accent);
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

/// A row with a name, a slider and a value, `label` wide on the left.
pub fn slider(ui: &mut Ui, cx: &Cx, st: &mut State, at: Rect, names: f32, to: Dest) {
    const READOUT: f32 = 62.0;
    let Some(spec) = cx.spec(to) else { return };
    let last = steps_of(spec.map, 200);
    let mut v = (cx.value(to) * last as f32).round() as i32;
    let format = |v: i32| spec.map.text(v as f32 / last as f32);
    let driven = cx.patch.mods.connections.iter().any(|c| c.to == to)
        || cx.patch.mods.expression(to).is_some();
    let color = if driven {
        cx.skin.accent
    } else {
        cx.skin.ink_2()
    };
    let name = Rect::from_min_size(at.min, vec2(names, at.height()));
    let named = ui.interact(name, ui.scope_id().with(("name", to)), Sense::click());
    label(
        ui,
        name.left_center(),
        Align2::LEFT_CENTER,
        spec.name,
        TINY,
        color,
    );
    let mut row = ui.new_child(
        egui::UiBuilder::new()
            // The kit's slider is taller than a row, and centred on it.
            .max_rect(at.with_min_x(at.left() + names).expand2(vec2(0.0, 4.0)))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    let (resp, typing) = wants_typing(&mut row, |ui| {
        ui.add(
            Slider::new(&mut v, 0..=last)
                .track(at.width() - names - READOUT - Slider::GAP)
                .readout(READOUT)
                .default((spec.default * last as f32).round() as i32)
                .origin(origin_of(spec.map, last))
                .format(&format)
                .id_salt(to),
        )
    });
    cx.commit(to, &resp, v as f32 / last as f32);
    if named.clicked() || resp.drag_started() || resp.clicked() {
        st.focus = to;
    }
    if typing {
        st.focus = to;
        st.typed = Typed::open(cx, to, at);
    }
    if st.focus == to {
        let p = Pos2::new(at.left() - 6.0, at.center().y);
        ui.painter().circle_filled(p, 2.0, cx.skin.accent);
    }
    target(ui, cx, st, at, to);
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
