//! Paints and shows frames on Linux and Windows.
//!
//! There are three ways, best one first:
//!
//! - **The window's own buffers.** With a GPU and a window system that tells
//!   how old a back buffer is, everything that changed since is painted right
//!   into it.
//! - **A canvas.** Where a back buffer is undefined after each frame (Windows,
//!   some X11 drivers), a texture keeps the pixels and is copied over.
//! - **The CPU** (`soft`), where OpenGL would run there too.

use std::collections::VecDeque;
use std::sync::Arc;

use eframe::glow::{self, HasContext as _};
#[cfg(target_os = "linux")]
use eframe::glutin::context::PossiblyCurrentContext;
use eframe::glutin::error::Error;
use eframe::glutin::surface::GlSurface as _;
#[cfg(target_os = "linux")]
use eframe::glutin::surface::{Rect as GlRect, Surface};
use eframe::{GlowFrame, GlowTarget};
use egui::epaint::{ClippedPrimitive, ClippedShape, Shape};
use egui::{Rect, pos2};
use raw_window_handle::{HasWindowHandle as _, RawWindowHandle};

use super::canvas::Canvas;
use super::frames::{Frames, Look};
use super::item::{Item, dropped, local};
#[cfg(any(debug_assertions, feature = "debug-server"))]
use super::plan::Shift;
use super::rect::{Damage, PxRect};
#[cfg(target_os = "linux")]
use super::soft::Soft;

/// `CLAUDETTE_REPAINT`, a comma separated list, for tests and comparisons.
#[derive(Clone, Copy, Default)]
struct Options {
    /// Everything counts as changed.
    full: bool,
    /// Compare every frame with one painted in full.
    #[cfg(any(debug_assertions, feature = "debug-server"))]
    check: bool,
    /// Log what each frame changed and what that took.
    #[cfg(any(debug_assertions, feature = "debug-server"))]
    log: bool,
    /// Lay random shapes over every frame.
    #[cfg(any(debug_assertions, feature = "debug-server"))]
    scene: bool,
    /// Use the CPU, or the canvas, wherever this runs.
    #[cfg(target_os = "linux")]
    soft: bool,
    canvas: bool,
    /// Never use the CPU.
    gl: bool,
}

impl Options {
    fn from_env() -> Self {
        let text = std::env::var("CLAUDETTE_REPAINT").unwrap_or_default();
        let has = |word: &str| text.split(',').any(|w| w.trim() == word);
        Self {
            full: has("full"),
            #[cfg(any(debug_assertions, feature = "debug-server"))]
            check: has("check"),
            #[cfg(any(debug_assertions, feature = "debug-server"))]
            log: has("log"),
            #[cfg(any(debug_assertions, feature = "debug-server"))]
            scene: has("scene"),
            #[cfg(target_os = "linux")]
            soft: has("soft"),
            canvas: has("canvas"),
            gl: has("gl"),
        }
    }
}

pub enum Way {
    /// Straight into the back buffer.
    Window,
    Canvas(Option<Canvas>),
    #[cfg(target_os = "linux")]
    Soft(Box<Soft>),
}

/// Frames a buffer can lag behind, at most. An older one is painted from
/// scratch.
const HISTORY: usize = 3;

#[derive(Default)]
pub struct Repainter {
    options: Option<Options>,
    way: Option<Way>,
    /// The window it all belongs to. eframe can replace it.
    window: Option<u64>,
    frames: Frames,
    /// What the newest frame changes on screen. Never empty when it is shown.
    changed: Vec<PxRect>,
    /// The same of the frames shown before it, latest first.
    before: VecDeque<Vec<PxRect>>,
    height: i32,
    /// It looks like the one on screen, so it is not shown.
    skipped: bool,
    /// The last screenshot of a window painted on the CPU.
    #[cfg(target_os = "linux")]
    exposed: Option<Canvas>,
    /// To ask for another frame if this one does not reach the window.
    #[cfg(target_os = "linux")]
    ctx: Option<egui::Context>,
    /// The CPU's pixels did not get there: the next frame is OpenGL's.
    #[cfg(target_os = "linux")]
    failed: bool,
    /// Another framebuffer than the window's is bound, for a screenshot.
    bound: Option<Arc<glow::Context>>,
    #[cfg(any(debug_assertions, feature = "debug-server"))]
    check: super::check::Check,
}

