//! Diff viewer: the path bar, then a
//! virtualized table of hunk banners, syntax-highlighted lines with
//! word-level change spans, and clickable "Expand N hidden lines" gaps.
//! `⌥F5` / `⇧⌥F5` step through the hunks.

mod layout;
mod select;
mod toolbar;
pub use toolbar::{cut_preview, receive_text};

use std::cell::RefCell;
use std::collections::HashSet;
use std::sync::Arc;

use claudette::model::diff::{DiffFile, DiffLine, DiffLineType, FileDiff};
use egui::text::{LayoutJob, TextFormat};
use egui::{Color32, FontId, Key, Modifiers, Rect, ScrollArea, Sense, Stroke, Ui, pos2, vec2};

use crate::backend::{DiffSource, Layer};

use crate::i18n::t as tr;
use crate::state::AppState;
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, mono};
use crate::ui::scroll_now;
use crate::ui::syntax::{Flavor, Lang, LineState, palette, style, tokenize_shiki};

use super::diff_model::{self, DiffModel, Mode, Row};

use super::{Cx, empty_state};

use layout::{HUNK_H, LH, Layout};
/// The 18pt text line sits at the top of its 20pt row.
const TEXT_MID: f32 = 9.0;
/// Line number column: 48px, right-aligned, 8px right padding, divider on the right.
const NUM_W: f32 = 48.0;
/// Sign column: 16px centred.
const PREFIX_W: f32 = 16.0;

#[derive(Debug, Clone)]
pub struct DiffPane {
    pub request: u64,
    pub path: String,
    pub file: DiffFile,
    pub source: DiffSource,
    pub diff: Option<Result<Arc<FileDiff>, String>>,
    max_cols: usize,
    rendered: bool,
    /// Full size of a file whose preview was cut short.
    cut: Option<u64>,
    preview: Option<Result<Arc<Vec<crate::ui::markdown::Block>>, String>>,
    pub model: Option<Arc<DiffModel>>,
    /// The new side's full text (worktree), for expanding gaps.
    pub context: Option<Result<Arc<Vec<String>>, String>>,
    pub expanded: HashSet<usize>,
    pub rows: Option<(Mode, Arc<Vec<Row>>)>,
    layout: Option<Layout>,
    /// Scroll so this row is at the top next frame.
    pub jump_row: Option<usize>,
    pub top_row: usize,
    select: Option<select::Selection>,
}

/// A diff with everything its pane works out of it, which for a large one
/// takes too long to do in a frame.
#[derive(Debug, Clone)]
pub struct Ready {
    diff: Arc<FileDiff>,
    model: Arc<DiffModel>,
    max_cols: usize,
}

impl From<FileDiff> for Ready {
    fn from(diff: FileDiff) -> Self {
        let lines = diff.hunks.iter().flat_map(|h| &h.lines);
        Self {
            max_cols: lines.map(|l| l.content.chars().count()).max().unwrap_or(0),
            model: Arc::new(DiffModel::new(&diff)),
            diff: Arc::new(diff),
        }
    }
}

impl DiffPane {
    pub fn new(request: u64, file: DiffFile, source: DiffSource) -> Self {
        Self {
            request,
            path: file.path.clone(),
            file,
            source,
            diff: None,
            max_cols: 0,
            rendered: false,
            cut: None,
            preview: None,
            model: None,
            context: None,
            expanded: HashSet::new(),
            rows: None,
            layout: None,
            jump_row: None,
            top_row: 0,
            select: None,
        }
    }

    /// Drop loaded data before a re-request (keeps expansion state).
    pub fn reset(&mut self) {
        self.diff = None;
        self.rendered = false;
        self.preview = None;
        self.model = None;
        self.context = None;
        self.rows = None;
        self.select = None;
    }

    /// The same diff again keeps the selection and the rows.
    pub fn set_diff(&mut self, result: Result<Ready, String>) {
        if let (Some(Ok(old)), Ok(new)) = (&self.diff, &result)
            && *old == new.diff
        {
            return;
        }
        self.model = None;
        self.diff = Some(result.map(|ready| {
            self.model = Some(ready.model);
            self.max_cols = ready.max_cols;
            ready.diff
        }));
        self.rows = None;
        self.select = None;
    }

