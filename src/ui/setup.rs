//! SETUP: what is set once and left alone.

use egui::{Align2, Rect, Ui, pos2, vec2};
use zerosize_ui::{Button, Capsule, Stepper, Type, metrics};

use super::State;
use super::control::{Cx, choice, clipped, label, prose, row, rule};
use super::files;

const ROW: f32 = 84.0;

pub fn show(ui: &mut Ui, cx: &Cx, st: &mut State, at: Rect) {
    let p = cx.params;
    let shared = &p.shared;
    let half = (at.width() - 48.0) / 2.0;
    let left = at.with_max_x(at.left() + half);
    let right = at.with_min_x(at.right() - half);
    let head = |ui: &Ui, side: Rect, text: &str| {
        let y = side.top() + 12.0;
        let place = pos2(side.left(), y);
        let ink = cx.skin.ink;
        label(ui, place, Align2::LEFT_CENTER, text, Type::CAPTION, ink);
        rule(ui, cx, side.x_range(), y + 18.0);
    };
    let line = |side: Rect, i: usize| {
        let y = side.top() + 48.0 + ROW * i as f32;
        Rect::from_min_size(pos2(side.left(), y), vec2(side.width(), 30.0))
    };
    let about = |ui: &Ui, r: Rect, text: &str| {
        let at = r.left_bottom() + vec2(0.0, 10.0);
        prose(ui, at, text, cx.skin.ink_3());
    };

    head(ui, left, "SETTINGS");
    row(ui, line(left, 0), 0.0, |ui| {
        choice(ui, &cx.set, &p.regime, "LATENCY")
    });
    let samples = p.latency();
    let ms = samples as f32 / shared.sample_rate() * 1000.0;
    about(
        ui,
        line(left, 0),
        &format!("{samples} samples, {ms:.1} ms. SPECTRAL lets slots work on the spectrum."),
    );
    row(ui, line(left, 1), 0.0, |ui| {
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
    about(ui, line(left, 1), "Or drag the lower right corner.");
    row(ui, line(left, 2), 0.0, |ui| {
        let mut has_station = cx.patch.has_station;
        if ui.add(Capsule::new(&mut has_station, "STATION")).changed() {
            shared.edit(|p| p.has_station = has_station);
        }
    });
    let below = line(left, 2).translate(vec2(0.0, 8.0));
    about(ui, below, "The space station behind the pages.");

    head(ui, right, "PRESET FILE");
    clipped(
        ui,
        line(right, 0).left_center(),
        half,
        &cx.patch.name.to_uppercase(),
        Type::READOUT,
        cx.skin.ink,
    );
    let buttons = line(right, 0).translate(vec2(0.0, 48.0));
    row(
        ui,
        buttons.with_max_y(buttons.top() + metrics::BUTTON_H),
        12.0,
        |ui| {
            let idle = st.job.is_none();
            if ui.add_enabled(idle, Button::new("SAVE...")).clicked() {
                st.job = Some(files::save_preset(p.preset()));
            }
            if ui.add_enabled(idle, Button::new("LOAD...")).clicked() {
                st.job = Some(files::load_preset());
            }
        },
    );
    label(
        ui,
        at.left_bottom() - vec2(0.0, 12.0),
        Align2::LEFT_CENTER,
        concat!("Array ", env!("CARGO_PKG_VERSION"), " by Zerosize Audio"),
        Type::BODY,
        cx.skin.ink_3(),
    );
}
