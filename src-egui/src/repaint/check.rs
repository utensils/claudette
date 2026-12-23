//! Paints each frame a second time, in full, and compares the pixels.
//!
//! `CLAUDETTE_REPAINT=check`. Differences are logged with both pictures saved
//! (`CLAUDETTE_REPAINT_DIR`, or the temporary directory). Pixels that a scroll
//! moved keep the dithering of the place they came from, so a gradient may be
//! off by a step per layer. CPU frames are compared with full CPU frames
//! and with OpenGL's. A frame that is not shown is compared with what the
//! window shows. `CLAUDETTE_REPAINT=check,scene` adds random shapes.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use eframe::glow::{self, HasContext as _};
use egui::epaint::ClippedShape;
use egui::{Color32, ColorImage};

use super::canvas::Canvas;
use super::frames::Look;
use super::paint::{Way, clear};
use super::plan::Shift;
#[cfg(target_os = "linux")]
use super::raster::{Pixels, Rasterizer};
use super::rect::PxRect;
use super::scene::{Scene, Stage};

pub struct Frame<'a> {
    pub gl: &'a glow::Context,
    pub ctx: &'a egui::Context,
    pub look: Look,
    /// What was moved, then what was painted.
    pub shifts: &'a [Shift],
    pub areas: &'a [PxRect],
}

/// What frames are compared with. Nothing of this module but the rasterizer
/// has a part in it: egui's own shapes, tessellated by egui.
#[derive(Default)]
pub struct Check {
    /// The newest frame.
    pub shapes: Vec<ClippedShape>,
    /// What the window shows: with OpenGL a full picture made when it was, on
    /// the CPU the very pixels.
    shown: Option<ColorImage>,
    /// `CLAUDETTE_REPAINT=scene`.
    scene: Option<(f32, Scene)>,
    texts: Vec<Arc<egui::Galley>>,
}

/// Largest difference per channel that dithering and rounding explain.
const TOLERANCE: u8 = 3;

/// The same between the CPU's painting and OpenGL's, which round every layer in
/// their own way.
#[cfg(target_os = "linux")]
const TOLERANCE_OPENGL: u8 = 4;

/// Pictures of this many bad frames are kept.
const MAX_SAVED: u32 = 20;

static FRAMES: AtomicU32 = AtomicU32::new(0);
static BAD: AtomicU32 = AtomicU32::new(0);
/// Frames that were not shown, among the others.
static STILL: AtomicU32 = AtomicU32::new(0);

impl Check {
    /// For a frame in the bound framebuffer. The whole one is painted in the
    /// same place: a window's rows run the other way than a texture's, which
    /// decides edges that pass right between two pixels.
    pub fn gl(&mut self, frame: &Frame<'_>, painter: &mut eframe::egui_glow::Painter) {
        let painted = painter.read_screen_rgba(frame.look.size);
        if let Some(full) = self.in_place(frame, painter) {
            compare(frame, "full", &painted, &full, TOLERANCE);
        }
        self.shown = self.aside(frame, painter);
    }

    /// Paints everything into a texture and reads it.
    fn aside(
        &self,
        frame: &Frame<'_>,
        painter: &mut eframe::egui_glow::Painter,
    ) -> Option<ColorImage> {
        let gl = frame.gl;
        // SAFETY: a query on the current context.
        let bound = unsafe { gl.get_parameter_framebuffer(glow::DRAW_FRAMEBUFFER_BINDING) };
        let canvas = Canvas::new(gl, frame.look.size)?;
        canvas.bind(gl);
        let full = self.whole(frame, painter);
        canvas.destroy(gl);
        // SAFETY: it was bound before.
        unsafe { gl.bind_framebuffer(glow::FRAMEBUFFER, bound) };
        Some(full)
    }

