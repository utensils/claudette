//! Draws a [`Doc`] as a code editor and routes keyboard/mouse input into it.
//!
//! Per-line galleys are cached in [`LayoutCache`] and invalidated only for
//! lines an edit touched (via the doc's composed [`Splice`]), so scrolling
//! a large file only paints: no re-tokenizing and no re-layout per frame.
//! Without word wrap every line is one row tall, so only visible lines are
//! laid out at all.

pub(crate) mod paged;

use std::ops::Range;
use std::sync::Arc;

use egui::text::{CCursor, LayoutJob, TextFormat};
use egui::{
    Color32, Event, EventFilter, FontId, Galley, Id, Key, Modifiers, Pos2, Rect, ScrollArea, Sense,
    Stroke, Ui, Vec2, pos2, vec2,
};

use super::buffer::{Pos, Selection, Splice};
use super::gutter::MarkKind;
use super::highlight::Highlight;
use super::problems::tint;
use super::{Doc, EditorPrefs, Reveal};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, mono};
use crate::ui::scroll_now;
use crate::ui::syntax::{Flavor, Lang, Span, style};
use claudette::lsp::Severity;

/// What the view asks its host to do (things that need `AppState`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Request {
    Save,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    Palette,
    Format,
    Symbols,
    Code(super::intel::Do),
}

/// Invalidates cached `Arc<Galley>` lines whenever wrap width, font size,
/// theme, DPI (`pixels_per_point`), or epaint's font atlas changes.
type LayoutKey = (Option<u32>, u32, String, u32, u64);

pub struct LayoutCache {
    key: LayoutKey,
    galleys: Vec<Option<Arc<Galley>>>,
    /// `tops[i]`: y of line `i`; `tops[n]`: content height. Valid when
    /// `tops_valid` (wrap mode) or derived from the line height (no wrap).
    tops: Vec<f32>,
    tops_valid: bool,
    /// `Folds::stamp` the tops were made for.
    folds: u64,
    /// Wrap mode: every top comes from a real layout (none estimated).
    exact: bool,
    /// After a re-wrap (width or zoom change): keep this line, and this
    /// far into it, at the top of the viewport.
    anchor: Option<(usize, f32)>,
    /// No-wrap content width in points.
    max_w: f32,
    pub viewport_h: f32,
    pub scroll_y: f32,
}

impl LayoutCache {
    fn new(key: LayoutKey, lines: usize) -> Self {
        Self {
            key,
            galleys: vec![None; lines],
            tops: Vec::new(),
            tops_valid: false,
            folds: 0,
            exact: false,
            anchor: None,
            max_w: 0.0,
            viewport_h: 0.0,
            scroll_y: 0.0,
        }
    }

    fn splice(&mut self, sp: Splice, changed: Range<usize>) {
        let start = sp.start.min(self.galleys.len());
        let end = (sp.start + sp.old_len).min(self.galleys.len());
        self.galleys
            .splice(start..end, std::iter::repeat_n(None, sp.new_len));
        for i in changed {
            if let Some(g) = self.galleys.get_mut(i) {
                *g = None;
            }
        }
        self.tops_valid = false;
    }
}

/// The gutter: line numbers right-aligned at `num_right`, the git
/// decoration lane after them, code from `code_x`.
#[derive(Debug, Clone, Copy)]
pub struct Gutter {
    pub num_right: f32,
    pub code_x: f32,
}

pub fn gutter_geometry(prefs: &EditorPrefs, lines: usize) -> Gutter {
    let z = prefs.font_zoom;
    if !prefs.line_numbers {
        return Gutter {
            num_right: 0.0,
            code_x: 27.0 * z,
        };
    }
    // `lineNumbersMinChars: 5` keeps the gutter fixed until 6-digit files.
    let digits = lines.to_string().len().max(5) as f32;
    let num_right = (39.0 * z).max((digits - 5.0) * 7.8 * z + 39.0 * z);
    Gutter {
        num_right,
        code_x: num_right + 27.0 * z,
    }
}

fn line_job(
    t: &ThemeTokens,
    lang: Lang,
    text: &str,
    spans: &[Span],
    font: &FontId,
    lh: f32,
    wrap: Option<f32>,
) -> LayoutJob {
    let mut job = LayoutJob::default();
    let fmt = |color: Color32, italics: bool| TextFormat {
        font_id: font.clone(),
        color,
        italics,
        line_height: Some(lh),
        ..Default::default()
    };
    let covers = spans.first().is_some_and(|s| s.start == 0)
        && spans.last().is_some_and(|s| s.end == text.len())
        && spans.windows(2).all(|w| w[0].end == w[1].start)
        && spans
            .iter()
            .all(|s| text.is_char_boundary(s.start) && text.is_char_boundary(s.end));
    let mut flip = false;
    if covers {
        for s in spans {
            let st = style(s.kind, lang, Flavor::Editor, t);
            append_unligated(
                &mut job,
                &text[s.start..s.end],
                fmt(st.color, st.italic),
                &mut flip,
            );
        }
    } else {
        append_unligated(&mut job, text, fmt(t.c.text_primary, false), &mut flip);
    }
    if let Some(w) = wrap {
        job.wrap.max_width = w;
    }
    job
}

/// Characters that JetBrains Mono joins into ligatures (`->`, `=>`, `!=`,
/// `::`, `//`, `<=`, `&&`, `|>`, …).
fn ligates(c: char) -> bool {
    matches!(
        c,
        '-' | '='
            | '<'
            | '>'
            | '!'
            | ':'
            | '|'
            | '&'
            | '.'
            | '+'
            | '*'
            | '/'
            | '~'
            | '#'
            | '?'
            | '%'
            | '^'
            | '_'
            | '$'
            | '@'
            | ';'
            | '\\'
            | '['
            | ']'
    )
}

/// Append `text`, splitting it between adjacent ligature-forming
/// characters. egui shapes each section separately, so a section break
/// keeps `->` as two glyphs (no ligatures).
/// Alternate sections differ by a negligible letter spacing so `append`
/// doesn't merge them back.
fn append_unligated(job: &mut LayoutJob, text: &str, fmt: TextFormat, flip: &mut bool) {
    let mut start = 0;
    let mut prev: Option<char> = None;
    for (i, c) in text.char_indices() {
        if let Some(p) = prev
            && ligates(p)
            && ligates(c)
        {
            let mut f = fmt.clone();
            f.extra_letter_spacing = if *flip { f32::MIN_POSITIVE } else { 0.0 };
            job.append(&text[start..i], 0.0, f);
            *flip = !*flip;
            start = i;
        }
        prev = Some(c);
    }
    let mut f = fmt;
    f.extra_letter_spacing = if *flip { f32::MIN_POSITIVE } else { 0.0 };
    job.append(&text[start..], 0.0, f);
    *flip = !*flip;
}