    /// The new side is the worktree file, so hidden lines can be shown.
    pub fn expandable(&self) -> bool {
        match &self.source {
            DiffSource::Worktree { layer } => {
                matches!(layer, None | Some(Layer::Unstaged) | Some(Layer::Untracked))
            }
            DiffSource::Checkpoint { .. } => true,
            DiffSource::Commit { .. } => false,
        }
    }

    fn rows(&mut self, mode: Mode) -> Option<Arc<Vec<Row>>> {
        if let Some((m, r)) = &self.rows
            && *m == mode
        {
            return Some(r.clone());
        }
        let diff = self.diff.as_ref()?.as_ref().ok()?;
        let model = self.model.as_ref()?;
        let total = match &self.context {
            Some(Ok(lines)) => Some(lines.len() as u32),
            _ => None,
        };
        let rows = Arc::new(diff_model::rows(diff, model, mode, total, &self.expanded));
        self.layout = Some(Layout::new(&rows));
        self.rows = Some((mode, rows.clone()));
        Some(rows)
    }
}

pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx, workspace_id: &str) {
    let t = cx.t;
    toolbar::show(ui, s, cx, workspace_id);
    let mut hunk_step = None;
    let mode = s.diff_mode;
    if ui.input_mut(|i| i.consume_key(Modifiers::SHIFT | Modifiers::ALT, Key::F5)) {
        hunk_step = Some(false);
    } else if ui.input_mut(|i| i.consume_key(Modifiers::ALT, Key::F5)) {
        hunk_step = Some(true);
    }

    let rect = ui.available_rect_before_wrap();
    ui.painter().rect_filled(rect, 0.0, t.c.app_bg);
    let Some(crate::state::Pane::Diff(pane)) = s.panes.get_mut(workspace_id) else {
        return;
    };
    if hunk_step.is_some() {
        pane.rendered = false;
    }
    if pane.rendered {
        toolbar::preview(ui, t, pane);
        return;
    }
    table(ui, t, pane, mode, hunk_step);
}

