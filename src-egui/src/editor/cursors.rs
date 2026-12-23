//! Several cursors, and edits made at all of them as one undo step.
//! `Doc::sel` is the first cursor; the others live in `Doc::more`.
use super::buffer::{Buffer, Pos, Selection, is_word};
use super::history::Record;
use super::{Doc, Reveal, find};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Cursor {
    pub sel: Selection,
    /// Sticky x for Up and Down.
    pub x: Option<f32>,
}

/// `[start, end)` becomes `text`.
#[derive(Debug, Clone)]
pub struct Change {
    pub start: Pos,
    pub end: Pos,
    pub text: String,
}

impl Change {
    pub fn new(start: Pos, end: Pos, text: impl Into<String>) -> Self {
        let text = text.into();
        Self { start, end, text }
    }
}

/// Where old positions are after a set of changes.
#[derive(Debug, Default)]
pub struct Moved(Vec<(Pos, Pos, Pos, Pos)>);

impl Moved {
    /// A position inside a change goes to the end of its text, or the start.
    pub fn at(&self, p: Pos, after: bool) -> Pos {
        let i = self.0.partition_point(|c| c.0 <= p);
        let Some(&(_, end, start, new_end)) = self.0[..i].last() else {
            return p;
        };
        if p < end || p == end && !after {
            return if after { new_end } else { start };
        }
        if p.line == end.line {
            Pos::new(new_end.line, new_end.col + p.col - end.col)
        } else {
            Pos::new(p.line - end.line + new_end.line, p.col)
        }
    }

    pub fn sel(&self, s: Selection) -> Selection {
        Selection {
            anchor: self.at(s.anchor, true),
            head: self.at(s.head, true),
        }
    }
}

fn merged(sels: Vec<Selection>) -> Vec<Selection> {
    let Some(&first) = sels.first() else {
        return sels;
    };
    if sels.len() == 1 {
        return sels;
    }
    let mut sorted = sels;
    sorted.sort_by_key(|s| s.range());
    let mut out: Vec<(Selection, bool)> = Vec::with_capacity(sorted.len());
    for s in sorted {
        let main = s == first;
        if let Some((last, is_main)) = out.last_mut() {
            let ((a, b), (c, d)) = (last.range(), s.range());
            if c < b || c == b && (a == b || c == d) {
                let keep = if main || last.is_empty() { s } else { *last };
                let end = b.max(d);
                *last = if keep.head < keep.anchor {
                    Selection {
                        anchor: end,
                        head: a,
                    }
                } else {
                    Selection {
                        anchor: a,
                        head: end,
                    }
                };
                *is_main |= main;
                continue;
            }
        }
        out.push((s, main));
    }
    let at = out.iter().position(|(_, main)| *main).unwrap_or(0);
    let (head, _) = out.remove(at);
    std::iter::once(head)
        .chain(out.into_iter().map(|(s, _)| s))
        .collect()
}

impl Doc {
    /// Every selection, the first cursor's first.
    pub fn all(&self) -> Vec<Selection> {
        std::iter::once(self.sel)
            .chain(self.more.iter().map(|c| c.sel))
            .collect()
    }

    /// Every selection in document order.
    pub fn sorted(&self) -> Vec<Selection> {
        let mut all = self.all();
        all.sort_by_key(|s| s.range());
        all
    }

    pub fn select(&mut self, sel: Selection) {
        self.sel = sel;
        self.more.clear();
    }

    /// Overlapping selections become one.
    pub fn select_many(&mut self, sels: Vec<Selection>) {
        let sels = merged(sels);
        if let Some((&first, rest)) = sels.split_first() {
            self.sel = first;
            self.more = rest.iter().map(|&sel| Cursor { sel, x: None }).collect();
        }
    }

    /// Run a caret movement for each cursor.
    pub fn each(&mut self, mut f: impl FnMut(&mut Doc)) {
        let more = std::mem::take(&mut self.more);
        f(self);
        if more.is_empty() {
            return;
        }
        let first = (self.sel, self.desired_x);
        let mut out = Vec::with_capacity(more.len());
        for c in more {
            (self.sel, self.desired_x) = (c.sel, c.x);
            f(self);
            let (sel, x) = (self.sel, self.desired_x);
            out.push(Cursor { sel, x });
        }
        (self.sel, self.desired_x) = first;
        let sels: Vec<_> = std::iter::once(first.0)
            .chain(out.iter().map(|c| c.sel))
            .collect();
        if merged(sels.clone()).len() == sels.len() {
            self.more = out;
        } else {
            self.select_many(sels);
        }
    }

