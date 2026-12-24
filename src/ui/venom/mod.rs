//! VENOM, the ferrofluid that lives behind the controls.
//!
//! It is drawn by a fragment shader inside the window's own OpenGL context into a texture, and the
//! interface shows that texture as one of its layers. Nothing is read back from the GPU. Without
//! OpenGL the pages stand on their type alone and this module never starts.
//!
//! A picture takes three passes. A coarse one finds where the body begins for every tile of eight
//! pixels, the second draws the body from there, and the third lays the result over the previous
//! pictures, so edges and needles are smoother than one picture could make them.
//!
//! While something moves there is one picture for every refresh of the display. At rest the matter
//! costs nothing: its time slows down, the still picture is refined, and drawing stops.
mod canvas;
mod motion;

use super::{AppWindow, Core, Live, Stage, Telemetry, Theme};
use canvas::Canvas;
use glow::HasContext;
use motion::{Drops, Jelly, Morph, Spring};
use slint::{ComponentHandle, Model, ModelRc};
use std::time::{Duration, Instant};

const MATTER: &str = include_str!("matter.glsl");
const SETTLE: &str = include_str!("settle.glsl");
const ROOM: &str = include_str!("room.glsl");
const CORNERS: &str = "out vec2 vUv;
void main() {
  vec2 p = vec2(gl_VertexID == 1 ? 3. : -1., gl_VertexID == 2 ? 3. : -1.);
  vUv = p * .5 + .5;
  gl_Position = vec4(p, 0., 1.);
}";

/// How many shifted pictures a resting one is averaged over.
const REFINE: usize = 32;

/// Sub-pixel offset of picture `i`: the Halton sequence covers a pixel evenly from the first few on.
fn jitter(i: usize) -> [f32; 2] {
    let part = |base: usize| {
        let (mut i, mut f, mut r) = (i % 32 + 1, 1.0, 0.0);
        while i > 0 {
            f /= base as f32;
            r += f * (i % base) as f32;
            i /= base;
        }
        r - 0.5
    };
    [part(2), part(3)]
}

/// What one quality setting allows.
#[derive(Clone, Copy)]
struct Budget {
    /// Most pixels of one picture. A larger window is drawn coarser and put together from several.
    pixels: f32,
    /// The same for the smooth picture they are put together into.
    fine: f32,
    steps: f32,
    bounces: f32,
    glow: f32,
    /// Shortest time between two pictures, zero for every refresh of the display.
    busy: Duration,
    /// The same while it only breathes; `None` never breathes.
    idle: Option<Duration>,
    /// How long it breathes after the last event.
    awake: Duration,
    /// How often resting matter may follow new measurements.
    follow: Duration,
}

fn budget(quality: i32) -> Budget {
    match quality {
        0 => Budget {
            pixels: 8.3e6,
            fine: f32::MAX,
            steps: 96.0,
            bounces: 2.0,
            glow: 0.10,
            busy: Duration::ZERO,
            idle: Some(Duration::ZERO),
            awake: Duration::MAX,
            follow: Duration::ZERO,
        },
        1 => Budget {
            pixels: 2.4e6,
            fine: f32::MAX,
            steps: 72.0,
            bounces: 1.0,
            glow: 0.08,
            busy: Duration::ZERO,
            // Close to sixty on every display: breathing alone is not worth more.
            idle: Some(Duration::from_micros(17_400)),
            awake: Duration::from_secs(15),
            follow: Duration::from_secs(3),
        },
        _ => Budget {
            pixels: 0.6e6,
            fine: 2.1e6,
            steps: 56.0,
            bounces: 0.0,
            glow: 0.0,
            busy: Duration::from_micros(16_000),
            idle: None,
            awake: Duration::ZERO,
            follow: Duration::from_secs(10),
        },
    }
}

/// Knows how often the display takes a picture, and keeps the drawing in step with it.
struct Pace {
    /// Time between two refreshes, in seconds.
    period: f32,
    sum: f32,
    count: u8,
}

impl Default for Pace {
    fn default() -> Self {
        Self {
            period: 1.0 / 60.0,
            sum: 0.0,
            count: 0,
        }
    }
}

impl Pace {
    /// Learns from pictures that were asked for one after another.
    fn learn(&mut self, since: f32) {
        if since > 0.05 {
            (self.sum, self.count) = (0.0, 0);
            return;
        }
        self.sum += since;
        self.count += 1;
        if self.count == 32 {
            let mean = (self.sum / 32.0).clamp(1.0 / 360.0, 1.0 / 30.0);
            // Faster is the truth at once; slower may only be a busy moment.
            self.period = if mean < self.period {
                mean
            } else {
                self.period + (mean - self.period) * 0.03
            };
            (self.sum, self.count) = (0.0, 0);
        }
    }

