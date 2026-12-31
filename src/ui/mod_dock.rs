//! The modulators: four of a kind side by side, and EXTRACT, which hears the sound.

use egui::{Align2, Rect, Sense, Ui, pos2, vec2};
use zerosize_ui::{Button, Segment, Skin, Stepper, Type, translucent};

use super::State;
use super::control::{Cx, TINY, choice, label, outline, pill, row, slider, target};
use crate::dsp::cursor::SimdLanes;
use crate::dsp::mod_dag::{AGITATE, CONTROL, Dest, MODS, Origin, PEAK, Trigger, agitate};

const KINDS: [&str; 3] = ["CONTROL", "AGITATE", "PEAK"];
const EXTRACT_W: f32 = 268.0;
const GAP: f32 = 12.0;

pub fn show(ui: &mut Ui, cx: &Cx, st: &mut State, at: Rect) {
    st.traces.push(&cx.now.controls);
    row(ui, at.with_max_y(at.top() + 26.0), 0.0, |ui| {
        ui.add(Segment::new(&mut st.kind, &KINDS));
    });
    let cards = at.with_min_y(at.top() + 32.0);
    let w = (cards.width() - EXTRACT_W - GAP * MODS as f32) / MODS as f32;
    for m in 0..MODS {
        let card = Rect::from_min_size(
            cards.min + vec2((w + GAP) * m as f32, 0.0),
            vec2(w, cards.height()),
        );
        outline(ui, card, cx.skin.line());
        let inner = card.shrink2(vec2(14.0, 10.0));
        match st.kind {
            0 => macro_card(ui, cx, st, inner, m),
            1 => agitate_card(ui, cx, st, inner, m),
            _ => peak_card(ui, cx, st, inner, m),
        }
    }
    let extract = at.with_min_x(at.right() - EXTRACT_W);
    outline(ui, extract, cx.skin.line());
    listen(ui, cx, st, extract.shrink2(vec2(14.0, 10.0)));
}

/// Where the macros were, newest last.
#[derive(Default)]
pub struct Traces([Vec<SimdLanes>; MODS]);

impl Traces {
    /// Frames kept: about three seconds.
    const KEPT: usize = 180;

    fn push(&mut self, now: &[SimdLanes; MODS]) {
        for (trace, lanes) in self.0.iter_mut().zip(now) {
            let extra = (trace.len() + 1).saturating_sub(Self::KEPT);
            trace.drain(..extra);
            trace.push(*lanes);
        }
    }
}

/// The last seconds of a macro, a line for every lane that has a value of its own.
fn history(ui: &Ui, skin: &Skin, r: Rect, trace: &[SimdLanes], poly: bool) {
    let p = ui.painter();
    for y in [r.top(), r.center().y, r.bottom()] {
        p.hline(r.x_range(), y, egui::Stroke::new(1.0_f32, skin.line()));
    }
    let lanes = if poly {
        trace.first().map_or(0, |l| l.0.len())
    } else {
        1
    };
    // The first lane last, over the others that follow it.
    for i in (0..lanes).rev() {
        let line = trace.iter().rev().enumerate().map(|(age, lanes)| {
            let x = r.right() - r.width() * age as f32 / (Traces::KEPT - 1) as f32;
            pos2(
                x,
                egui::lerp(r.bottom()..=r.top(), lanes[i].clamp(0.0, 1.0)),
            )
        });
        let color = if i == 0 {
            skin.accent
        } else {
            translucent(skin.accent, 14)
        };
        p.line(line.collect(), egui::Stroke::new(1.5_f32, color));
    }
}

/// The name, the P switch (a value of its own for every cursor), the handle and the lanes.
/// Returns whether P was clicked, and the space below.
fn head(
    ui: &mut Ui,
    cx: &Cx,
    st: &mut State,
    r: Rect,
    from: Origin,
    poly: bool,
    lanes: &SimdLanes,
) -> (bool, Rect) {
    let line = r.with_max_y(r.top() + 22.0);
    let handle = line.with_max_x(line.right() - 32.0);
    pill(ui, cx, st, handle, from, &from.label());
    let p = Rect::from_min_size(pos2(line.right() - 24.0, line.top()), vec2(24.0, 22.0));
    let resp = ui
        .interact(p, ui.scope_id().with(("poly", from)), Sense::click())
        .on_hover_text("Multiplicity: every cursor gets its own value");
    let color = if poly {
        cx.skin.accent
    } else {
        cx.skin.ink_3()
    };
    outline(
        ui,
        p,
        if poly {
            cx.skin.accent
        } else {
            cx.skin.line_hi()
        },
    );
    label(ui, p.center(), Align2::CENTER_CENTER, "P", TINY, color);
    let tall = match from {
        // Few controls, so room for a picture of its last seconds.
        Origin::Control(_) => 100.0,
        _ => 26.0,
    };
    let screen = Rect::from_min_size(line.left_bottom() + vec2(0.0, 8.0), vec2(r.width(), tall));
    if let Origin::Control(m) = from {
        history(ui, &cx.skin, screen, &st.traces.0[usize::from(m)], poly);
    } else {
        scope(ui, &cx.skin, screen, lanes, poly);
    }
    (resp.clicked(), r.with_min_y(screen.bottom() + 4.0))
}

