//! Random scenes, painted bit by bit and compared with all of them painted by
//! egui's own tessellator.

use std::sync::Arc;

use egui::epaint::ClippedShape;
use egui::text::{CCursor, CCursorRange, CharIndex};
use egui::{Color32, Context, FontId, Galley, vec2};

use super::frames::{Frames, Look};
use super::raster::{Pixels, Rasterizer};
use super::rect::{Damage, PxRect};
use super::scene::{Scene, Stage};
use super::soft::{paint_area, paint_primitives};

/// What dithering and rounding explain, per channel.
const TOLERANCE: u8 = 4;

/// The same for pixels that were moved. A gradient then keeps the dithering of
/// the place it came from, one step per layer.
const TOLERANCE_MOVED: u8 = 8;

struct Studio {
    ctx: Context,
    raster: Rasterizer,
    texts: Vec<Arc<Galley>>,
    look: Look,
}

impl Studio {
    fn new(scale: f32) -> Self {
        let ctx = Context::default();
        ctx.set_pixels_per_point(scale);
        let mut raster = Rasterizer::default();
        let mut texts = Vec::new();
        // The scale takes effect in the second pass.
        for _ in 0..3 {
            texts.clear();
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                for i in 0..12 {
                    let font = FontId::proportional(9.0 + i as f32);
                    let text = format!("line {i} fi AV office\nsecond {i}");
                    let mut text = ui.painter().layout(text, font, Color32::GRAY, 90.0);
                    if i % 3 == 0 {
                        let at = |i| CCursor::new(CharIndex(i));
                        let range = CCursorRange::two(at(2), at(12));
                        let visuals = egui::Visuals::dark();
                        egui::text_selection::visuals::paint_text_selection(
                            &mut text, &visuals, &range, None,
                        );
                    }
                    texts.push(text);
                }
            });
            for (id, deltas) in output.textures_delta.set.drain() {
                for delta in deltas {
                    raster.set_texture(id, delta);
                }
            }
            output.textures_delta.clear();
        }
        assert_eq!(ctx.pixels_per_point(), scale);
        Self {
            ctx,
            raster,
            texts,
            look: Look {
                size: [(260.0 * scale) as u32, (190.0 * scale) as u32],
                pixels_per_point: scale,
                clear_color: [0.1, 0.2, 0.3, 1.0],
            },
        }
    }

    fn stage(&self) -> Stage<'_> {
        Stage {
            size: vec2(260.0, 190.0),
            pixels_per_point: self.look.pixels_per_point,
            atlas: self.ctx.fonts(|f| f.font_image_resolution()),
            texts: &self.texts,
        }
    }

    fn blank(&self) -> Vec<u32> {
        vec![0; (self.look.size[0] * self.look.size[1]) as usize]
    }

    fn pixels<'a>(&self, data: &'a mut [u32]) -> Pixels<'a> {
        let [width, height] = self.look.size.map(|v| v as i32);
        Pixels {
            width,
            height,
            data,
        }
    }

    /// Nothing of this module but the rasterizer has a part in it.
    fn whole(&self, shapes: Vec<ClippedShape>) -> Vec<u32> {
        let mut data = self.blank();
        let mut pixels = self.pixels(&mut data);
        let [r, g, b, _] = self.look.clear_color.map(|c| (c * 255.0).round() as u8);
        pixels.fill(self.look.screen(), Color32::from_rgb(r, g, b));
        let scale = self.look.pixels_per_point;
        let primitives = self.ctx.tessellate(shapes, scale);
        paint_primitives(&self.raster, &mut pixels, &primitives, scale);
        data
    }

    fn paint(&self, data: &mut [u32], frames: &Frames, areas: &[PxRect]) {
        let mut pixels = self.pixels(data);
        for area in areas {
            let items = frames.items();
            paint_area(
                &self.ctx,
                &self.raster,
                &mut pixels,
                items,
                self.look,
                *area,
            );
        }
    }

    /// The pixels that differ too much, and the worst of them.
    fn compare(&self, a: &[u32], b: &[u32], tolerance: u8) -> Option<String> {
        let off = |a: &u32, b: &u32| {
            let pairs = a.to_be_bytes().into_iter().zip(b.to_be_bytes());
            pairs.map(|(a, b)| a.abs_diff(b)).max().unwrap_or(0)
        };
        let bad: Vec<(usize, u8)> = a
            .iter()
            .zip(b)
            .map(|(a, b)| off(a, b))
            .enumerate()
            .filter(|(_, off)| *off > tolerance)
            .collect();
        let worst = bad.iter().map(|(_, off)| *off).max()?;
        let at = |i: usize| (i as u32 % self.look.size[0], i as u32 / self.look.size[0]);
        Some(format!(
            "{} pixels, up to {worst}, from {:?} to {:?}",
            bad.len(),
            at(bad[0].0),
            at(bad[bad.len() - 1].0)
        ))
    }
}

