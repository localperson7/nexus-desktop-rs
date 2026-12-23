//! VENOM, the ferrofluid that lives behind the controls.
//!
//! It is drawn by a fragment shader inside the window's own OpenGL context into a texture, and the
//! interface shows that texture as one of its layers. Nothing is read back from the GPU. Without
//! OpenGL the pages stand on their type alone and this module never starts.
//!
//! The matter costs nothing at rest: it moves while something changes or the pointer is over it,
//! then its time slows down, a finer still picture is built over a few frames, and drawing stops.
mod motion;

use super::{AppWindow, Core, Live, Stage, Telemetry, Theme};
use glow::HasContext;
use motion::{Morph, Spring};
use slint::{ComponentHandle, Model, ModelRc};
use std::num::NonZeroU32;
use std::time::{Duration, Instant};

const MATTER: &str = include_str!("matter.glsl");
const ROOM: &str = include_str!("room.glsl");
const CORNERS: &str = "out vec2 vUv;
void main() {
  vec2 p = vec2(gl_VertexID == 1 ? 3. : -1., gl_VertexID == 2 ? 3. : -1.);
  vUv = p * .5 + .5;
  gl_Position = vec4(p, 0., 1.);
}";

/// Sub-pixel offsets that a resting picture is averaged over.
const JITTER: [(f32, f32); 8] = [
    (0.0, 0.0),
    (-0.375, -0.125),
    (0.125, -0.375),
    (0.375, 0.125),
    (-0.125, 0.375),
    (-0.25, 0.25),
    (0.25, -0.25),
    (0.44, 0.44),
];

/// What one quality setting allows.
#[derive(Clone, Copy)]
struct Budget {
    /// Most pixels of one picture of moving matter. A small window gets several for each of its
    /// own, which smooths the edges; a large one is drawn coarser.
    pixels: f32,
    /// The same for one pass of the still picture.
    rest: f32,
    steps: f32,
    bounces: f32,
    /// Shortest time between two pictures of moving matter.
    busy: Duration,
    /// The same while it only breathes; `None` never breathes.
    idle: Option<Duration>,
    /// How long it breathes after the last event.
    awake: Duration,
    /// How often resting matter may follow new measurements.
    follow: Duration,
    refine: usize,
}

fn budget(quality: i32) -> Budget {
    match quality {
        0 => Budget {
            pixels: 7.0e6,
            rest: f32::INFINITY,
            steps: 130.0,
            bounces: 2.0,
            busy: Duration::from_micros(6_000),
            idle: Some(Duration::from_millis(16)),
            awake: Duration::from_secs(45),
            follow: Duration::from_secs(1),
            refine: JITTER.len(),
        },
        1 => Budget {
            pixels: 2.4e6,
            rest: 4.0e6,
            steps: 100.0,
            bounces: 1.0,
            busy: Duration::from_millis(15),
            idle: Some(Duration::from_millis(33)),
            awake: Duration::from_secs(8),
            follow: Duration::from_secs(3),
            refine: 6,
        },
        _ => Budget {
            pixels: 0.4e6,
            rest: 1.5e6,
            steps: 72.0,
            bounces: 0.0,
            busy: Duration::from_millis(30),
            idle: None,
            awake: Duration::ZERO,
            follow: Duration::from_secs(10),
            refine: 4,
        },
    }
}

/// Makes moving pictures smaller while the graphics card cannot keep the pace.
struct Relief {
    /// Part of the usual width and height that is drawn.
    share: f32,
    late: u8,
}

impl Default for Relief {
    fn default() -> Self {
        Self {
            share: 1.0,
            late: 0,
        }
    }
}

impl Relief {
    /// A single late picture means nothing: something else was busy. Ten in a row do.
    fn note(&mut self, travelling: bool, since: Duration, wanted: Duration) {
        let late = travelling && since > wanted * 2 && since < Duration::from_millis(250);
        self.late = if late { self.late + 1 } else { 0 };
        if self.late >= 10 && self.share > 0.4 {
            self.share *= 0.8;
            self.late = 0;
        }
    }
}

/// What the interface asks for right now.
#[derive(Clone, Copy, PartialEq)]
struct Wish {
    form: i32,
    a: [f32; 4],
    b: [f32; 4],
    stage: [f32; 3],
    floor: f32,
    dark: bool,
    life: f32,
    still: bool,
    quality: i32,
}

struct Picture {
    texture: glow::NativeTexture,
    size: (i32, i32),
}

