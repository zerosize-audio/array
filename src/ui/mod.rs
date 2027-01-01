//! The editor: one fixed 1280x960 design, drawn anew every frame from the parameters, the
//! patch and what the audio thread last reported.

mod analyzer;
mod backdrop;
mod browser;
mod control;
mod files;
mod grid_view;
mod history;
mod modulation;
mod pad_2d;
mod route;
pub mod scales;
mod setup;
mod size;
mod slot_panel;
mod snaps;
mod sources;
pub mod station;

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

use egui::{Align2, Rect, Stroke, StrokeKind, Ui, pos2, vec2};
use nice_plug::context::gui::GuiContext;
use nice_plug::editor::ResizeHint;
use nice_plug::editor::dpi::PhysicalSize;
use nice_plug_egui::{
    EguiEditor, EguiEditorState, EguiNiceSettings, Frame, NiceEguiApp, RepaintNotifier, baseview,
    create_egui_editor,
};
use zerosize_ui::{Button, Chrome, Header, Neutrals, Skin, Spread, TabBar, metrics, window};

use crate::dsp::cursor::Rng;
use crate::dsp::mod_dag::{Dest, Origin, Target};
use crate::dsp::spec::Engine;
use crate::params::{ArrayParams, GAIN, UNIT};
use crate::state::Patch;
use analyzer::Analyzer;
use backdrop::Station;
use control::{Cx, Pressed, TINY, Typed, card, mini, prose};
use files::{Done, Job};
use history::History;
use modulation::Traces;
use pad_2d::Pad;
use size::Size;
use station::Shot;

/// Cards a little lighter than a blue-black ground, controls in near-white, and blue for what is
/// chosen or moves: no other instrument of the family looks like this.
pub const SKIN: Skin = Skin::from_hex(0x0E_11_1A, 0xE9_EC_F5, 0x6B_8A_FF).with_neutrals(Neutrals {
    line_hi: 0.36,
    line: 0.15,
    grid: 0.24,
    // The cards, which are raised here and not sunk.
    well: -0.055,
    ..Neutrals::DEFAULT
});
/// The same in daylight, for who chooses it on SETUP: white cards on a pale ground.
pub const LIGHT: Skin =
    Skin::from_hex(0xF3_F5_F9, 0x14_17_26, 0x2B_4F_E8).with_neutrals(Neutrals {
        line_hi: 0.34,
        line: 0.14,
        grid: 0.22,
        // As far from the ink as it goes: white.
        well: 1.0,
        ..Neutrals::DEFAULT
    });
/// The size everything is laid out for.
pub const DESIGN: (u32, u32) = (1280, 960);

/// The frames drawn by all windows so far, for the check in `examples/window.rs` that they never stop.
pub static FRAMES: AtomicU32 = AtomicU32::new(0);

const FRAME: Duration = Duration::from_millis(16);
/// How much of the station the pages cover, of 255.
const VEIL: u8 = 120;
/// The bands of the header and the tabs: this much of the ink over the ground.
const BAND: f32 = 0.045;
/// How long a message stays.
const NOTE_SECONDS: f64 = 2.5;
/// A recall that the audio thread has not confirmed by then never will be: it is not running.
const RECALL_SECONDS: f64 = 1.0;

pub const TABS: [&str; 6] = ["SOUND", "MODULATION", "XMOD", "GRID", "ANALYZER", "SETUP"];
const SOUND: usize = 0;
const MODULATION: usize = 1;
const XMOD: usize = 2;
const GRID: usize = 3;
const ANALYZER: usize = 4;

/// The user guide: docs/index.html, which .github/workflows/pages.yml publishes.
pub const GUIDE: &str = "https://zerosize-audio.github.io/array/";

/// The part of the guide about the page `tab`, and on SOUND about `engine`.
#[must_use]
pub fn guide(tab: usize, engine: Engine) -> String {
    let part = match tab {
        SOUND => engine.name(),
        _ => TABS[tab],
    };
    format!("{GUIDE}#{}", part.to_lowercase().replace('/', "-"))
}

