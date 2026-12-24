//! One short-lived, pointer-only Wayland prompt. Never render clipboard bytes.
use crate::{automations, lang::t};
use ab_glyph::{Font, FontRef, ScaleFont, point};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use std::{
    io::Write,
    os::fd::AsFd,
    time::{Duration, Instant},
};
use wayland_client::{
    Connection, Dispatch, QueueHandle, WEnum, delegate_noop,
    globals::{GlobalListContents, registry_queue_init},
    protocol::{
        wl_buffer, wl_compositor, wl_pointer, wl_registry, wl_seat, wl_shm, wl_shm_pool, wl_surface,
    },
};
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1 as shell, zwlr_layer_surface_v1 as layer,
};

const W: i32 = 360;
const H: i32 = 64;
const SCALE: i32 = 2;
const SPLIT: i32 = W - 54;
type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

fn paint(label: &str, light: bool) -> Result<Vec<u8>> {
    let font = FontRef::try_from_slice(include_bytes!("../ui/fonts/GolosText-Bold.ttf"))?;
    let (bg, fg, line) = if light {
        (0xe9eceeu32, 0x0b0c0eu32, 0xc9cdd0u32)
    } else {
        (0x14161a, 0xe9ecee, 0x3a3f45)
    };
    let width = W * SCALE;
    let height = H * SCALE;
    let mut pixels = vec![0u8; (width * height * 4) as usize];
    let mut dot = |x: i32, y: i32, c: u32, alpha: f32| {
        if !(0..width).contains(&x) || !(0..height).contains(&y) {
            return;
        }
        let i = ((y * width + x) * 4) as usize;
        for (dst, src) in pixels[i..i + 3].iter_mut().zip(c.to_le_bytes()) {
            *dst = (*dst as f32 * (1. - alpha) + src as f32 * alpha).round() as u8;
        }
        pixels[i + 3] = 255;
    };
    for y in 0..height {
        for x in 0..width {
            let dx = (28 - x.min(width - 1 - x)).max(0);
            let dy = (28 - y.min(height - 1 - y)).max(0);
            let r = dx * dx + dy * dy;
            if r > 28 * 28 {
                continue;
            }
            let edge = r >= 26 * 26 || (x / SCALE == SPLIT && (14..H - 14).contains(&(y / SCALE)));
            dot(x, y, if edge { line } else { bg }, 1.);
        }
    }
    for (text, x, y, size, color) in [
        (
            "Untitled Desktop",
            20,
            23,
            13.,
            if light { 0x3a3f45 } else { 0xa9b0b5 },
        ),
        (label, 20, 47, 20., fg),
        ("×", W - 35, 39, 25., fg),
    ] {
        let scaled = font.as_scaled(size * SCALE as f32);
        let mut pen = point((x * SCALE) as f32, (y * SCALE) as f32);
        for ch in text.chars() {
            let mut glyph = scaled.scaled_glyph(ch);
            glyph.position = pen;
            pen.x += scaled.h_advance(glyph.id);
            if let Some(out) = scaled.outline_glyph(glyph) {
                let origin = out.px_bounds().min;
                out.draw(|x, y, a| {
                    dot(
                        origin.x as i32 + x as i32,
                        origin.y as i32 + y as i32,
                        color,
                        a,
                    )
                });
            }
        }
    }
    Ok(pixels)
}

