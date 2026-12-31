//! The editor: one fixed 1280x960 design, drawn anew every frame from the parameters, the
//! patch and what the audio thread last reported.

mod analyzer;
mod control;
mod files;
mod grid_view;
mod mod_dock;
mod pad_2d;
pub mod scales;
mod setup;
mod slot_panel;

use std::sync::Arc;
use std::time::Duration;

use egui::{Align2, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};
use nice_plug::context::gui::GuiContext;
use nice_plug::editor::ResizeHint;
use nice_plug::editor::dpi::PhysicalSize;
use nice_plug_egui::{
    EguiEditor, EguiEditorState, EguiNiceSettings, Frame, NiceEguiApp, RepaintNotifier, baseview,
    create_egui_editor,
};
use zerosize_ui::{Capsule, Header, Skin, Spread, Stepper, TabBar, Type, metrics, window};

use crate::dsp::cursor::Rng;
use crate::dsp::mod_dag::{Dest, MODS, Origin, Target, control as macros};
use crate::dsp::scene::SLOTS;
use crate::dsp::spec::Topology;
use crate::params::{ArrayParams, GAIN, GLIDE, SLOT_NAMES, UNIT, gesture};
use crate::presets::FACTORY;
use crate::state::Patch;
use analyzer::Analyzer;
use control::{Cx, TINY, Typed, choice, label, mini, pill, row, stepper};
use files::{Done, Job};
use mod_dock::Traces;
use pad_2d::Pad;

/// Pine and rose: no other instrument of the family looks like this.
pub const SKIN: Skin = Skin::from_hex(0x0B_2E_2B, 0xE9_F5_EF, 0xFF_6F_B5).with_danger(0xFF_B0_7A);
/// The size everything is laid out for.
pub const DESIGN: (u32, u32) = (1280, 960);

const FRAME: Duration = Duration::from_millis(16);
/// How long a message stays.
const NOTE_SECONDS: f64 = 2.5;
/// A recall that the audio thread has not confirmed by then never will be: it is not running.
const RECALL_SECONDS: f64 = 1.0;

pub const TABS: [&str; 4] = ["MOD", "GRID", "ANALYZER", "SETUP"];

/// What the editor remembers between frames.
struct State {
    tab: usize,
    slot: usize,
    /// The modulator kind in the dock.
    kind: usize,
    /// The control the inspector shows.
    focus: Dest,
    /// A modulator on its way to a control, and where it may land in this frame.
    carry: Option<Origin>,
    targets: Vec<(Rect, Origin, Dest)>,
    typed: Option<Typed>,
    pad: Pad,
    traces: Traces,
    /// How far RND goes.
    amount: f32,
    rng: Rng,
    analyzer: Analyzer,
    job: Option<Job>,
    note: Option<(String, f64)>,
    /// When cells were recalled here, until the audio thread confirms.
    own_recalls: Vec<f64>,
    recalls: u32,
    loads: u32,
}

impl Default for State {
    fn default() -> Self {
        // Any seed but the same one for every instance.
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(1, |d| d.subsec_nanos());
        Self {
            tab: 0,
            slot: 0,
            kind: 0,
            focus: Dest::slot(0, Target::Knob(0)),
            carry: None,
            targets: Vec::new(),
            typed: None,
            pad: Pad::default(),
            traces: Traces::default(),
            amount: 0.5,
            rng: Rng::new(seed),
            analyzer: Analyzer::default(),
            job: None,
            note: None,
            own_recalls: Vec::new(),
            recalls: 0,
            loads: 0,
        }
    }
}

impl State {
    fn say(&mut self, ui: &Ui, text: String) {
        self.note = Some((text, ui.input(|i| i.time) + NOTE_SECONDS));
    }
}

/// The page, apart from the window it is in.
pub struct View {
    params: Arc<ArrayParams>,
    state: State,
}

impl View {
    #[must_use]
    pub fn new(params: Arc<ArrayParams>) -> Self {
        Self {
            params,
            state: State::default(),
        }
    }

    /// Open the page at `tab`, an index of [`TABS`], with `slot` in view.
    pub fn open(&mut self, tab: usize, slot: usize) {
        self.state.tab = tab;
        self.state.slot = slot;
        self.state.focus = Dest::slot(slot, Target::Knob(0));
    }

