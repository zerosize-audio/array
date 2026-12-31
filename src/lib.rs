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

use std::marker::PhantomData;
use std::sync::Arc;

use nice_plug::prelude::*;

use dsp::engines::Stereo;
use dsp::spec::LatencyRegime;
use dsp::{Event, Processor};
use params::ArrayParams;
use shared::{AudioEnds, Shared};

/// Frames converted at a time between the host's planar buffers and ours.
const CHUNK: usize = 64;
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
    ends: AudioEnds,
    processor: Option<Box<Processor>>,
    regime: LatencyRegime,
    /// Frames until the next telemetry.
    until_report: usize,
    report_every: usize,
    kind: PhantomData<K>,
}

impl<K> Default for Array<K> {
    fn default() -> Self {
        let (shared, ends) = Shared::new();
        Self {
            params: Arc::new(ArrayParams::new(Arc::new(shared))),
            ends,
            processor: None,
            regime: LatencyRegime::Realtime,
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
        self.processor = Some(Box::new(Processor::new(sr, self.params.rings().clone())));
        self.report_every = (sr / TELEMETRY_HZ) as usize;
        self.regime = self.params.regime.value();
        context.set_latency_samples(Processor::latency(self.regime) as u32);
        true
    }

    fn reset(&mut self) {
        if let Some(p) = &mut self.processor {
            p.reset();
        }
    }

    fn deactivate(&mut self) {
        self.processor = None;
    }

    fn process(
        &mut self,
        buffer: &mut Buffer,
        aux: &mut AuxiliaryBuffers,
        context: &mut impl ProcessContext<Self>,
    ) -> ProcessStatus {
        let Some(processor) = &mut self.processor else {
            return ProcessStatus::Error("not activated");
        };
        // The recall first: the editor writes a recalled cell to the parameters after it, so a
        // block that sees those has seen the recall.
        let shared = &self.params.shared;
        if let Some(cell) = shared.take_recall() {
            processor.event(Event::Recall(cell), None);
        }
        for m in 0..dsp::mod_dag::MODS {
            if shared.take_fire(m) {
                processor.event(Event::Fire(m), None);
            }
        }
        let package = self.ends.patch.read();
        let live = self.params.live(package);
        if live.regime != self.regime {
            self.regime = live.regime;
            context.set_latency_samples(Processor::latency(live.regime) as u32);
        }

        let frames = buffer.samples();
        let main = buffer.as_slice();
        let [left, right] = main else {
            return ProcessStatus::Error("needs stereo");
        };
        let mut side = aux.inputs.first_mut().map(Buffer::as_slice);
        let mut next = context.next_event();
        let mut at = 0;
        while at < frames {
            let mut end = (at + CHUNK).min(frames);
            while let Some(e) = &next {
                let when = e.timing() as usize;
                if when > at {
                    end = end.min(when);
                    break;
                }
                if let Some(e) = event(e) {
                    processor.event(e, live.grid_note);
                }
                next = context.next_event();
            }
            let n = end - at;
            let mut input: [Stereo; CHUNK] = [[0.0; 2]; CHUNK];
            let mut sidechain = input;
            let mut out = input;
            for (i, x) in input[..n].iter_mut().enumerate() {
                *x = [left[at + i], right[at + i]];
            }
            let has_side = if let Some([l, r]) = side.as_deref_mut() {
                for (i, x) in sidechain[..n].iter_mut().enumerate() {
                    *x = [l[at + i], r[at + i]];
                }
                true
            } else {
                false
            };
            processor.process(
                &live,
                &package.audio,
                &input[..n],
                has_side.then_some(&sidechain[..n]),
                &mut out[..n],
            );
            for (i, [l, r]) in out[..n].iter().enumerate() {
                (left[at + i], right[at + i]) = (*l, *r);
            }
            at = end;
        }

        if self.until_report <= frames {
            processor.report(self.ends.telemetry.input_buffer_mut());
            self.ends.telemetry.publish();
            self.until_report = self.report_every;
        } else {
            self.until_report -= frames;
        }
        // A held RESON, a frozen grain or an AGITATE sounds without input.
        ProcessStatus::KeepAlive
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
