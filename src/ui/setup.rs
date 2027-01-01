//! SETUP: what is set once and left alone.

use egui::{Align2, Rect, Ui, pos2, vec2};
use nice_plug::prelude::Enum;
use zerosize_ui::{Capsule, Stepper, Type};

use super::State;
use super::control::{Cx, label, options, prose, row, rule};
use crate::dsp::spec::LatencyRegime;
use crate::params::{SLOT_NAMES, gesture};

const ROW: f32 = 64.0;
/// Width of the names, and where the remarks begin.
const NAME_W: f32 = 160.0;
const ABOUT_X: f32 = 480.0;

pub fn show(ui: &mut Ui, cx: &Cx, st: &mut State, at: Rect) {
    let p = cx.params;
    let shared = &p.shared;
    let line = |i: usize| {
        let y = at.top() + ROW * i as f32;
        Rect::from_min_size(pos2(at.left(), y), vec2(at.width(), ROW))
    };
    let samples = p.latency();
    let ms = samples as f32 / shared.sample_rate() * 1000.0;
    let slots = SLOT_NAMES.iter().zip(&cx.now.slots);
    let spectral: Vec<&str> = slots
        .filter(|(_, s)| s.on && s.spectral)
        .map(|(name, _)| *name)
        .collect();
    let latency = if spectral.is_empty() {
        format!("{samples} samples, {ms:.1} ms. SPECTRAL lets slots work on the spectrum.")
    } else {
        let who = spectral.join(", ");
        format!("{samples} samples, {ms:.1} ms. Works on the spectrum now: {who}.")
    };
    for (i, (name, about)) in [
        ("LATENCY", latency.as_str()),
        ("WINDOW", "Or drag the lower right corner."),
        ("COLOURS", "Of the editor, in this project."),
        ("STATION", "The space station behind the pages."),
    ]
    .into_iter()
    .enumerate()
    {
        let r = line(i);
        let ink = cx.skin.ink_2();
        label(
            ui,
            r.left_center(),
            Align2::LEFT_CENTER,
            name,
            Type::CAPTION,
            ink,
        );
        prose(
            ui,
            r.left_center() + vec2(ABOUT_X, 0.0),
            about,
            cx.skin.ink_3(),
        );
        rule(ui, cx, r.x_range(), r.bottom());
    }
    let body = |i: usize| line(i).with_min_x(at.left() + NAME_W);

    let now = p.regime.value().to_index();
    let mut regime = now;
    options(
        ui,
        body(0),
        LatencyRegime::variants(),
        &mut regime,
        "latency",
    );
    if regime != now {
        gesture(&cx.set, &p.regime, LatencyRegime::from_index(regime));
    }
    row(ui, body(1), 0.0, |ui| {
        let mut percent = (st.zoom * 100.0).round() as i32;
        let text = |v: i32| format!("{v} %");
        let stepper = Stepper::new(&mut percent, 60..=250)
            .step(10)
            .default(100)
            .format(&text)
            .style(Type::VALUE_SM);
        if ui.add(stepper).changed() {
            st.zoom = percent as f32 / 100.0;
        }
    });
    let was_light = cx.patch.is_light;
    let mut look = usize::from(was_light);
    options(ui, body(2), &["DARK", "LIGHT"], &mut look, "colours");
    if (look == 1) != was_light {
        shared.edit(|p| p.is_light = look == 1);
    }
    row(ui, body(3), 0.0, |ui| {
        let mut has_station = cx.patch.has_station;
        let name = if has_station { "ON" } else { "OFF" };
        let w = Capsule::width_for(ui, "OFF");
        if ui
            .add(Capsule::new(&mut has_station, name).width(w))
            .changed()
        {
            shared.edit(|p| p.has_station = has_station);
        }
    });
    label(
        ui,
        at.left_bottom() - vec2(0.0, 12.0),
        Align2::LEFT_CENTER,
        concat!("Array ", env!("CARGO_PKG_VERSION"), " by Zerosize Audio"),
        Type::BODY,
        cx.skin.ink_3(),
    );
}
