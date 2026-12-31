//! XMOD: modulation between all Zerosize instruments and effects that run on this computer.
//!
//! [`Rack`] is the processor as the others see it: what they hear of it and what they move.
//! [`Seat`] is Array's place in the studio. It is saved with the project and has the page.
//!
//! Nothing here writes to a parameter or a patch: see [`crate::dsp::patchbay`].

mod ports;
mod seat;

use triple_buffer::Output;
use zerosize_xmod::{DestInfo, ModBlock, Modulate, Ports, Share, SourceInfo};

use crate::dsp::cursor::SUB_BLOCK;
use crate::dsp::engines::Stereo;
use crate::dsp::patchbay::{Heard, Input, Offsets, Patchbay};
use crate::dsp::{Live, Processor};
use crate::shared::Package;
use ports::{Place, Signal};

pub use ports::{Dest, Source};
pub use seat::{Seat, Wiring, studio, use_studio};

/// Frames given to the processor at a time.
pub const CHUNK: usize = 64;
/// The loudest that a slot is sent to the others.
const LOUDEST: f32 = 8.0;

/// The processor with all that it needs for a block.
pub struct Rack {
    /// None while the host has not started the plugin.
    pub processor: Option<Box<Processor>>,
    pub patch: Output<Package>,
    pub live: Live,
    /// The input. A block takes as many frames as it is long.
    pub main: [Stereo; CHUNK],
    pub side: Option<[Stereo; CHUNK]>,
}

impl Rack {
    #[must_use]
    pub fn new(patch: Output<Package>) -> Self {
        Self {
            processor: None,
            patch,
            live: Live::default(),
            main: [[0.0; 2]; CHUNK],
            side: None,
        }
    }

    /// Render a block of at most [`CHUNK`] frames with `bay` plugged in.
    pub fn play(&mut self, [left, right]: [&mut [f32]; 2], bay: &mut impl Patchbay) {
        let n = left.len();
        let mut out = [[0.0; 2]; CHUNK];
        if let Some(processor) = &mut self.processor {
            processor.process_with(
                &self.live,
                &self.patch.output_buffer().audio,
                &self.main[..n],
                self.side.as_ref().map(|s| &s[..n]),
                &mut out[..n],
                bay,
            );
        }
        for ((l, r), out) in left.iter_mut().zip(right).zip(&out) {
            [*l, *r] = *out;
        }
    }
}

/// The routes of one block.
struct Cables<'a, 'b> {
    block: &'a mut ModBlock<'b, Rack>,
    moves: bool,
    listens: bool,
}

impl Patchbay for Cables<'_, '_> {
    fn offsets(&self, frame: usize) -> Option<Offsets> {
        if !self.moves {
            return None;
        }
        let mut offsets = Offsets::default();
        for dest in Dest::ALL {
            if let Some(v) = self.block.audio(*dest, None) {
                ports::plug(&mut offsets, *dest, v[frame]);
            }
        }
        Some(offsets)
    }

    fn audio(&self, input: Input) -> Option<&[f32]> {
        let dest = match input {
            Input::Main => Dest::MainIn,
            Input::Side => Dest::SideIn,
        };
        self.block.audio(dest, None)
    }

    fn listens(&self) -> bool {
        self.listens
    }

    fn hear(&mut self, frame: usize, heard: &Heard) {
        for source in Source::ALL {
            if !self.block.wanted(*source) {
                continue;
            }
            let mut now = [0.0; SUB_BLOCK];
            let now = &mut now[..heard.frames];
            match source.signal() {
                Signal::Mod(from) => now.fill(heard.signal(from).clamp(-1.0, 1.0)),
                Signal::Slot(s) => {
                    for (to, v) in now.iter_mut().zip(&heard.slots[s]) {
                        *to = v.clamp(-LOUDEST, LOUDEST);
                    }
                }
            }
            self.block.tap(*source, None, frame, now);
        }
    }
}

impl Modulate for Rack {
    type Source = Source;
    type Dest = Dest;

    fn source(source: Source) -> Share<SourceInfo> {
        ports::source(source)
    }

    fn dest(dest: Dest) -> Share<DestInfo> {
        ports::dest(dest)
    }

    fn inventory(&self) -> Vec<String> {
        ports::inventory()
    }

    fn render(&mut self, block: &mut ModBlock<'_, Self>, out: [&mut [f32]; 2]) {
        let is_control = |d: &Dest| matches!(d.place(), Place::Mod(_) | Place::Whole(_));
        let mut cables = Cables {
            moves: Dest::ALL
                .iter()
                .any(|d| is_control(d) && block.audio(*d, None).is_some()),
            listens: Source::ALL.iter().any(|s| block.wanted(*s)),
            block,
        };
        self.play(out, &mut cables);
    }
}

#[cfg(test)]
mod tests;