impl Repainter {
    /// Whether the last frame was not worth showing. Nothing then holds the
    /// next one back until the display is ready for it.
    pub fn skipped(&self) -> bool {
        self.skipped
    }

    /// Whether showing a frame leaves the next one free to start at once: X11
    /// takes plain pixels without waiting for the display.
    pub fn unpaced(&self) -> bool {
        #[cfg(target_os = "linux")]
        if let Some(Way::Soft(soft)) = &self.way {
            return soft.forgets;
        }
        false
    }

    pub fn paint(&mut self, frame: GlowFrame<'_>) {
        let options = *self.options.get_or_insert_with(Options::from_env);
        let gl = Arc::clone(frame.painter.gl());
        #[cfg(target_os = "linux")]
        if std::mem::take(&mut self.failed) {
            self.fall_back(frame.painter);
        }
        let id = u64::from(frame.target.window.id());
        if self.window.replace(id).is_some_and(|old| old != id) {
            // Nothing painted so far is in this one.
            self.frames.forget();
            self.before.clear();
            #[cfg(target_os = "linux")]
            self.follow(frame.target, frame.painter);
        }
        let options = self.options.unwrap_or(options);
        let way = self
            .way
            .get_or_insert_with(|| choose(options, &gl, frame.target));

        for (id, deltas) in frame.textures_delta.set.drain() {
            for delta in deltas {
                self.frames.texture_changed(id, delta.is_whole());
                match way {
                    #[cfg(target_os = "linux")]
                    Way::Soft(soft) => {
                        #[cfg(any(debug_assertions, feature = "debug-server"))]
                        if options.check {
                            frame.painter.set_texture(id, &delta);
                        }
                        soft.raster.set_texture(id, delta);
                    }
                    _ => frame.painter.set_texture(id, &delta),
                }
            }
        }

        let look = Look {
            size: frame.size_px,
            pixels_per_point: frame.pixels_per_point,
            clear_color: frame.clear_color,
        };
        if options.full {
            self.frames.forget();
        }
        #[cfg(any(debug_assertions, feature = "debug-server"))]
        let shapes = {
            let mut shapes = frame.shapes;
            if options.scene {
                self.check.scene(frame.egui_ctx, look, &mut shapes);
            }
            if options.check {
                self.check.shapes.clone_from(&shapes);
            }
            shapes
        };
        #[cfg(not(any(debug_assertions, feature = "debug-server")))]
        let shapes = frame.shapes;
        self.frames.push(look, shapes);
        self.changed.clear();
        self.changed
            .extend_from_slice(self.frames.since(1, false).damage.rects());
        self.height = look.screen().y1;
        let empty = frame.size_px[0] == 0 || frame.size_px[1] == 0;
        self.skipped =
            empty || (self.changed.is_empty() && !frame.needed && may_skip(frame.target));
        if self.changed.is_empty() {
            // No damage at all would stand for the whole window.
            self.changed.push(PxRect::new(0, 0, 1, 1));
        }

        if self.skipped {
            #[cfg(any(debug_assertions, feature = "debug-server"))]
            if options.check {
                let still = super::check::Frame {
                    gl: &gl,
                    ctx: frame.egui_ctx,
                    look,
                    shifts: &[],
                    areas: &[],
                };
                self.check.skipped(&still, frame.painter, way);
            }
        } else {
            let mut paint = Paint {
                gl: &gl,
                painter: frame.painter,
                ctx: frame.egui_ctx,
                frames: &self.frames,
                changed: &self.changed,
                before: &self.before,
                look,
                #[cfg(any(debug_assertions, feature = "debug-server"))]
                options,
                #[cfg(any(debug_assertions, feature = "debug-server"))]
                check: &mut self.check,
            };
            // SAFETY: the window's own framebuffer.
            unsafe { gl.bind_framebuffer(glow::FRAMEBUFFER, None) };
            match way {
                Way::Window => {
                    let stale = paint.stale(frame.target);
                    paint.areas(stale.rects());
                }
                Way::Canvas(canvas) => {
                    paint.canvas(frame.target, canvas);
                    if let Some(canvas) = canvas
                        && frame.screenshot
                    {
                        canvas.bind(&gl);
                        self.bound = Some(gl);
                    }
                }
                #[cfg(target_os = "linux")]
                Way::Soft(soft) => {
                    let exposed = frame.screenshot.then_some(&mut self.exposed);
                    match paint.soft(soft, exposed) {
                        Ok(()) if frame.screenshot => self.bound = Some(gl),
                        Ok(()) => {}
                        Err(e) => {
                            self.skipped = true;
                            self.fails(frame.egui_ctx, &e);
                        }
                    }
                    self.ctx = Some(frame.egui_ctx.clone());
                }
            }
        }

        for id in frame.textures_delta.free.drain() {
            self.frames.texture_freed(id);
            match &mut self.way {
                #[cfg(target_os = "linux")]
                Some(Way::Soft(soft)) => {
                    #[cfg(any(debug_assertions, feature = "debug-server"))]
                    if options.check {
                        frame.painter.free_texture(id);
                    }
                    soft.raster.free_texture(id);
                }
                _ => frame.painter.free_texture(id),
            }
        }
    }

