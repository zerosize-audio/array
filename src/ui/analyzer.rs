//! ANALYZER: the spectrum of what comes in and goes out, and the levels.

use egui::{Align2, Pos2, Rect, Shape, Stroke, Ui, pos2, vec2};
use realfft::num_complex::Complex32;
use zerosize_ui::{Type, translucent};

use super::State;
use super::control::{Cx, TINY, label, outline};
use super::mod_dock::listen;
use crate::dsp::Processor;
use crate::dsp::ring::SharedRing;
use crate::dsp::stft::{Fft, hann};
use crate::params::SLOT_NAMES;

const SIZE: usize = 4096;
const POINTS: usize = 256;
const FLOOR: f32 = -84.0;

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

fn hz(point: f32) -> f32 {
    20.0 * 1000.0_f32.powf(point / (POINTS - 1) as f32)
}

impl Analyzer {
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
            let from = (hz(i as f32 - 0.5) / width) as usize;
            let to = (hz(i as f32 + 0.5) / width) as usize;
            let last = self.bins.len() - 1;
            let peak = self.bins[from.min(last)..=to.min(last)]
                .iter()
                .fold(0.0_f32, |m, b| m.max(b.norm_sqr()));
            let db = 10.0 * (peak / (full * full)).max(1e-12).log10();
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
    let plot = at.with_max_x(at.right() - 268.0 - 12.0 - 180.0);
    outline(ui, plot, skin.line());
    let inner = plot.shrink2(vec2(10.0, 18.0));
    let place = |x: f32, db: f32| {
        pos2(
            egui::lerp(inner.x_range(), x),
            egui::lerp(inner.top()..=inner.bottom(), (db / FLOOR).clamp(0.0, 1.0)),
        )
    };
    let p = ui.painter().clone();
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

    levels(
        ui,
        cx,
        Rect::from_min_size(
            pos2(plot.right() + 12.0, at.top()),
            vec2(168.0, at.height()),
        ),
    );
    let extract = at.with_min_x(at.right() - 268.0);
    outline(ui, extract, skin.line());
    listen(ui, cx, st, extract.shrink2(vec2(14.0, 10.0)));
}

fn levels(ui: &Ui, cx: &Cx, at: Rect) {
    let skin = cx.skin;
    outline(ui, at, skin.line());
    let r = at.shrink2(vec2(14.0, 14.0));
    let mut y = r.top() + 6.0;
    let mut line = |name: &str, value: &str, accent: bool| {
        label(
            ui,
            pos2(r.left(), y),
            Align2::LEFT_CENTER,
            name,
            TINY,
            skin.ink_2(),
        );
        let color = if accent { skin.accent } else { skin.ink };
        label(
            ui,
            pos2(r.right(), y),
            Align2::RIGHT_CENTER,
            value,
            Type::VALUE_SM,
            color,
        );
        y += 26.0;
    };
    for (name, v) in ["IN", "SIDE", "OUT"].into_iter().zip(cx.now.levels) {
        let db = 20.0 * v.max(1e-6).log10();
        let text = if db < -90.0 {
            "-inf dB".to_owned()
        } else {
            format!("{db:.1} dB")
        };
        line(name, &text, db > 0.0);
    }
    let regime = cx.params.regime.value();
    line(
        "LATENCY",
        &format!("{} smp", Processor::latency(regime)),
        false,
    );
    for (name, view) in SLOT_NAMES.into_iter().zip(&cx.now.slots) {
        let path = match (view.on, view.spectral) {
            (false, _) => "OFF",
            (_, true) => "SPECTRAL",
            _ => "DIRECT",
        };
        line(name, path, false);
    }
}