pub struct Venom {
    gl: glow::Context,
    room: glow::Program,
    matter: Matter,
    corners: glow::VertexArray,
    target: glow::Framebuffer,
    /// Pictures of moving and of resting matter; they differ in resolution.
    pictures: [Option<Picture>; 2],
    shown: Option<usize>,
    relief: Relief,
    /// Which shift of the samples the last moving picture used.
    frame: usize,
    clock: Clock,
    timer: slint::Timer,
    log: Option<Log>,
}

enum Matter {
    Building(Pending),
    Ready(glow::Program),
    /// The driver refused the shader; everything else keeps working.
    Failed,
}

/// A program the driver is still compiling on its own threads.
struct Pending {
    program: glow::Program,
    parts: Vec<glow::Shader>,
}

/// All waves of the shader repeat after this time, so its clock can start over unseen and keep
/// its precision for weeks.
const CLOCK: f64 = 2000.0 * std::f64::consts::PI;

struct Clock {
    last: Instant,
    drawn: Instant,
    /// Last event worth waking up for.
    event: Instant,
    /// Seconds of the matter's own time.
    time: f64,
    pace: Spring,
    morph: Morph,
    a: [[Spring; 4]; 2],
    b: [[f32; 4]; 2],
    bars: [Spring; 32],
    stage: [Spring; 3],
    floor: Spring,
    dark: Spring,
    life: Spring,
    mouse: [Spring; 3],
    tilt: [Spring; 2],
    pulse: Option<([f32; 2], Instant)>,
    /// Turns made while something is being worked on.
    turn: f32,
    /// How busy the task behind the form is, 0 to 1.
    work: f32,
    wish: Option<Wish>,
    window: (u32, u32),
    refined: usize,
    /// When new measurements were last taken over.
    followed: Instant,
}

/// Frame times for performance checks, printed when `NEXUS_FRAME_LOG` is set.
struct Log {
    query: glow::Query,
    waiting: bool,
    gpu: Vec<f32>,
    frames: Vec<f32>,
    since: Instant,
}

fn version_line(gl: &glow::Context) -> &'static str {
    if gl.version().is_embedded {
        "#version 300 es\nprecision highp float;\nprecision highp int;\n"
    } else {
        "#version 330 core\n"
    }
}

/// Starts compiling; the result is checked by `finish`.
fn compile(gl: &glow::Context, body: &str) -> Result<Pending, String> {
    let head = version_line(gl);
    // SAFETY: plain object creation in the context that is current during rendering callbacks.
    unsafe {
        let program = gl.create_program()?;
        let mut parts = Vec::new();
        for (kind, text) in [
            (glow::VERTEX_SHADER, CORNERS),
            (glow::FRAGMENT_SHADER, body),
        ] {
            let part = gl.create_shader(kind)?;
            gl.shader_source(part, &format!("{head}{text}"));
            gl.compile_shader(part);
            gl.attach_shader(program, part);
            parts.push(part);
        }
        gl.link_program(program);
        Ok(Pending { program, parts })
    }
}

fn finish(gl: &glow::Context, pending: &Pending) -> Result<glow::Program, String> {
    // SAFETY: the objects belong to this context and are not used afterwards.
    unsafe {
        let linked = gl.get_program_link_status(pending.program);
        let mut why = String::new();
        for part in &pending.parts {
            if !linked {
                why += &gl.get_shader_info_log(*part);
            }
            gl.detach_shader(pending.program, *part);
            gl.delete_shader(*part);
        }
        if linked {
            return Ok(pending.program);
        }
        why += &gl.get_program_info_log(pending.program);
        gl.delete_program(pending.program);
        Err(why)
    }
}

/// Everything the interface renderer relies on and this module touches.
struct Saved {
    target: Option<glow::Framebuffer>,
    corners: Option<glow::VertexArray>,
    view: [i32; 4],
    blend: bool,
    scissor: bool,
    stencil: bool,
    cull: bool,
}

impl Saved {
    fn take(gl: &glow::Context) -> Self {
        let mut view = [0; 4];
        // SAFETY: only reads the state of the current context.
        unsafe {
            gl.get_parameter_i32_slice(glow::VIEWPORT, &mut view);
            Self {
                target: gl.get_parameter_framebuffer(glow::DRAW_FRAMEBUFFER_BINDING),
                corners: gl.get_parameter_vertex_array(glow::VERTEX_ARRAY_BINDING),
                view,
                blend: gl.is_enabled(glow::BLEND),
                scissor: gl.is_enabled(glow::SCISSOR_TEST),
                stencil: gl.is_enabled(glow::STENCIL_TEST),
                cull: gl.is_enabled(glow::CULL_FACE),
            }
        }
    }

