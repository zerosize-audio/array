//! The space station without OpenGL, for pictures of the editor made without a window.

use array::ui::station::{Model, Part, Shot, V, corners, dot, sub, turned};
use egui::{Color32, Rect, Shape, TextureHandle, Vec2, pos2};
use zerosize_ui::{Backdrop, Skin};

/// Pixels across for each one of the picture, each way.
const FINE: usize = 3;

/// A still picture of the station behind the page.
pub struct Draft {
    pub shot: Shot,
    /// Of the picture, in points.
    pub size: Vec2,
    pub scale: f32,
    pub texture: Option<TextureHandle>,
}

struct Sheet {
    size: [usize; 2],
    depth: Vec<f32>,
    color: Vec<[f32; 3]>,
    matrix: [f32; 16],
    eye: V,
    /// Of lines on top of each other the strongest counts, and that is the lighter one.
    is_dark: bool,
}

impl Sheet {
    /// Column, row and depth of a place, unless it is behind the camera.
    fn place(&self, p: V, pull: f32) -> Option<V> {
        let d = sub(p, self.eye).map(|v| v * pull);
        let m = &self.matrix;
        let row = |r: usize| m[r] * d[0] + m[4 + r] * d[1] + m[8 + r] * d[2] + m[12 + r];
        let w = row(3);
        let [x, y, z] = [0, 1, 2].map(|r| row(r) / w);
        let [across, down] = self.size.map(|n| n as f32);
        (w > 0.1).then_some([(x + 1.0) / 2.0 * across, (1.0 - y) / 2.0 * down, z])
    }

    fn fill(&mut self, corners: [V; 3]) {
        let [Some(a), Some(b), Some(c)] = corners.map(|p| self.place(p, 1.0)) else {
            return;
        };
        let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
        if area.abs() < 1e-6 {
            return;
        }
        let span = |k: usize| {
            let v = [a[k], b[k], c[k]];
            let (lo, hi) = (v[0].min(v[1]).min(v[2]), v[0].max(v[1]).max(v[2]));
            lo.max(0.0) as usize..(hi.max(0.0).ceil() as usize).min(self.size[k])
        };
        let (columns, rows) = (span(0), span(1));
        for y in rows {
            for x in columns.clone() {
                let p = [x as f32 + 0.5, y as f32 + 0.5];
                let side = |a: V, b: V| {
                    ((b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0])) / area
                };
                let (u, v, w) = (side(b, c), side(c, a), side(a, b));
                if u >= 0.0 && v >= 0.0 && w >= 0.0 {
                    let z = u * a[2] + v * b[2] + w * c[2];
                    let old = &mut self.depth[y * self.size[0] + x];
                    *old = old.min(z);
                }
            }
        }
    }

    fn line(&mut self, ends: [V; 2], color: [f32; 3]) {
        let [Some(a), Some(b)] = ends.map(|p| self.place(p, 0.998)) else {
            return;
        };
        let steps = (b[0] - a[0]).abs().max((b[1] - a[1]).abs()).ceil().max(1.0);
        if steps > 1e5 {
            return;
        }
        for i in 0..=steps as usize {
            let t = i as f32 / steps;
            let [x, y, z] = [0, 1, 2].map(|k| a[k] + (b[k] - a[k]) * t);
            // As wide as one pixel of the picture.
            for (dx, dy) in (0..FINE * FINE).map(|k| (k % FINE, k / FINE)) {
                let (x, y) = (x + dx as f32 - 1.0, y + dy as f32 - 1.0);
                if x < 0.0 || y < 0.0 || x as usize >= self.size[0] || y as usize >= self.size[1] {
                    continue;
                }
                let at = y as usize * self.size[0] + x as usize;
                if z <= self.depth[at] {
                    let old = &mut self.color[at];
                    let stronger = if self.is_dark { f32::max } else { f32::min };
                    *old = [0, 1, 2].map(|k| stronger(old[k], color[k]));
                }
            }
        }
    }
}

impl Draft {
    fn draw(&self, skin: &Skin) -> egui::ColorImage {
        const TURN: f32 = 0.2;
        let out = [self.size.x, self.size.y].map(|v| (v * self.scale).round() as usize);
        let size = out.map(|n| n * FINE);
        let rgb = |c: Color32| [c.r(), c.g(), c.b()].map(f32::from);
        let mut sheet = Sheet {
            size,
            depth: vec![1.0; size[0] * size[1]],
            color: vec![rgb(skin.ground); size[0] * size[1]],
            matrix: self.shot.matrix(self.size.x / self.size.y),
            eye: self.shot.eye().0,
            is_dark: rgb(skin.ink)[0] > rgb(skin.ground)[0],
        };
        let model = Model::new();
        let turn = |part: Part, p: V| {
            if part == Part::Ring {
                turned(p, TURN)
            } else {
                p
            }
        };
        for &(part, face) in &model.faces {
            sheet.fill(face.map(|p| turn(part, p)));
        }
        for &(part, edge) in &model.edges {
            let ends = edge.ends.map(|p| turn(part, p));
            let seen = sub(sheet.eye, ends[0]);
            let [a, b] = edge.normals.map(|n| dot(turn(part, n), seen));
            if a * b <= 0.0 {
                sheet.line(ends, rgb(skin.mix(part.strength())));
            }
        }
        let (at, by, shown) = self.shot.brackets;
        if shown > 0.0 {
            for ends in corners() {
                let place = |p: V| [0, 1, 2].map(|k| p[k] * by[k] + at[k]);
                let (ground, accent) = (rgb(skin.ground), rgb(skin.accent));
                let color = [0, 1, 2].map(|k| ground[k] + (accent[k] - ground[k]) * 0.45);
                sheet.line(ends.map(place), color);
            }
        }
        let pixels = (0..out[0] * out[1]).map(|i| {
            let (x, y) = (i % out[0] * FINE, i / out[0] * FINE);
            let own =
                (0..FINE * FINE).map(|k| sheet.color[(y + k / FINE) * size[0] + x + k % FINE]);
            let sum = own.fold([0.0; 3], |a, b| [0, 1, 2].map(|k| a[k] + b[k]));
            let [r, g, b] = sum.map(|v| (v / (FINE * FINE) as f32).round() as u8);
            Color32::from_rgb(r, g, b)
        });
        egui::ColorImage::new(out, pixels.collect())
    }
}

impl Backdrop for Draft {
    fn shape(&mut self, rect: Rect, _skin: &Skin) -> Option<Shape> {
        let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        let texture = self.texture.as_ref()?;
        Some(Shape::image(texture.id(), rect, whole, Color32::WHITE))
    }

    fn prepare(&mut self, ctx: &egui::Context) {
        if self.texture.is_none() {
            let image = self.draw(&Skin::current(ctx));
            self.texture = Some(ctx.load_texture("station", image, egui::TextureOptions::NEAREST));
        }
    }
}