#[derive(Default)]
struct Prompt {
    image: Option<(wl_surface::WlSurface, wl_buffer::WlBuffer)>,
    pointer: Option<wl_pointer::WlPointer>,
    target: Option<bool>,
    pressed: Option<bool>,
    answer: Option<bool>,
}
delegate_noop!(Prompt: ignore wl_compositor::WlCompositor);
delegate_noop!(Prompt: ignore wl_surface::WlSurface);
delegate_noop!(Prompt: ignore wl_shm::WlShm);
delegate_noop!(Prompt: ignore wl_shm_pool::WlShmPool);
delegate_noop!(Prompt: ignore wl_buffer::WlBuffer);
delegate_noop!(Prompt: ignore shell::ZwlrLayerShellV1);

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Prompt {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}
impl Dispatch<wl_seat::WlSeat, ()> for Prompt {
    fn event(
        s: &mut Self,
        seat: &wl_seat::WlSeat,
        e: wl_seat::Event,
        _: &(),
        _: &Connection,
        q: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(c),
        } = e
        {
            if !c.contains(wl_seat::Capability::Pointer) {
                s.answer = Some(false);
            } else if s.pointer.is_none() {
                s.pointer = Some(seat.get_pointer(q, ()));
            }
        }
    }
}
impl Dispatch<layer::ZwlrLayerSurfaceV1, ()> for Prompt {
    fn event(
        s: &mut Self,
        l: &layer::ZwlrLayerSurfaceV1,
        e: layer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match e {
            layer::Event::Configure { serial, .. } => {
                l.ack_configure(serial);
                if let Some((surface, buffer)) = s.image.take() {
                    surface.attach(Some(&buffer), 0, 0);
                    surface.damage(0, 0, W, H);
                    surface.commit();
                }
            }
            layer::Event::Closed => s.answer = Some(false),
            _ => {}
        }
    }
}
impl Prompt {
    fn hit(&mut self, x: f64, y: f64) {
        self.target = ((0.0..W as f64).contains(&x) && (0.0..H as f64).contains(&y))
            .then_some(x < SPLIT as f64);
    }
    fn click(&mut self, down: bool) {
        if down {
            self.pressed = self.target;
        } else if let Some(which) = self.pressed.take()
            && self.target == Some(which)
        {
            self.answer = Some(which);
        }
    }
}
impl Dispatch<wl_pointer::WlPointer, ()> for Prompt {
    fn event(
        s: &mut Self,
        _: &wl_pointer::WlPointer,
        e: wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use wl_pointer::Event::*;
        match e {
            Enter {
                surface_x,
                surface_y,
                ..
            }
            | Motion {
                surface_x,
                surface_y,
                ..
            } => s.hit(surface_x, surface_y),
            Leave { .. } => {
                s.target = None;
                s.pressed = None;
            }
            Button {
                button: 0x110,
                state: WEnum::Value(b),
                ..
            } => s.click(b == wl_pointer::ButtonState::Pressed),
            _ => {}
        }
    }
}
fn ask(label: &str, light: bool, seconds: u64) -> Result<bool> {
    let conn = Connection::connect_to_env()?;
    let (globals, mut queue) = registry_queue_init::<Prompt>(&conn)?;
    let q = queue.handle();
    let compositor: wl_compositor::WlCompositor = globals.bind(&q, 3..=4, ())?;
    let shm: wl_shm::WlShm = globals.bind(&q, 1..=1, ())?;
    let _seat: wl_seat::WlSeat = globals.bind(&q, 1..=5, ())?;
    let manager: shell::ZwlrLayerShellV1 = globals.bind(&q, 1..=4, ())?;
    let surface = compositor.create_surface(&q, ());
    let layer = manager.get_layer_surface(
        &surface,
        None,
        shell::Layer::Overlay,
        "nexus-clipboard".into(),
        &q,
        (),
    );
    layer.set_keyboard_interactivity(layer::KeyboardInteractivity::None);
    layer.set_anchor(layer::Anchor::Bottom);
    layer.set_margin(0, 0, 30, 0);
    layer.set_size(W as u32, H as u32);
    surface.set_buffer_scale(SCALE);
    let pixels = paint(label, light)?;
    let mut file = std::fs::File::from(rustix::fs::memfd_create(
        c"nexus-hud",
        rustix::fs::MemfdFlags::CLOEXEC,
    )?);
    file.write_all(&pixels)?;
    let pool = shm.create_pool(file.as_fd(), pixels.len() as i32, &q, ());
    let buffer = pool.create_buffer(
        0,
        W * SCALE,
        H * SCALE,
        W * SCALE * 4,
        wl_shm::Format::Argb8888,
        &q,
        (),
    );
    pool.destroy();
    surface.commit();
    let mut s = Prompt {
        image: Some((surface, buffer)),
        ..Default::default()
    };
    let deadline = Instant::now() + Duration::from_secs(seconds);
    loop {
        queue.dispatch_pending(&mut s)?;
        if Instant::now() >= deadline {
            return Ok(false);
        }
        if let Some(answer) = s.answer {
            return Ok(answer);
        }
        queue.flush()?;
        let Some(guard) = queue.prepare_read() else {
            continue;
        };
        let timeout = Timespec::try_from(deadline.saturating_duration_since(Instant::now()))?;
        if poll(&mut [PollFd::new(&conn, PollFlags::IN)], Some(&timeout))? == 0 {
            return Ok(false);
        }
        guard.read()?;
    }
}