/// Draw the version-controlled contents supplied by a local or paired host.
/// The table never opens paths or dispatches repository mutations.
pub(super) fn table(
    ui: &mut Ui,
    t: &ThemeTokens,
    pane: &mut DiffPane,
    mode: Mode,
    hunk_step: Option<bool>,
) {
    match &pane.diff {
        None => {
            empty_state(ui, t, tr("chat", "diff_loading"));
            return;
        }
        Some(Err(e)) => {
            let e = e.clone();
            empty_state(ui, t, &e);
            return;
        }
        Some(Ok(fd)) if fd.is_binary => {
            empty_state(ui, t, tr("chat", "diff_binary_changed"));
            return;
        }
        Some(Ok(fd)) if fd.hunks.is_empty() => {
            empty_state(ui, t, tr("chat", "diff_no_changes"));
            return;
        }
        Some(Ok(_)) => {}
    }
    let Some(rows) = pane.rows(mode) else { return };
    let Some(layout) = pane.layout.clone() else {
        return;
    };
    if let Some(fwd) = hunk_step {
        pane.jump_row = diff_model::step_hunk(&layout.hunks, pane.top_row, fwd);
    }
    let lang = Lang::from_path(&pane.path);
    let font = mono(12.0, Weight::Regular);
    let palette = palette(t);
    let diff = pane.diff.clone().and_then(Result::ok);
    let Some(diff) = diff else { return };
    let model = pane.model.clone().unwrap_or_default();
    let context = match &pane.context {
        Some(Ok(c)) => Some(c.clone()),
        _ => None,
    };
    let char_w = ui.fonts_mut(|f| f.glyph_width(&font, ' '));
    let max_cols = pane.max_cols;
    let unified_w = NUM_W * 2.0 + PREFIX_W + 12.0 + max_cols as f32 * char_w + 24.0;
    let mut area = match mode {
        Mode::Unified => ScrollArea::both(),
        Mode::Split => ScrollArea::vertical(),
    }
    .id_salt(("diff-view", &pane.path, pane.request))
    .auto_shrink([false, false]);
    let wheel = egui::Id::unique(("diff-view-wheel", &pane.path, pane.request));
    let mut ahead = None;
    if let Some(r) = pane.jump_row.take() {
        area = area.vertical_scroll_offset(layout.top(r));
    } else {
        (area, ahead) = scroll_now::begin(ui, wheel, area);
    }
    let mut expand: Option<usize> = None;
    let out = area.show_viewport(ui, |ui, view| {
        ui.set_height(layout.height());
        let range = layout.visible(view.top(), view.bottom());
        let mut from = ui.max_rect();
        from.min.y += layout.top(range.start);
        let ui = &mut ui.new_child(egui::UiBuilder::new().max_rect(from));
        ui.skip_ahead_auto_ids(range.start);
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        let width = match mode {
            Mode::Unified => ui.available_width().max(unified_w),
            Mode::Split => ui.available_width(),
        };
        let doc = select::Doc {
            mode,
            rows: &rows,
            diff: &diff,
            context: context.as_ref().map(|c| c.as_slice()),
        };
        let (pass, over) = select::Pass::begin(ui, pane, mode);
        let pass = RefCell::new(pass);
        for i in range {
            let row = &rows[i];
            let h = if matches!(row, Row::Hunk(_)) {
                HUNK_H
            } else {
                LH
            };
            let sense = if matches!(row, Row::Gap { .. }) {
                Sense::click()
            } else {
                Sense::hover()
            };
            let (r, resp) = ui.allocate_exact_size(vec2(width, h), sense);
            pass.borrow_mut().row(i, r);
            let p = ui.painter();
            let rc = RowCx {
                t,
                lang,
                font: &font,
                row: i,
                pass: &pass,
                palette,
            };
            match row {
                Row::Hunk(h) => {
                    p.rect_filled(r, 0.0, t.c.accent_primary.gamma_multiply(0.05));
                    let edge = Stroke::new(1.0, t.c.accent_primary.gamma_multiply(0.08));
                    p.hline(r.x_range(), r.top() + 0.5, edge);
                    p.hline(r.x_range(), r.bottom() - 0.5, edge);
                    p.text(
                        pos2(r.left() + 12.0, r.center().y),
                        egui::Align2::LEFT_CENTER,
                        &diff.hunks[*h].header,
                        font.clone(),
                        t.c.diff_hunk_header,
                    );
                }
                Row::Gap { next, hidden, .. } => {
                    let can = context.is_some();
                    let hot = can && resp.hovered();
                    p.rect_filled(
                        r,
                        0.0,
                        if hot {
                            t.c.hover_bg
                        } else {
                            t.c.hover_bg_subtle
                        },
                    );
                    let s = if *hidden == 1 { "" } else { "s" };
                    let label = if can {
                        format!("⋯  Expand {hidden} hidden line{s}")
                    } else {
                        format!("⋯  {hidden} unchanged line{s}")
                    };
                    p.text(
                        pos2(r.left() + NUM_W * 2.0 + PREFIX_W, r.center().y),
                        egui::Align2::LEFT_CENTER,
                        label,
                        font.clone(),
                        if hot {
                            t.c.text_primary
                        } else {
                            t.c.diff_hunk_header
                        },
                    );
                    if can
                        && resp
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                    {
                        expand = Some(*next);
                    }
                }
                Row::Line { h, l } => {
                    let line = &diff.hunks[*h].lines[*l];
                    unified_line(
                        ui,
                        &rc,
                        r,
                        line.old_line_number,
                        line.new_line_number,
                        line,
                        &model.spans[*h][*l],
                    );
                }
                Row::Context { old, new } => {
                    let content = context
                        .as_ref()
                        .and_then(|c| c.get(*new as usize - 1))
                        .cloned()
                        .unwrap_or_default();
                    let line = DiffLine {
                        line_type: DiffLineType::Context,
                        content,
                        old_line_number: Some(*old),
                        new_line_number: Some(*new),
                    };
                    match mode {
                        Mode::Unified => {
                            unified_line(ui, &rc, r, Some(*old), Some(*new), &line, &[])
                        }
                        Mode::Split => {
                            let (lr, rr) = halves(r);
                            side_cell(ui, &rc, lr, Some(&line), &[], true);
                            side_cell(ui, &rc, rr, Some(&line), &[], false);
                            ui.painter().vline(
                                rr.left() + 0.5,
                                r.y_range(),
                                Stroke::new(1.0, t.c.divider),
                            );
                        }
                    }
                }
                Row::Pair { h, left, right } => {
                    let hunk = &diff.hunks[*h];
                    let (lr, rr) = halves(r);
                    let ls = left.map(|i| &model.spans[*h][i][..]).unwrap_or(&[]);
                    let rs = right.map(|i| &model.spans[*h][i][..]).unwrap_or(&[]);
                    side_cell(ui, &rc, lr, left.map(|i| &hunk.lines[i]), ls, true);
                    side_cell(ui, &rc, rr, right.map(|i| &hunk.lines[i]), rs, false);
                    ui.painter()
                        .vline(rr.left() + 0.5, r.y_range(), Stroke::new(1.0, t.c.divider));
                }
            }
        }
        pass.into_inner().end(ui, t, pane, &over, &doc);
        scroll_now::drawn(ui, ahead);
    });
    scroll_now::end(ui, wheel, &out);
    pane.top_row = layout.row_at(out.state.clamped_offset().y + LH / 2.0);
    if let Some(g) = expand {
        pane.expanded.insert(g);
        pane.rows = None;
        pane.select = None;
    }
}

