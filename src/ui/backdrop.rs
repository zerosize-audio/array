//! Draws the [station](super::station) behind the pages, with OpenGL.
//!
//! It is a hidden-line drawing: the solids fill the depth buffer in the colour of the ground,
//! then their sharp edges, and the outlines of their round parts, which the vertex shader picks,
//! are drawn over them. All colours come from the skin.
//!
//! The scene goes into a multisampled buffer of its own, because egui's has neither samples nor,
//! in every host, a depth buffer. The objects live and die with the window's context, so
//! [`Station::reset`] has to be called whenever one opens.

use std::f32::consts::TAU;
use std::sync::Arc;
use std::time::Duration;

use egui::{Color32, PaintCallback, PaintCallbackInfo, Rect, Shape};
use egui_glow::{CallbackFn, glow, glow::HasContext as _};
use parking_lot::Mutex;
use zerosize_ui::{Backdrop, Skin};

use super::station::{Edge, Model, Part, Shot, V, corners};

/// Turns of the ring per second.
const SPIN: f32 = 1.0 / 90.0;
const BRACKETS: f32 = 0.45;

/// Vertices of one kind in the common buffer: the first, and how many.
type Span = (i32, i32);

/// Everything there is to draw, in one buffer. A vertex is a position, the middle of its edge
/// and the normals of the faces beside that edge; without normals it is always drawn.
#[derive(Default)]
struct Geometry {
    data: Vec<f32>,
    solids: [Span; Part::ALL.len()],
    lines: [Span; Part::ALL.len()],
    brackets: Span,
}

const FLOATS: usize = 12;

impl Geometry {
    fn new(model: &Model) -> Self {
        let mut g = Self::default();
        for (i, part) in Part::ALL.into_iter().enumerate() {
            let own = model.faces.iter().filter(|f| f.0 == part);
            g.solids[i] = g.points(own.flat_map(|f| f.1));
            let own = model.edges.iter().filter(|e| e.0 == part);
            g.lines[i] = g.edges(own.map(|e| e.1));
        }
        g.brackets = g.points(corners().flatten());
        g
    }

    fn vertex(&mut self, p: V, middle: V, normals: [V; 2]) {
        for v in [p, middle, normals[0], normals[1]] {
            self.data.extend(v);
        }
    }

    fn since(&self, first: usize) -> Span {
        let first = first / FLOATS;
        (first as i32, (self.data.len() / FLOATS - first) as i32)
    }

    fn points(&mut self, points: impl Iterator<Item = V>) -> Span {
        let first = self.data.len();
        for p in points {
            self.vertex(p, p, [[0.0; 3]; 2]);
        }
        self.since(first)
    }

    fn edges(&mut self, edges: impl Iterator<Item = Edge>) -> Span {
        let first = self.data.len();
        for Edge { ends, normals } in edges {
            let middle = [0, 1, 2].map(|k| f32::midpoint(ends[0][k], ends[1][k]));
            for p in ends {
                self.vertex(p, middle, normals);
            }
        }
        self.since(first)
    }
}

const VERTEX: &str = "#version 150 core
in vec3 aPoint;
in vec3 aMiddle;
in vec3 aNormalA;
in vec3 aNormalB;
uniform mat4 uMatrix;
uniform vec3 uEye;
uniform vec3 uScale;
uniform vec3 uMove;
uniform vec2 uTurn;
uniform float uPull;
vec3 turned(vec3 p) {
    return vec3(p.x, p.y * uTurn.x - p.z * uTurn.y, p.y * uTurn.y + p.z * uTurn.x);
}
void main() {
    vec3 seen = uEye - turned(aMiddle);
    if (dot(turned(aNormalA), seen) * dot(turned(aNormalB), seen) > 0.0) {
        gl_Position = vec4(2.0, 2.0, 2.0, 1.0);
        return;
    }
    // Moved along the line of sight, an edge comes out of its own surface and stays where it is
    // on the screen.
    vec3 p = (turned(aPoint) * uScale + uMove - uEye) * uPull;
    gl_Position = uMatrix * vec4(p, 1.0);
}
";

