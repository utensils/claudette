//! Paints egui's triangles on the CPU, for machines without a GPU.
//!
//! OpenGL without a GPU (Mesa's llvmpipe) spreads every triangle over a pool of
//! threads and copies whole windows around; nearly everything in this app is a
//! flat rectangle or a glyph that sits on the pixel grid, which plain loops
//! paint for a fraction of that. The result follows OpenGL's rules: pixel
//! centers, shared edges painted once, bilinear texture sampling, colours
//! blended as premultiplied bytes, and the same dithering for gradients.

use std::collections::HashMap;
use std::sync::Arc;

use egui::epaint::{ImageData, ImageDelta, Mesh, Vertex};
use egui::{Color32, ColorImage, Rect, TextureFilter, TextureId, TextureOptions, TextureWrapMode};

use super::rect::PxRect;

/// Pixels as window systems take them: `0xffRRGGBB`, top row first.
pub struct Pixels<'a> {
    pub width: i32,
    pub height: i32,
    pub data: &'a mut [u32],
}

impl Pixels<'_> {
    pub fn bounds(&self) -> PxRect {
        PxRect::new(0, 0, self.width, self.height)
    }

    fn row(&mut self, y: i32, x0: i32, x1: i32) -> &mut [u32] {
        let start = (y * self.width) as usize;
        &mut self.data[start + x0 as usize..start + x1 as usize]
    }

    pub fn fill(&mut self, area: PxRect, color: Color32) {
        let area = area.intersect(self.bounds());
        for y in area.y0..area.y1 {
            self.row(y, area.x0, area.x1).fill(pack(color));
        }
    }

    /// Moves the pixels that end up in `area` there, from `by` away.
    pub fn shift(&mut self, area: PxRect, by: [i32; 2]) {
        let w = self.width as usize;
        let len = area.width() as usize;
        let from = area.translate([-by[0], -by[1]]);
        let mut row = |i: i32| {
            let src = (from.y0 + i) as usize * w + from.x0 as usize;
            let dst = (area.y0 + i) as usize * w + area.x0 as usize;
            self.data.copy_within(src..src + len, dst);
        };
        // Rows not yet moved must not be written over.
        if by[1] > 0 {
            (0..area.height()).rev().for_each(&mut row);
        } else {
            (0..area.height()).for_each(&mut row);
        }
    }
}

struct Texture {
    image: Arc<ColorImage>,
    options: TextureOptions,
}

#[derive(Default)]
pub struct Rasterizer {
    textures: HashMap<TextureId, Texture>,
}

impl Rasterizer {
    pub fn set_texture(&mut self, id: TextureId, delta: ImageDelta) {
        let ImageData::Color(image) = delta.image;
        let Some([x, y]) = delta.pos else {
            let options = delta.options;
            self.textures.insert(id, Texture { image, options });
            return;
        };
        let Some(whole) = self.textures.get_mut(&id) else {
            return;
        };
        whole.options = delta.options;
        let ([w, h], [stride, rows]) = (image.resolution(), whole.image.resolution());
        if w == 0 || x + w > stride || y + h > rows {
            return;
        }
        let pixels = Arc::make_mut(&mut whole.image).pixels_mut();
        for (i, row) in image.pixels().chunks_exact(w).enumerate() {
            let at = (y + i) * stride + x;
            pixels[at..at + w].copy_from_slice(row);
        }
    }

    /// Everything it holds, as new textures for another painter.
    pub fn into_textures(self) -> impl Iterator<Item = (TextureId, ImageDelta)> {
        self.textures
            .into_iter()
            .map(|(id, t)| (id, ImageDelta::full(t.image, t.options)))
    }

    pub fn free_texture(&mut self, id: TextureId) {
        self.textures.remove(&id);
    }

    pub fn mesh(&self, out: &mut Pixels<'_>, clip: PxRect, pixels_per_point: f32, mesh: &Mesh) {
        let clip = clip.intersect(out.bounds());
        let Some(texture) = self.textures.get(&mesh.texture_id) else {
            return;
        };
        if clip.is_empty() {
            return;
        }
        let mut paint = Paint {
            out,
            clip,
            texture: Sampler::new(texture),
        };
        let mut rest = &mesh.indices[..];
        while let [a, b, c, tail @ ..] = rest {
            let corner = |i: u32| Corner::new(&mesh.vertices[i as usize], pixels_per_point);
            // Glyphs, pictures and plain rectangles come as two triangles.
            if let [d, e, f, after @ ..] = tail
                && d == c
                && e == b
                && paint.quad([corner(*a), corner(*b), corner(*c), corner(*f)])
            {
                rest = after;
                continue;
            }
            paint.triangle([corner(*a), corner(*b), corner(*c)]);
            rest = tail;
        }
    }
}

