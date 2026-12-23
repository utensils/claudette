//! Right-to-left text. egui shapes each Arabic or Hebrew word correctly but
//! sets the words of a line out from left to right. This puts every painted
//! line in the order of the Unicode Bidirectional Algorithm, in a
//! left-to-right paragraph.
//!
//! egui keeps its own idea of where each character is, so what it paints there
//! (selection, underlines, the caret) moves with the text, and the pointer is
//! handed to it at the place it has for the character under it.

use std::sync::Arc;

use egui::epaint::text::{Galley, LayoutJob, PlacedRow, Row, TextFormat};
use egui::epaint::{ClippedShape, Mesh};
use egui::{Color32, CursorIcon, Event, Pos2, Rangef, Rect, Shape, pos2, vec2};
use unicode_bidi::{BidiClass, BidiInfo, Level, bidi_class};

/// Register with `ctx`, once at startup.
pub fn install(ctx: &egui::Context) {
    ctx.add_plugin(Bidi::default());
}

/// Where columns `from..to` of row `row` are painted, from the galley's left
/// edge. One span, unless the row has right-to-left text.
pub fn spans(g: &Galley, row: usize, from: usize, to: usize) -> Vec<Rangef> {
    let Some(r) = g.rows.get(row) else {
        return Vec::new();
    };
    let shift = |s: Rangef| Rangef::new(s.min + r.pos.x, s.max + r.pos.x);
    if let Some(Some(line)) = lines(g).get(row) {
        let picked = |c: usize| (from..to).contains(&c);
        return line.shown(picked).into_iter().map(shift).collect();
    }
    let x = |c: usize| r.x_offset(egui::text::CharIndex(c));
    vec![shift(Rangef::new(x(from), x(to)))]
}

fn right_to_left(text: &str) -> bool {
    !text.is_ascii()
        && text.chars().any(|c| {
            c >= '\u{590}' && matches!(bidi_class(c), BidiClass::R | BidiClass::AL | BidiClass::RLE)
        })
}

/// `vendor/epaint` shapes these apart from other text.
fn by_itself(c: char) -> bool {
    matches!(c,
        '\u{0590}'..='\u{08FF}'
        | '\u{FB1D}'..='\u{FDFF}'
        | '\u{FE70}'..='\u{FEFE}'
        | '\u{10800}'..='\u{10FFF}'
        | '\u{1E800}'..='\u{1EFFF}')
}

/// A character of a line.
struct Place {
    /// Where egui has it.
    at: Rangef,
    /// Where it is painted.
    shown: Rangef,
    rtl: bool,
    /// Index into `LayoutJob::sections`.
    section: usize,
}

struct Line {
    places: Vec<Place>,
    /// For each glyph, the character it draws.
    drawn: Vec<usize>,
}

struct Char {
    c: char,
    level: Level,
    section: usize,
}

/// The lines of `g` that have right-to-left text.
fn lines(g: &Galley) -> Vec<Option<Line>> {
    let text = g.text();
    if !right_to_left(text) {
        return Vec::new();
    }
    let info = BidiInfo::new(text, Some(Level::ltr()));
    let mut section = 0;
    let chars: Vec<Char> = text
        .char_indices()
        .map(|(at, c)| {
            while section + 1 < g.job.sections.len()
                && g.job.sections[section].byte_range.end.0 <= at
            {
                section += 1;
            }
            Char {
                c,
                level: info.levels[at],
                section,
            }
        })
        .collect();
    let mut start = 0;
    g.rows
        .iter()
        .map(|row| {
            let from = start.min(chars.len());
            start += row.char_count_including_newline().0;
            Line::of(row, &chars[from..])
        })
        .collect()
}

