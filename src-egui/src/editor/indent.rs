//! Detect indentation once when the buffer loads. Guides and Tab then agree
//! without scanning an entire document on every edit or scroll.
use super::cursors::Change;
use super::{Buffer, Doc, Pos, Selection};
use egui::{Color32, Painter, Rect, pos2};

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Indent {
    Tabs,
    Spaces(usize),
}

fn leading(line: &str) -> (usize, usize) {
    let (mut spaces, mut tabs) = (0, 0);
    for byte in line.bytes().take(2048) {
        match byte {
            b' ' => spaces += 1,
            b'\t' => tabs += 1,
            _ => break,
        }
    }
    (spaces, tabs)
}

impl Indent {
    pub(super) fn detect(buf: &Buffer) -> Self {
        let (mut tabs, mut spaces, mut prev) = (0, 0, 0);
        let mut score = [0; 9];
        for line in buf.lines().iter().take(10_000) {
            let (s, t) = leading(line);
            if s + t == line.len() {
                continue;
            }
            if t > 0 {
                tabs += 1;
                continue;
            }
            if s > 1 {
                spaces += 1;
            }
            if let Some(hits) = score.get_mut(s.abs_diff(prev)) {
                *hits += 1;
            }
            prev = s;
        }
        if tabs > spaces {
            return Self::Tabs;
        }
        // Prefer even stops, and recognize files where some
        // two-space levels happen to be skipped.
        let mut width = 4;
        for step in [2, 4, 6, 8, 3, 5, 7] {
            if score[step] > score[width] {
                width = step;
            }
        }
        if width == 4 && score[2] > 0 && score[2] * 2 >= score[4] {
            width = 2;
        }
        Self::Spaces(width)
    }

    pub(super) fn width(self) -> usize {
        match self {
            Self::Tabs => 4,
            Self::Spaces(n) => n,
        }
    }

    /// For a server: the width, and whether it is made of spaces.
    pub(super) fn size(self) -> (usize, bool) {
        (self.width(), self != Self::Tabs)
    }

    pub(super) fn unit(self) -> &'static str {
        match self {
            Self::Tabs => "\t",
            Self::Spaces(n) => &"        "[..n],
        }
    }

    /// Clip to the visible columns even for deeply indented generated text.
    pub(super) fn guides(self, p: &Painter, line: &str, rect: Rect, cw: f32, color: Color32) {
        let (spaces, tabs) = leading(line);
        let width = self.width();
        let levels = (spaces + tabs * 4).div_ceil(width);
        if levels == 0 {
            return;
        }
        let step = width as f32 * cw;
        let first = ((p.clip_rect().left() - rect.left()) / step)
            .floor()
            .max(0.) as usize;
        let stop = ((p.clip_rect().right() - rect.left()) / step)
            .ceil()
            .max(0.) as usize;
        for i in first..levels.min(stop) {
            let x = rect.left() + i as f32 * step;
            p.rect_filled(
                Rect::from_min_max(pos2(x, rect.top()), pos2(x + 1., rect.bottom())),
                0.,
                color,
            );
        }
    }
}

impl Doc {
    /// Tab and Shift+Tab.
    pub fn indent(&mut self, outdent: bool) {
        let lines = |s: &Selection| s.anchor.line != s.head.line;
        if outdent || self.all().iter().any(lines) {
            self.shift_lines(outdent);
            return;
        }
        let unit = self.indentation.unit();
        self.replace_each(false, |_, s, _| {
            let (a, b) = s.range();
            let columns = if a == b && unit != "\t" {
                a.col % unit.len()
            } else {
                0
            };
            (a, b, unit[columns..].to_owned(), String::new())
        });
    }

    /// ⌘] and ⌘[: every selected line, one step.
    pub fn shift_lines(&mut self, outdent: bool) {
        let unit = self.indentation.unit();
        let mut edits = Vec::new();
        for line in self.blocks().into_iter().flat_map(|(a, b)| a..=b) {
            let start = Pos::new(line, 0);
            if !outdent {
                edits.push(Change::new(start, start, unit));
                continue;
            }
            let text = self.buf.line(line);
            let spaces = text.bytes().take_while(|c| *c == b' ').count();
            let n = match spaces.min(self.indentation.width()) {
                0 => text.starts_with('\t') as usize,
                n => n,
            };
            if n > 0 {
                edits.push(Change::new(start, Pos::new(line, n), ""));
            }
        }
        let sels = self.all();
        self.change(edits, false, |m| {
            sels.into_iter().map(|s| m.sel(s)).collect()
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn indent_follows_loaded_style_and_preserves_the_selection_and_undo() {
        for (unit, style) in [
            ("  ", Indent::Spaces(2)),
            ("   ", Indent::Spaces(3)),
            ("\t", Indent::Tabs),
        ] {
            let mut doc = Doc::new("ws", "palette");
            let sample = format!("top\n{unit}outer\n{unit}{unit}nested\nend");
            doc.load(&sample);
            assert_eq!(doc.indentation, style);
            doc.sel = Selection {
                anchor: Pos::new(1, 0),
                head: Pos::new(3, 0),
            };
            doc.indent(false);
            assert_eq!(doc.buf.line(1), format!("{unit}{unit}outer"));
            assert_eq!(doc.buf.line(3), "end");
            doc.indent(true);
            assert_eq!(doc.text(), sample);
            doc.undo();
            doc.undo();
            assert!(!doc.is_dirty());
        }
    }

    #[test]
    fn indent_uses_next_stop_and_updates_on_reload() {
        let mut doc = Doc::new("ws", "example");
        doc.load("abc");
        doc.sel = Selection::caret(Pos::new(0, 3));
        doc.indent(false);
        assert_eq!(doc.text(), "abc ");
        doc.undo();
        doc.reload_external("top\n  new\nend");
        assert_eq!(doc.indentation, Indent::Spaces(2));
    }
}