    /// Paints everything into the bound framebuffer, reads it, and puts back
    /// what was there.
    fn in_place(
        &self,
        frame: &Frame<'_>,
        painter: &mut eframe::egui_glow::Painter,
    ) -> Option<ColorImage> {
        let gl = frame.gl;
        // SAFETY: a query on the current context.
        let bound = unsafe { gl.get_parameter_framebuffer(glow::DRAW_FRAMEBUFFER_BINDING) };
        let kept = Canvas::new(gl, frame.look.size)?;
        kept.copy(gl, bound, true);
        // SAFETY: it was bound before.
        unsafe { gl.bind_framebuffer(glow::FRAMEBUFFER, bound) };
        let full = self.whole(frame, painter);
        kept.copy(gl, bound, false);
        kept.destroy(gl);
        // SAFETY: as above.
        unsafe { gl.bind_framebuffer(glow::FRAMEBUFFER, bound) };
        Some(full)
    }

    /// Paints everything into the bound framebuffer and reads it.
    fn whole(&self, frame: &Frame<'_>, painter: &mut eframe::egui_glow::Painter) -> ColorImage {
        let look = frame.look;
        clear(frame.gl, look, look.screen());
        let scale = look.pixels_per_point;
        let primitives = frame.ctx.tessellate(self.shapes.clone(), scale);
        painter.paint_primitives(look.size, scale, &primitives);
        painter.read_screen_rgba(look.size)
    }

    /// For a frame that was not shown because nothing changed.
    pub fn skipped(
        &mut self,
        frame: &Frame<'_>,
        painter: &mut eframe::egui_glow::Painter,
        way: &Way,
    ) {
        let Some(shown) = &self.shown else {
            return;
        };
        let full = match way {
            #[cfg(target_os = "linux")]
            Way::Soft(soft) => Some(self.by_cpu(frame, &soft.raster)),
            // Not in the window: a back buffer that is taken but not shown
            // keeps its size through a resize.
            Way::Window | Way::Canvas(_) => self.aside(frame, painter),
        };
        if let Some(full) = full {
            STILL.fetch_add(1, Ordering::Relaxed);
            compare(frame, "still", shown, &full, TOLERANCE);
        }
    }

    /// For a frame painted on the CPU: against a full one, and against
    /// OpenGL's if `opengl`.
    #[cfg(target_os = "linux")]
    pub fn soft(
        &mut self,
        frame: &Frame<'_>,
        painter: &mut eframe::egui_glow::Painter,
        raster: &Rasterizer,
        pixels: &Pixels<'_>,
        opengl: bool,
    ) {
        let painted = image(pixels);
        let full = self.by_cpu(frame, raster);
        compare(frame, "full", &painted, &full, TOLERANCE);
        if opengl && let Some(full) = self.aside(frame, painter) {
            compare(frame, "opengl", &painted, &full, TOLERANCE_OPENGL);
        }
        self.shown = Some(painted);
    }

    #[cfg(target_os = "linux")]
    fn by_cpu(&self, frame: &Frame<'_>, raster: &Rasterizer) -> ColorImage {
        let look = frame.look;
        let screen = look.screen();
        let [r, g, b, _] = look.clear_color.map(|c| (c * 255.0).round() as u8);
        let mut data = vec![0; (look.size[0] * look.size[1]) as usize];
        let mut full = Pixels {
            width: screen.x1,
            height: screen.y1,
            data: &mut data,
        };
        full.fill(screen, Color32::from_rgb(r, g, b));
        let scale = look.pixels_per_point;
        let primitives = frame.ctx.tessellate(self.shapes.clone(), scale);
        super::soft::paint_primitives(raster, &mut full, &primitives, scale);
        image(&full)
    }