    pub fn present(&mut self, target: GlowTarget<'_>) -> Result<(), Error> {
        if let Some(gl) = self.bound.take() {
            // The screenshot is taken; other painters expect the window's.
            // SAFETY: its own framebuffer.
            unsafe { gl.bind_framebuffer(glow::FRAMEBUFFER, None) };
        }
        if self.skipped {
            return Ok(());
        }
        let GlowTarget {
            window,
            surface,
            context,
        } = target;
        window.pre_present_notify();
        #[cfg(target_os = "linux")]
        if let Some(Way::Soft(soft)) = &mut self.way {
            match soft.show(&self.changed) {
                Ok(()) => self.frames.show(HISTORY),
                Err(e) => {
                    if let Some(ctx) = self.ctx.take() {
                        self.fails(&ctx, &e);
                    }
                }
            }
            return Ok(());
        }
        match (surface, context) {
            // Where the window system may need any pixel again (`may_skip`),
            // it gets them all: the buffer is complete, only not the damage.
            #[cfg(target_os = "linux")]
            (Surface::Egl(surface), PossiblyCurrentContext::Egl(context)) if may_skip(target) => {
                let damage: Vec<GlRect> = self
                    .changed
                    .iter()
                    .map(|r| GlRect::new(r.x0, self.height - r.y1, r.width(), r.height()))
                    .collect();
                surface.swap_buffers_with_damage(context, &damage)?;
            }
            _ => surface.swap_buffers(context)?,
        }
        // Only now is it what later frames are compared with.
        self.frames.show(1);
        self.before.push_front(std::mem::take(&mut self.changed));
        self.before.truncate(HISTORY);
        Ok(())
    }

    /// The CPU cannot reach the window (after all).
    #[cfg(target_os = "linux")]
    fn fails(&mut self, ctx: &egui::Context, e: &softbuffer::SoftBufferError) {
        tracing::error!(target: "claudette::repaint", "the CPU cannot show a frame: {e}");
        self.failed = true;
        ctx.request_repaint();
    }

    /// The window is another one, so its plain pixels are too.
    #[cfg(target_os = "linux")]
    fn follow(&mut self, target: GlowTarget<'_>, painter: &mut eframe::egui_glow::Painter) {
        if let Some(Way::Soft(old)) = &mut self.way {
            if let Some(mut new) = Soft::new(target.window) {
                std::mem::swap(&mut new.raster, &mut old.raster);
                **old = new;
            } else {
                self.fall_back(painter);
            }
        }
    }

    /// OpenGL then, on whatever it runs, with the textures that went elsewhere
    /// so far.
    #[cfg(target_os = "linux")]
    fn fall_back(&mut self, painter: &mut eframe::egui_glow::Painter) {
        if let Some(Way::Soft(soft)) = self.way.take() {
            for (id, texture) in soft.raster.into_textures() {
                painter.set_texture(id, &texture);
            }
        }
        self.options = Some(Options {
            gl: true,
            ..self.options.unwrap_or_default()
        });
        self.frames.forget();
        self.before.clear();
    }
}