const FRAGMENT: &str = "#version 150 core
uniform vec4 uColor;
out vec4 oColor;
void main() {
    oColor = uColor;
}
";

const ATTRIBUTES: [&str; 4] = ["aPoint", "aMiddle", "aNormalA", "aNormalB"];

/// OpenGL objects, deleted together. Collected one by one, so that a failure half way leaves
/// nothing behind.
#[derive(Default)]
struct Objects {
    programs: Vec<glow::Program>,
    arrays: Vec<glow::VertexArray>,
    buffers: Vec<glow::Buffer>,
    frames: Vec<glow::Framebuffer>,
    renders: Vec<glow::Renderbuffer>,
}

impl Objects {
    /// # Safety
    /// The context that made the objects must be current.
    unsafe fn delete(self, gl: &glow::Context) {
        // SAFETY: the caller's promise.
        unsafe {
            self.programs.iter().for_each(|&x| gl.delete_program(x));
            self.arrays.iter().for_each(|&x| gl.delete_vertex_array(x));
            self.buffers.iter().for_each(|&x| gl.delete_buffer(x));
            self.frames.iter().for_each(|&x| gl.delete_framebuffer(x));
            self.renders.iter().for_each(|&x| gl.delete_renderbuffer(x));
        }
    }

    /// # Safety
    /// `gl` must be current.
    unsafe fn program(&mut self, gl: &glow::Context) -> Result<glow::Program, String> {
        // SAFETY: the caller's promise.
        unsafe {
            let program = gl.create_program()?;
            self.programs.push(program);
            for (kind, source) in [
                (glow::VERTEX_SHADER, VERTEX),
                (glow::FRAGMENT_SHADER, FRAGMENT),
            ] {
                let shader = gl.create_shader(kind)?;
                gl.shader_source(shader, source);
                gl.compile_shader(shader);
                let compiled = gl.get_shader_compile_status(shader);
                let log = gl.get_shader_info_log(shader);
                gl.attach_shader(program, shader);
                // Goes with the program.
                gl.delete_shader(shader);
                if !compiled {
                    return Err(log);
                }
            }
            for (i, name) in (0..).zip(ATTRIBUTES) {
                gl.bind_attrib_location(program, i, name);
            }
            gl.link_program(program);
            if gl.get_program_link_status(program) {
                Ok(program)
            } else {
                Err(gl.get_program_info_log(program))
            }
        }
    }

    /// The buffer with `data` and how it is read. Leaves nothing bound.
    ///
    /// # Safety
    /// `gl` must be current.
    unsafe fn array(
        &mut self,
        gl: &glow::Context,
        data: &[f32],
    ) -> Result<glow::VertexArray, String> {
        let bytes: Vec<u8> = data.iter().flat_map(|v| v.to_ne_bytes()).collect();
        // SAFETY: the caller's promise; the layout is the one that `Geometry` writes.
        unsafe {
            let array = gl.create_vertex_array()?;
            self.arrays.push(array);
            let buffer = gl.create_buffer()?;
            self.buffers.push(buffer);
            gl.bind_vertex_array(Some(array));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(buffer));
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, &bytes, glow::STATIC_DRAW);
            for i in 0..ATTRIBUTES.len() as u32 {
                let stride = FLOATS as i32 * 4;
                gl.enable_vertex_attrib_array(i);
                gl.vertex_attrib_pointer_f32(i, 3, glow::FLOAT, false, stride, i as i32 * 12);
            }
            gl.bind_vertex_array(None);
            gl.bind_buffer(glow::ARRAY_BUFFER, None);
            Ok(array)
        }
    }

    /// A framebuffer with a renderbuffer for every attachment. Leaves it bound.
    ///
    /// # Safety
    /// `gl` must be current.
    unsafe fn frame(
        &mut self,
        gl: &glow::Context,
        [w, h]: [i32; 2],
        samples: i32,
        attachments: &[(u32, u32)],
    ) -> Result<glow::Framebuffer, String> {
        // SAFETY: the caller's promise.
        unsafe {
            let frame = gl.create_framebuffer()?;
            self.frames.push(frame);
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(frame));
            for &(attachment, format) in attachments {
                let render = gl.create_renderbuffer()?;
                self.renders.push(render);
                gl.bind_renderbuffer(glow::RENDERBUFFER, Some(render));
                gl.renderbuffer_storage_multisample(glow::RENDERBUFFER, samples, format, w, h);
                gl.framebuffer_renderbuffer(
                    glow::FRAMEBUFFER,
                    attachment,
                    glow::RENDERBUFFER,
                    Some(render),
                );
            }
            gl.bind_renderbuffer(glow::RENDERBUFFER, None);
            match gl.check_framebuffer_status(glow::FRAMEBUFFER) {
                glow::FRAMEBUFFER_COMPLETE => Ok(frame),
                status => Err(format!("framebuffer status {status:#x}")),
            }
        }
    }
}