    /// Lays random shapes over a frame.
    pub fn scene(&mut self, ctx: &egui::Context, look: Look, shapes: &mut Vec<ClippedShape>) {
        // Anew each time: galleys die with the font atlas.
        let texts: Vec<_> = (0..12u8)
            .map(|i| {
                let font = egui::FontId::proportional(9.0 + f32::from(i));
                let text = format!("line {i} fi AV office\nsecond {i}");
                ctx.fonts_mut(|f| f.layout(text, font, Color32::GRAY, 90.0))
            })
            .collect();
        let known = self.texts.len() == texts.len()
            && texts
                .iter()
                .zip(&self.texts)
                .all(|(a, b)| Arc::ptr_eq(a, b));
        self.texts.clone_from(&texts);
        if !known {
            // This frame's glyphs are uploaded already, these with the next.
            return;
        }
        let stage = stage(look, &texts);
        let scale = look.pixels_per_point;
        if self.scene.as_ref().is_none_or(|(at, _)| *at != scale) {
            self.scene = Some((scale, Scene::new(1, stage, false, false)));
        }
        if let Some((_, scene)) = &mut self.scene {
            shapes.extend(scene.next(stage));
        }
    }
}

/// Without pictures of the font atlas, which gets new glyphs all the time.
fn stage(look: Look, texts: &[Arc<egui::Galley>]) -> Stage<'_> {
    let [w, h] = look.size.map(|v| v as f32 / look.pixels_per_point);
    Stage {
        size: egui::vec2(w, h),
        pixels_per_point: look.pixels_per_point,
        atlas: [0, 0],
        texts,
    }
}

#[cfg(target_os = "linux")]
fn image(p: &Pixels<'_>) -> ColorImage {
    let unpack = |px: &u32| {
        let [_, r, g, b] = px.to_be_bytes();
        Color32::from_rgb(r, g, b)
    };
    let size = [p.width as usize, p.height as usize];
    ColorImage::new(size, p.data.iter().map(unpack).collect())
}

fn compare(frame: &Frame<'_>, with: &str, painted: &ColorImage, full: &ColorImage, tolerance: u8) {
    let width = frame.look.size[0] as i32;
    let frames = FRAMES.fetch_add(1, Ordering::Relaxed) + 1;
    let (mut worst, mut count) = (0u8, 0u32);
    let mut area = PxRect::new(i32::MAX, i32::MAX, 0, 0);
    for (i, (a, b)) in painted.pixels().iter().zip(full.pixels()).enumerate() {
        let off = (0..3).map(|c| a[c].abs_diff(b[c])).max().unwrap_or(0);
        worst = worst.max(off);
        if off > tolerance {
            count += 1;
            let (x, y) = (i as i32 % width, i as i32 / width);
            area = area.union(PxRect::new(x, y, x + 1, y + 1));
        }
    }
    if count > 0 {
        let bad = BAD.fetch_add(1, Ordering::Relaxed) + 1;
        tracing::error!(
            target: "claudette::repaint",
            with, frames, bad, count, worst, ?area, shifts = ?frame.shifts, areas = ?frame.areas,
            "a painted frame differs from the full one"
        );
        if bad <= MAX_SAVED {
            save(&format!("{bad:03}-painted.png"), painted);
            save(&format!("{bad:03}-{with}.png"), full);
        }
    }
    if frames.is_multiple_of(101) {
        let bad = BAD.load(Ordering::Relaxed);
        tracing::warn!(target: "claudette::repaint", with, frames, bad, worst, still = STILL.load(Ordering::Relaxed), "repaint check");
    }
}

fn save(name: &str, image: &ColorImage) {
    let dir =
        std::env::var_os("CLAUDETTE_REPAINT_DIR").map_or_else(std::env::temp_dir, PathBuf::from);
    let [width, height] = image.resolution();
    let write = || -> Result<(), Box<dyn std::error::Error>> {
        let file = std::fs::File::create(dir.join(name))?;
        let mut png = png::Encoder::new(file, width as u32, height as u32);
        png.set_color(png::ColorType::Rgba);
        let bytes: Vec<u8> = image.pixels().iter().flat_map(|p| p.to_array()).collect();
        png.write_header()?.write_image_data(&bytes)?;
        Ok(())
    };
    if let Err(e) = write() {
        tracing::warn!(target: "claudette::repaint", "could not save {name}: {e}");
    }
}
