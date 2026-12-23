//! Fold by indentation, without a language service.
use super::buffer::{Buffer, Pos, Selection, Splice};
use super::{Doc, Reveal};
use crate::ui::syntax::Lang;

const MOST_LINES: usize = 300_000;

#[derive(Debug, Default)]
pub struct Folds {
    version: Option<u64>,
    /// Header line and last line, by header.
    regions: Vec<(usize, usize)>,
    pub(super) closed: Vec<usize>,
    /// Lines out of sight, first and last, in order.
    pub hidden: Vec<(usize, usize)>,
    /// Bumps when `hidden` changes.
    pub stamp: u64,
}

/// Walk up, and close a region at each line that
/// is indented less than the ones below it.
fn regions(buf: &Buffer, tab: usize, off_side: bool) -> Vec<(usize, usize)> {
    let n = buf.line_count();
    if n > MOST_LINES {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut stack = vec![(-1isize, n)];
    for line in (0..n).rev() {
        let text = buf.line(line);
        let mut indent = 0;
        let mut blank = true;
        for b in text.bytes() {
            match b {
                b' ' => indent += 1,
                b'\t' => indent += tab - indent % tab,
                b'\r' => {}
                _ => {
                    blank = false;
                    break;
                }
            }
        }
        let Some(last) = stack.last_mut() else { break };
        if blank {
            if off_side {
                last.1 = line;
            }
            continue;
        }
        let indent = indent as isize;
        if last.0 > indent {
            while stack.last().is_some_and(|s| s.0 > indent) {
                stack.pop();
            }
            // The first line below that is not part of the block.
            let below = stack.last().map_or(n, |s| s.1);
            if below > line + 1 {
                out.push((line, below - 1));
            }
        }
        match stack.last_mut() {
            Some(s) if s.0 == indent => s.1 = line,
            _ => stack.push((indent, line)),
        }
    }
    out.reverse();
    out
}

impl Folds {
    fn sync(&mut self, buf: &Buffer, version: u64, tab: usize, off_side: bool) {
        if self.version == Some(version) {
            return;
        }
        self.version = Some(version);
        self.regions = regions(buf, tab, off_side);
        self.closed.retain(|h| {
            let i = self.regions.partition_point(|r| r.0 < *h);
            self.regions.get(i).is_some_and(|r| r.0 == *h)
        });
        self.hide();
    }

    /// Close these again, and only these.
    pub(super) fn reclose(&mut self, closed: Vec<usize>) {
        self.closed = closed;
        self.version = None;
    }

    fn hide(&mut self) {
        let mut hidden: Vec<(usize, usize)> = Vec::new();
        for r in &self.closed {
            let Some(end) = self.end(*r) else { continue };
            if hidden.last().is_none_or(|h| h.1 < *r) {
                hidden.push((r + 1, end));
            }
        }
        if hidden != self.hidden {
            self.hidden = hidden;
            self.stamp += 1;
        }
    }

    /// The last line of the region that starts at `line`.
    pub fn end(&self, line: usize) -> Option<usize> {
        let i = self.regions.partition_point(|r| r.0 < line);
        self.regions.get(i).filter(|r| r.0 == line).map(|r| r.1)
    }

    pub fn is_closed(&self, line: usize) -> bool {
        self.closed.binary_search(&line).is_ok()
    }

    fn around(&self, line: usize) -> Option<(usize, usize)> {
        let i = self.hidden.partition_point(|h| h.1 < line);
        self.hidden.get(i).filter(|h| h.0 <= line).copied()
    }

    /// Keep closed headers on their lines through an edit.
    pub fn splice(&mut self, sp: Splice) {
        self.closed.retain_mut(|h| {
            if *h >= sp.start + sp.old_len {
                *h = *h - sp.old_len + sp.new_len;
                true
            } else {
                *h < sp.start + sp.new_len
            }
        });
        self.closed.dedup();
    }
}

impl Doc {
    pub fn sync_folds(&mut self) {
        let off_side = matches!(self.lang, Lang::Python | Lang::Yaml | Lang::Plain);
        let tab = self.indentation.width();
        self.folds.sync(&self.buf, self.version, tab, off_side);
    }

    pub fn hidden(&self, line: usize) -> bool {
        self.folds.around(line).is_some()
    }

    /// The next line down or up that is in sight.
    pub fn visible_from(&self, line: usize, down: bool) -> Option<usize> {
        let line = if down { line + 1 } else { line.checked_sub(1)? };
        let line = match self.folds.around(line) {
            Some((_, last)) if down => last + 1,
            Some((first, _)) => first - 1,
            None => line,
        };
        (line < self.buf.line_count()).then_some(line)
    }

    /// A caret movement that ended out of sight goes to the near edge.
    pub fn skip_fold(&mut self, from: Pos) {
        let head = self.sel.head;
        let Some((first, last)) = self.folds.around(head.line) else {
            return;
        };
        let to = if head > from && last + 1 < self.buf.line_count() {
            Pos::new(last + 1, 0)
        } else {
            Pos::new(first - 1, self.buf.line_chars(first - 1))
        };
        if self.sel.is_empty() {
            self.sel = Selection::caret(to);
        } else {
            self.sel.head = to;
        }
    }

    /// Open whatever hides a caret (Find, Go to Line, undo, an edit).
    pub fn unfold_cursors(&mut self) {
        self.sync_folds();
        if self.folds.hidden.is_empty() {
            return;
        }
        let lines: Vec<usize> = self.all().iter().map(|s| s.head.line).collect();
        let folds = &mut self.folds;
        let regions = std::mem::take(&mut folds.regions);
        folds.closed.retain(|h| {
            let i = regions.partition_point(|r| r.0 < *h);
            !lines
                .iter()
                .any(|l| regions.get(i).is_some_and(|r| r.0 < *l && *l <= r.1))
        });
        folds.regions = regions;
        folds.hide();
    }

    pub fn toggle_fold(&mut self, line: usize) {
        self.sync_folds();
        if self.folds.end(line).is_none() {
            return;
        }
        match self.folds.closed.binary_search(&line) {
            Ok(i) => {
                self.folds.closed.remove(i);
            }
            Err(i) => self.folds.closed.insert(i, line),
        }
        self.folds.hide();
        // Carets inside wait at the end of the header.
        let sels = self.all().into_iter().map(|s| {
            let out = |p: Pos| match self.folds.around(p.line) {
                Some((first, _)) => Pos::new(first - 1, self.buf.line_chars(first - 1)),
                None => p,
            };
            Selection {
                anchor: out(s.anchor),
                head: out(s.head),
            }
        });
        let sels = sels.collect();
        self.select_many(sels);
    }

    /// ⌥⌘[ and ⌥⌘]: the innermost region at each caret that can change.
    pub fn fold(&mut self, close: bool) {
        self.sync_folds();
        for s in self.all() {
            let line = s.head.line;
            let i = self.folds.regions.partition_point(|r| r.0 <= line);
            let found = self.folds.regions[..i]
                .iter()
                .rev()
                .find(|r| r.1 >= line && self.folds.is_closed(r.0) != close);
            if let Some(&(header, _)) = found {
                self.toggle_fold(header);
            }
        }
        self.reveal = Some(Reveal::Caret);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(path: &str, text: &str) -> Doc {
        let mut d = Doc::new("w", path);
        d.load(text);
        d.sync_folds();
        d
    }

    const CODE: &str = "fn a() {\n    if b {\n        c;\n    }\n\n}\nfn d() {}\n";

    #[test]
    fn regions_follow_indentation() {
        let d = doc("a.rs", CODE);
        assert_eq!(d.folds.regions, [(0, 4), (1, 2)]);
        let d = doc("a.py", "if a:\n  b\n\nc");
        assert_eq!(d.folds.regions, [(0, 1)], "blank lines stay outside");
    }

    #[test]
    fn closing_hides_lines_from_the_caret_until_something_needs_them() {
        let mut d = doc("a.rs", CODE);
        d.move_to(Pos::new(2, 3), false);
        d.fold(true);
        assert_eq!(d.folds.hidden, [(2, 2)]);
        assert_eq!(d.sel.head, Pos::new(1, 10));
        d.fold(true);
        assert_eq!(d.folds.hidden, [(1, 4)]);
        assert_eq!(d.visible_from(0, true), Some(5));
        assert_eq!(d.visible_from(5, false), Some(0));
        let end = Pos::new(0, 8);
        d.sel = Selection::caret(d.buf.right(end));
        d.skip_fold(end);
        assert_eq!(d.sel.head, Pos::new(5, 0));
        // An edit above moves the fold along.
        d.move_to(Pos::default(), false);
        d.insert("// x\n", false);
        d.sync_folds();
        assert_eq!(d.folds.hidden, [(2, 5)]);
        d.go_to_line(4, None);
        d.unfold_cursors();
        assert!(d.folds.hidden.is_empty());
    }
}