/// The sixteen lanes as bars; one wide bar while all are the same.
fn scope(ui: &Ui, skin: &Skin, r: Rect, lanes: &SimdLanes, poly: bool) {
    let n = if poly { lanes.0.len() } else { 1 };
    let w = r.width() / n as f32;
    ui.painter().hline(
        r.x_range(),
        r.bottom(),
        egui::Stroke::new(1.0_f32, skin.line()),
    );
    // Walks run around zero, envelopes from zero up.
    let zero = if lanes.0.iter().any(|v| *v < 0.0) {
        0.5
    } else {
        0.0
    };
    for (i, v) in lanes.0[..n].iter().enumerate() {
        let y = |v: f32| egui::lerp(r.bottom()..=r.top(), v.clamp(0.0, 1.0));
        let (a, b) = (y(zero), y(if zero > 0.0 { 0.5 + v * 0.5 } else { *v }));
        let x = r.left() + w * i as f32;
        ui.painter().rect_filled(
            Rect::from_x_y_ranges(x + 1.0..=x + w - 1.0, a.min(b)..=a.max(b) + 1.0),
            0.0,
            translucent(skin.accent, 170),
        );
    }
}

fn knobs(ui: &mut Ui, cx: &Cx, st: &mut State, r: Rect, n: usize, to: impl Fn(u8) -> Dest) {
    const H: f32 = 21.0;
    for k in 0..n {
        let line = Rect::from_min_size(r.min + vec2(0.0, H * k as f32), vec2(r.width(), H));
        slider(ui, cx, st, line, 58.0, to(k as u8));
    }
}

fn macro_card(ui: &mut Ui, cx: &Cx, st: &mut State, r: Rect, m: usize) {
    let index = m as u8;
    let poly = cx.patch.mods.control_poly[m];
    let (flip, rest) = head(
        ui,
        cx,
        st,
        r,
        Origin::Control(index),
        poly,
        &cx.now.controls[m],
    );
    if flip {
        cx.params.shared.edit(|p| p.mods.control_poly[m] = !poly);
    }
    knobs(
        ui,
        cx,
        st,
        rest.translate(vec2(0.0, 6.0)),
        CONTROL.len(),
        |param| Dest::Control { index, param },
    );
}

fn agitate_card(ui: &mut Ui, cx: &Cx, st: &mut State, r: Rect, m: usize) {
    let index = m as u8;
    let a = cx.patch.mods.agitate[m];
    let (flip, rest) = head(
        ui,
        cx,
        st,
        r,
        Origin::Agitate(index),
        a.poly,
        &cx.now.agitate[m],
    );
    if flip {
        cx.params.shared.edit(|p| p.mods.agitate[m].poly = !a.poly);
    }
    knobs(ui, cx, st, rest, AGITATE.len(), |param| Dest::Agitate {
        index,
        param,
    });
    let foot = r.with_min_y(r.bottom() - 28.0);
    row(ui, foot, 8.0, |ui| {
        let run = ui.add(
            Button::new(if a.running { "RUN" } else { "HOLD" })
                .height(26.0)
                .active(a.running),
        );
        if run.clicked() {
            cx.params
                .shared
                .edit(|p| p.mods.agitate[m].running = !a.running);
        }
        let to = Dest::Agitate {
            index,
            param: agitate::RUNNING as u8,
        };
        target(ui, cx, st, run.rect, to);
    });
}

