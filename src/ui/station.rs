//! The space station behind the pages: its shape, and where the camera stands on each page.
//!
//! It is built from what the plugin is built from: three modules for the slots A, B and C, a
//! turning ring with a pod for each of 16 cursors, solar wings of 4x4 cells, a dish that listens
//! and a ship that docks.

use std::collections::HashMap;
use std::f32::consts::TAU;

pub type V = [f32; 3];

pub fn sub(a: V, b: V) -> V {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn add(a: V, b: V) -> V {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn times(a: V, by: f32) -> V {
    a.map(|v| v * by)
}

pub fn dot(a: V, b: V) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

pub fn cross(a: V, b: V) -> V {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn unit(a: V) -> V {
    times(a, dot(a, a).sqrt().max(1e-12).recip())
}

/// What a solid belongs to, which decides how strongly it is drawn and whether it turns.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Hull,
    /// The ring and all that turns with it, about the X axis.
    Ring,
    Wings,
    Detail,
    Planet,
}

impl Part {
    pub const ALL: [Self; 5] = [
        Self::Hull,
        Self::Ring,
        Self::Wings,
        Self::Detail,
        Self::Planet,
    ];

    /// How far its lines are from the ground's colour to the ink's.
    pub const fn strength(self) -> f32 {
        match self {
            Self::Hull => 0.17,
            Self::Ring => 0.16,
            Self::Wings => 0.11,
            Self::Detail => 0.12,
            Self::Planet => 0.06,
        }
    }
}

/// A line and the normals of the two faces that meet there. Without normals it is always drawn.
#[derive(Clone, Copy, Debug)]
pub struct Edge {
    pub ends: [V; 2],
    pub normals: [V; 2],
}

#[derive(Default)]
pub struct Model {
    /// Corners of triangles.
    pub faces: Vec<(Part, [V; 3])>,
    pub edges: Vec<(Part, Edge)>,
}

type Polygon = Vec<V>;

/// `n` points around `middle`, across `axis`.
fn circle(middle: V, axis: V, radius: f32, n: usize) -> Polygon {
    let axis = unit(axis);
    let away = if axis[1].abs() < 0.9 {
        [0.0, 1.0, 0.0]
    } else {
        [1.0, 0.0, 0.0]
    };
    let u = unit(cross(axis, away));
    let v = cross(axis, u);
    (0..n)
        .map(|i| {
            let (sin, cos) = (TAU * (i as f32 + 0.5) / n as f32).sin_cos();
            add(middle, add(times(u, cos * radius), times(v, sin * radius)))
        })
        .collect()
}

/// The surface through `rings` of points: from the last back to the first, or with a lid on
/// both ends.
fn skin(rings: &[Polygon], is_loop: bool) -> Vec<Polygon> {
    let n = rings[0].len();
    let steps = rings.len() - usize::from(!is_loop);
    let mut faces: Vec<Polygon> = (0..steps)
        .flat_map(|k| {
            let (a, b) = (&rings[k], &rings[(k + 1) % rings.len()]);
            (0..n).map(move |i| {
                let j = (i + 1) % n;
                vec![a[i], a[j], b[j], b[i]]
            })
        })
        .collect();
    if !is_loop {
        faces.push(rings[0].iter().rev().copied().collect());
        faces.push(rings[rings.len() - 1].clone());
    }
    faces
}

/// A body of revolution: `profile` has distances along `axis` from `from`, and radii.
fn lathe(from: V, axis: V, profile: &[[f32; 2]], n: usize) -> Vec<Polygon> {
    let axis = unit(axis);
    let rings: Vec<_> = profile
        .iter()
        .map(|&[along, radius]| circle(add(from, times(axis, along)), axis, radius, n))
        .collect();
    skin(&rings, false)
}

/// A rod from `a` to `b`.
fn rod(a: V, b: V, radius: f32, n: usize) -> Vec<Polygon> {
    let way = sub(b, a);
    lathe(a, way, &[[0.0, radius], [dot(way, way).sqrt(), radius]], n)
}

/// A box around `middle`, from there to its sides.
fn block(middle: V, [u, v, w]: [V; 3]) -> Vec<Polygon> {
    let side = |by: f32| -> Polygon {
        [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
            .map(|(a, b)| add(add(middle, times(w, by)), add(times(u, a), times(v, b))))
            .to_vec()
    };
    skin(&[side(-1.0), side(1.0)], false)
}

fn upright(middle: V, [x, y, z]: V) -> Vec<Polygon> {
    let half = [
        [x / 2.0, 0.0, 0.0],
        [0.0, y / 2.0, 0.0],
        [0.0, 0.0, z / 2.0],
    ];
    block(middle, half)
}

/// Where the modules are along the X axis.
pub const MODULES: [f32; 3] = [-0.72, 0.0, 0.72];
const RING: f32 = 0.80;
pub const PODS: usize = 16;
pub const PLANET: (V, f32) = ([1.0, -10.6, -5.0], 9.0);

impl Model {
    pub fn new() -> Self {
        let mut m = Self::default();
        m.spine();
        m.ring();
        m.wings();
        m.fittings();
        m.ship();
        m.planet();
        m
    }

    /// Take a closed solid. Between two faces that are nearly flat there is no line, and between
    /// the facets of a round part only its outline.
    fn solid(&mut self, part: Part, mut faces: Vec<Polygon>) {
        let volume: f32 = faces
            .iter()
            .flat_map(|f| (2..f.len()).map(move |i| dot(f[0], cross(f[i - 1], f[i]))))
            .sum();
        if volume < 0.0 {
            for f in &mut faces {
                f.reverse();
            }
        }
        let key = |p: V| p.map(|v| (v * 1e4).round() as i32);
        let mut open: HashMap<_, V> = HashMap::new();
        for f in &faces {
            // Newell's: right for any flat polygon, and for one that is a little bent.
            let around = (0..f.len()).map(|i| cross(f[i], f[(i + 1) % f.len()]));
            let normal = unit(around.fold([0.0; 3], add));
            for i in 0..f.len() {
                let (a, b) = (f[i], f[(i + 1) % f.len()]);
                let Some(other) = open.remove(&(key(b), key(a))) else {
                    open.insert((key(a), key(b)), normal);
                    continue;
                };
                let flat = dot(normal, other);
                if flat < 0.9995 {
                    let normals = if flat < 0.75 {
                        [[0.0; 3]; 2]
                    } else {
                        [normal, other]
                    };
                    let ends = [a, b];
                    self.edges.push((part, Edge { ends, normals }));
                }
            }
            let fan = (2..f.len()).map(|i| (part, [f[0], f[i - 1], f[i]]));
            self.faces.extend(fan);
        }
        debug_assert!(open.is_empty(), "an open solid in {part:?}");
    }

    fn line(&mut self, part: Part, a: V, b: V) {
        let edge = Edge {
            ends: [a, b],
            normals: [[0.0; 3]; 2],
        };
        self.edges.push((part, edge));
    }

    /// The three modules, and the tunnels between them.
    fn spine(&mut self) {
        const X: V = [1.0, 0.0, 0.0];
        for x in [MODULES[0], MODULES[2]] {
            let hull = [
                [0.0, 0.07],
                [0.05, 0.15],
                [0.17, 0.15],
                [0.175, 0.158],
                [0.195, 0.158],
                [0.20, 0.15],
                [0.36, 0.15],
                [0.365, 0.158],
                [0.385, 0.158],
                [0.39, 0.15],
                [0.51, 0.15],
                [0.56, 0.07],
            ];
            self.solid(Part::Hull, lathe([x - 0.28, 0.0, 0.0], X, &hull, 24));
        }
        let hub = [
            [0.0, 0.09],
            [0.06, 0.20],
            [0.12, 0.20],
            [0.13, 0.215],
            [0.23, 0.215],
            [0.24, 0.20],
            [0.30, 0.20],
            [0.36, 0.09],
        ];
        self.solid(Part::Hull, lathe([-0.18, 0.0, 0.0], X, &hub, 28));
        for side in [-1.0, 1.0] {
            let from = [side * 0.17, 0.0, 0.0];
            let to = [side * 0.45, 0.0, 0.0];
            self.solid(Part::Hull, rod(from, to, 0.055, 12));
            for k in 0..4 {
                let x = side * (0.22 + 0.055 * k as f32);
                let band = lathe(
                    [x - 0.008, 0.0, 0.0],
                    X,
                    &[[0.0, 0.068], [0.016, 0.068]],
                    12,
                );
                self.solid(Part::Detail, band);
            }
        }
        // Windows along the modules.
        for x in [MODULES[0], MODULES[2]] {
            for k in 0..4 {
                for angle in [0.35_f32, 1.05, 2.1, 2.8] {
                    let (sin, cos) = angle.sin_cos();
                    let out = [0.0, sin, cos];
                    let at = add([x - 0.055 + 0.037 * k as f32, 0.0, 0.0], times(out, 0.151));
                    let around = [0.0, cos * 0.012, -sin * 0.012];
                    let half = [[0.011, 0.0, 0.0], around, times(out, 0.004)];
                    self.solid(Part::Detail, block(at, half));
                }
            }
        }
    }

    /// The ring that turns, its spokes and a pod for each cursor.
    fn ring(&mut self) {
        const STEPS: usize = 64;
        let at = |angle: f32, x: f32, r: f32| {
            let (sin, cos) = angle.sin_cos();
            [x, r * sin, r * cos]
        };
        let around = |profile: &[[f32; 2]]| -> Vec<Polygon> {
            let rings: Vec<Polygon> = (0..STEPS)
                .map(|i| {
                    let angle = TAU * i as f32 / STEPS as f32;
                    profile.iter().map(|&[x, r]| at(angle, x, r)).collect()
                })
                .collect();
            skin(&rings, true)
        };
        let hull = [
            [-0.085, RING - 0.045],
            [0.085, RING - 0.045],
            [0.085, RING + 0.02],
            [0.045, RING + 0.055],
            [-0.045, RING + 0.055],
            [-0.085, RING + 0.02],
        ];
        self.solid(Part::Ring, around(&hull));
        let rail = [
            [-0.012, 0.44],
            [0.012, 0.44],
            [0.012, 0.464],
            [-0.012, 0.464],
        ];
        self.solid(Part::Ring, around(&rail));
        for k in 0..4 {
            let angle = TAU * k as f32 / 4.0;
            let (inner, outer) = (at(angle, 0.0, 0.20), at(angle, 0.0, RING - 0.04));
            self.solid(Part::Ring, rod(inner, outer, 0.034, 10));
            let (inner, outer) = (at(angle, 0.0, RING - 0.13), at(angle, 0.0, RING - 0.04));
            self.solid(Part::Ring, rod(inner, outer, 0.055, 10));
        }
        for k in 0..PODS {
            let angle = TAU * (k as f32 + 0.5) / PODS as f32;
            let out = at(angle, 0.0, 1.0);
            let along = [0.0, out[2], -out[1]];
            let pod = |r: f32, half: V| {
                let sides = [
                    [half[0], 0.0, 0.0],
                    times(along, half[1]),
                    times(out, half[2]),
                ];
                block(at(angle, 0.0, r), sides)
            };
            self.solid(Part::Ring, pod(RING + 0.075, [0.045, 0.062, 0.022]));
            self.solid(Part::Ring, pod(RING + 0.108, [0.022, 0.030, 0.012]));
            for x in [-0.0865, 0.0865] {
                for step in [-1.0, 0.0, 1.0] {
                    let angle = angle + step * 0.09;
                    let out = at(angle, 0.0, 1.0);
                    let along = times([0.0, out[2], -out[1]], 0.017);
                    let half = [[0.003, 0.0, 0.0], along, times(out, 0.011)];
                    self.solid(Part::Ring, block(at(angle, x, RING - 0.012), half));
                }
            }
        }
    }

    /// Four solar wings of 4x4 cells, on booms from the outer modules.
    fn wings(&mut self) {
        for (x, z) in [(-1.0, -1.0), (-1.0, 1.0), (1.0, -1.0), (1.0, 1.0)] {
            let x: f32 = x * MODULES[2];
            let inner = [x, 0.0, z * 0.14];
            self.solid(Part::Detail, rod(inner, [x, 0.0, z * 1.86], 0.016, 8));
            self.solid(
                Part::Detail,
                upright([x, 0.0, z * 0.86], [0.10, 0.05, 0.05]),
            );
            // Tilted to one sun.
            let (sin, cos) = 0.42_f32.sin_cos();
            let wide = [cos, sin, 0.0];
            let up = [-sin, cos, 0.0];
            let middle = [x, 0.0, z * 1.38];
            let half = [times(wide, 0.30), times(up, 0.006), [0.0, 0.0, 0.46]];
            self.solid(Part::Wings, block(middle, half));
            for face in [-1.0, 1.0] {
                let at = |a: f32, b: f32| {
                    let on = add(middle, times(up, face * 0.0075));
                    add(on, add(times(wide, a * 0.30), [0.0, 0.0, b * 0.46]))
                };
                for k in 1..4 {
                    let s = k as f32 / 2.0 - 1.0;
                    self.line(Part::Wings, at(s, -1.0), at(s, 1.0));
                    self.line(Part::Wings, at(-1.0, s), at(1.0, s));
                }
            }
        }
    }

    /// Dish, radiators, engine and aerials.
    fn fittings(&mut self) {
        const DISH: V = [-0.72, 0.44, 0.0];
        self.solid(
            Part::Detail,
            rod([-0.72, 0.14, 0.0], [-0.72, 0.42, 0.0], 0.014, 8),
        );
        let way = [-0.45, 0.72, 0.52];
        // Out along the inside of the bowl and back along its outside.
        let bowl: Vec<[f32; 2]> = (0..7)
            .map(|k| k as f32 / 6.0)
            .map(|t| [0.09 * t * t, 0.012 + 0.20 * t])
            .chain(
                (0..7)
                    .rev()
                    .map(|k| k as f32 / 6.0)
                    .map(|t| [0.09 * t * t - 0.012, 0.010 + 0.20 * t]),
            )
            .collect();
        self.solid(Part::Hull, lathe(DISH, way, &bowl, 24));
        let focus = add(DISH, times(unit(way), 0.20));
        self.solid(Part::Detail, rod(DISH, focus, 0.006, 6));
        self.solid(
            Part::Detail,
            lathe(
                focus,
                way,
                &[[0.0, 0.010], [0.012, 0.022], [0.03, 0.012]],
                10,
            ),
        );

        for (x, y) in [(MODULES[2], 1.0), (MODULES[2], -1.0), (MODULES[0], -1.0)] {
            self.solid(
                Part::Detail,
                rod([x, y * 0.14, 0.0], [x, y * 0.24, 0.0], 0.014, 8),
            );
            self.solid(Part::Wings, upright([x, y * 0.40, 0.0], [0.34, 0.32, 0.01]));
            for k in 1..6 {
                let at = y * (0.24 + 0.32 * k as f32 / 6.0);
                for z in [-0.006, 0.006] {
                    self.line(Part::Wings, [x - 0.17, at, z], [x + 0.17, at, z]);
                }
            }
        }

        let engine = [
            [0.0, 0.05],
            [0.06, 0.05],
            [0.07, 0.03],
            [0.09, 0.03],
            [0.19, 0.085],
        ];
        self.solid(
            Part::Hull,
            lathe([-0.99, 0.0, 0.0], [-1.0, 0.0, 0.0], &engine, 20),
        );
        for (a, b) in [
            ([-0.9, 0.13, 0.05], [-1.05, 0.42, 0.16]),
            ([-0.9, 0.13, -0.05], [-1.08, 0.36, -0.20]),
            ([0.92, -0.12, 0.06], [1.02, -0.34, 0.22]),
        ] {
            self.solid(Part::Detail, rod(a, b, 0.004, 6));
        }
    }

    /// The port, and a ship on its way in.
    fn ship(&mut self) {
        const X: V = [1.0, 0.0, 0.0];
        let port = [[0.0, 0.075], [0.05, 0.075], [0.055, 0.095], [0.085, 0.095]];
        self.solid(Part::Hull, lathe([0.99, 0.0, 0.0], X, &port, 20));
        let ship = [
            [0.0, 0.05],
            [0.02, 0.07],
            [0.10, 0.105],
            [0.30, 0.105],
            [0.33, 0.085],
            [0.36, 0.085],
            [0.41, 0.055],
        ];
        self.solid(Part::Hull, lathe([1.16, 0.0, 0.0], X, &ship, 20));
        for z in [-1.0, 1.0] {
            self.solid(
                Part::Detail,
                rod([1.36, 0.0, z * 0.10], [1.36, 0.0, z * 0.17], 0.008, 6),
            );
            self.solid(
                Part::Wings,
                upright([1.36, 0.0, z * 0.30], [0.12, 0.006, 0.26]),
            );
            for k in 1..4 {
                let at = z * (0.17 + 0.26 * k as f32 / 4.0);
                for y in [-0.004, 0.004] {
                    self.line(Part::Wings, [1.30, y, at], [1.42, y, at]);
                }
            }
        }
    }

    /// The planet below, with its parallels and meridians.
    fn planet(&mut self) {
        const ACROSS: usize = 72;
        let (middle, radius) = PLANET;
        let axis = unit([0.25, 1.0, 0.1]);
        let profile: Vec<[f32; 2]> = (0..=36)
            .map(|k| {
                let (sin, cos) = (TAU / 2.0 * (k as f32).clamp(0.05, 35.95) / 36.0).sin_cos();
                [radius * (1.0 - cos), radius * sin]
            })
            .collect();
        let from = add(middle, times(axis, -radius));
        self.solid(Part::Planet, lathe(from, axis, &profile, ACROSS));
        let rings: Vec<Polygon> = profile
            .iter()
            .map(|&[along, r]| circle(add(from, times(axis, along)), axis, r, ACROSS))
            .collect();
        for ring in rings.iter().step_by(3).skip(1) {
            for i in 0..ACROSS {
                self.line(Part::Planet, ring[i], ring[(i + 1) % ACROSS]);
            }
        }
        for pair in rings.windows(2) {
            for i in (0..ACROSS).step_by(6) {
                self.line(Part::Planet, pair[0][i], pair[1][i]);
            }
        }
    }
}

/// Where the camera stands: angles in degrees, and what it looks at from how far.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shot {
    pub yaw: f32,
    pub pitch: f32,
    pub distance: f32,
    pub target: V,
    /// Middle and size of the brackets around what the page is about, and how much of them shows.
    pub brackets: (V, V, f32),
}

/// Height of the page over the distance to it, twice.
const FOCAL: f32 = 2.7;
const NEAR: f32 = 0.1;
const FAR: f32 = 80.0;

impl Shot {
    const fn new(yaw: f32, pitch: f32, distance: f32, target: V) -> Self {
        Self {
            yaw,
            pitch,
            distance,
            target,
            brackets: (target, [0.6; 3], 0.0),
        }
    }

    const fn around(mut self, middle: V, size: V) -> Self {
        self.brackets = (middle, size, 1.0);
        self
    }

    /// The whole station, with brackets around the module of `slot`.
    pub fn sound(slot: usize) -> Self {
        let x = MODULES[slot.min(MODULES.len() - 1)];
        let size = if slot == 1 {
            [0.44, 0.50, 0.50]
        } else {
            [0.64, 0.38, 0.38]
        };
        Self::new(-34.0, 18.0, 5.4, [-0.75 + 0.1 * x, -0.12, 0.35]).around([x, 0.0, 0.0], size)
    }

    /// Along the ring and its pods.
    pub const MODULATION: Self = Self::new(-60.0, 14.0, 3.5, [0.0, 0.05, 0.1]);
    /// The ship at the port.
    pub const XMOD: Self =
        Self::new(38.0, 18.0, 2.3, [1.05, 0.0, 0.0]).around([1.36, 0.0, 0.0], [0.50, 0.28, 0.94]);
    /// One wing of 4x4 cells.
    pub const GRID: Self =
        Self::new(-24.0, 40.0, 4.2, [0.1, 0.0, 0.7]).around([0.72, 0.0, 1.38], [0.64, 0.30, 1.0]);
    /// The dish.
    pub const ANALYZER: Self = Self::new(-58.0, 14.0, 2.2, [-0.62, 0.32, 0.0])
        .around([-0.78, 0.52, 0.06], [0.48, 0.42, 0.46]);
    /// From behind the engine.
    pub const SETUP: Self = Self::new(-128.0, 26.0, 4.6, [0.0, 0.0, 0.0]);

    /// `k` of the way to `to`.
    #[must_use]
    pub fn towards(self, to: Self, k: f32) -> Self {
        let mix = |a: f32, b: f32| {
            if (b - a).abs() < 1e-3 {
                b
            } else {
                a + (b - a) * k
            }
        };
        let mix3 = |a: V, b: V| [0, 1, 2].map(|i| mix(a[i], b[i]));
        let ((at, size, shown), goal) = (self.brackets, to.brackets);
        Self {
            yaw: mix(self.yaw, to.yaw),
            pitch: mix(self.pitch, to.pitch),
            distance: mix(self.distance, to.distance),
            target: mix3(self.target, to.target),
            brackets: (mix3(at, goal.0), mix3(size, goal.1), mix(shown, goal.2)),
        }
    }

    /// The eye, and the directions to the right, up and back from there.
    pub fn eye(&self) -> (V, [V; 3]) {
        let (sy, cy) = self.yaw.to_radians().sin_cos();
        let (sp, cp) = self.pitch.to_radians().sin_cos();
        let back = [sy * cp, sp, cy * cp];
        let right = [cy, 0.0, -sy];
        let eye = add(self.target, times(back, self.distance));
        (eye, [right, cross(back, right), back])
    }

    /// Clip space from a place relative to the eye, column by column.
    pub fn matrix(&self, aspect: f32) -> [f32; 16] {
        let (_, [right, up, back]) = self.eye();
        let depth = (FAR + NEAR) / (NEAR - FAR);
        let mut m = [0.0; 16];
        for k in 0..3 {
            m[4 * k] = right[k] * FOCAL / aspect;
            m[4 * k + 1] = up[k] * FOCAL;
            m[4 * k + 2] = back[k] * depth;
            m[4 * k + 3] = -back[k];
        }
        m[14] = 2.0 * FAR * NEAR / (NEAR - FAR);
        m
    }
}

/// The corners of a box with sides of 1, as pairs of points.
pub fn corners() -> impl Iterator<Item = [V; 2]> {
    (0..8).flat_map(|i| {
        let corner = [0, 1, 2].map(|k| if i >> k & 1 == 0 { -0.5 } else { 0.5 });
        (0..3).map(move |k| {
            let mut arm: V = corner;
            arm[k] *= 0.6;
            [corner, arm]
        })
    })
}

/// `p` turned about the X axis.
pub fn turned(p: V, angle: f32) -> V {
    let (sin, cos) = angle.sin_cos();
    [p[0], p[1] * cos - p[2] * sin, p[1] * sin + p[2] * cos]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_solid_is_closed_and_every_number_real() {
        // Building it checks that the solids are closed.
        let m = Model::new();
        assert!(
            m.faces
                .iter()
                .flat_map(|f| f.1)
                .flatten()
                .all(f32::is_finite)
        );
        let edges = m.edges.iter().flat_map(|e| [e.1.ends, e.1.normals]);
        assert!(edges.flatten().flatten().all(f32::is_finite));
        for part in Part::ALL {
            assert!(m.edges.iter().any(|e| e.0 == part), "{part:?}");
        }
        // Small enough to build when a window opens.
        assert!(m.faces.len() < 40_000, "{}", m.faces.len());
    }

    #[test]
    fn the_ring_turns_clear_of_everything_else() {
        let m = Model::new();
        let reach = |p: &V| (p[0].abs(), p[1].hypot(p[2]));
        let own = m.faces.iter().filter(|f| f.0 == Part::Ring);
        let (wide, far) = own
            .flat_map(|f| &f.1)
            .map(reach)
            .fold((0.0_f32, 0.0_f32), |a, b| (a.0.max(b.0), a.1.max(b.1)));
        let others = m.faces.iter().filter(|f| f.0 != Part::Ring);
        for p in others.flat_map(|f| &f.1) {
            let (x, r) = reach(p);
            // Inside the ring's plane there is only the hub.
            assert!(x > wide || r < 0.22 || r > far, "{p:?}");
        }
    }

    #[test]
    fn the_target_is_in_the_middle_of_the_page() {
        for shot in [Shot::sound(0), Shot::GRID, Shot::SETUP] {
            let m = shot.matrix(4.0 / 3.0);
            let d = sub(shot.target, shot.eye().0);
            let clip = |row: usize| (0..3).map(|k| m[4 * k + row] * d[k]).sum::<f32>();
            assert!(clip(0).abs() < 1e-4 && clip(1).abs() < 1e-4);
            assert!((clip(3) - shot.distance).abs() < 1e-4);
        }
    }
}
