//! Random shapes of every kind that egui paints, for comparing pictures: what
//! the app happens to show does not cover them all.
//!
//! The tests paint them on the CPU. `CLAUDETTE_REPAINT=check,scene` lays them
//! over the running app, which covers OpenGL.

use std::sync::Arc;

use egui::emath::TSTransform;
use egui::epaint::{
    ClippedShape, CubicBezierShape, EllipseShape, Mesh, PathShape, QuadraticBezierShape, RectShape,
    Shape, TextShape,
};
use egui::{Color32, Galley, Pos2, Rect, Stroke, StrokeKind, TextureId, Vec2, pos2, vec2};

/// Always the same sequence for a seed (xorshift).
pub struct Random(u64);

impl Random {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1)
    }

    pub fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) % n
    }

    pub fn between(&mut self, from: f32, to: f32) -> f32 {
        from + (to - from) * self.below(1 << 20) as f32 / (1 << 20) as f32
    }

    fn one_in(&mut self, n: u64) -> bool {
        self.below(n) == 0
    }

    fn color(&mut self) -> Color32 {
        let [r, g, b] = [0; 3].map(|_| self.below(256) as u8);
        let alpha = if self.one_in(3) { 120 } else { 255 };
        Color32::from_rgba_unmultiplied(r, g, b, alpha)
    }

    fn stroke(&mut self) -> Stroke {
        let widths = [0.5, 1.0, 1.0, 1.3, 1.5, 2.0, 4.0, 8.0];
        let width = widths[self.below(widths.len() as u64) as usize];
        Stroke::new(width, self.color())
    }
}

/// What the shapes are made of.
#[derive(Clone, Copy)]
pub struct Stage<'a> {
    pub size: Vec2,
    pub pixels_per_point: f32,
    /// Size of the font atlas, which serves as a picture.
    pub atlas: [usize; 2],
    pub texts: &'a [Arc<Galley>],
}

pub struct Scene {
    random: Random,
    pane: Rect,
    fixed: Vec<ClippedShape>,
    /// Scrolls inside `pane`.
    content: Vec<Shape>,
    offset: f32,
    speed: f32,
    background: bool,
    list: bool,
}

impl Scene {
    /// `background`: the scene has one of its own. `list`: so has its pane, and
    /// rows of text, as most have.
    pub fn new(seed: u64, stage: Stage<'_>, background: bool, list: bool) -> Self {
        let mut random = Random::new(seed);
        let Vec2 { x: w, y: h } = stage.size;
        let pane = Rect::from_min_max(
            pos2(random.between(0.0, w * 0.2), random.between(0.0, h * 0.2)),
            pos2(random.between(w * 0.7, w), random.between(h * 0.7, h)),
        );
        let mut scene = Self {
            fixed: Vec::new(),
            content: Vec::new(),
            offset: 0.0,
            speed: 0.0,
            pane,
            background,
            list,
            random,
        };
        for _ in 0..if scene.list { 3 } else { 8 } {
            let shape = scene.layer(stage);
            scene.fixed.push(shape);
        }
        if scene.list {
            scene.speed = -(30.0 * stage.pixels_per_point).round() / stage.pixels_per_point;
            for i in 0..90 {
                let y = pane.top() + (i as f32 - 30.0) * 14.0;
                let row = scene.row(pos2(pane.left() + 4.0, y), stage);
                scene.content.push(row);
            }
        }
        for i in 0..if scene.list { 3 } else { 40 } {
            let mut shape = scene.shape(stage);
            shape.translate(vec2(0.0, (i % 5) as f32 * h * 0.6 - h));
            scene.content.push(shape);
        }
        scene
    }

    /// The next frame, back to front.
    pub fn next(&mut self, stage: Stage<'_>) -> Vec<ClippedShape> {
        let r = &mut self.random;
        match r.below(8) {
            0 => {
                let i = r.below(self.fixed.len() as u64) as usize;
                self.fixed[i] = self.layer(stage);
            }
            1 => {
                let i = r.below(self.fixed.len() as u64) as usize;
                self.fixed.swap(0, i);
            }
            2 => {
                let i = r.below(self.content.len() as u64) as usize;
                self.content[i] = self.shape(stage);
            }
            // The same frame again.
            3 => {}
            4 => {
                self.speed = r.between(-60.0, 60.0);
                if self.list || r.one_in(2) {
                    // By whole pixels, as scroll areas do.
                    let scale = stage.pixels_per_point;
                    self.speed = (self.speed * scale).round() / scale;
                }
            }
            _ => self.offset = (self.offset + self.speed).clamp(-500.0, 500.0),
        }
        // A galley dies with the font atlas it was made for.
        for shape in &mut self.content {
            renew(shape, stage.texts);
        }
        for shape in &mut self.fixed {
            renew(&mut shape.shape, stage.texts);
        }
        let whole = Rect::from_min_size(Pos2::ZERO, stage.size);
        let mut out = Vec::new();
        if self.background {
            let fill = Shape::rect_filled(whole, 0.0, Color32::from_gray(30));
            out.push(ClippedShape::new(whole, fill));
        }
        if self.list {
            let fill = Shape::rect_filled(self.pane.expand(8.0), 6.0, Color32::from_gray(45));
            out.push(ClippedShape::new(whole, fill));
        }
        out.extend(self.content.iter().map(|shape| {
            let mut shape = shape.clone();
            shape.translate(vec2(0.0, self.offset));
            ClippedShape::new(self.pane, shape)
        }));
        out.extend(self.fixed.iter().cloned());
        out
    }