    fn restore(&self, gl: &glow::Context) {
        let set = |what, on| {
            // SAFETY: switches capabilities every OpenGL version has.
            unsafe {
                if on {
                    gl.enable(what)
                } else {
                    gl.disable(what)
                }
            }
        };
        // SAFETY: rebinds objects that were bound a moment ago.
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, self.target);
            gl.bind_vertex_array(self.corners);
            gl.use_program(None);
            let [x, y, w, h] = self.view;
            gl.viewport(x, y, w, h);
            gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_ALPHA);
        }
        set(glow::BLEND, self.blend);
        set(glow::SCISSOR_TEST, self.scissor);
        set(glow::STENCIL_TEST, self.stencil);
        set(glow::CULL_FACE, self.cull);
    }
}

impl Venom {
    /// `None` when the window is not drawn with OpenGL or the driver refuses the shaders.
    pub fn new(api: &slint::GraphicsAPI) -> Option<Self> {
        let slint::GraphicsAPI::NativeOpenGL { get_proc_address } = api else {
            return None;
        };
        // SAFETY: the loader comes from the window's current context.
        let gl = unsafe { glow::Context::from_loader_function_cstr(|name| get_proc_address(name)) };
        let v = gl.version();
        if (v.is_embedded && v.major < 3) || (!v.is_embedded && (v.major, v.minor) < (3, 3)) {
            return None;
        }
        let ready = compile(&gl, ROOM).and_then(|p| finish(&gl, &p));
        if gl
            .supported_extensions()
            .contains("GL_KHR_parallel_shader_compile")
        {
            // SAFETY: the extension is there; asks the driver to compile on its own threads.
            unsafe { gl.max_shader_compiler_threads(u32::MAX) };
        }
        let started = compile(&gl, MATTER);
        let (room, pending) = match (ready, started) {
            (Ok(room), Ok(pending)) => (room, pending),
            (Err(e), _) | (_, Err(e)) => {
                eprintln!("Живая материя отключена: {e}");
                return None;
            }
        };
        let now = Instant::now();
        // SAFETY: creates objects in the current context; `Drop` deletes them.
        unsafe {
            let corners = gl.create_vertex_array().ok()?;
            let target = gl.create_framebuffer().ok()?;
            let log = std::env::var_os("NEXUS_FRAME_LOG").and_then(|_| {
                Some(Log {
                    query: gl.create_query().ok()?,
                    waiting: false,
                    gpu: Vec::new(),
                    frames: Vec::new(),
                    since: now,
                })
            });
            Some(Self {
                gl,
                room,
                matter: Matter::Building(pending),
                corners,
                target,
                pictures: [None, None],
                shown: None,
                relief: Relief::default(),
                frame: 0,
                clock: Clock {
                    last: now,
                    drawn: now - Duration::from_secs(1),
                    event: now,
                    time: 1.3,
                    pace: Spring::new(1.0),
                    morph: Morph::new(0),
                    a: Default::default(),
                    b: Default::default(),
                    bars: [Spring::new(0.0); 32],
                    stage: Default::default(),
                    floor: Spring::new(1.0),
                    dark: Spring::new(1.0),
                    life: Spring::new(0.0),
                    mouse: Default::default(),
                    tilt: Default::default(),
                    pulse: None,
                    turn: 0.0,
                    work: 0.0,
                    wish: None,
                    window: (0, 0),
                    refined: 0,
                    followed: now,
                },
                timer: slint::Timer::default(),
                log,
            })
        }
    }

    /// Draws the room and, when it is due, the matter. Called before the interface is drawn.
    pub fn before(&mut self, app: &AppWindow) {
        let size = app.window().size();
        if size.width == 0 || size.height == 0 {
            return;
        }
        let saved = Saved::take(&self.gl);
        let next = self.advance(app, (size.width, size.height));
        saved.restore(&self.gl);
        self.draw_room(&saved, (size.width, size.height));
        saved.restore(&self.gl);
        if let Some(wait) = next {
            let weak = app.as_weak();
            self.timer
                .start(slint::TimerMode::SingleShot, wait, move || {
                    if let Some(app) = weak.upgrade() {
                        app.window().request_redraw();
                    }
                });
        } else {
            self.timer.stop();
        }
    }