impl Line {
    fn of(row: &Row, rest: &[Char]) -> Option<Self> {
        let glyphs = &row.glyphs;
        let n = glyphs.len();
        // A cut line ends in an ellipsis that is not in the text.
        let cut = glyphs
            .last()
            .is_some_and(|g| g.chr == '…' && rest.get(n - 1).is_none_or(|c| c.c != '…'));
        let known = if cut { n - 1 } else { n };
        let chars = rest.get(..known)?;
        if !chars.iter().any(|c| c.level.is_rtl()) {
            return None;
        }
        let mut levels: Vec<Level> = chars.iter().map(|c| c.level).collect();
        for (level, _) in levels
            .iter_mut()
            .zip(chars)
            .rev()
            .take_while(|(_, c)| c.c.is_whitespace())
        {
            *level = Level::ltr();
        }
        if cut {
            levels.push(Level::ltr());
        }

        // A run in a right-to-left script comes out of the shaper back to front.
        let mut drawn: Vec<usize> = (0..n).collect();
        let mut a = 0;
        while a < known {
            let same = |k: usize| {
                chars[k].section == chars[a].section
                    && by_itself(chars[k].c) == by_itself(chars[a].c)
                    && glyphs[k].font_face_height == glyphs[a].font_face_height
                    && glyphs[k].font_face_ascent == glyphs[a].font_face_ascent
            };
            let b = (a + 1..known).find(|k| !same(*k)).unwrap_or(known);
            let forward = (a..b).filter(|k| glyphs[*k].chr == chars[*k].c).count();
            let back = (a..b)
                .filter(|k| glyphs[*k].chr == chars[a + b - 1 - k].c)
                .count();
            if back > forward || (back == forward && levels[a].is_rtl()) {
                drawn[a..b].reverse();
            }
            a = b;
        }
        let mut glyph_of = vec![0; n];
        for (glyph, c) in drawn.iter().enumerate() {
            glyph_of[*c] = glyph;
        }

        let at = |k: usize| {
            let left = glyphs[k].pos.x;
            let right = glyphs.get(k + 1).map_or(glyphs[k].max_x(), |g| g.pos.x);
            Rangef::new(left, right.max(left))
        };
        let last = chars.last().map_or(0, |c| c.section);
        let mut places: Vec<Place> = (0..n)
            .map(|k| Place {
                at: at(k),
                shown: Rangef::NOTHING,
                rtl: levels[k].is_rtl(),
                section: chars.get(k).map_or(last, |c| c.section),
            })
            .collect();
        let mut x = glyphs[0].pos.x;
        for c in BidiInfo::reorder_visual(&levels) {
            let w = at(glyph_of[c]).span();
            places[c].shown = Rangef::new(x, x + w);
            x += w;
        }
        Some(Self { places, drawn })
    }

    /// Where the characters that `picked` accepts are painted.
    fn shown(&self, picked: impl Fn(usize) -> bool) -> Vec<Rangef> {
        let chosen = self.places.iter().enumerate();
        let mut out: Vec<Rangef> = chosen
            .filter(|(c, p)| picked(*c) && p.shown.span() > 0.)
            .map(|(_, p)| p.shown)
            .collect();
        out.sort_by(|a, b| a.min.total_cmp(&b.min));
        out.dedup_by(|b, a| {
            let joined = b.min - a.max < 0.01;
            if joined {
                a.max = b.max;
            }
            joined
        });
        out
    }

    /// Where egui has the point painted at `x`.
    fn point(&self, x: f32) -> f32 {
        let hit = self
            .places
            .iter()
            .find(|p| p.shown.min <= x && x < p.shown.max);
        hit.map_or(x, |p| {
            let f = (x - p.shown.min) / p.shown.span();
            p.at.min + p.at.span() * if p.rtl { 1. - f } else { f }
        })
    }

    /// Where to paint a caret egui has at `x`: after the character before it.
    fn caret(&self, x: f32) -> Option<f32> {
        let near = |a: f32| (a - x).abs() < 0.75;
        let wide = || self.places.iter().filter(|p| p.at.span() > 0.);
        if let Some(p) = wide().find(|p| near(p.at.max)) {
            return Some(if p.rtl { p.shown.min } else { p.shown.max });
        }
        let p = wide().find(|p| near(p.at.min))?;
        Some(if p.rtl { p.shown.max } else { p.shown.min })
    }

