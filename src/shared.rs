//! What the editor, the host and the audio thread share.
//!
//! The patch lives behind a lock that the audio thread never takes. Every change is compiled
//! and handed over through a triple buffer; measurements come back through another. Single
//! commands are atomics.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};

use nice_plug::params::persist::PersistentField;
use parking_lot::{Mutex, RwLock};
use triple_buffer::{Input, Output, triple_buffer};

use crate::dsp::mod_dag::MODS;
use crate::dsp::scene::SLOTS;
use crate::dsp::spec::Engine;
use crate::dsp::{AudioPatch, Rings, Telemetry, cursor::SlotBank};
use crate::state::{Capture, Patch};

/// A compiled patch on its way to the audio thread.
#[derive(Clone, Copy, Debug, Default)]
pub struct Package {
    pub audio: AudioPatch,
    pub banks: [SlotBank; SLOTS],
    pub swap: [bool; SLOTS],
}

impl From<&Patch> for Package {
    fn from(p: &Patch) -> Self {
        Self {
            audio: p.compile(),
            banks: p.banks,
            swap: p.swap,
        }
    }
}

/// The audio thread's ends of the exchange. There is one set, taken by the plugin.
pub struct AudioEnds {
    pub patch: Output<Package>,
    pub telemetry: Input<Telemetry>,
}

pub struct Shared {
    patch: RwLock<Patch>,
    outbox: Mutex<Input<Package>>,
    inbox: Mutex<Output<Telemetry>>,
    pub rings: Rings,
    /// GRID cell to recall, plus one; 0 is none.
    recall: AtomicU32,
    fire: [AtomicBool; MODS],
    /// The engine of each slot, for the knobs' names and values.
    engines: [AtomicU8; SLOTS],
    /// The running sample rate.
    rate: AtomicU32,
    /// Counts patches that came from the host, so an open editor drops its selection.
    loads: AtomicU32,
}

impl Shared {
    #[must_use]
    pub fn new() -> (Self, AudioEnds) {
        let patch = Patch::default();
        let (input, output) = triple_buffer(&Package::from(&patch));
        let (telemetry, inbox) = triple_buffer(&Telemetry::default());
        let shared = Self {
            patch: RwLock::new(patch),
            outbox: Mutex::new(input),
            inbox: Mutex::new(inbox),
            rings: Rings::default(),
            recall: AtomicU32::new(0),
            fire: [const { AtomicBool::new(false) }; MODS],
            engines: crate::dsp::scene::Scene::default()
                .slots
                .map(|s| AtomicU8::new(s.engine.index() as u8)),
            rate: AtomicU32::new(48_000),
            loads: AtomicU32::new(0),
        };
        let ends = AudioEnds {
            patch: output,
            telemetry,
        };
        (shared, ends)
    }

    /// Look at the patch. Not from the audio thread.
    pub fn read<R>(&self, f: impl FnOnce(&Patch) -> R) -> R {
        f(&self.patch.read())
    }

    /// Change the patch and send it to the audio thread. Not from the audio thread.
    pub fn edit<R>(&self, f: impl FnOnce(&mut Patch) -> R) -> R {
        let mut patch = self.patch.write();
        let result = f(&mut patch);
        // Still under the lock, so packages leave in the order of the changes.
        self.outbox.lock().write(Package::from(&*patch));
        result
    }

    /// The newest measurements.
    pub fn telemetry(&self) -> Telemetry {
        *self.inbox.lock().read()
    }

    pub fn recall(&self, cell: usize) {
        self.recall.store(cell as u32 + 1, Ordering::Release);
    }

    /// The cell to recall, once (audio thread).
    pub fn take_recall(&self) -> Option<usize> {
        // A load is enough in nearly every block.
        if self.recall.load(Ordering::Acquire) == 0 {
            return None;
        }
        (self.recall.swap(0, Ordering::AcqRel) as usize).checked_sub(1)
    }

    pub fn fire(&self, peak: usize) {
        self.fire[peak].store(true, Ordering::Release);
    }

    pub fn take_fire(&self, peak: usize) -> bool {
        self.fire[peak].load(Ordering::Acquire) && self.fire[peak].swap(false, Ordering::AcqRel)
    }

    pub fn engine(&self, slot: usize) -> Engine {
        let i = usize::from(self.engines[slot].load(Ordering::Relaxed));
        Engine::ALL[i.min(Engine::ALL.len() - 1)]
    }

    pub fn set_engine(&self, slot: usize, engine: Engine) {
        self.engines[slot].store(engine.index() as u8, Ordering::Relaxed);
    }

    pub fn sample_rate(&self) -> f32 {
        self.rate.load(Ordering::Relaxed) as f32
    }

    /// Before processing starts at `sr`.
    pub fn prepare(&self, sr: f32) {
        self.rate.store(sr as u32, Ordering::Relaxed);
        self.rings.prepare(sr);
    }

    /// Freeze the output ring, or let it record again from nothing.
    pub fn set_capture(&self, frozen: bool) {
        let ring = &self.rings.resample;
        if !frozen && ring.is_frozen() {
            // It may hold audio of another sample rate.
            ring.prepare(self.sample_rate());
        }
        ring.set_frozen(frozen);
    }

    pub fn loads(&self) -> u32 {
        self.loads.load(Ordering::Relaxed)
    }

    /// Replace the patch, its capture included.
    pub fn load(&self, mut patch: Patch) {
        patch.sanitize();
        match patch.capture.take() {
            Some(c) if c.restore(&self.rings.resample) => {}
            _ => self.set_capture(false),
        }
        self.edit(|p| *p = patch);
        self.loads.fetch_add(1, Ordering::Relaxed);
    }

    /// The patch with the frozen capture inside.
    #[must_use]
    pub fn snapshot(&self) -> Patch {
        let mut patch = self.read(Patch::clone);
        patch.capture = Capture::of(&self.rings.resample);
        patch
    }
}

impl PersistentField<'_, Patch> for Arc<Shared> {
    fn set(&self, patch: Patch) {
        self.load(patch);
    }

    fn map<F, R>(&self, f: F) -> R
    where
        F: Fn(&Patch) -> R,
    {
        f(&self.snapshot())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits_reach_the_audio_thread() {
        let (shared, mut ends) = Shared::new();
        shared.edit(|p| p.banks[1].x[0] = 0.25);
        assert_eq!(ends.patch.read().banks[1].x[0], 0.25);
    }

    #[test]
    fn commands_arrive_once() {
        let (shared, _ends) = Shared::new();
        shared.recall(0);
        assert_eq!(
            (shared.take_recall(), shared.take_recall()),
            (Some(0), None)
        );
        shared.fire(2);
        assert!(shared.take_fire(2) && !shared.take_fire(2));
    }

    #[test]
    fn a_project_brings_its_capture_back() {
        let a = Arc::new(Shared::new().0);
        a.prepare(44_100.0);
        a.rings.resample.push([0.5, 0.25]);
        a.set_capture(true);
        let text = a.map(|p| serde_json::to_string(p).expect("serialises"));
        let b = Arc::new(Shared::new().0);
        b.prepare(48_000.0);
        PersistentField::set(&b, serde_json::from_str::<Patch>(&text).expect("reads"));
        let ring = &b.rings.resample;
        assert!(ring.is_frozen());
        assert_eq!((ring.filled(), ring.sample_rate()), (1, 44_100.0));
        // The next project has none.
        PersistentField::set(&b, Patch::default());
        assert!(!b.rings.resample.is_frozen());
    }
}
