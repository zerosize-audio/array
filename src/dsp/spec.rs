//! What every engine's axes and knobs mean: names, ranges, defaults, display and typed input.
//!
//! Engines, host parameters and the editor all read this one table. A control's stored value
//! is always normalised (0..=1); [`Map`] turns it into engineering units.

use nice_plug::prelude::Enum;
use serde::{Deserialize, Serialize};

/// Assignable knobs per slot, besides Mix and Spread.
pub const KNOBS: usize = 13;
/// Where the knobs after the eighth, which came after 0.1.1, stand in the projects from before
/// them. None of them does anything there.
pub const LATER: [f32; KNOBS - 8] = [0.5, 0.0, 0.0, 0.5, 0.0];

#[derive(Enum, Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Engine {
    #[id = "chisel"]
    #[name = "CHISEL"]
    Chisel,
    #[default]
    #[id = "reson"]
    #[name = "RESON"]
    Reson,
    #[id = "loris"]
    #[name = "LORIS"]
    Loris,
    #[id = "grain"]
    #[name = "GRAIN"]
    Grain,
    #[id = "tape"]
    #[name = "TAPE"]
    Tape,
    #[id = "space"]
    #[name = "SPACE/FOLD"]
    Space,
}

#[derive(Enum, Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Topology {
    #[default]
    #[id = "serial"]
    #[name = "SERIAL"]
    Serial,
    #[id = "parallel"]
    #[name = "PARALLEL"]
    ParallelMerge,
    #[id = "split"]
    #[name = "SPLIT"]
    SplitDual,
    #[id = "cross"]
    #[name = "CROSS"]
    CrossExcite,
    #[id = "feedback"]
    #[name = "FEEDBACK"]
    FeedbackLoop,
}

/// Where a slot that is fed from outside takes its audio.
#[derive(Enum, Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Source {
    #[default]
    #[id = "main"]
    #[name = "MAIN"]
    Main,
    #[id = "side"]
    #[name = "SIDE"]
    Sidechain,
    /// The frozen CAPTURE ring, looped.
    #[id = "resample"]
    #[name = "RESAMPLE"]
    Resample,
}

#[derive(Enum, Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LatencyRegime {
    #[default]
    #[id = "realtime"]
    #[name = "REALTIME"]
    Realtime,
    #[id = "spectral"]
    #[name = "SPECTRAL"]
    Spectral,
}

/// A curve from a normalised value to engineering units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Map {
    Lin {
        lo: f32,
        hi: f32,
        unit: &'static str,
    },
    /// Geometric: equal steps are equal ratios.
    Exp {
        lo: f32,
        hi: f32,
        unit: &'static str,
    },
    /// `max * n^exp`: fine resolution near zero.
    Pow {
        max: f32,
        exp: f32,
        unit: &'static str,
    },
    /// Decay times in seconds; the top of the range is HOLD (infinite).
    Decay {
        lo: f32,
        hi: f32,
    },
    /// Linear gain: silence at 0, unity at `unity`, `max_db` at 1.
    Gain {
        unity: f32,
        max_db: f32,
    },
    /// Semitones with a dead zone at the bottom that stops the playback.
    Stall {
        lo: f32,
        hi: f32,
    },
    Steps(&'static [&'static str]),
}

/// Above this a [`Map::Decay`] holds forever.
const HOLD_FROM: f32 = 0.98;
/// Below this a [`Map::Stall`] stands still.
const STALL_TO: f32 = 0.02;

impl Map {
    /// The value at `n`, in engineering units. HOLD reads as infinity, a stall as minus
    /// infinity, a step as its index.
    #[must_use]
    pub fn value(self, n: f32) -> f32 {
        let n = n.clamp(0.0, 1.0);
        match self {
            Self::Lin { lo, hi, .. } => lo + (hi - lo) * n,
            Self::Exp { lo, hi, .. } => lo * (hi / lo).powf(n),
            Self::Pow { max, exp, .. } => max * n.powf(exp),
            Self::Decay { .. } if n > HOLD_FROM => f32::INFINITY,
            Self::Decay { lo, hi } => lo * (hi / lo).powf(n / HOLD_FROM),
            Self::Gain { unity, max_db } => {
                (n / unity).powf(max_db / 20.0 * std::f32::consts::LN_10 / -unity.ln())
            }
            Self::Stall { .. } if n < STALL_TO => f32::NEG_INFINITY,
            Self::Stall { lo, hi } => lo + (hi - lo) * (n - STALL_TO) / (1.0 - STALL_TO),
            Self::Steps(names) => (n * (names.len() - 1) as f32).round(),
        }
    }

