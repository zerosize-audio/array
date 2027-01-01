//! Patches and presets as data: what a project and a `.array.json` file hold.
//!
//! The host's parameters are stored by the host. A [`Patch`] is everything else. A [`Preset`]
//! is both together, for files.

use std::collections::BTreeMap;

use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use serde::{Deserialize, Serialize};

use crate::dsp::cursor::SlotBank;
use crate::dsp::expr_vm::{AUTOS, Program};
use crate::dsp::mod_dag::{
    AgitateParams, CONTROL, Connection, Dest, MAX_CONNECTIONS, MAX_PROGRAMS, MODS, ModPatch,
    PeakParams,
};
use crate::dsp::ring::SharedRing;
use crate::dsp::scene::{SLOTS, Scene};
use crate::dsp::spec::{LatencyRegime, Source};
use crate::dsp::{AudioPatch, CELLS};

/// The format of patches and presets. A reader accepts anything up to its own.
pub const VERSION: u32 = 3;

/// Text the user typed into a value field, and the field.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Expression {
    pub to: Dest,
    pub text: String,
}

/// The modulation part of a patch.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Mods {
    pub agitate: [AgitateParams; MODS],
    pub peak: [PeakParams; MODS],
    /// Which macros reach the cursors one after another.
    pub control_poly: [bool; MODS],
    pub connections: Vec<Connection>,
    /// Host automation lane (from 0) to destination.
    pub autos: BTreeMap<u8, Dest>,
    pub expressions: Vec<Expression>,
}

impl Mods {
    /// Drop what does not fit together, and bring the rest into range.
    fn sanitize(&mut self) {
        let unit = |v: &mut f32| {
            *v = if v.is_finite() {
                v.clamp(0.0, 1.0)
            } else {
                0.0
            }
        };
        self.agitate
            .iter_mut()
            .flat_map(|a| &mut a.knobs)
            .for_each(unit);
        self.peak
            .iter_mut()
            .flat_map(|p| &mut p.knobs)
            .for_each(unit);
        self.connections
            .retain(|c| c.to.accepts(c.from) && c.amount.is_finite());
        self.connections.truncate(MAX_CONNECTIONS);
        self.autos
            .retain(|k, to| usize::from(*k) < AUTOS && to.is_valid());
        self.expressions
            .retain(|e| Program::parse(&e.text).is_ok_and(|p| e.to.accepts_program(&p)));
        self.expressions.truncate(MAX_PROGRAMS);
    }

    /// The form the audio thread uses.
    #[must_use]
    pub fn compile(&self) -> ModPatch {
        let mut out = ModPatch::default();
        out.agitate = self.agitate;
        out.peak = self.peak;
        out.control_poly = self.control_poly;
        for c in &self.connections {
            out.connect(*c);
        }
        for (k, to) in &self.autos {
            out.automate(usize::from(*k), *to);
        }
        for e in &self.expressions {
            if let Ok(p) = Program::parse(&e.text) {
                out.compute(e.to, p);
            }
        }
        out
    }

    /// The text that sets `to`, if any.
    #[must_use]
    pub fn expression(&self, to: Dest) -> Option<&str> {
        self.expressions
            .iter()
            .find(|e| e.to == to)
            .map(|e| e.text.as_str())
    }

    /// Set, replace or (with `None`) remove the expression of `to`.
    pub fn set_expression(&mut self, to: Dest, text: Option<String>) {
        self.expressions.retain(|e| e.to != to);
        if let Some(text) = text {
            self.expressions.push(Expression { to, text });
        }
    }

    /// Cursor `gone` of `slot` was removed: what belonged to it goes too, and what belonged to
    /// the cursors after it follows them.
    pub fn drop_lane(&mut self, slot: usize, gone: usize) {
        let keep = |to: &mut Dest| match to {
            Dest::Slot {
                slot: s,
                lane: Some(lane),
                ..
            } if usize::from(*s) == slot && usize::from(*lane) >= gone => {
                let stays = usize::from(*lane) > gone;
                *lane -= u8::from(stays);
                stays
            }
            _ => true,
        };
        self.connections.retain_mut(|c| keep(&mut c.to));
        self.expressions.retain_mut(|e| keep(&mut e.to));
        self.autos.retain(|_, to| keep(to));
    }

