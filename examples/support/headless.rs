//! The plugin without a host: parameters that change when they are set, and an audio thread
//! that runs when it is told to.

use std::sync::Arc;

use array::dsp::{Event, Processor};
use array::params::ArrayParams;
use array::shared::{AudioEnds, Shared};
use nice_plug::context::PluginApi;
use nice_plug::context::gui::{GuiContext, GuiContextInner};
use nice_plug::prelude::{ParamPtr, PluginState};

pub const SR: f32 = 48_000.0;

/// A host that accepts every change.
struct Host;

impl GuiContextInner for Host {
    fn plugin_api(&self) -> PluginApi {
        PluginApi::Clap
    }

    unsafe fn raw_begin_set_parameter(&self, _param: ParamPtr) {}

    unsafe fn raw_set_parameter_normalized(&self, param: ParamPtr, normalized: f32) {
        // SAFETY: the parameter belongs to the `ArrayParams` that the caller holds.
        unsafe { param._internal_set_normalized_value(normalized) };
    }

    unsafe fn raw_end_set_parameter(&self, _param: ParamPtr) {}

    fn get_state(&self) -> PluginState {
        unimplemented!("the editor keeps its own presets")
    }

    fn set_state(&self, _state: PluginState) {
        unimplemented!("the editor keeps its own presets")
    }

    fn request_restart(&self) {}
}

pub struct Rig {
    pub params: Arc<ArrayParams>,
    pub gui: GuiContext,
    ends: AudioEnds,
    processor: Processor,
}

impl Rig {
    /// Take the place in `studio` that the plugin takes when a host starts it. Without it, the
    /// XMOD page has nothing to show.
    #[allow(dead_code, reason = "each user takes a part of this module")]
    pub fn join(&self, studio: &zerosize_xmod::Studio) {
        let format = zerosize_xmod::Format {
            host_rate: SR.into(),
            engine_rate: SR.into(),
            host_buffer: 512,
            engine_buffer: array::xmod::CHUNK,
        };
        self.params.xmod.prepare(|| studio.clone(), format, false);
    }

    pub fn new() -> Self {
        let (shared, ends) = Shared::new();
        shared.prepare(SR);
        let params = Arc::new(ArrayParams::new(Arc::new(shared)));
        Self {
            gui: GuiContext::new(Arc::new(Host)),
            ends,
            processor: Processor::new(SR, params.rings().clone()),
            params,
        }
    }

    #[allow(dead_code, reason = "each user takes a part of this module")]
    /// Process `input` in blocks as the plugin does, and report. Returns the output.
    pub fn run(&mut self, input: &[[f32; 2]]) -> Vec<[f32; 2]> {
        self.run_with(input, None)
    }

    /// The same, with something as long as `input` on the sidechain.
    pub fn run_with(&mut self, input: &[[f32; 2]], side: Option<&[[f32; 2]]>) -> Vec<[f32; 2]> {
        let mut out = vec![[0.0; 2]; input.len()];
        for (i, (x, out)) in input.chunks(64).zip(out.chunks_mut(64)).enumerate() {
            if let Some(cell) = self.params.shared.take_recall() {
                self.processor.event(Event::Recall(cell), None);
            }
            let package = self.ends.patch.read();
            let live = self.params.live(package);
            let side = side.map(|s| &s[i * 64..][..x.len()]);
            self.processor.process(&live, &package.audio, x, side, out);
        }
        self.processor
            .report(self.ends.telemetry.input_buffer_mut());
        self.ends.telemetry.publish();
        out
    }

    /// Something that happens before the next sample.
    #[allow(dead_code, reason = "each user takes a part of this module")]
    pub fn event(&mut self, event: Event) {
        self.processor.event(event, None);
    }
}