/// The scissor rectangle for a clip rectangle, as the GPU renderers round it.
pub fn scissor(r: Rect, pixels_per_point: f32) -> PxRect {
    let px = |v: f32| (v * pixels_per_point).round() as i32;
    PxRect::new(px(r.min.x), px(r.min.y), px(r.max.x), px(r.max.y))
}

/// Positions within a pixel, as GPUs snap them.
const SUB: i64 = 256;

#[derive(Clone, Copy)]
struct Corner {
    /// In 1/256 of a pixel.
    x: i64,
    y: i64,
    uv: [f32; 2],
    color: Color32,
}

impl Corner {
    fn new(v: &Vertex, pixels_per_point: f32) -> Self {
        // Far outside is as good as infinitely far, and cannot overflow.
        let snap = |v: f32| (v.clamp(-1e6, 1e6) * SUB as f32).round() as i64;
        Self {
            x: snap(v.pos.x * pixels_per_point),
            y: snap(v.pos.y * pixels_per_point),
            uv: [v.uv.x, v.uv.y],
            color: v.color,
        }
    }
}

/// The first pixel whose center is not before `v`.
fn first(v: i64) -> i32 {
    (v - SUB / 2).div_euclid(SUB) as i32 + i32::from((v - SUB / 2).rem_euclid(SUB) != 0)
}

fn center(px: i32) -> f32 {
    px as f32 + 0.5
}

struct Paint<'a, 'b> {
    out: &'a mut Pixels<'b>,
    clip: PxRect,
    texture: Sampler<'a>,
}

impl Paint<'_, '_> {
    /// An upright rectangle in one colour. `false` if this is not one.
    fn quad(&mut self, [a, b, c, d]: [Corner; 4]) -> bool {
        let upright =
            a.y == b.y && c.y == d.y && a.x == c.x && b.x == d.x && a.x <= b.x && a.y <= c.y;
        let straight =
            a.uv[1] == b.uv[1] && c.uv[1] == d.uv[1] && a.uv[0] == c.uv[0] && b.uv[0] == d.uv[0];
        if !upright || !straight || [b, c, d].iter().any(|v| v.color != a.color) {
            return false;
        }
        let area = PxRect::new(first(a.x), first(a.y), first(b.x), first(c.y)).intersect(self.clip);
        if area.is_empty() {
            return true;
        }
        if a.uv == d.uv {
            let color = modulate(a.color, self.texture.at(a.uv));
            for y in area.y0..area.y1 {
                blend_flat(self.out.row(y, area.x0, area.x1), color);
            }
            return true;
        }
        let [w, h] = self.texture.size;
        let along = |from: i64, to: i64, uv0: f32, uv1: f32, texels: f32| {
            let step = (uv1 - uv0) * texels / ((to - from) as f32 / SUB as f32);
            (uv0 * texels - from as f32 / SUB as f32 * step, step)
        };
        let (u0, du) = along(a.x, b.x, a.uv[0], b.uv[0], w as f32);
        let (v0, dv) = along(a.y, c.y, a.uv[1], c.uv[1], h as f32);
        // One texel per pixel, right on it from one end to the other: what
        // bilinear sampling returns is that texel. Decided for all of the
        // quad, or parts painted apart would not fit together.
        let whole = |v: f32| (v - v.round()).abs() < 1.0 / 64.0;
        let same = |step: f32, from: i64, to: i64| {
            ((step - 1.0) * (to - from) as f32 / SUB as f32).abs() < 1.0 / 64.0
        };
        let (x, y) = (a.x as f32 / SUB as f32, a.y as f32 / SUB as f32);
        let left = (u0 + x * (du - 1.0)).round() as i32;
        let top = (v0 + y * (dv - 1.0)).round() as i32;
        let texels = area.translate([left, top]);
        if same(du, a.x, b.x)
            && same(dv, a.y, c.y)
            && whole(u0 + x * (du - 1.0))
            && whole(v0 + y * (dv - 1.0))
            && PxRect::new(0, 0, w, h).contains(texels)
        {
            for y in area.y0..area.y1 {
                let start = ((y + top) * w + texels.x0) as usize;
                let row = &self.texture.pixels[start..start + area.width() as usize];
                blend_glyphs(self.out.row(y, area.x0, area.x1), row, a.color);
            }
            return true;
        }
        for y in area.y0..area.y1 {
            let v = (v0 + center(y) * dv) / h as f32;
            let row = self.out.row(y, area.x0, area.x1);
            for (x, px) in (area.x0..).zip(row) {
                let u = (u0 + center(x) * du) / w as f32;
                *px = over(modulate(a.color, self.texture.at([u, v])), *px);
            }
        }
        true
    }

