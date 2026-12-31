//! Where others reach into the processor: what they add to its controls and inputs, and what
//! they hear of it.
//!
//! Offsets are added after everything of our own, right before the range check. They never
//! change a parameter or a patch.

use super::cursor::SUB_BLOCK;
use super::mod_dag::{AGITATE, CONTROL, Dest, MODS, Origin, PEAK, Target};
use super::scene::SLOTS;
use super::spec::KNOBS;

/// What others add during one tick. All zero at rest.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Offsets {
    pub mix: f32,
    /// Added to the linear output gain.
    pub gain: f32,
    pub feedback: f32,
    /// Octaves by which GRID's times get longer.
    pub morph: f32,
    pub glide: f32,
    pub slots: [SlotOffsets; SLOTS],
    pub controls: [[f32; CONTROL.len()]; MODS],
    pub agitate: [[f32; AGITATE.len()]; MODS],
    pub peak: [[f32; PEAK.len()]; MODS],
}

/// Normalised, for all cursors alike.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SlotOffsets {
    pub axes: [f32; 3],
    pub knobs: [f32; KNOBS],
    pub mix: f32,
    pub spread: f32,
}

impl Offsets {
    /// The offset of `to`. Switches and single cursors have none.
    pub fn at(&mut self, to: Dest) -> Option<&mut f32> {
        match to {
            Dest::Slot { slot, target, lane } => {
                let slot = self
                    .slots
                    .get_mut(usize::from(slot))
                    .filter(|_| lane.is_none())?;
                match target {
                    Target::X => Some(&mut slot.axes[0]),
                    Target::Y => Some(&mut slot.axes[1]),
                    Target::Z => Some(&mut slot.axes[2]),
                    Target::Knob(k) => slot.knobs.get_mut(usize::from(k)),
                    Target::Mix => Some(&mut slot.mix),
                    Target::Spread => Some(&mut slot.spread),
                    Target::Flag | Target::On => None,
                }
            }
            Dest::Control { index, param } => nth(&mut self.controls, index, param),
            Dest::Agitate { index, param } => nth(&mut self.agitate, index, param),
            Dest::Peak { index, param } => nth(&mut self.peak, index, param),
        }
    }
}

fn nth<const N: usize>(all: &mut [[f32; N]; MODS], index: u8, param: u8) -> Option<&mut f32> {
    all.get_mut(usize::from(index))?.get_mut(usize::from(param))
}

/// `v + offset`, and exactly `v` when there is none.
#[inline]
#[must_use]
pub fn plus(v: f32, offset: f32) -> f32 {
    if offset == 0.0 { v } else { v + offset }
}

/// An audio input that others can add to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Input {
    Main,
    Side,
}

/// What there is to hear of at most a sub-block.
pub struct Heard<'a> {
    pub frames: usize,
    /// The output of each slot, in mono. A crossfade is in it.
    pub slots: &'a [[f32; SUB_BLOCK]; SLOTS],
    signal: &'a dyn Fn(Origin) -> f32,
}

impl<'a> Heard<'a> {
    pub(super) fn new(
        frames: usize,
        slots: &'a [[f32; SUB_BLOCK]; SLOTS],
        signal: &'a dyn Fn(Origin) -> f32,
    ) -> Self {
        Self {
            frames,
            slots,
            signal,
        }
    }

    /// A modulator as cursor 1 gets it.
    #[must_use]
    pub fn signal(&self, from: Origin) -> f32 {
        (self.signal)(from)
    }
}

/// The other side. `frame` counts from the start of the block given to the processor.
pub trait Patchbay {
    /// What to add from `frame` until the next tick, if anything.
    fn offsets(&self, _frame: usize) -> Option<Offsets> {
        None
    }

    /// Audio to add to an input, for the whole block. `None` if nothing arrives there.
    fn audio(&self, _input: Input) -> Option<&[f32]> {
        None
    }

    /// Whether anyone listens.
    fn listens(&self) -> bool {
        false
    }

    fn hear(&mut self, _frame: usize, _heard: &Heard) {}
}

/// Nothing is plugged in.
impl Patchbay for () {}
