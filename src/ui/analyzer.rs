//! ANALYZER: the spectrum of what comes in and goes out, and the levels.

use egui::{Align2, CornerRadius, Pos2, Rect, Shape, Stroke, Ui, pos2, vec2};
use realfft::num_complex::Complex32;
use zerosize_ui::{Type, metrics, translucent};

use super::State;
use super::control::{Cx, TINY, label};
use super::pad_2d::under;
use crate::dsp::ring::SharedRing;
use crate::dsp::stft::{Fft, hann};
use crate::dsp::{Processor, Rings};
use crate::params::SLOT_NAMES;

const SIZE: usize = 4096;
const POINTS: usize = 256;
pub const FLOOR: f32 = -84.0;

pub struct Analyzer {
    fft: Fft,
    window: Vec<f32>,
    bins: Vec<Complex32>,
    /// Levels in dB at each point, input and output, with their fall.
    shown: [Vec<f32>; 2],
}

impl Default for Analyzer {
    fn default() -> Self {
        Self {
            fft: Fft::new(SIZE),
            window: hann(SIZE),
            bins: vec![Complex32::default(); SIZE / 2 + 1],
            shown: [const { Vec::new() }; 2].map(|_: Vec<f32>| vec![FLOOR; POINTS]),
        }
    }
}

/// The frequency of a point of a spectrum.
pub fn hz(point: f32) -> f32 {
    20.0 * 1000.0_f32.powf(point / (POINTS - 1) as f32)
}

impl Analyzer {
    /// The input's spectrum now, in dB.
    pub fn input(&mut self, rings: &Rings) -> &[f32] {
        self.update(0, &rings.main);
        &self.shown[0]
    }

    fn update(&mut self, which: usize, ring: &SharedRing) {
        let mono = (1..=SIZE).rev().map(|d| {
            let [l, r] = ring.back(d);
            0.5 * (l + r)
        });
        self.fft.forward(mono, &self.window, &mut self.bins);
        // `hann` is the square root of the window; its mean is 2 / pi.
        let full = SIZE as f32 / std::f32::consts::PI;
        let width = ring.sample_rate() / SIZE as f32;
        for (i, shown) in self.shown[which].iter_mut().enumerate() {
            let [from, to] = [-0.5, 0.5].map(|d| hz(i as f32 + d) / width);
            let last = self.bins.len() - 1;
            let level = |bin: usize| {
                let power = self.bins[bin.min(last)].norm_sqr();
                10.0 * (power / (full * full)).max(1e-12).log10()
            };
            let db = if to - from < 1.0 {
                // Low down several points share a bin: a line from one to the next, not steps.
                let at = hz(i as f32) / width;
                egui::lerp(level(at as usize)..=level(at as usize + 1), at.fract())
            } else {
                (from as usize..=to as usize)
                    .map(level)
                    .fold(FLOOR, f32::max)
            };
            *shown = db.max(*shown - 1.2).max(FLOOR);
        }
    }
}