    fn triangle(&mut self, [a, mut b, mut c]: [Corner; 3]) {
        let mut double = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
        if double == 0 {
            return;
        }
        if double < 0 {
            std::mem::swap(&mut b, &mut c);
            double = -double;
        }
        let (y0, y1) = (a.y.min(b.y).min(c.y), a.y.max(b.y).max(c.y));
        let rows = first(y0).max(self.clip.y0)..first(y1 + 1).min(self.clip.y1);
        let edges = [Edge::new(a, b), Edge::new(b, c), Edge::new(c, a)];
        let flat = a.color == b.color && a.color == c.color && a.uv == b.uv && a.uv == c.uv;
        if flat {
            let color = modulate(a.color, self.texture.at(a.uv));
            if color == Color32::TRANSPARENT {
                return;
            }
            for y in rows {
                let (x0, x1) = span(&edges, y, self.clip);
                if x0 < x1 {
                    blend_flat(self.out.row(y, x0, x1), color);
                }
            }
            return;
        }
        // Each attribute is a plane over the triangle: its value at the middle
        // of the window's first pixel, and its slopes.
        let unit = SUB as f32;
        let (ax, ay) = (a.x as f32 / unit, a.y as f32 / unit);
        let (bx, by) = ((b.x - a.x) as f32 / unit, (b.y - a.y) as f32 / unit);
        let (cx, cy) = ((c.x - a.x) as f32 / unit, (c.y - a.y) as f32 / unit);
        let scale = unit * unit / double as f32;
        let plane = |va: f32, vb: f32, vc: f32| {
            let (p, q) = (vb - va, vc - va);
            let dx = (p * cy - q * by) * scale;
            let dy = (q * bx - p * cx) * scale;
            [va - ax * dx - ay * dy, dx, dy]
        };
        let channel = |i: usize| {
            plane(
                f32::from(a.color[i]),
                f32::from(b.color[i]),
                f32::from(c.color[i]),
            )
        };
        let color = [channel(0), channel(1), channel(2), channel(3)];
        let textured = a.uv != b.uv || a.uv != c.uv;
        let u = plane(a.uv[0], b.uv[0], c.uv[0]);
        let v = plane(a.uv[1], b.uv[1], c.uv[1]);
        let at = |p: &[f32; 3], x: i32, y: i32| p[0] + p[1] * center(x) + p[2] * center(y);
        let plain = self.texture.at(a.uv);
        for y in rows {
            let (x0, x1) = span(&edges, y, self.clip);
            if x0 >= x1 {
                continue;
            }
            // Dithering uses rows from the bottom, like OpenGL's coordinates.
            let line = self.out.height - 1 - y;
            for (x, px) in (x0..).zip(self.out.row(y, x0, x1)) {
                let texel = if textured {
                    self.texture.at([at(&u, x, y), at(&v, x, y)])
                } else {
                    plain
                };
                let noise = noise(x, line);
                let mut out = [0u8; 4];
                for (i, out) in out.iter_mut().enumerate() {
                    let value = at(&color[i], x, y) * f32::from(texel[i]) / 255.0;
                    let value = if i < 3 { value + noise } else { value };
                    *out = (value + 0.5) as u8;
                }
                let [r, g, b, a] = out;
                *px = over(Color32::from_rgba_premultiplied(r, g, b, a), *px);
            }
        }
    }
}

/// egui's dithering: between -0.475 and 0.475 of a step.
fn noise(x: i32, y: i32) -> f32 {
    let f = (0.067_110_56 * center(x) + 0.005_837_15 * center(y)).fract();
    ((52.982_918 * f).fract() - 0.5) * 0.95
}

/// The side of a line that a triangle is on.
struct Edge {
    dx: i64,
    dy: i64,
    /// Value at the middle of the window's first pixel.
    start: i64,
}

impl Edge {
    fn new(a: Corner, b: Corner) -> Self {
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        // A pixel right on an edge belongs to the triangle below or right of it.
        let owns = dy < 0 || (dy == 0 && dx > 0);
        let half = SUB / 2;
        Self {
            dx,
            dy,
            start: dx * (half - a.y) - dy * (half - a.x) - i64::from(!owns),
        }
    }
}

/// The pixels of row `y` inside all three edges.
fn span(edges: &[Edge; 3], y: i32, clip: PxRect) -> (i32, i32) {
    let (mut x0, mut x1) = (i64::from(clip.x0), i64::from(clip.x1));
    for e in edges {
        // Inside while `value - dy * SUB * x` is at least zero.
        let value = e.start + e.dx * SUB * i64::from(y);
        let slope = e.dy * SUB;
        if slope == 0 {
            if value < 0 {
                return (0, 0);
            }
        } else if slope > 0 {
            x1 = x1.min(value.div_euclid(slope) + 1);
        } else {
            // Rounded up.
            x0 = x0.max(-(value.div_euclid(-slope)));
        }
    }
    (x0 as i32, x1.max(x0) as i32)
}

struct Sampler<'a> {
    pixels: &'a [Color32],
    size: [i32; 2],
    options: TextureOptions,
}