/// Where the scene is drawn, and where its samples are averaged.
struct Target {
    size: [i32; 2],
    drawn: glow::Framebuffer,
    resolved: glow::Framebuffer,
    objects: Objects,
}

impl Target {
    /// # Safety
    /// `gl` must be current.
    unsafe fn new(gl: &glow::Context, size: [i32; 2]) -> Result<Self, String> {
        const COLOR: (u32, u32) = (glow::COLOR_ATTACHMENT0, glow::RGBA8);
        const DEPTH: (u32, u32) = (glow::DEPTH_ATTACHMENT, glow::DEPTH_COMPONENT24);
        let mut objects = Objects::default();
        // SAFETY: the caller's promise.
        unsafe {
            let samples = gl.get_parameter_i32(glow::MAX_SAMPLES).clamp(0, 4);
            let made = objects
                .frame(gl, size, samples, &[COLOR, DEPTH])
                .and_then(|drawn| Ok((drawn, objects.frame(gl, size, 0, &[COLOR])?)));
            match made {
                Ok((drawn, resolved)) => Ok(Self {
                    size,
                    drawn,
                    resolved,
                    objects,
                }),
                Err(e) => {
                    objects.delete(gl);
                    Err(e)
                }
            }
        }
    }
}

/// All that one frame needs, computed before egui paints.
#[derive(Clone, Copy)]
struct Picture {
    shot: Shot,
    /// Angle of the ring.
    turn: f32,
    ground: V,
    ink: V,
    accent: V,
    /// Physical pixels per logical one. Lines are one logical pixel wide.
    backing: f32,
}

/// Colour and manner of one draw call.
#[derive(Clone, Copy)]
struct Pen {
    color: V,
    alpha: f32,
    scale: V,
    at: V,
    pull: f32,
    turn: f32,
}

impl Pen {
    const fn new(color: V, alpha: f32) -> Self {
        Self {
            color,
            alpha,
            scale: [1.0; 3],
            at: [0.0; 3],
            pull: 0.998,
            turn: 0.0,
        }
    }
}

struct Uniforms {
    matrix: Option<glow::UniformLocation>,
    eye: Option<glow::UniformLocation>,
    scale: Option<glow::UniformLocation>,
    at: Option<glow::UniformLocation>,
    turn: Option<glow::UniformLocation>,
    pull: Option<glow::UniformLocation>,
    color: Option<glow::UniformLocation>,
}

struct Scene {
    /// Address of the context the objects belong to.
    context: usize,
    geometry: Geometry,
    program: glow::Program,
    array: glow::VertexArray,
    uniforms: Uniforms,
    objects: Objects,
    target: Option<Target>,
}

fn address(gl: &glow::Context) -> usize {
    std::ptr::from_ref(gl).addr()
}

impl Scene {
    /// # Safety
    /// `gl` must be current.
    unsafe fn new(gl: &glow::Context) -> Result<Self, String> {
        let mut geometry = Geometry::new(&Model::new());
        let data = std::mem::take(&mut geometry.data);
        let mut objects = Objects::default();
        // SAFETY: the caller's promise.
        unsafe {
            let made = objects
                .program(gl)
                .and_then(|program| Ok((program, objects.array(gl, &data)?)));
            match made {
                Ok((program, array)) => {
                    let at = |name| gl.get_uniform_location(program, name);
                    let uniforms = Uniforms {
                        matrix: at("uMatrix"),
                        eye: at("uEye"),
                        scale: at("uScale"),
                        at: at("uMove"),
                        turn: at("uTurn"),
                        pull: at("uPull"),
                        color: at("uColor"),
                    };
                    Ok(Self {
                        context: address(gl),
                        geometry,
                        program,
                        array,
                        uniforms,
                        objects,
                        target: None,
                    })
                }
                Err(e) => {
                    objects.delete(gl);
                    Err(e)
                }
            }
        }
    }

