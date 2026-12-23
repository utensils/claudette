//! Whole-line commands: comment, move, copy, delete, insert.
use super::buffer::{Pos, Selection, byte_of};
use super::cursors::Change;
use super::{Doc, language};

impl Doc {
    /// The selected lines as separate blocks, in order.
    pub(super) fn blocks(&self) -> Vec<(usize, usize)> {
        let mut out: Vec<(usize, usize)> = Vec::new();
        for s in self.sorted() {
            let (a, b) = s.range();
            let last = if b.col == 0 && b.line > a.line {
                b.line - 1
            } else {
                b.line
            };
            match out.last_mut() {
                Some(prev) if a.line <= prev.1 + 1 => prev.1 = prev.1.max(last),
                _ => out.push((a.line, last)),
            }
        }
        out
    }

    fn eol(&self, line: usize) -> Pos {
        Pos::new(line, self.buf.line_chars(line))
    }

    fn keep(sels: Vec<Selection>) -> impl FnOnce(&super::cursors::Moved) -> Vec<Selection> {
        move |m| sels.into_iter().map(|s| m.sel(s)).collect()
    }

    /// ⌘/
    pub fn toggle_comment(&mut self) {
        let (line, block) = language::comments(self.lang, &self.path);
        let Some(token) = line else {
            if let Some(pair) = block {
                self.comment_lines_as_blocks(pair);
            }
            return;
        };
        let mut edits = Vec::new();
        for (first, last) in self.blocks() {
            let text = |l: usize| self.buf.line(l);
            let blank = (first..=last).all(|l| text(l).trim().is_empty());
            let lines: Vec<usize> = (first..=last)
                .filter(|&l| blank || !text(l).trim().is_empty())
                .collect();
            let remove = !blank
                && lines
                    .iter()
                    .all(|&l| text(l).trim_start().starts_with(token));
            let col = lines.iter().map(|&l| self.buf.first_non_ws(l)).min();
            for l in lines {
                if remove {
                    let at = self.buf.first_non_ws(l);
                    let body = text(l).trim_start();
                    let space = body[token.len()..].starts_with(' ') as usize;
                    let end = Pos::new(l, at + token.chars().count() + space);
                    edits.push(Change::new(Pos::new(l, at), end, ""));
                } else {
                    let at = Pos::new(l, col.unwrap_or(0));
                    edits.push(Change::new(at, at, format!("{token} ")));
                }
            }
        }
        self.history.seal();
        let sels = self.all();
        self.change(edits, false, Self::keep(sels));
    }

    /// Languages with block comments only (HTML, CSS, Markdown).
    fn comment_lines_as_blocks(&mut self, pair: (&str, &str)) {
        let ranges = self.blocks().into_iter().map(|(first, last)| {
            let start = Pos::new(first, self.buf.first_non_ws(first));
            let text = self.buf.line(last);
            let trimmed = text.trim_end().chars().count();
            (start, Pos::new(last, trimmed).max(start))
        });
        let ranges = ranges.collect();
        self.wrap(ranges, pair);
    }

    /// ⇧⌥A
    pub fn toggle_block_comment(&mut self) {
        let (_, Some(pair)) = language::comments(self.lang, &self.path) else {
            return;
        };
        let ranges = self.all().iter().map(Selection::range).collect();
        self.wrap(ranges, pair);
    }

    fn wrap(&mut self, ranges: Vec<(Pos, Pos)>, (open, close): (&str, &str)) {
        let mut edits = Vec::new();
        for (a, b) in ranges {
            let (o, c) = (open.chars().count(), close.chars().count());
            // The markers may be just inside or just outside the range.
            let line = self.buf.line(a.line);
            let before = line[..byte_of(line, a.col)].trim_end();
            let tail = self.buf.line(b.line);
            let after = &tail[byte_of(tail, b.col)..];
            let text = self.buf.text_range(a, b);
            if text.len() >= open.len() + close.len()
                && text.starts_with(open)
                && text.ends_with(close)
            {
                let inner = &text[open.len()..text.len() - close.len()];
                let lead = inner.starts_with(' ') as usize;
                let trail = (inner.len() > 1 && inner.ends_with(' ')) as usize;
                edits.push(Change::new(a, Pos::new(a.line, a.col + o + lead), ""));
                edits.push(Change::new(Pos::new(b.line, b.col - c - trail), b, ""));
            } else if before.ends_with(open) && after.trim_start().starts_with(close) {
                let from = before.chars().count() - o;
                let gap = after.chars().take_while(|c| *c == ' ').count();
                edits.push(Change::new(Pos::new(a.line, from), a, ""));
                edits.push(Change::new(b, Pos::new(b.line, b.col + gap + c), ""));
            } else {
                edits.push(Change::new(a, a, format!("{open} ")));
                edits.push(Change::new(b, b, format!(" {close}")));
            }
        }
        self.history.seal();
        let sels = self.all();
        self.change(edits, false, |m| {
            let caret = |s: &Selection| {
                let (a, b) = s.range();
                // Between the markers, not after them.
                let (a, b) = if a == b {
                    let end = m.at(a, true);
                    let c = Pos::new(end.line, end.col.saturating_sub(close.chars().count() + 1));
                    let c = if end == m.at(a, false) { end } else { c };
                    (c, c)
                } else {
                    (m.at(a, true), m.at(b, false))
                };
                if s.head < s.anchor {
                    Selection { anchor: b, head: a }
                } else {
                    Selection { anchor: a, head: b }
                }
            };
            sels.iter().map(caret).collect()
        });
    }

