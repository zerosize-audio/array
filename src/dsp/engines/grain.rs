//! GRAIN: eight pitch-shifting delay heads, each two overlapping grains.
//!
//! When a grain starts, Detect looks for the splice point that lines it up with the grain
//! already sounding (normalised cross-correlation), so a sustained tone shifts without beating.
//! Without it, short windows stamp their own rate on the sound.

use super::{Context, Frame, Process, Stereo};
use crate::dsp::cursor::{Lanes, SUB_BLOCK, stereo_gains};
use crate::dsp::filter::{Glide, Ramp, sin_turns, soft_clip};
use crate::dsp::ring::{Ring, hermite, mix_at_cubic};
use crate::dsp::spec::{Engine, knob::grain as k};
use std::f32::consts::{PI, TAU};

const N: usize = 8;
/// The voices: the heads, then the other ear of a lone one.
const V: usize = N + 1;
const E: Engine = Engine::Grain;
/// The longest delay.
const REACH: f32 = 10.0;
/// The longest stretch of audio one grain may cover.
const SPAN: f32 = 2.0;
/// What a frozen head keeps to itself.
const FROZEN: f32 = SPAN + 0.1;
/// Frames copied into a frozen head per sub-block, so freezing never causes a spike.
const COPY: usize = 4096;
/// Samples compared per splice candidate.
const MATCH: usize = 64;
/// Half of the widest search for a splice, in seconds. All of it holds a period of 42 Hz.
const SEARCH: f32 = 0.012;
/// What a candidate loses at the far end of the search: of equal ones the nearest wins.
const FAR: f32 = 0.05;
/// A RATE nearer to zero than this stands still.
const STILL: f32 = 0.03;
/// Grains faster than this are read in smaller steps and filtered, so that what they push past
/// the top does not fold back.
const DENSE: f64 = 1.1;
/// The fastest: four octaves up at a RATE of 200 %.
const MOST: usize = 32;
/// What counts as sound: -70 dBFS. Music at -50 dBFS is well above it.
const SOUND: f32 = 3.2e-4;
/// Seconds that a sound goes on after its last peak, so that a low wave has no gaps.
const RINGS: f32 = 0.01;
/// The least share of a loop that has to be sound: one in so many.
const SHARE: i64 = 8;
/// Samples that a grain stays behind the write head, for the interpolation.
const MARGIN: f64 = 4.0;

#[derive(Clone, Copy, Debug, Default)]
struct Grain {
    pos: f64,
    rate: f64,
    /// Reads per sample. A grain without any is silent.
    reads: usize,
    /// Reads the frozen loop. A grain ends on what it began on, whatever happens to FREEZE: the
    /// loop has nothing after its end, and what it was copied from is overwritten in time.
    is_held: bool,
}

/// An eighth-order Butterworth low-pass whose four sections run side by side: each takes what
/// the one before it gave a read ago. Three reads are at most three samples late, and a fast
/// grain makes up to 32 of them per sample.
#[derive(Clone, Copy, Debug, Default)]
struct Steep {
    z: [[f32; 4]; 2],
    y: [f32; 4],
}

/// The coefficients of a [`Steep`]: `b`, `a1` and `a2` of each section.
#[derive(Clone, Copy, Debug)]
struct Cutoff([[f32; 4]; 3]);

impl Cutoff {
    /// `hz` as a share of the sample rate, below 0.5.
    fn new(hz: f32) -> Self {
        let k = (PI * hz).tan();
        let damp: [f32; 4] = std::array::from_fn(|i| 2.0 * (TAU * (2 * i + 1) as f32 / 32.0).cos());
        let n = damp.map(|d| 1.0 / (1.0 + k * (d + k)));
        Self([
            n.map(|n| k * k * n),
            n.map(|n| 2.0 * (k * k - 1.0) * n),
            std::array::from_fn(|i| (1.0 - k * (damp[i] - k)) * n[i]),
        ])
    }
}

impl Steep {
    #[inline(always)]
    fn tick(&mut self, x: f32, Cutoff([b, a1, a2]): &Cutoff) -> f32 {
        let v = [x, self.y[0], self.y[1], self.y[2]];
        for i in 0..4 {
            let y = b[i] * v[i] + self.z[0][i];
            self.z[0][i] = 2.0 * b[i] * v[i] - a1[i] * y + self.z[1][i];
            self.z[1][i] = b[i] * v[i] - a2[i] * y;
            self.y[i] = y;
        }
        self.y[3]
    }
}

/// One head's private copy of the audio it froze.
struct Frozen {
    data: Box<[Stereo]>,
    /// Absolute position of `data[0]` on the live ring.
    from: i64,
    copied: usize,
    on: bool,
}

impl Frozen {
    fn new(len: usize) -> Self {
        Self {
            data: vec![[0.0; 2]; len].into_boxed_slice(),
            from: 0,
            copied: 0,
            on: false,
        }
    }
}

/// Where one channel of the live rings holds sound: for every sub-block, how many before it did.
/// Two looks tell how much sound there is between them.
struct Heard {
    before: Box<[u32]>,
    count: u32,
    /// Of the sub-block that is running.
    peak: f32,
    rings: u32,
    ring_for: u32,
}

impl Heard {
    fn new(len: usize, sr: f32) -> Self {
        Self {
            before: vec![0; len / SUB_BLOCK + 2].into_boxed_slice(),
            count: 0,
            peak: 0.0,
            rings: 0,
            ring_for: (RINGS * sr) as u32 / SUB_BLOCK as u32 + 1,
        }
    }

