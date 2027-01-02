//! Scales and chords the pad snaps to, and the ways it can spread cursors.

use crate::dsp::cursor::{Point, Rng, SlotBank, chord, even, harmonic};
use crate::dsp::spec::{Engine, Map, Spec};

pub struct Scale {
    pub name: &'static str,
    /// Semitones above the root.
    steps: &'static [f32],
}

/// The first does nothing; the last takes its notes from the last chord played.
pub static SCALES: [Scale; 13] = [
    scale("OFF", &[]),
    scale(
        "CHROM",
        &[0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0, 11.0],
    ),
    scale("MAJOR", &[0.0, 2.0, 4.0, 5.0, 7.0, 9.0, 11.0]),
    scale("MINOR", &[0.0, 2.0, 3.0, 5.0, 7.0, 8.0, 10.0]),
    scale("PENTA", &[0.0, 3.0, 5.0, 7.0, 10.0]),
    scale("WHOLE", &[0.0, 2.0, 4.0, 6.0, 8.0, 10.0]),
    scale("FIFTH", &[0.0, 7.0]),
    scale("MAJ7", &[0.0, 4.0, 7.0, 11.0]),
    scale("MIN7", &[0.0, 3.0, 7.0, 10.0]),
    scale("DOM7", &[0.0, 4.0, 7.0, 10.0]),
    scale("SUS4", &[0.0, 5.0, 7.0]),
    scale("DIM7", &[0.0, 3.0, 6.0, 9.0]),
    scale("MIDI", &[]),
];

const fn scale(name: &'static str, steps: &'static [f32]) -> Scale {
    Scale { name, steps }
}

pub const ROOTS: [&str; 12] = [
    "C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B",
];
/// C-1, MIDI note 0.
const NOTE_0_HZ: f32 = 8.175_799;

/// The notes the pad may snap to.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tones {
    /// Semitones above `root`, ascending, within an octave.
    steps: Vec<f32>,
    root: f32,
}

impl Tones {
    /// `chord` holds the last chord played, one bit per MIDI note.
    #[must_use]
    pub fn new(name: &str, root: u8, chord: u128) -> Self {
        if name == "MIDI" {
            let mut notes: Vec<u32> = (0..128).filter(|n| chord >> n & 1 == 1).collect();
            let lowest = notes.first().copied().unwrap_or(0);
            for n in &mut notes {
                *n = (*n - lowest) % 12;
            }
            notes.sort_unstable();
            notes.dedup();
            return Self {
                steps: notes.iter().map(|n| *n as f32).collect(),
                root: (lowest % 12) as f32,
            };
        }
        let steps = SCALES.iter().find(|s| s.name == name).map(|s| s.steps);
        Self {
            steps: steps.unwrap_or_default().to_vec(),
            root: f32::from(root),
        }
    }

    /// The nearest of the notes to `hz`; `hz` itself if there are none.
    #[must_use]
    pub fn snap(&self, hz: f32) -> f32 {
        let note = 12.0 * (hz / NOTE_0_HZ).log2() - self.root;
        self.nearest(note)
            .map_or(hz, |n| NOTE_0_HZ * ((n + self.root) / 12.0).exp2())
    }

    /// The step nearest to `note`, both in semitones above a root.
    fn nearest(&self, note: f32) -> Option<f32> {
        let octave = (note / 12.0).floor();
        (-1..=1)
            .flat_map(|o| {
                self.steps
                    .iter()
                    .map(move |s| (octave + o as f32) * 12.0 + s)
            })
            .min_by(|a, b| (a - note).abs().total_cmp(&(b - note).abs()))
    }

    /// `x` on `engine`'s horizontal axis, snapped if that is a pitch. An interval snaps to the
    /// steps of the scale, whatever its root.
    #[must_use]
    pub fn snap_x(&self, engine: Engine, axes: &[Spec; 3], x: f32) -> f32 {
        if !engine.x_is_pitch() || self.steps.is_empty() {
            return x;
        }
        let map = axes[0].map;
        let v = map.value(x);
        map.norm(if is_interval(map) {
            self.nearest(v).unwrap_or(v)
        } else {
            self.snap(v)
        })
    }

    fn chord(&self) -> &[f32] {
        if self.steps.is_empty() {
            &[0.0, 4.0, 7.0]
        } else {
            &self.steps
        }
    }
}