impl<'a> Sampler<'a> {
    fn new(t: &'a Texture) -> Self {
        Self {
            pixels: t.image.pixels(),
            size: t.image.resolution().map(|v| v as i32),
            options: t.options,
        }
    }

    fn texel(&self, x: i32, y: i32) -> Color32 {
        let wrap = |v: i32, n: i32| match self.options.wrap_mode {
            TextureWrapMode::ClampToEdge => v.clamp(0, n - 1),
            TextureWrapMode::Repeat => v.rem_euclid(n),
            TextureWrapMode::MirroredRepeat => {
                let m = v.rem_euclid(2 * n);
                if m < n { m } else { 2 * n - 1 - m }
            }
        };
        let [w, h] = self.size;
        if w == 0 || h == 0 {
            return Color32::TRANSPARENT;
        }
        self.pixels[(wrap(y, h) * w + wrap(x, w)) as usize]
    }

    fn at(&self, [u, v]: [f32; 2]) -> Color32 {
        let (x, y) = (u * self.size[0] as f32, v * self.size[1] as f32);
        if self.options.magnification == TextureFilter::Nearest {
            return self.texel(x.floor() as i32, y.floor() as i32);
        }
        let (x, y) = (x - 0.5, y - 0.5);
        let (left, top) = (x.floor(), y.floor());
        let (fx, fy) = (x - left, y - top);
        let (left, top) = (left as i32, top as i32);
        let corners = [(0, 0), (1, 0), (0, 1), (1, 1)].map(|(i, j)| self.texel(left + i, top + j));
        if corners.iter().all(|c| *c == corners[0]) {
            return corners[0];
        }
        let mix = |i: usize| {
            let [a, b, c, d] = corners.map(|c| f32::from(c[i]));
            let (top, bottom) = (a + (b - a) * fx, c + (d - c) * fx);
            (top + (bottom - top) * fy + 0.5) as u8
        };
        Color32::from_rgba_premultiplied(mix(0), mix(1), mix(2), mix(3))
    }
}

fn pack(c: Color32) -> u32 {
    let [r, g, b, a] = c.to_array();
    u32::from_be_bytes([a, r, g, b])
}

/// Two bytes at once, each times `by` / 255, rounded.
#[inline(always)]
fn scale(pair: u32, by: u32) -> u32 {
    let t = pair * by + 0x0080_0080;
    ((t + ((t >> 8) & 0x00ff_00ff)) >> 8) & 0x00ff_00ff
}

#[inline(always)]
fn scale4(c: u32, by: u32) -> u32 {
    scale(c & 0x00ff_00ff, by) | scale((c >> 8) & 0x00ff_00ff, by) << 8
}

/// `c`, seen through the window's own alpha, which stays opaque.
#[inline(always)]
fn over_packed(c: u32, under: u32) -> u32 {
    // Premultiplied colours can exceed their alpha (additive); do not wrap.
    let rest = scale4(under, 255 - (c >> 24));
    let low = (c & 0x00ff_00ff) + (rest & 0x00ff_00ff);
    let high = ((c >> 8) & 0x00ff_00ff) + ((rest >> 8) & 0x00ff_00ff);
    let cap = |v: u32| {
        let over = (v >> 8) & 0x0001_0001;
        (v | (over * 0xff)) & 0x00ff_00ff
    };
    cap(low) | cap(high) << 8 | 0xff00_0000
}

fn over(c: Color32, under: u32) -> u32 {
    over_packed(pack(c), under)
}

fn modulate(a: Color32, b: Color32) -> Color32 {
    if b == Color32::WHITE {
        return a;
    }
    let m = |i: usize| {
        let t = u32::from(a[i]) * u32::from(b[i]) + 128;
        ((t + (t >> 8)) >> 8) as u8
    };
    Color32::from_rgba_premultiplied(m(0), m(1), m(2), m(3))
}

fn blend_flat(row: &mut [u32], color: Color32) {
    let c = pack(color);
    if color.is_opaque() {
        row.fill(c);
    } else if c != 0 {
        for px in row {
            *px = over_packed(c, *px);
        }
    }
}

/// Texels times one colour. Most are empty, and glyphs are white.
fn blend_glyphs(row: &mut [u32], texels: &[Color32], color: Color32) {
    let c = pack(color);
    for (px, texel) in row.iter_mut().zip(texels) {
        let t = u32::from_le_bytes(texel.to_array());
        if t == 0 {
            continue;
        }
        let gray = t & 0xff;
        let src = if t == gray * 0x0101_0101 {
            if gray == 255 { c } else { scale4(c, gray) }
        } else {
            pack(modulate(color, *texel))
        };
        *px = over_packed(src, *px);
    }
}

#[cfg(test)]
#[path = "raster_tests.rs"]
mod tests;
