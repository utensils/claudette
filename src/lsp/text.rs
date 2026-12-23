//! The server's copy of an open file, and positions in it.
//!
//! The editor counts characters. A server counts UTF-16 units unless it
//! agrees on something else.

use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};

/// A version for a text. No two texts have the same one, not even those of a
/// file that was closed and opened again: what is about a version is about that
/// text and no other. Never 0, which some servers send for "I don't know".
pub fn next_version() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// Zero-based line and character.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, Hash)]
pub struct Pos {
    pub line: usize,
    pub col: usize,
}

pub type Span = (Pos, Pos);

/// Sort `list` by up to five numbers, equal ones as they were. All lists
/// share one copy of the sorting code, which is several KB for each type.
pub fn sort<T>(list: &mut Vec<T>, key: impl Fn(&T) -> [usize; 5]) {
    let keys = list.iter().enumerate().map(|(i, x)| (key(x), i));
    let mut keys: Vec<([usize; 5], usize)> = keys.collect();
    keys.sort_unstable();
    let mut from: Vec<Option<T>> = std::mem::take(list).into_iter().map(Some).collect();
    list.extend(keys.into_iter().filter_map(|(_, i)| from[i].take()));
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextEdit {
    pub span: Span,
    pub text: String,
}

/// Lines `start..start + old_len` became `lines`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Splice {
    pub start: usize,
    pub old_len: usize,
    pub lines: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Encoding {
    Utf8,
    #[default]
    Utf16,
    Utf32,
}

impl Encoding {
    pub fn from_name(name: Option<&str>) -> Self {
        match name {
            Some("utf-8") => Self::Utf8,
            Some("utf-32") => Self::Utf32,
            _ => Self::Utf16,
        }
    }

    fn width(self, c: char) -> usize {
        match self {
            Self::Utf8 => c.len_utf8(),
            Self::Utf16 => c.len_utf16(),
            Self::Utf32 => 1,
        }
    }

    /// Units before character `col`.
    pub fn units(self, line: &str, col: usize) -> usize {
        line.chars().take(col).map(|c| self.width(c)).sum()
    }

    /// Characters before unit `at`. Never splits a character, and stops at
    /// the end of the line as the protocol asks.
    pub fn chars(self, line: &str, at: usize) -> usize {
        let mut left = at;
        let whole = |c: &char| match left.checked_sub(self.width(*c)) {
            Some(rest) => {
                left = rest;
                true
            }
            None => false,
        };
        line.chars().take_while(whole).count()
    }
}

/// A text as lines, with positions in one encoding.
#[derive(Debug, Clone, Default)]
pub struct Text {
    pub lines: Vec<String>,
    pub encoding: Encoding,
}

impl Text {
    pub fn new(text: &str, encoding: Encoding) -> Self {
        let line = |l: &str| l.strip_suffix('\r').unwrap_or(l).to_owned();
        Self {
            lines: text.split('\n').map(line).collect(),
            encoding,
        }
    }

    /// A file as the editor loads it, and its line break. One with both kinds
    /// keeps them.
    pub fn of_file(text: &str, encoding: Encoding) -> (Self, &'static str) {
        let breaks = text.matches('\n').count();
        if breaks > 0 && text.matches("\r\n").count() == breaks {
            return (Self::new(text, encoding), "\r\n");
        }
        let lines = text.split('\n').map(str::to_owned).collect();
        (Self { lines, encoding }, "\n")
    }

    fn line(&self, i: usize) -> &str {
        self.lines.get(i).map_or("", String::as_str)
    }

    pub fn position(&self, p: Pos) -> Value {
        json!({
            "line": p.line,
            "character": self.encoding.units(self.line(p.line), p.col),
        })
    }

    pub fn range(&self, (a, b): Span) -> Value {
        json!({ "start": self.position(a), "end": self.position(b) })
    }

    /// Read a position. One past the last line is the end of the text.
    pub fn pos(&self, v: &Value) -> Option<Pos> {
        let n = |key: &str| usize::try_from(v.get(key)?.as_u64()?).ok();
        let line = n("line")?;
        if line >= self.lines.len() {
            let last = self.lines.len().saturating_sub(1);
            return Some(Pos {
                line: last,
                col: self.line(last).chars().count(),
            });
        }
        let col = self.encoding.chars(self.line(line), n("character")?);
        Some(Pos { line, col })
    }

    pub fn span(&self, v: &Value) -> Option<Span> {
        let (a, b) = (self.pos(v.get("start")?)?, self.pos(v.get("end")?)?);
        Some((a, b.max(a)))
    }

    pub fn edit(&self, v: &Value) -> Option<TextEdit> {
        Some(TextEdit {
            span: self.span(v.get("range")?)?,
            text: v.get("newText")?.as_str()?.to_owned(),
        })
    }

    pub fn joined(&self) -> String {
        self.lines.join("\n")
    }

    /// Take an edit and describe it as one content change.
    pub fn splice(&mut self, s: Splice) -> Value {
        let start = s.start.min(self.lines.len());
        let end = (start + s.old_len).min(self.lines.len());
        let end_of = |i: usize| {
            let col = self.line(i).chars().count();
            self.position(Pos { line: i, col })
        };
        let whole = |i: usize| json!({ "line": i, "character": 0 });
        let (from, to, text) = if end < self.lines.len() {
            let text: String = s.lines.iter().flat_map(|l| [l, "\n"]).collect();
            (whole(start), whole(end), text)
        } else if start > 0 {
            // The last line has no line break to replace: take the one before.
            let text: String = s.lines.iter().flat_map(|l| ["\n", l]).collect();
            (end_of(start - 1), end_of(end - 1), text)
        } else {
            (whole(0), end_of(end.saturating_sub(1)), s.lines.join("\n"))
        };
        self.lines.splice(start..end, s.lines);
        if self.lines.is_empty() {
            self.lines.push(String::new());
        }
        json!({ "range": { "start": from, "end": to }, "text": text })
    }

    /// The text after `edits`, which all speak of the text before.
    pub fn edited(&self, mut edits: Vec<TextEdit>, newline: &str) -> String {
        sort(&mut edits, |e| {
            let (a, b) = e.span;
            [a.line, a.col, b.line, b.col, 0]
        });
        let mut out = String::new();
        let mut at = Pos::default();
        for e in edits {
            // The second of two edits that overlap would eat the first.
            if e.span.0 < at {
                continue;
            }
            self.copy(at, e.span.0, newline, &mut out);
            out.push_str(&e.text.replace("\r\n", "\n").replace('\n', newline));
            at = e.span.1;
        }
        let last = self.lines.len().saturating_sub(1);
        let end = Pos {
            line: last,
            col: self.line(last).chars().count(),
        };
        self.copy(at, end, newline, &mut out);
        out
    }

    fn copy(&self, a: Pos, b: Pos, newline: &str, out: &mut String) {
        for i in a.line..=b.line {
            let from = if i == a.line { a.col } else { 0 };
            let to = if i == b.line { b.col } else { usize::MAX };
            out.extend(
                self.line(i)
                    .chars()
                    .skip(from)
                    .take(to.saturating_sub(from)),
            );
            if i < b.line {
                out.push_str(newline);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Apply a content change the way a server does.
    fn apply(text: &str, change: &Value, encoding: Encoding) -> String {
        let doc = Text {
            lines: text.split('\n').map(str::to_owned).collect(),
            encoding,
        };
        let edit = TextEdit {
            span: doc.span(&change["range"]).unwrap(),
            text: change["text"].as_str().unwrap().to_owned(),
        };
        doc.edited(vec![edit], "\n")
    }

    #[test]
    fn units_count_as_the_server_does_and_never_split_a_character() {
        let line = "a🦀é一";
        for (e, all) in [
            (Encoding::Utf8, 10),
            (Encoding::Utf16, 5),
            (Encoding::Utf32, 4),
        ] {
            assert_eq!(e.units(line, 9), all);
            for col in 0..=4 {
                assert_eq!(e.chars(line, e.units(line, col)), col);
            }
            assert_eq!(e.chars(line, 999), 4);
        }
        assert_eq!(Encoding::Utf16.chars(line, 2), 1);
        assert_eq!(Encoding::Utf8.chars(line, 3), 1);
    }

    #[test]
    fn every_splice_reaches_the_server_as_the_same_text() {
        let texts = ["", "one", "a\nb\nc", "🦀x\n\nlast é\n", "\n\n"];
        let new: [&[&str]; 4] = [&[], &["n🦀"], &["p", "q"], &["", ""]];
        for encoding in [Encoding::Utf8, Encoding::Utf16, Encoding::Utf32] {
            for text in texts {
                let count = text.split('\n').count();
                for start in 0..=count {
                    for old_len in 0..=count - start {
                        for lines in new {
                            // An editor always has a line.
                            if old_len == count && lines.is_empty() {
                                continue;
                            }
                            let mut doc = Text::new(text, encoding);
                            let lines = lines.iter().map(|l| l.to_string()).collect();
                            let change = doc.splice(Splice {
                                start,
                                old_len,
                                lines,
                            });
                            assert_eq!(
                                apply(text, &change, encoding),
                                doc.joined(),
                                "{text:?} {start} {old_len}"
                            );
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn edits_apply_together_in_the_old_coordinates() {
        let doc = Text::new("use a;\r\nfn b() {}\r\n", Encoding::Utf16);
        let at = |l, a, b, text: &str| TextEdit {
            span: (Pos { line: l, col: a }, Pos { line: l, col: b }),
            text: text.into(),
        };
        let edits = vec![at(1, 3, 4, "c"), at(0, 0, 0, "use z;\n"), at(1, 3, 4, "d")];
        assert_eq!(
            doc.edited(edits, "\r\n"),
            "use z;\r\nuse a;\r\nfn c() {}\r\n"
        );
    }
}
