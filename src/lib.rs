//! ARRAY: a polyadic multi-cursor resynthesis, waveguide and spectral processor.
//!
//! One binary holds two plugins. `ArrayFx` is an audio effect; `ArrayMidiFx` is the same effect
//! with a note input, for hosts that only send notes to plugins that ask for them.

pub mod dsp;
pub mod params;
pub mod presets;
pub mod shared;
pub mod state;
pub mod ui;
pub mod xmod;

use std::marker::PhantomData;
use std::sync::Arc;

use nice_plug::prelude::*;

use dsp::{Event, Live, Processor};
use params::ArrayParams;
use shared::Shared;
use triple_buffer::Input;
use xmod::{CHUNK, Rack, Wiring};
use zerosize_xmod::{Clock, Format, LateInput, LateValue, Later, Note};

/// Events that can wait for their time, and notes that can begin together.
const EVENTS: usize = 4096;
const CHORD: usize = 128;
/// Editor updates per second.
const TELEMETRY_HZ: f32 = 90.0;
/// The slide controller of MPE.
const CC_SLIDE: u8 = 74;
/// Semitones of a full pitch bend: the default of MIDI, and that of MPE's member channels.
const BEND: f32 = 2.0;
const MPE_BEND: f32 = 48.0;

/// What sets the two plugins apart.
pub trait Kind: Send + 'static {
    const NAME: &'static str;
    const CLAP_ID: &'static str;
    const VST3_ID: [u8; 16];
    const MIDI: MidiConfig;
    const CLAP_FEATURES: &'static [ClapFeature];
}

pub struct Fx;
pub struct MidiFx;

impl Kind for Fx {
    const NAME: &'static str = "Array";
    const CLAP_ID: &'static str = "com.zerosize-audio.array";
    const VST3_ID: [u8; 16] = *b"ZerosizeArrayFx1";
    const MIDI: MidiConfig = MidiConfig::None;
    const CLAP_FEATURES: &'static [ClapFeature] = &[
        ClapFeature::AudioEffect,
        ClapFeature::Stereo,
        ClapFeature::Filter,
        ClapFeature::Delay,
        ClapFeature::MultiEffects,
    ];
}

impl Kind for MidiFx {
    const NAME: &'static str = "Array MIDI";
    const CLAP_ID: &'static str = "com.zerosize-audio.array-midi";
    const VST3_ID: [u8; 16] = *b"ZerosizeArrayMi1";
    const MIDI: MidiConfig = MidiConfig::MidiCCs;
    const CLAP_FEATURES: &'static [ClapFeature] = Fx::CLAP_FEATURES;
}

pub type ArrayFx = Array<Fx>;
pub type ArrayMidiFx = Array<MidiFx>;

pub struct Array<K> {
    params: Arc<ArrayParams>,
    telemetry: Input<dsp::Telemetry>,
    rack: Rack,
    wiring: Wiring,
    late: Late,
    /// What the host was told.
    latency: u32,
    /// Frames until the next telemetry.
    until_report: usize,
    report_every: usize,
    kind: PhantomData<K>,
}

/// -100 dB: a sidechain that stays below it has nothing on it.
const SILENT: f32 = 1e-5;

/// The host's input on its way to the processor. It waits for those that modulate us, or passes
/// straight through if nobody does.
struct Late {
    /// Frames since the plugin was made.
    now: u64,
    live: LateValue<Live>,
    events: Later<Event>,
    main: LateInput,
    side: LateInput,
    /// Whether the sidechain ever made a sound. Hosts send silence where nothing is connected, and
    /// until then it counts as that. A pause later on is part of the sound.
    side_heard: bool,
    /// The notes that begin with a chunk.
    notes: Vec<Note>,
}

impl Late {
    fn new() -> Self {
        Self {
            now: 0,
            live: LateValue::new(),
            events: Later::new(EVENTS),
            main: LateInput::new(),
            side: LateInput::new(),
            side_heard: false,
            notes: Vec::with_capacity(CHORD),
        }
    }

    fn clear(&mut self) {
        self.events.clear();
        self.main.clear();
        self.side.clear();
    }

    /// Whether anything seems to be connected to the sidechain, which goes on with `side`.
    fn has_side(&mut self, side: &[[f32; 2]]) -> bool {
        self.side_heard |= side.iter().flatten().any(|v| v.abs() > SILENT);
        self.side_heard
    }

    /// Give `event` to `rack`, and note it if it is a key.
    fn deliver(&mut self, rack: &mut Rack, event: Event) {
        let (frame, channel) = (0, 0);
        let note = match event {
            Event::NoteOn { note, velocity } if rack.live.cell_of(note).is_none() => {
                Some(Note::On {
                    frame,
                    key: note,
                    channel,
                    velocity,
                })
            }
            Event::NoteOff(key) => Some(Note::Off {
                frame,
                key,
                channel,
            }),
            _ => None,
        };
        if let Some(note) = note.filter(|_| self.notes.len() < CHORD) {
            self.notes.push(note);
        }
        if let Some(processor) = &mut rack.processor {
            processor.event(event, rack.live.grid_note);
        }
    }
}