    /// Make changes (in current coordinates) as one undo step, then place
    /// the cursors. Overlapping changes are clipped.
    pub fn change(
        &mut self,
        mut edits: Vec<Change>,
        typing: bool,
        place: impl FnOnce(&Moved) -> Vec<Selection>,
    ) {
        if self.buf.read_only() || edits.is_empty() {
            return;
        }
        edits.sort_by_key(|c| (c.start, c.end));
        let mut moved = Moved::default();
        let mut end = Pos::default();
        for c in &mut edits {
            c.start = self.buf.clamp(c.start).max(end);
            c.end = self.buf.clamp(c.end).max(c.start);
            end = c.end;
            if c.text.contains('\r') {
                c.text = c.text.replace("\r\n", "\n").replace('\r', "\n");
            }
            let start = moved.at(c.start, true);
            let new_end = Buffer::pos_after(start, &c.text);
            moved.0.push((c.start, c.end, start, new_end));
        }
        let after = merged(place(&moved));
        let folded = self.folds.closed.iter();
        let folded = folded.map(|&l| moved.at(Pos::new(l, self.buf.first_non_ws(l)), true).line);
        let folded: Vec<usize> = folded.collect();
        // By character, where a splice only knows lines.
        let problems = std::mem::take(&mut self.problems.list);
        let mut records = Vec::with_capacity(edits.len());
        // Last first, so the positions of the others stay true.
        for c in edits.into_iter().rev() {
            let removed = self.buf.text_range(c.start, c.end);
            let (_, sp) = self.buf.replace(c.start, c.end, &c.text);
            self.note_splice(sp);
            records.push(Record {
                start: c.start,
                removed,
                inserted: c.text,
            });
        }
        self.folds.closed = folded;
        self.folds.closed.dedup();
        let before = self.all();
        let first = after.first().copied().unwrap_or(before[0]);
        self.content_id = self
            .history
            .push(records, before[0], first, self.content_id, typing);
        self.history
            .others(&before[1..], after.get(1..).unwrap_or_default());
        self.closers.retain_mut(|(open, close)| {
            let same = |p: Pos| !moved.0.iter().any(|c| c.0 <= p && p < c.1);
            let keep = same(*open) && same(*close);
            (*open, *close) = (moved.at(*open, true), moved.at(*close, true));
            keep
        });
        self.problems.list = problems;
        self.problems.moved(&moved);
        self.intel.moved(&moved);
        if let Some((a, b)) = self.find.as_mut().and_then(|f| f.scope.as_mut()) {
            (*a, *b) = (moved.at(*a, false), moved.at(*b, true));
        }
        self.select_many(after);
        self.desired_x = None;
        self.reveal = Some(Reveal::Caret);
    }

    /// Replace a range at each cursor with two pieces of text and leave the
    /// caret between them. `f` also gets the cursor's place in the document.
    pub fn replace_each(
        &mut self,
        typing: bool,
        mut f: impl FnMut(&Doc, Selection, usize) -> (Pos, Pos, String, String),
    ) {
        let sels = self.all();
        let order = self.sorted();
        let mut places = Vec::with_capacity(sels.len());
        let edits: Vec<_> = sels
            .iter()
            .map(|s| {
                let i = order.iter().position(|o| o == s).unwrap_or(0);
                let (a, b, lead, tail) = f(self, *s, i);
                let text = format!("{lead}{tail}");
                places.push((a, lead));
                Change::new(a, b, text)
            })
            .collect();
        self.change(edits, typing, |m| {
            places
                .iter()
                .map(|(a, lead)| Selection::caret(Buffer::pos_after(m.at(*a, false), lead)))
                .collect()
        });
    }