    /// The index of a [`Map::Steps`].
    #[must_use]
    pub fn step(self, n: f32) -> usize {
        self.value(n) as usize
    }

    /// The normalised value of `v`, clamped to the range. The inverse of [`Map::value`].
    #[must_use]
    pub fn norm(self, v: f32) -> f32 {
        let n = match self {
            Self::Lin { lo, hi, .. } => (v - lo) / (hi - lo),
            Self::Exp { lo, hi, .. } => (v.max(lo) / lo).ln() / (hi / lo).ln(),
            Self::Pow { max, exp, .. } => (v.max(0.0) / max).powf(1.0 / exp),
            Self::Decay { hi, .. } if v > hi => 1.0,
            Self::Decay { lo, hi } => (v.max(lo) / lo).ln() / (hi / lo).ln() * HOLD_FROM,
            Self::Gain { unity, max_db } => {
                unity
                    * v.max(0.0)
                        .powf(-unity.ln() / (max_db / 20.0 * std::f32::consts::LN_10))
            }
            Self::Stall { lo, .. } if v < lo => 0.0,
            Self::Stall { lo, hi } => STALL_TO + (v - lo) / (hi - lo) * (1.0 - STALL_TO),
            Self::Steps(names) => v / (names.len() - 1).max(1) as f32,
        };
        if n.is_finite() {
            n.clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    #[must_use]
    pub fn is_stepped(self) -> bool {
        matches!(self, Self::Steps(_))
    }

    /// The value at `n` as shown to the user.
    #[must_use]
    pub fn text(self, n: f32) -> String {
        let v = self.value(n);
        match self {
            Self::Steps(names) => names[v as usize].to_owned(),
            Self::Decay { .. } if v.is_infinite() => "HOLD".to_owned(),
            Self::Decay { .. } => unit_text(v, "s"),
            Self::Stall { .. } if v.is_infinite() => "STALL".to_owned(),
            Self::Stall { .. } => format!("{v:+.1} st"),
            Self::Gain { .. } if v < 1e-4 => "-inf dB".to_owned(),
            Self::Gain { .. } => format!("{:+.1} dB", 20.0 * v.log10()),
            Self::Lin { unit, .. } | Self::Exp { unit, .. } | Self::Pow { unit, .. } => {
                unit_text(v, unit)
            }
        }
    }

    /// Typed text to a normalised value: a number with an optional unit (`440 Hz`, `1.2k`,
    /// `-6 dB`, `250 ms`), a step's name, `HOLD`, `STALL` or `-inf`.
    #[must_use]
    pub fn read(self, text: &str) -> Option<f32> {
        let t = text.trim().to_lowercase();
        if let Self::Steps(names) = self {
            let by_name = names.iter().position(|n| n.to_lowercase() == t);
            let i = by_name.or_else(|| names.iter().position(|n| n.to_lowercase().starts_with(&t)));
            return i.filter(|_| !t.is_empty()).map(|i| self.norm(i as f32));
        }
        match self {
            Self::Decay { .. } if t == "hold" || t == "inf" => return Some(1.0),
            Self::Stall { .. } | Self::Gain { .. } if t == "stall" || t.starts_with("-inf") => {
                return Some(0.0);
            }
            _ => {}
        }
        let split = t
            .find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | '+')))
            .unwrap_or(t.len());
        let (number, suffix) = t.split_at(split);
        let v: f32 = number.parse().ok().filter(|v: &f32| v.is_finite())?;
        let suffix = suffix.trim();
        let v = match self {
            Self::Gain { .. } => 10.0_f32.powf(v / 20.0),
            Self::Decay { .. } if suffix == "ms" => v / 1000.0,
            Self::Lin { unit, .. } | Self::Exp { unit, .. } | Self::Pow { unit, .. } => {
                match (unit, suffix) {
                    ("s", "ms") => v / 1000.0,
                    ("ms", "s") => v * 1000.0,
                    ("Hz", s) if s.starts_with('k') => v * 1000.0,
                    _ => v,
                }
            }
            _ => v,
        };
        Some(self.norm(v))
    }
}

