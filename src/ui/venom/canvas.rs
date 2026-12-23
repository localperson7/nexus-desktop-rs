//! The textures one picture of the matter goes through.
use glow::HasContext;
use std::num::NonZeroU32;

/// Pixels of a picture along one side of a tile, the same as in `matter.glsl`.
const TILE: i32 = 8;

type Size = (i32, i32);

fn tiles((w, h): Size) -> Size {
    ((w + TILE - 1) / TILE, (h + TILE - 1) / TILE)
}

pub struct Canvas {
    target: glow::Framebuffer,
    /// The driver can draw into half floats, so averaging many pictures loses nothing.
    fine: bool,
    /// Coarse map of distances, and the new picture.
    raw: Option<([glow::Texture; 2], Size)>,
    /// Previous pictures; the two take turns.
    past: Option<([glow::Texture; 2], Size)>,
    turn: usize,
    /// What the interface shows.
    shown: Option<(glow::Texture, Size)>,
    changed: bool,
    /// Where the form stood in the previous picture.
    was: [f32; 4],
}

impl Canvas {
    pub fn new(gl: &glow::Context) -> Option<Self> {
        // SAFETY: creates objects in the current context; `delete` removes them.
        let target = unsafe { gl.create_framebuffer().ok()? };
        let mut new = Self {
            target,
            fine: true,
            raw: None,
            past: None,
            turn: 0,
            shown: None,
            changed: false,
            was: [0.0; 4],
        };
        // SAFETY: tries out a small texture; the caller restores the framebuffer.
        unsafe {
            let probe = new.texture(gl, (4, 4), glow::RGBA16F, 1)?;
            new.draw_into(gl, &[probe], (4, 4));
            new.fine = gl.check_framebuffer_status(glow::FRAMEBUFFER) == glow::FRAMEBUFFER_COMPLETE;
            new.draw_into(gl, &[], (4, 4));
            gl.delete_texture(probe);
        }
        Some(new)
    }

    /// Makes everything the right size. Returns whether there is no past to build on.
    pub fn fit(&mut self, gl: &glow::Context, size: Size, raw: Size) -> Option<bool> {
        let deep = if self.fine {
            glow::RGBA16F
        } else {
            glow::RGBA8
        };
        // SAFETY: replaces textures owned by `self`; the interface gets the new one from `image`.
        unsafe {
            if self.raw.is_none_or(|(_, old)| old != raw) {
                if let Some((old, _)) = self.raw.take() {
                    old.into_iter().for_each(|t| gl.delete_texture(t));
                }
                let tiles = self.texture(gl, tiles(raw), glow::RGBA8, 1)?;
                self.raw = Some(([tiles, self.texture(gl, raw, deep, 6)?], raw));
            }
            let fresh = self.past.is_none_or(|(_, old)| old != size);
            if fresh {
                if let Some((old, _)) = self.past.take() {
                    old.into_iter().for_each(|t| gl.delete_texture(t));
                }
                let pair = [
                    self.texture(gl, size, deep, 1)?,
                    self.texture(gl, size, deep, 1)?,
                ];
                self.past = Some((pair, size));
            }
            if self.shown.is_none_or(|(_, old)| old != size) {
                if let Some((old, _)) = self.shown.take() {
                    gl.delete_texture(old);
                }
                self.shown = Some((self.texture(gl, size, glow::RGBA8, 1)?, size));
                self.changed = true;
            }
            Some(fresh)
        }
    }

    pub fn bind_tiles(&self, gl: &glow::Context) {
        if let Some(([map, _], size)) = self.raw {
            // SAFETY: both textures belong to `self`.
            unsafe {
                bind(gl, 0, None);
                self.draw_into(gl, &[map], tiles(size));
            }
        }
    }

    pub fn bind_raw(&self, gl: &glow::Context) {
        if let Some(([tiles, raw], size)) = self.raw {
            // SAFETY: both textures belong to `self`.
            unsafe {
                bind(gl, 0, Some(tiles));
                self.draw_into(gl, &[raw], size);
            }
        }
    }