/// Whether an axis moves a pitch, in semitones, and is none itself.
fn is_interval(map: Map) -> bool {
    matches!(map, Map::Lin { unit: "st", .. })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Spread {
    Even,
    Harmonic,
    Chord,
}

/// Cursors a distributor makes of a single one, which alone cannot be spread.
const FROM_ONE: usize = 6;

/// Move the cursors of `bank` along the horizontal axis, from the lowest one up.
pub fn distribute(
    bank: &mut SlotBank,
    engine: Engine,
    axes: &[Spec; 3],
    how: Spread,
    tones: &Tones,
) {
    let max = engine.max_cursors();
    bank.active_count = bank.active_count.clamp(1, max);
    if bank.active_count == 1 {
        let one = bank.point(0);
        while bank.active_count < FROM_ONE.min(max) {
            bank.add(one, max);
        }
    }
    let n = bank.active_count;
    let map = axes[0].map;
    let lowest = bank.x.0[..n].iter().copied().fold(1.0, f32::min);
    let base = if is_interval(map) {
        (map.value(lowest) / 12.0).exp2()
    } else {
        // Zero distance or delay has no overtones.
        map.value(lowest).max(map.value(0.02))
    };
    let on_axis = |octaves: f32| {
        map.norm(if is_interval(map) {
            12.0 * octaves
        } else {
            octaves.exp2()
        })
    };
    let has_root = engine.x_is_pitch() && !is_interval(map) && !tones.steps.is_empty();
    let root = if how == Spread::Chord && has_root {
        // The scale's root nearest to the lowest cursor.
        let only_root = Tones {
            steps: vec![0.0],
            root: tones.root,
        };
        only_root.snap(base)
    } else {
        base
    }
    .log2();
    let x: Vec<f32> = match how {
        Spread::Even => even(n).map(|t| 0.06 + 0.88 * t).collect(),
        Spread::Harmonic => harmonic(n, root).map(on_axis).collect(),
        Spread::Chord => chord(n, root, tones.chord()).map(on_axis).collect(),
    };
    for (i, x) in x.into_iter().enumerate() {
        let p = bank.point(i);
        bank.place(i, Point { x, ..p });
    }
}

/// Where a cursor of LORIS that nobody moved rests in GEN and in MORPH. In MORPH the middle
/// leaves the sound as it is, and the place from GEN would make it lower and much quieter.
fn rest(mode: usize) -> [f32; 2] {
    if mode == 1 {
        [0.5; 2]
    } else {
        let [x, y, _] = Engine::Loris.axes();
        [x.default, y.default]
    }
}

/// LORIS goes `from` one mode `to` another: what still rests moves to where it rests there.
pub fn change_mode(bank: &mut SlotBank, from: usize, to: usize) {
    let (old, new) = (rest(from), rest(to));
    for (axis, (old, new)) in [&mut bank.x, &mut bank.y]
        .into_iter()
        .zip(old.into_iter().zip(new))
    {
        for v in &mut axis.0 {
            if (*v - old).abs() < 1e-6 {
                *v = new;
            }
        }
    }
}

/// Move every cursor towards a random place, by `amount`.
pub fn scatter(
    bank: &mut SlotBank,
    engine: Engine,
    axes: &[Spec; 3],
    amount: f32,
    tones: &Tones,
    rng: &mut Rng,
) {
    for i in 0..bank.active_count {
        let mut p = bank.point(i);
        for v in [&mut p.x, &mut p.y] {
            *v += (rng.unit() - *v) * amount;
        }
        // Gains stay in the upper half, so chance alone does not silence a cursor.
        p.z += (0.4 + 0.4 * rng.unit() - p.z) * amount;
        p.x = tones.snap_x(engine, axes, p.x);
        bank.place(i, p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cursor_at_rest_leaves_the_sound_alone_in_morph() {
        let start = crate::dsp::scene::SlotScene::new(Engine::Loris).bank;
        let mut bank = start;
        bank.y.0[1] = 0.8;
        change_mode(&mut bank, 0, 1);
        assert_eq!([bank.x.0[0], bank.y.0[0], bank.y.0[1]], [0.5, 0.5, 0.8]);
        change_mode(&mut bank, 1, 0);
        bank.y.0[1] = start.y.0[1];
        assert_eq!(bank, start);
    }

    fn note(hz: f32) -> f32 {
        69.0 + 12.0 * (hz / 440.0).log2()
    }

    #[test]
    fn pitches_snap_to_the_nearest_note() {
        let a_minor = Tones::new("MINOR", 9, 0);
        assert!((note(a_minor.snap(446.0)) - 69.0).abs() < 1e-3);
        // G#4 is not in A minor.
        let g_sharp = a_minor.snap(415.3 * 1.01);
        assert!((note(g_sharp) - 69.0).abs() < 1e-3, "{g_sharp}");
        assert_eq!(Tones::new("OFF", 0, 0).snap(431.0), 431.0);
        // An empty MIDI buffer must not lock the pad.
        assert_eq!(Tones::new("MIDI", 0, 0).snap(431.0), 431.0);
    }

    #[test]
    fn what_morph_moves_snaps_to_intervals() {
        let (e, axes) = (Engine::Loris, Engine::Loris.axes_in(true));
        let map = axes[0].map;
        // The root is a note, and has no say in how far tones move.
        let major = Tones::new("MAJOR", 9, 0);
        for (by, want) in [(0.2, 0.0), (3.2, 4.0), (-4.8, -5.0), (12.3, 12.0)] {
            let got = map.value(major.snap_x(e, axes, map.norm(by)));
            assert!((got - want).abs() < 1e-3, "{by} to {got}");
        }
        let mut b = SlotBank::from(vec![Point {
            x: map.norm(-12.0),
            y: 0.5,
            z: 0.5,
            flag: false,
        }]);
        distribute(&mut b, e, axes, Spread::Harmonic, &major);
        for (i, want) in [-12.0, 0.0, 7.019_55, 12.0].into_iter().enumerate() {
            assert!((map.value(b.x[i]) - want).abs() < 1e-3);
        }
        distribute(&mut b, e, axes, Spread::Chord, &Tones::new("MAJ7", 9, 0));
        for (i, want) in [-12.0, -8.0, -5.0, -1.0, 0.0].into_iter().enumerate() {
            assert!((map.value(b.x[i]) - want).abs() < 1e-3);
        }
    }

    #[test]
    fn the_midi_scale_is_the_last_chord() {
        let t = Tones::new("MIDI", 0, 1 << 62 | 1 << 65 | 1 << 81);
        for (hz, want) in [(300.0, 62.0), (340.0, 65.0), (445.0, 69.0)] {
            assert!((note(t.snap(hz)) - want).abs() < 1e-3, "{hz}");
        }
    }

    #[test]
    fn distributors_place_real_ratios() {
        let e = Engine::Reson;
        let map = e.axes()[0].map;
        let mut b = SlotBank::from(vec![Point {
            x: map.norm(110.0),
            y: 0.5,
            z: 0.5,
            flag: false,
        }]);
        distribute(&mut b, e, e.axes(), Spread::Harmonic, &Tones::default());
        assert_eq!(b.active_count, FROM_ONE);
        for h in 0..FROM_ONE {
            let hz = map.value(b.x[h]);
            assert!((hz / 110.0 - (h + 1) as f32).abs() < 1e-3, "{hz}");
        }
        distribute(
            &mut b,
            e,
            e.axes(),
            Spread::Chord,
            &Tones::new("MIN7", 9, 0),
        );
        let notes: Vec<i32> = (0..5)
            .map(|i| note(map.value(b.x[i])).round() as i32)
            .collect();
        assert_eq!(notes, [45, 48, 52, 55, 57]);
    }

    #[test]
    fn every_engine_can_be_distributed_and_scattered() {
        let mut rng = Rng::new(5);
        for e in Engine::ALL {
            for how in [Spread::Even, Spread::Harmonic, Spread::Chord] {
                let mut b = SlotBank::default();
                b.x[0] = 0.0;
                distribute(&mut b, e, e.axes_in(true), how, &Tones::new("MIN7", 2, 0));
                assert!(b.x.0.iter().all(|x| (0.0..=1.0).contains(x)), "{e:?}");
                distribute(&mut b, e, e.axes(), how, &Tones::new("MIN7", 2, 0));
                scatter(
                    &mut b,
                    e,
                    e.axes(),
                    1.0,
                    &Tones::new("MIN7", 2, 0),
                    &mut rng,
                );
                assert!(b.x.0.iter().all(|x| (0.0..=1.0).contains(x)), "{e:?}");
            }
        }
    }
}