impl<K> Default for Array<K> {
    fn default() -> Self {
        let (shared, ends) = Shared::new();
        Self {
            params: Arc::new(ArrayParams::new(Arc::new(shared))),
            telemetry: ends.telemetry,
            rack: Rack::new(ends.patch),
            wiring: Wiring::default(),
            late: Late::new(),
            latency: 0,
            until_report: 0,
            report_every: 512,
            kind: PhantomData,
        }
    }
}

impl<K> Array<K> {
    pub fn array_params(&self) -> &Arc<ArrayParams> {
        &self.params
    }
}

/// A host's note event as ours.
fn event<S>(e: &NoteEvent<S>) -> Option<Event> {
    Some(match *e {
        NoteEvent::NoteOn { key, velocity, .. } => Event::NoteOn {
            note: key.number_or_middle_c(),
            velocity,
        },
        NoteEvent::NoteOff { key, .. } | NoteEvent::Choke { key, .. } => {
            Event::NoteOff(key.number()?)
        }
        NoteEvent::PolyTuning { tuning, .. } => Event::Tuning(tuning),
        NoteEvent::MidiPitchBend { channel, value, .. } => {
            // Channel 1 is the MPE manager's, and the only one of a plain keyboard.
            let range = if channel == 0 { BEND } else { MPE_BEND };
            Event::Tuning((value * 2.0 - 1.0) * range)
        }
        NoteEvent::PolyPressure { pressure, .. }
        | NoteEvent::MidiChannelPressure { pressure, .. } => Event::Pressure(pressure),
        NoteEvent::PolyBrightness { brightness, .. } => Event::Slide(brightness),
        NoteEvent::MidiCC { cc, value, .. } if cc == CC_SLIDE => Event::Slide(value),
        _ => return None,
    })
}

const STEREO: NonZeroU32 = new_nonzero_u32(2);

impl<K: Kind> Plugin for Array<K> {
    const NAME: &'static str = K::NAME;
    const VENDOR: &'static str = "Zerosize Audio";
    const URL: &'static str = "https://github.com/zerosize-audio/array";
    const EMAIL: &'static str = "";
    const VERSION: &'static str = env!("CARGO_PKG_VERSION");