    fn draw_room(&self, saved: &Saved, (w, h): (u32, u32)) {
        let gl = &self.gl;
        // SAFETY: draws one triangle with objects that live as long as `self`.
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, saved.target);
            gl.viewport(0, 0, w as i32, h as i32);
            for off in [
                glow::BLEND,
                glow::SCISSOR_TEST,
                glow::STENCIL_TEST,
                glow::CULL_FACE,
            ] {
                gl.disable(off);
            }
            gl.use_program(Some(self.room));
            let dark = gl.get_uniform_location(self.room, "uDark");
            gl.uniform_1_f32(dark.as_ref(), self.clock.dark.at);
            gl.bind_vertex_array(Some(self.corners));
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
        }
    }

    /// Moves time forward and returns when the next picture is wanted.
    fn advance(&mut self, app: &AppWindow, window: (u32, u32)) -> Option<Duration> {
        let now = Instant::now();
        let stage = app.global::<Stage>();
        let wish = wish(app);
        let budget = budget(wish.quality);
        let c = &mut self.clock;
        let dt = (now - c.last).as_secs_f32().min(0.05);
        c.last = now;

        let first = c.wish.is_none();
        let resized = std::mem::replace(&mut c.window, window) != window;
        if first || resized || c.wish.is_some_and(|w| worth_waking(&w, &wish)) {
            c.event = now;
            // Without motion nothing ever "moves", so the still picture has to be asked for here.
            c.refined = 0;
        }
        let settled = !c.moving() && c.pace.at == 0.0;
        c.aim(
            &wish,
            &stage,
            &app.global::<Telemetry>().get_cores(),
            &budget,
            now,
        );
        if settled && wish.still && c.moving() {
            c.refined = 0;
        }
        if first {
            c.arrive();
            // The matter condenses out of a plain drop when the window opens.
            c.life.jump(0.0);
            c.life.goal = wish.life;
        }
        if resized {
            c.stage.iter_mut().for_each(|s| s.jump(s.goal));
        }
        if wish.still {
            c.arrive();
            c.pulse = None;
        }
        c.step(dt, now, &budget, wish.still);
        c.wish = Some(wish);

        match &self.matter {
            Matter::Ready(_) => {}
            // Nothing to wait for: keep the room, the pages show their plain readings.
            Matter::Failed => return None,
            Matter::Building(pending) => {
                // SAFETY: asks about a program of the current context.
                let ready = !self
                    .gl
                    .supported_extensions()
                    .contains("GL_KHR_parallel_shader_compile")
                    || unsafe { self.gl.get_program_completion_status(pending.program) };
                if !ready {
                    return Some(Duration::from_millis(16));
                }
                match finish(&self.gl, pending) {
                    Ok(program) => {
                        self.matter = Matter::Ready(program);
                        // The compiler of the driver leaves tens of megabytes behind it.
                        std::thread::spawn(|| {
                            std::thread::sleep(Duration::from_secs(2));
                            #[cfg(target_env = "gnu")]
                            // SAFETY: only returns free pages to the system; any thread may ask.
                            unsafe {
                                libc::malloc_trim(0);
                            }
                        });
                        stage.set_live(true);
                        if !wish.still {
                            self.clock.life.jump(0.0);
                            self.clock.life.goal = wish.life;
                        }
                    }
                    Err(e) => {
                        eprintln!("Живая материя отключена: {e}");
                        self.matter = Matter::Failed;
                        return None;
                    }
                }
            }
        }
        let c = &mut self.clock;
        let moving = c.moving();
        let travelling = c.travelling();
        let breathing = c.pace.at > 0.0;
        let gap = if moving {
            // A spike that follows its sensor needs fewer pictures than a passage between pages.
            Some(if travelling {
                budget.busy
            } else {
                budget.busy.max(Duration::from_millis(33))
            })
        } else if breathing || (c.work > 0.05 && !wish.still) {
            Some(budget.idle.unwrap_or(Duration::from_millis(100)))
        } else {
            None
        };
        match gap {
            Some(gap) => {
                c.refined = 0;
                let since = now - c.drawn;
                if !resized && since + Duration::from_millis(2) < gap {
                    return Some(gap - since);
                }
                c.drawn = now;
                self.relief.note(travelling, since, gap);
                let scale = (budget.pixels / (window.0 * window.1) as f32)
                    .sqrt()
                    .min(1.5)
                    * self.relief.share;
                // Every picture is laid over the previous ones with its samples shifted: thin
                // highlights stop flickering, and a fast passage gets a soft trail.
                let weight = if resized || self.shown != Some(0) {
                    1.0
                } else if travelling || since > Duration::from_millis(60) {
                    0.62
                } else {
                    0.34
                };
                self.frame = self.frame % (JITTER.len() - 1) + 1;
                self.draw_matter(app, 0, scale, &budget, self.frame, weight);
                Some(gap.saturating_sub(now.elapsed()))
            }
            None if c.refined < budget.refine => {
                let pass = c.refined;
                c.refined += 1;
                let scale = (budget.rest / (window.0 * window.1) as f32).sqrt().min(1.0);
                self.draw_matter(app, 1, scale, &budget, pass, 1.0 / (pass + 1) as f32);
                Some(Duration::from_millis(12))
            }
            None => None,
        }
    }

    fn picture(&mut self, slot: usize, size: (i32, i32)) -> Option<glow::NativeTexture> {
        if let Some(p) = &self.pictures[slot]
            && p.size == size
        {
            return Some(p.texture);
        }
        let gl = &self.gl;
        // SAFETY: replaces a texture owned by `self`; the interface gets the new one below.
        unsafe {
            if let Some(old) = self.pictures[slot].take() {
                gl.delete_texture(old.texture);
            }
            let texture = gl.create_texture().ok()?;
            let bound = gl.get_parameter_texture(glow::TEXTURE_BINDING_2D);
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            gl.tex_storage_2d(glow::TEXTURE_2D, 1, glow::RGBA8, size.0, size.1);
            for (key, value) in [
                (glow::TEXTURE_MIN_FILTER, glow::LINEAR),
                (glow::TEXTURE_MAG_FILTER, glow::LINEAR),
                (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
                (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
            ] {
                gl.tex_parameter_i32(glow::TEXTURE_2D, key, value as i32);
            }
            gl.bind_texture(glow::TEXTURE_2D, bound);
            self.pictures[slot] = Some(Picture { texture, size });
            Some(texture)
        }
    }

    /// Draws with the samples shifted by step `pass` and lays the result over the picture that is
    /// there with this `weight`.
    fn draw_matter(
        &mut self,
        app: &AppWindow,
        slot: usize,
        scale: f32,
        budget: &Budget,
        pass: usize,
        weight: f32,
    ) {
        let (w, h) = self.clock.window;
        let size = (
            ((w as f32 * scale) as i32).max(1),
            ((h as f32 * scale) as i32).max(1),
        );
        let fresh = self.pictures[slot].as_ref().is_none_or(|p| p.size != size);
        let Matter::Ready(program) = self.matter else {
            return;
        };
        let Some(texture) = self.picture(slot, size) else {
            return;
        };
        let factor = app.window().scale_factor();
        let gl = &self.gl;
        let c = &self.clock;
        // SAFETY: draws into a texture owned by `self` with a program that has been linked.
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.target));
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(texture),
                0,
            );
            gl.viewport(0, 0, size.0, size.1);
            for off in [glow::SCISSOR_TEST, glow::STENCIL_TEST, glow::CULL_FACE] {
                gl.disable(off);
            }
            if fresh || weight >= 1.0 {
                gl.disable(glow::BLEND);
            } else {
                gl.enable(glow::BLEND);
                gl.blend_color(0.0, 0.0, 0.0, weight);
                gl.blend_func(glow::CONSTANT_ALPHA, glow::ONE_MINUS_CONSTANT_ALPHA);
            }
            gl.use_program(Some(program));
            let at = |name: &str| gl.get_uniform_location(program, name);
            let four = |s: &[Spring; 4]| s.map(|v| v.at);
            let k = scale * factor;
            gl.uniform_2_f32(at("uRes").as_ref(), size.0 as f32, size.1 as f32);
            gl.uniform_4_f32(
                at("uStage").as_ref(),
                c.stage[0].at * k,
                size.1 as f32 - c.stage[1].at * k,
                (c.stage[2].at * k).max(8.0),
                c.floor.at,
            );
            gl.uniform_4_f32(
                at("uForm").as_ref(),
                c.morph.from as f32,
                c.morph.to as f32,
                c.morph.part,
                f32::from(u8::from(c.morph.moving())),
            );
            let mut a = [four(&c.a[0]), four(&c.a[1])];
            for (form, v) in [c.morph.from, c.morph.to].into_iter().zip(&mut a) {
                match form {
                    3 => v[2] = c.turn,
                    6 => v[1] = c.turn,
                    _ => {}
                }
            }
            gl.uniform_4_f32_slice(at("uA").as_ref(), a.as_flattened());
            gl.uniform_4_f32_slice(at("uB").as_ref(), c.b.as_flattened());
            gl.uniform_1_f32_slice(at("uBars").as_ref(), &c.bars.map(|b| b.at));
            gl.uniform_1_f32(at("uT").as_ref(), (c.time % CLOCK) as f32);
            gl.uniform_1_f32(at("uDark").as_ref(), c.dark.at);
            gl.uniform_1_f32(at("uLife").as_ref(), c.life.at);
            let [mx, my, pull] = c.mouse.map(|m| m.at);
            gl.uniform_4_f32(at("uMouse").as_ref(), mx, my, pull, 0.0);
            let (hit, age) = c.pulse.map_or(([0.0; 2], 0.0), |(hit, start)| {
                (hit, start.elapsed().as_secs_f32().max(0.001))
            });
            gl.uniform_4_f32(at("uPulse").as_ref(), hit[0], hit[1], age, 0.0);
            gl.uniform_2_f32(at("uTilt").as_ref(), c.tilt[0].at, c.tilt[1].at);
            let (jx, jy) = JITTER[pass % JITTER.len()];
            gl.uniform_2_f32(at("uJit").as_ref(), jx, jy);
            gl.uniform_2_f32(at("uCost").as_ref(), budget.steps, budget.bounces);
            gl.bind_vertex_array(Some(self.corners));

            if let Some(log) = &self.log
                && !log.waiting
            {
                gl.begin_query(glow::TIME_ELAPSED, log.query);
            }
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
        }
        if let Some(log) = &mut self.log {
            log.after(&self.gl);
        }

        // A finer picture replaces the moving one only when it is complete enough to look better.
        // A recreated texture must reach the interface at once: the old one no longer exists.
        let shown = self.shown == Some(slot);
        if (fresh && shown) || (!shown && (slot == 0 || pass >= 1 || self.shown.is_none())) {
            self.shown = Some(slot);
            let id = NonZeroU32::from(texture.0);
            // SAFETY: the texture outlives its use: it is replaced here whenever it is recreated.
            let image = unsafe {
                slint::BorrowedOpenGLTextureBuilder::new_gl_2d_rgba_texture(
                    id,
                    (size.0 as u32, size.1 as u32).into(),
                )
            }
            .origin(slint::BorrowedOpenGLTextureOrigin::BottomLeft)
            .build();
            app.global::<Stage>().set_matter(image);
        }
    }
}