/// What the editor remembers between frames.
struct State {
    tab: usize,
    slot: usize,
    /// The source that MODULATION shows.
    source: Origin,
    /// The control whose sources are listed.
    focus: Dest,
    /// A modulator on its way to a control, and where it may land in this frame.
    carry: Option<Origin>,
    /// It was picked up with a click: the next one puts it down.
    armed: bool,
    /// That was in this frame, whose release belongs to that click.
    picked: bool,
    /// The source under the pointer, in this frame and in the last.
    lit: Option<Origin>,
    hot: Option<Origin>,
    /// What the line at the bottom says.
    info: &'static str,
    history: History,
    /// The bank of presets that is open.
    bank: Option<usize>,
    /// Where the morph slider was left.
    morph: Option<f32>,
    targets: Vec<(Rect, Origin, Dest)>,
    typed: Option<Typed>,
    pressed: Pressed<f32>,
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
    /// The size of the window, which SETUP changes. 1 is that of the design.
    zoom: f32,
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
            source: Origin::Control(0),
            focus: Dest::slot(0, Target::Knob(0)),
            carry: None,
            armed: false,
            picked: false,
            lit: None,
            hot: None,
            info: "",
            history: History::default(),
            bank: None,
            morph: None,
            targets: Vec::new(),
            typed: None,
            pressed: Pressed::default(),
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
            zoom: 1.0,
        }
    }
}

impl State {
    fn say(&mut self, ui: &Ui, text: String) {
        self.note = Some((text, ui.input(|i| i.time) + NOTE_SECONDS));
    }
}

/// The control of `slot` to begin with: one that something moves, if there is one.
fn first(patch: &Patch, slot: usize) -> Dest {
    let here = |to: &Dest| matches!(to, Dest::Slot { slot: s, .. } if usize::from(*s) == slot);
    let mods = &patch.mods;
    let wired = mods.connections.iter().map(|c| c.to);
    wired
        .chain(mods.expressions.iter().map(|e| e.to))
        .find(here)
        .unwrap_or(Dest::slot(slot, Target::Knob(0)))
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
        self.state.focus = self.params.shared.read(|p| first(p, slot));
    }

    /// What the camera behind the page looks at.
    #[must_use]
    pub fn shot(&self) -> Shot {
        match self.state.tab {
            SOUND => Shot::sound(self.state.slot),
            MODULATION => Shot::MODULATION,
            XMOD => Shot::XMOD,
            GRID => Shot::GRID,
            ANALYZER => Shot::ANALYZER,
            _ => Shot::SETUP,
        }
    }

    /// Put on the colours of the project, before anything is drawn.
    pub fn dress(&self, ctx: &egui::Context) -> Skin {
        let is_light = self.params.shared.read(|p| p.is_light);
        let skin = if is_light { LIGHT } else { SKIN };
        if Skin::current(ctx) != skin {
            skin.install(ctx);
        }
        skin
    }

    /// Whether the page leaves nothing of what is behind it to see.
    #[must_use]
    pub fn is_opaque(&self) -> bool {
        self.state.tab == SOUND
    }

    /// Draw one frame on a [`DESIGN`]-sized area and act on its input.
    pub fn draw(&mut self, ui: &mut Ui, gui: &GuiContext) {
        let skin = self.dress(ui.ctx());
        let now = self.params.shared.telemetry();
        let patch = self.params.shared.read(Patch::clone);
        let cx = Cx {
            params: &self.params,
            set: gui.param_setter(),
            now: &now,
            patch: &patch,
            skin,
        };
        let st = &mut self.state;
        catch_up(ui, &cx, st);
        history::keys(ui, &cx, st);
        st.hot = st.lit.take();
        st.info = "";

        let screen = ui.max_rect();
        let at = |x: f32, y: f32, w: f32, h: f32| {
            Rect::from_min_size(screen.min + vec2(x, y), vec2(w, h))
        };
        let top = at(0.0, 0.0, 1280.0, metrics::HEADER_H);
        let bar = at(0.0, 960.0 - metrics::TABBAR_H, 1280.0, metrics::TABBAR_H);
        // The station stands back where there is something to read. SETUP leaves it its room.
        if matches!(st.tab, MODULATION | GRID | ANALYZER) {
            let body = Rect::from_min_max(top.left_bottom(), bar.right_top());
            let veil = control::tint(cx.skin.ground, VEIL);
            ui.painter().rect_filled(body, 0.0, veil);
        }
        for band in [top, bar] {
            ui.painter().rect_filled(band, 0.0, cx.skin.mix(BAND));
        }
        control::rule(ui, &cx, top.x_range(), top.bottom() - 0.5);
        header(&mut child(ui, top), &cx, st);
        let page = at(24.0, 76.0, 1232.0, 762.0);
        st.traces.push(&cx);
        match st.tab {
            SOUND => sound(ui, &cx, st, at(40.0, 72.0, 1200.0, 762.0)),
            MODULATION => modulation::show(ui, &cx, st, page),
            // The page belongs to all plugins of the studio, and is laid out for the kit's frame.
            XMOD => {
                card(ui, &cx, at(24.0, 68.0, 1232.0, 804.0));
                cx.params.xmod.show(ui, metrics::content_rect(screen));
            }
            GRID => grid_view::show(ui, &cx, st, page),
            ANALYZER => analyzer::show(ui, &cx, st, page),
            _ => setup::show(ui, &cx, st, page.shrink2(vec2(16.0, 8.0))),
        }
        info(ui, &cx, st, at(40.0, 842.0, 1200.0, 24.0));
        child(ui, bar).add(TabBar::new(&mut st.tab, &TABS).spread(Spread::Edges));

        // Last, because it lies over the page.
        if let Some(mut typed) = st.typed.take()
            && typed.show(ui, &cx)
        {
            st.typed = Some(typed);
        }
        control::finish_carry(ui, &cx, st);
        st.history.follow(ui, &cx);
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
            Done::Preset(p) => {
                st.history.begin(time);
                cx.params.apply(&cx.set, *p);
            }
            Done::Audio(frames, sr) => {
                cx.params.rings().resample.restore(&frames, sr as f32);
                st.say(ui, "LOADED INTO THE CAPTURE".to_owned());
            }
        }
    }
}