    fn reset(&mut self) {
        (self.count, self.peak, self.rings) = (0, 0.0, 0);
    }

    /// The sub-block that ends at `head` is over.
    fn close(&mut self, head: i64) {
        self.rings = if self.peak > SOUND {
            self.ring_for
        } else {
            self.rings.saturating_sub(1)
        };
        self.peak = 0.0;
        self.count += u32::from(self.rings > 0 && head > 0);
        self.before[(head as usize / SUB_BLOCK) % self.before.len()] = self.count;
    }

    /// Sub-blocks with sound among the `blocks` from sub-block `from` on. All must be over and
    /// in the memory.
    fn within(&self, from: i64, blocks: i64) -> i64 {
        let at = |block: i64| self.before[block.max(0) as usize % self.before.len()];
        i64::from(at(from + blocks) - at(from))
    }
}

pub struct GrainHeads {
    sr: f32,
    /// The longest step between the reads of a fast grain. At 176 kHz and above, every second
    /// sample holds all there is to hear.
    stride: f64,
    live: [Ring; 2],
    heard: [Heard; 2],
    frozen: [Frozen; N],
    grains: [[Grain; 2]; N],
    limits: [[Steep; 2]; V],
    /// Which grain of a head fades in; the other one fades out.
    turn: [usize; N],
    /// How far they are, 0..1, and the step per sample. They share it, so that together they
    /// stay at full level while WINDOW moves.
    fade: [f64; N],
    step: [f64; N],
    /// By the number of reads per sample.
    cutoffs: [Cutoff; MOST + 1],
    delay: Lanes<N>,
    rate: Lanes<N>,
    window: Lanes<N>,
    detect: f32,
    /// The audio that a splice is looked for in.
    searched: Box<[f32]>,
    level: Ramp<V>,
    /// How a voice couples to the channels, in and out.
    left: Ramp<V>,
    right: Ramp<V>,
    /// What a head hears when it looks for a splice.
    listen: [Stereo; N],
    feedback: Glide,
    /// Raises what goes into the saturator of the loop, and lowers it after.
    push: Glide,
    headroom: Glide,
    rotate: Glide,
    back: Stereo,
    lanes: usize,
    /// Heads that run: one that was just taken away still has to fall silent.
    running: usize,
    fresh: bool,
}

impl GrainHeads {
    #[must_use]
    pub fn new(sr: f32) -> Self {
        // A grain starts up to one span behind the delay and searches a little further.
        let len = ((REACH + 2.0 * SPAN + 0.1) * sr) as usize;
        Self {
            sr,
            stride: if sr < 176_000.0 { 1.0 } else { 2.0 },
            live: [0, 1].map(|_| Ring::new(len)),
            heard: [0, 1].map(|_| Heard::new(len, sr)),
            frozen: std::array::from_fn(|_| Frozen::new((FROZEN * sr) as usize)),
            grains: [[Grain::default(); 2]; N],
            limits: [[Steep::default(); 2]; V],
            turn: [0; N],
            fade: [0.0; N],
            step: [0.0; N],
            cutoffs: std::array::from_fn(|reads| Cutoff::new(0.42 / reads.max(1) as f32)),
            delay: Lanes::ZERO,
            rate: Lanes::ZERO,
            window: Lanes::splat(1.0),
            detect: 0.0,
            searched: vec![0.0; (4.0 * SEARCH * sr) as usize + 2 * MATCH].into_boxed_slice(),
            level: Ramp::default(),
            left: Ramp::default(),
            right: Ramp::default(),
            listen: [[1.0, 0.0]; N],
            feedback: Glide::default(),
            push: Glide::default(),
            headroom: Glide::default(),
            rotate: Glide::default(),
            back: [0.0; 2],
            lanes: 0,
            running: 0,
            fresh: true,
        }
    }

    /// What `gains` pick up at `pos` for head `i`: a live ring position, or an offset into the
    /// frozen loop if it `is_held`.
    #[inline(always)]
    fn read(&self, i: usize, gains: Stereo, is_held: bool, pos: f64) -> f32 {
        if !is_held {
            return mix_at_cubic(&self.live, gains, pos);
        }
        let [l, r] = gains;
        let base = pos.floor();
        let from = base as i64 - 1;
        let frozen = &self.frozen[i];
        let p: [f32; 4] = if let Some(four) = usize::try_from(from)
            .ok()
            .and_then(|from| frozen.data[..frozen.copied].get(from..)?.first_chunk::<4>())
        {
            four.map(|[a, b]| l * a + r * b)
        } else {
            std::array::from_fn(|j| {
                let [a, b] = self.sample(i, true, from + j as i64);
                l * a + r * b
            })
        };
        hermite(p, (pos - base) as f32)
    }

    /// One frame of what head `i` reads.
    #[inline(always)]
    fn sample(&self, i: usize, is_held: bool, at: i64) -> Stereo {
        let frozen = &self.frozen[i];
        if !is_held {
            return [0, 1].map(|c| self.live[c].at(at));
        }
        let at = at.clamp(0, frozen.data.len() as i64 - 1);
        if (at as usize) < frozen.copied {
            frozen.data[at as usize]
        } else {
            [0, 1].map(|c| self.live[c].at(frozen.from + at))
        }
    }