    /// The refresh rate as displays are sold, 0 while it is not clear.
    fn rate(&self) -> i32 {
        const USUAL: [i32; 13] = [30, 50, 60, 75, 90, 100, 120, 144, 165, 180, 200, 240, 360];
        let is = 1.0 / self.period;
        let near = |hz: &&i32| (is / **hz as f32 - 1.0).abs() < 0.035;
        USUAL.iter().find(near).copied().unwrap_or(0)
    }

    /// Whole refreshes between two pictures that are at least `gap` apart. Whole ones, because an
    /// uneven rhythm looks worse than a slower one.
    /// The limit chosen by the user is never exceeded.
    fn stride(&self, gap: Duration, limit: Duration) -> f32 {
        let wanted = (gap.as_secs_f32() / self.period + 0.15).floor();
        let allowed = (limit.as_secs_f32() / self.period - 0.05).ceil();
        wanted.max(allowed).max(1.0)
    }

    /// The time step belonging to a picture: the display shows them evenly, even when this code
    /// was called a little early or late.
    fn steady(&self, since: f32) -> f32 {
        let whole = (since / self.period).round().max(1.0) * self.period;
        if (whole - since).abs() < self.period * 0.45 {
            whole
        } else {
            since
        }
    }
}

/// Draws coarser while the graphics card cannot keep the pace, and finer again when it can.
struct Relief {
    /// Part of the usual width and height that is drawn.
    share: f32,
    late: u16,
    spare: u16,
}

impl Default for Relief {
    fn default() -> Self {
        Self {
            share: 1.0,
            late: 0,
            spare: 0,
        }
    }
}