    /// Draw one frame on a [`DESIGN`]-sized area and act on its input.
    pub fn draw(&mut self, ui: &mut Ui, gui: &GuiContext) {
        let now = self.params.shared.telemetry();
        let patch = self.params.shared.read(Patch::clone);
        let cx = Cx {
            params: &self.params,
            set: gui.param_setter(),
            now: &now,
            patch: &patch,
            skin: SKIN,
        };
        let st = &mut self.state;
        catch_up(ui, &cx, st);

        let screen = ui.max_rect();
        let at = |x: f32, y: f32, w: f32, h: f32| {
            Rect::from_min_size(screen.min + vec2(x, y), vec2(w, h))
        };
        header(
            &mut child(ui, at(10.0, 10.0, 1260.0, metrics::HEADER_H)),
            &cx,
            st,
        );
        strip(ui, &cx, st, at(40.0, 76.0, 1200.0, metrics::BUTTON_H));
        pad_2d::show(ui, &cx, st, at(40.0, 124.0, 600.0, 444.0));
        slot_panel::show(ui, &cx, st, at(664.0, 124.0, 576.0, 444.0));
        let dock = at(40.0, 584.0, 1200.0, 286.0);
        match st.tab {
            0 => mod_dock::show(ui, &cx, st, dock),
            1 => grid_view::show(ui, &cx, st, dock),
            2 => analyzer::show(ui, &cx, st, dock),
            _ => setup::show(ui, &cx, st, dock),
        }
        let bar = at(10.0, 960.0 - metrics::TABBAR_H, 1260.0, metrics::TABBAR_H);
        child(ui, bar).add(TabBar::new(&mut st.tab, &TABS).spread(Spread::Cells));

        // Last, because it lies over the page.
        if let Some(mut typed) = st.typed.take()
            && typed.show(ui, &cx)
        {
            st.typed = Some(typed);
        }
        control::finish_carry(ui, &cx, st);
        note(ui, &cx, st);
    }
}

fn child(ui: &mut Ui, rect: Rect) -> Ui {
    ui.new_child(egui::UiBuilder::new().max_rect(rect))
}

/// Follow what happened outside the editor since the last frame.
fn catch_up(ui: &Ui, cx: &Cx, st: &mut State) {
    let time = ui.input(|i| i.time);
    let loads = cx.params.shared.loads();
    if loads != st.loads {
        st.loads = loads;
        st.pad.forget();
        st.typed = None;
    }
    st.own_recalls.retain(|t| time - t < RECALL_SECONDS);
    if cx.now.recalls != st.recalls {
        st.recalls = cx.now.recalls;
        // The host's parameters still hold the scene before a recall that came as a note.
        if st.own_recalls.is_empty()
            && let Some(cell) = cx.now.cell
            && let Some(scene) = cx.patch.grid[usize::from(cell)].as_deref()
        {
            grid_view::adopt(cx, st, scene);
        }
        st.own_recalls.clear();
    }
    if let Some(done) = st.job.as_mut().and_then(Job::poll) {
        st.job = None;
        match done {
            Done::Nothing => {}
            Done::Say(text) => st.say(ui, text),
            Done::Preset(p) => cx.params.apply(&cx.set, *p),
            Done::Audio(frames, sr) => {
                cx.params.rings().resample.restore(&frames, sr as f32);
                st.say(ui, "LOADED INTO THE CAPTURE".to_owned());
            }
        }
    }
}

fn header(ui: &mut Ui, cx: &Cx, st: &mut State) {
    let p = cx.params;
    Header::new("ARRAY").show(
        ui,
        |ui| {
            ui.spacing_mut().item_spacing.x = 26.0;
            presets(ui, cx);
            row_of_snaps(ui, cx, st);
            stepper(ui, &cx.set, &p.glide, &GLIDE, "GLIDE");
            stepper(ui, &cx.set, &p.mix, &UNIT, "MIX");
            stepper(ui, &cx.set, &p.gain, &GAIN, "OUT");
        },
        |ui| {
            let mut frozen = p.rings().resample.is_frozen();
            let capture = ui
                .add(Capsule::new(&mut frozen, "CAPTURE"))
                .on_hover_text("Freeze the last 30 s of output, to resample and to save");
            if capture.changed() {
                p.shared.set_capture(frozen);
            }
        },
    );
}