    /// ⌥↑ and ⌥↓
    pub fn move_lines(&mut self, down: bool) {
        let n = self.buf.line_count();
        let blocks = self.blocks();
        if blocks
            .iter()
            .any(|&(a, b)| if down { b + 1 >= n } else { a == 0 })
        {
            return;
        }
        let mut edits = Vec::new();
        for &(first, last) in &blocks {
            let line = if down { last + 1 } else { first - 1 };
            let text = self.buf.line(line);
            if down {
                let at = Pos::new(first, 0);
                edits.push(Change::new(at, at, format!("{text}\n")));
                edits.push(Change::new(self.eol(last), self.eol(line), ""));
            } else {
                edits.push(Change::new(Pos::new(line, 0), Pos::new(first, 0), ""));
                let at = self.eol(last);
                edits.push(Change::new(at, at, format!("\n{text}")));
            }
        }
        let to = |p: Pos| Pos::new(if down { p.line + 1 } else { p.line - 1 }, p.col);
        let sels = self.all().into_iter().map(|s| Selection {
            anchor: to(s.anchor),
            head: to(s.head),
        });
        let sels = sels.collect();
        self.history.seal();
        self.change(edits, false, |_| sels);
    }

    /// ⇧⌥↑ and ⇧⌥↓
    pub fn copy_lines(&mut self, down: bool) {
        let mut edits = Vec::new();
        let blocks = self.blocks();
        for &(first, last) in &blocks {
            let text = self.buf.text_range(Pos::new(first, 0), self.eol(last));
            let at = self.eol(last);
            edits.push(Change::new(at, at, format!("\n{text}")));
        }
        // The text is the same either way; only the selection differs.
        let to = |p: Pos| {
            let above = |b: &&(usize, usize)| b.1 < p.line;
            let mut add: usize = blocks.iter().filter(above).map(|b| b.1 - b.0 + 1).sum();
            let own = blocks.iter().find(|b| (b.0..=b.1).contains(&p.line));
            let own = own.or_else(|| blocks.iter().find(|b| b.1 + 1 == p.line));
            if let Some(b) = own {
                let n = b.1 - b.0 + 1;
                // Selected up to the start of the line below the block.
                let below = p.line > b.1;
                add = add + if down { n } else { 0 } - if below { n } else { 0 };
            }
            Pos::new(p.line + add, p.col)
        };
        let sels = self.all().into_iter().map(|s| Selection {
            anchor: to(s.anchor),
            head: to(s.head),
        });
        let sels = sels.collect();
        self.history.seal();
        self.change(edits, false, |_| sels);
    }

    /// ⇧⌘K
    pub fn delete_lines(&mut self) {
        let n = self.buf.line_count();
        let mut edits = Vec::new();
        let mut carets = Vec::new();
        let sorted = self.sorted();
        let mut gone = 0;
        for (first, last) in self.blocks() {
            let (a, b) = if last + 1 < n {
                (Pos::new(first, 0), Pos::new(last + 1, 0))
            } else if first > 0 {
                (self.eol(first - 1), self.eol(last))
            } else {
                (Pos::default(), self.eol(last))
            };
            let col = sorted
                .iter()
                .find(|s| s.range().0.line >= first)
                .map_or(0, |s| s.head.col);
            carets.push(Selection::caret(Pos::new(first - gone, col)));
            gone += last - first + 1;
            edits.push(Change::new(a, b, ""));
        }
        self.history.seal();
        self.change(edits, false, |_| carets);
        let sels = self.all().into_iter();
        let sels = sels.map(|s| Selection::caret(self.buf.clamp(s.head)));
        let sels = sels.collect();
        self.select_many(sels);
    }