impl Log {
    fn after(&mut self, gl: &glow::Context) {
        let now = Instant::now();
        // SAFETY: reads a timer query of the current context.
        unsafe {
            if !self.waiting {
                gl.end_query(glow::TIME_ELAPSED);
                self.waiting = true;
            } else if gl.get_query_parameter_u32(self.query, glow::QUERY_RESULT_AVAILABLE) != 0 {
                let ns = gl.get_query_parameter_u32(self.query, glow::QUERY_RESULT);
                self.gpu.push(ns as f32 / 1e6);
                self.waiting = false;
            }
        }
        let gap = (now - self.since).as_secs_f32() * 1000.0;
        self.since = now;
        // Longer pauses are rest, not slow frames.
        if gap < 200.0 {
            self.frames.push(gap);
        }
        if self.frames.len() >= 120 {
            let line = |v: &mut Vec<f32>| {
                v.sort_by(f32::total_cmp);
                let at = |q: f32| v.get(((v.len() as f32 - 1.0) * q) as usize).copied();
                let s = format!(
                    "{:.2} / {:.2} / {:.2}",
                    at(0.5).unwrap_or(0.0),
                    at(0.95).unwrap_or(0.0),
                    at(1.0).unwrap_or(0.0)
                );
                v.clear();
                s
            };
            eprintln!(
                "venom: кадр {} мс, видеокарта {} мс (медиана / 95% / максимум)",
                line(&mut self.frames),
                line(&mut self.gpu)
            );
        }
    }
}