    /// # Safety
    /// The context that the scene was made in must be current.
    unsafe fn delete(self, gl: &glow::Context) {
        // SAFETY: the caller's promise.
        unsafe {
            if let Some(target) = self.target {
                target.objects.delete(gl);
            }
            self.objects.delete(gl);
        }
    }

    /// # Safety
    /// As for [`scene`](Self::scene), which calls it with the program in use.
    unsafe fn draw(&self, gl: &glow::Context, mode: u32, (first, count): Span, pen: Pen) {
        if pen.alpha < 0.002 {
            return;
        }
        let u = &self.uniforms;
        let [r, g, b] = pen.color;
        let (sin, cos) = pen.turn.sin_cos();
        // SAFETY: the caller's promise; the span is inside the buffer.
        unsafe {
            gl.uniform_3_f32_slice(u.scale.as_ref(), &pen.scale);
            gl.uniform_3_f32_slice(u.at.as_ref(), &pen.at);
            gl.uniform_2_f32(u.turn.as_ref(), cos, sin);
            gl.uniform_1_f32(u.pull.as_ref(), pen.pull);
            gl.uniform_4_f32(u.color.as_ref(), r, g, b, pen.alpha);
            gl.draw_arrays(mode, first, count);
        }
    }

    /// # Safety
    /// The context that the scene was made in must be current, and the framebuffer bound.
    unsafe fn scene(&self, gl: &glow::Context, picture: &Picture, [w, h]: [i32; 2]) {
        let Picture {
            shot,
            turn,
            ground,
            ink,
            accent,
            ..
        } = *picture;
        let g = &self.geometry;
        let turn = |part: Part| if part == Part::Ring { turn } else { 0.0 };
        // SAFETY: the caller's promise.
        unsafe {
            gl.viewport(0, 0, w, h);
            gl.disable(glow::SCISSOR_TEST);
            gl.disable(glow::CULL_FACE);
            gl.color_mask(true, true, true, true);
            gl.depth_mask(true);
            gl.clear_color(ground[0], ground[1], ground[2], 1.0);
            gl.clear_depth_f32(1.0);
            gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT);

            gl.use_program(Some(self.program));
            gl.bind_vertex_array(Some(self.array));
            let matrix = shot.matrix(w as f32 / h as f32);
            gl.uniform_matrix_4_f32_slice(self.uniforms.matrix.as_ref(), false, &matrix);
            gl.uniform_3_f32_slice(self.uniforms.eye.as_ref(), &shot.eye().0);

            gl.enable(glow::DEPTH_TEST);
            gl.depth_func(glow::LESS);
            gl.disable(glow::BLEND);
            for (span, part) in g.solids.into_iter().zip(Part::ALL) {
                let pen = Pen {
                    pull: 1.0,
                    turn: turn(part),
                    ..Pen::new(ground, 1.0)
                };
                self.draw(gl, glow::TRIANGLES, span, pen);
            }

            // Of lines on top of each other the strongest counts. Added up, small parts would
            // become as strong as the text.
            gl.depth_mask(false);
            gl.depth_func(glow::LEQUAL);
            gl.enable(glow::BLEND);
            gl.blend_func(glow::ONE, glow::ONE);
            let is_dark = ink.iter().sum::<f32>() > ground.iter().sum();
            gl.blend_equation(if is_dark { glow::MAX } else { glow::MIN });
            let mixed = |alpha: f32| {
                let color = [0, 1, 2].map(|k| ground[k] + (ink[k] - ground[k]) * alpha);
                Pen::new(color, 1.0)
            };
            for (span, part) in g.lines.into_iter().zip(Part::ALL) {
                let pen = Pen {
                    turn: turn(part),
                    ..mixed(part.strength())
                };
                self.draw(gl, glow::LINES, span, pen);
            }

            gl.blend_equation(glow::FUNC_ADD);
            gl.blend_func(glow::SRC_ALPHA, glow::ONE_MINUS_SRC_ALPHA);
            let (at, scale, shown) = shot.brackets;
            let pen = Pen {
                scale,
                at,
                ..Pen::new(accent, shown * BRACKETS)
            };
            self.draw(gl, glow::LINES, g.brackets, pen);

            // As egui leaves things.
            gl.depth_mask(true);
            gl.depth_func(glow::LESS);
            gl.disable(glow::DEPTH_TEST);
            gl.bind_vertex_array(None);
            gl.use_program(None);
        }
    }

    /// Draw the picture and copy it to `onto`, which stays bound.
    ///
    /// # Safety
    /// The context that the scene was made in must be current.
    unsafe fn paint(
        &mut self,
        gl: &glow::Context,
        info: &PaintCallbackInfo,
        onto: Option<glow::Framebuffer>,
        picture: &Picture,
    ) -> Result<(), String> {
        let page = info.viewport_in_pixels();
        if page.width_px <= 0 || page.height_px <= 0 {
            return Ok(());
        }
        let size = [page.width_px, page.height_px]
            .map(|n| ((n as f32 / picture.backing).round() as i32).max(1));
        // SAFETY: the caller's promise.
        unsafe {
            if self.target.as_ref().is_none_or(|t| t.size != size) {
                if let Some(old) = self.target.take() {
                    old.objects.delete(gl);
                }
                let made = Target::new(gl, size);
                gl.bind_framebuffer(glow::FRAMEBUFFER, onto);
                self.target = Some(made?);
            }
            let Some(target) = &self.target else {
                return Ok(());
            };
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(target.drawn));
            self.scene(gl, picture, size);

            let [w, h] = size;
            let copy = |from, to, [x0, y0, x1, y1]: [i32; 4], filter| {
                gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(from));
                gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, to);
                gl.blit_framebuffer(0, 0, w, h, x0, y0, x1, y1, glow::COLOR_BUFFER_BIT, filter);
            };
            // Samples can only be averaged at the same size and format.
            let whole = [0, 0, w, h];
            copy(target.drawn, Some(target.resolved), whole, glow::NEAREST);
            let clip = info.clip_rect_in_pixels();
            gl.enable(glow::SCISSOR_TEST);
            gl.scissor(
                clip.left_px,
                clip.from_bottom_px,
                clip.width_px,
                clip.height_px,
            );
            let (x, y) = (page.left_px, page.from_bottom_px);
            let to = [x, y, x + page.width_px, y + page.height_px];
            copy(target.resolved, onto, to, glow::LINEAR);
            gl.bind_framebuffer(glow::FRAMEBUFFER, onto);
        }
        Ok(())
    }
}