    /// The host automation lane that sets `to`, if any.
    #[must_use]
    pub fn auto_of(&self, to: Dest) -> Option<u8> {
        self.autos.iter().find(|(_, d)| **d == to).map(|(k, _)| *k)
    }
}

/// The frozen output, as a WAV file in base64.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Capture {
    pub wav: String,
}

impl Capture {
    /// What `ring` holds, if it is frozen and not empty.
    #[must_use]
    pub fn of(ring: &SharedRing) -> Option<Self> {
        (ring.is_frozen() && ring.filled() > 0).then(|| Self {
            wav: BASE64.encode(wav(&ring.snapshot(), ring.sample_rate() as u32)),
        })
    }

    /// Put it back into `ring` and freeze it. `false` if it is damaged.
    #[must_use]
    pub fn restore(&self, ring: &SharedRing) -> bool {
        let read = BASE64.decode(&self.wav).ok().and_then(|b| read_wav(&b));
        if let Some((frames, sr)) = &read {
            ring.restore(frames, *sr as f32);
        }
        read.is_some()
    }
}

/// A 16-bit stereo WAV file.
#[must_use]
pub fn wav(frames: &[[f32; 2]], sample_rate: u32) -> Vec<u8> {
    let bytes = (frames.len() * 4) as u32;
    let mut out = Vec::with_capacity(44 + bytes as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + bytes).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16_u32.to_le_bytes());
    out.extend_from_slice(&1_u16.to_le_bytes());
    out.extend_from_slice(&2_u16.to_le_bytes());
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(&(sample_rate * 4).to_le_bytes());
    out.extend_from_slice(&4_u16.to_le_bytes());
    out.extend_from_slice(&16_u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&bytes.to_le_bytes());
    for v in frames.iter().flatten() {
        let v = (v.clamp(-1.0, 1.0) * 32_767.0).round() as i16;
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

/// Read what [`wav`] writes, and any other 16-bit PCM or 32-bit float file with one or two
/// channels.
#[must_use]
pub fn read_wav(bytes: &[u8]) -> Option<(Vec<[f32; 2]>, u32)> {
    let word = |b: &[u8], at: usize| Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?));
    let long = |b: &[u8], at: usize| Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?));
    if bytes.get(..4)? != b"RIFF" || bytes.get(8..12)? != b"WAVE" {
        return None;
    }
    let mut format = None;
    let mut at = 12;
    loop {
        let id = bytes.get(at..at + 4)?;
        let len = long(bytes, at + 4)? as usize;
        // A recorder that was cut off leaves a length past the end.
        let body = &bytes[at + 8..(at + 8).saturating_add(len).min(bytes.len())];
        match id {
            b"fmt " => {
                format = Some((
                    word(body, 0)?,
                    word(body, 2)?,
                    long(body, 4)?,
                    word(body, 14)?,
                ));
            }
            b"data" => {
                let (kind, channels, sr, bits) = format?;
                if !(1..=2).contains(&channels) || !(8000..=768_000).contains(&sr) {
                    return None;
                }
                let samples: Vec<f32> = match (kind, bits) {
                    (1, 16) => body
                        .as_chunks::<2>()
                        .0
                        .iter()
                        .map(|b| f32::from(i16::from_le_bytes(*b)) / 32_767.0)
                        .collect(),
                    (3, 32) => body
                        .as_chunks::<4>()
                        .0
                        .iter()
                        .map(|b| f32::from_le_bytes(*b))
                        .map(|v| if v.is_finite() { v } else { 0.0 })
                        .collect(),
                    _ => return None,
                };
                let frames = if channels == 2 {
                    samples.as_chunks::<2>().0.to_vec()
                } else {
                    samples.iter().map(|v| [*v; 2]).collect()
                };
                return Some((frames, sr));
            }
            _ => {}
        }
        // Chunks start at even offsets.
        at = at.checked_add(8 + len + len % 2)?;
    }
}