impl Drop for Venom {
    fn drop(&mut self) {
        // Runs in the teardown callback, while the context is still current.
        let gl = &self.gl;
        // SAFETY: every object was created here and is not used again.
        unsafe {
            for p in self.pictures.iter().flatten() {
                gl.delete_texture(p.texture);
            }
            gl.delete_program(self.room);
            match &self.matter {
                Matter::Ready(program) => gl.delete_program(*program),
                Matter::Building(pending) => {
                    for part in &pending.parts {
                        gl.delete_shader(*part);
                    }
                    gl.delete_program(pending.program);
                }
                Matter::Failed => {}
            }
            gl.delete_vertex_array(self.corners);
            gl.delete_framebuffer(self.target);
            if let Some(log) = &self.log {
                gl.delete_query(log.query);
            }
        }
    }
}

/// Something was done, not only measured: the matter comes to life for a while.
fn worth_waking(old: &Wish, new: &Wish) -> bool {
    !(old.form == new.form
        && old.stage == new.stage
        && old.floor == new.floor
        && old.dark == new.dark
        && old.life == new.life
        && old.still == new.still
        && old.quality == new.quality
        && old.b == new.b)
}

impl Clock {
    fn aim(
        &mut self,
        wish: &Wish,
        stage: &Stage,
        cores: &ModelRc<Core>,
        budget: &Budget,
        now: Instant,
    ) {
        if self.wish.is_none() {
            self.morph = Morph::new(wish.form);
            self.a = [wish.a.map(Spring::new); 2];
            self.b = [wish.b; 2];
        } else if wish.form != self.morph.to {
            let back = self.morph.moving() && wish.form == self.morph.from;
            if self.morph.go(wish.form) {
                self.a.swap(0, 1);
                self.b.swap(0, 1);
                if !back {
                    // The new form starts with its own values instead of another's.
                    self.a[1] = wish.a.map(Spring::new);
                }
            }
        }
        // Resting matter follows the sensors in rare short steps, or it would never fall asleep:
        // drawing it is itself a load they notice. Levels and running tasks are followed at once.
        let sensors = matches!(wish.form, 0 | 2);
        let level = |i: usize| {
            cores
                .row_data(i)
                .map_or(0.0, |core| core.usage.clamp(0.0, 100.0) / 100.0)
        };
        let step = if wish.form == 0 { 0.04 } else { 0.008 };
        let far = |s: &Spring, v: f32, by: f32| (s.goal - v).abs() > by;
        let changed = self.a[1].iter().zip(wish.a).any(|(s, v)| far(s, v, step))
            || (wish.form == 2 && (0..self.bars.len()).any(|i| far(&self.bars[i], level(i), 0.04)));
        let due = !sensors || now - self.followed >= budget.follow;
        if self.morph.to == wish.form && (self.event == now || (changed && due)) {
            self.followed = now;
            for (s, v) in self.a[1].iter_mut().zip(wish.a) {
                s.goal = v;
            }
            if wish.form == 2 {
                for (i, bar) in self.bars.iter_mut().enumerate() {
                    bar.goal = level(i);
                }
            }
        }
        if self.morph.to == wish.form {
            self.b[1] = wish.b;
        }
        for (s, v) in self.stage.iter_mut().zip(wish.stage) {
            s.goal = v;
        }
        self.floor.goal = wish.floor;
        self.dark.goal = f32::from(u8::from(wish.dark));
        self.life.goal = wish.life.max(0.0);

        let [cx, cy, half] = wish.stage;
        let place = |x: f32, y: f32| [(x - cx) / half.max(1.0), (cy - y) / half.max(1.0)];
        let [x, y] = place(stage.get_pointer_x(), stage.get_pointer_y());
        let near = !wish.still && stage.get_pointer_in() && x.abs() < 2.0 && y.abs() < 1.6;
        self.mouse[2].goal = f32::from(u8::from(near));
        if near {
            if self.mouse[2].at < 0.02 {
                self.mouse[0].jump(x);
                self.mouse[1].jump(y);
            }
            self.mouse[0].goal = x;
            self.mouse[1].goal = y;
        }
        self.tilt[0].goal = if near { x * 0.10 } else { 0.0 };
        self.tilt[1].goal = if near { -y * 0.07 } else { 0.0 };
        if stage.get_pressed() {
            stage.set_pressed(false);
            self.pulse = Some(([x, y], now));
        }
    }