struct Paint<'a> {
    gl: &'a glow::Context,
    painter: &'a mut eframe::egui_glow::Painter,
    ctx: &'a egui::Context,
    frames: &'a Frames,
    changed: &'a [PxRect],
    before: &'a VecDeque<Vec<PxRect>>,
    look: Look,
    #[cfg(any(debug_assertions, feature = "debug-server"))]
    options: Options,
    #[cfg(any(debug_assertions, feature = "debug-server"))]
    check: &'a mut super::check::Check,
}

impl Paint<'_> {
    /// What the back buffer lacks of the newest frame.
    fn stale(&self, target: GlowTarget<'_>) -> Damage {
        let mut stale = Damage::for_gpu();
        // 1 is what the last frame left, 0 is unknown.
        let age = target.surface.buffer_age() as usize;
        if age == 0 || self.before.len() + 1 < age {
            stale.add(self.look.screen());
            return stale;
        }
        let older = self.before.iter().take(age - 1).flatten();
        for r in self.changed.iter().chain(older) {
            stale.add(*r);
        }
        stale
    }

    fn canvas(&mut self, target: GlowTarget<'_>, slot: &mut Option<Canvas>) {
        let fits = slot.as_ref().is_some_and(|c| c.size() == self.look.size);
        if !fits {
            if let Some(old) = slot.take() {
                old.destroy(self.gl);
            }
            *slot = Canvas::new(self.gl, self.look.size);
        }
        let whole = [self.look.screen()];
        let Some(canvas) = slot else {
            self.areas(&whole);
            return;
        };
        canvas.bind(self.gl);
        self.areas(if fits { self.changed } else { &whole });
        for area in self.stale(target).rects() {
            canvas.show(self.gl, *area);
        }
    }

    #[cfg(target_os = "linux")]
    fn soft(
        &mut self,
        soft: &mut Soft,
        exposed: Option<&mut Option<Canvas>>,
    ) -> Result<(), softbuffer::SoftBufferError> {
        let (ctx, frames, look) = (self.ctx, self.frames, self.look);
        soft.paint(ctx, frames, look, |raster, plan, pixels| {
            #[cfg(any(debug_assertions, feature = "debug-server"))]
            self.log(&plan.shifts, plan.damage.rects());
            #[cfg(any(debug_assertions, feature = "debug-server"))]
            if self.options.check {
                let frame = super::check::Frame {
                    gl: self.gl,
                    ctx,
                    look,
                    shifts: &plan.shifts,
                    areas: plan.damage.rects(),
                };
                let opengl = !self.options.scene;
                self.check
                    .soft(&frame, self.painter, raster, pixels, opengl);
            }
            #[cfg(not(any(debug_assertions, feature = "debug-server")))]
            let _ = (raster, plan);
            if let Some(slot) = exposed {
                // Painted without OpenGL, but read through it.
                if let Some(old) = slot.take() {
                    old.destroy(self.gl);
                }
                *slot = Canvas::new(self.gl, look.size);
                if let Some(canvas) = slot {
                    canvas.fill(self.gl, pixels);
                    canvas.bind(self.gl);
                }
            }
        })
    }

    /// Paints `areas` into the bound framebuffer.
    fn areas(&mut self, areas: &[PxRect]) {
        #[cfg(any(debug_assertions, feature = "debug-server"))]
        self.log(&[], areas);
        for area in areas {
            let items = self.frames.items();
            let base = items.iter().rposition(|i| i.hides(*area));
            if base.is_none() {
                clear(self.gl, self.look, *area);
            }
            let scale = self.look.pixels_per_point;
            let items = &items[base.unwrap_or(0)..];
            let primitives = tessellate(self.ctx, items, *area, scale);
            self.painter
                .paint_primitives(self.look.size, scale, &primitives);
        }
        #[cfg(any(debug_assertions, feature = "debug-server"))]
        if self.options.check {
            let frame = super::check::Frame {
                gl: self.gl,
                ctx: self.ctx,
                look: self.look,
                shifts: &[],
                areas,
            };
            self.check.gl(&frame, self.painter);
        }
    }

    #[cfg(any(debug_assertions, feature = "debug-server"))]
    fn log(&self, shifts: &[Shift], areas: &[PxRect]) {
        if self.options.log {
            tracing::info!(
                target: "claudette::repaint",
                items = self.frames.items().len(),
                ?shifts,
                ?areas,
                "frame"
            );
        }
    }
}