    /// Prepares the last pass and returns where the form stood before.
    pub fn step(&mut self, gl: &glow::Context, place: [f32; 4], glow_: bool) -> [f32; 4] {
        if let (Some(([_, raw], _)), Some((past, size)), Some((shown, _))) =
            (self.raw, self.past, self.shown)
        {
            // SAFETY: all textures belong to `self`, none is read and written at once.
            unsafe {
                bind(gl, 0, Some(raw));
                if glow_ {
                    gl.generate_mipmap(glow::TEXTURE_2D);
                }
                bind(gl, 1, Some(past[self.turn]));
                self.turn ^= 1;
                self.draw_into(gl, &[past[self.turn], shown], size);
            }
        }
        let was = std::mem::replace(&mut self.was, place);
        if was[2] > 0.0 { was } else { place }
    }

    /// The picture for the interface, when it is another texture than before.
    pub fn image(&mut self) -> Option<slint::Image> {
        let (texture, (w, h)) = self.shown.filter(|_| std::mem::take(&mut self.changed))?;
        let size = (w as u32, h as u32).into();
        let id = NonZeroU32::from(texture.0);
        // SAFETY: the texture outlives its use: `fit` announces the next one when it replaces it.
        let image =
            unsafe { slint::BorrowedOpenGLTextureBuilder::new_gl_2d_rgba_texture(id, size) };
        Some(
            image
                .origin(slint::BorrowedOpenGLTextureOrigin::BottomLeft)
                .build(),
        )
    }

    pub fn rests(&self) -> bool {
        self.raw.is_none() && self.past.is_none()
    }

    /// Keeps only what is on screen.
    pub fn rest(&mut self, gl: &glow::Context) {
        for (old, _) in self.raw.take().into_iter().chain(self.past.take()) {
            // SAFETY: the textures belong to `self` and are not used again.
            old.into_iter()
                .for_each(|t| unsafe { gl.delete_texture(t) });
        }
    }

    pub fn delete(&mut self, gl: &glow::Context) {
        self.rest(gl);
        // SAFETY: the objects belong to `self` and are not used again.
        unsafe {
            if let Some((shown, _)) = self.shown.take() {
                gl.delete_texture(shown);
            }
            gl.delete_framebuffer(self.target);
        }
    }

    unsafe fn draw_into(&self, gl: &glow::Context, to: &[glow::Texture], (w, h): Size) {
        const PLACES: [u32; 2] = [glow::COLOR_ATTACHMENT0, glow::COLOR_ATTACHMENT1];
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.target));
            for (i, place) in PLACES.into_iter().enumerate() {
                let to = to.get(i).copied();
                gl.framebuffer_texture_2d(glow::FRAMEBUFFER, place, glow::TEXTURE_2D, to, 0);
            }
            gl.draw_buffers(&PLACES[..to.len().max(1)]);
            gl.viewport(0, 0, w, h);
        }
    }

    unsafe fn texture(
        &self,
        gl: &glow::Context,
        (w, h): Size,
        format: u32,
        levels: i32,
    ) -> Option<glow::Texture> {
        unsafe {
            let texture = gl.create_texture().ok()?;
            bind(gl, 0, Some(texture));
            gl.tex_storage_2d(glow::TEXTURE_2D, levels, format, w, h);
            let small = if levels > 1 {
                glow::LINEAR_MIPMAP_LINEAR
            } else {
                glow::LINEAR
            };
            for (key, value) in [
                (glow::TEXTURE_MIN_FILTER, small),
                (glow::TEXTURE_MAG_FILTER, glow::LINEAR),
                (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
                (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
            ] {
                gl.tex_parameter_i32(glow::TEXTURE_2D, key, value as i32);
            }
            Some(texture)
        }
    }
}

unsafe fn bind(gl: &glow::Context, unit: u32, texture: Option<glow::Texture>) {
    unsafe {
        gl.active_texture(glow::TEXTURE0 + unit);
        gl.bind_texture(glow::TEXTURE_2D, texture);
    }
}
