//! Select and copy text in the diff table. A selection stays on the side it
//! started on, and copies code only: no line numbers or +/− signs.
use super::{DiffPane, LH, Mode, Row, halves};
use crate::theme::ThemeTokens;
use claudette::model::diff::FileDiff;
use egui::{Event, Galley, Id, Key, Painter, Pos2, Rect, Response, Sense, Ui, pos2, vec2};
use std::borrow::Cow;

/// Row and character column.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct At {
    row: usize,
    col: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Selection {
    mode: Mode,
    /// Split view: the old side.
    left: bool,
    anchor: At,
    head: At,
}

impl Selection {
    fn range(&self) -> (At, At) {
        (self.anchor.min(self.head), self.anchor.max(self.head))
    }
}

/// One frame over the visible rows.
#[derive(Default)]
pub struct Pass {
    shown: Option<Selection>,
    pointer: Option<Pos2>,
    hit: Option<(bool, At)>,
}

impl Pass {
    /// Before the rows, so an expandable gap above it still takes clicks.
    pub fn begin(ui: &Ui, pane: &DiffPane, mode: Mode) -> (Self, Response) {
        let clip = ui.clip_rect();
        let id = Id::unique(("diff-select", &pane.path, pane.request));
        let resp = ui.interact(clip, id, Sense::click_and_drag());
        let inside = clip.shrink(1.);
        let pass = Self {
            shown: pane.select.filter(|s| s.mode == mode && s.anchor != s.head),
            pointer: resp.interact_pointer_pos().map(|p| inside.clamp(p)),
            hit: None,
        };
        (pass, resp)
    }

    /// A row without text of its own still ends a drag.
    pub fn row(&mut self, row: usize, r: Rect) {
        if let Some(p) = self.pointer.filter(|p| r.y_range().contains(p.y)) {
            let left = p.x < halves(r).1.left();
            self.hit = Some((left, At { row, col: 0 }));
        }
    }

    /// Tint the selected part of a line, and find the pointer in it.
    pub fn line(
        &mut self,
        p: &Painter,
        t: &ThemeTokens,
        row: usize,
        side: Option<(bool, Rect)>,
        origin: Pos2,
        g: &Galley,
    ) {
        let top = side.map_or(origin.y, |(_, r)| r.top());
        if let Some(at) = self.pointer
            && (top..top + LH).contains(&at.y)
            && side.is_none_or(|(_, r)| r.x_range().contains(at.x))
        {
            let col = g.cursor_from_pos(vec2(at.x - origin.x, 1.)).index.0;
            let left = side.is_some_and(|(left, _)| left);
            self.hit = Some((left, At { row, col }));
        }
        let Some(s) = self.shown else { return };
        let (a, b) = s.range();
        if side.is_some_and(|(left, _)| left != s.left) || row < a.row || row > b.row {
            return;
        }
        let from = if row == a.row { a.col } else { 0 };
        let to = if row == b.row { b.col } else { usize::MAX };
        let mut spans = crate::ui::bidi::spans(g, 0, from, to);
        if row != b.row {
            let end = g.size().x;
            spans.push(egui::Rangef::new(end, end + 5.));
        }
        for x in spans.into_iter().filter(|x| x.max > x.min) {
            let (left, right) = (origin.x + x.min, origin.x + x.max);
            let r = Rect::from_min_max(pos2(left, top), pos2(right, top + LH));
            p.rect_filled(r, 0., t.c.selected_bg);
        }
    }

    pub fn end(self, ui: &Ui, t: &ThemeTokens, pane: &mut DiffPane, resp: &Response, doc: &Doc) {
        let id = resp.id;
        if let Some((side, at)) = self.hit {
            let left = doc.mode == Mode::Split && side;
            let caret = Selection {
                mode: doc.mode,
                left,
                anchor: at,
                head: at,
            };
            let text = || doc.text(at.row, left).unwrap_or_default();
            if resp.triple_clicked() {
                pane.select = Some(Selection {
                    anchor: At {
                        row: at.row,
                        col: 0,
                    },
                    head: At {
                        row: at.row,
                        col: text().chars().count(),
                    },
                    ..caret
                });
            } else if resp.double_clicked() {
                let (a, b) = word(&text(), at.col);
                pane.select = Some(Selection {
                    anchor: At {
                        row: at.row,
                        col: a,
                    },
                    head: At {
                        row: at.row,
                        col: b,
                    },
                    ..caret
                });
            } else if ui.input(|i| i.pointer.primary_pressed()) && resp.contains_pointer() {
                let extend = ui.input(|i| i.modifiers.shift);
                match &mut pane.select {
                    Some(s) if extend && s.mode == doc.mode && s.left == left => s.head = at,
                    _ => pane.select = Some(caret),
                }
            } else if resp.dragged_by(egui::PointerButton::Primary)
                && let Some(s) = pane.select.as_mut().filter(|s| s.mode == doc.mode)
            {
                // Over the other side, follow the row only.
                s.head = if s.left == left || doc.mode == Mode::Unified {
                    at
                } else {
                    let end = if s.left { usize::MAX } else { 0 };
                    At {
                        row: at.row,
                        col: end,
                    }
                };
                if let Some(p) = resp.interact_pointer_pos() {
                    let clip = ui.clip_rect();
                    if p.y < clip.top() + 4. || p.y > clip.bottom() - 4. {
                        let y = clip.clamp(p).y + (p.y - clip.center().y).signum() * LH;
                        let r = Rect::from_min_size(pos2(clip.left(), y - 1.), vec2(1., 2.));
                        ui.scroll_to_rect(r, None);
                    }
                }
            }
            if pane.select != self.shown {
                ui.ctx().request_repaint();
            }
        }
        let some = pane
            .select
            .is_some_and(|s| s.mode == doc.mode && s.anchor != s.head);
        let used = resp.clicked() || resp.dragged();
        ui.memory_mut(|m| {
            if some && used {
                m.request_focus(id);
            } else if !some && m.has_focus(id) {
                m.surrender_focus(id);
            }
        });
        let mut copy = false;
        if some && ui.memory(|m| m.has_focus(id)) {
            copy = ui.input(|i| i.events.iter().any(|e| matches!(e, Event::Copy)));
            if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, Key::A)) {
                let row = doc.rows.len() - 1;
                if let Some(s) = &mut pane.select {
                    s.anchor = At::default();
                    s.head = At {
                        row,
                        col: usize::MAX,
                    };
                }
            }
        }
        if some {
            crate::ui::menu::context(resp, t, |ui| {
                if ui.button(crate::i18n::t("common", "copy")).clicked() {
                    copy = true;
                    ui.close();
                }
            });
        }
        if copy && let Some(s) = pane.select {
            ui.ctx().copy_text(doc.copy(&s));
        }
    }
}