/// Bring the doc's token and layout caches in line with its buffer.
fn sync_caches(doc: &mut Doc, key: LayoutKey) {
    let lines = doc.buf.line_count();
    if doc.reset || doc.hl.as_ref().is_none_or(|h| h.lang != doc.lang) {
        doc.hl = Some(Highlight::new(doc.lang));
        doc.layout = None;
        doc.reset = false;
        doc.pending = None;
    } else if let Some(sp) = doc.pending.take() {
        let changed = doc
            .hl
            .as_mut()
            .map(|h| h.apply(doc.buf.lines(), sp))
            .unwrap_or(0..0);
        if let Some(l) = doc.layout.as_mut() {
            l.splice(sp, changed);
        }
    }
    if doc.layout.as_ref().is_none_or(|l| l.key != key) {
        let keep = doc.layout.as_ref().map(|l| {
            let anchor = (l.tops_valid && l.tops.len() == lines + 1).then(|| {
                let i = l
                    .tops
                    .partition_point(|&t| t <= l.scroll_y)
                    .saturating_sub(1);
                (i, l.scroll_y - l.tops[i])
            });
            (l.viewport_h, l.scroll_y, anchor)
        });
        let mut l = LayoutCache::new(key, lines);
        if let Some((h, y, anchor)) = keep {
            l.viewport_h = h;
            l.scroll_y = y;
            l.anchor = anchor;
        }
        doc.layout = Some(l);
    }
}

struct Ctx<'a> {
    t: &'a ThemeTokens,
    font: FontId,
    lh: f32,
    wrap: Option<f32>,
    char_w: f32,
}

fn galley(ui: &Ui, doc: &mut Doc, cx: &Ctx, i: usize) -> Option<Arc<Galley>> {
    let lang = doc.lang;
    let l = doc.layout.as_mut()?;
    if let Some(Some(g)) = l.galleys.get(i) {
        return Some(g.clone());
    }
    if i >= l.galleys.len() {
        return None;
    }
    if let Some(h) = doc.hl.as_mut() {
        h.reach(doc.buf.lines(), i + 1);
    }
    let spans = doc.hl.as_ref().map(|h| h.spans(i)).unwrap_or_default();
    let text = doc.buf.line(i);
    let mut job = line_job(cx.t, lang, text, &spans, &cx.font, cx.lh, cx.wrap);
    if let (Some(w), Some(first)) = (cx.wrap, job.sections.first_mut()) {
        first.wrap_indent = wrap_indent(text, cx.char_w, w);
    }
    let g = ui.fonts_mut(|f| f.layout_job(job));
    l.galleys[i] = Some(g.clone());
    Some(g)
}

/// Hanging indent: a wrapped line's continuation rows
/// start under its first non-blank character (tabs are 4 wide). An
/// indent past half the wrap width falls back to none.
fn wrap_indent(text: &str, char_w: f32, width: f32) -> f32 {
    let cols: usize = text
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .map(|c| if c == '\t' { 4 } else { 1 })
        .sum();
    let px = cols as f32 * char_w;
    if px * 2.0 > width { 0.0 } else { px }
}

/// A laid-out line's height: whole rows of `lh`. The galley's own size is
/// rounded to device pixels, which drifts against fractional line
/// tops (20 pt at 2.3 px/pt) by a pixel every ten lines.
fn galley_h(g: &Galley, lh: f32) -> f32 {
    g.rows.len().max(1) as f32 * lh
}

/// Estimated height of a line not laid out yet: monospace columns wrapped
/// at `width`, continuation rows narrowed by the hanging indent.
fn estimate_h(text: &str, char_w: f32, lh: f32, width: f32) -> f32 {
    let cols: usize = text.chars().map(|c| if c == '\t' { 4 } else { 1 }).sum();
    let px = cols as f32 * char_w;
    if px <= width {
        return lh;
    }
    let rest = (width - wrap_indent(text, char_w, width)).max(char_w);
    (1.0 + ((px - width) / rest).ceil()) * lh
}

/// Recompute line tops. Wrap mode uses real heights for laid-out lines and
/// estimates for the rest; [`refine_tops`] replaces the estimates.
fn ensure_tops(doc: &mut Doc, cx: &Ctx) {
    doc.unfold_cursors();
    let folds = doc.folds.stamp;
    if doc
        .layout
        .as_ref()
        .is_none_or(|l| l.tops_valid && l.folds == folds)
    {
        return;
    }
    let n = doc.buf.line_count();
    let mut tops = Vec::with_capacity(n + 1);
    let mut max_w: f32 = 0.0;
    let mut exact = true;
    let mut hidden = doc.folds.hidden.iter().peekable();
    let mut out_of_sight = |i: usize| {
        while hidden.next_if(|h| h.1 < i).is_some() {}
        hidden.peek().is_some_and(|h| h.0 <= i)
    };
    if let (Some(w), Some(l)) = (cx.wrap, doc.layout.as_ref()) {
        let mut y = 0.0;
        for i in 0..n {
            tops.push(y);
            if out_of_sight(i) {
                continue;
            }
            y += match l.galleys.get(i).and_then(Option::as_ref) {
                Some(g) => galley_h(g, cx.lh),
                None => {
                    exact = false;
                    estimate_h(doc.buf.line(i), cx.char_w, cx.lh, w)
                }
            };
        }
        tops.push(y);
    } else {
        let mut rows = 0;
        for i in 0..=n {
            tops.push(rows as f32 * cx.lh);
            rows += !out_of_sight(i) as usize;
        }
        for line in doc.buf.lines() {
            let cols: usize = line.chars().map(|c| if c == '\t' { 4 } else { 1 }).sum();
            max_w = max_w.max(cols as f32 * cx.char_w);
        }
    }
    if let Some(l) = doc.layout.as_mut() {
        l.tops = tops;
        l.max_w = max_w;
        l.tops_valid = true;
        l.folds = folds;
        l.exact = exact;
    }
}

/// What a frame may spend on lines out of view: replacing estimated heights,
/// and tokens. Nothing in one that opens a file, or that carries a key or a
/// click, which someone waits for.
fn spare_time(ui: &Ui, doc: &Doc) -> std::time::Duration {
    let opens = doc.layout.as_ref().is_none_or(|l| l.viewport_h <= 0.);
    let input = ui.input(|i| {
        i.events.iter().any(|e| {
            !matches!(
                e,
                egui::Event::PointerMoved(_)
                    | egui::Event::MouseMoved(_)
                    | egui::Event::MouseWheel { .. }
            )
        })
    });
    if opens || input || ui.ctx().current_pass_index() > 0 {
        return std::time::Duration::ZERO;
    }
    std::time::Duration::from_millis(4)
}

/// Wrap mode: lay out the lines in view now and the rest a few
/// milliseconds per frame, so opening or re-wrapping a large file never
/// blocks a frame on laying out every line. Returns the scroll offset that
/// keeps the top visible line steady while estimates turn into real
/// heights, and whether more work remains.
fn refine_tops(
    ui: &Ui,
    doc: &mut Doc,
    cx: &Ctx,
    height: f32,
    spare: std::time::Duration,
) -> (Option<f32>, bool) {
    let Some(l) = doc.layout.as_ref() else {
        return (None, false);
    };
    if cx.wrap.is_none() || (l.exact && l.anchor.is_none()) {
        return (None, false);
    }
    // The first frame of a file has not been measured yet.
    let seen = if l.viewport_h > 0. {
        l.viewport_h
    } else {
        height
    };
    let (y, vh) = (l.scroll_y, seen.max(cx.lh));
    let (first, off) = match l.anchor {
        Some(a) => a,
        None => {
            let i = line_at_y(doc, y);
            (i, y - tops(doc).get(i).copied().unwrap_or(0.0))
        }
    };
    let n = doc.buf.line_count();
    let started = std::time::Instant::now();
    // Painting lays lines out too, after the tops were made.
    let mut laid = !l.exact;
    // Lines in view (from the anchor down) are needed this frame anyway.
    let mut i = first;
    let mut h = 0.0;
    while i < n && h < vh + off {
        if doc.hidden(i) {
            i += 1;
            continue;
        }
        let missing = doc.layout.as_ref().is_some_and(|l| l.galleys[i].is_none());
        if let Some(g) = galley(ui, doc, cx, i) {
            h += galley_h(&g, cx.lh);
        }
        laid |= missing;
        i += 1;
    }
    let mut j = 0;
    while j < n && started.elapsed() < spare {
        if doc.layout.as_ref().is_some_and(|l| l.galleys[j].is_none()) && !doc.hidden(j) {
            galley(ui, doc, cx, j);
            laid = true;
        }
        j += 1;
    }
    let anchored = doc.layout.as_mut().and_then(|l| l.anchor.take()).is_some();
    if laid {
        if let Some(l) = doc.layout.as_mut() {
            l.tops_valid = false;
        }
        ensure_tops(doc, cx);
    }
    let more = doc.layout.as_ref().is_some_and(|l| !l.exact);
    let target = tops(doc).get(first).copied().unwrap_or(0.0) + off;
    let scroll = (anchored || (target - y).abs() > 0.5).then_some(target);
    (scroll, more)
}