fn header(ui: &mut Ui, cx: &Cx, st: &mut State) {
    let p = cx.params;
    if st.tab == XMOD {
        let mut asked = None;
        Header::new("ARRAY").show(
            ui,
            |ui| p.xmod.readouts(ui),
            |ui| {
                asked = Some(question(ui));
                p.xmod.tools(ui);
            },
        );
        if let Some(button) = asked {
            help(cx, st, &button);
        }
        return;
    }
    let can = st.history.can();
    let (mut undo, mut asked) = (None, None);
    Header::new("ARRAY").show(
        ui,
        |ui| {
            browser::show(ui, cx, st);
            snaps::show(ui, cx, st);
            mini(ui, cx, &p.mix, &UNIT, "MIX", 48.0);
            mini(ui, cx, &p.gain, &GAIN, "OUT", 64.0);
        },
        |ui| {
            asked = Some(question(ui));
            for (name, forward) in [("REDO", true), ("UNDO", false)] {
                let button = ui.add_enabled(can[usize::from(forward)], Button::new(name));
                if button.clicked() {
                    undo = Some(forward);
                }
            }
        },
    );
    if let Some(button) = asked {
        help(cx, st, &button);
    }
    if let Some(forward) = undo {
        history::step(cx, st, forward);
    }
}

/// The button for the guide.
fn question(ui: &mut Ui) -> egui::Response {
    ui.add(Button::new("?").width(metrics::BUTTON_H))
}

/// Opens the guide in the browser, at what is in view, when `button` is clicked.
fn help(cx: &Cx, st: &mut State, button: &egui::Response) {
    if button.hovered() {
        st.info = "Opens the user guide in your browser, at the part about what you see.";
    }
    if button.clicked() {
        let engine = cx.params.slots[st.slot].engine.value();
        button
            .ctx
            .open_url(egui::OpenUrl::new_tab(guide(st.tab, engine)));
    }
}

