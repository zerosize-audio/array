//! GRID: sixteen scenes to move between, and the captured output.

use egui::{Align2, CornerRadius, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use nice_plug::prelude::Param;
use zerosize_ui::{Button, Stepper, Type, metrics};

use super::State;
use super::control::{Cx, TINY, card, label, prose, row, rule, setting, tint};
use crate::dsp::CELLS;
use crate::dsp::scene::Scene;
use crate::params::{GLIDE, MORPH, gesture};

const GAP: f32 = 10.0;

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
    let resp = ui.interact(r, ui.scope_id().with(("cell", i)), Sense::click());
    if resp.hovered() {
        st.info = if scene.is_some() {
            "Click to go there. Shift-click stores the sound over it, Alt-click empties it."
        } else {
            "Click to store the sound here."
        };
    }
    let current = cx.now.cell == Some(i as u8) && scene.is_some();
    let skin = cx.skin;
    // As it was stored, or changed since.
    let same = current && scene.is_some_and(|s| *s == cx.scene());
    let border = match (same, resp.hovered(), scene.is_some()) {
        (true, ..) => skin.accent,
        (_, true, _) => skin.ink,
        (_, _, true) => skin.line_hi(),
        _ => skin.line(),
    };
    let p = ui.painter();
    let corner = CornerRadius::same(metrics::RADIUS_MD);
    p.rect_filled(r, corner, skin.well());
    if current && let Some(t) = cx.now.progress {
        let done = r.with_max_x(r.left() + r.width() * t.clamp(0.0, 1.0));
        p.rect_filled(
            done,
            CornerRadius::same(metrics::RADIUS_MD),
            tint(skin.accent, 50),
        );
    }
    p.rect_stroke(
        r,
        CornerRadius::same(metrics::RADIUS_MD),
        Stroke::new(1.0_f32, border),
        StrokeKind::Inside,
    );
    let number = (i + 1).to_string();
    let ink = match (same, scene.is_some()) {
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
        // Every slot as a picture of its cursors, to know the cell by.
        for (k, s) in scene.iter().flat_map(|s| s.slots.iter().enumerate()) {
            let third = (r.width() - 12.0) / 3.0;
            let area = Rect::from_min_max(
                pos2(r.left() + 6.0 + third * k as f32, r.top() + 30.0),
                pos2(r.left() + 6.0 + third * (k + 1) as f32, r.bottom() - 28.0),
            );
            let name = if s.on {
                // SPACE/FOLD is too long here.
                s.engine.name().split('/').next().unwrap_or_default()
            } else {
                "OFF"
            };
            label(
                ui,
                pos2(area.center().x, r.bottom() - 14.0),
                Align2::CENTER_CENTER,
                name,
                TINY,
                if s.on { skin.ink_2() } else { skin.ink_3() },
            );
            if !s.on {
                continue;
            }
            let area = area.shrink(6.0);
            for c in 0..s.count() {
                let at = pos2(
                    egui::lerp(area.x_range(), s.bank.x[c]),
                    egui::lerp(area.bottom()..=area.top(), s.bank.y[c]),
                );
                ui.painter().circle_filled(at, 2.0, ink);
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
    let left = at.with_max_x(at.left() + 640.0);
    let size = (left.size() - vec2(3.0, 3.0) * GAP) / 4.0;
    for i in 0..CELLS {
        let step = (size + vec2(GAP, GAP)) * vec2((i % 4) as f32, (i / 4) as f32);
        let r = Rect::from_min_size(at.min + step, size);
        cell(ui, cx, st, r, i, true);
    }
    let right = at.with_min_x(left.right() + 16.0);
    card(ui, cx, right);
    let right = right.shrink2(vec2(16.0, 12.0));
    let line = |i: usize| {
        let y = right.top() + 32.0 * i as f32;
        Rect::from_min_size(pos2(right.left(), y), vec2(right.width(), 32.0))
    };
    let p = cx.params;
    setting(ui, cx, line(0), 132.0, &p.morph, &MORPH, "MORPH");
    setting(ui, cx, line(1), 132.0, &p.glide, &GLIDE, "CROSSFADE");
    let at = line(2).left_center();
    let ink = cx.skin.ink_2();
    label(
        ui,
        at,
        Align2::LEFT_CENTER,
        "NOTES FROM",
        Type::CAPTION,
        ink,
    );
    row(ui, line(2).with_min_x(at.x + 128.0), 0.0, |ui| {
        octave(ui, cx);
    });
    for (i, text) in [
        "How long it takes between cells with the same route and engines.",
        "How long it takes between cells that are built differently.",
        "Sixteen MIDI notes from here up go to the cells.",
    ]
    .into_iter()
    .enumerate()
    {
        if ui.rect_contains_pointer(line(i)) {
            st.info = text;
        }
    }
    let y = line(3).top() + 16.0;
    rule(ui, cx, right.x_range(), y);
    capture(ui, cx, st, right.with_min_y(y + 24.0));
}

fn octave(ui: &mut Ui, cx: &Cx) {
    let p = &cx.params.grid_octave;
    let mut octave = p.value();
    let text = |v: i32| p.normalized_value_to_string(p.preview_normalized(v), true);
    let stepper = Stepper::new(&mut octave, 0..=9)
        .format(&text)
        .style(Type::VALUE_SM)
        .list(10);
    if ui.add(stepper).changed() {
        gesture(&cx.set, p, octave);
    }
}

/// The output ring: its waveform, and the ways out of it and into it.
fn capture(ui: &mut Ui, cx: &Cx, st: &mut State, at: Rect) {
    let ring = &cx.params.rings().resample;
    let frozen = ring.is_frozen();
    let filled = ring.filled();
    let seconds = filled as f32 / ring.sample_rate();
    let state = if frozen { "FROZEN" } else { "LISTENING" };
    let title = format!("CAPTURE   {state}   {seconds:.1} s");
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
    let below = at.left_top() + vec2(0.0, 34.0);
    let text = "The last 30 seconds of output, for slots that hear RESAMPLE.";
    prose(ui, below, text, cx.skin.ink_3());
    let wave = Rect::from_min_max(
        at.min + vec2(0.0, 58.0),
        pos2(at.right(), at.bottom() - metrics::BUTTON_H - 20.0),
    );
    let corner = CornerRadius::same(metrics::RADIUS_LG);
    ui.painter().rect_filled(wave, corner, cx.skin.well());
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