fn tops(doc: &Doc) -> &[f32] {
    doc.layout
        .as_ref()
        .map(|l| l.tops.as_slice())
        .unwrap_or(&[])
}

fn line_at_y(doc: &Doc, y: f32) -> usize {
    let tops = tops(doc);
    let n = doc.buf.line_count();
    tops.partition_point(|&t| t <= y)
        .saturating_sub(1)
        .min(n.saturating_sub(1))
}

/// Character range `[from, to)` of line galley `g`, painted row by row.
/// `eol_w > 0` extends the last row past the line end (a selection that
/// continues onto the next line).
fn paint_cols(
    p: &egui::Painter,
    g: &Galley,
    origin: Pos2,
    from: usize,
    to: usize,
    fill: Color32,
    eol_w: f32,
) {
    let mut start = 0usize;
    let n_rows = g.rows.len();
    for (ri, row) in g.rows.iter().enumerate() {
        let end = start + row.char_count_including_newline().0;
        let last = ri + 1 == n_rows;
        let (a, b) = (from.max(start), to.min(end));
        let eol = eol_w > 0.0 && last && to > end;
        if a < b || (eol && a <= b) {
            let mut spans = crate::ui::bidi::spans(g, ri, a - start, b - start);
            if eol {
                let x = row.pos.x + row.row.size.x;
                spans.push(egui::Rangef::new(x, x + eol_w));
            }
            for x in spans.into_iter().filter(|x| x.max > x.min) {
                p.rect_filled(
                    Rect::from_min_max(
                        origin + vec2(x.min, row.pos.y),
                        origin + vec2(x.max, row.pos.y + row.row.size.y),
                    ),
                    0.0,
                    fill,
                );
            }
        }
        start = end;
    }
}

fn caret_rect(g: &Galley, origin: Pos2, col: usize) -> Rect {
    let r = g.pos_from_cursor(CCursor::new(col));
    r.translate(origin.to_vec2())
}

fn in_fold_lane(x: f32, gut: &Gutter) -> bool {
    x > gut.code_x - 18. && x < gut.code_x - 2.
}

/// The fold arrows show while the pointer is over the gutter.
fn lane_hovered(ui: &Ui, resp: &egui::Response, left: f32, gut: &Gutter) -> bool {
    resp.hovered()
        && ui
            .input(|i| i.pointer.hover_pos())
            .is_some_and(|p| p.x < left + gut.code_x)
}

/// What stands for the hidden lines.
fn paint_ellipsis(p: &egui::Painter, t: &ThemeTokens, g: &Galley, origin: Pos2, font: &FontId) {
    let end = g.pos_from_cursor(g.end());
    let at = origin + vec2(end.right() + 6., end.center().y);
    let color = t.c.text_muted;
    p.text(at, egui::Align2::LEFT_CENTER, "⋯", font.clone(), color);
}

#[allow(clippy::too_many_arguments)]
fn paint_fold(
    p: &egui::Painter,
    t: &ThemeTokens,
    doc: &Doc,
    line: usize,
    left: f32,
    y: f32,
    gut: &Gutter,
    hot: bool,
) {
    let closed = doc.folds.is_closed(line);
    if !closed && !hot || doc.folds.end(line).is_none() {
        return;
    }
    let glyph = if closed {
        "chevron-right"
    } else {
        "chevron-down"
    };
    let r = Rect::from_center_size(pos2(left + gut.code_x - 10., y), vec2(12., 12.));
    crate::ui::icons::paint(p, r, glyph, t.c.text_muted);
}

/// Bracket boxes and link underlines. `skip`: characters cut off the left.
#[allow(clippy::too_many_arguments)]
fn paint_extras(
    p: &egui::Painter,
    t: &ThemeTokens,
    doc: &Doc,
    marks: &super::marks::Marks,
    line: usize,
    g: &Galley,
    origin: Pos2,
    skip: usize,
) {
    let n = g.end().index.0;
    let pair = marks.brackets.map(|(a, b)| [a, b]);
    for at in pair.into_iter().flatten().filter(|b| b.line == line) {
        let Some(col) = at.col.checked_sub(skip).filter(|c| *c < n) else {
            continue;
        };
        let a = caret_rect(g, origin, col);
        let b = caret_rect(g, origin, col + 1);
        let r = Rect::from_min_max(a.left_top(), pos2(b.left().max(a.left() + 4.), a.bottom()));
        let stroke = Stroke::new(1., t.c.text_dim);
        p.rect_stroke(r, 0., stroke, egui::StrokeKind::Inside);
    }
    for r in super::marks::links(doc.buf.line(line)) {
        let (from, to) = (r.start.saturating_sub(skip), r.end.saturating_sub(skip));
        let mut row_start = 0;
        for (ri, row) in g.rows.iter().enumerate() {
            let end = row_start + row.char_count_excluding_newline().0;
            let (a, b) = (from.max(row_start), to.min(end));
            if a < b {
                let y = origin.y + row.pos.y + row.row.size.y - 3.;
                for x in crate::ui::bidi::spans(g, ri, a - row_start, b - row_start) {
                    let x = origin.x + x.min..=origin.x + x.max;
                    p.hline(x, y, Stroke::new(1., t.c.text_muted));
                }
            }
            row_start += row.char_count_including_newline().0;
        }
    }
}

/// Marks for selected blanks, and lines under errors (`intel::hover` says
/// what they are). `text`: the line from column `skip` on.
#[allow(clippy::too_many_arguments)]
fn paint_notes(
    p: &egui::Painter,
    t: &ThemeTokens,
    doc: &Doc,
    sels: &[Selection],
    line: usize,
    (text, skip): (&str, usize),
    (g, origin): (&Galley, Pos2),
) {
    let faint = t.c.text_primary.gamma_multiply(0.2);
    super::whitespace::paint(p, sels, line, (text, skip), (g, origin), faint);
    for problem in doc.problems.on(line) {
        let (a, b) = (problem.from, problem.to);
        let from = if a.line == line { a.col } else { 0 };
        let to = if b.line == line { b.col } else { usize::MAX };
        let cols = (from.saturating_sub(skip), to.saturating_sub(skip));
        if problem.unused {
            let end = to.saturating_sub(skip).min(g.end().index.0);
            let veil = t.c.app_bg.gamma_multiply(0.45);
            paint_cols(p, g, origin, cols.0, end, veil, 0.);
        }
        if !problem.unused || problem.severity < Severity::Hint {
            super::problems::paint(p, (g, origin), cols, tint(t, problem.severity));
        }
    }
}