struct RowCx<'a> {
    t: &'a ThemeTokens,
    lang: Lang,
    font: &'a FontId,
    row: usize,
    pass: &'a RefCell<select::Pass>,
    /// [`palette`] of `t`.
    palette: u64,
}

impl RowCx<'_> {
    fn content(
        &self,
        ui: &Ui,
        text: &str,
        spans: &[std::ops::Range<usize>],
        tint: Color32,
    ) -> Arc<egui::Galley> {
        let make = || content_job(self.t, self.lang, self.font, text, spans, tint);
        if matches!(self.lang, Lang::Plugin(_)) {
            // A plugin's grammar can change.
            return ui.fonts_mut(|f| f.layout_job(make()));
        }
        let key = (
            "diff",
            text,
            spans,
            tint,
            self.lang,
            self.font,
            self.palette,
        );
        ui.fonts_mut(|f| f.layout_keyed(key, make))
    }
}

fn halves(r: Rect) -> (Rect, Rect) {
    let mid = r.center().x.round();
    (
        Rect::from_min_max(r.min, pos2(mid, r.bottom())),
        Rect::from_min_max(pos2(mid, r.top()), r.max),
    )
}

fn washes(t: &ThemeTokens, ty: &DiffLineType) -> (Color32, Color32, &'static str, Color32) {
    match ty {
        DiffLineType::Added => (
            t.c.diff_added_bg,
            t.c.diff_added_text,
            "+",
            t.c.diff_added_text.gamma_multiply(0.28),
        ),
        DiffLineType::Removed => (
            t.c.diff_removed_bg,
            t.c.diff_removed_text,
            "-",
            t.c.diff_removed_text.gamma_multiply(0.28),
        ),
        DiffLineType::Context => (
            Color32::TRANSPARENT,
            t.c.text_dim,
            " ",
            Color32::TRANSPARENT,
        ),
    }
}

/// Syntax-coloured line content with the word-change spans tinted.
pub fn content_job(
    t: &ThemeTokens,
    lang: Lang,
    font: &FontId,
    content: &str,
    spans: &[std::ops::Range<usize>],
    tint: Color32,
) -> LayoutJob {
    let mut job = LayoutJob::default();
    let mut st = LineState::default();
    let toks = tokenize_shiki(content, lang, &mut st);
    // Split token runs at span edges so each piece gets one background.
    let mut cuts: Vec<usize> = spans.iter().flat_map(|r| [r.start, r.end]).collect();
    cuts.extend(toks.iter().flat_map(|s| [s.start, s.end]));
    cuts.push(0);
    cuts.push(content.len());
    cuts.retain(|&c| c <= content.len() && content.is_char_boundary(c));
    cuts.sort_unstable();
    cuts.dedup();
    for w in cuts.windows(2) {
        let (a, b) = (w[0], w[1]);
        if a >= b {
            continue;
        }
        let kind = toks
            .iter()
            .find(|s| s.start <= a && a < s.end)
            .map(|s| s.kind);
        let color = kind
            .map(|k| style(k, lang, Flavor::Markdown, t).color)
            .unwrap_or(t.c.text_primary);
        let changed = spans.iter().any(|r| r.start <= a && a < r.end);
        job.append(
            &content[a..b],
            0.0,
            TextFormat {
                font_id: font.clone(),
                color,
                background: if changed { tint } else { Color32::TRANSPARENT },
                ..Default::default()
            },
        );
    }
    job
}

fn num_cell(ui: &Ui, t: &ThemeTokens, font: &FontId, r: Rect, n: Option<u32>) {
    let p = ui.painter();
    if let Some(n) = n {
        p.text(
            pos2(r.right() - 9.0, r.top() + TEXT_MID),
            egui::Align2::RIGHT_CENTER,
            n.to_string(),
            font.clone(),
            t.c.diff_line_number,
        );
    }
    p.vline(r.right() - 0.5, r.y_range(), Stroke::new(1.0, t.c.divider));
}