pub fn run(light: bool) -> std::result::Result<String, String> {
    // A repeated compositor bind must not stack layers or retain multiple copies.
    let unavailable = || t("Подсказка Wayland недоступна").to_owned();
    let dir = std::env::var_os("XDG_RUNTIME_DIR").ok_or_else(unavailable)?;
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(std::path::PathBuf::from(dir).join("nexus-clip-hud.lock"))
        .map_err(|_| unavailable())?;
    if lock.try_lock().is_err() {
        return Ok(String::new());
    }
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let (old, _, url) = match rt.block_on(automations::preview()) {
        Ok(change) => change,
        Err(e) => {
            // Do not put command output, secrets or the clipboard itself on the surface.
            let missing = e == t("Установите wl-clipboard");
            let label = if missing {
                &e
            } else {
                t("Нет доступного текста")
            };
            if ask(label, light, 3).is_err() {
                rt.block_on(automations::notify(&e));
            }
            return Err(e);
        }
    };
    let action = if url {
        t("Убрать метки из ссылки")
    } else {
        t("Исправить раскладку")
    };
    let prompt = |label: &str, seconds| {
        ask(label, light, seconds).map_err(|_| {
            // A shortcut has no terminal: without a word it would look broken.
            let text = t("Подсказка Wayland недоступна");
            rt.block_on(automations::notify(text));
            text.to_owned()
        })
    };
    if !prompt(action, 10)? {
        return Ok(String::new());
    }
    if let Some(change) = rt.block_on(automations::clipboard(url, Some(old)))?
        && prompt(t("Вернуть исходный текст"), 6)?
    {
        return rt.block_on(change.undo());
    }
    Ok(String::new())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_click_through_or_drag() {
        let mut p = Prompt::default();
        p.hit(20., 32.);
        p.click(false);
        assert_eq!(p.answer, None);
        p.click(true);
        p.hit(340., 32.);
        p.click(false);
        assert_eq!(p.answer, None);
        p.click(true);
        p.click(false);
        assert_eq!(p.answer, Some(false));
        p.hit(50., 20.);
        p.click(true);
        p.click(false);
        assert_eq!(p.answer, Some(true));
    }
    #[test]
    fn contrast_and_alpha() {
        for light in [true, false] {
            let bytes = paint("Исправить раскладку", light).unwrap();
            if let Some(dir) = std::env::var_os("NEXUS_SHOTS") {
                std::fs::write(
                    std::path::Path::new(&dir).join(format!("hud-{light}.bgra")),
                    &bytes,
                )
                .unwrap();
            }
            assert_eq!(bytes[3], 0);
            assert_eq!(bytes.len(), (W * H * SCALE * SCALE * 4) as usize);
            assert_eq!(bytes[bytes.len() / 2 + 3 + 200], 255);
        }
    }
}