    /// The grains of head `i` that fade in and out, as voice `v` hears them.
    #[inline(always)]
    fn hear(&mut self, i: usize, v: usize) -> [f32; 2] {
        let gains = [self.left.now[v], self.right.now[v]];
        let pair = [self.turn[i], self.turn[i] ^ 1];
        let grains = pair.map(|j| self.grains[i][j]);
        let most = grains[0].reads.max(grains[1].reads);
        if most <= 1 {
            return grains.map(|g| match g.reads {
                0 => 0.0,
                _ => self.read(i, gains, g.is_held, g.pos),
            });
        }
        let mut limits = pair.map(|j| self.limits[v][j]);
        let steps = grains.map(|g| g.rate / g.reads.max(1) as f64);
        let mut heard = [0.0; 2];
        // From behind, because ahead may be the write head. Both in one loop, because one alone
        // mostly waits for its own filter.
        for back in (0..most).rev() {
            for j in 0..2 {
                let g = &grains[j];
                if back < g.reads {
                    let x = self.read(i, gains, g.is_held, g.pos - steps[j] * back as f64);
                    heard[j] = if g.reads == 1 {
                        x
                    } else {
                        limits[j].tick(x, &self.cutoffs[g.reads])
                    };
                }
            }
        }
        for (j, limit) in pair.into_iter().zip(limits) {
            self.limits[v][j] = limit;
        }
        heard
    }

    /// Make head `i` ready to start `wait` samples from now.
    fn start(&mut self, i: usize, wait: usize) {
        self.grains[i] = [Grain::default(); 2];
        self.step[i] = 2.0 / f64::from(self.window[i]);
        self.fade[i] = 1.0 - wait as f64 * self.step[i];
        self.frozen[i].on = false;
    }

    fn freeze(&mut self, i: usize, on: bool) {
        let f = &self.frozen[i];
        if on == f.on {
            return;
        }
        if on {
            // A grain of the last freeze is still reading the loop: let it finish.
            if self.grains[i].iter().any(|g| g.is_held) {
                return;
            }
            let len = f.data.len() as i64;
            let from = self.live[0].head() - i64::from(self.delay[i] as i32).max(len);
            // What is silent is not worth holding: wait for a sound, and until the loop begins
            // with it. Until then the head goes on as a delay.
            let [first, last, want] = self.loop_ends(i);
            let span = f64::from(self.window[i]) * f64::from(self.rate[i]);
            let start = want.min(last).max(first) + span.min(0.0);
            let block = (from + start as i64).div_euclid(SUB_BLOCK as i64);
            let blocks = (span.abs() as i64 / SUB_BLOCK as i64).max(1);
            let is_sound = |(heard, gain): (&Heard, f32)| {
                gain > 0.1
                    && heard.within(block, 1) > 0
                    && heard.within(block, blocks) * SHARE >= blocks
            };
            if !self.heard.iter().zip(self.listen[i]).any(is_sound) {
                return;
            }
            let f = &mut self.frozen[i];
            (f.from, f.copied) = (from, 0);
        }
        self.frozen[i].on = on;
    }

    /// Where a grain in the loop of head `i` may start at the earliest and the latest, so that it
    /// does not run over the ends, and where DELAY wants it.
    fn loop_ends(&self, i: usize) -> [f64; 3] {
        let span = f64::from(self.window[i]) * f64::from(self.rate[i]);
        let len = self.frozen[i].data.len() as f64;
        [
            MARGIN - span.min(0.0),
            len - MARGIN - span.max(0.0),
            len - f64::from(self.delay[i]),
        ]
    }

    /// Start the next grain of head `i`.
    fn launch(&mut self, i: usize) {
        let window = f64::from(self.window[i]);
        let rate = f64::from(self.rate[i]);
        let delay = f64::from(self.delay[i]);
        let is_held = self.frozen[i].on;
        let (head, len) = (self.live[0].head() as f64, self.frozen[i].data.len() as f64);
        // A grain faster than real time must not catch the write head.
        let [first, last, want] = if is_held {
            self.loop_ends(i)
        } else {
            let lead = (window * (rate - 1.0)).max(0.0);
            [f64::NEG_INFINITY, head - MARGIN - lead, head - delay]
        };
        // On a whole sample, so that a splice is a whole number of them away.
        let mut pos = want.min(last).max(first).round();
        let old = self.grains[i][self.turn[i]];
        if self.detect > 0.0 && old.reads > 0 {
            pos += self.splice(i, old, pos, [pos - first, last - pos]);
        }

        // The one before fades out over the same time. It was sent off with the window of then,
        // so a longer one now may have to wait for the next grain.
        let room = match (old.is_held, old.rate) {
            _ if old.reads == 0 => f64::INFINITY,
            (true, r) if r < 0.0 => (old.pos - MARGIN) / -r,
            (true, r) => (len - MARGIN - old.pos) / r,
            (false, r) if r > 1.0 => (head - MARGIN - old.pos) / (r - 1.0),
            (false, _) => f64::INFINITY,
        };
        self.step[i] = (0.5 * window).min(room).max(8.0).recip();

        self.turn[i] ^= 1;
        let turn = self.turn[i];
        self.grains[i][turn] = Grain {
            pos,
            rate,
            reads: if rate.abs() > DENSE {
                ((rate.abs() / self.stride).ceil() as usize).clamp(2, MOST)
            } else {
                1
            },
            is_held,
        };
        self.limits[i][turn] = Steep::default();
        if i == 0 {
            self.limits[N][turn] = Steep::default();
        }
    }