fn sign_font(rc: &RowCx, line: &DiffLine) -> FontId {
    match line.line_type {
        DiffLineType::Context => rc.font.clone(),
        _ => mono(12.0, Weight::SemiBold),
    }
}

fn unified_line(
    ui: &Ui,
    rc: &RowCx,
    r: Rect,
    old: Option<u32>,
    new: Option<u32>,
    line: &DiffLine,
    spans: &[std::ops::Range<usize>],
) {
    let t = rc.t;
    let (bg, sign_fg, sign, tint) = washes(t, &line.line_type);
    let p = ui.painter();
    p.rect_filled(r, 0.0, bg);
    let x0 = r.left() + 4.0;
    num_cell(
        ui,
        t,
        rc.font,
        Rect::from_min_size(pos2(x0, r.top()), vec2(NUM_W, LH)),
        old,
    );
    num_cell(
        ui,
        t,
        rc.font,
        Rect::from_min_size(pos2(x0 + NUM_W, r.top()), vec2(NUM_W, LH)),
        new,
    );
    let px = x0 + NUM_W * 2.0;
    let sign_font = sign_font(rc, line);
    p.text(
        pos2(px + PREFIX_W / 2.0, r.top() + TEXT_MID),
        egui::Align2::CENTER_CENTER,
        sign,
        sign_font,
        sign_fg,
    );
    let g = rc.content(ui, &line.content, spans, tint);
    let at = pos2(px + PREFIX_W + 4.0, r.top() + TEXT_MID - g.size().y / 2.0);
    let whole = Rect::from_min_max(pos2(at.x, r.top()), r.max);
    rc.pass.borrow_mut().line(p, t, rc.row, None, whole.min, &g);
    p.galley(at, g, t.c.text_primary);
}