/// Everything a project stores besides the host's parameters.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Patch {
    pub version: u32,
    pub name: String,
    pub banks: [SlotBank; SLOTS],
    pub swap: [bool; SLOTS],
    pub mods: Mods,
    pub grid: [Option<Box<Scene>>; CELLS],
    pub capture: Option<Capture>,
    /// What RND leaves alone, one bit each: the knobs, then Mix and Spread.
    pub locks: [u16; SLOTS],
    /// The scale the pad snaps to, by its name, and its root (0 is C).
    pub scale: String,
    pub root: u8,
    /// The editor's size, 1 being its design size.
    pub zoom: f32,
    /// Whether the space station is behind the pages.
    pub has_station: bool,
    /// Whether the editor is light instead of dark.
    pub is_light: bool,
}

impl Default for Patch {
    fn default() -> Self {
        let scene = Scene::default();
        Self {
            version: VERSION,
            name: "INIT".to_owned(),
            banks: scene.slots.map(|s| s.bank),
            swap: [false; SLOTS],
            mods: Mods::default(),
            grid: [const { None }; CELLS],
            capture: None,
            locks: [0; SLOTS],
            scale: String::new(),
            root: 0,
            zoom: 1.0,
            has_station: true,
            is_light: false,
        }
    }
}

impl Patch {
    /// Bring a patch from outside into range.
    pub fn sanitize(&mut self) {
        self.mods.sanitize();
        self.grid.iter_mut().flatten().for_each(|s| s.sanitize());
        self.root %= 12;
        self.zoom = if self.zoom.is_finite() {
            self.zoom.clamp(0.6, 2.5)
        } else {
            1.0
        };
    }

    /// The form the audio thread uses.
    #[must_use]
    pub fn compile(&self) -> AudioPatch {
        AudioPatch {
            mods: self.mods.compile(),
            cells: std::array::from_fn(|i| self.grid[i].as_deref().copied()),
        }
    }
}

/// A complete sound, as a file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Preset {
    pub format: String,
    pub version: u32,
    pub name: String,
    pub scene: Scene,
    /// VALUE, SMOOTH, DELAY and LOOP of M1 to M4.
    pub macros: [[f32; CONTROL.len()]; MODS],
    /// The automation lanes that are not at zero.
    pub autos: BTreeMap<u8, f32>,
    pub mix: f32,
    pub gain: f32,
    pub morph: f32,
    pub glide: f32,
    pub regime: LatencyRegime,
    pub listen: Source,
    pub mods: Mods,
    pub grid: [Option<Box<Scene>>; CELLS],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capture: Option<Capture>,
}

pub const FORMAT: &str = "array-preset";

impl Default for Preset {
    fn default() -> Self {
        Self {
            format: FORMAT.to_owned(),
            version: VERSION,
            name: "INIT".to_owned(),
            scene: Scene::default(),
            macros: std::array::from_fn(|_| std::array::from_fn(|k| CONTROL[k].default)),
            autos: BTreeMap::new(),
            mix: 1.0,
            gain: crate::params::GAIN.default,
            morph: crate::params::MORPH.default,
            glide: crate::params::GLIDE.default,
            regime: LatencyRegime::default(),
            listen: Source::default(),
            mods: Mods::default(),
            grid: [const { None }; CELLS],
            capture: None,
        }
    }
}

#[derive(Debug)]
pub enum PresetError {
    Json(serde_json::Error),
    /// JSON, but not one of ours.
    NotAPreset,
    /// Written by a later version.
    TooNew(u32),
}

impl std::fmt::Display for PresetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Json(e) => write!(f, "damaged preset: {e}"),
            Self::NotAPreset => write!(f, "not an ARRAY preset"),
            Self::TooNew(v) => write!(f, "made by a newer ARRAY (format {v})"),
        }
    }
}

