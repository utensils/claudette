//! The window's pixels in a texture, for systems whose back buffer is
//! undefined after each frame.

use eframe::glow::{self, HasContext as _};

use super::rect::PxRect;

pub struct Canvas {
    texture: glow::Texture,
    buffer: glow::Framebuffer,
    size: [u32; 2],
}

impl Canvas {
    /// `None` if the driver cannot; the caller then paints the window itself.
    pub fn new(gl: &glow::Context, size: [u32; 2]) -> Option<Self> {
        if gl.version().major < 3 {
            return None;
        }
        // SAFETY: plain object creation on the current context.
        unsafe {
            let texture = gl.create_texture().ok()?;
            let Ok(buffer) = gl.create_framebuffer() else {
                gl.delete_texture(texture);
                return None;
            };
            gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            for key in [glow::TEXTURE_MIN_FILTER, glow::TEXTURE_MAG_FILTER] {
                gl.tex_parameter_i32(glow::TEXTURE_2D, key, glow::NEAREST as i32);
            }
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA8 as i32,
                size[0] as i32,
                size[1] as i32,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(None),
            );
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(buffer));
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(texture),
                0,
            );
            let made = Self {
                texture,
                buffer,
                size,
            };
            if gl.check_framebuffer_status(glow::FRAMEBUFFER) == glow::FRAMEBUFFER_COMPLETE {
                Some(made)
            } else {
                made.destroy(gl);
                None
            }
        }
    }

    pub fn size(&self) -> [u32; 2] {
        self.size
    }

    /// Painting and reading go to the canvas from here on.
    pub fn bind(&self, gl: &glow::Context) {
        // SAFETY: the framebuffer is alive as long as `self`.
        unsafe { gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.buffer)) };
    }

    /// Copies `area` to the window's back buffer, and leaves that bound.
    pub fn show(&self, gl: &glow::Context, area: PxRect) {
        let bottom = self.size[1] as i32 - area.y1;
        let top = self.size[1] as i32 - area.y0;
        // SAFETY: two different, complete framebuffers of the same size.
        unsafe {
            gl.disable(glow::SCISSOR_TEST);
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(self.buffer));
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, None);
            gl.blit_framebuffer(
                area.x0,
                bottom,
                area.x1,
                top,
                area.x0,
                bottom,
                area.x1,
                top,
                glow::COLOR_BUFFER_BIT,
                glow::NEAREST,
            );
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
        }
    }

    /// Copies all of another framebuffer in here (`into`), or back.
    #[cfg(any(debug_assertions, feature = "debug-server"))]
    pub fn copy(&self, gl: &glow::Context, other: Option<glow::Framebuffer>, into: bool) {
        let (from, to) = if into {
            (other, Some(self.buffer))
        } else {
            (Some(self.buffer), other)
        };
        let [w, h] = self.size.map(|v| v as i32);
        // SAFETY: two different, complete framebuffers of the same size.
        unsafe {
            gl.disable(glow::SCISSOR_TEST);
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, from);
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, to);
            let (all, how) = (glow::COLOR_BUFFER_BIT, glow::NEAREST);
            gl.blit_framebuffer(0, 0, w, h, 0, 0, w, h, all, how);
        }
    }

    pub fn destroy(self, gl: &glow::Context) {
        // SAFETY: both objects were made on this context and are not used again.
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            gl.delete_framebuffer(self.buffer);
            gl.delete_texture(self.texture);
        }
    }

    /// Uploads pixels painted on the CPU (`0xffRRGGBB`, top row first), so
    /// that a screenshot can read them.
    #[cfg(target_os = "linux")]
    pub fn fill(&self, gl: &glow::Context, pixels: &super::raster::Pixels<'_>) {
        let mut bytes = Vec::with_capacity(pixels.data.len() * 4);
        for row in pixels.data.chunks_exact(pixels.width.max(1) as usize).rev() {
            for px in row {
                let [a, r, g, b] = px.to_be_bytes();
                bytes.extend_from_slice(&[r, g, b, a]);
            }
        }
        // SAFETY: `bytes` holds exactly the texture's pixels.
        unsafe {
            gl.bind_texture(glow::TEXTURE_2D, Some(self.texture));
            gl.tex_sub_image_2d(
                glow::TEXTURE_2D,
                0,
                0,
                0,
                self.size[0] as i32,
                self.size[1] as i32,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(Some(&bytes)),
            );
        }
    }
}
