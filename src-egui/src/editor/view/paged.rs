//! Fixed-column layout for generated files, long lines and oversized previews.
//! Addresses stay in logical line + character coordinates. Only the viewport
//! is shaped. A sparse index lets us start in the middle of a very long line
//! without walking from the beginning of the file on every scroll event.
use super::{
    Ctx, Doc, EditorPrefs, EventFilter, Gutter, Id, Pos, Rect, Request, Reveal, ScrollArea,
    Selection, Sense, Ui, Weight, handle_keys, line_job, mono, pos2, vec2,
};
use crate::editor::{buffer::Buffer, input};
use crate::ui::scroll_now;
use std::collections::HashMap;
use unicode_width::UnicodeWidthChar;

const STEP: usize = 512;

#[derive(Default, Clone, Copy, Debug)]
struct Offset {
    byte: usize,
    col: usize,
    cell: usize,
}

fn advance(c: char) -> usize {
    match c {
        '\t' => 4,
        _ if c.is_ascii() => 1,
        _ => c.width().unwrap_or(1),
    }
}

impl Offset {
    fn next(&mut self, c: char) {
        self.byte += c.len_utf8();
        self.col += 1;
        self.cell += advance(c);
    }
}

/// Byte and cell checkpoints are needed only for long logical lines.
#[derive(Default)]
struct Index {
    widths: Vec<u32>,
    long: HashMap<usize, Vec<Offset>>,
    widest: usize,
}

impl Index {
    fn new(buf: &Buffer) -> Self {
        let mut out = Self {
            widths: Vec::with_capacity(buf.line_count()),
            ..Self::default()
        };
        for i in 0..buf.line_count() {
            let s = buf.line(i);
            let cells = if s.len() <= STEP && s.is_ascii() && !s.contains('\t') {
                s.len()
            } else {
                let mut mark = Offset::default();
                let mut checkpoints = vec![];
                for c in s.chars() {
                    if mark.col != 0 && mark.col.is_multiple_of(STEP) {
                        checkpoints.push(mark);
                    }
                    mark.next(c);
                }
                if !checkpoints.is_empty() {
                    out.long.insert(i, checkpoints);
                }
                mark.cell
            };
            out.widths.push(cells as u32);
            out.widest = out.widest.max(cells);
        }
        out
    }

    fn at(&self, buf: &Buffer, line: usize, before: impl Fn(&Offset) -> bool) -> Offset {
        let text = buf.line(line);
        let mut offset = self
            .long
            .get(&line)
            .and_then(|m| m.get(m.partition_point(&before).checked_sub(1)?))
            .copied()
            .unwrap_or_default();
        for c in text[offset.byte..].chars() {
            let mut end = offset;
            end.next(c);
            if !before(&end) {
                break;
            }
            offset = end;
        }
        offset
    }

    fn by_cell(&self, buf: &Buffer, line: usize, cell: usize) -> Offset {
        self.at(buf, line, |o| o.cell <= cell)
    }

    fn by_col(&self, buf: &Buffer, pos: Pos) -> Offset {
        self.at(buf, pos.line, |o| o.col <= pos.col)
    }
}

pub(crate) struct Grid {
    version: u64,
    idx: Index,
    /// Lines folded away, and the stamp they had.
    hidden: Vec<(usize, usize)>,
    folds: u64,
    /// None when every line occupies one row.
    starts: Option<Vec<u32>>,
    wrap: usize,
    pub(super) lh: f32,
    scroll: f32,
    height: f32,
}