/// The renderer, which lives and dies with the window's OpenGL context.
#[derive(Default)]
enum Renderer {
    #[default]
    None,
    Ready(Box<Scene>),
    /// Not tried again until the next window.
    Failed,
}

impl Renderer {
    /// # Safety
    /// `gl` must be current.
    unsafe fn paint(
        &mut self,
        gl: &glow::Context,
        info: &PaintCallbackInfo,
        onto: Option<glow::Framebuffer>,
        picture: &Picture,
    ) {
        let scene = match std::mem::take(self) {
            Self::Failed => {
                *self = Self::Failed;
                return;
            }
            Self::Ready(scene) if scene.context == address(gl) => Ok(scene),
            // Another context's objects went with it.
            // SAFETY: the caller's promise.
            _ => unsafe { Scene::new(gl) }.map(Box::new),
        };
        let painted = scene.and_then(|mut scene| {
            // SAFETY: the caller's promise; the scene is this context's.
            unsafe { scene.paint(gl, info, onto, picture) }.map(|()| scene)
        });
        *self = match painted {
            Ok(scene) => Self::Ready(scene),
            Err(e) => {
                nice_plug::nice_error!("The 3D background cannot be drawn: {e}");
                Self::Failed
            }
        };
    }
}

/// The station and the camera, as a layer behind the page.
pub struct Station {
    pub is_visible: bool,
    /// The page lies over all of it, so there is nothing to draw for now.
    pub is_covered: bool,
    now: Shot,
    goal: Shot,
    /// Follows the pointer a little.
    lean: [f32; 2],
    pointer: [f32; 2],
    /// Seconds, for the ring and a slow sway.
    time: f32,
    backing: f32,
    renderer: Arc<Mutex<Renderer>>,
}

