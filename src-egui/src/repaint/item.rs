//! One painted shape, reduced to what decides its pixels.
//!
//! An [`Item`] keeps the shape, where it can reach on the pixel grid, and a
//! `key` over everything else that shows: two items with the same key at the
//! same `anchor` paint the same pixels. Text and most rectangles land on the
//! pixel grid: their key leaves out the place, so it stays when they move. The
//! rounding here is the tessellator's own. Other shapes are only like
//! themselves in the very same place.

use std::collections::HashMap;
use std::sync::Arc;

use egui::emath::{Rot2, TSTransform};
use egui::epaint::{
    ClippedShape, ColorMode, Mesh, PathStroke, RectShape, Shape, Stroke, StrokeKind,
    TessellationOptions, Tessellator, TextShape,
};
use egui::{Color32, Pos2, Rect, TextureId};

use super::rect::PxRect;

pub struct Item {
    /// What it looks like, position aside.
    pub key: u64,
    /// Where it is, in whole pixels.
    pub anchor: [i32; 2],
    /// Every pixel it can touch, before clipping.
    pub bounds: PxRect,
    pub clip: PxRect,
    /// Inside this it is one flat colour (`fill`) and nothing else.
    pub flat: PxRect,
    pub fill: Color32,
    pub shape: ClippedShape,
}

impl Item {
    /// Hides whatever was painted there before.
    pub fn hides(&self, r: PxRect) -> bool {
        self.fill.is_opaque() && self.flat.intersect(self.clip).contains(r)
    }
}

/// How often each texture was replaced, so that an image that changed in place
/// counts as a change.
#[derive(Default)]
pub struct Textures(HashMap<TextureId, u32>);

impl Textures {
    /// `whole`: all of it, not a part.
    pub fn changed(&mut self, id: TextureId, whole: bool) {
        // New glyphs only ever go to free space in the atlas, and a rebuilt
        // atlas comes with new galleys. But it may draw its discs differently.
        if whole || id != TextureId::default() {
            *self.0.entry(id).or_default() += 1;
        }
    }

    pub fn freed(&mut self, id: TextureId) {
        self.0.remove(&id);
    }
}

/// Finds out where a shape paints from the tessellator itself. For those whose
/// corners reach out: how far depends on every angle and on rounding.
pub struct Outline {
    tessellator: Tessellator,
    mesh: Mesh,
}

impl Outline {
    pub fn new(pixels_per_point: f32) -> Self {
        let options = TessellationOptions {
            coarse_tessellation_culling: false,
            ..TessellationOptions::default()
        };
        Self {
            tessellator: Tessellator::new(pixels_per_point, options, [1, 1], Vec::new()),
            mesh: Mesh::default(),
        }
    }

    fn of(&mut self, shape: &Shape) -> Rect {
        self.mesh.clear();
        let (from, out) = (&mut self.tessellator, &mut self.mesh);
        match shape {
            Shape::Path(p) => from.tessellate_path(p, out),
            Shape::QuadraticBezier(p) => from.tessellate_quadratic_bezier(p, out),
            Shape::CubicBezier(p) => from.tessellate_cubic_bezier(p, out),
            Shape::Rect(r) => from.tessellate_rect(r, out),
            Shape::Ellipse(e) => from.tessellate_ellipse(*e, out),
            _ => return shape.visual_bounding_rect(),
        }
        if self.mesh.vertices.iter().all(|v| v.pos.is_finite()) {
            self.mesh.calc_bounds()
        } else {
            Rect::EVERYTHING
        }
    }
}

/// Whether egui's tessellator drops this shape for a clip rectangle (in the
/// shape's own coordinates). It counts neither soft edges nor long corners.
pub fn dropped(shape: &Shape, clip: Rect) -> bool {
    match shape {
        Shape::Circle(c) => !clip.expand(c.radius + c.stroke.width).contains(c.center),
        Shape::Ellipse(e) => !clip
            .expand2(e.radius + egui::Vec2::splat(e.stroke.width))
            .contains(e.center),
        Shape::Rect(_) | Shape::Path(_) | Shape::QuadraticBezier(_) | Shape::CubicBezier(_) => {
            !shape.visual_bounding_rect().intersects(clip)
        }
        _ => false,
    }
}

/// Turns a frame's shapes into items, dropping those that cannot show.
pub struct Builder<'a> {
    pub pixels_per_point: f32,
    pub screen: PxRect,
    pub textures: &'a Textures,
    pub outline: &'a mut Outline,
    /// Makes shapes that cannot be compared differ from everything.
    pub unique: &'a mut u64,
}

