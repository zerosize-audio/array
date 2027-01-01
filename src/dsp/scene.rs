//! A scene: everything a GRID cell stores and morphs, as plain copyable data.

use serde::{Deserialize, Deserializer, Serialize, de::Error as _};

use super::cursor::{MAX_TAPS, SlotBank, TapLanes};
use super::spec::{Engine, KNOBS, LATER, LatencyRegime, Source, Topology};

pub const SLOTS: usize = 3;
/// The latency of every spectral stage, and the plugin's in the SPECTRAL regime.
pub const SPECTRAL_LATENCY: usize = 2048;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct SlotScene {
    pub engine: Engine,
    pub on: bool,
    pub source: Source,
    /// Y and Z trade places on the pad.
    pub swap: bool,
    #[serde(deserialize_with = "knobs")]
    pub knobs: [f32; KNOBS],
    pub mix: f32,
    pub spread: f32,
    pub bank: SlotBank,
}

/// Scenes from before there were as many knobs hold fewer.
fn knobs<'de, D: Deserializer<'de>>(d: D) -> Result<[f32; KNOBS], D::Error> {
    let stored = Vec::<f32>::deserialize(d)?;
    if stored.len() > KNOBS {
        return Err(D::Error::invalid_length(stored.len(), &"at most 11 knobs"));
    }
    let mut knobs = [0.0; KNOBS];
    knobs[KNOBS - LATER.len()..].copy_from_slice(&LATER);
    knobs[..stored.len()].copy_from_slice(&stored);
    Ok(knobs)
}

impl Default for SlotScene {
    fn default() -> Self {
        Self::new(Engine::default())
    }
}

impl SlotScene {
    #[must_use]
    pub fn new(engine: Engine) -> Self {
        let axes = engine.axes();
        let mut bank = SlotBank::default();
        bank.x.0.fill(axes[0].default);
        bank.y.0.fill(axes[1].default);
        bank.z.0.fill(axes[2].default);
        Self {
            engine,
            on: true,
            source: Source::Main,
            swap: false,
            knobs: engine.default_knobs(),
            mix: 1.0,
            spread: 0.5,
            bank,
        }
    }

    /// Lanes in use, within what the engine can run.
    #[must_use]
    pub fn count(&self) -> usize {
        self.bank.active_count.min(self.engine.max_cursors())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Scene {
    pub topology: Topology,
    pub feedback: f32,
    pub slots: [SlotScene; SLOTS],
}

impl Default for Scene {
    fn default() -> Self {
        Self {
            topology: Topology::Serial,
            feedback: 0.3,
            slots: [Engine::Reson, Engine::Tape, Engine::Space].map(SlotScene::new),
        }
    }
}

/// What cannot be morphed: a change needs the other voice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Structure {
    pub topology: Topology,
    pub engines: [Engine; SLOTS],
    pub latency: LatencyPlan,
}

/// Which slots run their spectral form, and the delays that keep every path aligned.
///
/// The host is promised a constant latency, so a path may hold one spectral stage only: later
/// slots on the same path fall back to their zero-latency form (CHISEL to MIN-PHASE, LORIS to
/// GEN), and a path without one is padded.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LatencyPlan {
    pub spectral: [bool; SLOTS],
    /// Delay of slot A's and slot B's output before they are summed (or B's and C's).
    pub branch: [usize; 2],
    /// Delay of the wet sum, up to the promised latency.
    pub wet: usize,
    /// What the host is told; the dry path is delayed by it.
    pub total: usize,
}

