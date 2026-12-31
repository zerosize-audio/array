//! GRID: sixteen scenes to move between, and the captured output.

use egui::{Align2, CornerRadius, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use zerosize_ui::{Button, Type, metrics, translucent};

use super::State;
use super::control::{Cx, TINY, label, outline, row, stepper};
use crate::dsp::CELLS;
use crate::dsp::scene::Scene;
use crate::params::{GLIDE, MORPH};

const CELL_W: f32 = 134.0;
const GAP: f32 = 8.0;

/// What a click on a cell does.
enum Act {
    Recall,
    Store,
    Clear,
}

/// Click, Shift-click and Alt-click on a cell, wherever it is drawn.
fn act(ui: &Ui, resp: &egui::Response, full: bool) -> Option<Act> {
    let (shift, alt) = ui.input(|i| (i.modifiers.shift, i.modifiers.alt));
    resp.clicked().then_some(match (alt, shift || !full) {
        (true, _) => Act::Clear,
        (_, true) => Act::Store,
        _ => Act::Recall,
    })
}

fn perform(ui: &Ui, cx: &Cx, st: &mut State, cell: usize, act: &Act) {
    let shared = &cx.params.shared;
    match act {
        Act::Recall => {
            if let Some(scene) = cx.patch.grid[cell].as_deref() {
                // In this order: a block that sees the parameters has seen the recall.
                shared.recall(cell);
                st.own_recalls.push(ui.input(|i| i.time));
                adopt(cx, st, scene);
            }
        }
        Act::Store => {
            let scene = Box::new(cx.scene());
            shared.edit(|p| p.grid[cell] = Some(scene));
            st.say(ui, format!("STORED IN {}", cell + 1));
        }
        Act::Clear => shared.edit(|p| p.grid[cell] = None),
    }
}

/// Make the host's parameters and the pad show `scene`, which the audio thread plays already.
pub fn adopt(cx: &Cx, st: &mut State, scene: &Scene) {
    cx.params.shared.edit(|p| {
        p.banks = scene.slots.map(|s| s.bank);
        p.swap = scene.slots.map(|s| s.swap);
    });
    cx.params.apply_scene(&cx.set, scene);
    st.pad.forget();
}

/// One cell in `r`. `detail` adds what it holds.
pub fn cell(ui: &mut Ui, cx: &Cx, st: &mut State, r: Rect, i: usize, detail: bool) {
    let scene = cx.patch.grid[i].as_deref();
    let resp = ui
        .interact(r, ui.scope_id().with(("cell", i)), Sense::click())
        .on_hover_text("Click recalls or fills an empty cell. Shift stores, Alt clears.");
    let current = cx.now.cell == Some(i as u8) && scene.is_some();
    let skin = cx.skin;
    let border = match (current, resp.hovered(), scene.is_some()) {
        (true, ..) => skin.accent,
        (_, true, _) => skin.ink,
        (_, _, true) => skin.line_hi(),
        _ => skin.line(),
    };
    let p = ui.painter();
    if current && let Some(t) = cx.now.progress {
        let done = r.with_max_x(r.left() + r.width() * t.clamp(0.0, 1.0));
        p.rect_filled(
            done,
            CornerRadius::same(metrics::RADIUS_MD),
            translucent(skin.accent, 50),
        );
    }
    p.rect_stroke(
        r,
        CornerRadius::same(metrics::RADIUS_MD),
        Stroke::new(1.0_f32, border),
        StrokeKind::Inside,
    );
    let number = (i + 1).to_string();
    let ink = match (current, scene.is_some()) {
        (true, _) => skin.accent,
        (_, true) => skin.ink,
        _ => skin.ink_off(),
    };
    if detail {
        label(
            ui,
            r.left_top() + vec2(10.0, 14.0),
            Align2::LEFT_CENTER,
            &number,
            Type::VALUE_SM,
            ink,
        );
        if let Some(s) = scene {
            let names = s
                .slots
                .map(|s| if s.on { &s.engine.name()[..3] } else { "-" });
            label(
                ui,
                r.right_top() + vec2(-10.0, 14.0),
                Align2::RIGHT_CENTER,
                &names.join(" "),
                TINY,
                skin.ink_2(),
            );
            // The first slot's cursors, as a picture to know the cell by.
            for (k, s) in s.slots.iter().enumerate() {
                let third = r.width() / 3.0;
                let area = Rect::from_min_size(
                    pos2(r.left() + third * k as f32, r.top() + 24.0),
                    vec2(third, r.height() - 28.0),
                )
                .shrink(4.0);
                for c in 0..s.count() {
                    let at = pos2(
                        egui::lerp(area.x_range(), s.bank.x[c]),
                        egui::lerp(area.bottom()..=area.top(), s.bank.y[c]),
                    );
                    ui.painter().circle_filled(at, 1.4, ink);
                }
            }
        }
    } else {
        label(
            ui,
            r.center(),
            Align2::CENTER_CENTER,
            &number,
            Type::VALUE_SM,
            ink,
        );
    }
    if let Some(a) = act(ui, &resp, scene.is_some()) {
        perform(ui, cx, st, i, &a);
    }
}

pub fn show(ui: &mut Ui, cx: &Cx, st: &mut State, at: Rect) {
    let h = (at.height() - 3.0 * GAP) / 4.0;
    for i in 0..CELLS {
        let r = Rect::from_min_size(
            at.min + vec2((CELL_W + GAP) * (i % 4) as f32, (h + GAP) * (i / 4) as f32),
            vec2(CELL_W, h),
        );
        cell(ui, cx, st, r, i, true);
    }
    let right = at.with_min_x(at.left() + 4.0 * (CELL_W + GAP) + 28.0);
    row(ui, right.with_max_y(right.top() + 30.0), 32.0, |ui| {
        stepper(ui, &cx.set, &cx.params.morph, &MORPH, "MORPH");
        stepper(ui, &cx.set, &cx.params.glide, &GLIDE, "GLIDE");
    });
    let line = right.top() + 46.0;
    for (i, text) in [
        "Click a cell to go there, an empty one to fill it. Shift stores, Alt clears.",
        "The same route and engines morph. Others crossfade over the glide time.",
        "A frozen capture plays in slots set to RESAMPLE, and is saved with the project.",
    ]
    .into_iter()
    .enumerate()
    {
        let p = pos2(right.left(), line + 16.0 * i as f32);
        label(ui, p, Align2::LEFT_CENTER, text, TINY, cx.skin.ink_3());
    }
    capture(ui, cx, st, right.with_min_y(right.top() + 104.0));
}

/// The output ring: its waveform, and the ways out of it and into it.
fn capture(ui: &mut Ui, cx: &Cx, st: &mut State, at: Rect) {
    let ring = &cx.params.rings().resample;
    let frozen = ring.is_frozen();
    let filled = ring.filled();
    let seconds = filled as f32 / ring.sample_rate();
    let state = if frozen { "FROZEN" } else { "LISTENING" };
    let title = format!("CAPTURE  {state}  {seconds:.1} s");
    let color = if frozen {
        cx.skin.accent
    } else {
        cx.skin.ink_2()
    };
    label(
        ui,
        at.left_top() + vec2(0.0, 6.0),
        Align2::LEFT_CENTER,
        &title,
        Type::CAPTION,
        color,
    );
    let wave = Rect::from_min_max(
        at.min + vec2(0.0, 20.0),
        pos2(at.right(), at.bottom() - metrics::BUTTON_H - 12.0),
    );
    outline(ui, wave, cx.skin.line());
    let columns = (wave.width() / 2.0) as usize - 2;
    let all = ring.capacity();
    for c in 0..columns {
        // The newest sound is on the right.
        let from = (columns - c) * all / columns;
        let step = (all / columns / 24).max(1);
        let peak = (0..24)
            .map(|k| ring.back(from.saturating_sub(k * step)))
            .fold(0.0_f32, |m, [l, r]| m.max(l.abs()).max(r.abs()));
        let h = (peak.min(1.0) * wave.height() * 0.45).max(0.5);
        let x = wave.left() + 3.0 + c as f32 * 2.0;
        let mid = wave.center().y;
        let ink = if frozen {
            cx.skin.ink_2()
        } else {
            cx.skin.line_hi()
        };
        ui.painter()
            .vline(x, mid - h..=mid + h, Stroke::new(1.0_f32, ink));
    }
    row(
        ui,
        at.with_min_y(at.bottom() - metrics::BUTTON_H),
        12.0,
        |ui| {
            let label = if frozen { "RELEASE" } else { "FREEZE" };
            if ui.add(Button::new(label).active(frozen)).clicked() {
                cx.params.shared.set_capture(!frozen);
            }
            let idle = st.job.is_none();
            if ui
                .add_enabled(idle && filled > 0, Button::new("EXPORT WAV"))
                .clicked()
            {
                st.job = Some(super::files::export(ring));
            }
            if ui.add_enabled(idle, Button::new("LOAD WAV")).clicked() {
                st.job = Some(super::files::import());
            }
        },
    );
}