    /// The offset from `pos` where the audio looks most like what `old` is about to play. There
    /// is `room` for so many samples back and ahead.
    fn splice(&mut self, i: usize, old: Grain, pos: f64, room: [f64; 2]) -> f64 {
        let widest = (self.window[i] * 0.25).min(SEARCH * self.sr);
        // DETECT is how far it looks, and with that how low a note it can line up: 50 % reaches
        // the middle of a voice, all of it a low bass.
        let reach = (widest * self.detect * self.detect) as i32;
        if widest < 4.0 || reach < 1 {
            return 0.0;
        }
        // As far ahead as back. What does not fit ahead is looked for further back, because a
        // low note needs all of the search.
        let ahead = reach.min(room[1] as i32).max(0);
        let back = (2 * reach - ahead).min(room[0].min(1e6) as i32).max(0);
        // Compare over a stretch as long as the widest search, sparsely: enough to line up the
        // strongest period without costing more than a few microseconds.
        let stride = (widest as usize * 2 / MATCH).max(1);
        let stretch = (MATCH * stride) as i64;
        let is_held = self.frozen[i].on;
        let end = |held: bool| {
            if held {
                self.frozen[i].data.len() as i64
            } else {
                self.live[0].head()
            }
        };
        // Near the write head, both are compared by what comes before instead.
        let pos = pos as i64;
        let over = (pos + i64::from(ahead) + stretch - end(is_held))
            .max(old.pos as i64 + 2 + stretch - end(old.is_held))
            .max(0);
        let gains = self.listen[i];
        let reference: [f32; MATCH] = std::array::from_fn(|j| {
            let at = old.pos + (j * stride) as f64 - over as f64;
            self.read(i, gains, old.is_held, at)
        });
        // All candidates overlap, so what they are made of is read once.
        let mut searched = std::mem::take(&mut self.searched);
        let used = ((back + ahead) as usize + MATCH * stride).min(searched.len());
        let searched_from = pos - over - i64::from(back);
        for (at, v) in (searched_from..).zip(&mut searched[..used]) {
            let [l, r] = self.sample(i, is_held, at);
            *v = gains[0] * l + gains[1] * r;
        }
        let score = |offset: i32| {
            let (mut dot, mut energy) = (0.0_f32, 1e-9_f32);
            let candidate = searched[(back + offset) as usize..used]
                .iter()
                .step_by(stride);
            for (r, v) in reference.iter().zip(candidate) {
                dot += r * v;
                energy += v * v;
            }
            dot / energy.sqrt()
        };
        let coarse = (reach / 48).max(1);
        let best = |home: i32, [from, to]: [i32; 2], step: i32, far: f32| {
            // Equal candidates (silence, a steady level) leave the grain where it was asked for.
            let mut top = (score(home) + 1e-6, home);
            let mut o = from;
            while o <= to {
                let s = score(o) * (1.0 - far * o.abs() as f32);
                if s > top.0 {
                    top = (s, o);
                }
                o += step;
            }
            top.1
        };
        let rough = best(0, [-back, ahead], coarse, FAR / (2 * reach) as f32);
        let near = [(rough - coarse).max(-back), (rough + coarse).min(ahead)];
        let found = best(rough, near, 1, 0.0);
        self.searched = searched;
        f64::from(found)
    }
}

impl Process for GrainHeads {
    fn reset(&mut self) {
        self.live.iter_mut().for_each(Ring::reset);
        self.heard.iter_mut().for_each(Heard::reset);
        self.back = [0.0; 2];
        self.fresh = true;
    }