const SCALES: [f32; 6] = [0.9, 1.0, 1.25, 1.5, 1.75, 2.0];

/// How many scenes per scale. `CLAUDETTE_SCENES` for more.
fn scenes() -> u64 {
    let set = std::env::var("CLAUDETTE_SCENES").ok();
    set.and_then(|n| n.parse().ok()).unwrap_or(2)
}

/// Shows `frames` frames of each scene in turn in one of `buffers` buffers.
fn play(moves: bool) {
    let tolerance = if moves { TOLERANCE_MOVED } else { TOLERANCE };
    let mut bad = Vec::new();
    let mut shifts = 0;
    for scale in SCALES {
        let studio = Studio::new(scale);
        for seed in 0..scenes() {
            let mut scene = Scene::new(
                seed ^ u64::from(scale.to_bits()),
                studio.stage(),
                seed % 3 != 0,
                seed % 2 == 0,
            );
            let buffers = 1 + seed as usize % 3;
            let mut shown: Vec<(Vec<u32>, Option<usize>)> = vec![(studio.blank(), None); buffers];
            let mut frames = Frames::default();
            for n in 0..12 {
                let shapes = scene.next(studio.stage());
                frames.push(studio.look, shapes.clone());
                let (data, last) = &mut shown[n % buffers];
                let plan = frames.since(last.map_or(0, |last| n - last), moves);
                for shift in &plan.shifts {
                    studio.pixels(data).shift(shift.area, shift.by);
                }
                shifts += plan.shifts.len();
                studio.paint(data, &frames, plan.damage.rects());
                *last = Some(n);
                let whole = studio.whole(shapes);
                if let Some(what) = studio.compare(data, &whole, tolerance) {
                    bad.push(format!("scale {scale} seed {seed} frame {n}: {what}"));
                    // One mistake counts once.
                    *data = whole;
                }
                frames.show(3);
            }
        }
    }
    assert!(
        bad.is_empty(),
        "{} frames differ:\n{}",
        bad.len(),
        bad.join("\n")
    );
    assert_eq!(moves, shifts > 0, "{shifts}");
    if moves {
        println!("{shifts} moves");
    }
}

#[test]
fn random_scenes_look_alike_painted_in_part_and_whole() {
    play(false);
}

#[test]
fn random_scenes_look_alike_when_scrolled_pixels_are_moved() {
    play(true);
}

/// Every shape alone: whether it stays inside its bounds, and looks alike when
/// cut anywhere.
#[test]
fn a_shape_paints_inside_its_bounds_and_can_be_cut() {
    let mut bad = Vec::new();
    for scale in SCALES {
        let studio = Studio::new(scale);
        let screen = studio.look.screen();
        let clear = studio.whole(Vec::new());
        for n in 0..scenes().div_ceil(2) {
            let mut scene = Scene::new(n + 100, studio.stage(), false, false);
            for shape in scene.next(studio.stage()) {
                let mut frames = Frames::default();
                frames.push(studio.look, vec![shape.clone()]);
                let whole = studio.whole(vec![shape.clone()]);
                let bounds = frames
                    .items()
                    .first()
                    .map_or(PxRect::default(), |i| i.bounds);
                let clear = &clear;
                for (i, (a, b)) in whole.iter().zip(clear).enumerate() {
                    let (x, y) = (i as i32 % screen.x1, i as i32 / screen.x1);
                    if a != b && !bounds.contains(PxRect::new(x, y, x + 1, y + 1)) {
                        let shape = format!("{:?}", shape);
                        let short: String = shape.chars().take(600).collect();
                        bad.push(format!("scale {scale} frame {n}: paints {a:x} at {x} {y} outside {bounds:?}: {short}"));
                        break;
                    }
                }
                let mut damage = Damage::default();
                let bounds = frames.items().first().map_or(screen, |i| i.bounds);
                let cut = bounds.intersect(screen);
                let (x, y) = ((cut.x0 + cut.x1) / 2, cut.y0 + cut.height() / 3);
                damage.add(screen);
                let mut data = studio.blank();
                let strips = [
                    PxRect::new(0, 0, x, y),
                    PxRect::new(x, 0, screen.x1, y),
                    PxRect::new(0, y, x, screen.y1),
                    PxRect::new(x, y, screen.x1, screen.y1),
                ];
                let strips: Vec<_> = strips.into_iter().filter(|s| !s.is_empty()).collect();
                studio.paint(&mut data, &frames, &strips);
                if let Some(what) = studio.compare(&data, &whole, TOLERANCE) {
                    let shape = format!("{:?}", shape.shape);
                    let short: String = shape.chars().take(200).collect();
                    bad.push(format!("scale {scale} frame {n}: {what}: {short}"));
                }
            }
        }
    }
    assert!(
        bad.is_empty(),
        "{} shapes differ:\n{}",
        bad.len(),
        bad.join("\n")
    );
}