impl Default for Station {
    fn default() -> Self {
        Self {
            is_visible: true,
            is_covered: false,
            now: Shot::sound(0),
            goal: Shot::sound(0),
            lean: [0.0; 2],
            pointer: [0.0; 2],
            time: 0.0,
            backing: 1.0,
            renderer: Arc::default(),
        }
    }
}

impl Station {
    /// Forget the objects of a context that is gone. For every new window.
    pub fn reset(&self) {
        *self.renderer.lock() = Renderer::None;
    }

    pub fn look(&mut self, goal: Shot) {
        self.goal = goal;
    }

    fn shot(&self) -> Shot {
        // Close views sway less.
        let sway = 0.6 * self.now.distance;
        Shot {
            yaw: self.now.yaw + self.lean[0] + sway * (self.time * 0.2).sin(),
            pitch: self.now.pitch + self.lean[1],
            ..self.now
        }
    }
}

impl Backdrop for Station {
    fn prepare(&mut self, ctx: &egui::Context) {
        let native = ctx.input(|i| i.viewport().native_pixels_per_point);
        let backing = native.unwrap_or_else(|| ctx.pixels_per_point() / ctx.zoom_factor());
        self.backing = backing.clamp(1.0, 4.0);
        if ctx.input(|i| i.pointer.hover_pos()).is_none() {
            self.pointer = [0.0; 2];
        }
    }

    fn step(&mut self, dt: f32) {
        let dt = dt.clamp(0.0, 0.05);
        self.time += dt;
        let k = 1.0 - (-dt * 4.0).exp();
        self.now = self.now.towards(self.goal, k);
        let lean = [self.pointer[0] * 2.0, self.pointer[1]];
        for (now, to) in self.lean.iter_mut().zip(lean) {
            *now += (to - *now) * k;
        }
    }

    fn set_pointer(&mut self, x: f32, y: f32) {
        self.pointer = [x, y];
    }

    fn repaint_after(&self) -> Option<Duration> {
        self.is_visible.then_some(super::FRAME)
    }

    fn shape(&mut self, rect: Rect, skin: &Skin) -> Option<Shape> {
        if self.is_visible && self.is_covered {
            return None;
        }
        let renderer = Arc::clone(&self.renderer);
        let callback = if self.is_visible {
            let rgb = |c: Color32| [c.r(), c.g(), c.b()].map(|v| f32::from(v) / 255.0);
            let picture = Picture {
                shot: self.shot(),
                turn: (self.time * SPIN).fract() * TAU,
                ground: rgb(skin.ground),
                ink: rgb(skin.ink),
                accent: rgb(skin.accent),
                backing: self.backing,
            };
            CallbackFn::new(move |info, painter| {
                let onto = painter.intermediate_fbo();
                // SAFETY: egui paints with its context current.
                unsafe { renderer.lock().paint(painter.gl(), &info, onto, &picture) };
            })
        } else if matches!(*renderer.lock(), Renderer::Ready(_)) {
            CallbackFn::new(move |_, painter| {
                let gl = painter.gl();
                if let Renderer::Ready(scene) = std::mem::take(&mut *renderer.lock())
                    && scene.context == address(gl)
                {
                    // SAFETY: egui paints with its context current.
                    unsafe { scene.delete(gl) };
                }
            })
        } else {
            return None;
        };
        Some(Shape::Callback(PaintCallback {
            rect,
            callback: Arc::new(callback),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_camera_arrives() {
        let mut station = Station::default();
        station.look(Shot::GRID);
        for _ in 0..400 {
            station.step(0.016);
        }
        assert_eq!(station.now, Shot::GRID);
    }
}