    fn control(&mut self, f: &Frame, cx: &Context) {
        let axes = E.axes();
        let lanes = f.lanes.min(N);
        let head = self.live[0].head();
        self.heard.iter_mut().for_each(|h| h.close(head));
        let started = if self.fresh { 0 } else { self.lanes };
        let synced = f.step(E, k::PSI) == 1 && cx.confidence > 0.3;
        let mut level = Lanes::ZERO;
        let (mut left, mut right) = (Lanes::ZERO, Lanes::ZERO);
        for i in 0..lanes {
            self.delay[i] = axes[0].map.value(f.x[i]) * self.sr;
            let shift = axes[1].map.value(f.y[i]);
            let rate = f.lane_knob(E, k::RATE, i) * 0.01;
            // What stands still repeats one moment at its own pitch.
            let is_still = shift.is_infinite() || rate.abs() < STILL;
            let speed = if rate.abs() < STILL { 1.0 } else { rate };
            let pitch = if shift.is_infinite() { 0.0 } else { shift };
            self.rate[i] = speed * (pitch / 12.0).exp2();
            // Two grains overlap, so a window of two periods starts one grain per period.
            let window = if synced {
                2.0 * self.sr / cx.f0.max(20.0)
            } else {
                f.lane_knob(E, k::WINDOW, i) * 0.001 * self.sr
            };
            let most = SPAN * self.sr / self.rate[i].abs().max(1.0);
            self.window[i] = window.clamp(16.0, most.max(16.0));
            level[i] = f.gain(E, i);
            [left[i], right[i]] = stereo_gains(i, f.spread[i]);
            self.listen[i] = f.stereo(i);
            if i >= started {
                // One after another, so that they do not all search in the same sub-block.
                self.start(i, (i - started) * SUB_BLOCK);
            }
            self.freeze(i, f.flag[i] || is_still);
            let frozen = &mut self.frozen[i];
            if frozen.on {
                let end = (frozen.copied + COPY).min(frozen.data.len());
                for at in frozen.copied..end {
                    frozen.data[at] = [0, 1].map(|c| self.live[c].at(frozen.from + at as i64));
                }
                frozen.copied = end;
            }
        }
        // A cursor on its own has an ear for each channel, so that the sound stays as wide as it
        // was. As a second one fades in, the first goes over to what SPREAD gives it, and its
        // other ear closes.
        let alone = 1.0 - f.weight[1];
        left[0] += (1.0 - left[0]) * alone;
        right[0] *= 1.0 - alone;
        (left[N], right[N]) = (0.0, 1.0);
        level[N] = level[0] * alone;
        self.running = lanes.max(started);
        self.lanes = lanes;
        self.detect = f.knobs[k::DETECT][0];
        // The most that one round can give back, whatever the sound and the delays: no number
        // of heads starts a howl, and heads that share no channel do not weaken each other.
        let (mut ll, mut lr, mut rr) = (0.0_f32, 0.0_f32, 0.0_f32);
        for v in 0..V {
            ll += level[v] * left[v] * left[v];
            lr += level[v] * left[v] * right[v];
            rr += level[v] * right[v] * right[v];
        }
        let most = 0.5 * (ll + rr) + (0.5 * (ll - rr)).hypot(lr);
        let most = most.max(1.0);
        self.feedback
            .aim(f.knob(E, k::FEEDBACK) * 0.01 / most, self.fresh);
        // Many heads sing louder together than one, so they meet the saturator earlier.
        self.push.aim(most.sqrt(), self.fresh);
        self.level.aim(&level, self.fresh);
        self.left.aim(&left, self.fresh);
        self.right.aim(&right, self.fresh);
        self.headroom.aim(f.headroom(), self.fresh);
        self.rotate.aim(f.knobs[k::ROTATE][0], self.fresh);
        self.fresh = false;
    }