    /// What Copy takes, and whether it was whole lines.
    pub fn copy_text(&self) -> String {
        let all = self.sorted();
        if all.iter().all(Selection::is_empty) {
            let mut lines: Vec<_> = all.iter().map(|s| s.head.line).collect();
            lines.dedup();
            return lines
                .into_iter()
                .map(|l| format!("{}\n", self.buf.line(l)))
                .collect();
        }
        all.iter()
            .filter(|s| !s.is_empty())
            .map(|s| self.buf.text_range(s.range().0, s.range().1))
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn paste(&mut self, text: &str) {
        self.history.seal();
        let text = text.replace("\r\n", "\n");
        let lines: Vec<&str> = text
            .strip_suffix('\n')
            .unwrap_or(&text)
            .split('\n')
            .collect();
        // As many lines as cursors: one each.
        let spread = !self.more.is_empty() && lines.len() == self.more.len() + 1;
        self.replace_each(false, |_, s, i| {
            let (a, b) = s.range();
            let text = if spread { lines[i] } else { &text };
            (a, b, text.to_owned(), String::new())
        });
        self.history.seal();
    }

    /// ⌥-click: another cursor, or one fewer when there is one here.
    pub fn toggle_cursor(&mut self, p: Pos) {
        let p = self.buf.clamp(p);
        let mut all = self.all();
        if all.len() > 1
            && let Some(i) = all.iter().position(|s| *s == Selection::caret(p))
        {
            all.remove(i);
        } else {
            all.push(Selection::caret(p));
        }
        self.history.seal();
        self.select_many(all);
    }

    /// The word a caret touches.
    pub fn word_here(&self, p: Pos) -> Option<(Pos, Pos)> {
        let line = self.buf.line(p.line);
        let at = super::buffer::byte_of(line, p.col);
        let len = |n: Option<usize>| n.unwrap_or(0);
        let before = len(Some(
            line[..at].chars().rev().take_while(|c| is_word(*c)).count(),
        ));
        let after = line[at..].chars().take_while(|c| is_word(*c)).count();
        (before + after > 0).then(|| {
            (
                Pos::new(p.line, p.col - before),
                Pos::new(p.line, p.col + after),
            )
        })
    }

    fn occurrences(&self) -> Vec<find::Match> {
        let text = self.selected_text();
        let exact = self.occurrence.as_ref() == Some(&text);
        find::find_all_with(&self.buf, &text, exact, exact)
    }

    /// Turn bare carets into the words they touch.
    fn expand_words(&mut self) -> bool {
        if self.all().iter().any(|s| !s.is_empty()) {
            return false;
        }
        let words = self.all().into_iter().map(|s| {
            let (anchor, head) = self.word_here(s.head).unwrap_or((s.head, s.head));
            Selection { anchor, head }
        });
        let words = words.collect();
        self.select_many(words);
        self.occurrence = Some(self.selected_text()).filter(|w| !w.is_empty());
        true
    }

    /// ⌘D: select the word, then its next occurrence.
    pub fn add_next_occurrence(&mut self) {
        self.history.seal();
        if self.expand_words() || self.selected_text().contains('\n') {
            return;
        }
        let all = self.all();
        let last = all.last().map_or(self.sel, |s| *s).range().1;
        let found = self.occurrences();
        let from = found.partition_point(|m| m.start < last);
        let taken = |m: &&find::Match| !all.iter().any(|s| s.range() == (m.start, m.end));
        let next = found[from..].iter().chain(&found[..from]).find(taken);
        if let Some(&find::Match { start, end }) = next {
            let sel = Selection {
                anchor: start,
                head: end,
            };
            self.more.push(Cursor { sel, x: None });
            self.reveal = Some(Reveal::Show(start.line));
        }
    }

    /// ⇧⌘L and Change All Occurrences.
    pub fn select_all_occurrences(&mut self) {
        self.history.seal();
        self.expand_words();
        let (a, b) = self.sel.range();
        if a == b || a.line != b.line {
            return;
        }
        let mut sels = vec![Selection { anchor: a, head: b }];
        let more = self.occurrences();
        sels.extend(more.iter().filter(|m| m.start != a).map(|m| Selection {
            anchor: m.start,
            head: m.end,
        }));
        self.select_many(sels);
    }

    /// ⇧⌥I: a caret at the end of every selected line.
    pub fn carets_at_line_ends(&mut self) {
        let mut carets = Vec::new();
        for s in self.all().iter().filter(|s| !s.is_empty()) {
            let (a, b) = s.range();
            for line in a.line..=b.line {
                let end = Pos::new(line, self.buf.line_chars(line));
                if line < b.line || b.col > 0 {
                    carets.push(Selection::caret(if line == b.line { b } else { end }));
                }
            }
        }
        if !carets.is_empty() {
            self.history.seal();
            self.select_many(carets);
        }
    }

    /// ⇧⌥-drag: the same columns on each line between two points.
    pub fn select_columns(&mut self, from: Pos, to: Pos) {
        let lines: Vec<usize> = if from.line <= to.line {
            (from.line..=to.line).collect()
        } else {
            (to.line..=from.line).rev().collect()
        };
        let mut sels: Vec<_> = lines
            .into_iter()
            .filter(|l| !self.hidden(*l))
            .filter_map(|line| {
                let n = self.buf.line_chars(line);
                (n >= from.col.min(to.col)).then(|| Selection {
                    anchor: Pos::new(line, from.col.min(n)),
                    head: Pos::new(line, to.col.min(n)),
                })
            })
            .collect();
        if sels.iter().any(|s| !s.is_empty()) {
            sels.retain(|s| !s.is_empty());
        }
        if sels.is_empty() {
            sels.push(Selection::caret(self.buf.clamp(to)));
        }
        self.history.seal();
        self.select_many(sels);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(text: &str) -> Doc {
        let mut d = Doc::new("w", "a.rs");
        d.load(text);
        d
    }

    fn carets(d: &mut Doc, at: &[(usize, usize)]) {
        d.select_many(
            at.iter()
                .map(|&(l, c)| Selection::caret(Pos::new(l, c)))
                .collect(),
        );
    }

    #[test]
    fn typing_at_several_cursors_is_one_undo_step() {
        let mut d = doc("ab ab\nab");
        carets(&mut d, &[(0, 2), (0, 5), (1, 2)]);
        for c in ["x", "y"] {
            d.insert(c, true);
        }
        assert_eq!(d.text(), "abxy abxy\nabxy");
        d.delete(false, false, false);
        assert_eq!(d.text(), "abx abx\nabx");
        d.undo();
        d.undo();
        assert_eq!(d.text(), "ab ab\nab");
        assert_eq!(d.all().len(), 3);
        d.redo();
        assert_eq!(d.text(), "abxy abxy\nabxy");
        assert_eq!(d.more[1].sel.head, Pos::new(1, 4));
    }

    #[test]
    fn adding_occurrences_takes_whole_words_first_then_wraps() {
        let mut d = doc("one foo\nfoobar foo\nfoo");
        d.move_to(Pos::new(1, 8), false);
        d.add_next_occurrence();
        assert_eq!(d.selected_text(), "foo");
        assert!(d.more.is_empty());
        for _ in 0..4 {
            d.add_next_occurrence();
        }
        assert_eq!(d.all().len(), 3, "not the start of foobar");
        d.insert("z", true);
        assert_eq!(d.text(), "one z\nfoobar z\nz");
        // Text that was selected by hand matches anywhere.
        let mut d = doc("Foo foobar");
        d.select(Selection {
            anchor: Pos::new(0, 0),
            head: Pos::new(0, 3),
        });
        d.select_all_occurrences();
        assert_eq!(d.all().len(), 2);
    }

    #[test]
    fn meeting_cursors_become_one_and_columns_skip_short_lines() {
        let mut d = doc("abc\n\nabcdef");
        carets(&mut d, &[(0, 1), (0, 2)]);
        d.each(|d| d.move_to(Pos::default(), false));
        assert!(d.more.is_empty());
        d.select_columns(Pos::new(0, 1), Pos::new(2, 5));
        let got: Vec<_> = d.sorted().iter().map(|s| s.range()).collect();
        assert_eq!(
            got,
            [
                (Pos::new(0, 1), Pos::new(0, 3)),
                (Pos::new(2, 1), Pos::new(2, 5))
            ]
        );
        assert_eq!(d.copy_text(), "bc\nbcde");
    }

    #[test]
    fn paste_gives_each_cursor_its_line() {
        let mut d = doc("a\nb");
        carets(&mut d, &[(1, 1), (0, 1)]);
        d.paste("1\n2");
        assert_eq!(d.text(), "a1\nb2");
        d.paste("x");
        assert_eq!(d.text(), "a1x\nb2x");
    }
}
