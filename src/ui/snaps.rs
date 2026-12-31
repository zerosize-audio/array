//! The first four cells of GRID, at hand on every page, over a slider that morphs by hand from
//! one to the next.

use egui::{Rect, Sense, Stroke, Ui, vec2};

use super::State;
use super::control::Cx;
use super::grid_view::{self, adopt};
use crate::dsp::scene::{Scene, blend};
use crate::dsp::spec::LatencyRegime;

const SNAPS: usize = 4;
const CELL: egui::Vec2 = vec2(34.0, 24.0);
const GAP: f32 = 6.0;
const TRACK_H: f32 = 16.0;

pub fn show(ui: &mut Ui, cx: &Cx, st: &mut State) {
    let w = (CELL.x + GAP) * SNAPS as f32 - GAP;
    let (r, _) = ui.allocate_exact_size(vec2(w, CELL.y + TRACK_H + 2.0), Sense::hover());
    for i in 0..SNAPS {
        let min = r.min + vec2((CELL.x + GAP) * i as f32, 0.0);
        grid_view::cell(ui, cx, st, Rect::from_min_size(min, CELL), i, false);
    }
    morph(ui, cx, st, r.with_min_y(r.bottom() - TRACK_H));
}

/// The slider under the cells: at the middle of one it is that scene, between two both.
fn morph(ui: &Ui, cx: &Cx, st: &mut State, at: Rect) {
    let grid = &cx.patch.grid;
    let full: Vec<usize> = (0..SNAPS).filter(|i| grid[*i].is_some()).collect();
    let can = full.len() > 1;
    let sense = if can {
        Sense::click_and_drag()
    } else {
        Sense::hover()
    };
    let resp = ui.interact(at, ui.scope_id().with("morph"), sense);
    if resp.hovered() || resp.dragged() {
        st.info = if can {
            "Drag to morph by hand from one snapshot to the next."
        } else {
            "Store two snapshots to morph between them here: click an empty number."
        };
    }
    let track = at.shrink2(vec2(CELL.x / 2.0, 0.0));
    let y = at.center().y;
    let skin = cx.skin;
    let p = ui.painter();
    let ink = if can { skin.line_hi() } else { skin.line() };
    p.hline(track.x_range(), y, Stroke::new(1.0_f32, ink));
    let place = |i: f32| egui::lerp(track.x_range(), i / (SNAPS - 1) as f32);
    for i in &full {
        let ink = Stroke::new(1.0_f32, skin.ink_3());
        p.vline(place(*i as f32), y - 3.0..=y + 3.0, ink);
    }
    if can
        && (resp.dragged() || resp.clicked())
        && let Some(to) = resp.interact_pointer_pos()
    {
        let v = egui::remap_clamp(to.x, track.x_range(), 0.0..=(SNAPS - 1) as f32);
        st.morph = Some(v);
        // The stored ones on both sides, however far away.
        let below = full.iter().rfind(|i| **i as f32 <= v).unwrap_or(&full[0]);
        let last = full.last().unwrap_or(&full[0]);
        let above = full.iter().find(|i| **i as f32 >= v).unwrap_or(last);
        if let (Some(a), Some(b)) = (&grid[*below], &grid[*above]) {
            let t = if below == above {
                0.0
            } else {
                (v - *below as f32) / (*above - *below) as f32
            };
            adopt(cx, st, &between(a, b, t));
        }
    }
    let Some(v) = st.morph.filter(|_| can) else {
        return;
    };
    let ink = if resp.dragged() || resp.hovered() {
        skin.accent
    } else {
        skin.ink
    };
    p.circle_filled(egui::pos2(place(v), y), 5.0, ink);
}

/// The scene `t` of the way from `a` to `b`. Scenes that are built differently change over in
/// the middle.
fn between(a: &Scene, b: &Scene, t: f32) -> Scene {
    let near = if t < 0.5 { a } else { b };
    // The regime is the same for both, so any will do.
    let built = |s: &Scene| s.structure(LatencyRegime::Spectral);
    if built(a) != built(b) {
        return *near;
    }
    let mut out = blend(a, b, t).0;
    for (slot, near) in out.slots.iter_mut().zip(&near.slots) {
        slot.bank.active_count = near.bank.active_count;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::spec::Engine;

    #[test]
    fn scenes_meet_in_the_middle_or_change_over_there() {
        let a = Scene::default();
        let mut b = a;
        b.slots[0].bank.x[0] = a.slots[0].bank.x[0] + 0.2;
        b.slots[0].bank.active_count = 5;
        let mid = between(&a, &b, 0.25);
        let moved = mid.slots[0].bank.x[0] - a.slots[0].bank.x[0];
        assert!((moved - 0.05).abs() < 1e-5);
        assert_eq!(mid.slots[0].bank.active_count, a.slots[0].bank.active_count);
        assert_eq!(between(&a, &b, 0.75).slots[0].bank.active_count, 5);
        b.slots[0].engine = Engine::ALL
            .into_iter()
            .find(|e| *e != a.slots[0].engine)
            .expect("several engines");
        assert_eq!(between(&a, &b, 0.4), a);
        assert_eq!(between(&a, &b, 0.6), b);
    }
}
