//! The editable text: a vector of lines (no terminators) plus the line
//! ending to write back. Positions are `(line, char column)`, matching
//! egui's `CCursor` character indices, so a line's galley maps 1:1.

/// A caret position: zero-based line and *character* column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, Hash)]
pub struct Pos {
    pub line: usize,
    pub col: usize,
}

impl Pos {
    pub const fn new(line: usize, col: usize) -> Self {
        Self { line, col }
    }
}

/// A selection: `head` is the caret, `anchor` the other end (equal when
/// nothing is selected).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Selection {
    pub anchor: Pos,
    pub head: Pos,
}

impl From<claudette::lsp::Pos> for Pos {
    fn from(p: claudette::lsp::Pos) -> Self {
        Self::new(p.line, p.col)
    }
}

impl From<Pos> for claudette::lsp::Pos {
    fn from(p: Pos) -> Self {
        Self {
            line: p.line,
            col: p.col,
        }
    }
}

impl Selection {
    pub const fn caret(p: Pos) -> Self {
        Self { anchor: p, head: p }
    }

    pub fn is_empty(&self) -> bool {
        self.anchor == self.head
    }

    /// `(start, end)` in document order.
    pub fn range(&self) -> (Pos, Pos) {
        if self.anchor <= self.head {
            (self.anchor, self.head)
        } else {
            (self.head, self.anchor)
        }
    }
}

/// Lines `start..start + old_len` were replaced by `new_len` lines. Caches
/// (tokens, layout) consume these to update only what an edit touched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Splice {
    pub start: usize,
    pub old_len: usize,
    pub new_len: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Buffer {
    lines: Vec<String>,
    /// Immutable, single allocation for the read-only viewer.
    indexed: Option<std::sync::Arc<crate::backend::viewer::LargeText>>,
    bytes: usize,
    longest: usize,
    /// Every line break in the file was `\r\n` when it was read.
    crlf: bool,
}

impl Default for Buffer {
    fn default() -> Self {
        Self {
            lines: vec![String::new()],
            indexed: None,
            bytes: 0,
            longest: 0,
            crlf: false,
        }
    }
}

/// Byte offset of char column `col` in `s` (clamped to the end).
pub fn byte_of(s: &str, col: usize) -> usize {
    if col >= s.len() {
        return s.len();
    }
    s.char_indices().nth(col).map(|(b, _)| b).unwrap_or(s.len())
}

/// Word characters for double-click selection and Alt+arrow movement.
pub fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

impl Buffer {
    pub fn from_text(text: &str) -> Self {
        let breaks = text.matches('\n').count();
        let crlf = breaks > 0 && text.matches("\r\n").count() == breaks;
        let lines: Vec<String> = text
            .split('\n')
            .map(|l| {
                if crlf {
                    l.strip_suffix('\r').unwrap_or(l).to_string()
                } else {
                    l.to_string()
                }
            })
            .collect();
        let longest = lines.iter().map(String::len).max().unwrap_or_default();
        let bytes = lines.iter().map(String::len).sum();
        Self {
            lines,
            crlf,
            indexed: None,
            bytes,
            longest,
        }
    }

    pub fn indexed(text: std::sync::Arc<crate::backend::viewer::LargeText>) -> Self {
        Self {
            lines: Vec::new(),
            crlf: false,
            bytes: text.text.len(),
            longest: 0,
            indexed: Some(text),
        }
    }

    /// Above this threshold keep only the visible rows shaped, even if
    /// a single line occupies the entire buffer.
    pub fn paged(&self) -> bool {
        self.indexed.is_some()
            || self.bytes > 384 * 1024
            || self.line_count() > 16_384
            || self.longest > 4096
    }

    pub fn bytes(&self) -> usize {
        self.bytes
    }

    pub fn read_only(&self) -> bool {
        self.indexed.is_some()
    }

    pub fn to_text(&self) -> String {
        if let Some(i) = &self.indexed {
            return i.text.clone();
        }
        self.lines.join(if self.crlf { "\r\n" } else { "\n" })
    }

    pub fn lines(&self) -> &[String] {
        &self.lines
    }

    pub fn line_count(&self) -> usize {
        self.indexed
            .as_ref()
            .map_or(self.lines.len(), |i| i.rows.len())
    }

    pub fn line(&self, i: usize) -> &str {
        if let Some(b) = &self.indexed {
            return if i < b.rows.len() { b.row(i) } else { "" };
        }
        self.lines.get(i).map(String::as_str).unwrap_or("")
    }