impl Builder<'_> {
    pub fn build(&mut self, shapes: Vec<ClippedShape>, out: &mut Vec<Item>) {
        for clipped in shapes {
            self.push(clipped, out);
        }
    }

    fn push(&mut self, clipped: ClippedShape, out: &mut Vec<Item>) {
        let ClippedShape {
            clip_rect,
            shape,
            transform_after_tessellation: transform,
        } = clipped;
        if !clip_rect.is_positive() {
            return;
        }
        if let Shape::Vec(shapes) = shape {
            for shape in shapes {
                let mut one = ClippedShape::new(clip_rect, shape);
                one.transform_after_tessellation = transform;
                self.push(one, out);
            }
            return;
        }
        if let Shape::Rect(r) = &shape
            && r.fill == Color32::TRANSPARENT
            && r.stroke.is_empty()
            && r.brush.is_none()
        {
            return;
        }
        let clip = self.clip(clip_rect);
        if clip.is_empty() {
            return;
        }
        if dropped(&shape, local(transform, clip_rect)) {
            return;
        }
        let bounds = self.bounds(&shape, transform);
        if bounds.intersect(clip).is_empty() {
            return;
        }
        let mut h = Hash::default();
        let mut flat = PxRect::default();
        let mut fill = Color32::TRANSPARENT;
        let anchor = if transform == TSTransform::IDENTITY {
            if let Shape::Rect(r) = &shape {
                (flat, fill) = self.flat(r);
            }
            self.describe(&shape, &mut h)
        } else {
            // Not on the pixel grid: only the very same transform matches.
            h.word(9);
            for v in [
                transform.scaling,
                transform.translation.x,
                transform.translation.y,
            ] {
                h.float(v);
            }
            let anchor = self.describe(&shape, &mut h);
            h.point(anchor);
            [0, 0]
        };
        out.push(Item {
            key: h.finish(),
            anchor,
            bounds,
            clip,
            flat,
            fill,
            shape: ClippedShape {
                clip_rect,
                shape,
                transform_after_tessellation: transform,
            },
        });
    }

    /// The scissor rectangle the renderers set for this clip rectangle.
    fn clip(&self, r: Rect) -> PxRect {
        let px = |v: f32| (v * self.pixels_per_point).round() as i32;
        PxRect::new(px(r.min.x), px(r.min.y), px(r.max.x), px(r.max.y)).intersect(self.screen)
    }

    fn bounds(&mut self, shape: &Shape, transform: TSTransform) -> PxRect {
        let mut r = match shape {
            Shape::Path(_)
            | Shape::QuadraticBezier(_)
            | Shape::CubicBezier(_)
            | Shape::Ellipse(_) => self.outline.of(shape),
            // A blurred stroke turns its corners wide.
            Shape::Rect(r) if r.angle != 0.0 || r.blur_width > 0.0 && !r.stroke.is_empty() => {
                self.outline.of(shape)
            }
            // It gets its stroke around it, not on the rim.
            Shape::Circle(c) => shape.visual_bounding_rect().expand(c.stroke.width * 0.5),
            Shape::Text(t) => text_bounds(t).expand(t.underline.width),
            _ => shape.visual_bounding_rect(),
        };
        if transform != TSTransform::IDENTITY {
            // Rounding and soft edges are made before, and grow with it.
            r = transform * r.expand(1.5 / self.pixels_per_point);
        }
        if r.min.x > r.max.x || r.min.y > r.max.y || r.any_nan() {
            return PxRect::default();
        }
        // Half a pixel of feathering, and up to one from rounding.
        let (lo, hi) = (r.min * self.pixels_per_point, r.max * self.pixels_per_point);
        PxRect::new(
            (lo.x - 1.5).floor() as i32,
            (lo.y - 1.5).floor() as i32,
            (hi.x + 1.5).ceil() as i32,
            (hi.y + 1.5).ceil() as i32,
        )
    }

    /// Whether epaint rounds this rectangle's edges to the pixel grid, and to
    /// nothing finer. Thin ones become lines, with their own rounding.
    fn snapped(&self, r: &RectShape) -> bool {
        let least = r.rect.size().min_elem() * self.pixels_per_point;
        let stroke = r.stroke.width * self.pixels_per_point;
        r.round_to_pixels.unwrap_or(true)
            && r.angle == 0.0
            // The soft side of its stroke does not follow the grid.
            && (r.blur_width == 0.0 || r.stroke.is_empty())
            && least > 2.0 * stroke + 3.0
            && r.rect.is_finite()
            && (r.stroke.is_empty() || r.stroke_kind != StrokeKind::Middle)
    }

    fn rounded(&self, r: Rect) -> PxRect {
        let px = |v: f32| (v * self.pixels_per_point).round() as i32;
        PxRect::new(px(r.min.x), px(r.min.y), px(r.max.x), px(r.max.y))
    }

    fn flat(&self, r: &RectShape) -> (PxRect, Color32) {
        if r.blur_width != 0.0 || r.brush.is_some() || !self.snapped(r) {
            return (PxRect::default(), Color32::TRANSPARENT);
        }
        let c = r.corner_radius;
        let radius = c.nw.max(c.ne).max(c.sw).max(c.se);
        let stroke = if r.stroke.is_empty() {
            0.0
        } else {
            r.stroke.width
        };
        let inset = ((f32::from(radius) + stroke) * self.pixels_per_point).ceil() as i32 + 1;
        let o = self.rounded(r.rect);
        let flat = PxRect::new(o.x0 + inset, o.y0 + inset, o.x1 - inset, o.y1 - inset);
        (flat, r.fill)
    }

    /// Feeds everything but the position to `h`, and returns the position.
    fn describe(&mut self, shape: &Shape, h: &mut Hash) -> [i32; 2] {
        match shape {
            Shape::Noop | Shape::Vec(_) => [0, 0],
            Shape::Rect(r) => self.rect(r, h),
            Shape::Text(t) => self.text(t, h),
            Shape::Circle(c) => {
                h.word(3);
                let anchor = self.floor(c.center);
                h.position(c.center);
                h.float(c.radius);
                h.color(c.fill);
                if c.fill != Color32::TRANSPARENT {
                    // Small ones are pictures in the font atlas.
                    self.texture(TextureId::default(), h);
                }
                h.stroke(c.stroke);
                anchor
            }
            Shape::Ellipse(e) => {
                h.word(4);
                let anchor = self.floor(e.center);
                h.position(e.center);
                for v in [e.radius.x, e.radius.y, e.angle] {
                    h.float(v);
                }
                h.color(e.fill);
                h.stroke(e.stroke);
                anchor
            }
            Shape::LineSegment { points, stroke } => {
                h.word(5);
                let anchor = self.floor(points[0]);
                h.position(points[0]);
                h.position(points[1]);
                h.stroke(*stroke);
                anchor
            }
            Shape::Path(p) => self.path(&p.points, p.closed, p.fill, &p.stroke, h),
            Shape::QuadraticBezier(p) => {
                h.word(6);
                self.path(&p.points, p.closed, p.fill, &p.stroke, h)
            }
            Shape::CubicBezier(p) => {
                h.word(7);
                self.path(&p.points, p.closed, p.fill, &p.stroke, h)
            }
            Shape::Mesh(m) => {
                h.word(8);
                self.texture(m.texture_id, h);
                let first = m.vertices.first().map_or(Pos2::ZERO, |v| v.pos);
                let anchor = self.floor(first);
                for v in &m.vertices {
                    h.position(v.pos);
                    h.float2(v.uv.x, v.uv.y);
                    h.color(v.color);
                }
                for pair in m.indices.chunks(2) {
                    let hi = pair.get(1).copied().unwrap_or(u32::MAX);
                    h.word(u64::from(pair[0]) | u64::from(hi) << 32);
                }
                anchor
            }
            // Rotates around the window's corner, or paints who knows what.
            Shape::Band(_) | Shape::Callback(_) => self.never(h),
            Shape::Clear(r) => {
                h.word(10);
                for v in [r.min.x, r.min.y, r.max.x, r.max.y] {
                    h.float(v);
                }
                [0, 0]
            }
        }
    }

    fn never(&mut self, h: &mut Hash) -> [i32; 2] {
        *self.unique += 1;
        h.word(11);
        h.word(*self.unique);
        [0, 0]
    }

    fn rect(&mut self, r: &RectShape, h: &mut Hash) -> [i32; 2] {
        h.word(1);
        h.color(r.fill);
        h.stroke(r.stroke);
        let c = r.corner_radius;
        h.word(
            u64::from(u32::from_le_bytes([c.nw, c.ne, c.sw, c.se])) | (r.stroke_kind as u64) << 32,
        );
        h.float2(r.blur_width, r.angle);
        if let Some(b) = &r.brush {
            self.texture(b.fill_texture_id, h);
            h.float2(b.uv.min.x, b.uv.min.y);
            h.float2(b.uv.max.x, b.uv.max.y);
        }
        if self.snapped(r) {
            let o = self.rounded(r.rect);
            h.point([o.width(), o.height()]);
            [o.x0, o.y0]
        } else {
            let anchor = self.floor(r.rect.min);
            h.position(r.rect.min);
            h.position(r.rect.max);
            h.word(match r.round_to_pixels {
                None => 0,
                Some(false) => 1,
                Some(true) => 2,
            });
            anchor
        }
    }

    fn text(&self, t: &TextShape, h: &mut Hash) -> [i32; 2] {
        h.word(2);
        // The frame before is kept, so an address stands for one galley.
        // Also fold in the font-atlas generation so a cached galley across an
        // atlas rebuild never hashes as unchanged.
        h.word(Arc::as_ptr(&t.galley) as usize as u64);
        self.texture(TextureId::default(), h);
        h.color(t.fallback_color);
        h.word(
            t.override_text_color
                .map_or(1 << 40, |c| u64::from(u32::from_le_bytes(c.to_array()))),
        );
        h.float2(t.opacity_factor, t.angle);
        h.stroke(t.underline);
        let px = |v: f32| (v * self.pixels_per_point).round() as i32;
        let anchor = [px(t.pos.x), px(t.pos.y)];
        if !t.underline.is_empty() {
            // Rounded once more, together with its row.
            h.point(anchor);
        }
        anchor
    }

    fn path(
        &mut self,
        points: &[Pos2],
        closed: bool,
        fill: Color32,
        stroke: &PathStroke,
        h: &mut Hash,
    ) -> [i32; 2] {
        let ColorMode::Solid(color) = stroke.color else {
            return self.never(h);
        };
        h.word(12 + u64::from(closed) + ((stroke.kind as u64) << 8));
        h.color(fill);
        h.stroke(Stroke::new(stroke.width, color));
        let anchor = self.floor(points.first().copied().unwrap_or(Pos2::ZERO));
        for p in points {
            h.position(*p);
        }
        anchor
    }

    fn texture(&self, id: TextureId, h: &mut Hash) {
        let (kind, n) = match id {
            TextureId::Managed(n) => (0, n),
            TextureId::User(n) => (1, n),
        };
        let version = self.textures.0.get(&id).copied().unwrap_or(0);
        h.word(kind | u64::from(version) << 1);
        h.word(n);
    }

    /// The pixel a point is in.
    fn floor(&self, p: Pos2) -> [i32; 2] {
        let px = p * self.pixels_per_point;
        [px.x.floor() as i32, px.y.floor() as i32]
    }
}