pub fn show(ui: &mut Ui, cx: &Cx, st: &mut State, at: Rect) {
    let rings = cx.params.rings();
    st.analyzer.update(0, &rings.main);
    if !rings.resample.is_frozen() {
        st.analyzer.update(1, &rings.resample);
    }
    let skin = cx.skin;
    let plot = at.with_max_y(at.bottom() - 96.0);
    let corner = CornerRadius::same(metrics::RADIUS_LG);
    ui.painter().rect_filled(plot, corner, skin.well());
    let inner = plot.shrink2(vec2(10.0, 18.0));
    let place = |x: f32, db: f32| {
        pos2(
            egui::lerp(inner.x_range(), x),
            egui::lerp(inner.top()..=inner.bottom(), (db / FLOOR).clamp(0.0, 1.0)),
        )
    };
    let p = ui.painter().clone();
    for db in [-20.0_f32, -40.0, -60.0] {
        let y = place(0.0, db).y;
        p.hline(inner.x_range(), y, Stroke::new(1.0_f32, skin.line()));
        label(
            ui,
            pos2(inner.right() - 2.0, y - 7.0),
            Align2::RIGHT_CENTER,
            &format!("{db:.0}"),
            TINY,
            skin.ink_3(),
        );
    }
    for f in [
        50.0_f32, 100.0, 200.0, 500.0, 1000.0, 2000.0, 5000.0, 10_000.0,
    ] {
        let x = (f / 20.0).log10() / 3.0;
        let top = place(x, 0.0);
        p.vline(top.x, inner.y_range(), Stroke::new(1.0_f32, skin.line()));
        let name = if f >= 1000.0 {
            format!("{:.0}k", f / 1000.0)
        } else {
            format!("{f:.0}")
        };
        label(
            ui,
            pos2(top.x, plot.bottom() - 9.0),
            Align2::CENTER_CENTER,
            &name,
            TINY,
            skin.ink_3(),
        );
    }
    for (line, width, color) in [
        (
            &st.analyzer.shown[0],
            1.0_f32,
            translucent(skin.ink_3(), 200),
        ),
        (&st.analyzer.shown[1], 1.6, skin.accent),
    ] {
        let points: Vec<Pos2> = line
            .iter()
            .enumerate()
            .map(|(i, db)| place(i as f32 / (POINTS - 1) as f32, *db))
            .collect();
        if color == skin.accent {
            p.add(under(&points, inner.bottom(), translucent(color, 9)));
        }
        p.add(Shape::line(points, Stroke::new(width, color)));
    }
    label(
        ui,
        plot.left_top() + vec2(12.0, 10.0),
        Align2::LEFT_CENTER,
        "IN",
        TINY,
        skin.ink_3(),
    );
    label(
        ui,
        plot.left_top() + vec2(40.0, 10.0),
        Align2::LEFT_CENTER,
        "OUT",
        TINY,
        skin.accent,
    );

    levels(ui, cx, at.with_min_y(plot.bottom() + 28.0));
}

/// The three levels with their meters, the latency, and how each slot runs.
fn levels(ui: &Ui, cx: &Cx, at: Rect) {
    let skin = cx.skin;
    let w = at.width() / 7.0;
    let mut i = 0;
    let mut cell = |name: &str, value: &str, level: Option<f32>, over: bool| {
        let x = at.left() + w * i as f32;
        i += 1;
        for (y, text, style, color) in [
            (6.0, name, Type::SUBLABEL, skin.ink_2()),
            (
                30.0,
                value,
                Type::READOUT,
                if over { skin.danger } else { skin.ink },
            ),
        ] {
            let at = pos2(x, at.top() + y);
            label(ui, at, Align2::LEFT_CENTER, text, style, color);
        }
        if let Some(v) = level {
            let track = Rect::from_min_size(pos2(x, at.top() + 50.0), vec2(w - 40.0, 2.0));
            ui.painter().rect_filled(track, 0.0, skin.line());
            let lit = track.with_max_x(track.left() + track.width() * v);
            ui.painter().rect_filled(lit, 0.0, skin.ink_2());
        }
    };
    for (name, v) in ["IN", "SIDECHAIN", "OUT"].into_iter().zip(cx.now.levels) {
        let db = 20.0 * v.max(1e-6).log10();
        let text = if db < -90.0 {
            "-inf dB".to_owned()
        } else {
            format!("{db:.1} dB")
        };
        // The last 60 dB.
        let level = ((db + 60.0) / 60.0).clamp(0.0, 1.0);
        cell(name, &text, Some(level), db > 0.0);
    }
    let samples = Processor::latency(cx.params.regime.value());
    cell("LATENCY", &format!("{samples} smp"), None, false);
    for (name, view) in SLOT_NAMES.into_iter().zip(&cx.now.slots) {
        let path = match (view.on, view.spectral) {
            (false, _) => "OFF",
            (_, true) => "SPECTRAL",
            _ => "DIRECT",
        };
        cell(&format!("SLOT {name}"), path, None, false);
    }
}
