//! What the caret lights up: its brackets, other copies of its word or of
//! the selection, and web links.
use super::buffer::{Pos, is_word};
use super::{Doc, find};
use std::ops::Range;

/// The marks for one frame.
#[derive(Debug, Default)]
pub struct Marks {
    text: String,
    whole_word: bool,
    pub brackets: Option<(Pos, Pos)>,
}

impl Doc {
    pub fn marks(&mut self) -> Marks {
        let at = Some((self.version, self.sel));
        if self.brackets_for != at {
            let pair = self.sel.is_empty().then(|| self.matching(self.sel.head));
            self.brackets = pair.flatten();
            // The other one may be in lines whose tokens come later.
            let lines = self.buf.line_count();
            let known = self.hl.as_ref().is_none_or(|h| h.known() >= lines);
            self.brackets_for = at.filter(|_| known || self.brackets.is_some());
        }
        let mut out = Marks {
            brackets: self.brackets,
            ..Marks::default()
        };
        let (a, b) = self.sel.range();
        if a == b {
            if self.more.is_empty()
                && let Some((a, b)) = self.word_here(a)
            {
                out.text = self.buf.text_range(a, b);
                out.whole_word = true;
            }
        } else if a.line == b.line && b.col - a.col <= 200 {
            out.text = self.buf.text_range(a, b);
            if out.text.trim().is_empty() {
                out.text.clear();
            }
        }
        out
    }

    /// The link under `p`.
    pub fn link_at(&self, p: Pos) -> Option<String> {
        let line = self.buf.line(p.line);
        links(line)
            .into_iter()
            .find(|r| r.contains(&p.col))
            .map(|r| line.chars().skip(r.start).take(r.len()).collect())
    }
}

impl Marks {
    /// Character ranges in `line` that repeat the word or selection.
    pub fn copies(&self, line: &str) -> Vec<(usize, usize)> {
        if self.text.is_empty() || line.len() > 4096 || line.len() < self.text.len() {
            return Vec::new();
        }
        let mut buf = super::Buffer::default();
        buf.replace(Pos::default(), Pos::default(), line);
        find::find_all_with(&buf, &self.text, self.whole_word, self.whole_word)
            .into_iter()
            .map(|m| (m.start.col, m.end.col))
            .collect()
    }
}

/// Character ranges of the web addresses in a line.
pub fn links(line: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    if line.len() > 4096 || !line.contains("://") {
        return out;
    }
    let mut from = 0;
    while let Some(i) = line[from..].find("http").map(|i| i + from) {
        from = i + 4;
        let rest = &line[i..];
        let Some(body) = ["https://", "http://"]
            .iter()
            .find_map(|s| rest.strip_prefix(s))
        else {
            continue;
        };
        if line[..i].chars().next_back().is_some_and(is_word) {
            continue;
        }
        let ends = |c: char| c.is_whitespace() || c.is_control() || "<>\"'`{}|^".contains(c);
        let mut url = &body[..body.find(ends).unwrap_or(body.len())];
        while let Some(c) = url.chars().next_back() {
            let open = match c {
                ')' => Some('('),
                ']' => Some('['),
                _ => None,
            };
            let count = |c| url.matches(c).count();
            let extra = open.is_some_and(|o| count(o) < count(c));
            if !extra && !".,;:!?*".contains(c) {
                break;
            }
            url = &url[..url.len() - c.len_utf8()];
        }
        if url.is_empty() {
            continue;
        }
        let end = i + rest.len() - body.len() + url.len();
        let start = line[..i].chars().count();
        out.push(start..start + line[i..end].chars().count());
        from = end;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::editor::buffer::Selection;

    #[test]
    fn links_stop_before_punctuation_and_keep_balanced_brackets() {
        let line = "é (see https://a.dev/x_(y)). xhttp://no http:// http://b.c, ok";
        let found: Vec<String> = links(line)
            .into_iter()
            .map(|r| line.chars().skip(r.start).take(r.len()).collect())
            .collect();
        assert_eq!(found, ["https://a.dev/x_(y)", "http://b.c"]);
        let mut d = Doc::new("w", "a.md");
        d.load("go to https://a.dev now");
        assert_eq!(d.link_at(Pos::new(0, 9)).as_deref(), Some("https://a.dev"));
        assert_eq!(d.link_at(Pos::new(0, 2)), None);
    }

    #[test]
    fn the_word_at_the_caret_and_selected_text_light_up_their_copies() {
        let mut d = Doc::new("w", "a.rs");
        d.load("foo food foo Foo");
        d.move_to(Pos::new(0, 3), false);
        assert_eq!(d.marks().copies("foo food foo Foo"), [(0, 3), (9, 12)]);
        d.select(Selection {
            anchor: Pos::new(0, 0),
            head: Pos::new(0, 3),
        });
        assert_eq!(d.marks().copies("foo food Foo").len(), 3);
        d.select(Selection {
            anchor: Pos::new(0, 3),
            head: Pos::new(0, 4),
        });
        assert!(d.marks().copies("foo food").is_empty(), "only a space");
    }
}
