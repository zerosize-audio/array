//! What every page shares: reading and writing any destination, the controls bound to one,
//! typed values and expressions, and modulators carried from the dock to a control.

use egui::{
    Align2, Color32, CornerRadius, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Ui, vec2,
};
use nice_plug::prelude::{Enum, EnumParam, FloatParam, Param, ParamSetter};
use zerosize_ui::text::{ellipsize, mono, resolve_in};
use zerosize_ui::{Segment, Skin, Slider, Stepper, Type, entry, metrics, paint_tracked};

use super::State;
use super::scales::change_mode;
use crate::dsp::Telemetry;
use crate::dsp::expr_vm::Program;
use crate::dsp::mod_dag::{
    Connection, Dest, MAX_CONNECTIONS, MAX_PROGRAMS, Origin, Target, spec_of,
};
use crate::dsp::scene::{LatencyPlan, Scene};
use crate::dsp::spec::{Engine, LatencyRegime, Map, Spec, knob};
use crate::params::{ArrayParams, SLOT_NAMES, gesture};
use crate::shared::Package;
use crate::state::Patch;

/// Small text: axis labels, units, marks.
pub const TINY: Type = Type {
    mono: true,
    size: 11.0,
    tracking: 0.5,
};
/// Steps of the kit's integer slider over a continuous range: about one a point, and a notch of
/// the wheel each.
const FINE: i32 = 250;
/// From the right edge of a slider's value cell to the value.
const INSET: f32 = 4.0;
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
    /// Which slots work on the spectrum.
    pub fn latency_plan(&self) -> LatencyPlan {
        let wants = self.params.slots.each_ref().map(|p| {
            let knobs = p.knobs.each_ref().map(|k| k.value.value());
            p.engine.value().wants_spectral(&knobs)
        });
        LatencyPlan::new(
            self.params.regime.value(),
            self.params.topology.value(),
            wants,
        )
    }

    pub fn engine(&self, slot: usize) -> Engine {
        self.params.slots[slot].engine.value()
    }

    /// The scene as the host and the patch hold it.
    pub fn scene(&self) -> Scene {
        self.params.scene(&Package::from(self.patch))
    }

    pub fn spec(&self, to: Dest) -> Option<&'static Spec> {
        let engine = match to {
            Dest::Slot { slot, target, .. } => {
                let (s, engine) = (usize::from(slot), self.engine(slot.into()));
                let axis = [Target::X, Target::Y, Target::Z]
                    .iter()
                    .position(|t| *t == target);
                if let Some(axis) = axis {
                    return Some(&engine.axes_in(self.latency_plan().spectral[s])[axis]);
                }
                engine
            }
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
        if let Dest::Slot {
            slot,
            target: Target::Knob(k),
            ..
        } = to
            && usize::from(k) == knob::loris::MODE
            && self.engine(usize::from(slot)) == Engine::Loris
        {
            let mode = Engine::Loris.knobs()[knob::loris::MODE].map;
            let [from, to] = [self.value(to), v].map(|v| mode.step(v));
            self.params
                .shared
                .edit(|p| change_mode(&mut p.banks[usize::from(slot)], from, to));
        }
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
        self.is_moved(to)
            .then(|| lanes.0[..f.lanes.clamp(1, 16)].to_vec())
    }

    fn is_moved(&self, to: Dest) -> bool {
        let m = &self.patch.mods;
        m.connections.iter().any(|c| c.to == to)
            || m.expression(to).is_some()
            || m.auto_of(to).is_some()
    }

    /// How far the sources connected to `to` can take it from `v`.
    fn reach(&self, to: Dest, v: f32) -> Option<egui::Rangef> {
        let wires = self.patch.mods.connections.iter().filter(|c| c.to == to);
        let (low, high) = wires.fold((0.0, 0.0), |(low, high), c| {
            // A walk goes both ways from where it stands, and everything else one way.
            let back = if matches!(c.from, Origin::Agitate(_)) {
                -c.amount
            } else {
                0.0
            };
            (low + c.amount.min(back), high + c.amount.max(back))
        });
        (high > low).then(|| egui::Rangef::new(v + low, v + high))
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

/// A card on the ground, for what belongs together.
pub fn card(ui: &Ui, cx: &Cx, r: Rect) {
    let line = Stroke::new(1.0_f32, cx.skin.line());
    let corner = CornerRadius::same(6);
    ui.painter()
        .rect(r, corner, cx.skin.well(), line, StrokeKind::Inside);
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
        Self::with(cx, to, at, cx.value(to))
    }

    /// Open the field with `v`, where the value itself is on its way back to that.
    pub fn with(cx: &Cx, to: Dest, at: Rect, v: f32) -> Option<Self> {
        let spec = cx.spec(to)?;
        let text = cx
            .patch
            .mods
            .expression(to)
            .map_or_else(|| spec.map.text(v), str::to_owned);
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

/// The handle of a source: drag it onto a control, or click it and then the control.
pub fn handle(ui: &Ui, cx: &Cx, st: &mut State, at: Pos2, from: Origin) {
    let hit = Rect::from_center_size(at, vec2(24.0, 24.0));
    let id = ui.scope_id().with(("handle", from));
    let resp = ui
        .interact(hit, id, Sense::click_and_drag())
        .on_hover_cursor(egui::CursorIcon::Grab);
    if resp.drag_started() {
        st.carry = Some(from);
        st.armed = false;
    }
    if resp.clicked() && st.carry.is_none() {
        arm(st, from);
    }
    if resp.hovered() {
        st.lit = Some(from);
        st.info = "Drag it onto a control, or click it and then the control. Framed are those it moves already.";
    }
    let wires = &cx.patch.mods.connections;
    let is_used = wires.iter().any(|c| c.from == from);
    // In accent where it drives the control in focus.
    let drives = wires.iter().any(|c| c.from == from && c.to == st.focus);
    let color = if drives || resp.hovered() || st.carry == Some(from) {
        cx.skin.accent
    } else {
        cx.skin.ink
    };
    let p = ui.painter();
    p.circle(at, 6.0, cx.skin.well(), Stroke::new(1.2_f32, color));
    if is_used {
        p.circle_filled(at, 3.0, color);
    }
}

/// Pick `from` up without a button held: the next click puts it down, on SOUND.
pub fn arm(st: &mut State, from: Origin) {
    st.carry = Some(from);
    st.armed = true;
    st.picked = true;
    st.tab = super::SOUND;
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

/// Where a bipolar value has its zero.
fn origin_of(map: Map, last: i32) -> i32 {
    match map {
        Map::Lin { lo, .. } if lo < 0.0 => (map.norm(0.0) * last as f32).round() as i32,
        _ => 0,
    }
}

/// Whether `add` opened the kit's own field, which is closed again: ours takes expressions.
pub fn wants_typing<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> (R, bool) {
    let before = entry::open_text(ui.ctx()).is_some();
    let r = add(ui);
    let opened = !before && entry::open_text(ui.ctx()).is_some();
    if opened {
        entry::close(ui.ctx());
    }
    (r, opened)
}

/// What something was before it was pressed, for a double-click to go back to.
pub struct Pressed<T>(Option<(Dest, T, f64)>);

impl<T> Default for Pressed<T> {
    fn default() -> Self {
        Self(None)
    }
}

impl<T: Copy> Pressed<T> {
    /// Call it in every frame with what `to` is `now`.
    pub fn before(&mut self, ui: &Ui, resp: &Response, to: Dest, now: T) -> Option<T> {
        /// Between two presses that belong together, as the kit counts them.
        const DOUBLE: f64 = 0.3;
        let (is_pressed, time) = ui.input(|i| (i.pointer.primary_pressed(), i.time));
        let is_second = |(at, _, t): &(Dest, T, f64)| *at == to && time - t <= DOUBLE;
        if is_pressed && resp.hovered() && !self.0.as_ref().is_some_and(is_second) {
            self.0 = Some((to, now, time));
        }
        self.0.filter(|(at, ..)| *at == to).map(|(_, v, _)| v)
    }
}

/// The kit's slider over a normalised value, with a thumb.
pub fn slide(
    ui: &mut Ui,
    cx: &Cx,
    at: Rect,
    readout: f32,
    v: &mut f32,
    spec: &Spec,
    salt: impl egui::AsIdSalt,
) -> Response {
    let last = match spec.map {
        Map::Steps(names) => names.len() as i32 - 1,
        _ => FINE,
    };
    let exact = *v;
    let before = (exact * last as f32).round() as i32;
    let mut i = before;
    // Between two steps the value is shown as it is.
    let format = |i: i32| {
        spec.map.text(if i == before {
            exact
        } else {
            i as f32 / last as f32
        })
    };
    let origin = origin_of(spec.map, last);
    let track = track_of(at, readout);
    // The kit keeps its values four points from the right.
    let place = Rect::from_center_size(at.center(), vec2(at.width(), Slider::HEIGHT))
        .with_max_x(at.right() + INSET);
    let read = |t: &str| spec.map.read(t).map(|n| (n * last as f32).round() as i32);
    let resp = row(ui, place, 0.0, |ui| {
        ui.add(
            Slider::new(&mut i, 0..=last)
                .origin(origin)
                .default((spec.default * last as f32).round() as i32)
                .track(track.width())
                .readout(if readout > 0.0 { readout + INSET } else { 0.0 })
                .format(&format)
                .parse(&read)
                .id_salt(salt),
        )
    });
    if i != before {
        *v = i as f32 / last as f32;
    }
    // While the kit's field is open over the track there is nothing to draw on.
    if readout > 0.0 || entry::open_text(ui.ctx()).is_none() {
        rail(ui, cx, track, origin as f32 / last as f32, *v);
    }
    resp
}

/// The track of a slider, darker from `origin` to its value `v`, and a round thumb. It covers the
/// kit's own, whose blue is kept here for what modulation does.
fn rail(ui: &Ui, cx: &Cx, track: Rect, origin: f32, v: f32) {
    let p = ui.painter();
    // Over its edges, which may lie between two pixels.
    let wide = track.expand2(vec2(0.75, 0.5));
    let x = |v: f32| egui::lerp(wide.x_range(), v.clamp(0.0, 1.0));
    p.rect_filled(wide, 0.0, cx.skin.mix(0.16));
    let (a, b) = (x(origin), x(v));
    let lit = Rect::from_x_y_ranges(a.min(b)..=a.max(b), wide.y_range());
    p.rect_filled(lit, 0.0, cx.skin.line_hi());
    if origin > 0.0 {
        let y = track.center().y;
        p.vline(a, y - 5.0..=y + 5.0, Stroke::new(1.0_f32, cx.skin.ink_3()));
    }
    thumb(ui, cx, track, v);
}

/// The thumb of a slider at `v` of `track`, and within it at both ends.
fn thumb(ui: &Ui, cx: &Cx, track: Rect, v: f32) {
    const RADIUS: f32 = 6.0;
    let way = track.x_range().shrink(RADIUS);
    let x = egui::lerp(track.x_range(), v.clamp(0.0, 1.0)).clamp(way.min, way.max);
    let at = Pos2::new(x, track.center().y);
    ui.painter().circle_filled(at, RADIUS, cx.skin.ink);
}

/// Where the track of a slider in `at` runs.
fn track_of(at: Rect, readout: f32) -> Rect {
    let cell = if readout > 0.0 {
        Slider::GAP + readout
    } else {
        0.0
    };
    Rect::from_center_size(at.center(), vec2(at.width(), 2.0)).with_max_x(at.right() - cell)
}

/// A slider bound to `to`, with the live value of every cursor on its track.
pub fn fader(ui: &mut Ui, cx: &Cx, st: &mut State, at: Rect, readout: f32, to: Dest) -> Response {
    let track = track_of(at, readout);
    let Some(spec) = cx.spec(to) else {
        return ui.interact(at, ui.scope_id().with(to), Sense::hover());
    };
    let mut v = cx.value(to);
    let old = v;
    let (resp, typing) = wants_typing(ui, |ui| slide(ui, cx, at, readout, &mut v, spec, to));
    if let Some(old) = st.pressed.before(ui, &resp, to, old)
        && typing
    {
        // The first click moved it. Back to what it was, and not to the nearest step.
        v = old;
    }
    cx.commit(to, &resp, v);
    if typing || resp.drag_started() || resp.clicked() || resp.changed() {
        st.focus = to;
    }
    if typing {
        st.typed = Typed::with(cx, to, track, v);
    }
    reach(ui, cx, track, to, v);
    resp
}

/// What modulation does to `to`, which stands at `v`: a band as far as it reaches, and a dot for
/// every cursor where it is now.
pub fn reach(ui: &Ui, cx: &Cx, track: Rect, to: Dest, v: f32) {
    let x = |v: f32| egui::lerp(track.x_range(), v.clamp(0.0, 1.0));
    let live = cx.live(to).unwrap_or_default();
    // Nobody knows how far a formula or the host goes, only where it is now.
    let band = cx.reach(to, v).or_else(|| {
        let around =
            |band: egui::Rangef, v: &f32| egui::Rangef::new(band.min.min(*v), band.max.max(*v));
        (!live.is_empty()).then(|| live.iter().fold(egui::Rangef::point(v), around))
    });
    if let Some(band) = band {
        let y = egui::Rangef::point(track.center().y).expand(7.0);
        let r = Rect::from_x_y_ranges(x(band.min)..=x(band.max), y);
        let corner = CornerRadius::same(metrics::RADIUS_SM);
        ui.painter()
            .rect_filled(r, corner, tint(cx.skin.accent, 46));
        thumb(ui, cx, track, v);
    } else if cx.is_moved(to) {
        moved(ui, cx, track, to);
    }
    for v in live {
        let at = Pos2::new(x(v), track.center().y);
        ui.painter().circle_filled(at, 2.0, cx.skin.accent);
    }
}

/// A dot under the start of a track whose control something moves.
pub fn moved(ui: &Ui, cx: &Cx, track: Rect, to: Dest) {
    if cx.is_moved(to) {
        let at = Pos2::new(track.left() + 2.5, track.center().y + 8.0);
        ui.painter().circle_filled(at, 2.5, cx.skin.accent);
    }
}

/// A frame around a control that the source under the pointer moves.
pub fn frame_if_hot(ui: &Ui, cx: &Cx, st: &State, r: Rect, to: Dest) {
    let wires = &cx.patch.mods.connections;
    if wires.iter().any(|c| c.to == to && Some(c.from) == st.hot) {
        ui.painter().rect_stroke(
            r,
            CornerRadius::same(metrics::RADIUS_LG),
            Stroke::new(1.0_f32, cx.skin.accent),
            StrokeKind::Inside,
        );
    }
}

/// As many choices stand side by side; of more a slider picks one.
const CHOICES: usize = 5;
/// Width of the value right of a slider.
pub const VALUE_W: f32 = 76.0;

/// Whether `to` chose a form of its engine that the latency on SETUP leaves out.
fn needs_spectral(cx: &Cx, to: Dest) -> bool {
    let Dest::Slot {
        slot,
        target: Target::Knob(k),
        ..
    } = to
    else {
        return false;
    };
    let engine = cx.engine(usize::from(slot));
    let (mode, chosen) = match engine {
        Engine::Chisel => (knob::chisel::PHASE_MODE, 0),
        Engine::Loris => (knob::loris::MODE, 1),
        _ => return false,
    };
    usize::from(k) == mode
        && engine.knobs()[mode].map.step(cx.value(to)) == chosen
        && cx.params.regime.value() == LatencyRegime::Realtime
}

/// What to do to hear `to`, if that is at rest because a control that it depends on is at zero.
fn waits_for(cx: &Cx, to: Dest) -> Option<&'static str> {
    let Dest::Slot { slot, target, .. } = to else {
        return None;
    };
    let slot = usize::from(slot);
    let (needs, text) = match (cx.engine(slot), target) {
        (Engine::Space, Target::Knob(k)) if usize::from(k) == knob::space::SYMMETRY => (
            knob::space::FOLD,
            "Leans the fold to one side. Turn up FOLD to hear it.",
        ),
        (Engine::Tape, Target::Y) => (
            knob::tape::Q,
            "The pitch of this head's filter. Turn up Q to hear it.",
        ),
        (Engine::Tape, Target::Knob(k)) if usize::from(k) == knob::tape::ROTATE => (
            knob::tape::FEEDBACK,
            "Swaps the sides on each round. Turn up FEEDBACK to hear it.",
        ),
        (Engine::Grain, Target::Knob(k)) if usize::from(k) == knob::grain::ROTATE => (
            knob::grain::FEEDBACK,
            "Swaps the sides on each round. Turn up FEEDBACK to hear it.",
        ),
        _ => return None,
    };
    let needs = Dest::slot(slot, Target::Knob(needs as u8));
    (cx.value(needs) == 0.0 && !cx.is_moved(needs)).then_some(text)
}

/// What `to` needs to be heard, for controls where that is no single other control.
fn needs(cx: &Cx, to: Dest) -> Option<&'static str> {
    let Dest::Slot {
        slot,
        target: Target::Knob(k),
        ..
    } = to
    else {
        return None;
    };
    match (cx.engine(usize::from(slot)), usize::from(k)) {
        (Engine::Space, knob::space::DOPPLER) => Some(
            "Bends the pitch while DISTANCE moves: short bends it hard. Drag a cursor or modulate X to hear it.",
        ),
        (Engine::Chisel, knob::chisel::X_ENV) => Some(
            "The sidechain opens the bands, or pushes them down below zero. Without one, the input does.",
        ),
        (Engine::Grain, knob::grain::WINDOW) => {
            Some("The length of a grain. Shift the pitch to hear it.")
        }
        (Engine::Grain, knob::grain::DETECT) => {
            Some("Joins the grains where they fit. Shift the pitch to hear it.")
        }
        (Engine::Reson, knob::reson::ROTATE) => Some(
            "Neighbours pass their sound on. A single string swaps the sides of a stereo sound.",
        ),
        (Engine::Reson, knob::reson::TRACK) => {
            Some("Moves all strings with the pitch. MIDI waits for the first note.")
        }
        (Engine::Loris, knob::loris::MORPH) => Some(
            "From the tones of the input to those of the sidechain. Connect a sidechain to hear it.",
        ),
        (Engine::Loris, knob::loris::PARTIALS) => Some(
            "How many tones the cursors share. 32, 64 and 128 differ only when something rebuilds the sound.",
        ),
        (Engine::Tape, knob::tape::FADE) => Some(
            "Heads that you move fade instead of bending. Away from SPEED 1x it also shifts the pitch for good.",
        ),
        _ => None,
    }
}

/// A control on a line of its own: its name, and a slider with its value or the choices there
/// are.
pub fn param(ui: &mut Ui, cx: &Cx, st: &mut State, r: Rect, name_w: f32, to: Dest) {
    let was = ui.opacity();
    if waits_for(cx, to).is_some() {
        ui.multiply_opacity(0.4);
    }
    line_of(ui, cx, st, r, name_w, to);
    ui.set_opacity(was);
}

fn line_of(ui: &mut Ui, cx: &Cx, st: &mut State, r: Rect, name_w: f32, to: Dest) {
    let Some(spec) = cx.spec(to) else { return };
    let around = r.expand2(vec2(8.0, 0.0));
    let line = ui.interact(r, ui.scope_id().with(("line", to)), Sense::click());
    let body = r.with_min_x(r.left() + name_w);
    let resp = if let Map::Steps(names) = spec.map
        && names.len() <= CHOICES
    {
        let now = spec.map.step(cx.value(to));
        let mut i = now;
        options(ui, body, names, &mut i, to);
        if i != now {
            cx.write(to, i as f32 / (names.len() - 1) as f32);
            st.focus = to;
        }
        moved(
            ui,
            cx,
            body.with_max_x(body.left() + 4.0)
                .translate(vec2(-14.0, -8.0)),
            to,
        );
        line.clone()
    } else {
        fader(ui, cx, st, body, VALUE_W, to)
    };
    if line.clicked() {
        st.focus = to;
    }
    if line.double_clicked() {
        st.typed = Typed::open(cx, to, body);
    }
    if line.secondary_clicked() || resp.secondary_clicked() {
        toggle_lock(cx, to);
    }
    let is_over = st.carry.is_none() && ui.rect_contains_pointer(r);
    if is_over {
        st.info = if needs_spectral(cx, to) {
            "This mode works on the spectrum. Choose SPECTRAL on SETUP to hear it."
        } else if let Some(text) = waits_for(cx, to).or_else(|| needs(cx, to)) {
            text
        } else if can_lock(to) {
            "Double-click types a value or a formula. R makes it random, right-click locks it against RANDOM."
        } else {
            "Double-click types a value or a formula. R makes it random."
        };
        if st.typed.is_none() && ui.input(|i| i.key_pressed(egui::Key::R)) {
            let v = cx.value(to);
            cx.write(to, v + (st.rng.unit() - v) * st.amount);
            st.focus = to;
        }
    }
    let color = if st.focus == to {
        cx.skin.accent
    } else if is_over {
        cx.skin.ink
    } else {
        cx.skin.ink_2()
    };
    let at = r.left_center();
    label(ui, at, Align2::LEFT_CENTER, spec.name, Type::CAPTION, color);
    if is_locked(cx, to) {
        padlock(ui, Pos2::new(body.left() - 12.0, r.center().y), cx.skin.ink);
    }
    frame_if_hot(ui, cx, st, around, to);
    target(ui, cx, st, around, to);
}

fn padlock(ui: &Ui, at: Pos2, color: Color32) {
    let p = ui.painter();
    let body = Rect::from_center_size(at + vec2(0.0, 2.0), vec2(8.0, 6.0));
    p.rect_filled(body, CornerRadius::same(1), color);
    let bow = Rect::from_center_size(at - vec2(0.0, 2.0), vec2(5.0, 6.0));
    let line = Stroke::new(1.2_f32, color);
    p.rect_stroke(bow, CornerRadius::same(2), line, StrokeKind::Inside);
}

/// The kit's inline choices from the left of `at`, on the line of the text beside them.
pub fn options(
    ui: &mut Ui,
    at: Rect,
    names: &[&str],
    i: &mut usize,
    salt: impl std::hash::Hash + std::fmt::Debug,
) {
    ui.push_id(egui::Id::unique(("options", salt)), |ui| {
        row(ui, at.translate(vec2(0.0, -2.0)), 0.0, |ui| {
            ui.add(Segment::new(i, names).style(Type::VALUE_SM).gap(18.0));
        });
    });
}

/// A line like that of [`param`] for a parameter that nothing in the plugin moves.
pub fn setting(
    ui: &mut Ui,
    cx: &Cx,
    r: Rect,
    name_w: f32,
    p: &FloatParam,
    spec: &Spec,
    name: &str,
) {
    let ink = cx.skin.ink_2();
    label(
        ui,
        r.left_center(),
        Align2::LEFT_CENTER,
        name,
        Type::CAPTION,
        ink,
    );
    let body = r.with_min_x(r.left() + name_w);
    bound(ui, cx, body, VALUE_W, p, spec);
}

/// A slider over a parameter that nothing in the plugin moves.
fn bound(ui: &mut Ui, cx: &Cx, at: Rect, readout: f32, p: &FloatParam, spec: &Spec) -> Response {
    let mut v = p.unmodulated_normalized_value();
    let resp = slide(ui, cx, at, readout, &mut v, spec, p.name());
    if resp.drag_started() {
        cx.set.begin_set_parameter(p);
    }
    if resp.changed() {
        if resp.dragged() || resp.drag_stopped() {
            cx.set.set_parameter_normalized(p, v);
        } else {
            gesture(&cx.set, p, v);
        }
    }
    if resp.drag_stopped() {
        cx.set.end_set_parameter(p);
    }
    resp
}

/// A parameter in the header: its name, its value in a cell of `width`, and a short slider.
pub fn mini(ui: &mut Ui, cx: &Cx, p: &FloatParam, spec: &Spec, name: &str, width: f32) {
    const TRACK: f32 = 64.0;
    let name_w = zerosize_ui::tracked_width(ui.painter(), Type::CAPTION, name) + 12.0;
    let size = vec2(name_w + width + 12.0 + TRACK, Slider::HEIGHT);
    let (r, _) = ui.allocate_exact_size(size, Sense::hover());
    let ink = cx.skin.ink_2();
    label(
        ui,
        r.left_center(),
        Align2::LEFT_CENTER,
        name,
        Type::CAPTION,
        ink,
    );
    let value = spec.map.text(p.unmodulated_normalized_value());
    let end = r.left_center() + vec2(name_w + width, 0.0);
    label(
        ui,
        end,
        Align2::RIGHT_CENTER,
        &value,
        Type::VALUE_SM,
        cx.skin.ink,
    );
    bound(ui, cx, r.with_min_x(r.right() - TRACK), 0.0, p, spec);
}

fn lock_bit(to: Dest) -> Option<(usize, u16)> {
    let Dest::Slot { slot, target, .. } = to else {
        return None;
    };
    let bit = match target {
        Target::Knob(k) if k < 8 => k,
        // Projects from before the ninth knob have the next two bits.
        Target::Knob(k) => k + 2,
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
    let width = r.width() - NAME - VALUE - Slider::GAP - 32.0;
    // The kit's slider is taller than a row, and centred on it.
    let place = r.with_min_x(r.left() + NAME).expand2(vec2(0.0, 4.0));
    row(ui, place, 0.0, |ui| {
        let slider = Slider::new(&mut amount, -100..=100)
            .origin(0)
            .default(0)
            .track(width)
            .readout(VALUE)
            .format(&format)
            .id_salt(("wire", i));
        if ui.add(slider).changed() {
            shared.edit(|p| p.mods.connections[i].amount = amount as f32 / 100.0);
        }
    });
    let track = Rect::from_center_size(place.center(), vec2(place.width(), 2.0))
        .with_max_x(place.left() + width);
    rail(ui, cx, track, 0.5, (amount as f32 / 100.0 + 1.0) / 2.0);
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
    style: Type,
) -> Option<E> {
    let names = E::variants();
    let mut i = param.value().to_index() as i32;
    let before = i;
    let name = |i: i32| names[i as usize].to_owned();
    ui.add(
        Stepper::new(&mut i, 0..=names.len() as i32 - 1)
            .caption(caption)
            .format(&name)
            .style(style)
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