impl LatencyPlan {
    #[must_use]
    pub fn new(regime: LatencyRegime, topology: Topology, wants: [bool; SLOTS]) -> Self {
        if regime == LatencyRegime::Realtime {
            return Self::default();
        }
        let [a, b, c] = wants;
        let lat = |on: bool| if on { SPECTRAL_LATENCY } else { 0 };
        let (spectral, branch, path) = match topology {
            Topology::Serial => ([a, b && !a, c && !a && !b], [0, 0], lat(a || b || c)),
            // The loop must stay short, or the feedback turns into a 43 ms echo; and one
            // spectral stage inside it would smear itself on every pass.
            Topology::FeedbackLoop => ([false; SLOTS], [0, 0], 0),
            // B only excites A, so it is not on the path; late, it would excite the past.
            Topology::CrossExcite => ([a, false, c && !a], [0, 0], lat(a || c)),
            Topology::ParallelMerge => {
                let sum = lat(a).max(lat(b));
                (
                    [a, b, c && sum == 0],
                    [sum - lat(a), sum - lat(b)],
                    sum.max(lat(c)),
                )
            }
            Topology::SplitDual => {
                let (b, c) = (b && !a, c && !a);
                let sum = lat(b).max(lat(c));
                ([a, b, c], [sum - lat(b), sum - lat(c)], lat(a) + sum)
            }
        };
        Self {
            spectral,
            branch,
            wet: SPECTRAL_LATENCY - path,
            total: SPECTRAL_LATENCY,
        }
    }
}

impl Scene {
    /// Bring values from outside (a file, a host) into range.
    pub fn sanitize(&mut self) {
        let unit = |v: &mut f32| {
            *v = if v.is_finite() {
                v.clamp(0.0, 1.0)
            } else {
                0.0
            }
        };
        unit(&mut self.feedback);
        for s in &mut self.slots {
            s.knobs.iter_mut().for_each(unit);
            unit(&mut s.mix);
            unit(&mut s.spread);
        }
    }

    #[must_use]
    pub fn structure(&self, regime: LatencyRegime) -> Structure {
        let wants = std::array::from_fn(|s| {
            let slot = &self.slots[s];
            slot.engine.wants_spectral(&slot.knobs)
        });
        Structure {
            topology: self.topology,
            engines: std::array::from_fn(|s| self.slots[s].engine),
            latency: LatencyPlan::new(regime, self.topology, wants),
        }
    }

    /// Take over every field in which `live` differs from what it was at `last`.
    ///
    /// The audio thread keeps the scene it plays apart from the host's parameters, because a
    /// GRID cell triggered by MIDI cannot write those. A control the user moves afterwards
    /// still wins, one field at a time.
    pub fn follow(&mut self, live: &Self, last: &Self) {
        fn take<T: PartialEq + Copy>(mine: &mut T, live: T, last: T) {
            if live != last {
                *mine = live;
            }
        }
        take(&mut self.topology, live.topology, last.topology);
        take(&mut self.feedback, live.feedback, last.feedback);
        for s in 0..SLOTS {
            let (me, live, last) = (&mut self.slots[s], &live.slots[s], &last.slots[s]);
            take(&mut me.engine, live.engine, last.engine);
            take(&mut me.on, live.on, last.on);
            take(&mut me.source, live.source, last.source);
            take(&mut me.swap, live.swap, last.swap);
            take(&mut me.mix, live.mix, last.mix);
            take(&mut me.spread, live.spread, last.spread);
            for k in 0..KNOBS {
                take(&mut me.knobs[k], live.knobs[k], last.knobs[k]);
            }
            if live.bank != last.bank {
                let (mine, live, last) = (&mut me.bank, &live.bank, &last.bank);
                take(&mut mine.active_count, live.active_count, last.active_count);
                for i in 0..MAX_TAPS {
                    take(&mut mine.x[i], live.x[i], last.x[i]);
                    take(&mut mine.y[i], live.y[i], last.y[i]);
                    take(&mut mine.z[i], live.z[i], last.z[i]);
                    take(&mut mine.flag[i], live.flag[i], last.flag[i]);
                }
            }
        }
    }
}