fn hover_link(
    ui: &Ui,
    doc: &mut Doc,
    resp: &egui::Response,
    at: impl FnOnce(&mut Doc, Pos2) -> Pos,
) {
    if let Some(pp) = resp.hover_pos()
        && ui.input(|i| i.modifiers.command)
    {
        let p = at(doc, pp);
        if doc.link_at(p).is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }
    }
}

/// What goes over the text: composed input and the suggestions.
fn finish(
    ui: &Ui,
    t: &ThemeTokens,
    doc: &mut Doc,
    resp: &egui::Response,
    caret: Option<Rect>,
    font: &FontId,
) {
    super::input::announce(ui, doc, resp, caret);
    let Some(caret) = caret.filter(|_| resp.has_focus()) else {
        doc.suggest = None;
        doc.preedit.clear();
        doc.intel.rest();
        return;
    };
    if !doc.preedit.is_empty() {
        let p = ui.painter();
        let text = doc.preedit.clone();
        let g = p.layout_no_wrap(text, font.clone(), t.c.text_primary);
        let r = Rect::from_min_size(caret.min, vec2(g.size().x, caret.height()));
        p.rect_filled(r, 0., t.c.app_bg);
        p.galley(
            r.min + vec2(0., (r.height() - g.size().y) / 2.),
            g,
            t.c.text_primary,
        );
        p.hline(
            r.x_range(),
            r.bottom() - 2.,
            Stroke::new(1., t.c.text_primary),
        );
    }
    super::suggest::show(ui, t, doc, caret, font.size);
    super::intel::show(ui, t, doc, caret, font.size);
}

/// Up/Down by one visual row, crossing into neighbouring lines.
fn vertical(ui: &Ui, doc: &mut Doc, cx: &Ctx, down: bool) -> Pos {
    let p = doc.sel.head;
    if let Some(grid) = &doc.pages {
        return grid.vertical(&doc.buf, p, down, &mut doc.desired_x);
    }
    let Some(g) = galley(ui, doc, cx, p.line) else {
        return p;
    };
    let cc = CCursor::new(p.col);
    let lc = g.layout_from_cursor(cc);
    let x = doc
        .desired_x
        .unwrap_or_else(|| g.pos_from_cursor(cc).center().x);
    doc.desired_x = Some(x);
    if down && lc.row + 1 < g.rows.len() {
        let (c, _) = g.cursor_down_one_row(&cc, Some(x));
        return Pos::new(p.line, c.index.0);
    }
    if !down && lc.row > 0 {
        let (c, _) = g.cursor_up_one_row(&cc, Some(x));
        return Pos::new(p.line, c.index.0);
    }
    let Some(target) = doc.visible_from(p.line, down) else {
        let end = if down { doc.buf.line_chars(p.line) } else { 0 };
        return Pos::new(p.line, end);
    };
    let Some(g2) = galley(ui, doc, cx, target) else {
        return p;
    };
    let y = if down { 1.0 } else { g2.size().y - 1.0 };
    let c = g2.cursor_from_pos(vec2(x, y));
    Pos::new(target, c.index.0)
}

/// Content-space point → buffer position.
fn pos_at(ui: &Ui, doc: &mut Doc, cx: &Ctx, pt: Vec2, code_x: f32) -> Pos {
    let line = line_at_y(doc, pt.y.max(0.0));
    let top = tops(doc).get(line).copied().unwrap_or(0.0);
    match galley(ui, doc, cx, line) {
        Some(g) => {
            let c = g.cursor_from_pos(vec2(pt.x - code_x, pt.y - top));
            Pos::new(line, c.index.0)
        }
        None => Pos::new(line, 0),
    }
}

/// Process keyboard events while the editor has focus.
fn handle_keys(ui: &Ui, doc: &mut Doc, cx: &Ctx, requests: &mut Vec<Request>, page_rows: usize) {
    let events = ui.input(|i| i.events.clone());
    let read_only = doc.buf.read_only();
    // ⌥ chords also type a character on macOS.
    let mut chord = false;
    for ev in events {
        match ev {
            Event::Text(_) | Event::Paste(_) | Event::Cut | Event::Ime(_) if read_only => {}
            Event::Text(_) if std::mem::take(&mut chord) => {}
            Event::Text(text) if !text.is_empty() => {
                doc.type_text(&text);
                doc.suggest(false);
                doc.signature_typed(&text);
            }
            Event::Ime(egui::ImeEvent::Preedit { text, .. }) => doc.preedit = text,
            Event::Ime(egui::ImeEvent::Commit(text)) => {
                doc.preedit.clear();
                if !text.is_empty() {
                    doc.insert(&text, false);
                    doc.signature_follow();
                }
            }
            Event::Paste(text) => {
                doc.suggest = None;
                doc.paste(&text);
            }
            Event::Copy => ui.ctx().copy_text(doc.copy_text()),
            Event::Cut => {
                doc.suggest = None;
                super::input::cut_to(ui.ctx(), doc);
            }
            Event::Key {
                key,
                pressed: true,
                modifiers: m,
                ..
            } => {
                if doc.suggest_key(key, m) {
                    continue;
                }
                let escape = key == Key::Escape && m == Modifiers::NONE;
                if escape && doc.intel.escape() || doc.stop_key(key, m) {
                    continue;
                }
                doc.intel.close_hover();
                let (open, at) = (doc.suggest.is_some(), doc.sel);
                let version = doc.version;
                if super::input::chord(ui, doc, key, m, requests) {
                    chord = m.alt && !m.command;
                } else {
                    key_press(ui, doc, cx, requests, page_rows, key, m);
                }
                if open && key != Key::Space {
                    if version != doc.version && matches!(key, Key::Backspace | Key::Delete) {
                        doc.suggest(false);
                    } else if at != doc.sel || version != doc.version {
                        doc.suggest = None;
                    }
                }
                if at != doc.sel && version == doc.version {
                    doc.intel.caret_moved();
                }
                doc.signature_follow();
                doc.unfold_cursors();
            }
            _ => {}
        }
    }
}