fn unit_text(v: f32, unit: &str) -> String {
    match unit {
        "Hz" if v >= 1000.0 => format!("{:.2} kHz", v / 1000.0),
        "Hz" => format!("{v:.1} Hz"),
        "s" if v < 1.0 => format!("{:.0} ms", v * 1000.0),
        "s" => format!("{v:.2} s"),
        "x" => format!("{v:.2}x"),
        "%" => format!("{v:.0} %"),
        "m" => format!("{v:.1} m"),
        "ms" if v >= 100.0 => format!("{v:.0} ms"),
        "" => format!("{v:.1}"),
        _ => format!("{v:.1} {unit}"),
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spec {
    pub name: &'static str,
    pub map: Map,
    /// Normalised.
    pub default: f32,
}

const fn spec(name: &'static str, map: Map, default: f32) -> Spec {
    Spec { name, map, default }
}

const PERCENT: Map = Map::Lin {
    lo: 0.0,
    hi: 100.0,
    unit: "%",
};
const BIPOLAR: Map = Map::Lin {
    lo: -100.0,
    hi: 100.0,
    unit: "%",
};
const FEEDBACK: Map = Map::Lin {
    lo: 0.0,
    hi: 110.0,
    unit: "%",
};
const AUDIO_HZ: Map = Map::Exp {
    lo: 20.0,
    hi: 20_000.0,
    unit: "Hz",
};
const LEVEL: Map = Map::Gain {
    unity: 0.7,
    max_db: 6.0,
};

pub static PERCENT_SPEC: Spec = spec("MIX", PERCENT, 1.0);
pub static SPREAD_SPEC: Spec = spec("SPREAD", PERCENT, 0.5);

/// Knob positions, so engines never index with bare numbers.
pub mod knob {
    pub mod chisel {
        pub const SLOPE: usize = 0;
        pub const BUMP: usize = 1;
        pub const X_ENV: usize = 2;
        pub const FLIP: usize = 3;
        pub const TRANSPOSE: usize = 4;
        pub const PHASE_MODE: usize = 5;
        pub const TRACK: usize = 6;
    }
    pub mod reson {
        pub const DAMP: usize = 0;
        pub const WARP: usize = 1;
        pub const PHASE: usize = 2;
        pub const PREDELAY: usize = 3;
        pub const TRACK: usize = 4;
        pub const EXCITER: usize = 5;
        pub const ROTATE: usize = 6;
    }
    pub mod loris {
        pub const MODE: usize = 0;
        pub const RATIO: usize = 1;
        pub const SHAPE: usize = 2;
        pub const FOLLOW: usize = 3;
        pub const REACT: usize = 4;
        pub const SELECT: usize = 5;
        pub const MORPH: usize = 6;
        pub const PARTIALS: usize = 7;
        pub const STRETCH: usize = 8;
        pub const SMEAR: usize = 9;
        pub const KEEP: usize = 10;
        pub const FORMANT: usize = 11;
        pub const TIMBRE: usize = 12;
    }
    pub mod grain {
        pub const WINDOW: usize = 0;
        pub const DETECT: usize = 1;
        pub const PSI: usize = 2;
        pub const RATE: usize = 3;
        pub const FEEDBACK: usize = 4;
        pub const ROTATE: usize = 5;
    }
    pub mod tape {
        pub const SPEED: usize = 0;
        pub const FADE: usize = 1;
        pub const Q: usize = 2;
        pub const FEEDBACK: usize = 3;
        pub const ROTATE: usize = 4;
    }
    pub mod space {
        pub const FOLD: usize = 0;
        pub const SYMMETRY: usize = 1;
        pub const AIR: usize = 2;
        pub const DOPPLER: usize = 3;
        pub const LIMITER: usize = 4;
    }
}

static CHISEL: [Spec; 7] = [
    spec(
        "SLOPE",
        Map::Exp {
            lo: 0.1,
            hi: 36.0,
            unit: "st",
        },
        0.5,
    ),
    spec("BUMP", PERCENT, 0.0),
    spec("X-ENV", BIPOLAR, 0.5),
    spec("FLIP", PERCENT, 0.0),
    spec(
        "TRANSPOSE",
        Map::Lin {
            lo: -24.0,
            hi: 24.0,
            unit: "st",
        },
        0.5,
    ),
    spec("PHASE", Map::Steps(&["LINEAR", "MIN"]), 0.0),
    spec("TRACK", Map::Steps(&["FREE", "F0"]), 0.0),
];
static RESON: [Spec; 7] = [
    spec("DAMP", PERCENT, 0.2),
    spec("WARP", PERCENT, 0.0),
    spec("PHASE", PERCENT, 0.0),
    spec(
        "PREDELAY",
        Map::Pow {
            max: 250.0,
            exp: 2.0,
            unit: "ms",
        },
        0.0,
    ),
    spec("TRACK", Map::Steps(&["FREE", "MIDI", "F0"]), 0.0),
    spec("EXCITER", Map::Steps(&["INPUT", "SIDE", "GATE"]), 0.0),
    spec("ROTATE", PERCENT, 0.0),
];
static LORIS: [Spec; 13] = [
    spec("MODE", Map::Steps(&["GEN", "MORPH"]), 0.0),
    spec(
        "RATIO",
        Map::Lin {
            lo: 0.0,
            hi: 4.0,
            unit: "x",
        },
        0.25,
    ),
    spec("SHAPE", PERCENT, 0.0),
    spec("FOLLOW", BIPOLAR, 1.0),
    spec(
        "REACT",
        Map::Pow {
            max: 500.0,
            exp: 2.0,
            unit: "ms",
        },
        0.2,
    ),
    spec("SELECT", PERCENT, 0.6),
    spec("MORPH", PERCENT, 0.0),
    // The first is what projects from before this knob hold.
    spec(
        "PARTIALS",
        Map::Steps(&["EACH", "32", "64", "128"]),
        2.0 / 3.0,
    ),
    spec("STRETCH", BIPOLAR, LATER[0]),
    spec(
        "SMEAR",
        Map::Pow {
            max: 4.0,
            exp: 3.0,
            unit: "s",
        },
        LATER[1],
    ),
    spec(
        "KEEP",
        Map::Steps(&["ALL", "ODD", "EVEN", "LOUD", "QUIET"]),
        LATER[2],
    ),
    spec(
        "FORMANT",
        Map::Lin {
            lo: -12.0,
            hi: 12.0,
            unit: "st",
        },
        LATER[3],
    ),
    spec("TIMBRE", Map::Steps(&["MOVES", "STAYS"]), LATER[4]),
];
static GRAIN: [Spec; 6] = [
    spec(
        "WINDOW",
        Map::Exp {
            lo: 4.0,
            hi: 2000.0,
            unit: "ms",
        },
        0.5,
    ),
    spec("DETECT", PERCENT, 1.0),
    spec("PSI-SYNC", Map::Steps(&["OFF", "ON"]), 0.0),
    spec(
        "RATE",
        Map::Lin {
            lo: -200.0,
            hi: 200.0,
            unit: "%",
        },
        0.75,
    ),
    spec("FEEDBACK", FEEDBACK, 0.0),
    spec("ROTATE", PERCENT, 0.0),
];
static TAPE: [Spec; 5] = [
    // 1.0x sits at a round position, so an untouched tape runs at exactly unity.
    spec(
        "SPEED",
        Map::Lin {
            lo: 0.1,
            hi: 2.0,
            unit: "x",
        },
        0.9 / 1.9,
    ),
    spec(
        "FADE",
        Map::Pow {
            max: 250.0,
            exp: 2.0,
            unit: "ms",
        },
        0.0,
    ),
    spec(
        "Q",
        Map::Lin {
            lo: 0.0,
            hi: 12.0,
            unit: "",
        },
        0.0,
    ),
    spec("FEEDBACK", FEEDBACK, 0.3),
    spec("ROTATE", PERCENT, 0.0),
];
static SPACE: [Spec; 5] = [
    spec("FOLD", PERCENT, 0.0),
    spec("SYMMETRY", PERCENT, 0.0),
    spec("AIR DAMP", PERCENT, 0.4),
    spec(
        "DOPPLER",
        Map::Exp {
            lo: 5.0,
            hi: 2000.0,
            unit: "ms",
        },
        0.5,
    ),
    spec("LIMITER", Map::Steps(&["OFF", "ON"]), 1.0),
];

static CHISEL_AXES: [Spec; 3] = [
    spec("PITCH", AUDIO_HZ, 0.5),
    spec(
        "WIDTH",
        Map::Lin {
            lo: -60.0,
            hi: 60.0,
            unit: "st",
        },
        0.7,
    ),
    spec(
        "GAIN",
        Map::Gain {
            unity: 0.6,
            max_db: 18.0,
        },
        0.6,
    ),
];
static RESON_AXES: [Spec; 3] = [
    spec(
        "PITCH",
        Map::Exp {
            lo: 2.0,
            hi: 4000.0,
            unit: "Hz",
        },
        0.6,
    ),
    spec("DECAY", Map::Decay { lo: 0.01, hi: 20.0 }, 0.7),
    spec("GAIN", LEVEL, 0.7),
];
static LORIS_AXES: [Spec; 3] = [
    spec("PITCH", AUDIO_HZ, 0.4),
    spec("NOISE", PERCENT, 0.1),
    spec("GAIN", LEVEL, 0.7),
];
/// The axes of LORIS in MORPH, where a cursor moves the tones it holds. The middle leaves them.
static LORIS_MORPH_AXES: [Spec; 3] = [
    spec(
        "SHIFT",
        Map::Lin {
            lo: -24.0,
            hi: 24.0,
            unit: "st",
        },
        0.5,
    ),
    spec(
        "LEVEL",
        Map::Lin {
            lo: -24.0,
            hi: 24.0,
            unit: "dB",
        },
        0.5,
    ),
    spec("GAIN", LEVEL, 0.7),
];
static GRAIN_AXES: [Spec; 3] = [
    spec(
        "DELAY",
        Map::Pow {
            max: 10.0,
            exp: 3.0,
            unit: "s",
        },
        0.3,
    ),
    spec(
        "SHIFT",
        Map::Stall {
            lo: -48.0,
            hi: 48.0,
        },
        0.51,
    ),
    spec("GAIN", LEVEL, 0.7),
];
static TAPE_AXES: [Spec; 3] = [
    spec(
        "DELAY",
        Map::Exp {
            lo: 0.001,
            hi: 30.0,
            unit: "s",
        },
        0.6,
    ),
    spec(
        "CUTOFF",
        Map::Exp {
            lo: 40.0,
            hi: 18_000.0,
            unit: "Hz",
        },
        0.6,
    ),
    spec("GAIN", LEVEL, 0.7),
];
static SPACE_AXES: [Spec; 3] = [
    spec(
        "DISTANCE",
        Map::Lin {
            lo: 0.0,
            hi: 50.0,
            unit: "m",
        },
        0.1,
    ),
    spec("AZIMUTH", BIPOLAR, 0.5),
    spec("DRIVE", LEVEL, 0.7),
];

impl Engine {
    pub const ALL: [Self; 6] = [
        Self::Chisel,
        Self::Reson,
        Self::Loris,
        Self::Grain,
        Self::Tape,
        Self::Space,
    ];

    #[must_use]
    pub fn index(self) -> usize {
        self as usize
    }

    #[must_use]
    pub fn name(self) -> &'static str {
        Self::variants()[self.index()]
    }

    /// The knobs in use, at most [`KNOBS`].
    #[must_use]
    pub fn knobs(self) -> &'static [Spec] {
        match self {
            Self::Chisel => &CHISEL,
            Self::Reson => &RESON,
            Self::Loris => &LORIS,
            Self::Grain => &GRAIN,
            Self::Tape => &TAPE,
            Self::Space => &SPACE,
        }
    }

    /// The meaning of a cursor's X, Y and Z before the Y/Z swap.
    #[must_use]
    pub fn axes(self) -> &'static [Spec; 3] {
        match self {
            Self::Chisel => &CHISEL_AXES,
            Self::Reson => &RESON_AXES,
            Self::Loris => &LORIS_AXES,
            Self::Grain => &GRAIN_AXES,
            Self::Tape => &TAPE_AXES,
            Self::Space => &SPACE_AXES,
        }
    }

    /// What the axes are in the spectral form, or in the other one.
    #[must_use]
    pub fn axes_in(self, spectral: bool) -> &'static [Spec; 3] {
        match self {
            Self::Loris if spectral => &LORIS_MORPH_AXES,
            _ => self.axes(),
        }
    }

    #[must_use]
    pub fn max_cursors(self) -> usize {
        match self {
            Self::Chisel | Self::Reson | Self::Loris => 16,
            Self::Grain | Self::Space => 8,
            Self::Tape => 32,
        }
    }

    /// Whether X is a pitch, so scales and harmonics apply to it.
    #[must_use]
    pub fn x_is_pitch(self) -> bool {
        matches!(self, Self::Chisel | Self::Reson | Self::Loris)
    }

    /// Whether a cursor can be held, by its flag.
    #[must_use]
    pub fn freezes(self) -> bool {
        matches!(self, Self::Loris | Self::Grain)
    }

    /// Default knob positions, unused ones at 0.
    #[must_use]
    pub fn default_knobs(self) -> [f32; KNOBS] {
        std::array::from_fn(|k| self.knobs().get(k).map_or(0.0, |s| s.default))
    }

    /// Whether knob `k` does anything in the spectral form, or in the other one.
    #[must_use]
    pub fn uses(self, k: usize, spectral: bool) -> bool {
        use knob::{chisel, loris};
        match (self, k) {
            (Self::Chisel, chisel::SLOPE | chisel::FLIP)
            | (
                Self::Loris,
                loris::MORPH
                | loris::PARTIALS
                | loris::STRETCH
                | loris::SMEAR
                | loris::KEEP
                | loris::FORMANT
                | loris::TIMBRE,
            ) => spectral,
            (Self::Loris, loris::RATIO | loris::FOLLOW | loris::REACT | loris::SELECT) => !spectral,
            _ => true,
        }
    }

    /// Whether the engine, with these knobs, wants the 2048-sample spectral path.
    #[must_use]
    pub fn wants_spectral(self, knobs: &[f32; KNOBS]) -> bool {
        let step = |k: usize| self.knobs()[k].map.step(knobs[k]);
        match self {
            Self::Chisel => step(knob::chisel::PHASE_MODE) == 0,
            Self::Loris => step(knob::loris::MODE) == 1,
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_specs() -> impl Iterator<Item = &'static Spec> {
        Engine::ALL
            .into_iter()
            .flat_map(|e| e.knobs().iter().chain(e.axes()).chain(e.axes_in(true)))
    }

    #[test]
    fn every_map_inverts() {
        for s in all_specs() {
            for i in 0..=50 {
                let n = i as f32 / 50.0;
                let v = s.map.value(n);
                let back = s.map.value(s.map.norm(v));
                let same = v == back || (v - back).abs() <= 2e-3 * v.abs().max(0.05);
                assert!(same, "{} at {n}: {v} came back as {back}", s.name);
            }
        }
    }

    #[test]
    fn defaults_are_in_range_and_knobs_fit() {
        assert!(all_specs().all(|s| (0.0..=1.0).contains(&s.default)));
        assert!(Engine::ALL.iter().all(|e| e.knobs().len() <= KNOBS));
    }

    #[test]
    fn typed_values_take_units() {
        let near = |m: Map, t: &str, v: f32| {
            let got = m.value(m.read(t).unwrap_or_else(|| panic!("{t} did not read")));
            assert!((got - v).abs() < 0.01 * v.abs().max(0.1), "{t}: {got}");
        };
        near(AUDIO_HZ, "440 Hz", 440.0);
        near(AUDIO_HZ, "1.2k", 1200.0);
        near(LEVEL, "-6.0 dB", 0.501);
        near(TAPE_AXES[0].map, "250 ms", 0.25);
        near(RESON_AXES[1].map, "500ms", 0.5);
        assert_eq!(RESON_AXES[1].map.read("hold"), Some(1.0));
        assert_eq!(RESON[4].map.read("mid"), Some(0.5));
        assert_eq!(AUDIO_HZ.read("loud"), None);
        assert_eq!(AUDIO_HZ.read(""), None);
        assert_eq!(RESON[4].map.read(""), None);
    }

    #[test]
    fn landmarks() {
        assert_eq!(TAPE[0].map.value(TAPE[0].default), 1.0);
        assert!((LEVEL.value(0.7) - 1.0).abs() < 1e-6);
        assert_eq!(LEVEL.value(0.0), 0.0);
        assert!((20.0 * CHISEL_AXES[2].map.value(1.0).log10() - 18.0).abs() < 1e-3);
        assert!(RESON_AXES[1].map.value(1.0).is_infinite());
        assert_eq!(GRAIN[3].map.value(0.75), 100.0);
    }
}