/// A clip rectangle in the coordinates of a shape that is transformed.
pub fn local(transform: TSTransform, clip: Rect) -> Rect {
    if transform == TSTransform::IDENTITY {
        clip
    } else {
        transform.inverse() * clip
    }
}

/// Where a text paints. Its galley's own bounds leave out a selection, which
/// egui adds to the rows afterwards.
fn text_bounds(t: &TextShape) -> Rect {
    let mut r = Rect::NOTHING;
    for row in &t.galley.rows {
        r |= row.visuals.mesh_bounds.translate(row.pos.to_vec2());
    }
    if t.angle != 0.0 && r.is_positive() {
        r = r.rotate_bb(Rot2::from_angle(t.angle));
    }
    r.translate(t.pos.to_vec2())
}

/// A folded-multiply hash (as in wyhash): one multiplication per word.
pub struct Hash(u64);

impl Default for Hash {
    fn default() -> Self {
        Self(0x9e37_79b9_7f4a_7c15)
    }
}

impl Hash {
    #[inline]
    pub fn word(&mut self, w: u64) {
        let m = u128::from(self.0 ^ w) * 0xa076_1d64_78bd_642f_u128;
        self.0 = (m as u64) ^ ((m >> 64) as u64) ^ w.rotate_left(29);
    }

    pub fn finish(mut self) -> u64 {
        self.word(0x8ebc_6af0_9c88_c6e3);
        self.0
    }

    pub fn point(&mut self, [x, y]: [i32; 2]) {
        self.word(u64::from(x as u32) << 32 | u64::from(y as u32));
    }

    /// Of a shape that epaint does not simply round to the pixel grid. Only the
    /// very same place will do: where edges and their soft borders fall between
    /// pixels can tip over with the last bit, also after a move by whole pixels.
    fn position(&mut self, p: Pos2) {
        self.float2(p.x, p.y);
    }

    fn float(&mut self, v: f32) {
        self.word(u64::from(v.to_bits()));
    }

    fn float2(&mut self, a: f32, b: f32) {
        self.word(u64::from(a.to_bits()) << 32 | u64::from(b.to_bits()));
    }

    fn color(&mut self, c: Color32) {
        self.word(u64::from(u32::from_le_bytes(c.to_array())));
    }

    fn stroke(&mut self, s: Stroke) {
        // However it is written, no stroke is no stroke.
        let s = if s.is_empty() { Stroke::NONE } else { s };
        self.float(s.width);
        self.color(s.color);
    }
}