fn key_press(
    ui: &Ui,
    doc: &mut Doc,
    cx: &Ctx,
    requests: &mut Vec<Request>,
    page_rows: usize,
    key: Key,
    m: Modifiers,
) {
    let mac = cfg!(target_os = "macos");
    let caret = matches!(
        key,
        Key::ArrowUp
            | Key::ArrowDown
            | Key::ArrowLeft
            | Key::ArrowRight
            | Key::Home
            | Key::End
            | Key::PageUp
            | Key::PageDown
    );
    if caret {
        doc.each(|doc| {
            let from = doc.sel.head;
            move_caret(ui, doc, cx, page_rows, key, m, mac);
            doc.skip_fold(from);
        });
        doc.reveal = Some(Reveal::Caret);
        return;
    }
    let (cmd, shift) = (m.command, m.shift);
    let word = if mac { m.alt } else { m.ctrl };
    doc.desired_x = None;
    match key {
        Key::Z
        | Key::Y
        | Key::S
        | Key::H
        | Key::Enter
        | Key::Tab
        | Key::Backspace
        | Key::Delete
            if doc.buf.read_only() => {}
        Key::Z if cmd && shift => doc.redo(),
        Key::Z if cmd => doc.undo(),
        Key::Y if cmd && !mac => doc.redo(),
        Key::A if cmd => doc.select_all(),
        Key::S if cmd => requests.push(Request::Save),
        Key::F if cmd && m.alt => doc.open_find(true),
        Key::H if m.ctrl && !mac => doc.open_find(true),
        Key::F if cmd => doc.open_find(false),
        Key::G if m.ctrl && !shift && !(mac && cmd) => {
            doc.goto = Some(String::new());
            doc.find = None;
        }
        Key::G if cmd => doc.find_step(!shift),
        Key::F3 if m.alt => doc.goto_change(!shift),
        Key::F3 => doc.find_step(!shift),
        Key::Equals | Key::Plus if cmd => requests.push(Request::ZoomIn),
        Key::Minus if cmd => requests.push(Request::ZoomOut),
        Key::Num0 if cmd => requests.push(Request::ZoomReset),
        Key::Escape => {
            if doc.find.is_some() {
                doc.find = None;
            } else if doc.goto.is_some() {
                doc.goto = None;
            } else if !doc.sel.is_empty() {
                let h = doc.sel.head;
                doc.move_to(h, false);
            }
        }
        Key::Enter => doc.newline(),
        Key::Tab => doc.indent(shift),
        Key::Backspace => doc.delete(false, word, cmd && mac),
        Key::Delete => doc.delete(true, word, cmd && mac),
        _ => {}
    }
}

/// One cursor's arrow, Home, End and page keys.
fn move_caret(
    ui: &Ui,
    doc: &mut Doc,
    cx: &Ctx,
    page_rows: usize,
    key: Key,
    m: Modifiers,
    mac: bool,
) {
    let cmd = m.command;
    let shift = m.shift;
    // Word motion: Alt on macOS, Ctrl elsewhere.
    let word = if mac { m.alt } else { m.ctrl };
    let keep_x = matches!(
        key,
        Key::ArrowUp | Key::ArrowDown | Key::PageUp | Key::PageDown
    );
    if !keep_x {
        doc.desired_x = None;
    }
    let collapse = |doc: &mut Doc, to_start: bool| {
        let (a, b) = doc.sel.range();
        doc.move_to(if to_start { a } else { b }, false);
    };
    match key {
        Key::ArrowLeft => {
            if !shift && !doc.sel.is_empty() && !cmd && !word {
                collapse(doc, true);
            } else {
                let p = doc.sel.head;
                let q = if cmd && mac {
                    let first = doc.buf.first_non_ws(p.line);
                    Pos::new(p.line, if p.col == first { 0 } else { first })
                } else if word {
                    doc.buf.word_left(p)
                } else {
                    doc.buf.left(p)
                };
                doc.move_to(q, shift);
            }
        }
        Key::ArrowRight => {
            if !shift && !doc.sel.is_empty() && !cmd && !word {
                collapse(doc, false);
            } else {
                let p = doc.sel.head;
                let q = if cmd && mac {
                    Pos::new(p.line, doc.buf.line_chars(p.line))
                } else if word {
                    doc.buf.word_right(p)
                } else {
                    doc.buf.right(p)
                };
                doc.move_to(q, shift);
            }
        }
        Key::ArrowUp if cmd => doc.move_to(Pos::default(), shift),
        Key::ArrowDown if cmd => {
            let e = doc.buf.end();
            doc.move_to(e, shift);
        }
        Key::ArrowUp | Key::ArrowDown => {
            let down = key == Key::ArrowDown;
            if !shift && !doc.sel.is_empty() {
                collapse(doc, !down);
            }
            let x = doc.desired_x;
            let q = vertical(ui, doc, cx, down);
            let keep = doc.desired_x.or(x);
            doc.move_to(q, shift);
            doc.desired_x = keep;
        }
        Key::PageUp | Key::PageDown => {
            let down = key == Key::PageDown;
            let mut q = doc.sel.head;
            for _ in 0..page_rows.max(1) {
                let save = doc.sel.head;
                doc.sel.head = q;
                q = vertical(ui, doc, cx, down);
                doc.sel.head = save;
            }
            let keep = doc.desired_x;
            doc.move_to(q, shift);
            doc.desired_x = keep;
        }
        Key::Home => {
            let p = doc.sel.head;
            let q = if cmd {
                Pos::default()
            } else {
                let first = doc.buf.first_non_ws(p.line);
                Pos::new(p.line, if p.col == first { 0 } else { first })
            };
            doc.move_to(q, shift);
        }
        Key::End => {
            let p = doc.sel.head;
            let q = if cmd {
                doc.buf.end()
            } else {
                Pos::new(p.line, doc.buf.line_chars(p.line))
            };
            doc.move_to(q, shift);
        }
        _ => {}
    }
}

/// Keep a visible caret in view on horizontal *and* vertical resizes.
/// Leave a manually scrolled viewport alone when its caret was off screen.
fn visible_caret_anchor(doc: &Doc, key: &LayoutKey, height: f32) -> Option<f32> {
    let layout = doc.layout.as_ref()?;
    if !layout.tops_valid
        || layout.viewport_h <= 0.
        || (layout.key == *key && (layout.viewport_h - height).abs() < 1.)
    {
        return None;
    }
    let pos = doc.sel.head;
    let g = layout.galleys.get(pos.line)?.as_ref()?;
    let caret = g.pos_from_cursor(CCursor::new(pos.col));
    let y = layout.tops.get(pos.line)? + caret.top() - layout.scroll_y;
    (0.0..layout.viewport_h)
        .contains(&y)
        .then(|| (y / (layout.viewport_h - caret.height()).max(1.)).min(1.))
}

/// Explicit positions (wrap, Go To, zoom) can exceed *last frame's*
/// scroll bounds. Applying the trackpad spring to them flings the editor
/// backwards by thousands of lines. Keep kinetic scrolling for user input.
fn positioned(ui: &mut Ui, area: ScrollArea, offset: Option<f32>) -> ScrollArea {
    let area = area.animated(false);
    if let Some(y) = offset {
        ui.spacing_mut().scroll.kinetic.rubber_band = false;
        area.vertical_scroll_offset(y)
    } else {
        area
    }
}