    /// Move what `row` paints.
    fn paint(&self, row: &mut Row, job: &LayoutJob, ppp: f32, selected_text: Color32) {
        let glyphs = row.visuals.glyph_vertex_range.clone();
        let old = std::mem::take(&mut row.visuals.mesh);
        let first = row.visuals.glyph_index_start;
        let is_glyph = |i: &u32| glyphs.contains(&(*i as usize));
        // egui puts the selection just before the glyphs, its corners at the end.
        let selection = old
            .indices
            .get(first..first + 6)
            .filter(|i| i.iter().all(|i| *i as usize >= glyphs.end));
        let selection = selection.map(|i| {
            let corners = i.iter().map(|i| old.vertices[*i as usize]);
            let xs = corners.clone().map(|v| v.pos.x);
            let left = xs.clone().fold(f32::INFINITY, f32::min);
            let right = xs.fold(f32::NEG_INFINITY, f32::max);
            let color = old.vertices[i[0] as usize].color;
            (Rangef::new(left, right), color)
        });
        let selected = |c: usize| {
            selection.is_some_and(|(x, _)| {
                let at = self.places[c].at;
                x.min - 0.01 <= at.min && at.max <= x.max + 0.01 && at.min < x.max
            })
        };
        let format = |c: usize| job.sections.get(self.places[c].section).map(|s| &s.format);

        let mut mesh = Mesh {
            indices: Vec::new(),
            vertices: old.vertices,
            texture_id: old.texture_id,
        };
        let round = |x: f32| (x * ppp).round() / ppp;
        for (k, c) in self.drawn.iter().enumerate() {
            let from = row.glyphs[k].first_vertex as usize;
            let to = row.glyphs.get(k + 1);
            let to = to.map_or(glyphs.end, |g| g.first_vertex as usize);
            if from >= to {
                continue;
            }
            let (place, quad) = (&self.places[*c], &mut mesh.vertices[from..to]);
            let left = row.glyphs[k].pos.x;
            let dx = round(place.shown.min - left);
            let flip = place.rtl && mirrored(row.glyphs[k].chr);
            for v in quad {
                v.pos.x += dx;
                if flip {
                    // Around the middle of the glyph's own space.
                    v.pos.x = round(place.shown.min + place.shown.max) - v.pos.x;
                }
                if selection.is_some() && !row.glyphs[k].is_color {
                    let own = format(*c).map(|f| f.color);
                    v.color = if selected(*c) {
                        selected_text
                    } else {
                        own.unwrap_or(v.color)
                    };
                }
            }
        }

        for (span, f) in self.styled(&format, |f| f.background != Color32::TRANSPARENT) {
            let m = f.background_margin;
            let r = Rect::from_x_y_ranges(span, 0.0..=row.size.y);
            let r = Rect::from_min_max(
                r.min - vec2(f32::from(m.left), f32::from(m.top)),
                r.max + vec2(f32::from(m.right), f32::from(m.bottom)),
            );
            let r = r.expand(f.expand_bg);
            let r = Rect::from_min_max(r.min.round_to(ppp), r.max.round_to(ppp));
            mesh.add_colored_rect(r, f.background);
        }
        let start = mesh.indices.len();
        if let Some((x, color)) = selection {
            let mut spans = self.shown(selected);
            if x.max > row.size.x + 0.01 {
                spans.push(Rangef::new(row.size.x, x.max));
            }
            for s in spans {
                mesh.add_colored_rect(Rect::from_x_y_ranges(s, 0.0..=row.size.y), color);
            }
        }
        mesh.indices
            .extend(old.indices.iter().filter(|i| is_glyph(i)));
        let base = row.glyphs[0].logical_rect();
        for (span, f) in self.styled(&format, |f| !f.underline.is_empty()) {
            rule(&mut mesh, span, base.bottom(), f.underline, ppp);
        }
        for (span, f) in self.styled(&format, |f| !f.strikethrough.is_empty()) {
            rule(&mut mesh, span, base.center().y, f.strikethrough, ppp);
        }
        row.visuals.glyph_index_start = start;
        row.visuals.mesh_bounds = mesh.calc_bounds();
        row.visuals.mesh = mesh;
    }

    /// Each stretch in a format that `wanted` accepts.
    fn styled<'a>(
        &self,
        format: &impl Fn(usize) -> Option<&'a TextFormat>,
        wanted: impl Fn(&TextFormat) -> bool,
    ) -> Vec<(Rangef, &'a TextFormat)> {
        let mut out = Vec::new();
        let mut c = 0;
        while c < self.places.len() {
            let section = self.places[c].section;
            let end = (c..self.places.len())
                .find(|k| self.places[*k].section != section)
                .unwrap_or(self.places.len());
            if let Some(f) = format(c).filter(|f| wanted(f)) {
                let spans = self.shown(|k| (c..end).contains(&k));
                out.extend(spans.into_iter().map(|s| (s, f)));
            }
            c = end;
        }
        out
    }
}

/// A line under or through text.
fn rule(mesh: &mut Mesh, x: Rangef, y: f32, stroke: egui::Stroke, ppp: f32) {
    let h = stroke.width.max(1. / ppp);
    let top = ((y - h / 2.) * ppp).round() / ppp;
    mesh.add_colored_rect(Rect::from_x_y_ranges(x, top..=top + h), stroke.color);
}

trait RoundTo {
    fn round_to(self, ppp: f32) -> Self;
}

impl RoundTo for Pos2 {
    fn round_to(self, ppp: f32) -> Self {
        pos2((self.x * ppp).round() / ppp, (self.y * ppp).round() / ppp)
    }
}