/// The scene `t` (0..=1) of the way between two of the same structure, and how much of each
/// cursor there is. A cursor only one of them has keeps its place and fades.
#[must_use]
pub fn blend(from: &Scene, to: &Scene, t: f32) -> (Scene, [TapLanes; SLOTS]) {
    let mix = |a: f32, b: f32| a + (b - a) * t;
    let near = if t < 0.5 { from } else { to };
    let mut out = *near;
    out.feedback = mix(from.feedback, to.feedback);
    let mut weights = [TapLanes::ZERO; SLOTS];
    for s in 0..SLOTS {
        let (a, b, o) = (&from.slots[s], &to.slots[s], &mut out.slots[s]);
        o.mix = mix(a.mix, b.mix);
        o.spread = mix(a.spread, b.spread);
        for (k, spec) in o.engine.knobs().iter().enumerate() {
            if !spec.map.is_stepped() {
                o.knobs[k] = mix(a.knobs[k], b.knobs[k]);
            }
        }
        let (na, nb) = (a.count(), b.count());
        o.bank.active_count = na.max(nb);
        for i in 0..na.max(nb) {
            let (pa, pb) = match (i < na, i < nb) {
                (true, true) => (&a.bank, &b.bank),
                (true, false) => (&a.bank, &a.bank),
                (false, _) => (&b.bank, &b.bank),
            };
            o.bank.x[i] = mix(pa.x[i], pb.x[i]);
            o.bank.y[i] = mix(pa.y[i], pb.y[i]);
            o.bank.z[i] = mix(pa.z[i], pb.z[i]);
            o.bank.flag[i] = if t < 0.5 { pa.flag[i] } else { pb.flag[i] };
            weights[s][i] = mix(f32::from(i < na), f32::from(i < nb));
        }
    }
    (out, weights)
}

/// The curve of a morph: eases in and out.
#[inline]
#[must_use]
pub fn smoothstep(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_path_has_the_promised_latency() {
        let topologies = [
            Topology::Serial,
            Topology::ParallelMerge,
            Topology::SplitDual,
            Topology::CrossExcite,
            Topology::FeedbackLoop,
        ];
        for topology in topologies {
            for bits in 0..8 {
                let wants = [bits & 1 != 0, bits & 2 != 0, bits & 4 != 0];
                let p = LatencyPlan::new(LatencyRegime::Spectral, topology, wants);
                let [a, b, c] = p.spectral.map(|s| if s { SPECTRAL_LATENCY } else { 0 });
                let paths = match topology {
                    Topology::Serial | Topology::FeedbackLoop => vec![a + b + c],
                    Topology::CrossExcite => {
                        assert_eq!(b, 0);
                        vec![a + c]
                    }
                    Topology::ParallelMerge => {
                        vec![a + p.branch[0] + c, b + p.branch[1] + c]
                    }
                    Topology::SplitDual => vec![a + b + p.branch[0], a + c + p.branch[1]],
                };
                for path in paths {
                    assert_eq!(path + p.wet, p.total, "{topology:?} {wants:?}");
                }
                assert_eq!(p.total, SPECTRAL_LATENCY);
                assert!((0..3).all(|s| !p.spectral[s] || wants[s]));
            }
        }
        let none = LatencyPlan::new(LatencyRegime::Realtime, Topology::Serial, [true; 3]);
        assert_eq!(none, LatencyPlan::default());
    }

    #[test]
    fn surplus_cursors_fade_where_they_are() {
        let mut a = Scene::default();
        let mut b = a;
        a.slots[0].bank.active_count = 1;
        b.slots[0].bank.active_count = 3;
        a.slots[0].bank.x[0] = 0.2;
        b.slots[0].bank.x[0] = 0.4;
        b.slots[0].bank.x[2] = 0.9;
        let (mid, w) = blend(&a, &b, 0.5);
        assert!((mid.slots[0].bank.x[0] - 0.3).abs() < 1e-6);
        assert_eq!(mid.slots[0].bank.x[2], 0.9);
        assert_eq!((w[0][0], w[0][1], w[0][2], w[0][3]), (1.0, 0.5, 0.5, 0.0));
        assert_eq!(blend(&a, &b, 1.0).0.slots[0].bank.active_count, 3);
        let (end, w) = blend(&b, &a, 1.0);
        assert_eq!((end.slots[0].bank.x[0], w[0][2]), (0.2, 0.0));
    }

    #[test]
    fn only_moved_controls_override_a_recalled_scene() {
        let last = Scene::default();
        let mut playing = last;
        playing.slots[0].knobs = [0.9; KNOBS];
        playing.slots[1].bank.x[3] = 0.77;
        let mut live = last;
        live.slots[0].knobs[2] = 0.25;
        playing.follow(&live, &last);
        assert_eq!(playing.slots[0].knobs[2], 0.25);
        assert_eq!(playing.slots[0].knobs[1], 0.9);
        assert_eq!(playing.slots[1].bank.x[3], 0.77);
    }
}