/// The page on which a sound is made: its path, one slot of it, and what can move it.
fn sound(ui: &mut Ui, cx: &Cx, st: &mut State, at: Rect) {
    let part =
        |x: f32, y: f32, w: f32, h: f32| Rect::from_min_size(at.min + vec2(x, y), vec2(w, h));
    let (left, gap) = (680.0, 40.0);
    let (side, right) = (left + gap, at.width() - left - gap);
    route::show(
        ui,
        cx,
        st,
        part(0.0, 0.0, left, 62.0),
        part(side, 0.0, right, 62.0),
    );
    // The slot in view: its plane, and its controls.
    let edge = vec2(16.0, 12.0);
    for (x, w) in [(0.0, left), (side, right)] {
        card(ui, cx, part(x, 84.0, w, 512.0).expand2(edge));
    }
    pad_2d::show(ui, cx, st, part(0.0, 84.0, left, 512.0));
    slot_panel::show(ui, cx, st, part(side, 84.0, right, 512.0));
    sources::show(ui, cx, st, part(0.0, 624.0, at.width(), 134.0));
}

/// What can be done with the thing under the pointer.
fn info(ui: &Ui, cx: &Cx, st: &State, at: Rect) {
    let text = match st.carry {
        Some(_) if st.armed => "Click a control or a cursor to connect it. Escape puts it back.",
        Some(_) => "Let go over a control or a cursor. With Ctrl or Cmd it starts at 0 %.",
        None if !st.info.is_empty() => st.info,
        None if st.tab == SOUND => "Hover any control for details.",
        None => "",
    };
    prose(ui, at.left_center(), text, cx.skin.ink_3());
}

/// The passing message, over the lower edge of the page.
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
    station: Station,
    gui: Option<GuiContext>,
    repaint: RepaintNotifier,
    /// The first frame of a window asks for the size that the user chose last.
    opening: bool,
    size: Size,
}

impl NiceEguiApp for App {
    fn build(
        &mut self,
        ctx: egui::Context,
        gui: GuiContext,
        _frame: &mut Frame,
    ) -> Result<(), baseview::HandlerError> {
        zerosize_ui::install(&ctx, SKIN);
        self.station.reset();
        self.gui = Some(gui);
        self.opening = true;
        self.size.open(Instant::now());
        Ok(())
    }

    fn ui(&mut self, ui: &mut Ui, frame: &mut Frame) {
        let Some(gui) = &self.gui else { return };
        FRAMES.fetch_add(1, Ordering::Relaxed);
        let shared = &self.view.params.shared;
        let now = Instant::now();
        let real = frame.baseview_window().size();
        let logical = real.logical;
        let size = (logical.width.round() as u32, logical.height.round() as u32);
        window::apply_zoom(ui.ctx(), size, DESIGN);
        self.size.follow(now, size, real.scale_factor);
        let has_station = shared.read(|p| p.has_station);
        let wanted = self.size.wanted();
        if std::mem::take(&mut self.opening) && size != wanted {
            window::request_size(ui.ctx(), wanted);
        }
        // Not through egui: on macOS a request made while a frame is drawn is lost when the frame ends,
        // and egui makes no second one. This one waits for the window's timer.
        self.repaint.request_repaint();
        self.view.state.zoom = self.size.zoom();
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
                self.view.dress(ui.ctx());
                self.station.is_visible = has_station;
                self.station.is_covered = self.view.is_opaque();
                self.station.look(self.view.shot());
                let page = self.view.state.tab;
                zerosize_ui::chrome_with(ui, Chrome::Rules, page, &mut [&mut self.station]);
                self.view.draw(ui, gui);
                let grip = window::resize_grip(ui, size, DESIGN, 1.0);
                if let Some(size) = grip.request {
                    window::request_size(ui.ctx(), size);
                    self.size.asked(now);
                }
                if let Some(scale) = grip.settled {
                    self.size.choose(scale);
                } else if self.view.state.zoom != self.size.zoom() {
                    // SETUP changed it.
                    self.size.choose(self.view.state.zoom);
                    window::request_size(ui.ctx(), self.size.wanted());
                    self.size.asked(now);
                }
            });
    }

    fn editor_closed(&mut self) {
        self.size.close();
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
    let size = Size::load();
    let (w, h) = size.wanted();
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
    let repaint = RepaintNotifier::new();
    create_egui_editor(
        EguiEditorState::from_size(PhysicalSize::new(w, h), 1.0),
        repaint.clone(),
        settings,
        App {
            view: View::new(params),
            station: Station::default(),
            gui: None,
            repaint,
            opening: true,
            size,
        },
    )
}