/// Drawn the other way round in right-to-left text.
fn mirrored(c: char) -> bool {
    matches!(
        c,
        '(' | ')' | '[' | ']' | '{' | '}' | '<' | '>' | '«' | '»' | '‹' | '›' | '≤' | '≥'
    )
}

/// What was painted, in order.
enum Painted {
    Line {
        rect: Rect,
        clip: Rect,
        line: Line,
    },
    /// Hides the lines before it.
    Cover(Rect),
}

#[derive(Default)]
struct Bidi {
    /// The last frame, while the pointer was over text.
    painted: Vec<Painted>,
    over_text: bool,
}

impl egui::Plugin for Bidi {
    fn debug_name(&self) -> &'static str {
        "right-to-left text"
    }

    fn input_hook(&mut self, _: &egui::Context, input: &mut egui::RawInput) {
        if !self.over_text || self.painted.is_empty() {
            return;
        }
        for event in &mut input.events {
            if let Event::PointerMoved(pos) | Event::PointerButton { pos, .. } = event {
                *pos = self.point(*pos);
            }
        }
    }

    fn output_hook(&mut self, ctx: &egui::Context, output: &mut egui::FullOutput) {
        self.painted.clear();
        let selected = ctx.global_style().visuals.selection.stroke.color;
        for ClippedShape {
            clip_rect, shape, ..
        } in &mut output.shapes
        {
            self.shape(shape, *clip_rect, selected);
        }
        let out = &mut output.platform_output;
        self.over_text = matches!(out.cursor_icon, CursorIcon::Text | CursorIcon::PointingHand);
        if let Some(ime) = &mut out.ime
            && let Some(x) = self.caret(ime.cursor_rect.center_top(), ime.cursor_rect.height())
        {
            let dx = x - ime.cursor_rect.center().x;
            ime.cursor_rect = ime.cursor_rect.translate(vec2(dx, 0.));
        }
    }
}

impl Bidi {
    fn shape(&mut self, shape: &mut Shape, clip: Rect, selected: Color32) {
        match shape {
            Shape::Vec(shapes) => {
                for s in shapes {
                    self.shape(s, clip, selected);
                }
            }
            Shape::Text(text) if text.angle == 0. => {
                let found = lines(&text.galley);
                if found.iter().all(Option::is_none) {
                    return;
                }
                let galley = Arc::make_mut(&mut text.galley);
                let (job, ppp) = (galley.job.clone(), galley.pixels_per_point);
                for (row, line) in galley.rows.iter_mut().zip(found) {
                    let Some(line) = line else { continue };
                    let PlacedRow { pos, row, .. } = row;
                    line.paint(Arc::make_mut(row), &job, ppp, selected);
                    let rect = Rect::from_min_size(text.pos + pos.to_vec2(), row.size);
                    self.painted.push(Painted::Line { rect, clip, line });
                }
            }
            Shape::LineSegment { points, .. } if points[0].x == points[1].x => {
                let top = pos2(points[0].x, points[0].y.min(points[1].y));
                if let Some(x) = self.caret(top, (points[0].y - points[1].y).abs()) {
                    points[0].x = x;
                    points[1].x = x;
                }
            }
            Shape::Rect(r) if !self.painted.is_empty() => {
                if r.rect.width() <= 2.5 {
                    if let Some(x) = self.caret(r.rect.center_top(), r.rect.height()) {
                        r.rect = r.rect.translate(vec2(x - r.rect.center().x, 0.));
                    }
                } else if r.fill.is_opaque() {
                    self.painted.push(Painted::Cover(r.rect.intersect(clip)));
                }
            }
            _ => {}
        }
    }

    /// The x to paint a caret at, when egui has it in a line that moved.
    fn caret(&self, top: Pos2, height: f32) -> Option<f32> {
        let middle = pos2(top.x, top.y + height / 2.);
        self.painted.iter().rev().find_map(|p| match p {
            Painted::Line { rect, line, .. }
                if rect.expand(1.).contains(middle)
                    && (0.6..1.5).contains(&(height / rect.height())) =>
            {
                Some(rect.left() + line.caret(top.x - rect.left())?)
            }
            _ => None,
        })
    }

    fn point(&self, pos: Pos2) -> Pos2 {
        for p in self.painted.iter().rev() {
            match p {
                Painted::Cover(r) if r.contains(pos) => return pos,
                Painted::Line { rect, clip, line } if rect.intersect(*clip).contains(pos) => {
                    return pos2(rect.left() + line.point(pos.x - rect.left()), pos.y);
                }
                _ => {}
            }
        }
        pos
    }
}

#[cfg(test)]
#[path = "bidi_tests.rs"]
mod tests;