    pub fn line_chars(&self, i: usize) -> usize {
        self.line(i).chars().count()
    }

    pub fn end(&self) -> Pos {
        let last = self.line_count() - 1;
        Pos::new(last, self.line_chars(last))
    }

    pub fn clamp(&self, p: Pos) -> Pos {
        let line = p.line.min(self.line_count() - 1);
        Pos::new(line, p.col.min(self.line_chars(line)))
    }

    /// Text in `[a, b)` (`a <= b`), joined with `\n`.
    pub fn text_range(&self, a: Pos, b: Pos) -> String {
        let (a, b) = (self.clamp(a), self.clamp(b));
        let (a, b) = if a <= b { (a, b) } else { (b, a) };
        if a.line == b.line {
            let l = self.line(a.line);
            return l[byte_of(l, a.col)..byte_of(l, b.col)].to_string();
        }
        let first = self.line(a.line);
        let mut out = first[byte_of(first, a.col)..].to_string();
        for i in a.line + 1..b.line {
            out.push('\n');
            out.push_str(self.line(i));
        }
        out.push('\n');
        let last = self.line(b.line);
        out.push_str(&last[..byte_of(last, b.col)]);
        out
    }

    /// Replace `[a, b)` with `text` (`\n`-separated; `\r\n` is normalized).
    /// Returns the position just after the inserted text and the splice.
    pub fn replace(&mut self, a: Pos, b: Pos, text: &str) -> (Pos, Splice) {
        let (a, b) = (self.clamp(a), self.clamp(b));
        let (a, b) = if a <= b { (a, b) } else { (b, a) };
        assert!(!self.read_only(), "cannot splice immutable file previews");
        let head = {
            let l = self.line(a.line);
            l[..byte_of(l, a.col)].to_string()
        };
        let tail = {
            let l = self.line(b.line);
            l[byte_of(l, b.col)..].to_string()
        };
        let normalized;
        let text = if text.contains('\r') {
            normalized = text.replace("\r\n", "\n").replace('\r', "\n");
            normalized.as_str()
        } else {
            text
        };
        let mut new_lines: Vec<String> = text.split('\n').map(str::to_string).collect();
        let last_idx = new_lines.len() - 1;
        let end_col = if last_idx == 0 {
            a.col + new_lines[0].chars().count()
        } else {
            new_lines[last_idx].chars().count()
        };
        new_lines[0].insert_str(0, &head);
        new_lines[last_idx].push_str(&tail);
        let new_len = new_lines.len();
        let old_len = b.line - a.line + 1;
        self.bytes -= self.lines[a.line..=b.line]
            .iter()
            .map(String::len)
            .sum::<usize>();
        self.bytes += new_lines.iter().map(String::len).sum::<usize>();
        // A conservative upper bound until the next load is fine here.
        self.longest = self
            .longest
            .max(new_lines.iter().map(String::len).max().unwrap_or_default());
        self.lines.splice(a.line..=b.line, new_lines);
        (
            Pos::new(a.line + last_idx, end_col),
            Splice {
                start: a.line,
                old_len,
                new_len,
            },
        )
    }

    /// The position `text` would end at if inserted at `start`.
    pub fn pos_after(start: Pos, text: &str) -> Pos {
        let mut parts = text.split('\n');
        let first = parts.next().unwrap_or("");
        let mut end = Pos::new(start.line, start.col + first.chars().count());
        for p in parts {
            end = Pos::new(end.line + 1, p.chars().count());
        }
        end
    }

    pub fn left(&self, p: Pos) -> Pos {
        if p.col > 0 {
            Pos::new(p.line, p.col - 1)
        } else if p.line > 0 {
            Pos::new(p.line - 1, self.line_chars(p.line - 1))
        } else {
            p
        }
    }

    pub fn right(&self, p: Pos) -> Pos {
        if p.col < self.line_chars(p.line) {
            Pos::new(p.line, p.col + 1)
        } else if p.line + 1 < self.line_count() {
            Pos::new(p.line + 1, 0)
        } else {
            p
        }
    }

    /// Alt+Left: skip whitespace/punctuation, then a word.
    pub fn word_left(&self, p: Pos) -> Pos {
        if p.col == 0 {
            return self.left(p);
        }
        let chars: Vec<char> = self.line(p.line).chars().collect();
        let mut c = p.col;
        while c > 0 && !is_word(chars[c - 1]) {
            c -= 1;
        }
        while c > 0 && is_word(chars[c - 1]) {
            c -= 1;
        }
        Pos::new(p.line, c)
    }