    /// ⌘Enter and ⇧⌘Enter
    pub fn insert_line(&mut self, below: bool) {
        let at = |s: Selection| {
            let line = s.head.line;
            if below {
                (self.eol(line), Selection::caret(self.eol(line)))
            } else {
                (Pos::new(line, 0), s)
            }
        };
        let sels: Vec<_> = self.all().into_iter().map(|s| at(s).1).collect();
        self.history.seal();
        if below {
            self.select_many(sels);
            self.newline();
            return;
        }
        let mut lines: Vec<_> = sels.iter().map(|s| s.head.line).collect();
        lines.sort_unstable();
        lines.dedup();
        let edits: Vec<_> = lines
            .iter()
            .map(|&l| {
                let at = Pos::new(l, 0);
                Change::new(at, at, format!("{}\n", self.buf.indent_of(l)))
            })
            .collect();
        let carets = lines
            .iter()
            .enumerate()
            .map(|(i, &l)| Selection::caret(Pos::new(l + i, self.buf.indent_of(l).chars().count())))
            .collect();
        self.change(edits, false, |_| carets);
    }

    /// The range Cut removes when nothing is selected.
    pub fn cut_empty(&mut self) {
        self.delete_lines();
        let home = |s: &Selection| Selection::caret(Pos::new(s.head.line, 0));
        let sels = self.all().iter().map(home).collect();
        self.select_many(sels);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(path: &str, text: &str) -> Doc {
        let mut d = Doc::new("w", path);
        d.load(text);
        d
    }

    fn sel(d: &mut Doc, a: (usize, usize), b: (usize, usize)) {
        d.select(Selection {
            anchor: Pos::new(a.0, a.1),
            head: Pos::new(b.0, b.1),
        });
    }

    #[test]
    fn comments_line_up_skip_blank_lines_and_toggle_off() {
        let mut d = doc("a.rs", "    a\n\n  b\nc");
        sel(&mut d, (0, 5), (2, 1));
        d.toggle_comment();
        assert_eq!(d.text(), "  //   a\n\n  // b\nc");
        d.toggle_comment();
        assert_eq!(d.text(), "    a\n\n  b\nc");
        d.undo();
        d.undo();
        assert!(!d.is_dirty());
    }

    #[test]
    fn languages_without_line_comments_wrap_the_line() {
        let mut d = doc("a.css", "  color: red;");
        d.move_to(Pos::new(0, 4), false);
        d.toggle_comment();
        assert_eq!(d.text(), "  /* color: red; */");
        d.toggle_comment();
        assert_eq!(d.text(), "  color: red;");
        let mut d = doc("a.rs", "a b");
        sel(&mut d, (0, 2), (0, 3));
        d.toggle_block_comment();
        assert_eq!(d.text(), "a /* b */");
        d.toggle_block_comment();
        assert_eq!(d.text(), "a b");
        let mut d = doc("a.txt", "plain");
        d.toggle_comment();
        assert!(!d.is_dirty());
    }

    #[test]
    fn moving_and_copying_lines_keeps_the_selection_on_them() {
        let mut d = doc("a.rs", "a\nbb\ncc\nd");
        sel(&mut d, (1, 1), (2, 2));
        d.move_lines(true);
        assert_eq!(d.text(), "a\nd\nbb\ncc");
        assert_eq!(d.selected_text(), "b\ncc");
        d.move_lines(true);
        assert_eq!(d.text(), "a\nd\nbb\ncc", "already last");
        d.move_lines(false);
        d.move_lines(false);
        assert_eq!(d.text(), "bb\ncc\na\nd");
        d.move_to(Pos::new(2, 1), false);
        d.copy_lines(true);
        assert_eq!(d.text(), "bb\ncc\na\na\nd");
        assert_eq!(d.sel.head, Pos::new(3, 1));
        d.copy_lines(false);
        assert_eq!(d.text(), "bb\ncc\na\na\na\nd");
        assert_eq!(d.sel.head, Pos::new(3, 1));
    }

    #[test]
    fn deleting_lines_works_at_both_ends_and_with_several_cursors() {
        let mut d = doc("a.rs", "one\ntwo\nthree\nfour");
        d.select_many(vec![
            Selection::caret(Pos::new(0, 2)),
            Selection::caret(Pos::new(3, 1)),
        ]);
        d.delete_lines();
        assert_eq!(d.text(), "two\nthree");
        assert_eq!(d.sel.head, Pos::new(0, 2));
        d.select_all();
        d.delete_lines();
        assert_eq!(d.text(), "");
        d.undo();
        d.undo();
        assert_eq!(d.text(), "one\ntwo\nthree\nfour");
    }

    #[test]
    fn new_lines_open_above_and_below_with_the_indent() {
        let mut d = doc("a.rs", "    x;\ny");
        d.move_to(Pos::new(0, 1), false);
        d.insert_line(true);
        assert_eq!(d.text(), "    x;\n    \ny");
        d.move_to(Pos::new(0, 6), false);
        d.insert_line(false);
        assert_eq!(d.text(), "    \n    x;\n    \ny");
        assert_eq!(d.sel.head, Pos::new(0, 4));
    }
}