/// Draw the code area of `doc` into `rect` and handle its input.
/// Returns host requests and whether the editor has keyboard focus.
pub fn code_area(
    ui: &mut Ui,
    t: &ThemeTokens,
    doc: &mut Doc,
    prefs: &EditorPrefs,
    rect: Rect,
) -> (Vec<Request>, bool) {
    let mut requests = Vec::new();
    let font = mono(prefs.font_size(), Weight::Regular);
    let lh = prefs.line_height();
    let gut = gutter_geometry(prefs, doc.buf.line_count());
    let wrap = prefs
        .word_wrap
        .then(|| (rect.width() - gut.code_x - 16.0).max(80.0).floor());
    let (char_w, atlas_gen) = ui.fonts_mut(|f| (f.glyph_width(&font, ' '), f.atlas_generation()));
    let ppp = ui.pixels_per_point().to_bits();
    let key: LayoutKey = (
        wrap.map(f32::to_bits),
        prefs.font_size().to_bits(),
        t.id.clone(),
        ppp,
        atlas_gen,
    );
    let cx = Ctx {
        t,
        font: font.clone(),
        lh,
        wrap,
        char_w,
    };
    doc.check(ui.ctx());
    if doc.buf.paged() {
        return paged::show(ui, doc, prefs, rect, gut, &cx);
    }
    doc.pages = None;
    let caret_anchor = visible_caret_anchor(doc, &key, rect.height());
    sync_caches(doc, key);
    ensure_tops(doc, &cx);
    let spare = spare_time(ui, doc);
    let (mut refined_offset, refining) = refine_tops(ui, doc, &cx, rect.height(), spare);
    let tokens = refining || {
        let lines = doc.buf.lines();
        doc.hl.as_mut().is_none_or(|h| h.go_on(lines, spare))
    };
    if refining || !tokens {
        ui.ctx().request_repaint();
    }

    let id = Id::unique(("editor", &doc.workspace_id, &doc.path));
    let focused =
        ui.is_enabled() && ui.memory(|m| m.has_focus(id) && m.allows_interaction(ui.layer_id()));
    let page_rows =
        (doc.layout.as_ref().map(|l| l.viewport_h).unwrap_or(400.0) / lh).floor() as usize;
    if focused {
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                id,
                EventFilter {
                    tab: true,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: true,
                },
            )
        });
        // What is typed depends on the tokens before it.
        let last = doc.all().iter().map(|s| s.head.line).max().unwrap_or(0);
        if let Some(h) = doc.hl.as_mut() {
            h.reach(doc.buf.lines(), last + 1);
        }
        handle_keys(ui, doc, &cx, &mut requests, page_rows);
        if doc.buf.paged() {
            // A paste can turn a normal buffer into a megabyte-long row.
            ui.ctx().request_repaint();
            return (requests, focused);
        }
        if doc.pending.is_some() || doc.reset {
            sync_caches(doc, cx_key(&cx, t, prefs, ppp, atlas_gen));
            ensure_tops(doc, &cx);
            // Edited lines get real heights before this frame paints.
            if let (Some(y), _) = refine_tops(ui, doc, &cx, rect.height(), spare) {
                refined_offset = Some(y);
            }
        }
    }

    // The layout cache starts at zero height and can still hold the old
    // viewport when a link opens across a resize. Center in this frame.
    let vp_h = rect.height();
    let mut force_offset = refined_offset;
    if let Some(fraction) = caret_anchor
        && let Some(g) = galley(ui, doc, &cx, doc.sel.head.line)
    {
        let y = line_top(doc, doc.sel.head.line)
            + g.pos_from_cursor(CCursor::new(doc.sel.head.col)).top();
        force_offset = Some((y - fraction * (rect.height() - lh).max(0.)).max(0.));
    }
    let mut caret_target = false;
    match doc.reveal.take() {
        Some(Reveal::Center(line)) => {
            let mut top = tops(doc).get(line).copied().unwrap_or(0.0);
            if line == doc.sel.head.line
                && let Some(g) = galley(ui, doc, &cx, line)
            {
                top += g.pos_from_cursor(CCursor::new(doc.sel.head.col)).top();
                caret_target = true;
            }
            force_offset = Some((top - vp_h / 2.0 + lh / 2.0).max(0.0));
        }
        Some(Reveal::Show(line)) => {
            let top = tops(doc).get(line).copied().unwrap_or(0.0);
            let y = doc.layout.as_ref().map_or(0., |l| l.scroll_y);
            if top < y || top + lh > y + vp_h {
                force_offset = Some((top - vp_h / 2.0 + lh / 2.0).max(0.0));
            }
        }
        Some(Reveal::Offset(y)) => force_offset = Some(y.max(0.0)),
        Some(Reveal::Caret) => caret_target = true,
        None => {}
    }

    let total_h = tops(doc).last().copied().unwrap_or(lh);
    let content_w = match wrap {
        Some(_) => rect.width(),
        None => doc.layout.as_ref().map(|l| l.max_w).unwrap_or(0.0) + gut.code_x + 32.0,
    };
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(rect).id_salt(id));
    ui.set_clip_rect(rect.intersect(ui.clip_rect()));
    let area = if wrap.is_some() {
        ScrollArea::vertical()
    } else {
        ScrollArea::both()
    };
    let mut area = area
        .id_salt(("editor-scroll", &doc.workspace_id, &doc.path))
        .auto_shrink([false, false]);
    let wheel = id.with("wheel");
    let mut ahead = None;
    if force_offset.is_none() && !caret_target {
        (area, ahead) = scroll_now::begin(&ui, wheel, area);
    }
    area = positioned(&mut ui, area, force_offset);
    let marks_now = doc.marks();
    let out = area.show_viewport(&mut ui, |ui, vp| {
        ui.set_min_size(vec2(content_w, total_h + vp.height().min(lh * 4.0)));
        let origin = ui.min_rect().min;
        let content_rect = Rect::from_min_size(
            origin,
            vec2(content_w.max(vp.width()), total_h + vp.height()),
        );
        let resp = ui.interact(
            content_rect.intersect(ui.clip_rect()),
            id,
            Sense::click_and_drag(),
        );
        resp.clone().on_hover_cursor(egui::CursorIcon::Text);
        if let Some(pp) = resp.interact_pointer_pos() {
            let pt = pp - origin;
            let p = pos_at(ui, doc, &cx, pt, gut.code_x);
            let lane = in_fold_lane(pp.x - origin.x - vp.min.x, &gut);
            caret_target |= super::input::pointer(ui, doc, &resp, p, lane);
        }
        if let Some(r) = super::input::context_menu(ui, t, doc, &resp) {
            requests.push(r);
        }
        hover_link(ui, doc, &resp, |doc, pp| {
            pos_at(ui, doc, &cx, pp - origin, gut.code_x)
        });
        let grid = super::intel::Grid {
            origin,
            line_height: lh,
            char_width: char_w,
            left: origin.x + gut.code_x,
        };
        super::intel::track(ui, t, doc, &resp, &grid, |doc, pp| {
            pos_at(ui, doc, &cx, pp - origin, gut.code_x)
        });
        let caret = doc.sel.head;
        let first = line_at_y(doc, vp.min.y);
        let n = doc.buf.line_count();
        let gutter_left = vp.min.x;
        let sels = doc.all();
        let heads: Vec<usize> = sels.iter().map(|s| s.head.line).collect();
        let bare = sels.iter().all(Selection::is_empty);
        let lane_hot = lane_hovered(ui, &resp, origin.x + gutter_left, &gut);
        let mut caret_at = None;
        let p = ui.painter().clone();
        let has_focus = ui.memory(|m| m.has_focus(id));
        let (sa, sb) = doc.sel.range();
        let sel_fill = if has_focus {
            t.c.selected_bg
        } else {
            t.c.selected_bg.gamma_multiply(0.38)
        };
        let last = line_at_y(doc, vp.max.y);
        let find_marks: Vec<(super::find::Match, bool)> = match doc.find.as_mut() {
            Some(f) => {
                f.refresh(&doc.buf, doc.version, caret);
                let cur = f.current;
                let from = f.matches.partition_point(|m| m.start.line < first);
                f.matches[from..]
                    .iter()
                    .take_while(|m| m.start.line <= last)
                    .enumerate()
                    .map(|(i, m)| (*m, Some(i + from) == cur))
                    .collect()
            }
            None => Vec::new(),
        };
        let marks = doc.gutter.marks.clone();
        let mut mi = marks.partition_point(|m| m.line < first);
        let num_font = mono(prefs.font_size(), Weight::Regular);
        let mut code_right_x = origin.x + content_w.max(vp.width());
        if wrap.is_some() {
            code_right_x = origin.x + vp.max.x - 9.0;
        }
        for i in first..n {
            let top = tops(doc)[i];
            if top > vp.max.y {
                break;
            }
            if doc.hidden(i) {
                continue;
            }
            let Some(g) = galley(ui, doc, &cx, i) else {
                break;
            };
            let y = origin.y + top;
            let bottom = origin.y + tops(doc).get(i + 1).copied().unwrap_or(top + lh);
            let line_origin = pos2(origin.x + gut.code_x, y);
            // `renderLineHighlight: "line"`: the content area only, from
            // the code's left edge.
            if doc.link_highlight == Some(doc.sel) && (sa.line..=sb.line).contains(&i) {
                p.rect_filled(
                    Rect::from_min_max(pos2(origin.x + gut.code_x, y), pos2(code_right_x, bottom)),
                    0.,
                    t.c.accent_primary.gamma_multiply(0.16),
                );
            } else if bare && heads.contains(&i) {
                p.rect_filled(
                    Rect::from_min_max(pos2(origin.x + gut.code_x, y), pos2(code_right_x, bottom)),
                    0.0,
                    t.c.hover_bg,
                );
            }
            doc.indentation.guides(
                &p,
                doc.buf.line(i),
                Rect::from_min_max(line_origin, pos2(code_right_x, bottom)),
                char_w,
                t.c.text_primary.gamma_multiply(0.17),
            );
            if doc.folds.is_closed(i) {
                p.rect_filled(
                    Rect::from_min_max(line_origin, pos2(code_right_x, bottom)),
                    0.,
                    t.c.selected_bg.gamma_multiply(0.3),
                );
                paint_ellipsis(&p, t, &g, line_origin, &font);
            }
            if has_focus && find_marks.is_empty() {
                for (a, b) in marks_now.copies(doc.buf.line(i)) {
                    paint_cols(&p, &g, line_origin, a, b, t.c.accent_bg, 0.);
                }
            }
            for (m, current) in find_marks.iter().filter(|(m, _)| m.start.line == i) {
                let fill = if *current {
                    t.c.accent_primary.gamma_multiply(0.25)
                } else {
                    t.c.accent_primary.gamma_multiply(0.125)
                };
                paint_cols(&p, &g, line_origin, m.start.col, m.end.col, fill, 0.0);
                if *current {
                    let a = caret_rect(&g, line_origin, m.start.col);
                    let b = caret_rect(&g, line_origin, m.end.col);
                    if a.top() == b.top() {
                        p.rect_stroke(
                            Rect::from_min_max(a.left_top(), b.right_bottom()),
                            0.0,
                            Stroke::new(1.0, t.c.accent_primary.gamma_multiply(0.5)),
                            egui::StrokeKind::Inside,
                        );
                    }
                }
            }
            for s in sels.iter().filter(|s| !s.is_empty()) {
                let (sa, sb) = s.range();
                if (sa.line..=sb.line).contains(&i) {
                    let from = if i == sa.line { sa.col } else { 0 };
                    let to = if i == sb.line { sb.col } else { usize::MAX / 2 };
                    let eol_w = if i < sb.line { char_w * 0.6 } else { 0.0 };
                    paint_cols(&p, &g, line_origin, from, to, sel_fill, eol_w);
                }
            }
            p.galley(line_origin, g.clone(), t.c.text_primary);
            paint_extras(&p, t, doc, &marks_now, i, &g, line_origin, 0);
            let text = (doc.buf.line(i), 0);
            paint_notes(&p, t, doc, &sels, i, text, (&g, line_origin));
            for s in sels.iter().filter(|s| has_focus && s.head.line == i) {
                let r = caret_rect(&g, line_origin, s.head.col);
                let r = Rect::from_min_size(r.min, vec2(2.0, r.height().max(lh * 0.9)));
                p.rect_filled(r, 0.0, t.c.accent_primary);
                if s.head == caret {
                    caret_at = Some(r);
                }
            }
            // Gutter (fixed horizontally): background, number, git mark.
            let gx = gutter_left + origin.x;
            if wrap.is_none() && vp.min.x > 0.5 {
                p.rect_filled(
                    Rect::from_min_max(pos2(gx, y), pos2(gx + gut.code_x - 4.0, bottom)),
                    0.0,
                    t.c.app_bg,
                );
            }
            if prefs.line_numbers {
                // On Linux an editor shows faintly that the text ends in a newline.
                let end = cfg!(target_os = "linux") && i > 0 && i + 1 == doc.buf.line_count();
                let color = if let Some(severity) = doc.problems.worst(i) {
                    tint(t, severity)
                } else if heads.contains(&i) {
                    t.c.text_muted
                } else if end && doc.buf.line(i).is_empty() {
                    t.c.text_dim.gamma_multiply(0.4)
                } else {
                    t.c.text_dim
                };
                p.text(
                    pos2(gx + gut.num_right, y + lh / 2.0),
                    egui::Align2::RIGHT_CENTER,
                    (i + 1).to_string(),
                    num_font.clone(),
                    color,
                );
            }
            paint_fold(&p, t, doc, i, gx, y + lh / 2., &gut, lane_hot);
            while mi < marks.len() && marks[mi].line < i {
                mi += 1;
            }
            while mi < marks.len() && marks[mi].line == i {
                let bx = gx + gut.num_right + 5.0;
                match marks[mi].kind {
                    MarkKind::Add | MarkKind::Modify => {
                        let c = if marks[mi].kind == MarkKind::Add {
                            t.c.diff_added_text
                        } else {
                            t.c.git_gutter_modified
                        };
                        p.rect_filled(
                            Rect::from_min_max(pos2(bx, y), pos2(bx + 3.0, bottom)),
                            0.0,
                            c,
                        );
                    }
                    MarkKind::DeleteAbove => {
                        p.add(egui::Shape::convex_polygon(
                            vec![pos2(bx, y), pos2(bx + 8.0, y), pos2(bx + 4.0, y + 5.0)],
                            t.c.diff_removed_text,
                            Stroke::NONE,
                        ));
                    }
                }
                mi += 1;
            }
        }
        if caret_target {
            let line = doc.sel.head.line;
            if let (Some(g), Some(top)) = (galley(ui, doc, &cx, line), tops(doc).get(line).copied())
            {
                let r = caret_rect(
                    &g,
                    pos2(origin.x + gut.code_x, origin.y + top),
                    doc.sel.head.col,
                );
                let r =
                    Rect::from_min_size(r.min, vec2(2.0, lh)).expand2(vec2(gut.code_x, lh * 0.5));
                ui.scroll_to_rect(r, None);
            }
        }
        finish(ui, t, doc, &resp, caret_at, &font);
        scroll_now::drawn(ui, ahead);
        resp.has_focus()
    });
    scroll_now::end(&ui, wheel, &out);
    if let Some(l) = doc.layout.as_mut() {
        l.viewport_h = out.inner_rect.height();
        l.scroll_y = out.state.clamped_offset().y;
    }
    let focused = out.inner || ui.memory(|m| m.has_focus(id));
    (requests, focused)
}