fn presets(ui: &mut Ui, cx: &Cx) {
    let own = FACTORY.iter().position(|(n, _)| *n == cx.patch.name);
    // A sound that is not in the menu goes before it.
    let mut i = own.map_or(-1, |i| i as i32);
    let first = i.min(0);
    let name = |i: i32| match usize::try_from(i) {
        Ok(i) => FACTORY[i].0.to_owned(),
        Err(_) => cx.patch.name.to_uppercase(),
    };
    let stepper = Stepper::new(&mut i, first..=FACTORY.len() as i32 - 1)
        .caption("PRESET")
        .format(&name)
        .style(Type::VALUE_SM)
        .list(FACTORY.len() + 1);
    if ui.add(stepper).changed()
        && let Ok(i) = usize::try_from(i)
    {
        cx.params.apply(&cx.set, FACTORY[i].1());
    }
}

/// The first four cells of GRID, at hand on every page.
fn row_of_snaps(ui: &mut Ui, cx: &Cx, st: &mut State) {
    const SIDE: f32 = 28.0;
    let (r, _) = ui.allocate_exact_size(vec2(4.0 * SIDE + 3.0 * 6.0, SIDE), Sense::hover());
    for i in 0..4 {
        let min = r.min + vec2((SIDE + 6.0) * i as f32, 0.0);
        let r = Rect::from_min_size(min, vec2(SIDE, SIDE));
        grid_view::cell(ui, cx, st, r, i, false);
    }
}

/// The route, the slots and the macros.
fn strip(ui: &mut Ui, cx: &Cx, st: &mut State, at: Rect) {
    let p = cx.params;
    row(ui, at, 20.0, |ui| {
        choice(ui, &cx.set, &p.topology, "TOPO");
        if p.topology.value() == Topology::FeedbackLoop {
            stepper(ui, &cx.set, &p.feedback, &UNIT, "LOOP");
        }
    });
    let tab_w = 134.0;
    let left = at.left() + 392.0;
    for s in 0..SLOTS {
        let r = Rect::from_min_size(
            pos2(left + (tab_w + 8.0) * s as f32, at.top()),
            vec2(tab_w, at.height()),
        );
        slot_tab(ui, cx, st, r, s);
    }
    let mut x = left + (tab_w + 8.0) * SLOTS as f32 + 20.0;
    let w = (at.right() - x) / MODS as f32;
    for m in 0..MODS {
        let index = m as u8;
        let to = Dest::Control {
            index,
            param: macros::VALUE as u8,
        };
        mini(ui, cx, st, pos2(x + 12.0, at.center().y), to);
        let handle = Rect::from_center_size(pos2(x + 56.0, at.center().y), vec2(50.0, 22.0));
        pill(
            ui,
            cx,
            st,
            handle,
            Origin::Control(index),
            &format!("M{}", m + 1),
        );
        x += w;
    }
}

fn slot_tab(ui: &mut Ui, cx: &Cx, st: &mut State, r: Rect, s: usize) {
    let resp = ui.interact(r, ui.scope_id().with(("slot", s)), Sense::click());
    if resp.clicked() && st.slot != s {
        st.slot = s;
        st.focus = Dest::slot(s, Target::Knob(0));
    }
    let on = cx.params.slots[s].on.value();
    let shown = st.slot == s;
    let border = match (shown, resp.hovered()) {
        (true, _) => cx.skin.accent,
        (_, true) => cx.skin.ink,
        _ => cx.skin.line_hi(),
    };
    ui.painter().rect_stroke(
        r,
        egui::CornerRadius::same(metrics::RADIUS_LG),
        Stroke::new(1.0_f32, border),
        StrokeKind::Inside,
    );
    let led = pos2(r.left() + 14.0, r.center().y);
    let lit = if on {
        cx.skin.accent
    } else {
        cx.skin.ink_off()
    };
    ui.painter().circle_filled(led, 3.5, lit);
    // The lamp switches the slot; the rest shows it.
    let lamp = Rect::from_center_size(led, vec2(24.0, r.height()));
    if ui
        .interact(lamp, ui.scope_id().with(("lamp", s)), Sense::click())
        .clicked()
    {
        gesture(&cx.set, &cx.params.slots[s].on, !on);
    }
    let text = format!("{} {}", SLOT_NAMES[s], cx.engine(s).name());
    let color = match (shown, on) {
        (true, _) => cx.skin.ink,
        (_, true) => cx.skin.ink_2(),
        _ => cx.skin.ink_3(),
    };
    label(
        ui,
        pos2(led.x + 14.0, r.center().y),
        Align2::LEFT_CENTER,
        &text,
        Type::VALUE_SM,
        color,
    );
}