fn peak_card(ui: &mut Ui, cx: &Cx, st: &mut State, r: Rect, m: usize) {
    // Narrow, so that the trigger's source fits beside them.
    const BUTTON: f32 = 48.0;
    let index = m as u8;
    let e = cx.patch.mods.peak[m];
    let shared = &cx.params.shared;
    let (flip, rest) = head(ui, cx, st, r, Origin::Peak(index), e.poly, &cx.now.peak[m]);
    if flip {
        shared.edit(|p| p.mods.peak[m].poly = !e.poly);
    }
    knobs(ui, cx, st, rest, PEAK.len(), |param| Dest::Peak {
        index,
        param,
    });
    row(ui, r.with_min_y(r.bottom() - 28.0), 4.0, |ui| {
        let trig = Button::new("TRIG").height(26.0).width(BUTTON);
        if ui.add(trig).clicked() {
            shared.fire(m);
        }
        let label = if e.looped { "LOOP" } else { "ONCE" };
        if ui
            .add(
                Button::new(label)
                    .height(26.0)
                    .width(BUTTON)
                    .active(e.looped),
            )
            .clicked()
        {
            shared.edit(|p| p.mods.peak[m].looped = !e.looped);
        }
        let mut by = match e.trigger {
            Trigger::Manual => 0,
            Trigger::Midi => 1,
            Trigger::Flux => 2,
            Trigger::Agitate(i) => 3 + i32::from(i),
        };
        let name = |i: i32| match i {
            0 => "MAN".to_owned(),
            1 => "MIDI".to_owned(),
            2 => "FLUX".to_owned(),
            i => format!("AG{}", i - 2),
        };
        let stepper = Stepper::new(&mut by, 0..=2 + MODS as i32)
            .format(&name)
            .style(Type::VALUE_SM)
            .chevron_size(8.0)
            .list(7)
            .id_salt(("trigger", m));
        if ui.add(stepper).changed() {
            let trigger = match by {
                0 => Trigger::Manual,
                1 => Trigger::Midi,
                2 => Trigger::Flux,
                i => Trigger::Agitate(i as u8 - 3),
            };
            shared.edit(|p| p.mods.peak[m].trigger = trigger);
        }
    });
}

/// EXTRACT: what is heard, each figure with a handle, and the played note's three.
pub fn listen(ui: &mut Ui, cx: &Cx, st: &mut State, r: Rect) {
    let f = &cx.now.features;
    row(ui, r.with_max_y(r.top() + 24.0), 0.0, |ui| {
        choice(ui, &cx.set, &cx.params.listen, "EXTRACT");
    });
    let pitch = if f.confidence > 0.3 {
        format!("{:.0} Hz", f.hz)
    } else {
        "-".to_owned()
    };
    let percent = |v: f32| format!("{:.0} %", v * 100.0);
    let lines = [
        (Origin::Amp, f.amp, percent(f.amp)),
        (Origin::Flux, f.flux, percent(f.flux)),
        (Origin::F0, f.pitch(), pitch),
        (Origin::Conf, f.confidence, percent(f.confidence)),
        (Origin::Bright, f.bright, percent(f.bright)),
    ];
    let step = 31.0;
    for (i, (from, v, text)) in lines.into_iter().enumerate() {
        let line = Rect::from_min_size(
            pos2(r.left(), r.top() + 34.0 + step * i as f32),
            vec2(r.width(), 22.0),
        );
        pill(
            ui,
            cx,
            st,
            line.with_max_x(line.left() + 82.0),
            from,
            &from.label(),
        );
        let track = Rect::from_min_max(
            pos2(line.left() + 94.0, line.center().y - 1.5),
            pos2(line.right() - 58.0, line.center().y + 1.5),
        );
        ui.painter().rect_filled(track, 0.0, cx.skin.line());
        let lit = track.with_max_x(track.left() + track.width() * v.clamp(0.0, 1.0));
        let hot = from == Origin::Flux && f.onset;
        ui.painter()
            .rect_filled(lit, 0.0, if hot { cx.skin.accent } else { cx.skin.ink_2() });
        label(
            ui,
            line.right_center(),
            Align2::RIGHT_CENTER,
            &text,
            TINY,
            cx.skin.ink,
        );
    }
    let w = (r.width() - 16.0) / 3.0;
    for (i, from) in [Origin::Velocity, Origin::Pressure, Origin::Slide]
        .into_iter()
        .enumerate()
    {
        let at = Rect::from_min_size(
            pos2(r.left() + (w + 8.0) * i as f32, r.top() + 36.0 + step * 5.0),
            vec2(w, 22.0),
        );
        pill(ui, cx, st, at, from, &from.label());
    }
}
