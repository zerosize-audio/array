//! What can move a control, along the lower edge of SOUND: a line for every source, with a handle
//! to carry it by and what it gives now.

use egui::{Align2, Pos2, Rect, Sense, Ui, pos2, vec2};
use zerosize_ui::Type;

use super::State;
use super::control::{Cx, fader, handle, label};
use super::modulation::{about, curve, level};
use crate::dsp::mod_dag::{Dest, MODS, Origin, control};

const LINE: f32 = 28.0;
/// From one group to the next.
const GROUP: f32 = 304.0;
const GROUP_W: f32 = 288.0;
/// From the handle to what the source gives.
const NAME_W: f32 = 40.0;

pub fn show(ui: &mut Ui, cx: &Cx, st: &mut State, at: Rect) {
    for (g, name) in ["MACRO", "AGITATE", "PEAK", "INPUT AND MIDI"]
        .into_iter()
        .enumerate()
    {
        let place = pos2(at.left() + GROUP * g as f32, at.top() + 8.0);
        let ink = cx.skin.ink_2();
        label(ui, place, Align2::LEFT_CENTER, name, Type::SUBLABEL, ink);
    }
    let line = |g: usize, i: usize, w: f32| {
        let min = at.min + vec2(GROUP * g as f32, 22.0 + LINE * i as f32);
        Rect::from_min_size(min, vec2(w, LINE))
    };
    for m in 0..MODS {
        let index = m as u8;
        let name = (m + 1).to_string();
        let r = line(0, m, GROUP_W - 24.0);
        source(
            ui,
            cx,
            st,
            r.with_max_x(r.left() + NAME_W),
            Origin::Control(index),
            &name,
        );
        let to = Dest::Control {
            index,
            param: control::VALUE as u8,
        };
        fader(ui, cx, st, r.with_min_x(r.left() + NAME_W), 52.0, to);
        for (g, from) in [(1, Origin::Agitate(index)), (2, Origin::Peak(index))] {
            let r = line(g, m, GROUP_W - 24.0);
            source(ui, cx, st, r, from, &name);
            let screen = r.with_min_x(r.left() + NAME_W).shrink2(vec2(0.0, 3.0));
            curve(ui, cx, st, screen, from, false);
        }
    }
    let w = GROUP_W / 2.0;
    for (i, from) in Origin::FEATURES.into_iter().enumerate() {
        let x = if i < MODS { 0.0 } else { w };
        let r = line(3, i % MODS, w - 16.0).translate(vec2(x, 0.0));
        source(ui, cx, st, r, from, &from.label());
        if let Some(v) = level(cx, from) {
            bar(ui, cx, pos2(r.left() + 80.0, r.center().y), r.right(), v);
        }
    }
}

/// A level as a line from `from` to `right`.
pub fn bar(ui: &Ui, cx: &Cx, from: Pos2, right: f32, v: f32) {
    let track = Rect::from_min_max(from - vec2(0.0, 1.0), pos2(right, from.y + 1.0));
    ui.painter().rect_filled(track, 0.0, cx.skin.line_hi());
    let lit = track.with_max_x(track.left() + track.width() * v.clamp(0.0, 1.0));
    ui.painter().rect_filled(lit, 0.0, cx.skin.ink);
}

/// The handle and the name of `from`. A click beside the handle opens its settings.
fn source(ui: &Ui, cx: &Cx, st: &mut State, r: Rect, from: Origin, name: &str) {
    let id = ui.scope_id().with(("source", from));
    let resp = ui.interact(r, id, Sense::click());
    if resp.hovered() {
        st.lit = Some(from);
        st.info = about(from);
    }
    if resp.clicked() {
        st.source = from;
        st.tab = super::MODULATION;
    }
    let ink = if resp.hovered() {
        cx.skin.ink
    } else {
        cx.skin.ink_2()
    };
    let at = r.left_center() + vec2(22.0, 0.0);
    label(ui, at, Align2::LEFT_CENTER, name, Type::VALUE_SM, ink);
    handle(ui, cx, st, r.left_center() + vec2(7.0, 0.0), from);
}