    /// Everything takes its final place at once.
    fn arrive(&mut self) {
        self.morph.part = 1.0;
        self.a[1].iter_mut().for_each(|s| s.jump(s.goal));
        self.bars.iter_mut().for_each(|s| s.jump(s.goal));
        self.stage.iter_mut().for_each(|s| s.jump(s.goal));
        for s in [&mut self.floor, &mut self.dark, &mut self.life] {
            s.jump(s.goal);
        }
        self.mouse.iter_mut().for_each(|s| s.jump(0.0));
        self.tilt.iter_mut().for_each(|s| s.jump(0.0));
    }

    fn step(&mut self, dt: f32, now: Instant, budget: &Budget, still: bool) {
        self.work = match self.morph.to {
            3 => self.a[1][0].at,
            6 => self.a[1][1].at,
            _ => 0.0,
        };
        // A running task keeps the matter moving; without a task it soon falls asleep.
        let awake = !still
            && budget.idle.is_some()
            && (self.work > 0.05 || now - self.event < budget.awake);
        self.pace.goal = f32::from(u8::from(awake));
        if still {
            self.pace.jump(0.0);
        }
        self.pace.step(2.2, dt);
        if self.pace.at < 0.01 && self.pace.goal == 0.0 {
            self.pace.jump(0.0);
        }
        let push = if self.moving() { 1.0 } else { self.pace.at };
        self.time += f64::from(dt * push.max(self.pace.at));
        self.turn = (self.turn + dt * self.work * 0.9) % (20.0 * std::f32::consts::PI);
        self.morph.step(0.95, dt);
        self.a[1].iter_mut().for_each(|s| s.step(6.5, dt));
        self.bars.iter_mut().for_each(|s| s.step(9.0, dt));
        self.stage.iter_mut().for_each(|s| s.step(6.0, dt));
        self.floor.step(6.0, dt);
        self.dark.step(9.0, dt);
        self.life.step(3.2, dt);
        self.mouse[0].step(9.0, dt);
        self.mouse[1].step(9.0, dt);
        self.mouse[2].step(7.0, dt);
        self.tilt.iter_mut().for_each(|s| s.step(5.0, dt));
        if self
            .pulse
            .is_some_and(|(_, start)| now - start > Duration::from_millis(1600))
        {
            self.pulse = None;
        }
    }