/// The word (or run of other characters) at `col`.
fn word(line: &str, col: usize) -> (usize, usize) {
    let mut buf = crate::editor::buffer::Buffer::from_text("");
    buf.replace(Default::default(), Default::default(), line);
    let (a, b) = buf.word_at(crate::editor::buffer::Pos::new(0, col));
    (a.col, b.col)
}

/// What the rows say.
pub struct Doc<'a> {
    pub mode: Mode,
    pub rows: &'a [Row],
    pub diff: &'a FileDiff,
    pub context: Option<&'a [String]>,
}

impl Doc<'_> {
    fn text(&self, row: usize, left: bool) -> Option<Cow<'_, str>> {
        let line = |h: usize, l: usize| Cow::from(&*self.diff.hunks[h].lines[l].content);
        match self.rows.get(row)? {
            Row::Line { h, l } => Some(line(*h, *l)),
            Row::Pair {
                h,
                left: a,
                right: b,
            } => {
                let l = if left { *a } else { *b };
                l.map(|l| line(*h, l))
            }
            Row::Context { new, .. } => {
                let s = self.context?.get(*new as usize - 1)?;
                Some(Cow::from(s.as_str()))
            }
            Row::Hunk(_) | Row::Gap { .. } => None,
        }
    }

    pub fn copy(&self, s: &Selection) -> String {
        let (a, b) = s.range();
        let mut out = Vec::new();
        for row in a.row..=b.row.min(self.rows.len().saturating_sub(1)) {
            let Some(text) = self.text(row, s.left) else {
                continue;
            };
            let from = if row == a.row { a.col } else { 0 };
            let to = if row == b.row { b.col } else { usize::MAX };
            out.push(
                text.chars()
                    .skip(from)
                    .take(to.saturating_sub(from))
                    .collect::<String>(),
            );
        }
        out.join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::super::table;
    use super::*;
    use crate::backend::DiffSource;
    use crate::ui::testing::Stage;
    use claudette::model::diff::{DiffFile, FileStatus};
    use egui::Modifiers;

    fn pane() -> DiffPane {
        let file = DiffFile {
            path: "a.txt".into(),
            status: FileStatus::Modified,
            additions: None,
            deletions: None,
        };
        let mut pane = DiffPane::new(1, file, DiffSource::Worktree { layer: None });
        let raw = "@@ -1,3 +1,3 @@\n one two\n-old line\n+new line\n last\n";
        pane.set_diff(Ok(claudette::diff::parse_unified_diff(raw, "a.txt").into()));
        pane
    }

    #[test]
    fn dragging_copies_code_without_signs_and_split_keeps_to_one_side() {
        let t = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK);
        for (mode, want) in [
            (Mode::Unified, "two\nold line\nnew line\nla"),
            (Mode::Split, "two\nold line\nla"),
        ] {
            let mut pane = pane();
            let mut stage = Stage::new(900., 300.);
            let mut draw = |ui: &mut Ui| table(ui, &t, &mut pane, mode, None);
            stage.frame(vec![], Modifiers::NONE, &mut draw);
            stage.frame(vec![], Modifiers::NONE, &mut draw);
            let w = (stage.at("one two").width()) / 7.;
            let from = stage.at("one two").left_center() + vec2(w * 4., 0.);
            let to = stage.at("last").left_center() + vec2(w * 2., 0.);
            stage.drag(from, to, Modifiers::NONE, &mut draw);
            stage.frame(vec![Event::Copy], Modifiers::NONE, &mut draw);
            assert_eq!(stage.copied.as_deref(), Some(want), "{mode:?}");
            stage.wait();
            let word = stage.at("last").center();
            stage.click(word, &mut draw);
            stage.click(word, &mut draw);
            stage.frame(vec![Event::Copy], Modifiers::NONE, &mut draw);
            assert_eq!(stage.copied.as_deref(), Some("last"));
        }
    }
}