    const AUDIO_IO_LAYOUTS: &'static [AudioIOLayout] = &[
        AudioIOLayout {
            main_input_channels: Some(STEREO),
            main_output_channels: Some(STEREO),
            aux_input_ports: &[STEREO],
            names: PortNames {
                layout: Some("Stereo with sidechain"),
                aux_inputs: &["Sidechain"],
                ..PortNames::const_default()
            },
            ..AudioIOLayout::const_default()
        },
        AudioIOLayout {
            main_input_channels: Some(STEREO),
            main_output_channels: Some(STEREO),
            names: PortNames {
                layout: Some("Stereo"),
                ..PortNames::const_default()
            },
            ..AudioIOLayout::const_default()
        },
    ];
    const MIDI_INPUT: MidiConfig = K::MIDI;

    type Editor = nice_plug_egui::EguiEditor<ui::App>;
    type SysExMessage = ();
    type BackgroundTask = ();

    fn params(&self) -> Arc<dyn Params> {
        self.params.clone()
    }

    fn filter_state(state: &mut PluginState) {
        params::complete(&mut state.params);
    }

    fn editor(&mut self, _executor: AsyncExecutor<Self>) -> Option<Self::Editor> {
        ui::editor(self.params.clone())
    }

    fn activate(
        &mut self,
        _layout: &AudioIOLayout,
        config: &BufferConfig,
        context: &mut impl ActivateContext<Self>,
    ) -> bool {
        let sr = config.sample_rate;
        self.params.shared.prepare(sr);
        self.rack.processor = Some(Box::new(Processor::new(sr, self.params.rings().clone())));
        self.report_every = (sr / TELEMETRY_HZ) as usize;
        let format = Format {
            host_rate: sr.into(),
            engine_rate: sr.into(),
            host_buffer: config.max_buffer_size.max(1) as usize,
            engine_buffer: CHUNK,
        };
        let seat = &self.params.xmod;
        let offline = config.process_mode == ProcessMode::Offline;
        seat.prepare(xmod::studio, format, offline);
        seat.follow(&mut self.wiring);
        if let Some(engine) = &mut self.wiring.engine {
            engine.prepare(format);
            engine.set_offline(offline);
        }
        self.latency =
            Processor::latency(self.params.regime.value(), sr) as u32 + self.wiring.wait.frames();
        context.set_latency_samples(self.latency);
        true
    }

    fn reset(&mut self) {
        if let Some(p) = &mut self.rack.processor {
            p.reset();
        }
        self.late.clear();
    }

    fn deactivate(&mut self) {
        self.rack.processor = None;
    }

    fn process(
        &mut self,
        buffer: &mut Buffer,
        aux: &mut AuxiliaryBuffers,
        context: &mut impl ProcessContext<Self>,
    ) -> ProcessStatus {
        let Self {
            params,
            rack,
            wiring,
            late,
            ..
        } = self;
        let Some(processor) = &mut rack.processor else {
            return ProcessStatus::Error("not activated");
        };
        // The recall first: the editor writes a recalled cell to the parameters after it, so a
        // block that sees those has seen the recall.
        let shared = &params.shared;
        if let Some(cell) = shared.take_recall() {
            processor.event(Event::Recall(cell), None);
        }
        for m in 0..dsp::mod_dag::MODS {
            if shared.take_fire(m) {
                processor.event(Event::Fire(m), None);
            }
        }
        params.xmod.follow(wiring);
        // One value for the whole buffer.
        let wait = wiring.wait.frames();
        let live = params.live(rack.patch.read());
        rack.live = late.live.next(late.now, live, wait);
        let latency =
            Processor::latency(rack.live.regime, params.shared.sample_rate()) as u32 + wait;
        if latency != self.latency {
            self.latency = latency;
            context.set_latency_samples(latency);
        }

        let frames = buffer.samples();
        let main = buffer.as_slice();
        let [left, right] = main else {
            return ProcessStatus::Error("needs stereo");
        };
        let mut side = aux.inputs.first_mut().map(Buffer::as_slice);
        while let Some(e) = context.next_event() {
            if let Some(event) = event(&e) {
                let due = late.now + u64::from(e.timing()) + u64::from(wait);
                if let Err(event) = late.events.push(due, event) {
                    // Too many to hold back. Early is better than a key that hangs.
                    late.deliver(rack, event);
                }
            }
        }
        let clock = clock(context.transport(), wait);
        let end_of_buffer = late.now + frames as u64;
        let mut next = late.events.pop_before(end_of_buffer);
        let mut at = 0;
        while at < frames {
            let mut end = (at + CHUNK).min(frames);
            while let Some((due, e)) = next {
                let when = due.saturating_sub(late.now) as usize;
                if when > at {
                    end = end.min(when);
                    break;
                }
                late.deliver(rack, e);
                next = late.events.pop_before(end_of_buffer);
            }
            for (i, x) in (at..end).zip(&mut rack.main) {
                *x = late.main.next([left[i], right[i]], wait);
            }
            rack.side = side.as_deref_mut().and_then(|side| {
                let [l, r] = side else { return None };
                let mut chunk = [[0.0; 2]; CHUNK];
                for (i, x) in (at..end).zip(&mut chunk) {
                    *x = late.side.next([l[i], r[i]], wait);
                }
                late.has_side(&chunk).then_some(chunk)
            });
            let out = [&mut left[at..end], &mut right[at..end]];
            if let Some(engine) = &mut wiring.engine {
                let passed = if clock.playing { at as f64 } else { 0.0 };
                let clock = Clock {
                    song: clock.song + passed,
                    ..clock
                };
                let macros = rack
                    .live
                    .play
                    .controls
                    .map(|k| k[dsp::mod_dag::control::VALUE]);
                engine.render(rack, clock, &late.notes, macros, out);
            } else {
                rack.play(out, &mut ());
            }
            late.notes.clear();
            at = end;
        }
        late.now = end_of_buffer;

        if self.until_report <= frames {
            if let Some(processor) = &rack.processor {
                processor.report(self.telemetry.input_buffer_mut());
            }
            self.telemetry.publish();
            self.until_report = self.report_every;
        } else {
            self.until_report -= frames;
        }
        // A held RESON, a frozen grain or an AGITATE sounds without input.
        ProcessStatus::KeepAlive
    }
}

/// Where the song is for input that comes `wait` frames late.
fn clock(transport: &Transport, wait: u32) -> Clock {
    let song = transport.pos_samples().filter(|_| transport.playing);
    Clock {
        song: song.map_or(0.0, |s| s as f64 - f64::from(wait)),
        playing: song.is_some(),
        tempo: transport.tempo.unwrap_or(120.0),
    }
}

impl<K: Kind> ClapPlugin for Array<K> {
    const CLAP_ID: &'static str = K::CLAP_ID;
    const CLAP_DESCRIPTION: Option<&'static str> =
        Some("Polyadic multi-cursor resynthesis, waveguide and spectral processor");
    const CLAP_MANUAL_URL: Option<&'static str> = None;
    const CLAP_SUPPORT_URL: Option<&'static str> = None;
    const CLAP_FEATURES: &'static [ClapFeature] = K::CLAP_FEATURES;
}

impl<K: Kind> Vst3Plugin for Array<K> {
    const VST3_CLASS_ID: [u8; 16] = K::VST3_ID;
    const VST3_SUBCATEGORIES: &'static [Vst3SubCategory] = &[
        Vst3SubCategory::Fx,
        Vst3SubCategory::Filter,
        Vst3SubCategory::Delay,
        Vst3SubCategory::Stereo,
    ];
}

nice_export_clap!(ArrayFx, ArrayMidiFx);
nice_export_vst3!(ArrayFx, ArrayMidiFx);

/// The Audio Unit entry point, which wraps the CLAP one.
#[cfg(target_os = "macos")]
mod audio_unit {
    clap_wrapper::export_auv2!();
}
