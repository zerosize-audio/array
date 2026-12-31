//! SETUP: what is set once and left alone.

use egui::{Align2, Rect, Ui, vec2};
use nice_plug::prelude::Param;
use zerosize_ui::{Button, Stepper, Type, metrics};

use super::State;
use super::control::{Cx, TINY, choice, clipped, label, outline, row};
use super::files;
use crate::dsp::Processor;
use crate::params::gesture;

const ROW: f32 = 40.0;
/// Where the explanations begin.
const NOTES: f32 = 330.0;

pub fn show(ui: &mut Ui, cx: &Cx, st: &mut State, at: Rect) {
    let p = cx.params;
    let shared = &p.shared;
    let half = (at.width() - 12.0) / 2.0;
    let left = Rect::from_min_size(at.min, vec2(half, at.height()));
    let right = left.translate(vec2(half + 12.0, 0.0));
    for side in [left, right] {
        outline(ui, side, cx.skin.line());
    }
    let line = |side: Rect, i: usize| {
        let inner = side.shrink2(vec2(18.0, 12.0));
        Rect::from_min_size(
            inner.min + vec2(0.0, ROW * i as f32),
            vec2(inner.width(), ROW),
        )
    };
    let hint = |ui: &Ui, r: Rect, text: &str| {
        let at = r.left_center() + vec2(NOTES, 0.0);
        clipped(ui, at, r.width() - NOTES, text, TINY, cx.skin.ink_3());
    };

    row(ui, line(left, 0), 0.0, |ui| {
        choice(ui, &cx.set, &p.regime, "LATENCY")
    });
    let samples = Processor::latency(p.regime.value());
    let ms = samples as f32 / shared.sample_rate() * 1000.0;
    hint(ui, line(left, 0), &format!("{samples} samples, {ms:.1} ms"));

    row(ui, line(left, 1), 0.0, |ui| {
        choice(ui, &cx.set, &p.listen, "EXTRACT")
    });
    hint(ui, line(left, 1), "What the analysis hears");

    row(ui, line(left, 2), 0.0, |ui| {
        let mut octave = p.grid_octave.value();
        let text = |v: i32| {
            p.grid_octave
                .normalized_value_to_string(p.grid_octave.preview_normalized(v), true)
        };
        let stepper = Stepper::new(&mut octave, 0..=9)
            .caption("GRID NOTES")
            .format(&text)
            .style(Type::VALUE_SM);
        if ui.add(stepper).changed() {
            gesture(&cx.set, &p.grid_octave, octave);
        }
    });
    hint(ui, line(left, 2), "16 notes from here recall cells");

    row(ui, line(left, 3), 0.0, |ui| {
        let mut percent = (cx.patch.zoom * 100.0).round() as i32;
        let text = |v: i32| format!("{v} %");
        let stepper = Stepper::new(&mut percent, 60..=250)
            .step(10)
            .default(100)
            .caption("WINDOW")
            .format(&text)
            .style(Type::VALUE_SM);
        if ui.add(stepper).changed() {
            shared.edit(|p| p.zoom = percent as f32 / 100.0);
        }
    });
    hint(ui, line(left, 3), "Or drag the lower right corner");

    let version = concat!("ARRAY ", env!("CARGO_PKG_VERSION"), "  ZEROSIZE AUDIO");
    let foot = line(left, 5).left_center();
    label(
        ui,
        foot,
        Align2::LEFT_CENTER,
        version,
        TINY,
        cx.skin.ink_3(),
    );

    let name = format!("PRESET  {}", cx.patch.name.to_uppercase());
    clipped(
        ui,
        line(right, 0).left_center(),
        half - 40.0,
        &name,
        Type::CAPTION,
        cx.skin.ink,
    );
    let buttons = line(right, 1).with_max_y(line(right, 1).top() + metrics::BUTTON_H);
    row(ui, buttons, 12.0, |ui| {
        let idle = st.job.is_none();
        if ui.add_enabled(idle, Button::new("SAVE PRESET")).clicked() {
            st.job = Some(files::save_preset(p.preset()));
        }
        if ui.add_enabled(idle, Button::new("LOAD PRESET")).clicked() {
            st.job = Some(files::load_preset());
        }
    });
    for (i, text) in [
        "Double-click a value to type it: 440 Hz, -6 dB, or = f0 + agitate1 * 0.2",
        "Pad: wheel turns the third axis, Shift is fine, Alt keeps one axis",
        "Pad: click adds, double-click removes, drag on empty space selects",
        "Right-click a knob to lock it against RND",
    ]
    .into_iter()
    .enumerate()
    {
        let at = line(right, 2).left_top() + vec2(0.0, 24.0 + 22.0 * i as f32);
        clipped(ui, at, half - 36.0, text, TINY, cx.skin.ink_3());
    }
}