impl Relief {
    /// `took` is the share of a refresh the picture kept the graphics card busy. One slow picture
    /// means nothing: something else was running. Ten in a row do.
    fn note(&mut self, took: f32) {
        self.late = if took > 0.62 { self.late + 1 } else { 0 };
        self.spare = if took < 0.30 { self.spare + 1 } else { 0 };
        if self.late >= 10 {
            self.share = (self.share * (0.5 / took).sqrt().clamp(0.7, 0.95)).max(0.35);
            self.late = 0;
        } else if self.spare >= 120 {
            self.share = (self.share * 1.12).min(1.0);
            self.spare = 0;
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
    /// Most pictures per second, 0 for as many as the display shows.
    rate: i32,
    /// How lively everything moves, 1 is the usual.
    energy: f32,
}

/// When the next picture is wanted.
#[derive(Clone, Copy, PartialEq)]
enum Next {
    Refresh,
    After(Duration),
    Never,
}

pub struct Venom {
    gl: glow::Context,
    room: glow::Program,
    matter: Matter,
    corners: glow::VertexArray,
    settle: glow::Program,
    canvas: Canvas,
    pace: Pace,
    /// How many refreshes in a row were asked for.
    chain: u8,
    /// Refreshes one picture has to itself.
    share: f32,
    relief: Relief,
    /// Which shift of the samples the last picture used.
    frame: usize,
    clock: Clock,
    timer: slint::Timer,
    meter: Option<Meter>,
    /// The mark of the program breathes in the same pictures.
    mark: super::mark::Living,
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
/// The form that rewrites a heading, and the one that thinks about an answer.
const TIDE: i32 = 14;
const THOUGHT: i32 = 15;

const CLOCK: f64 = 2000.0 * std::f64::consts::PI;

struct Clock {
    last: Instant,
    drawn: Instant,
    /// When the next picture is wanted.
    due: Instant,
    /// When the magnet last moved over the matter.
    touched: Instant,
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
    /// The magnet: place, pull, and how hard it is pressed.
    mouse: [Spring; 4],
    /// How fast the magnet moves; the skin is swept along.
    flow: [Spring; 2],
    tilt: [Spring; 2],
    /// Where the skin was taken, and whether it is still held.
    anchor: [f32; 2],
    held: bool,
    pull: [Jelly; 2],
    /// When the last drop was torn off.
    torn: Instant,
    /// Waves on the skin: place, start, strength. A new one replaces the oldest.
    rings: [([f32; 2], Instant, f32); 4],
    drops: Drops,
    joy: Jelly,
    dismay: Jelly,
    lamp: Spring,
    /// Counters of the interface that were already answered.
    heard: [i32; 3],
    energy: f32,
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

/// Asks the graphics card how long a picture took, and prints it when `NEXUS_FRAME_LOG` is set.
struct Meter {
    query: glow::Query,
    waiting: bool,
    log: bool,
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
    unit: u32,
    textures: [Option<glow::NativeTexture>; 2],
}

impl Saved {
    fn take(gl: &glow::Context) -> Self {
        let mut view = [0; 4];
        // SAFETY: only reads the state of the current context.
        unsafe {
            gl.get_parameter_i32_slice(glow::VIEWPORT, &mut view);
            let unit = gl.get_parameter_i32(glow::ACTIVE_TEXTURE) as u32;
            let textures = [0, 1].map(|i| {
                gl.active_texture(glow::TEXTURE0 + i);
                gl.get_parameter_texture(glow::TEXTURE_BINDING_2D)
            });
            gl.active_texture(unit);
            Self {
                target: gl.get_parameter_framebuffer(glow::DRAW_FRAMEBUFFER_BINDING),
                corners: gl.get_parameter_vertex_array(glow::VERTEX_ARRAY_BINDING),
                view,
                blend: gl.is_enabled(glow::BLEND),
                scissor: gl.is_enabled(glow::SCISSOR_TEST),
                stencil: gl.is_enabled(glow::STENCIL_TEST),
                cull: gl.is_enabled(glow::CULL_FACE),
                unit,
                textures,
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
            for (unit, texture) in (glow::TEXTURE0..).zip(self.textures) {
                gl.active_texture(unit);
                gl.bind_texture(glow::TEXTURE_2D, texture);
            }
            gl.active_texture(self.unit);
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
        let settle = compile(&gl, SETTLE).and_then(|p| finish(&gl, &p));
        #[cfg(feature = "demo")]
        let own = std::env::var("NEXUS_MATTER").ok();
        #[cfg(feature = "demo")]
        let own = own.and_then(|path| std::fs::read_to_string(path).ok());
        #[cfg(not(feature = "demo"))]
        let own: Option<String> = None;
        let started = compile(&gl, own.as_deref().unwrap_or(MATTER));
        let (room, settle, pending) = match (ready, settle, started) {
            (Ok(room), Ok(settle), Ok(pending)) => (room, settle, pending),
            (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => {
                eprintln!("Живая материя отключена: {e}");
                return None;
            }
        };
        let timed = !v.is_embedded
            || gl
                .supported_extensions()
                .contains("GL_EXT_disjoint_timer_query");
        let now = Instant::now();
        // SAFETY: creates objects in the current context; `Drop` deletes them.
        unsafe {
            let corners = gl.create_vertex_array().ok()?;
            let canvas = Canvas::new(&gl)?;
            let query = timed.then(|| gl.create_query().ok()).flatten();
            let meter = query.map(|query| Meter {
                query,
                waiting: false,
                log: std::env::var_os("NEXUS_FRAME_LOG").is_some(),
                gpu: Vec::new(),
                frames: Vec::new(),
                since: now,
            });
            Some(Self {
                gl,
                room,
                matter: Matter::Building(pending),
                corners,
                settle,
                canvas,
                pace: Pace::default(),
                chain: 0,
                share: 1.0,
                relief: Relief::default(),
                frame: 0,
                clock: Clock {
                    last: now,
                    drawn: now - Duration::from_secs(1),
                    due: now,
                    touched: now,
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
                    flow: Default::default(),
                    tilt: Default::default(),
                    anchor: [0.0; 2],
                    held: false,
                    pull: Default::default(),
                    torn: now,
                    rings: [([0.0; 2], now, 0.0); 4],
                    drops: Drops::default(),
                    joy: Jelly::default(),
                    dismay: Jelly::default(),
                    lamp: Spring::default(),
                    heard: [0; 3],
                    energy: 1.0,
                    turn: 0.0,
                    work: 0.0,
                    wish: None,
                    window: (0, 0),
                    refined: 0,
                    followed: now,
                },
                timer: slint::Timer::default(),
                meter,
                mark: super::mark::Living::new(),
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
        // Resting matter does not hold back a mark that was touched or shows that work goes on.
        let step = super::mark::Living::STEP;
        let next = match next {
            Next::Never if self.mark.follow(app) => Next::After(step),
            Next::After(wait) if self.mark.follow(app) => Next::After(wait.min(step)),
            Next::Refresh => {
                self.mark.follow(app);
                Next::Refresh
            }
            rest => rest,
        };
        saved.restore(&self.gl);
        self.draw_room(&saved, (size.width, size.height));
        saved.restore(&self.gl);
        self.timer.stop();
        self.chain = match next {
            Next::Refresh => self.chain.saturating_add(1),
            _ => 0,
        };
        match next {
            // The compositor calls back when it is ready for the next picture.
            Next::Refresh => app.window().request_redraw(),
            Next::After(wait) => {
                let weak = app.as_weak();
                self.timer
                    .start(slint::TimerMode::SingleShot, wait, move || {
                        if let Some(app) = weak.upgrade() {
                            app.window().request_redraw();
                        }
                    });
            }
            Next::Never => {}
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
    fn advance(&mut self, app: &AppWindow, window: (u32, u32)) -> Next {
        let now = Instant::now();
        let stage = app.global::<Stage>();
        let wish = wish(app);
        let budget = budget(wish.quality);
        let c = &mut self.clock;
        let since = (now - c.last).as_secs_f32();
        c.last = now;
        // Only pictures asked for one right after another tell how fast the display is.
        self.pace
            .learn(if self.chain > 1 { since } else { f32::MAX });
        let dt = self.pace.steady(since).min(0.05);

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
        }
        c.step(dt, now, &budget, wish.still);
        if (stage.get_body_x() - c.stage[0].at).abs() > 0.3 {
            stage.set_body_x(c.stage[0].at);
        }
        if stage.get_refresh() != self.pace.rate() {
            stage.set_refresh(self.pace.rate());
        }
        c.wish = Some(wish);

        match &self.matter {
            Matter::Ready(_) => {}
            // Nothing to wait for: keep the room, the pages show their plain readings.
            Matter::Failed => return Next::Never,
            Matter::Building(pending) => {
                // SAFETY: asks about a program of the current context.
                let ready = !self
                    .gl
                    .supported_extensions()
                    .contains("GL_KHR_parallel_shader_compile")
                    || unsafe { self.gl.get_program_completion_status(pending.program) };
                if !ready {
                    return Next::After(Duration::from_millis(16));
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
                        return Next::Never;
                    }
                }
            }
        }
        let c = &mut self.clock;
        let sensors = matches!(c.morph.to, 0 | 2);
        let gap = if c.travelling() || (c.moving() && !sensors) {
            Some(budget.busy)
        } else if c.moving() {
            // Only a reading has changed; it needs no more pictures than breathing does.
            Some(budget.idle.unwrap_or(budget.busy))
        } else if c.pace.at > 0.0 || (c.work > 0.05 && !wish.still) {
            Some(budget.idle.unwrap_or(Duration::from_millis(100)))
        } else {
            None
        };
        let least = match wish.rate {
            0 => Duration::ZERO,
            n => Duration::from_secs(1) / n.unsigned_abs(),
        };
        let Some(gap) = gap else {
            if c.refined < REFINE {
                c.refined += 1;
                // Without motion the new scene stands there at once; otherwise the last moving
                // picture turns into the first of the resting ones.
                let (before, clean) = if wish.still {
                    (0, true)
                } else {
                    (2, c.refined > 1)
                };
                let weight = 1.0 / (c.refined + before) as f32;
                self.picture(app, &budget, weight, clean);
                return Next::Refresh;
            }
            if !self.canvas.rests() {
                // Woken often, it keeps its tools; asleep for a while, it gives the memory back.
                if now - c.drawn > Duration::from_secs(8) {
                    self.canvas.rest(&self.gl);
                } else {
                    return Next::After(Duration::from_secs(9));
                }
            }
            return Next::Never;
        };
        c.refined = 0;
        let since = (now - c.drawn).as_secs_f32();
        let stride = self.pace.stride(gap, least);
        let period = Duration::from_secs_f32(self.pace.period);
        let span = period.mul_f32(stride);
        // Between two pictures the window is left alone: every wake-up draws all of it.
        let wait = |due: Instant| match due.checked_duration_since(Instant::now()) {
            Some(left) if stride > 1.0 => Next::After(left),
            _ => Next::Refresh,
        };
        // Something quicker may have begun since the time was set.
        c.due = c.due.min(c.drawn + span);
        if !resized && now + period / 3 < c.due {
            return wait(c.due);
        }
        let late = now.saturating_duration_since(c.due);
        c.due = if stride > 1.0 && late < period / 2 {
            c.due
        } else {
            now
        } + span;
        c.drawn = now;
        self.share = stride;
        let due = c.due;
        // The same softness in time whatever the rate is.
        let weight = (1.0 - (-since * 24.0).exp()).clamp(0.10, 0.7);
        self.picture(app, &budget, weight, false);
        wait(due)
    }

    /// Draws one picture and lays it over the previous ones with this `weight`.
    fn picture(&mut self, app: &AppWindow, budget: &Budget, weight: f32, rest: bool) {
        let Matter::Ready(program) = self.matter else {
            return;
        };
        let (w, h) = self.clock.window;
        let share = (budget.pixels / (w * h) as f32).sqrt().min(1.0) * self.relief.share;
        let sized = |v: u32| ((v as f32 * share) as i32).max(16);
        // The finished picture is as fine as the window, except where every pixel counts.
        let fine = (budget.fine / (w * h) as f32).sqrt().min(1.0);
        let full = |v: u32| ((v as f32 * fine) as i32).max(16);
        let (size, raw) = ((full(w), full(h)), (sized(w), sized(h)));
        let Some(fresh) = self.canvas.fit(&self.gl, size, raw) else {
            return;
        };
        self.frame = self.frame.wrapping_add(1);
        let shift = jitter(self.frame);
        let factor = app.window().scale_factor();
        let gl = &self.gl;
        let c = &self.clock;
        let measured = self.meter.as_mut().is_some_and(|m| m.start(gl));
        // SAFETY: draws into textures owned by `self` with programs that have been linked.
        unsafe {
            for off in [
                glow::BLEND,
                glow::SCISSOR_TEST,
                glow::STENCIL_TEST,
                glow::CULL_FACE,
            ] {
                gl.disable(off);
            }
            gl.bind_vertex_array(Some(self.corners));
            gl.use_program(Some(program));
            let at = |name: &str| gl.get_uniform_location(program, name);
            let four = |s: &[Spring; 4]| s.map(|v| v.at);
            let k = factor * raw.0 as f32 / w as f32;
            gl.uniform_2_f32(at("uRes").as_ref(), raw.0 as f32, raw.1 as f32);
            gl.uniform_4_f32(
                at("uStage").as_ref(),
                c.stage[0].at * k,
                raw.1 as f32 - c.stage[1].at * k,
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
                    TIDE => {
                        v[0] = (c.stage[0].speed / c.stage[2].at.max(1.0) * 0.16).clamp(-1.0, 1.0);
                    }
                    _ => {}
                }
            }
            gl.uniform_4_f32_slice(at("uA").as_ref(), a.as_flattened());
            gl.uniform_4_f32_slice(at("uB").as_ref(), c.b.as_flattened());
            gl.uniform_1_f32_slice(at("uBars").as_ref(), &c.bars.map(|b| b.at));
            gl.uniform_1_f32(at("uT").as_ref(), (c.time % CLOCK) as f32);
            gl.uniform_1_f32(at("uDark").as_ref(), c.dark.at);
            gl.uniform_1_f32(at("uLife").as_ref(), c.life.at);
            gl.uniform_4_f32_slice(at("uMouse").as_ref(), &four(&c.mouse));
            gl.uniform_2_f32(at("uFlow").as_ref(), c.flow[0].at, c.flow[1].at);
            let [x, y] = c.anchor;
            gl.uniform_4_f32(at("uGrab").as_ref(), x, y, c.pull[0].at, c.pull[1].at);
            let rings = c
                .rings
                .map(|([x, y], start, power)| [x, y, start.elapsed().as_secs_f32(), power]);
            gl.uniform_4_f32_slice(at("uRings").as_ref(), rings.as_flattened());
            gl.uniform_4_f32_slice(at("uDrops").as_ref(), c.drops.places().as_flattened());
            gl.uniform_1_i32(at("uDropCount").as_ref(), c.drops.flying() as i32);
            gl.uniform_4_f32(
                at("uMood").as_ref(),
                c.joy.at.max(-0.9),
                c.dismay.at,
                0.0,
                c.lamp.at,
            );
            gl.uniform_2_f32(at("uTilt").as_ref(), c.tilt[0].at, c.tilt[1].at);
            gl.uniform_2_f32(at("uJit").as_ref(), shift[0], shift[1]);
            gl.uniform_2_f32(at("uCost").as_ref(), budget.steps, budget.bounces);
            gl.uniform_1_i32(at("uTiles").as_ref(), 0);

            gl.uniform_1_i32(at("uPass").as_ref(), 0);
            self.canvas.bind_tiles(gl);
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
            gl.uniform_1_i32(at("uPass").as_ref(), 1);
            self.canvas.bind_raw(gl);
            gl.draw_arrays(glow::TRIANGLES, 0, 3);

            let glow_ = if c.life.at > 0.0 { budget.glow } else { 0.0 };
            gl.use_program(Some(self.settle));
            let at = |name: &str| gl.get_uniform_location(self.settle, name);
            let tall = h as f32;
            let place = [
                c.stage[0].at * factor / tall,
                1.0 - c.stage[1].at * factor / tall,
                (c.stage[2].at * factor / tall).max(1e-3),
                1.0,
            ];
            let was = self.canvas.step(gl, place, glow_ > 0.0);
            gl.uniform_1_i32(at("uRaw").as_ref(), 0);
            gl.uniform_1_i32(at("uPast").as_ref(), 1);
            gl.uniform_2_f32(at("uJit").as_ref(), shift[0], shift[1]);
            gl.uniform_4_f32_slice(at("uNow").as_ref(), &place);
            gl.uniform_4_f32_slice(at("uWas").as_ref(), &was);
            gl.uniform_1_f32(at("uMix").as_ref(), if fresh { 1.0 } else { weight });
            gl.uniform_1_f32(at("uRest").as_ref(), f32::from(u8::from(rest)));
            gl.uniform_1_f32(at("uGlow").as_ref(), glow_);
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
        }
        if let Some(meter) = &mut self.meter
            && let Some(ms) = meter.stop(gl, measured)
        {
            self.relief
                .note(ms / 1000.0 / (self.pace.period * self.share));
        }
        if let Some(image) = self.canvas.image() {
            app.global::<Stage>().set_matter(image);
        }
    }
}

impl Meter {
    fn start(&mut self, gl: &glow::Context) -> bool {
        if self.waiting {
            return false;
        }
        // SAFETY: starts a timer query of the current context; `stop` ends it.
        unsafe { gl.begin_query(glow::TIME_ELAPSED, self.query) };
        true
    }

    /// Ends a measurement or reads the previous one, in milliseconds.
    fn stop(&mut self, gl: &glow::Context, started: bool) -> Option<f32> {
        let mut took = None;
        // SAFETY: reads a timer query of the current context.
        unsafe {
            if started {
                gl.end_query(glow::TIME_ELAPSED);
                self.waiting = true;
            } else if gl.get_query_parameter_u32(self.query, glow::QUERY_RESULT_AVAILABLE) != 0 {
                let ns = gl.get_query_parameter_u32(self.query, glow::QUERY_RESULT);
                took = Some(ns as f32 / 1e6);
                self.waiting = false;
            }
        }
        if self.log {
            self.write(took);
        }
        took
    }

    fn write(&mut self, took: Option<f32>) {
        self.gpu.extend(took);
        let now = Instant::now();
        let gap = (now - self.since).as_secs_f32() * 1000.0;
        self.since = now;
        // Longer pauses are rest, not slow frames.
        if gap < 200.0 {
            self.frames.push(gap);
        }
        if self.frames.len() < 240 {
            return;
        }
        let line = |v: &mut Vec<f32>| {
            v.sort_by(f32::total_cmp);
            let at = |q: f32| {
                v.get(((v.len() as f32 - 1.0).max(0.0) * q) as usize)
                    .copied()
            };
            let s = [0.5, 0.95, 0.99, 1.0]
                .map(|q| format!("{:.2}", at(q).unwrap_or(0.0)))
                .join(" / ");
            v.clear();
            s
        };
        eprintln!(
            "venom: кадр {} мс, видеокарта {} мс (p50 / p95 / p99 / максимум)",
            line(&mut self.frames),
            line(&mut self.gpu)
        );
    }
}

impl Drop for Venom {
    fn drop(&mut self) {
        // Runs in the teardown callback, while the context is still current.
        let gl = &self.gl;
        // SAFETY: every object was created here and is not used again.
        unsafe {
            self.canvas.delete(gl);
            gl.delete_program(self.room);
            gl.delete_program(self.settle);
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
            if let Some(meter) = &self.meter {
                gl.delete_query(meter.query);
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
        && old.rate == new.rate
        && old.energy == new.energy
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
        } else {
            let back = self.morph.moving();
            if self.morph.go(wish.form) {
                self.a.swap(0, 1);
                self.b.swap(0, 1);
                if !back {
                    // The new form starts with its own values instead of another's.
                    self.a[1] = wish.a.map(Spring::new);
                    if !wish.still {
                        self.shed(3, 1.5 * wish.energy, now);
                    }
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
            || (wish.form == 2 && (0..self.bars.len()).any(|i| far(&self.bars[i], level(i), 0.10)));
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
        self.energy = wish.energy;
        let near = !wish.still && stage.get_pointer_in() && x.abs() < 2.0 && y.abs() < 1.6;
        self.mouse[2].goal = f32::from(u8::from(near));
        if near {
            if self.mouse[2].at < 0.02 {
                self.mouse[0].jump(x);
                self.mouse[1].jump(y);
            }
            if (self.mouse[0].goal - x).abs() + (self.mouse[1].goal - y).abs() > 0.004 {
                self.touched = now;
            }
            self.mouse[0].goal = x;
            self.mouse[1].goal = y;
        }
        self.tilt[0].goal = if near { x * 0.12 } else { 0.0 };
        self.tilt[1].goal = if near { -y * 0.08 } else { 0.0 };
        self.lamp.goal = if near { x * 0.16 } else { 0.0 };

        let held = near && stage.get_held();
        self.mouse[3].goal = f32::from(u8::from(held));
        if held && !self.held {
            // Taken in the middle of a swing, the skin stays where it is under the hand.
            self.anchor = [x - self.pull[0].at, y - self.pull[1].at];
            self.ring([x, y], now, 0.8);
        }
        if held {
            // The further the skin is drawn, the less it gives.
            let way = [x - self.anchor[0], y - self.anchor[1]];
            let far = (way[0] * way[0] + way[1] * way[1]).sqrt();
            let give = 0.75 / (0.75 + far);
            for (p, w) in self.pull.iter_mut().zip(way) {
                p.goal = w * give;
            }
            let speed = self.pull.map(|p| p.speed);
            let fast = (speed[0] * speed[0] + speed[1] * speed[1]).sqrt();
            if far > 0.45 && fast > 1.2 && now - self.torn > Duration::from_millis(110) {
                self.torn = now;
                self.drops.throw(
                    [
                        self.anchor[0] + self.pull[0].at,
                        self.anchor[1] + self.pull[1].at,
                        0.35,
                    ],
                    [speed[0] * 0.55, speed[1] * 0.55, 0.2],
                    [self.anchor[0] * 0.7, self.anchor[1] * 0.7, 0.1],
                    0.030 + 0.020 * (fast * 7.0).sin().abs(),
                );
            }
        } else {
            if self.held {
                let far = self.pull[0].at.hypot(self.pull[1].at);
                if far > 0.2 {
                    self.ring(self.anchor, now, far.min(1.0));
                }
            }
            self.pull.iter_mut().for_each(|p| p.goal = 0.0);
        }
        self.held = held;

        let heard = [stage.get_taps(), stage.get_cheers(), stage.get_winces()];
        let was = std::mem::replace(&mut self.heard, heard);
        if wish.still || self.wish.is_none() {
            return;
        }
        if heard[0] != was[0] {
            // A control was used: the wave comes from where it stands.
            let [x, y] = place(stage.get_tap_x(), stage.get_tap_y());
            let at = [x.clamp(-1.5, 1.5), y.clamp(-1.3, 1.3)];
            self.ring(at, now, stage.get_tap_power() * wish.energy);
        }
        if heard[1] != was[1] {
            self.joy.speed += 9.0 * wish.energy;
            self.shed(4, 2.2 * wish.energy, now);
        }
        if heard[2] != was[2] {
            self.dismay.speed += 11.0 * wish.energy;
        }
    }

    fn ring(&mut self, at: [f32; 2], now: Instant, power: f32) {
        self.event = now;
        self.rings.rotate_right(1);
        self.rings[0] = (at, now, power);
    }

    /// Lets some drops go in all directions.
    fn shed(&mut self, count: usize, speed: f32, now: Instant) {
        self.event = now;
        let start = (self.time * 1.7) as f32;
        for i in 0..count {
            let way = start + i as f32 * 2.4;
            let (s, c) = way.sin_cos();
            let vary = 0.6 + 0.4 * (way * 5.0).sin();
            self.drops.throw(
                [0.35 * c, 0.30 * s, 0.2],
                [c * speed * vary, s * speed * vary + 0.3, 0.4],
                [0.20 * c, 0.15 * s, 0.0],
                0.028 + 0.022 * vary,
            );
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
        for s in self
            .mouse
            .iter_mut()
            .chain(&mut self.tilt)
            .chain(&mut self.flow)
            .chain([&mut self.lamp])
        {
            s.jump(0.0);
        }
        self.pull = Default::default();
        self.joy = Jelly::default();
        self.dismay = Jelly::default();
        self.rings.iter_mut().for_each(|r| r.2 = 0.0);
        self.drops.clear();
    }

    fn step(&mut self, dt: f32, now: Instant, budget: &Budget, still: bool) {
        self.work = match self.morph.to {
            3 => self.a[1][0].at,
            6 => self.a[1][1].at,
            THOUGHT => 1.0,
            _ => 0.0,
        };
        // A running task keeps the matter moving; without a task it soon falls asleep.
        let awake = !still
            && budget.idle.is_some()
            && (self.work > 0.05
                || self.held
                || now - self.touched < Duration::from_secs(4)
                || now - self.event < budget.awake);
        self.pace.goal = f32::from(u8::from(awake));
        if still {
            self.pace.jump(0.0);
        }
        self.pace.step(2.2, dt);
        if self.pace.at < 0.01 && self.pace.goal == 0.0 {
            self.pace.jump(0.0);
        }
        let push = if self.moving() { 1.0 } else { self.pace.at };
        self.time += f64::from(dt * push.max(self.pace.at) * self.energy);
        self.turn = (self.turn + dt * self.work * 0.9) % (20.0 * std::f32::consts::PI);
        let writes = self.morph.to == TIDE;
        let time = match (writes, self.morph.from) {
            (true, _) => 0.24,
            (_, TIDE | THOUGHT) => 0.60,
            _ => 0.75,
        };
        self.morph.step(time, dt);
        self.a[1].iter_mut().for_each(|s| s.step(6.5, dt));
        self.bars.iter_mut().for_each(|s| s.step(9.0, dt));
        // Letters wait for the wave, so it hurries.
        let rates = if writes {
            [12.0, 30.0, 16.0]
        } else {
            [9.0, 9.0, 8.0]
        };
        for (s, rate) in self.stage.iter_mut().zip(rates) {
            s.step(rate, dt);
        }
        self.floor.step(6.0, dt);
        self.dark.step(26.0, dt);
        self.life.step(3.2, dt);
        self.mouse[0].step(15.0, dt);
        self.mouse[1].step(15.0, dt);
        self.mouse[2].step(7.0, dt);
        self.mouse[3].step(16.0, dt);
        for i in 0..2 {
            let speed = if self.mouse[2].goal > 0.0 {
                self.mouse[i].speed
            } else {
                0.0
            };
            self.flow[i].goal = (speed * 0.16 * self.energy).clamp(-1.3, 1.3);
            self.flow[i].step(9.0, dt);
        }
        self.tilt.iter_mut().for_each(|s| s.step(5.0, dt));
        self.lamp.step(4.0, dt);
        // In the hand the skin follows closely, let go it swings.
        let (rate, damping) = if self.held { (30.0, 0.9) } else { (13.0, 0.26) };
        self.pull.iter_mut().for_each(|p| p.step(rate, damping, dt));
        self.joy.step(9.0, 0.32, dt);
        self.dismay.step(24.0, 0.16, dt);
        self.drops.step(dt);
        for ring in &mut self.rings {
            if now - ring.1 > Duration::from_millis(1800) {
                ring.2 = 0.0;
            }
        }
    }

    fn moving(&self) -> bool {
        self.travelling() || self.a[1].iter().chain(&self.bars).any(Spring::moving)
    }

    /// Something other than a measured value is on its way.
    fn travelling(&self) -> bool {
        self.morph.moving()
            || self.rings.iter().any(|r| r.2 > 0.0)
            || self.drops.flying() > 0
            || self
                .pull
                .iter()
                .chain([&self.joy, &self.dismay])
                .any(Jelly::moving)
            || self
                .stage
                .iter()
                .chain(&self.mouse)
                .chain(&self.flow)
                .chain(&self.tilt)
                .chain([&self.floor, &self.dark, &self.life, &self.lamp])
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
        rate: theme.get_rate(),
        energy: theme.get_energy() / 100.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_lasting_delay_makes_pictures_coarser() {
        let mut relief = Relief::default();
        for i in 0..100 {
            relief.note(if i % 9 == 0 { 2.0 } else { 0.5 });
        }
        assert_eq!(relief.share, 1.0, "редкие задержки ничего не меняют");
        for _ in 0..400 {
            relief.note(1.4);
        }
        assert_eq!(relief.share, 0.35, "у грубости есть предел");
        for _ in 0..4000 {
            relief.note(0.2);
        }
        assert_eq!(
            relief.share, 1.0,
            "свободная видеокарта возвращает чёткость"
        );
    }

    #[test]
    fn pictures_keep_step_with_the_display() {
        for hz in [60.0, 120.0, 144.0, 165.0, 240.0] {
            let mut pace = Pace::default();
            for i in 0..3000 {
                pace.learn((1.0 + 0.1 * (i as f32).sin()) / hz);
                // A pause in between says nothing about the display.
                if i % 90 == 0 {
                    pace.learn(f32::MAX);
                }
            }
            assert!(
                (pace.period * hz - 1.0).abs() < 0.04,
                "{hz}: {}",
                pace.period
            );
            assert_eq!(pace.rate(), hz as i32);
            let none = Duration::ZERO;
            assert_eq!(pace.stride(none, none), 1.0);
            for limit in [30, 60, 120] {
                let rate = 1.0 / (pace.period * pace.stride(none, Duration::from_secs(1) / limit));
                assert!(rate <= limit as f32 * 1.04, "{hz}: {rate} > {limit}");
                assert!(rate > limit as f32 * 0.6 || rate > hz * 0.9, "{hz}: {rate}");
            }
            let calm = 1.0 / (pace.period * pace.stride(Duration::from_micros(17_400), none));
            assert!((50.0..=81.0).contains(&calm), "{hz}: {calm}");
            // Called a little late, the motion still takes one whole step.
            assert_eq!(pace.steady(1.3 / hz), pace.period);
        }
    }

    #[test]
    fn samples_cover_the_pixel_evenly() {
        let all: Vec<_> = (0..32).map(jitter).collect();
        for axis in 0..2 {
            let mean = all.iter().map(|j| j[axis]).sum::<f32>() / 32.0;
            assert!(mean.abs() < 0.06, "{mean}");
            assert!(all.iter().all(|j| j[axis].abs() <= 0.5));
        }
    }
}
