//! Paints on the CPU and hands the window system plain pixels.
//!
//! Used when OpenGL would run on the CPU anyway (`raster` says why). The
//! OpenGL surface eframe made for the window is left alone: nothing is ever
//! drawn or shown through it.

use std::num::NonZeroU32;
use std::sync::Arc;

use egui::Color32;
use egui::epaint::{ClippedPrimitive, Primitive};
use raw_window_handle::{HasWindowHandle as _, RawWindowHandle};
use softbuffer::SoftBufferError;
use winit::window::Window;

use super::frames::{Frames, Look};
use super::item::Item;
use super::paint::tessellate;
use super::plan::Plan;
use super::raster::{Pixels, Rasterizer, scissor};
use super::rect::PxRect;

pub struct Soft {
    surface: softbuffer::Surface<Arc<Window>, Arc<Window>>,
    pub raster: Rasterizer,
    /// The window system may need any pixel again, and does not say so
    /// reliably: X11 without a compositor forgets what other windows cover.
    pub forgets: bool,
}

impl Soft {
    pub fn new(window: &Arc<Window>) -> Option<Self> {
        let forgets = !matches!(
            window.window_handle().ok()?.as_raw(),
            RawWindowHandle::Wayland(_)
        );
        let made = softbuffer::Context::new(Arc::clone(window))
            .and_then(|context| softbuffer::Surface::new(&context, Arc::clone(window)));
        match made {
            Ok(surface) => Some(Self {
                surface,
                raster: Rasterizer::default(),
                forgets,
            }),
            Err(e) => {
                tracing::warn!(target: "claudette::repaint", "no plain window surface: {e}");
                None
            }
        }
    }

    /// Brings the window's next buffer up to date with the newest frame. It
    /// holds an older one, so what it lacks is worked out against that.
    /// `then` sees the finished pixels.
    pub fn paint(
        &mut self,
        ctx: &egui::Context,
        frames: &Frames,
        look: Look,
        then: impl FnOnce(&Rasterizer, &Plan, &Pixels<'_>),
    ) -> Result<(), SoftBufferError> {
        let [width, height] = look.size;
        let (Some(w), Some(h)) = (NonZeroU32::new(width), NonZeroU32::new(height)) else {
            return Ok(());
        };
        self.surface.resize(w, h)?;
        let mut buffer = self.surface.buffer_mut()?;
        let plan = frames.since(usize::from(buffer.age()), true);
        let mut pixels = Pixels {
            width: width as i32,
            height: height as i32,
            data: &mut buffer,
        };
        for shift in &plan.shifts {
            pixels.shift(shift.area, shift.by);
        }
        for area in plan.damage.rects() {
            paint_area(ctx, &self.raster, &mut pixels, frames.items(), look, *area);
        }
        then(&self.raster, &plan, &pixels);
        Ok(())
    }

    /// Shows the buffer painted last. `changed` is what differs from the one
    /// on screen.
    pub fn show(&mut self, changed: &[PxRect]) -> Result<(), SoftBufferError> {
        // Still the same one: buffers only change places when shown.
        let buffer = self.surface.buffer_mut()?;
        if self.forgets {
            return buffer.present();
        }
        let damage: Vec<_> = changed
            .iter()
            .filter_map(|r| {
                Some(softbuffer::Rect {
                    x: r.x0 as u32,
                    y: r.y0 as u32,
                    width: NonZeroU32::new(r.width() as u32)?,
                    height: NonZeroU32::new(r.height() as u32)?,
                })
            })
            .collect();
        buffer.present_with_damage(&damage)
    }
}

pub fn paint_area(
    ctx: &egui::Context,
    raster: &Rasterizer,
    canvas: &mut Pixels<'_>,
    items: &[Item],
    look: Look,
    area: PxRect,
) {
    let base = items.iter().rposition(|i| i.hides(area));
    if base.is_none() {
        let [r, g, b, _] = look.clear_color.map(|c| (c * 255.0).round() as u8);
        canvas.fill(area, Color32::from_rgb(r, g, b));
    }
    let scale = look.pixels_per_point;
    let primitives = tessellate(ctx, &items[base.unwrap_or(0)..], area, scale);
    paint_primitives(raster, canvas, &primitives, scale);
}

pub fn paint_primitives(
    raster: &Rasterizer,
    canvas: &mut Pixels<'_>,
    primitives: &[ClippedPrimitive],
    pixels_per_point: f32,
) {
    for p in primitives {
        let clip = scissor(p.clip_rect, pixels_per_point);
        match &p.primitive {
            Primitive::Mesh(mesh) => raster.mesh(canvas, clip, pixels_per_point, mesh),
            Primitive::Clear(rect) => {
                let rect = scissor(*rect, pixels_per_point);
                canvas.fill(clip.intersect(rect), Color32::BLACK);
            }
            // The app has none.
            Primitive::Callback(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use egui::epaint::StrokeKind;
    use egui::{Rect, Shape, Stroke, pos2, vec2};

    use super::super::item::{Builder, Outline, Textures};
    use super::*;

    /// Soft edges and rounding reach past what a shape says of itself.
    #[test]
    fn a_shape_cut_by_two_areas_looks_like_one_painted_whole() {
        let ctx = egui::Context::default();
        let mut raster = Rasterizer::default();
        let mut output = ctx.run_ui(egui::RawInput::default(), |_| {});
        for (id, deltas) in output.textures_delta.set.drain() {
            for delta in deltas {
                raster.set_texture(id, delta);
            }
        }
        output.textures_delta.clear();
        let look = Look {
            size: [40, 40],
            pixels_per_point: 1.0,
            clear_color: [1.0; 4],
        };
        let screen = look.screen();
        let stroke = Stroke::new(1.3, Color32::BLACK);
        for step in 0..40 {
            let at = pos2(12.0, 12.0) + vec2(1.0, 1.0) * (step as f32 / 40.0);
            let rect = Rect::from_min_size(at, vec2(9.6, 9.6));
            let shapes = [
                Shape::rect_stroke(rect, 0.0, stroke, StrokeKind::Middle),
                Shape::closed_line(vec![at, at + vec2(9.0, 1.0), at + vec2(3.0, 9.0)], stroke),
                Shape::circle_filled(at, 4.3, Color32::RED),
                Shape::line_segment([at, at + vec2(9.0, 0.0)], stroke),
            ];
            let mut items = Vec::new();
            Builder {
                pixels_per_point: 1.0,
                screen,
                textures: &Textures::default(),
                outline: &mut Outline::new(2.0),
                unique: &mut 0,
            }
            .build(
                shapes
                    .map(|s| egui::epaint::ClippedShape::new(Rect::EVERYTHING, s))
                    .into(),
                &mut items,
            );
            for item in items.chunks(1) {
                let paint = |areas: &[PxRect]| {
                    let mut data = vec![0; 40 * 40];
                    let mut pixels = Pixels {
                        width: 40,
                        height: 40,
                        data: &mut data,
                    };
                    for area in areas {
                        paint_area(&ctx, &raster, &mut pixels, item, look, *area);
                    }
                    data
                };
                let whole = paint(&[screen]);
                assert!(whole.iter().any(|px| *px != whole[0]));
                for cut in 1..40 {
                    let across = [PxRect::new(0, 0, 40, cut), PxRect::new(0, cut, 40, 40)];
                    let down = [PxRect::new(0, 0, cut, 40), PxRect::new(cut, 0, 40, 40)];
                    assert!(paint(&across) == whole, "row {cut}, step {step}");
                    assert!(paint(&down) == whole, "column {cut}, step {step}");
                }
            }
        }
    }
}
