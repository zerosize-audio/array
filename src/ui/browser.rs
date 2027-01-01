//! The preset in the header, and the lists to choose another from: the banks, and beside them the
//! presets of one bank. Under the banks stand the ways to a file and back.

use egui::{Align2, Color32, Key, Rect, Response, Sense, Ui, vec2};
use zerosize_ui::text::ellipsize;
use zerosize_ui::{Icon, PopupList, Type, metrics};

use super::State;
use super::control::{Cx, label};
use super::files;
use crate::presets::{BANKS, FACTORY, Factory};

const ARROW_W: f32 = 24.0;
const NAME_W: f32 = 140.0;
/// What stands under the banks.
const SAVE: &str = "SAVE FILE...";
const LOAD: &str = "LOAD FILE...";
/// Between the two lists.
const GAP: f32 = 4.0;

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

fn chooser(ui: &mut Ui, cx: &Cx, st: &mut State, at: Rect) {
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
    if resp.hovered() || st.bank.is_some() {
        st.info = own.map_or("Choose a preset from the list.", |i| FACTORY[i].about);
    }
    if resp.clicked() {
        st.bank = match st.bank {
            Some(_) => None,
            None => Some(bank_of(name).unwrap_or(0)),
        };
    }
    if let Some(bank) = st.bank {
        st.bank = lists(ui, cx, st, at, bank);
    }
}

/// The banks, and beside them the presets of `bank`. Returns the bank to show from now on, or
/// `None` once a preset is picked or the lists are left.
fn lists(ui: &mut Ui, cx: &Cx, st: &mut State, at: Rect, bank: usize) -> Option<usize> {
    let is_escaped = ui.input(|i| i.key_pressed(Key::Escape));
    let id = ui.scope_id().with("preset-lists");
    let playing = cx.patch.name.as_str();

    let mut names = BANKS.map(|b| b.name).to_vec();
    names.extend([SAVE, LOAD]);
    let banks = PopupList::new(id.with("banks"), &names)
        .current(Some(bank))
        .show(ui, at);
    if let Some(i) = banks.picked.filter(|i| *i >= BANKS.len()) {
        if st.job.is_none() {
            st.job = Some(if names[i] == SAVE {
                files::save_preset(cx.params.preset())
            } else {
                files::load_preset()
            });
        }
        return None;
    }
    let shown = banks.picked.unwrap_or(bank);

    let presets = BANKS[shown].presets;
    let names: Vec<&str> = presets.iter().map(|f| f.name).collect();
    let beside = at.translate(vec2(banks.rect.width() + GAP, 0.0));
    let list = PopupList::new(id.with(("presets", shown)), &names)
        .current(presets.iter().position(|f| f.name == playing))
        .show(ui, beside);
    if let Some(i) = list.picked {
        load(cx, &presets[i]);
    }

    // A click in one list is outside the other.
    let is_left = banks.close && list.close && banks.picked.is_none();
    (list.picked.is_none() && !is_escaped && !is_left).then_some(shown)
}