    fn moving(&self) -> bool {
        self.travelling() || self.a[1].iter().chain(&self.bars).any(Spring::moving)
    }

    /// Something other than a measured value is on its way.
    fn travelling(&self) -> bool {
        self.morph.moving()
            || self.pulse.is_some()
            || self
                .stage
                .iter()
                .chain(&self.mouse)
                .chain(&self.tilt)
                .chain([&self.floor, &self.dark, &self.life])
                .any(Spring::moving)
    }
}

/// Reads what the page on screen wants the matter to be. Only measured values shape it.
fn wish(app: &AppWindow) -> Wish {
    let stage = app.global::<Stage>();
    let t = app.global::<Telemetry>();
    let l = app.global::<Live>();
    let theme = app.global::<Theme>();
    let part = |v: f32| if v < 0.0 { v } else { v / 100.0 };
    let form = stage.get_form();
    let mut b = [0.0; 4];
    let a = match form {
        0 => [
            part(t.get_cpu()),
            if t.get_has_gpu() {
                part(t.get_gpu())
            } else {
                -1.0
            },
            part(t.get_ram()),
            part(t.get_disk()),
        ],
        1 => [l.get_vu_left(), l.get_vu_right(), 0.0, 0.0],
        2 => [t.get_cores().row_count().clamp(1, 32) as f32, 0.0, 0.0, 0.0],
        3 => [f32::from(u8::from(l.get_busy())), 0.0, 0.0, 0.0],
        4 => {
            b[0] = 3.0;
            [stage.get_a(), stage.get_b(), stage.get_c(), 0.0]
        }
        _ => [stage.get_a(), stage.get_b(), stage.get_c(), stage.get_d()],
    };
    Wish {
        form,
        a,
        b,
        stage: [stage.get_center_x(), stage.get_center_y(), stage.get_half()],
        // On the light floor the same shadow looks like a stain under the text.
        floor: stage.get_floor() * if theme.get_light() { 0.6 } else { 1.0 },
        dark: !theme.get_light(),
        life: theme.get_matter() / 100.0,
        still: theme.get_reduced_motion(),
        quality: theme.get_quality(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_lasting_delay_makes_pictures_smaller() {
        let ms = Duration::from_millis;
        let mut relief = Relief::default();
        for i in 0..100 {
            relief.note(true, ms(if i % 9 == 0 { 60 } else { 16 }), ms(15));
        }
        assert_eq!(relief.share, 1.0, "редкие задержки ничего не меняют");
        for _ in 0..100 {
            relief.note(true, ms(900), ms(15));
            relief.note(false, ms(60), ms(15));
        }
        assert_eq!(relief.share, 1.0, "покой и пауза не считаются задержкой");
        for _ in 0..200 {
            relief.note(true, ms(50), ms(15));
        }
        assert!((0.3..0.42).contains(&relief.share));
    }
}