impl Grid {
    fn new(version: u64, idx: Index, wrap: usize, lh: f32) -> Self {
        let mut g = Self {
            version,
            idx,
            hidden: Vec::new(),
            folds: 0,
            starts: None,
            wrap: 0,
            lh,
            scroll: 0.,
            height: 0.,
        };
        g.resize(wrap, lh);
        g
    }
    fn resize(&mut self, wrap: usize, lh: f32) {
        self.lh = lh;
        if self.wrap == wrap {
            return;
        }
        self.wrap = wrap;
        self.starts = (self.idx.widest > wrap || !self.hidden.is_empty()).then(|| {
            let mut hidden = self.hidden.iter().peekable();
            let mut starts = Vec::with_capacity(self.idx.widths.len() + 1);
            let mut row = 0;
            for (i, &w) in self.idx.widths.iter().enumerate() {
                starts.push(row);
                while hidden.next_if(|h| h.1 < i).is_some() {}
                if hidden.peek().is_some_and(|h| h.0 <= i) {
                    continue;
                }
                row += (w as usize).div_ceil(wrap).max(1) as u32;
            }
            starts.push(row);
            starts
        });
    }
    fn hide(&mut self, folds: &crate::editor::folding::Folds) {
        if self.folds != folds.stamp {
            self.folds = folds.stamp;
            self.hidden.clone_from(&folds.hidden);
            let wrap = std::mem::take(&mut self.wrap);
            self.resize(wrap, self.lh);
        }
    }
    fn first(&self, line: usize) -> usize {
        self.starts
            .as_ref()
            .and_then(|s| s.get(line))
            .map_or(line, |n| *n as usize)
    }
    pub(super) fn top(&self, line: usize) -> f32 {
        self.first(line) as f32 * self.lh
    }
    pub(crate) fn allocated_bytes(&self) -> usize {
        self.idx.widths.capacity() * 4
            + self.starts.as_ref().map_or(0, |s| s.capacity() * 4)
            + self
                .idx
                .long
                .values()
                .map(|v| v.capacity() * std::mem::size_of::<Offset>())
                .sum::<usize>()
    }
    pub(super) fn metrics(&self) -> (f32, f32, f32) {
        (self.top(self.idx.widths.len()), self.scroll, self.height)
    }
    pub(super) fn line(&self, row: usize) -> usize {
        self.starts
            .as_ref()
            .map_or(row, |s| {
                s.partition_point(|v| (*v as usize) <= row)
                    .saturating_sub(1)
            })
            .min(self.idx.widths.len() - 1)
    }
    fn point(&self, buf: &Buffer, p: Pos) -> (usize, usize) {
        let cell = self.idx.by_col(buf, p).cell;
        let row =
            (cell / self.wrap).min((self.first(p.line + 1) - self.first(p.line)).saturating_sub(1));
        (self.first(p.line) + row, cell - row * self.wrap)
    }
    fn position(&self, buf: &Buffer, row: usize, x: usize) -> Pos {
        if row >= self.first(self.idx.widths.len()) {
            return buf.end();
        }
        let line = self.line(row);
        let cell = (row - self.first(line)) * self.wrap + x.min(self.wrap);
        Pos::new(line, self.idx.by_cell(buf, line, cell).col)
    }
    pub(super) fn vertical(
        &self,
        buf: &Buffer,
        p: Pos,
        down: bool,
        desired: &mut Option<f32>,
    ) -> Pos {
        let (row, x) = self.point(buf, p);
        let x = *desired.get_or_insert(x as f32) as usize;
        if !down && row == 0 {
            return Pos::default();
        }
        self.position(buf, if down { row + 1 } else { row - 1 }, x)
    }
}

fn sync(doc: &mut Doc, wrap: usize, lh: f32, height: f32) -> Option<f32> {
    if doc.pages.as_ref().is_none_or(|g| g.version != doc.version) {
        let old = doc.pages.take();
        let mut grid = Grid::new(doc.version, Index::new(&doc.buf), wrap, lh);
        if let Some(old) = old {
            grid.scroll = old.scroll;
            grid.height = old.height;
        }
        doc.pages = Some(grid);
        doc.hl = None;
        doc.layout = None;
        doc.pending = None;
        doc.reset = true;
        return None;
    }
    let grid = doc.pages.as_mut()?;
    if grid.wrap == wrap && grid.lh == lh && (grid.height - height).abs() < 1. {
        return None;
    }
    let row = (grid.scroll / grid.lh).floor() as usize;
    let anchor = grid.position(&doc.buf, row, 0);
    let phase = (grid.scroll / grid.lh).fract();
    let prev_caret = grid.point(&doc.buf, doc.sel.head).0 as f32 * grid.lh;
    let caret_in_view = (grid.scroll..grid.scroll + grid.height).contains(&prev_caret);
    grid.resize(wrap, lh);
    let (new_row, _) = grid.point(&doc.buf, anchor);
    let mut offset = (new_row as f32 + phase) * lh;
    if caret_in_view {
        let new_caret = grid.point(&doc.buf, doc.sel.head).0 as f32 * lh;
        let room = if doc.find.is_some() { 3. * lh } else { 0. };
        // Match the relative screen position during resizing. A correction
        // against the old height alone can leave a visible match below the fold.
        let fraction = ((prev_caret - grid.scroll) / grid.height.max(1.)).clamp(0., 1.);
        let inset =
            (height * fraction).clamp(room.min((height - lh).max(0.)), (height - lh).max(0.));
        offset = (new_caret - inset).max(0.);
    }
    Some(offset)
}