fn cx_key(cx: &Ctx, t: &ThemeTokens, prefs: &EditorPrefs, ppp: u32, atlas_gen: u64) -> LayoutKey {
    (
        cx.wrap.map(f32::to_bits),
        prefs.font_size().to_bits(),
        t.id.clone(),
        ppp,
        atlas_gen,
    )
}

/// Total content height and the current scroll offset (for the minimap).
pub fn scroll_metrics(doc: &Doc) -> (f32, f32, f32) {
    if let Some(grid) = &doc.pages {
        return grid.metrics();
    }
    let total = tops(doc).last().copied().unwrap_or(0.0);
    doc.layout
        .as_ref()
        .map(|l| (total, l.scroll_y, l.viewport_h))
        .unwrap_or((total, 0.0, 0.0))
}

pub fn first_line(doc: &Doc) -> usize {
    let (_, y, _) = scroll_metrics(doc);
    if let Some(grid) = &doc.pages {
        grid.line((y / grid.lh).floor() as usize) + 1
    } else {
        line_at_y(doc, y) + 1
    }
}

/// Line top in content space (minimap → scroll mapping).
pub fn line_top(doc: &Doc, line: usize) -> f32 {
    if let Some(grid) = &doc.pages {
        return grid.top(line);
    }
    tops(doc).get(line).copied().unwrap_or(0.0)
}