    fn process(&mut self, main: &[Stereo], _side: &[Stereo], out: &mut [Stereo]) {
        let has_ear = self.level.now[N].max(self.level.end()[N]) > 1e-6;
        for (x, out) in main.iter().zip(out) {
            for c in 0..2 {
                let v = x[c] + self.back[c];
                self.live[c].push(v);
                self.heard[c].peak = self.heard[c].peak.max(v.abs());
            }
            self.level.tick();
            self.left.tick();
            self.right.tick();
            let mut sum = [0.0; 2];
            for i in 0..self.running {
                if self.fade[i] >= 1.0 {
                    self.fade[i] -= 1.0;
                    self.launch(i);
                }
                // Hann: the two halves sum to 1.
                let rise = sin_turns(0.25 * self.fade[i] as f32);
                let rise = rise * rise;
                let ear = (i == 0 && has_ear).then_some(N);
                for v in std::iter::once(i).chain(ear) {
                    let [new, old] = self.hear(i, v);
                    let heard = (old + (new - old) * rise) * self.level.now[v];
                    sum[0] += heard * self.left.now[v];
                    sum[1] += heard * self.right.now[v];
                }
                for g in &mut self.grains[i] {
                    g.pos += g.rate;
                }
                self.fade[i] += self.step[i];
            }
            let (fb, push) = (self.feedback.tick(), self.push.tick());
            let turn = self.rotate.tick();
            // A crossfade and no rotation: that would flip one side, and what is in the middle
            // would cancel itself.
            let [l, r] = sum.map(|v| soft_clip(v * fb * push) / push);
            self.back = [l + (r - l) * turn, r + (l - r) * turn];
            let head = self.headroom.tick();
            *out = sum.map(|v| v * head);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::testing::*;
    use super::*;
    use crate::dsp::scene::SlotScene;

    const SR: f32 = 48_000.0;

    fn head(delay: f32, shift: f32) -> SlotScene {
        let mut s = SlotScene::new(E);
        let [x, y, _] = E.axes();
        s.bank.x[0] = x.map.norm(delay);
        s.bank.y[0] = y.map.norm(shift);
        s.spread = 0.0;
        s.knobs[k::WINDOW] = E.knobs()[k::WINDOW].map.norm(80.0);
        s
    }

    fn fresh() -> GrainHeads {
        let mut g = GrainHeads::new(SR);
        g.reset();
        g
    }

    fn run(s: &SlotScene, input: &[Stereo]) -> Vec<f32> {
        left(&render(&mut fresh(), &frame(s), &context(SR), input))
    }

    #[test]
    fn detect_shifts_a_tone_without_beating() {
        let input = sine(96_000, 440.0, SR, 0.5);
        let mut s = head(0.2, 7.0);
        let want = 440.0 * 2f64.powf(7.0 / 12.0);
        let clean = run(&s, &input);
        let at_pitch = tone(&clean[48_000..], want, 48e3);
        assert!(at_pitch > 0.45, "aligned: {at_pitch}");
        s.knobs[k::DETECT] = 0.0;
        s.knobs[k::WINDOW] = E.knobs()[k::WINDOW].map.norm(13.7);
        let rough = run(&s, &input);
        assert!(tone(&rough[48_000..], want, 48e3) < 0.8 * at_pitch);
    }

    #[test]
    fn unshifted_heads_are_plain_delays() {
        let input = noise(24_000, 4);
        let out = run(&head(0.05, 0.0), &input);
        let input = left(&input);
        // The knob's curve puts 0 st within a hair of unity, so compare energy, not samples.
        let err: Vec<f32> = (9600..24_000).map(|i| out[i] - input[i - 2400]).collect();
        let near: Vec<f32> = (9600..24_000).map(|i| out[i] - input[i - 2399]).collect();
        assert!(
            rms(&err).min(rms(&near)) < 0.05,
            "{} {}",
            rms(&err),
            rms(&near)
        );
    }

    #[test]
    fn freeze_loops_what_it_heard() {
        let mut input = sine(144_000, 330.0, SR, 0.5);
        input[72_000..].fill([0.0; 2]);
        let mut s = head(0.1, 0.0);
        let open = frame(&s);
        s.bank.flag[0] = true;
        let shut = frame(&s);
        let out = left(&render_with(&mut fresh(), &input, &input, |b| {
            (if b < 2000 { open } else { shut }, context(SR))
        }));
        assert!(tone(&out[120_000..], 330.0, 48e3) > 0.4);
        assert!(rms(&run(&head(0.1, 0.0), &input)[120_000..]) < 1e-3);
    }

    #[test]
    fn a_long_freeze_ends_without_a_click() {
        // Longer than the live ring remembers, and no whole number of periods in its length.
        let input = sine(48_000 * 20, 97.0, SR, 0.5);
        let mut s = head(0.1, 0.0);
        s.knobs[k::WINDOW] = E.knobs()[k::WINDOW].map.norm(420.0);
        let open = frame(&s);
        s.bank.flag[0] = true;
        let shut = frame(&s);
        let (from, to) = (48_000 * 3 / SUB_BLOCK, 48_000 * 19 / SUB_BLOCK);
        let out = left(&render_with(&mut fresh(), &input, &input, |b| {
            let is_shut = (from..to).contains(&b);
            (if is_shut { shut } else { open }, context(SR))
        }));
        let steps = out[24_000..].windows(2).map(|w| (w[1] - w[0]).abs());
        let steepest = steps.fold(0.0, f32::max);
        // The sine itself moves by 0.0065 per sample.
        assert!(steepest < 0.02, "{steepest}");
    }

    #[test]
    fn what_is_pushed_past_the_top_does_not_fold_back() {
        // An octave up, 15 kHz would come back as 18 kHz. What is below 12 kHz still gets there.
        for (hz, shift, comes) in [
            (15_000.0, 12.0, false),
            (7000.0, 24.0, false),
            (3000.0, 12.0, true),
        ] {
            let out = run(&head(0.1, shift), &sine(48_000, hz, SR, 0.5));
            let level = rms(&out[24_000..]);
            assert_eq!(level > 0.3, comes, "{hz} Hz by {shift} st: {level}");
            assert!(comes || level < 0.05, "{hz} Hz by {shift} st: {level}");
        }
    }

    #[test]
    fn echoes_at_normal_levels_come_back_clean() {
        let mut s = head(0.05, 0.0);
        s.knobs[k::FEEDBACK] = E.knobs()[k::FEEDBACK].map.norm(70.0);
        let out = run(&s, &sine(96_000, 200.0, SR, 0.1));
        let out = &out[48_000..];
        assert!(tone(out, 600.0, 48e3) < 0.002 * tone(out, 200.0, 48e3));
    }

    #[test]
    fn reverse_plays_backwards() {
        let input = noise(96_000, 6);
        let mut s = head(0.4, 0.0);
        s.knobs[k::RATE] = 0.25;
        s.knobs[k::DETECT] = 0.0;
        s.knobs[k::WINDOW] = E.knobs()[k::WINDOW].map.norm(400.0);
        let out = run(&s, &input);
        let input = left(&input);
        // A grain starts every 0.2 s; around its middle it sounds alone, reading back from
        // 0.4 s before its start.
        let (start, middle) = (48_000, 48_000 + 9600);
        let likeness = |lag: usize| {
            let (mut dot, mut a, mut b) = (0.0, 0.0, 0.0);
            for j in 0..800 {
                let y = out[middle + j];
                let x = input[start - 19_200 - 9600 - j + lag];
                (dot, a, b) = (dot + x * y, a + x * x, b + y * y);
            }
            dot / (a * b).sqrt()
        };
        let best = (0..12).map(likeness).fold(f32::MIN, f32::max);
        assert!(best > 0.9, "{best}");
    }

    /// `s` with `heads` cursors at these delays and shifts.
    fn heads(places: &[[f32; 2]], spread: f32) -> SlotScene {
        let mut s = head(places[0][0], places[0][1]);
        let [x, y, _] = E.axes();
        for (i, [delay, shift]) in places.iter().enumerate() {
            s.bank.x[i] = x.map.norm(*delay);
            s.bank.y[i] = y.map.norm(*shift);
            s.bank.z[i] = s.bank.z[0];
        }
        s.bank.active_count = places.len();
        s.spread = spread;
        s
    }

    fn set(s: &mut SlotScene, knob: usize, v: f32) {
        s.knobs[knob] = E.knobs()[knob].map.norm(v);
    }

    /// The largest second difference: what a click has and a low tone has not.
    fn sharpest(x: &[f32]) -> f32 {
        x.array_windows()
            .map(|[a, b, c]| (a - 2.0 * b + c).abs())
            .fold(0.0, f32::max)
    }

    #[test]
    fn every_head_is_heard() {
        let places: [[f32; 2]; 8] = std::array::from_fn(|i| [0.1, 3.0 * i as f32]);
        let out = run(&heads(&places, 1.0), &sine(96_000, 440.0, SR, 0.5));
        for [_, shift] in places {
            let hz = 440.0 * 2f64.powf(f64::from(shift) / 12.0);
            let level = tone(&out[48_000..], hz, 48e3);
            assert!(level > 0.05, "{shift} st: {level}");
        }
    }

    #[test]
    fn a_head_added_later_is_heard() {
        let (one, two) = (
            frame(&heads(&[[0.1, 0.0]], 1.0)),
            frame(&heads(&[[0.1, 0.0], [0.1, 7.0]], 1.0)),
        );
        let input = sine(96_000, 440.0, SR, 0.5);
        let out = left(&render_with(&mut fresh(), &input, &input, |b| {
            (if b < 1000 { one } else { two }, context(SR))
        }));
        assert!(tone(&out[48_000..], 440.0 * 2f64.powf(7.0 / 12.0), 48e3) > 0.1);
    }

    #[test]
    fn low_notes_shift_up_in_tune() {
        for hz in [45.0_f32, 55.0, 70.0] {
            let input = sine(144_000, hz, SR, 0.5);
            for (delay, shift) in [(0.27, 0.5), (0.27, 1.0), (0.27, 7.0), (0.01, 1.0)] {
                let out = run(&head(delay, shift), &input);
                let want = f64::from(hz) * 2f64.powf(f64::from(shift) / 12.0);
                let level = tone(&out[48_000..], want, 48e3);
                assert!(level > 0.47, "{hz} Hz by {shift} st: {level}");
            }
        }
    }

    #[test]
    fn what_stands_still_goes_on_sounding() {
        let mut input = sine(144_000, 330.0, SR, 0.5);
        input[72_000..].fill([0.0; 2]);
        let open = frame(&head(0.1, 0.0));
        let mut slow = head(0.1, 0.0);
        set(&mut slow, k::RATE, 0.0);
        for (name, still) in [("STALL", head(0.1, f32::NEG_INFINITY)), ("RATE", slow)] {
            let still = frame(&still);
            let out = left(&render_with(&mut fresh(), &input, &input, |b| {
                let is_open = !(2000..4000).contains(&b);
                (if is_open { open } else { still }, context(SR))
            }));
            assert!(tone(&out[96_000..124_000], 330.0, 48e3) > 0.4, "{name}");
            // Silence again after that, and no click on the way in or out.
            assert!(rms(&out[140_000..]) < 1e-3, "{name}");
            assert!(
                sharpest(&out[24_000..]) < 0.0015,
                "{name}: {}",
                sharpest(&out)
            );
        }
    }

    /// The ways to hold a moment from the first sample on.
    fn holding() -> [(&'static str, SlotScene); 4] {
        let mut slow = head(0.1, 0.0);
        set(&mut slow, k::RATE, 0.0);
        let mut frozen = head(0.1, 0.0);
        frozen.bank.flag[0] = true;
        let mut reverse = frozen;
        set(&mut reverse, k::RATE, -100.0);
        [
            ("STALL", head(0.1, f32::NEG_INFINITY)),
            ("RATE", slow),
            ("FREEZE", frozen),
            ("FREEZE in reverse", reverse),
        ]
    }

    #[test]
    fn a_hold_in_silence_waits_for_sound() {
        // Half a second of nothing, a second of a tone, and nothing again. -50 dBFS will do.
        for amp in [0.5, 0.0045] {
            let mut input = sine(192_000, 330.0, SR, amp);
            input[..24_000].fill([0.0; 2]);
            input[72_000..].fill([0.0; 2]);
            // Without a corner at the start, which would be heard as such when played back.
            for (i, x) in input[24_000..24_096].iter_mut().enumerate() {
                let rise = 0.5 - 0.5 * (PI * i as f32 / 96.0).cos();
                *x = x.map(|v| v * rise);
            }
            for (name, s) in holding() {
                for ms in [20.0, 80.0, 600.0] {
                    let mut s = s;
                    set(&mut s, k::WINDOW, ms);
                    let out = run(&s, &input);
                    assert!(rms(&out[..24_000]) < 1e-6);
                    // All of the loop is sound, so it never gets quieter.
                    let held = &out[72_000..];
                    let quiet = held
                        .as_chunks::<960>()
                        .0
                        .iter()
                        .map(|c| rms(c))
                        .fold(1.0, f32::min);
                    assert!(quiet > 0.6 * amp, "{name}, {ms} ms, {amp}: {quiet}");
                    let sharp = sharpest(&out[30_000..]);
                    assert!(sharp < 0.003 * amp, "{name}, {ms} ms, {amp}: {sharp}");
                }
            }
        }
    }

    #[test]
    fn a_held_loop_stays_what_it_was() {
        let mut input = sine(240_000, 330.0, SR, 0.5);
        input[..24_000].fill([0.0; 2]);
        input[72_000..120_000].fill([0.0; 2]);
        input[120_000..].copy_from_slice(&sine(120_000, 700.0, SR, 0.5));
        for (name, s) in holding() {
            let out = run(&s, &input);
            for second in [&out[72_000..120_000], &out[192_000..]] {
                let (old, new) = (tone(second, 330.0, 48e3), tone(second, 700.0, 48e3));
                assert!(old > 0.4 && new < 0.01, "{name}: {old}, {new}");
            }
        }
    }

    #[test]
    fn a_tick_is_not_worth_holding() {
        let mut input = vec![[0.0; 2]; 96_000];
        input[24_000..24_050].fill([0.5; 2]);
        input[48_000..].copy_from_slice(&sine(48_000, 330.0, SR, 0.5));
        let mut s = holding()[0].1;
        set(&mut s, k::WINDOW, 400.0);
        let out = run(&s, &input);
        assert!(tone(&out[84_000..], 330.0, 48e3) > 0.4);
    }

    #[test]
    fn a_window_changes_without_a_click_or_a_hole() {
        let input = sine(144_000, 220.0, SR, 0.5);
        for (from, to) in [(1000.0, 10.0), (400.0, 200.0), (20.0, 1000.0)] {
            for shift in [0.0, 5.0] {
                let [a, b] = [from, to].map(|ms| {
                    let mut s = head(0.27, shift);
                    set(&mut s, k::WINDOW, ms);
                    frame(&s)
                });
                let out = left(&render_with(&mut fresh(), &input, &input, |n| {
                    (if n < 2500 { a } else { b }, context(SR))
                }));
                let out = &out[72_000..];
                assert!(sharpest(out) < 0.002, "{from} to {to}: {}", sharpest(out));
                let quiet = out.chunks(480).map(rms).fold(1.0, f32::min);
                assert!(quiet > 0.2, "{from} to {to} at {shift} st: {quiet}");
            }
        }
    }

    #[test]
    fn half_of_detect_is_smooth_for_a_voice() {
        let input = sine(144_000, 220.0, SR, 0.5);
        let level = |detect: f32| {
            let mut s = head(0.27, 1.0);
            s.knobs[k::DETECT] = detect;
            tone(
                &run(&s, &input)[48_000..],
                220.0 * 2f64.powf(1.0 / 12.0),
                48e3,
            )
        };
        assert!(level(0.0) < 0.4);
        assert!(level(0.5) > 0.48 && level(0.75) > 0.48 && level(1.0) > 0.48);
    }

    #[test]
    fn a_lone_head_keeps_the_width() {
        let mut input = noise(48_000, 4);
        for x in &mut input {
            x[1] = 0.0;
        }
        let out = render(&mut fresh(), &frame(&head(0.05, 0.0)), &context(SR), &input);
        let (l, r): (Vec<f32>, Vec<f32>) = out.iter().map(|[l, r]| (*l, *r)).unzip();
        assert!(rms(&l) > 0.2 && rms(&r) < 1e-6);
    }

    #[test]
    fn rotate_swaps_the_sides_and_keeps_the_echoes() {
        let mut input = vec![[0.0; 2]; 48_000];
        input[100..580].fill([0.25, 0.0]);
        let mut s = head(0.1, 0.0);
        set(&mut s, k::FEEDBACK, 70.0);
        let energy = |s: &SlotScene, input: &[Stereo], round: usize| {
            let out = render(&mut fresh(), &frame(s), &context(SR), input);
            let echo = &out[4800 * round..4800 * (round + 1)];
            [0, 1].map(|c| echo.iter().map(|v| v[c] * v[c]).sum::<f32>())
        };
        set(&mut s, k::ROTATE, 100.0);
        for round in 1..5 {
            let [l, r] = energy(&s, &input, round);
            let (here, there) = if round % 2 == 1 { (l, r) } else { (r, l) };
            assert!(here > 1.0 && there < 1e-3, "{round}: {here}, {there}");
        }
        // What is in the middle stays there, as loud as without.
        input[100..580].fill([0.25, 0.25]);
        let turned = energy(&s, &input, 4)[0];
        set(&mut s, k::ROTATE, 0.0);
        let plain = energy(&s, &input, 4)[0];
        assert!((turned / plain - 1.0).abs() < 0.01, "{turned}, {plain}");
    }

    #[test]
    fn more_heads_keep_the_level_and_the_loop_bounded() {
        let input = noise(192_000, 7);
        let places: [[f32; 2]; 8] = std::array::from_fn(|i| [0.1 + 0.037 * i as f32, 0.0]);
        for spread in [0.0, 1.0] {
            let level = |n: usize, feedback: f32| {
                let mut s = heads(&places[..n], spread);
                set(&mut s, k::FEEDBACK, feedback);
                rms(&run(&s, &input)[96_000..])
            };
            let (one, many) = (level(1, 0.0), level(8, 0.0));
            assert!(
                (0.6..1.2).contains(&(many / one)),
                "{spread}: {one}, {many}"
            );
            assert!(level(8, 110.0) < 1.2 * level(1, 110.0));
        }
    }

    #[test]
    fn extremes_stay_bounded() {
        let mut s = head(0.3, 48.0);
        s.bank.active_count = 8;
        s.knobs[k::FEEDBACK] = 1.0;
        s.knobs[k::RATE] = 1.0;
        s.knobs[k::WINDOW] = 1.0;
        for i in 0..8 {
            s.bank.x[i] = i as f32 / 7.0;
            s.bank.y[i] = 1.0 - i as f32 / 7.0;
        }
        let out = run(&s, &noise(96_000, 8));
        assert!(out.iter().all(|v| v.is_finite() && v.abs() < 20.0));
    }
}