fn choose(options: Options, gl: &Arc<glow::Context>, target: GlowTarget<'_>) -> Way {
    #[cfg(target_os = "linux")]
    if !(options.gl || options.canvas)
        && (options.soft || runs_on_the_cpu(gl))
        && let Some(soft) = Soft::new(target.window)
    {
        tracing::info!(target: "claudette::repaint", "no GPU: painting on the CPU");
        return Way::Soft(Box::new(soft));
    }
    #[cfg(not(target_os = "linux"))]
    let _ = (gl, options.gl, target);
    // On Windows no driver says how old a back buffer is.
    if options.canvas || cfg!(windows) {
        Way::Canvas(None)
    } else {
        Way::Window
    }
}

/// Mesa's and Google's software renderers, by the name they give.
#[cfg(target_os = "linux")]
fn runs_on_the_cpu(gl: &glow::Context) -> bool {
    // SAFETY: a string query on the current context.
    let name = unsafe { gl.get_parameter_string(glow::RENDERER) }.to_ascii_lowercase();
    ["llvmpipe", "softpipe", "swiftshader", "software rasterizer"]
        .iter()
        .any(|known| name.contains(known))
}

/// Whether the window keeps its pixels and state without a new frame.
fn may_skip(GlowTarget { window, .. }: GlowTarget<'_>) -> bool {
    match window.window_handle().map(|h| h.as_raw()) {
        // A title bar drawn by winit appears with the next frame only.
        Ok(RawWindowHandle::Wayland(_)) => window.outer_size() == window.inner_size(),
        // Without a compositor an uncovered X11 window has lost its pixels,
        // and the request to draw them can merge with one of ours.
        Ok(RawWindowHandle::Xlib(_) | RawWindowHandle::Xcb(_)) | Err(_) => false,
        Ok(_) => true,
    }
}

/// What shows in `area`, clipped to it.
pub fn tessellate(
    ctx: &egui::Context,
    items: &[Item],
    area: PxRect,
    pixels_per_point: f32,
) -> Vec<ClippedPrimitive> {
    let points = |r: PxRect| {
        let pt = |v: i32| v as f32 / pixels_per_point;
        Rect::from_min_max(pos2(pt(r.x0), pt(r.y0)), pos2(pt(r.x1), pt(r.y1)))
    };
    // The tessellator leaves out rows of text that are not inside the clip
    // rectangle. It gets some room around `area`, for soft edges and what
    // rounding adds, and the cut comes afterwards.
    let room = PxRect::new(area.x0 - 3, area.y0 - 3, area.x1 + 3, area.y1 + 3);
    let (area_pt, room) = (points(area), points(room));
    let shapes = items
        .iter()
        .filter(|item| !item.bounds.intersect(item.clip.intersect(area)).is_empty())
        .map(|item| {
            let transform = item.shape.transform_after_tessellation;
            // A clip rectangle that cuts nothing off would only split the
            // frame into more draw calls.
            let mut clip_rect = if item.clip.contains(item.bounds) {
                room
            } else {
                item.shape.clip_rect.intersect(room)
            };
            // Only a soft edge, a long corner or the line under a text may
            // reach in here, and it would leave the shape or the row out.
            let underlined = matches!(&item.shape.shape, Shape::Text(t) if !t.underline.is_empty());
            if underlined || dropped(&item.shape.shape, local(transform, clip_rect)) {
                clip_rect = item.shape.clip_rect;
            }
            ClippedShape {
                clip_rect,
                shape: item.shape.shape.clone(),
                transform_after_tessellation: transform,
            }
        })
        .collect();
    let mut primitives = ctx.tessellate(shapes, pixels_per_point);
    for p in &mut primitives {
        p.clip_rect = p.clip_rect.intersect(area_pt);
    }
    primitives
}

pub fn clear(gl: &glow::Context, look: Look, area: PxRect) {
    let [r, g, b, a] = look.clear_color;
    // SAFETY: state changes on the current context; the painter sets its own.
    unsafe {
        gl.enable(glow::SCISSOR_TEST);
        gl.color_mask(true, true, true, true);
        gl.scissor(
            area.x0,
            look.size[1] as i32 - area.y1,
            area.width(),
            area.height(),
        );
        gl.clear_color(r, g, b, a);
        gl.clear(glow::COLOR_BUFFER_BIT);
        gl.disable(glow::SCISSOR_TEST);
    }
}