/// Spans for line `i` (minimap colouring).
pub fn line_spans(doc: &Doc, i: usize) -> Arc<[Span]> {
    if doc.pages.is_some() {
        let line = doc.buf.line(i);
        let last = line.floor_char_boundary(512.min(line.len()));
        return crate::ui::syntax::tokenize_line(&line[..last], doc.lang, &mut Default::default())
            .into();
    }
    doc.hl
        .as_ref()
        .map(|h| h.spans(i))
        .unwrap_or_else(|| Arc::from(Vec::new()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_editor_at_rest_asks_for_no_more_frames() {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        let t = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK);
        let mut d = Doc::new("ws", "main.rs");
        d.load(&"fn main() {}\n".repeat(10));
        let frame = |d: &mut Doc, painted: bool| {
            let mut more = true;
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                let font = mono(13., Weight::Regular);
                let cx = Ctx {
                    t: &t,
                    font,
                    lh: 18.,
                    wrap: Some(400.),
                    char_w: 8.,
                };
                sync_caches(d, (Some(0), 0, String::new(), 0, 0));
                ensure_tops(d, &cx);
                if painted {
                    // As painting does for lines there was no time for.
                    (0..d.buf.line_count()).for_each(|i| drop(galley(ui, d, &cx, i)));
                }
                more = refine_tops(ui, d, &cx, 400., std::time::Duration::from_millis(4)).1;
            });
            out.textures_delta.clear();
            more
        };
        assert!(!frame(&mut d, true));
        assert!(!frame(&mut d, false));
    }

    #[test]
    fn first_frame_centers_a_multiline_link_and_keeps_it_visible_through_reflow() {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        let t = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK);
        let mut d = Doc::new("ws", "main.rs");
        d.load(&"fn example() { println!(\"check the toolbar while resizing\") }\n".repeat(360));
        d.jump(crate::editor::Jump::Select {
            first: 220,
            column: Some(4),
            last: 222,
            end_column: Some(8),
        });
        for size in [vec2(336., 420.), vec2(880., 590.), vec2(336., 420.)] {
            for _ in 0..6 {
                let mut output = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, size)),
                        ..Default::default()
                    },
                    |ui| {
                        let rect = ui.available_rect_before_wrap();
                        code_area(ui, &t, &mut d, &EditorPrefs::default(), rect);
                    },
                );
                output.textures_delta.clear();
            }
            let (_, scroll, view) = scroll_metrics(&d);
            let top = line_top(&d, 219);
            let bottom = line_top(&d, 222);
            assert!(
                scroll <= top && bottom <= scroll + view,
                "at {size:?} lines 220 to 222 are at {top}..{bottom}, viewport {scroll} + {view}"
            );
        }
    }

    #[test]
    fn the_pair_of_a_bracket_far_below_lights_up() {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        let t = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK);
        for rows in [3, 3000] {
            let mut d = Doc::new("ws", "a.json");
            let body = "  \"k\": 1,\n".repeat(rows);
            d.load(&format!("{{\n{body}\"z\": 1\n}}\n"));
            for frame in 0..400 {
                let input = egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(800., 600.))),
                    time: Some(f64::from(frame) / 60.),
                    ..Default::default()
                };
                let mut output = ctx.run_ui(input, |ui| {
                    let rect = ui.available_rect_before_wrap();
                    code_area(ui, &t, &mut d, &EditorPrefs::default(), rect);
                });
                output.textures_delta.clear();
            }
            assert_eq!(d.hl.as_ref().unwrap().known(), d.buf.line_count());
            let pair = d.matching(d.sel.head);
            assert!(pair.is_some());
            assert_eq!(d.marks().brackets, pair, "{rows} rows");
        }
    }

    #[test]
    fn wrapped_rows_hang_under_the_indent() {
        assert_eq!(wrap_indent("    let x = 1;", 8.0, 400.0), 32.0);
        assert_eq!(wrap_indent("\tfoo", 8.0, 400.0), 32.0);
        assert_eq!(wrap_indent("foo", 8.0, 400.0), 0.0);
        // Deeper than half the width: no hanging indent.
        assert_eq!(wrap_indent(&" ".repeat(30), 8.0, 400.0), 0.0);
    }

    #[test]
    fn gutter_matches_default_layout() {
        let p = EditorPrefs::default();
        let g = gutter_geometry(&p, 120);
        assert_eq!(g.num_right, 39.0);
        assert_eq!(g.code_x, 66.0);
        // Five-digit files still fit `lineNumbersMinChars: 5`.
        assert_eq!(gutter_geometry(&p, 99_999).code_x, 66.0);
        assert!(gutter_geometry(&p, 1_000_000).code_x > 66.0);
        let off = EditorPrefs {
            line_numbers: false,
            ..p
        };
        assert_eq!(gutter_geometry(&off, 10).code_x, 27.0);
    }

    #[test]
    fn unlaid_lines_get_wrapped_height_estimates() {
        // 10 columns of 8pt in 100pt: one row.
        assert_eq!(estimate_h("0123456789", 8.0, 20.0, 100.0), 20.0);
        // 30 columns (240pt): 100 on the first row, 140 more in two rows.
        assert_eq!(estimate_h(&"x".repeat(30), 8.0, 20.0, 100.0), 60.0);
        // Indented 4: continuation rows are 68pt wide, so 240-100 needs 3.
        let line = format!("    {}", "x".repeat(26));
        assert_eq!(estimate_h(&line, 8.0, 20.0, 100.0), 80.0);
    }

    #[test]
    fn ligature_pairs_are_split_into_sections() {
        let mut job = LayoutJob::default();
        let mut flip = false;
        append_unligated(&mut job, "a -> b", TextFormat::default(), &mut flip);
        let pieces: Vec<&str> = job
            .sections
            .iter()
            .map(|s| &job.text[s.byte_range.start.0..s.byte_range.end.0])
            .collect();
        assert_eq!(pieces, ["a -", "> b"]);
        let mut job = LayoutJob::default();
        append_unligated(&mut job, "plain", TextFormat::default(), &mut flip);
        assert_eq!(job.sections.len(), 1);
    }

    #[test]
    fn layout_splice_keeps_untouched_galleys() {
        let mut l = LayoutCache::new((None, 0, String::new(), 0, 0), 5);
        l.tops_valid = true;
        l.splice(
            Splice {
                start: 1,
                old_len: 1,
                new_len: 3,
            },
            1..4,
        );
        assert_eq!(l.galleys.len(), 7);
        assert!(!l.tops_valid);
    }
}
