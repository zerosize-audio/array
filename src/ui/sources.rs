//! What can move a control, along the lower edge of SOUND: the macros with their knobs, and a
//! chip for every other source. A chip is dragged onto a control, or clicked to set it up.

use egui::{Align2, Rect, Ui, pos2, vec2};
use zerosize_ui::Type;

use super::State;
use super::control::{Chip, Cx, chip, knob_small, label};
use super::modulation::level;
use crate::dsp::mod_dag::{Dest, MODS, Origin, control};

const CHIP_H: f32 = 28.0;
const MACRO_W: f32 = 96.0;

pub fn show(ui: &mut Ui, cx: &Cx, st: &mut State, at: Rect) {
    for m in 0..MODS {
        let index = m as u8;
        let cell = Rect::from_min_size(
            pos2(at.left() + MACRO_W * m as f32, at.top()),
            vec2(MACRO_W - 12.0, at.height()),
        );
        let to = Dest::Control {
            index,
            param: control::VALUE as u8,
        };
        knob_small(ui, cx, st, cell, to);
        let name = cell.with_min_y(cell.bottom() - CHIP_H);
        source(ui, cx, st, name, Origin::Control(index), None);
    }

    let number = |i: usize| (i + 1).to_string();
    let agitate: Vec<_> = (0..MODS)
        .map(|i| (Origin::Agitate(i as u8), number(i)))
        .collect();
    let peak: Vec<_> = (0..MODS)
        .map(|i| (Origin::Peak(i as u8), number(i)))
        .collect();
    let named = |of: &[Origin]| of.iter().map(|o| (*o, o.label())).collect::<Vec<_>>();
    let (heard, played) = Origin::FEATURES.split_at(5);
    let left = at.left() + MACRO_W * MODS as f32 + 36.0;
    let middle = left + 324.0;
    let groups = [
        (left, 0, "AGITATE", agitate, 48.0),
        (left, 1, "PEAK", peak, 48.0),
        (middle, 0, "INPUT", named(heard), 72.0),
        (middle, 1, "MIDI", named(played), 72.0),
    ];
    for (x, line, name, chips, w) in groups {
        let y = at.top() + 22.0 + 52.0 * line as f32;
        label(
            ui,
            pos2(x, y),
            Align2::LEFT_CENTER,
            name,
            Type::SUBLABEL,
            cx.skin.ink_2(),
        );
        let names = if x > left { 66.0 } else { 86.0 };
        for (i, (from, text)) in chips.into_iter().enumerate() {
            let min = pos2(x + names + (w + 6.0) * i as f32, y - CHIP_H / 2.0);
            let r = Rect::from_min_size(min, vec2(w, CHIP_H));
            source(ui, cx, st, r, from, Some(&text));
        }
    }
}

fn source(ui: &mut Ui, cx: &Cx, st: &mut State, r: Rect, from: Origin, text: Option<&str>) {
    let own = from.label();
    let look = Chip {
        text: text.unwrap_or(&own),
        level: level(cx, from),
    };
    if chip(ui, cx, st, r, from, &look) {
        st.source = from;
        st.tab = super::MODULATION;
    }
}