    /// Alt+Right: skip whitespace/punctuation, then a word.
    pub fn word_right(&self, p: Pos) -> Pos {
        let chars: Vec<char> = self.line(p.line).chars().collect();
        if p.col >= chars.len() {
            return self.right(p);
        }
        let mut c = p.col;
        while c < chars.len() && !is_word(chars[c]) {
            c += 1;
        }
        while c < chars.len() && is_word(chars[c]) {
            c += 1;
        }
        Pos::new(p.line, c)
    }

    /// The word (or run of non-word chars) around `p`, for double-click.
    pub fn word_at(&self, p: Pos) -> (Pos, Pos) {
        let chars: Vec<char> = self.line(p.line).chars().collect();
        if chars.is_empty() {
            return (p, p);
        }
        let i = p.col.min(chars.len() - 1);
        let class = |c: char| (is_word(c), c.is_whitespace());
        let k = class(chars[i]);
        let mut s = i;
        while s > 0 && class(chars[s - 1]) == k {
            s -= 1;
        }
        let mut e = i + 1;
        while e < chars.len() && class(chars[e]) == k {
            e += 1;
        }
        (Pos::new(p.line, s), Pos::new(p.line, e))
    }

    /// Leading whitespace of line `i` (for auto-indent on Enter).
    pub fn indent_of(&self, i: usize) -> String {
        self.line(i)
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .collect()
    }

    /// First non-whitespace column (smart Home).
    pub fn first_non_ws(&self, i: usize) -> usize {
        self.line(i)
            .chars()
            .take_while(|c| c.is_whitespace())
            .count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_lf_and_crlf() {
        for text in ["a\nb\n", "a\r\nb\r\n", "", "x", "mixed\r\nends\n"] {
            assert_eq!(Buffer::from_text(text).to_text(), text);
        }
        assert_eq!(Buffer::from_text("a\nb\n").line_count(), 3);
    }

    #[test]
    fn replace_inserts_and_deletes_across_lines() {
        let mut b = Buffer::from_text("hello\nworld");
        let (end, sp) = b.replace(Pos::new(0, 5), Pos::new(0, 5), ", big\nnew");
        assert_eq!(b.to_text(), "hello, big\nnew\nworld");
        assert_eq!(end, Pos::new(1, 3));
        assert_eq!(
            sp,
            Splice {
                start: 0,
                old_len: 1,
                new_len: 2
            }
        );
        let (end, sp) = b.replace(Pos::new(0, 5), Pos::new(2, 0), "");
        assert_eq!(b.to_text(), "helloworld");
        assert_eq!(end, Pos::new(0, 5));
        assert_eq!(sp.old_len, 3);
        assert_eq!(sp.new_len, 1);
    }

    #[test]
    fn multibyte_columns_are_chars() {
        let mut b = Buffer::from_text("héllo wörld");
        assert_eq!(b.line_chars(0), 11);
        b.replace(Pos::new(0, 1), Pos::new(0, 2), "e");
        assert_eq!(b.line(0), "hello wörld");
        assert_eq!(b.text_range(Pos::new(0, 6), Pos::new(0, 11)), "wörld");
        assert_eq!(b.word_right(Pos::new(0, 0)), Pos::new(0, 5));
        assert_eq!(b.word_left(Pos::new(0, 11)), Pos::new(0, 6));
        assert_eq!(b.word_at(Pos::new(0, 8)), (Pos::new(0, 6), Pos::new(0, 11)));
    }

    #[test]
    fn text_range_and_pos_after() {
        let mut b = Buffer::from_text("ab\ncd\nef");
        assert_eq!(b.text_range(Pos::new(0, 1), Pos::new(2, 1)), "b\ncd\ne");
        assert_eq!(b.text_range(Pos::new(2, 1), Pos::new(0, 1)), "b\ncd\ne");
        assert_eq!(b.text_range(Pos::new(0, 2), Pos::new(0, 0)), "ab");
        b.replace(Pos::new(0, 0), Pos::new(0, 2), "x\ry");
        assert_eq!(b.line(0), "x");
        assert_eq!(b.line(1), "y");
        assert_eq!(Buffer::pos_after(Pos::new(3, 2), "x\nyz"), Pos::new(4, 2));
        assert_eq!(Buffer::pos_after(Pos::new(3, 2), "xy"), Pos::new(3, 4));
    }
}
