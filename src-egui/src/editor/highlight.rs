//! Per-line token cache. Lines are tokenized from the top as far as someone
//! looks ([`Highlight::reach`]), so a long file opens as fast as a short one
//! and the rest follows in idle frames. An edit re-tokenizes only the
//! spliced lines, then keeps going only while the carried tokenizer
//! state differs from what the next line was tokenized with (so closing a
//! block comment re-colours the lines below it, and typing inside a word
//! touches one line).

use std::ops::Range;
use std::sync::Arc;
use std::time::{Duration, Instant};

use super::buffer::Splice;
use crate::ui::syntax::{Lang, LineState, Span, tokenize_line};

/// Fold `s` (in post-`self` coordinates) into the covering splice `acc`.
pub fn compose(acc: Option<Splice>, s: Splice) -> Splice {
    let Some(c) = acc else { return s };
    let (c_start, c_old_end, c_new_end) = (
        c.start as isize,
        (c.start + c.old_len) as isize,
        (c.start + c.new_len) as isize,
    );
    let cur_end = c_new_end.max((s.start + s.old_len) as isize);
    let old_end = cur_end - (c_new_end - c_old_end);
    let start = c_start.min(s.start as isize);
    let new_end = cur_end + s.new_len as isize - s.old_len as isize;
    Splice {
        start: start as usize,
        old_len: (old_end - start).max(0) as usize,
        new_len: (new_end - start).max(0) as usize,
    }
}

/// The first `spans.len()` lines are known.
pub struct Highlight {
    pub lang: Lang,
    /// Tokenizer state at the start of each line.
    starts: Vec<LineState>,
    /// State after each line.
    ends: Vec<LineState>,
    spans: Vec<Arc<[Span]>>,
}

impl Highlight {
    /// Knows nothing yet.
    pub fn new(lang: Lang) -> Self {
        Self {
            lang,
            starts: Vec::new(),
            ends: Vec::new(),
            spans: Vec::new(),
        }
    }

    /// Know at least the first `n` of `lines`.
    pub fn reach(&mut self, lines: &[String], n: usize) {
        let mut st = self.ends.last().copied().unwrap_or_default();
        for l in lines.iter().take(n).skip(self.spans.len()) {
            self.starts.push(st);
            let spans = tokenize_line(l, self.lang, &mut st);
            self.ends.push(st);
            self.spans.push(spans.into());
        }
    }

    /// Know more lines, for as long as `budget`. True once all are known.
    pub fn go_on(&mut self, lines: &[String], budget: Duration) -> bool {
        let started = Instant::now();
        while self.known() < lines.len() {
            if started.elapsed() >= budget {
                return false;
            }
            self.reach(lines, self.known() + 32);
        }
        true
    }

    /// How many lines are known, from the top.
    pub fn known(&self) -> usize {
        self.spans.len()
    }

    pub fn start(&self, line: usize) -> LineState {
        self.starts.get(line).copied().unwrap_or_default()
    }

    pub fn spans(&self, line: usize) -> Arc<[Span]> {
        self.spans
            .get(line)
            .cloned()
            .unwrap_or_else(|| Arc::from(Vec::new()))
    }