    fn row(&mut self, at: Pos2, stage: Stage<'_>) -> Shape {
        let r = &mut self.random;
        if r.one_in(3) && !stage.texts.is_empty() {
            let galley = &stage.texts[r.below(stage.texts.len() as u64) as usize];
            TextShape::new(at, Arc::clone(galley), r.color()).into()
        } else {
            let size = vec2(r.between(5.0, 200.0).round(), 10.0);
            Shape::rect_filled(Rect::from_min_size(at, size), 2.0, r.color())
        }
    }

    /// Now and then on a layer of its own, moved and scaled.
    fn layer(&mut self, stage: Stage<'_>) -> ClippedShape {
        let whole = Rect::from_min_size(Pos2::ZERO, stage.size);
        let shape = self.shape(stage);
        let mut out = ClippedShape::new(whole, shape);
        if self.random.one_in(3) {
            let scales = [0.4, 1.0, 1.17, 3.0, 8.0];
            let scale = scales[self.random.below(5) as usize];
            let at = self.point(stage) - self.point(stage) * scale;
            out.transform_after_tessellation = TSTransform::new(at.to_pos2().to_vec2(), scale);
        }
        out
    }

    fn point(&mut self, stage: Stage<'_>) -> Vec2 {
        let r = &mut self.random;
        let p = vec2(
            r.between(-20.0, stage.size.x),
            r.between(-20.0, stage.size.y),
        );
        if r.one_in(2) { p.round() } else { p }
    }

    fn shape(&mut self, stage: Stage<'_>) -> Shape {
        let p = self.point(stage).to_pos2();
        let r = &mut self.random;
        let stroke = r.stroke();
        let size = vec2(r.between(0.2, 90.0), r.between(0.2, 90.0));
        let rect = Rect::from_min_size(p, size);
        let clear = Color32::TRANSPARENT;
        match r.below(15) {
            0..=2 => {
                let kinds = [StrokeKind::Inside, StrokeKind::Middle, StrokeKind::Outside];
                let kind = kinds[r.below(3) as usize];
                let fill = if r.one_in(4) { clear } else { r.color() };
                let stroke = if r.one_in(2) { Stroke::NONE } else { stroke };
                let mut shape = RectShape::new(rect, r.below(12) as u8, fill, stroke, kind);
                if r.one_in(4) {
                    shape.blur_width = r.between(1.0, 20.0);
                }
                if r.one_in(5) {
                    shape.angle = r.between(0.0, 3.0);
                }
                shape.into()
            }
            3 => Shape::circle_filled(p, r.between(0.2, 40.0), r.color()),
            4 => Shape::circle_stroke(p, r.between(0.2, 40.0), stroke),
            5 => EllipseShape {
                center: p,
                radius: size * 0.5,
                fill: if r.one_in(2) { clear } else { r.color() },
                stroke,
                angle: r.between(0.0, 3.0),
            }
            .into(),
            6 => {
                let end = if r.one_in(2) { vec2(0.0, size.y) } else { size };
                Shape::line_segment([p, p + end], stroke)
            }
            7 => {
                let points = vec![p, p + size, p + vec2(size.x, 0.0), p + vec2(0.0, size.y)];
                Shape::line(points, stroke)
            }
            8 => {
                // Corners as sharp as they come.
                let tip = vec2(size.x, r.between(0.5, 12.0));
                Shape::closed_line(vec![p, p + tip, p + vec2(0.0, 2.0 * tip.y)], stroke)
            }
            9 => {
                let points = vec![p, p + vec2(size.x, 0.0), p + size];
                PathShape::convex_polygon(points, r.color(), stroke).into()
            }
            10 => {
                let points = [p, p + vec2(size.x, 0.0), p + size];
                QuadraticBezierShape::from_points_stroke(points, r.one_in(2), clear, stroke).into()
            }
            11 => {
                let points = [p, p + vec2(size.x, 0.0), p + vec2(0.0, size.y), p + size];
                CubicBezierShape::from_points_stroke(points, r.one_in(2), clear, stroke).into()
            }
            12 => {
                let mut mesh = Mesh::default();
                mesh.add_colored_rect(rect, r.color());
                mesh.vertices[0].color = r.color();
                Shape::mesh(mesh)
            }
            13 => {
                // A picture, almost or exactly one texel to a pixel.
                let off = [0.0, 0.0, 1.0, -1.0, 0.4][r.below(5) as usize];
                let size = vec2(stage.atlas[0] as f32 + off, stage.atlas[1] as f32);
                let scale = stage.pixels_per_point;
                let at = (p.to_vec2() * scale).round() / scale - vec2(300.0, 0.0);
                let mut mesh = Mesh::with_texture(TextureId::default());
                let uv = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
                let rect = Rect::from_min_size(at.to_pos2(), size / scale);
                mesh.add_rect_with_uv(rect, uv, Color32::WHITE);
                Shape::mesh(mesh)
            }
            _ if stage.texts.is_empty() => Shape::rect_filled(rect, 3.0, r.color()),
            _ => {
                let galley = &stage.texts[r.below(stage.texts.len() as u64) as usize];
                let mut text = TextShape::new(p, Arc::clone(galley), r.color());
                if r.one_in(5) {
                    text.underline = stroke;
                }
                if r.one_in(9) {
                    text.angle = r.between(0.0, 3.0);
                }
                text.into()
            }
        }
    }
}

fn renew(shape: &mut Shape, texts: &[Arc<Galley>]) {
    if let Shape::Text(old) = shape
        && let Some(new) = texts.iter().find(|t| t.text() == old.galley.text())
    {
        old.galley = Arc::clone(new);
    }
}