fn hide(doc: &mut Doc) {
    if let Some(grid) = &mut doc.pages {
        grid.hide(&doc.folds);
    }
}

pub(super) fn show(
    ui: &mut Ui,
    doc: &mut Doc,
    prefs: &EditorPrefs,
    rect: Rect,
    gut: Gutter,
    cx: &Ctx,
) -> (Vec<Request>, bool) {
    let lh = cx.lh;
    let cw = cx.char_w.max(1.);
    let wrap = cx
        .wrap
        .map_or(usize::MAX, |w| (w / cw).floor().max(1.) as usize);
    let mut offset = sync(doc, wrap, lh, rect.height());
    doc.unfold_cursors();
    hide(doc);
    let id = Id::unique(("editor", &doc.workspace_id, &doc.path));
    let focused =
        ui.is_enabled() && ui.memory(|m| m.has_focus(id) && m.allows_interaction(ui.layer_id()));
    let mut requests = Vec::new();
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
        handle_keys(
            ui,
            doc,
            cx,
            &mut requests,
            (rect.height() / lh).floor() as usize,
        );
        if doc.pages.as_ref().is_none_or(|g| g.version != doc.version) {
            sync(doc, wrap, lh, rect.height());
            ui.ctx().request_repaint();
        }
        hide(doc);
    }
    let marks_now = doc.marks();
    let Some(mut grid) = doc.pages.take() else {
        return (requests, focused);
    };
    let buf = &doc.buf;
    let (height, _, _) = grid.metrics();
    let width = if cx.wrap.is_none() {
        (gut.code_x + grid.idx.widest as f32 * cw + 28.).max(rect.width())
    } else {
        rect.width()
    };
    let mut reveal = false;
    match doc.reveal.take() {
        Some(Reveal::Center(line)) => {
            if line == doc.sel.head.line {
                let (row, _) = grid.point(buf, doc.sel.head);
                offset = Some((row as f32 * lh - rect.height() / 2. + lh / 2.).max(0.));
                reveal = true;
            } else {
                offset = Some((grid.top(line) - rect.height() / 2. + lh / 2.).max(0.));
            }
        }
        Some(Reveal::Show(line)) => {
            let top = grid.top(line);
            if top < grid.scroll || top + lh > grid.scroll + grid.height {
                offset = Some((top - rect.height() / 2. + lh / 2.).max(0.));
            }
        }
        Some(Reveal::Caret) => reveal = true,
        Some(Reveal::Offset(y)) => offset = Some(y.max(0.)),
        None => {}
    }
    if let Some(find) = doc.find.as_mut() {
        find.refresh(buf, doc.version, doc.sel.head);
    }
    let mut scroller = if cx.wrap.is_some() {
        ScrollArea::vertical()
    } else {
        ScrollArea::both()
    };
    scroller = scroller.auto_shrink([false, false]).id_salt((
        "editor-scroll",
        &doc.workspace_id,
        &doc.path,
    ));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect).id_salt(id));
    child.set_clip_rect(rect.intersect(ui.clip_rect()));
    let wheel = id.with("wheel");
    let mut ahead = None;
    if offset.is_none() && !reveal {
        (scroller, ahead) = scroll_now::begin(&child, wheel, scroller);
    }
    scroller = super::positioned(&mut child, scroller, offset);
    let out = scroller.show_viewport(&mut child, |ui, vp| {
        ui.set_min_size(vec2(width, height + vp.height().min(lh * 4.)));
        let origin = ui.min_rect().min;
        let visible = ui.clip_rect();
        let resp = ui
            .interact(visible, id, Sense::click_and_drag())
            .on_hover_cursor(egui::CursorIcon::Text);
        let at = |doc: &Doc, pp: egui::Pos2| {
            let pt = pp - origin;
            let col = ((pt.x - gut.code_x) / cw).round().max(0.) as usize;
            grid.position(&doc.buf, (pt.y / lh).floor().max(0.) as usize, col)
        };
        if let Some(pp) = resp.interact_pointer_pos() {
            let p = at(doc, pp);
            let lane = super::in_fold_lane(pp.x - origin.x - vp.min.x, &gut);
            reveal |= input::pointer(ui, doc, &resp, p, lane);
        }
        if let Some(r) = input::context_menu(ui, cx.t, doc, &resp) {
            requests.push(r);
        }
        super::hover_link(ui, doc, &resp, |doc, pp| at(doc, pp));
        let place = crate::editor::intel::Grid {
            origin,
            line_height: lh,
            char_width: cw,
            left: origin.x + gut.code_x,
        };
        crate::editor::intel::track(ui, cx.t, doc, &resp, &place, |doc, pp| at(doc, pp));
        let lane_hot = super::lane_hovered(ui, &resp, origin.x + vp.min.x, &gut);
        let buf = &doc.buf;
        let sels = doc.all();
        let heads: Vec<usize> = sels.iter().map(|s| s.head.line).collect();
        let bare = sels.iter().all(Selection::is_empty);
        let mut caret_at = None;
        let p = ui.painter();
        let t = cx.t;
        let gx = origin.x + vp.min.x;
        let left = origin.x + gut.code_x;
        let clip = Rect::from_min_max(pos2(gx + gut.code_x - 2., visible.top()), visible.max);
        let ink = p.with_clip_rect(clip.intersect(visible));
        let (a, b) = doc.sel.range();
        let caret = grid.point(buf, doc.sel.head);
        let first_col = if cx.wrap.is_none() {
            (vp.min.x / cw).floor() as usize
        } else {
            0
        };
        let columns = (vp.width() / cw).ceil() as usize + 4;
        let rows = grid.first(buf.line_count());
        let first = (vp.min.y / lh).floor() as usize;
        let last = ((vp.max.y / lh).ceil() as usize).min(rows);
        let mut line = grid.line(first);
        let mut mark = doc.gutter.marks.partition_point(|m| m.line < line);
        for row in first..last {
            while line + 1 < buf.line_count() && row >= grid.first(line + 1) {
                line += 1;
            }
            let cell = (row - grid.first(line)) * grid.wrap;
            let start = grid.idx.by_cell(buf, line, cell + first_col);
            let end = grid
                .idx
                .by_cell(buf, line, cell + grid.wrap.min(first_col + columns));
            let slice = &buf.line(line)[start.byte..end.byte];
            let y = origin.y + row as f32 * lh;
            let x = left + (start.cell as f32 - cell as f32) * cw;
            let fg = t.c.text_primary;
            if doc.link_highlight == Some(doc.sel) && (a.line..=b.line).contains(&line) {
                ink.rect_filled(
                    Rect::from_min_max(pos2(left, y), pos2(visible.right(), y + lh)),
                    0.,
                    t.c.accent_primary.gamma_multiply(0.16),
                );
            } else if bare && heads.contains(&line) {
                ink.rect_filled(
                    Rect::from_min_max(pos2(left, y), pos2(visible.right(), y + lh)),
                    0.,
                    t.c.hover_bg,
                );
            }
            if row == grid.first(line) {
                doc.indentation.guides(
                    &ink,
                    buf.line(line),
                    Rect::from_min_max(pos2(left, y), pos2(visible.right(), y + lh)),
                    cw,
                    t.c.text_primary.gamma_multiply(0.17),
                );
                if prefs.line_numbers {
                    p.text(
                        pos2(gx + gut.num_right, y + lh / 2.),
                        egui::Align2::RIGHT_CENTER,
                        (line + 1).to_string(),
                        mono(prefs.font_size(), Weight::Regular),
                        if let Some(severity) = doc.problems.worst(line) {
                            super::tint(t, severity)
                        } else if heads.contains(&line) {
                            t.c.text_muted
                        } else {
                            t.c.text_dim
                        },
                    );
                }
                let y = y + lh / 2.;
                super::paint_fold(p, t, doc, line, gx, y, &gut, lane_hot);
                let y = y - lh / 2.;
                while mark < doc.gutter.marks.len() && doc.gutter.marks[mark].line <= line {
                    let m = &doc.gutter.marks[mark];
                    if m.line == line {
                        let color = match m.kind {
                            super::MarkKind::Add => t.c.diff_added_text,
                            super::MarkKind::Modify => t.c.git_gutter_modified,
                            super::MarkKind::DeleteAbove => t.c.diff_removed_text,
                        };
                        p.rect_filled(
                            Rect::from_min_size(pos2(gx + gut.num_right + 5., y), vec2(3., lh)),
                            0.,
                            color,
                        );
                    }
                    mark += 1;
                }
            }
            let spans = if slice.is_empty() || doc.lang == super::Lang::Plain {
                Vec::new()
            } else {
                crate::ui::syntax::tokenize_line(slice, doc.lang, &mut Default::default())
            };
            let job = line_job(t, doc.lang, slice, &spans, &cx.font, lh, None);
            let g = ui.fonts_mut(|f| f.layout_job(job));
            let paint = |from: usize, to: usize, fill: egui::Color32, extra: f32| {
                if from > end.col || to < start.col {
                    return;
                }
                super::paint_cols(
                    &ink,
                    &g,
                    pos2(x, y),
                    from.saturating_sub(start.col),
                    to.saturating_sub(start.col),
                    fill,
                    extra,
                );
            };
            if resp.has_focus() && doc.find.is_none() && start.byte == 0 {
                for (a, b) in marks_now.copies(slice) {
                    paint(a, b, t.c.accent_bg, 0.);
                }
            }
            if let Some(find) = &doc.find {
                let i = find
                    .matches
                    .partition_point(|m| m.end <= Pos::new(line, start.col));
                for (j, m) in find.matches[i..]
                    .iter()
                    .enumerate()
                    .take_while(|(_, m)| m.start < Pos::new(line, end.col))
                {
                    let alpha = if Some(i + j) == find.current {
                        0.25
                    } else {
                        0.125
                    };
                    paint(
                        m.start.col,
                        m.end.col,
                        t.c.accent_primary.gamma_multiply(alpha),
                        0.,
                    );
                }
            }
            for s in &sels {
                let (a, b) = s.range();
                if a == b || !(a.line..=b.line).contains(&line) {
                    continue;
                }
                let from = if line == a.line { a.col } else { 0 };
                let to = if line == b.line {
                    b.col
                } else {
                    usize::MAX / 2
                };
                let extra = if line < b.line && end.byte == buf.line(line).len() {
                    cw * 0.6
                } else {
                    0.
                };
                paint(
                    from,
                    to,
                    if resp.has_focus() {
                        t.c.selected_bg
                    } else {
                        t.c.selected_bg.gamma_multiply(0.38)
                    },
                    extra,
                );
            }
            let extra = marks_now.brackets.is_some() || start.byte == 0;
            if extra {
                super::paint_extras(&ink, t, doc, &marks_now, line, &g, pos2(x, y), start.col);
            }
            if doc.folds.is_closed(line) && end.byte == buf.line(line).len() {
                super::paint_ellipsis(&ink, t, &g, pos2(x, y), &cx.font);
            }
            for s in sels
                .iter()
                .filter(|s| resp.has_focus() && s.head.line == line)
            {
                if !(start.col..=end.col).contains(&s.head.col) || grid.point(buf, s.head).0 != row
                {
                    continue;
                }
                let r = super::caret_rect(&g, pos2(x, y), s.head.col - start.col);
                let r = Rect::from_min_size(r.min, vec2(2., lh));
                ink.rect_filled(r, 0., t.c.accent_primary);
                if *s == doc.sel {
                    caret_at = Some(r);
                }
            }
            ink.galley(pos2(x, y), g.clone(), fg);
            let place = (&*g, pos2(x, y));
            super::paint_notes(&ink, t, doc, &sels, line, (slice, start.col), place);
        }
        if reveal {
            let r = Rect::from_min_size(
                pos2(left + caret.1 as f32 * cw, origin.y + caret.0 as f32 * lh),
                vec2(2., lh),
            );
            ui.scroll_to_rect(r.expand2(vec2(gut.code_x, lh * 0.5)), None);
        }
        super::finish(ui, t, doc, &resp, caret_at, &cx.font);
        scroll_now::drawn(ui, ahead);
        resp.has_focus()
    });
    scroll_now::end(&child, wheel, &out);
    grid.scroll = out.state.clamped_offset().y;
    grid.height = out.inner_rect.height();
    doc.pages = Some(grid);
    (requests, out.inner || focused)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::viewer::LargeText;

    #[test]
    fn characters_do_not_change_lines_during_wrap_and_unwrap() {
        let text = format!("abc\n{}\t{}\n\nlast", "一".repeat(520), "z".repeat(8000));
        let buf = Buffer::from_text(&text);
        let mut grid = Grid::new(0, Index::new(&buf), 71, 20.);
        for width in [71, 19, 84, usize::MAX, 28] {
            grid.resize(width, 20.);
            for p in [
                Pos::new(0, 2),
                Pos::new(1, 509),
                Pos::new(1, 519),
                Pos::new(1, 520),
                Pos::new(1, 521),
                Pos::new(1, 5388),
                Pos::new(2, 0),
                buf.end(),
            ] {
                let (row, x) = grid.point(&buf, p);
                assert_eq!(grid.position(&buf, row, x), p);
            }
        }
        assert_eq!(buf.to_text(), text);
    }

    #[test]
    fn narrowing_a_window_keeps_a_visible_find_match_in_view() {
        let mut d = Doc::new("w", "numbers.txt");
        d.load(&"1234567890abcdefghij\n".repeat(20000));
        d.go_to_line(19990, Some(5));
        d.open_find(false);
        sync(&mut d, 40, 20., 600.);
        let g = d.pages.as_mut().unwrap();
        g.scroll = 19970. * 20.;
        g.height = 600.;
        let offset = sync(&mut d, 9, 20., 200.).unwrap();
        let g = d.pages.as_ref().unwrap();
        let caret = g.point(&d.buf, d.sel.head).0 as f32 * 20.;
        assert!((60.0..=180.0).contains(&(caret - offset)));
    }

    #[test]
    fn indexed_preview_allows_find_copy_and_go_to_but_rejects_modifications() {
        let text = "first\r\n第二行\r\nabc XYZ\r\n";
        let data = std::sync::Arc::new(LargeText::new(text.into(), text.len() as u64, false));
        let mut doc = Doc::new("qa", "readme.txt");
        doc.buf = Buffer::indexed(data.clone());
        doc.status = crate::editor::DocStatus::Large(data);
        doc.go_to_line(2, Some(2));
        assert_eq!(doc.sel.head, Pos::new(1, 1));
        doc.open_find(true);
        let f = doc.find.as_mut().unwrap();
        assert!(!f.replace_open);
        f.query = "xyz".into();
        doc.find_step(true);
        assert_eq!(doc.selected_text(), "XYZ");
        doc.insert("new", true);
        doc.replace_current();
        assert_eq!(doc.replace_all(), 0);
        assert!(!doc.is_dirty());
        assert_eq!(doc.text(), text);
        assert_eq!(doc.buf.line_count(), 4);
        assert_eq!(doc.buf.line(1), "第二行");
    }
    #[test]
    fn resize_keeps_the_previous_visible_content_and_the_same_caret() {
        let mut d = Doc::new("w", "s.txt");
        d.load(&"0123456789".repeat(600));
        sync(&mut d, 50, 20., 200.);
        d.pages.as_mut().unwrap().scroll = 1205.;
        assert_eq!(sync(&mut d, 25, 20., 200.), Some(2405.));
        assert_eq!(d.sel.head, Pos::default());
        d.go_to_line(1, Some(5120));
        d.insert("❤", false);
        sync(&mut d, 25, 20., 200.);
        let grid = d.pages.as_ref().unwrap();
        let p = grid.point(&d.buf, d.sel.head);
        assert_eq!(grid.position(&d.buf, p.0, p.1), d.sel.head);
        assert_eq!(d.buf.line(0).chars().nth(5119), Some('❤'));
        d.undo();
        assert_eq!(d.text(), "0123456789".repeat(600));
    }
}