    /// Apply a splice (already applied to `lines`). Returns the lines whose
    /// tokens changed, in new coordinates.
    pub fn apply(&mut self, lines: &[String], sp: Splice) -> Range<usize> {
        if sp.start > self.spans.len() {
            return sp.start..sp.start + sp.new_len;
        }
        let start = sp.start;
        let old_end = (sp.start + sp.old_len).min(self.spans.len());
        let new_end = (sp.start + sp.new_len).min(lines.len());
        let mut st = if start == 0 {
            LineState::default()
        } else {
            self.ends[start - 1]
        };
        let mut starts = Vec::with_capacity(new_end - start);
        let mut ends = Vec::with_capacity(new_end - start);
        let mut spans = Vec::with_capacity(new_end - start);
        for l in &lines[start..new_end] {
            starts.push(st);
            spans.push(Arc::from(tokenize_line(l, self.lang, &mut st)));
            ends.push(st);
        }
        self.starts.splice(start..old_end, starts);
        self.ends.splice(start..old_end, ends);
        self.spans.splice(start..old_end, spans);
        // Ripple until the carried state matches what the line had.
        let mut i = new_end;
        while i < lines.len() && i < self.starts.len() && self.starts[i] != st {
            self.starts[i] = st;
            self.spans[i] = Arc::from(tokenize_line(&lines[i], self.lang, &mut st));
            self.ends[i] = st;
            i += 1;
        }
        debug_assert!(self.spans.len() <= lines.len());
        start..i
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::buffer::{Buffer, Pos};
    use crate::ui::syntax::Kind;

    fn kinds(h: &Highlight, line: usize) -> Vec<Kind> {
        h.spans(line).iter().map(|s| s.kind).collect()
    }

    #[test]
    fn composes_sequential_splices() {
        // Replace line 5 with 2 lines, then line 1 with 3 lines.
        let a = Splice {
            start: 5,
            old_len: 1,
            new_len: 2,
        };
        let b = Splice {
            start: 1,
            old_len: 1,
            new_len: 3,
        };
        let c = compose(Some(a), b);
        assert_eq!(
            c,
            Splice {
                start: 1,
                old_len: 5,
                new_len: 8
            }
        );
        let mut buf = Buffer::from_text("0\n1\n2\n3\n4\n5\n6");
        let before = buf.line_count();
        let (_, s1) = buf.replace(Pos::new(5, 0), Pos::new(5, 1), "x\ny");
        let (_, s2) = buf.replace(Pos::new(1, 0), Pos::new(1, 1), "p\nq\nr");
        let c = compose(Some(s1), s2);
        assert_eq!(before - c.old_len + c.new_len, buf.line_count());
    }

    #[test]
    fn edits_ripple_only_while_state_changes() {
        let mut buf = Buffer::from_text("let a = 1;\nlet b = 2;\nlet c = 3;");
        let mut h = Highlight::new(Lang::Rust);
        h.reach(buf.lines(), 3);
        assert_eq!(kinds(&h, 2)[0], Kind::Keyword);
        // Opening a block comment on line 0 re-colours everything below.
        let (_, sp) = buf.replace(Pos::new(0, 0), Pos::new(0, 0), "/* ");
        let changed = h.apply(buf.lines(), sp);
        assert_eq!(changed, 0..3);
        assert!(kinds(&h, 2).iter().all(|k| *k == Kind::Comment));
        // An edit inside line 1 that keeps the state touches only line 1.
        let (_, sp) = buf.replace(Pos::new(0, 0), Pos::new(0, 3), "");
        h.apply(buf.lines(), sp);
        let (_, sp) = buf.replace(Pos::new(1, 4), Pos::new(1, 5), "bb");
        assert_eq!(h.apply(buf.lines(), sp), 1..2);
    }

    /// Whatever was known when, the tokens are those of a file read whole.
    #[test]
    fn a_partly_known_file_ends_up_like_one_read_whole() {
        let text = "fn a() {}\n/* open\nstill\nclosed */ let x = \"s\";\nlet y = 2;\n// end";
        for known in 0..=6 {
            for (from, to, new) in [
                (Pos::new(0, 0), Pos::new(0, 0), "/* "),
                (Pos::new(1, 0), Pos::new(3, 9), ""),
                (Pos::new(2, 0), Pos::new(2, 5), "a\nb */\nc"),
                (Pos::new(4, 0), Pos::new(5, 6), "\"z\""),
                (Pos::new(5, 0), Pos::new(5, 0), "one\ntwo\n"),
            ] {
                let mut buf = Buffer::from_text(text);
                let mut h = Highlight::new(Lang::Rust);
                h.reach(buf.lines(), known);
                let (_, sp) = buf.replace(from, to, new);
                h.apply(buf.lines(), sp);
                assert!(h.go_on(buf.lines(), Duration::MAX));
                let mut whole = Highlight::new(Lang::Rust);
                whole.reach(buf.lines(), usize::MAX);
                assert_eq!(h.known(), buf.line_count());
                for i in 0..buf.line_count() {
                    assert_eq!(kinds(&h, i), kinds(&whole, i), "line {i}, {known} known");
                    assert!(h.start(i) == whole.start(i), "line {i}, {known} known");
                }
            }
        }
    }
}