/// One side of a split row; `None` is the empty filler.
fn side_cell(
    ui: &mut Ui,
    rc: &RowCx,
    r: Rect,
    line: Option<&DiffLine>,
    spans: &[std::ops::Range<usize>],
    left: bool,
) {
    let t = rc.t;
    let p = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
    let Some(line) = line else {
        p.rect_filled(r, 0.0, t.c.hover_bg_subtle);
        if left {
            let x = r.left() + 4.0 + NUM_W - 0.5;
            p.vline(x, r.y_range(), Stroke::new(1.0, t.c.divider));
        }
        return;
    };
    let (bg, sign_fg, sign, tint) = washes(t, &line.line_type);
    p.rect_filled(r, 0.0, bg);
    // The right cell's padding starts inside its 1pt rule.
    let x0 = r.left() + if left { 4.0 } else { 5.0 };
    let n = if left {
        line.old_line_number
    } else {
        line.new_line_number
    };
    let nr = Rect::from_min_size(pos2(x0, r.top()), vec2(NUM_W, LH));
    if let Some(n) = n {
        p.text(
            pos2(nr.right() - 9.0, r.top() + TEXT_MID),
            egui::Align2::RIGHT_CENTER,
            n.to_string(),
            rc.font.clone(),
            t.c.diff_line_number,
        );
    }
    p.vline(nr.right() - 0.5, r.y_range(), Stroke::new(1.0, t.c.divider));
    let px = x0 + NUM_W;
    p.text(
        pos2(px + PREFIX_W / 2.0, r.top() + TEXT_MID),
        egui::Align2::CENTER_CENTER,
        sign,
        sign_font(rc, line),
        sign_fg,
    );
    let g = rc.content(ui, &line.content, spans, tint);
    // Each side of a split row has its own horizontal overflow. Keep the
    // gutter, sign and opposite side fixed.
    let text_left = px + PREFIX_W + 4.;
    let y = r.top() + TEXT_MID - g.size().y / 2.;
    let rect = Rect::from_min_max(pos2(text_left, r.top()), pos2(r.right() - 4., r.bottom()));
    if !rect.is_positive() {
        return;
    }
    let side = Some((left, r));
    let mark = |p: &egui::Painter, x: f32| {
        let mut pass = rc.pass.borrow_mut();
        pass.line(p, t, rc.row, side, pos2(x, r.top()), &g);
    };
    if g.size().x <= rect.width() {
        mark(&p, text_left);
        p.galley(pos2(text_left, y), g, t.c.text_primary);
        return;
    }
    let mut cell = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(("diff-cell", left, n))
            .max_rect(rect),
    );
    cell.set_clip_rect(cell.clip_rect().intersect(rect));
    ScrollArea::horizontal()
        .min_scrolled_width(1.)
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
        .auto_shrink([false, false])
        .show(&mut cell, |ui| {
            let (line, _) = ui.allocate_exact_size(vec2(g.size().x, rect.height()), Sense::hover());
            mark(ui.painter(), line.left());
            ui.painter()
                .galley(pos2(line.left(), y), g.clone(), t.c.text_primary);
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use claudette::model::diff::FileStatus;

    #[test]
    fn split_scroll_only_moves_the_overflowing_cell() {
        use crate::theme::{self, ThemeRegistry};
        use egui::{Event, MouseWheelSource, MouseWheelUnit, Pos2, TouchPhase};
        let ctx = egui::Context::default();
        let t = ThemeRegistry::load().get(theme::DEFAULT_DARK);
        ctx.set_fonts(theme::fonts::definitions());
        ctx.global_style_mut(|s| theme::visuals::apply(s, &t));
        let mut pane = DiffPane::new(
            1,
            DiffFile {
                path: "file.txt".into(),
                status: FileStatus::Modified,
                additions: None,
                deletions: None,
            },
            DiffSource::Worktree { layer: None },
        );
        let old = "old line ".repeat(18);
        let new = "new line ".repeat(18);
        pane.set_diff(Ok(claudette::diff::parse_unified_diff(
            &format!("@@ -1,2 +1,2 @@\n-{old}\n+{new}\n next\n"),
            "file.txt",
        )
        .into()));
        let mut frame = |events| {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(640., 260.))),
                    events,
                    ..Default::default()
                },
                |ui| table(ui, &t, &mut pane, Mode::Split, None),
            );
            out.textures_delta.clear();
            out
        };
        let find = |out: &egui::FullOutput, word: &str| {
            out.shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) if t.galley.job.text == word => Some(t.pos),
                    _ => None,
                })
                .collect::<Vec<_>>()
        };
        frame(vec![]);
        let before = frame(vec![]);
        let right = find(&before, &new)[0];
        let point = right + vec2(30., 6.);
        frame(vec![Event::PointerMoved(point)]);
        frame(vec![Event::MouseWheel {
            source: MouseWheelSource::Wheel,
            phase: TouchPhase::Move,
            unit: MouseWheelUnit::Point,
            delta: vec2(-115., 0.),
            modifiers: Modifiers::NONE,
        }]);
        let after = frame(vec![]);
        assert!(find(&after, &new)[0].x < right.x - 1.);
        for fixed in [old.as_str(), "next", "1", "2"] {
            let positions = find(&before, fixed);
            assert!(!positions.is_empty());
            assert_eq!(positions, find(&after, fixed));
        }
    }

    #[test]
    fn counts_added_and_removed() {
        let raw = "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@\n-a\n+b\n c\n";
        let fd = claudette::diff::parse_unified_diff(raw, "x");
        assert_eq!(diff_model::churn(&fd), (1, 1));
        let mut pane = DiffPane::new(
            1,
            DiffFile {
                path: "x".into(),
                status: FileStatus::Modified,
                additions: None,
                deletions: None,
            },
            DiffSource::Worktree { layer: None },
        );
        pane.set_diff(Ok(fd.into()));
        let rows = pane.rows(Mode::Unified).unwrap();
        // Hunk banner + three lines (no gap: the hunk starts at line 1).
        assert_eq!(rows.len(), 4);
        let split = pane.rows(Mode::Split).unwrap();
        // -a/+b pair and the context line.
        assert_eq!(split.len(), 3);
    }

    #[test]
    fn staged_and_committed_diffs_cannot_expand() {
        let f = DiffFile {
            path: "x".into(),
            status: FileStatus::Modified,
            additions: None,
            deletions: None,
        };
        let mk = |l| DiffPane::new(1, f.clone(), DiffSource::Worktree { layer: l });
        assert!(mk(None).expandable());
        assert!(mk(Some(Layer::Unstaged)).expandable());
        assert!(!mk(Some(Layer::Staged)).expandable());
        assert!(!mk(Some(Layer::Committed)).expandable());
    }
}