impl std::error::Error for PresetError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Json(e) => Some(e),
            _ => None,
        }
    }
}

impl From<serde_json::Error> for PresetError {
    fn from(e: serde_json::Error) -> Self {
        Self::Json(e)
    }
}

impl Preset {
    /// # Errors
    /// If the text is not a preset this version can read.
    pub fn from_json(text: &str) -> Result<Self, PresetError> {
        #[derive(Deserialize)]
        struct Head {
            #[serde(default)]
            format: String,
            #[serde(default)]
            version: u32,
        }
        // The head first, so a file from a later version is not reported as damaged.
        let head: Head = serde_json::from_str(text)?;
        if head.format != FORMAT {
            return Err(PresetError::NotAPreset);
        }
        if head.version > VERSION {
            return Err(PresetError::TooNew(head.version));
        }
        let mut p: Self = serde_json::from_str(text)?;
        p.scene.sanitize();
        p.mods.sanitize();
        p.grid.iter_mut().flatten().for_each(|s| s.sanitize());
        let unit = |v: &mut f32| {
            *v = if v.is_finite() {
                v.clamp(0.0, 1.0)
            } else {
                0.0
            }
        };
        p.macros.as_flattened_mut().iter_mut().for_each(unit);
        p.autos.values_mut().for_each(unit);
        for v in [&mut p.mix, &mut p.gain, &mut p.morph, &mut p.glide] {
            unit(v);
        }
        Ok(p)
    }