/// The passing message, over the lower edge of the dock.
fn note(ui: &Ui, cx: &Cx, st: &mut State) {
    let time = ui.input(|i| i.time);
    st.note.take_if(|(_, until)| *until < time);
    let Some((text, _)) = &st.note else { return };
    let layer = egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("array-note"));
    let p = ui.ctx().layer_painter(layer);
    let w = zerosize_ui::tracked_width(&p, TINY, text) + 32.0;
    let center = pos2(
        ui.max_rect().center().x,
        ui.max_rect().bottom() - metrics::TABBAR_H - 14.0,
    );
    let r = Rect::from_center_size(center, vec2(w, 26.0));
    p.rect(
        r,
        egui::CornerRadius::same(u8::MAX),
        cx.skin.press(),
        Stroke::new(1.0_f32, cx.skin.accent),
        StrokeKind::Inside,
    );
    zerosize_ui::paint_tracked(&p, center, Align2::CENTER_CENTER, text, TINY, cx.skin.ink);
}

/// The page in the host's window.
pub struct App {
    view: View,
    gui: Option<GuiContext>,
    /// The first frame of a window asks for the size of the project.
    opening: bool,
}

impl NiceEguiApp for App {
    fn build(
        &mut self,
        ctx: egui::Context,
        gui: GuiContext,
        _frame: &mut Frame,
    ) -> Result<(), baseview::HandlerError> {
        zerosize_ui::install(&ctx, SKIN);
        self.gui = Some(gui);
        self.opening = true;
        Ok(())
    }

    fn ui(&mut self, ui: &mut Ui, frame: &mut Frame) {
        let Some(gui) = &self.gui else { return };
        let shared = &self.view.params.shared;
        let logical = frame.baseview_window().size().logical;
        let size = (logical.width.round() as u32, logical.height.round() as u32);
        window::apply_zoom(ui.ctx(), size, DESIGN);
        let zoom = shared.read(|p| p.zoom);
        let wanted = window::scaled_size(DESIGN, zoom);
        if std::mem::take(&mut self.opening) && size != wanted {
            window::request_size(ui.ctx(), wanted);
        }
        ui.ctx().request_repaint_after(FRAME);
        let setup_zoom = zoom;
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
                zerosize_ui::faceplate(ui);
                self.view.draw(ui, gui);
                let grip = window::resize_grip(ui, size, DESIGN, 1.0);
                if let Some(size) = grip.request {
                    window::request_size(ui.ctx(), size);
                }
                let shared = &self.view.params.shared;
                if let Some(scale) = grip.settled {
                    shared.edit(|p| p.zoom = scale);
                } else {
                    // SETUP changed it.
                    let zoom = shared.read(|p| p.zoom);
                    if zoom != setup_zoom {
                        window::request_size(ui.ctx(), window::scaled_size(DESIGN, zoom));
                    }
                }
            });
    }

    fn editor_closed(&mut self) {
        // A dialog, a drag and an open field belong to the window.
        self.gui = None;
        self.view.state.job = None;
        self.view.state.carry = None;
        self.view.state.typed = None;
    }
}

/// The editor of a plugin with `params`.
#[must_use]
pub fn editor(params: Arc<ArrayParams>) -> Option<EguiEditor<App>> {
    let (w, h) = window::scaled_size(DESIGN, params.shared.read(|p| p.zoom));
    let hint = ResizeHint {
        preserve_aspect_ratio: true,
        aspect_ratio_width: DESIGN.0,
        aspect_ratio_height: DESIGN.1,
        ..ResizeHint::RESIZABLE
    };
    let mut settings = EguiNiceSettings::default().with_resize_hint(hint);
    // egui does its own gamma. Asking for an sRGB framebuffer changes nothing on screen, and the
    // window does not open where the driver has none.
    settings.graphics.gl_config.srgb = false;
    create_egui_editor(
        EguiEditorState::from_size(PhysicalSize::new(w, h), 1.0),
        RepaintNotifier::new(),
        settings,
        App {
            view: View::new(params),
            gui: None,
            opening: true,
        },
    )
}
