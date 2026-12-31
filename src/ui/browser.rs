//! The preset in the header, and the list to choose another from: banks on the left, the presets
//! of one bank with what they do on the right. It stays open while presets are tried.

use egui::{Align2, Color32, Rect, Response, Sense, Ui, pos2, vec2};
use zerosize_ui::text::ellipsize;
use zerosize_ui::{Icon, Popover, Type, metrics};

use super::State;
use super::control::{Cx, clipped, label, prose};
use crate::presets::{BANKS, FACTORY, Factory};

const ARROW_W: f32 = 24.0;
const NAME_W: f32 = 140.0;
const ROW_H: f32 = 32.0;
const BANK_W: f32 = 150.0;
const LIST_NAME_W: f32 = 170.0;
/// Between the header and the list.
const GAP: f32 = 12.0;

pub fn show(ui: &mut Ui, cx: &Cx, st: &mut State) {
    let size = vec2(3.0 * ARROW_W + NAME_W, metrics::ROW_H);
    let (at, _) = ui.allocate_exact_size(size, Sense::hover());
    chooser(ui, cx, st, at);
}

fn load(cx: &Cx, factory: &Factory) {
    cx.params.apply(&cx.set, factory.make());
}

/// The bank of the preset that plays.
fn bank_of(name: &str) -> Option<usize> {
    let has = |presets: &[Factory]| presets.iter().any(|f| f.name == name);
    BANKS.iter().position(|b| has(b.presets))
}

fn hot(cx: &Cx, resp: &Response) -> Color32 {
    if resp.hovered() {
        cx.skin.ink
    } else {
        cx.skin.ink_2()
    }
}

fn chooser(ui: &Ui, cx: &Cx, st: &mut State, at: Rect) {
    let name = cx.patch.name.as_str();
    let own = FACTORY.iter().position(|f| f.name == name);
    let id = ui.scope_id().with("presets");
    let cell =
        |from: f32, w: f32| Rect::from_min_size(at.min + vec2(from, 0.0), vec2(w, at.height()));
    for (icon, x, way) in [
        (Icon::Left, 0.0, FACTORY.len() - 1),
        (Icon::Right, ARROW_W + NAME_W, 1),
    ] {
        let cell = cell(x, ARROW_W);
        let resp = ui.interact(cell, id.with(way), Sense::click());
        icon.paint(ui.painter(), cell.center(), hot(cx, &resp));
        if resp.hovered() {
            st.info = "The preset before this one, or the next.";
        }
        if resp.clicked() {
            // From a sound of the user's own, both lead into the menu.
            let to = own.map_or(0, |i| (i + way) % FACTORY.len());
            load(cx, FACTORY[to]);
        }
    }
    let middle = cell(ARROW_W, NAME_W);
    let mark = cell(2.0 * ARROW_W + NAME_W, ARROW_W);
    // One target: the arrow between them lies on top.
    let resp = ui
        .interact(middle, id.with("open"), Sense::click())
        .union(ui.interact(mark, id.with("mark"), Sense::click()));
    let short = ellipsize(ui.painter(), Type::VALUE_SM, &name.to_uppercase(), NAME_W);
    label(
        ui,
        middle.center(),
        Align2::CENTER_CENTER,
        &short,
        Type::VALUE_SM,
        cx.skin.ink,
    );
    Icon::Down.paint(ui.painter(), mark.center(), hot(cx, &resp));
    if resp.hovered() {
        st.info = own.map_or("Choose a preset from the list.", |i| FACTORY[i].about);
    }
    if resp.clicked() {
        st.bank = match st.bank {
            Some(_) => None,
            None => Some(bank_of(name).unwrap_or(0)),
        };
    }
    let Some(bank) = st.bank else {
        return;
    };
    let below = pos2(at.left(), at.bottom() + GAP);
    let list = Popover::new("PRESETS").show(ui.ctx(), below, |ui| list(ui, cx, bank));
    let pressed = ui.input(|i| {
        i.pointer
            .primary_pressed()
            .then(|| i.pointer.interact_pos())
    });
    let is_outside = pressed
        .flatten()
        .is_some_and(|p| !list.rect.contains(p) && !at.contains(p));
    st.bank = (!list.close && !is_outside).then_some(list.inner);
}

/// Returns the bank to show from now on.
fn list(ui: &mut Ui, cx: &Cx, bank: usize) -> usize {
    let size = vec2(ui.available_width(), ROW_H * BANKS.len() as f32);
    let (at, _) = ui.allocate_exact_size(size, Sense::hover());
    let id = ui.scope_id();
    let row = |x: f32, w: f32, i: usize| {
        let min = at.min + vec2(x, ROW_H * i as f32);
        Rect::from_min_size(min, vec2(w, ROW_H))
    };
    let mark = |at: Rect| {
        let bar = Rect::from_center_size(at.left_center(), vec2(2.0, ROW_H - 14.0));
        ui.painter().rect_filled(bar, 0.0, cx.skin.accent);
    };
    let mut shown = bank;
    for (i, bank) in BANKS.iter().enumerate() {
        let at = row(0.0, BANK_W, i);
        let resp = ui.interact(at, id.with(("bank", i)), Sense::click());
        if resp.clicked() {
            shown = i;
        }
        let ink = if i == shown {
            mark(at);
            cx.skin.ink
        } else {
            hot(cx, &resp)
        };
        let from = at.left_center() + vec2(12.0, 0.0);
        label(ui, from, Align2::LEFT_CENTER, bank.name, Type::CAPTION, ink);
    }
    let left = BANK_W + 24.0;
    let line = egui::Stroke::new(1.0_f32, cx.skin.line());
    ui.painter()
        .vline(at.left() + left - 12.0, at.y_range(), line);
    for (i, factory) in BANKS[shown].presets.iter().enumerate() {
        let at = row(left, at.width() - left, i);
        let resp = ui.interact(at, id.with(("preset", i)), Sense::click());
        if resp.clicked() {
            load(cx, factory);
        }
        if resp.hovered() {
            ui.painter().rect_filled(at, 0.0, cx.skin.mix(0.06));
        }
        if factory.name == cx.patch.name {
            mark(at);
        }
        let from = at.left_center() + vec2(12.0, 0.0);
        clipped(
            ui,
            from,
            LIST_NAME_W,
            factory.name,
            Type::VALUE_SM,
            cx.skin.ink,
        );
        prose(
            ui,
            from + vec2(LIST_NAME_W, 0.0),
            factory.about,
            cx.skin.ink_2(),
        );
    }
    shown
}