    /// # Errors
    /// Never in practice: every value has a JSON form.
    pub fn to_json(&self) -> Result<String, PresetError> {
        Ok(serde_json::to_string_pretty(self)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dsp::cursor::Point;
    use crate::dsp::mod_dag::{Origin, Target, Trigger};
    use crate::dsp::spec::Engine;

    fn rich() -> Preset {
        let mut p = Preset {
            name: "Tides".into(),
            ..Preset::default()
        };
        p.scene.slots[1] = crate::dsp::scene::SlotScene::new(Engine::Grain);
        p.scene.slots[1].bank.add(
            Point {
                x: 0.123_456_79,
                y: 0.2,
                z: 0.3,
                flag: true,
            },
            8,
        );
        p.mods.connections = vec![
            Connection {
                from: Origin::Agitate(1),
                to: Dest::slot(0, Target::X),
                amount: 0.25,
            };
            3
        ];
        p.mods.peak[2].trigger = Trigger::Agitate(1);
        p.mods.autos.insert(63, Dest::slot(2, Target::Knob(3)));
        p.mods
            .set_expression(Dest::slot(0, Target::Y), Some("= bright * 0.5".into()));
        p.autos.insert(63, 0.75);
        p.grid[3] = Some(Box::new(p.scene));
        p
    }

    #[test]
    fn a_preset_survives_its_file() {
        let p = rich();
        let text = p.to_json().expect("serialises");
        let back = Preset::from_json(&text).expect("reads");
        // As text, because lanes without a cursor are not stored.
        assert_eq!(back.to_json().expect("serialises"), text);
        assert_eq!((&back.mods, &back.autos), (&p.mods, &p.autos));
        assert_eq!(
            back.scene.slots[1].bank.point(1),
            p.scene.slots[1].bank.point(1)
        );
    }

    #[test]
    fn a_scene_with_fewer_knobs_still_reads() {
        let mut slot = crate::dsp::scene::SlotScene::new(Engine::Loris);
        slot.knobs[7] = 0.0;
        let mut file = serde_json::to_value(slot).expect("serialises");
        // 0.1.2 had eleven, 0.1.1 eight.
        for had in [11, 8] {
            file["knobs"].as_array_mut().expect("knobs").truncate(had);
            let back: crate::dsp::scene::SlotScene =
                serde_json::from_value(file.clone()).expect("reads");
            assert_eq!(back.knobs, slot.knobs);
        }
    }

    #[test]
    fn modulation_follows_its_cursor() {
        let to = |lane| Dest::Slot {
            slot: 1,
            target: Target::X,
            lane: Some(lane),
        };
        let mut m = Mods::default();
        for lane in 0..3 {
            m.connections.push(Connection {
                from: Origin::Amp,
                to: to(lane),
                amount: f32::from(lane),
            });
        }
        m.autos.insert(0, to(2));
        m.set_expression(to(1), Some("amp".into()));
        m.drop_lane(0, 0);
        m.drop_lane(1, 1);
        let left: Vec<_> = m.connections.iter().map(|c| (c.to, c.amount)).collect();
        assert_eq!(left, [(to(0), 0.0), (to(1), 2.0)]);
        assert_eq!(m.autos[&0], to(1));
        assert_eq!(m.expressions, []);
    }

    #[test]
    fn files_that_are_not_presets_are_refused() {
        assert!(matches!(Preset::from_json("{"), Err(PresetError::Json(_))));
        assert!(matches!(
            Preset::from_json("{}"),
            Err(PresetError::NotAPreset)
        ));
        let newer = r#"{"format":"array-preset","version":9,"scene":"different"}"#;
        assert!(matches!(
            Preset::from_json(newer),
            Err(PresetError::TooNew(9))
        ));
    }

    #[test]
    fn a_hostile_preset_is_tamed() {
        let text = r#"{"format":"array-preset","version":1,"mix":7,
            "scene":{"feedback":-3,"slots":[{"mix":9,"bank":[{"x":5,"y":-1,"z":0.5}]},{},{}]},
            "mods":{"connections":[
                {"from":{"peak":0},"to":{"agitate":{"index":0,"param":0}},"amount":1},
                {"from":"amp","to":{"slot":{"slot":200,"target":"x"}},"amount":1},
                {"from":{"agitate":250},"to":{"slot":{"slot":0,"target":"x"}},"amount":1}],
              "autos":{"99":{"slot":{"slot":0,"target":"x"}}},
              "expressions":[{"to":{"slot":{"slot":0,"target":"x"}},"text":"1 +"}]}}"#;
        let p = Preset::from_json(text).expect("readable");
        assert_eq!(
            (p.mix, p.scene.feedback, p.scene.slots[0].mix),
            (1.0, 0.0, 1.0)
        );
        assert_eq!(
            (p.scene.slots[0].bank.x[0], p.scene.slots[0].bank.y[0]),
            (1.0, 0.0)
        );
        assert_eq!(p.mods.connections.len(), 1);
        assert!(p.mods.autos.is_empty() && p.mods.expressions.is_empty());
        // Whatever is left must run.
        let _ = p.mods.compile();
    }

    #[test]
    fn a_wav_file_comes_back() {
        let frames: Vec<[f32; 2]> = (0..1000)
            .map(|i| [(i as f32 * 0.1).sin() * 0.7, -0.25])
            .collect();
        let file = wav(&frames, 44_100);
        let (back, sr) = read_wav(&file).expect("a file");
        assert_eq!((back.len(), sr), (1000, 44_100));
        assert!(
            back.iter()
                .zip(&frames)
                .all(|(a, b)| (a[0] - b[0]).abs() < 1e-4)
        );
        for cut in 0..file.len().min(80) {
            let _ = read_wav(&file[..cut]);
        }
        assert!(read_wav(b"RIFF\xff\xff\xff\xffWAVEjunk\xff\xff\xff\xff").is_none());
    }

    #[test]
    fn a_frozen_capture_travels_with_the_patch() {
        let ring = SharedRing::new(100);
        ring.push([0.5, -0.5]);
        assert_eq!(Capture::of(&ring), None);
        ring.set_frozen(true);
        let c = Capture::of(&ring).expect("frozen");
        let other = SharedRing::new(100);
        assert!(c.restore(&other) && other.is_frozen());
        assert!((other.back(1)[0] - 0.5).abs() < 1e-4);
        assert!(!Capture { wav: "!".into() }.restore(&other));
    }
}
