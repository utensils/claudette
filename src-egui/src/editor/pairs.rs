//! Typing with brackets, quotes and indentation: closing pairs, typing over
//! them, Enter inside them, and matching them.
use super::buffer::{Pos, Selection, byte_of, is_word};
use super::cursors::Change;
use super::{Doc, language};
use crate::ui::syntax::{Kind, Lang, tokenize_line};

const OPEN: &str = "{[(";

fn counterpart(c: char) -> Option<char> {
    let all = "{}[]()";
    let i = all.find(c)?;
    all[i ^ 1..].chars().next()
}

impl Doc {
    fn char_at(&self, p: Pos) -> Option<char> {
        let line = self.buf.line(p.line);
        line[byte_of(line, p.col)..].chars().next()
    }

    pub(super) fn before(&self, p: Pos) -> &str {
        let line = self.buf.line(p.line);
        &line[..byte_of(line, p.col)]
    }

    /// In a string or a comment, for a character typed at `p`.
    fn context(&self, p: Pos) -> (bool, bool) {
        let line = self.buf.line(p.line);
        if line.len() > 4096 {
            return (false, false);
        }
        let at = byte_of(line, p.col);
        let probe = format!("{}x{}", &line[..at], &line[at..]);
        let mut state = self
            .hl
            .as_ref()
            .map(|h| h.start(p.line))
            .unwrap_or_default();
        let kind = tokenize_line(&probe, self.lang, &mut state)
            .iter()
            .find(|s| s.start <= at && at < s.end)
            .map(|s| s.kind);
        (kind == Some(Kind::String), kind == Some(Kind::Comment))
    }

    pub(super) fn in_code(&self, p: Pos) -> bool {
        self.context(p) == (false, false)
    }

    /// What closes `c` when it is typed at `p`.
    fn closes(&self, c: char, p: Pos) -> Option<char> {
        let close = language::closer(self.lang, c)?;
        let next = self.char_at(p);
        if next.is_some_and(|n| !n.is_whitespace() && !";:.,=}])>".contains(n)) {
            return None;
        }
        let quote = c == close;
        if quote && c != '`' && self.before(p).chars().next_back().is_some_and(is_word) {
            return None;
        }
        if quote && !language::quotes_anywhere(self.lang) || self.lang == Lang::Css {
            let (string, comment) = self.context(p);
            if string || comment && (c != '"' || self.lang == Lang::Css) {
                return None;
            }
        }
        Some(close)
    }

    /// A typed character, with everything it brings along.
    pub fn type_text(&mut self, text: &str) {
        let mut chars = text.chars();
        let (Some(c), None) = (chars.next(), chars.next()) else {
            self.insert(text, true);
            return;
        };
        self.prune_closers();
        // A bracket or quote replaces a placeholder instead of going around.
        if language::surround(self.lang, c).is_some() && self.on_placeholder() {
            self.insert("", false);
        }
        let all = self.all();
        if all.iter().all(|s| !s.is_empty()) {
            let blank = |s: &Selection| {
                let (a, b) = s.range();
                self.buf.text_range(a, b).trim().is_empty()
            };
            if let Some(close) = language::surround(self.lang, c)
                && !all.iter().any(blank)
            {
                self.surround(c, close);
            } else {
                self.insert(text, false);
            }
            return;
        }
        if all.iter().any(|s| !s.is_empty()) {
            self.insert(text, true);
            return;
        }
        let over = |s: &Selection| {
            self.char_at(s.head) == Some(c)
                && self.closers.iter().any(|(_, close)| *close == s.head)
                && !(c == '"' && self.before(s.head).ends_with('\\'))
        };
        if all.iter().all(over) {
            self.each(|d| {
                let p = d.sel.head;
                d.sel = Selection::caret(Pos::new(p.line, p.col + 1));
            });
            self.reveal = Some(super::Reveal::Caret);
            return;
        }
        if c == '*'
            && self.lang == Lang::TypeScript
            && all
                .iter()
                .all(|s| self.before(s.head).ends_with("/*") && self.char_at(s.head).is_none())
        {
            self.replace_each(false, |_, s, _| (s.head, s.head, "*".into(), " */".into()));
            return;
        }
        let close = self.closes(c, self.sel.head);
        if let Some(close) = close
            && all.iter().all(|s| self.closes(c, s.head) == Some(close))
        {
            self.replace_each(false, |_, s, _| (s.head, s.head, c.into(), close.into()));
            let made = self.all();
            self.closers
                .extend(made.iter().map(|s| (self.buf.left(s.head), s.head)));
            return;
        }
        if matches!(c, '}' | ']' | ')') && all.iter().all(|s| self.electric(c, s.head).is_some()) {
            self.replace_each(false, |d, s, _| {
                let mut text = d.electric(c, s.head).unwrap_or_default();
                text.push(c);
                (Pos::new(s.head.line, 0), s.head, text, String::new())
            });
            return;
        }
        self.insert(text, true);
    }

    /// The indentation for a bracket that closes a block on its own line.
    fn electric(&self, c: char, p: Pos) -> Option<String> {
        let before = self.before(p);
        if before.is_empty() || !before.trim().is_empty() || self.context(p) != (false, false) {
            return None;
        }
        let open = self.scan(p, c, false)?;
        let indent = self.buf.indent_of(open.line);
        (open.line < p.line && indent != before).then_some(indent)
    }

    fn surround(&mut self, open: char, close: char) {
        let all = self.all();
        let edits = all.iter().flat_map(|s| {
            let (a, b) = s.range();
            [Change::new(a, a, open), Change::new(b, b, close)]
        });
        let edits = edits.collect();
        self.change(edits, false, |m| {
            all.iter()
                .map(|s| {
                    let (a, b) = s.range();
                    let (a, b) = (m.at(a, true), m.at(b, false));
                    if s.head < s.anchor {
                        Selection { anchor: b, head: a }
                    } else {
                        Selection { anchor: a, head: b }
                    }
                })
                .collect()
        });
    }

    /// Forget closers whose pair no caret is inside any more.
    pub(super) fn prune_closers(&mut self) {
        if self.closers.is_empty() {
            return;
        }
        let heads: Vec<Pos> = self.all().iter().map(|s| s.head).collect();
        self.closers
            .retain(|(open, close)| heads.iter().any(|h| open < h && h <= close));
    }

    /// Enter: keep the indentation, open brackets up, continue comments.
    pub fn newline(&mut self) {
        let unit = self.indentation.unit();
        self.replace_each(false, |d, s, _| {
            let (a, mut b) = s.range();
            let before = d.before(a);
            let line = d.buf.line(b.line);
            let after = &line[byte_of(line, b.col)..];
            let rest = after.trim_start();
            let indent: String = d.buf.indent_of(a.line).chars().take(a.col).collect();
            let body = before.trim();
            if d.lang == Lang::TypeScript && !indent.contains("*") {
                let open = body.starts_with("/**") && !body.contains("*/");
                if open && rest.trim_end() == "*/" {
                    b.col += after.len() - rest.len();
                    return (a, b, format!("\n{indent} * "), format!("\n{indent} "));
                }
                let inside = body.starts_with('*') && !body.contains("*/") && indent.ends_with(' ');
                if open || inside && (body == "*" || body.starts_with("* ")) {
                    let star = if open { " * " } else { "* " };
                    return (a, b, format!("\n{indent}{star}"), String::new());
                }
                if body == "*/" && indent.ends_with(' ') {
                    let outer = &indent[..indent.len() - 1];
                    return (a, b, format!("\n{outer}"), String::new());
                }
            }
            let open = body.chars().next_back().filter(|c| OPEN.contains(*c));
            let close = open.and_then(counterpart);
            let block = language::opens_block(d.lang, before);
            if close.is_some_and(|c| rest.starts_with(c)) || block && rest.starts_with("</") {
                b.col += after.chars().count() - rest.chars().count();
                return (a, b, format!("\n{indent}{unit}"), format!("\n{indent}"));
            }
            let deeper = if open.is_some() || block { unit } else { "" };
            (a, b, format!("\n{indent}{deeper}"), String::new())
        });
    }

    /// Backspace (`word`: Alt, `line`: Cmd) or forward Delete.
    pub fn delete(&mut self, forward: bool, word: bool, line: bool) {
        self.prune_closers();
        let range = |d: &Doc, s: Selection| {
            if !s.is_empty() {
                return s.range();
            }
            let p = s.head;
            let q = match (forward, word, line) {
                (false, _, true) => Pos::new(p.line, 0),
                (false, true, _) => d.buf.word_left(p),
                (false, ..) => {
                    if d.closers
                        .iter()
                        .any(|&(o, c)| c == p && d.buf.right(o) == c)
                    {
                        return (d.buf.left(p), d.buf.right(p));
                    }
                    let width = d.indentation.width();
                    if p.col > 0 && d.before(p).bytes().all(|b| b == b' ') {
                        Pos::new(p.line, (p.col - 1) / width * width)
                    } else {
                        d.buf.left(p)
                    }
                }
                (true, _, true) => Pos::new(p.line, d.buf.line_chars(p.line)),
                (true, true, _) => d.buf.word_right(p),
                (true, ..) => d.buf.right(p),
            };
            (p.min(q), p.max(q))
        };
        if self.all().iter().all(|s| {
            let (a, b) = range(self, *s);
            a == b
        }) {
            return;
        }
        self.history.seal();
        self.replace_each(false, |d, s, _| {
            let (a, b) = range(d, s);
            (a, b, String::new(), String::new())
        });
    }

    /// From `p`, the bracket that pairs with `c` (which is not itself read).
    fn scan(&self, p: Pos, c: char, forward: bool) -> Option<Pos> {
        const LIMIT: usize = 200_000;
        let want = counterpart(c)?;
        let (mut depth, mut seen) = (0usize, 0usize);
        let mut line = p.line;
        loop {
            // Not known yet: a few idle frames later it is.
            if self.hl.as_ref().is_some_and(|h| line >= h.known()) {
                return None;
            }
            let text = self.buf.line(line);
            let spans = match &self.hl {
                Some(h) if text.contains([c, want]) => h.spans(line),
                _ => [].into(),
            };
            let code = |byte: usize| {
                let i = spans.partition_point(|s| s.end <= byte);
                let kind = spans.get(i).map(|s| s.kind);
                !matches!(kind, Some(Kind::String | Kind::Comment | Kind::Escape))
            };
            let mut hit = |(col, (byte, ch)): (usize, (usize, char))| {
                if ch != c && ch != want || !code(byte) {
                    return None;
                }
                if ch == c {
                    depth += 1;
                } else if depth == 0 {
                    return Some(Pos::new(line, col));
                } else {
                    depth -= 1;
                }
                None
            };
            let at = if line == p.line { p.col } else { 0 };
            let found = if forward {
                text.char_indices().enumerate().skip(at).find_map(&mut hit)
            } else {
                let n = if line == p.line { p.col } else { usize::MAX };
                let mut cells: Vec<_> = text.char_indices().enumerate().take(n).collect();
                cells.reverse();
                cells.into_iter().find_map(&mut hit)
            };
            seen += text.len() + 1;
            if found.is_some() || seen > LIMIT {
                return found;
            }
            line = if forward {
                (line + 1 < self.buf.line_count()).then_some(line + 1)?
            } else {
                line.checked_sub(1)?
            };
        }
    }

    /// The bracket at the caret and its partner.
    pub fn matching(&self, p: Pos) -> Option<(Pos, Pos)> {
        let left = (p.col > 0).then(|| Pos::new(p.line, p.col - 1));
        [Some(p), left].into_iter().flatten().find_map(|at| {
            let c = self.char_at(at).filter(|c| counterpart(*c).is_some())?;
            if let Some(h) = &self.hl {
                let line = self.buf.line(at.line);
                let byte = byte_of(line, at.col);
                let kind = h
                    .spans(at.line)
                    .iter()
                    .find(|s| byte < s.end)
                    .map(|s| s.kind);
                if matches!(kind, Some(Kind::String | Kind::Comment)) {
                    return None;
                }
            }
            let forward = OPEN.contains(c);
            let from = if forward {
                Pos::new(at.line, at.col + 1)
            } else {
                at
            };
            Some((at, self.scan(from, c, forward)?))
        })
    }

    /// Read the tokens of the whole file, for an answer that may lie anywhere.
    fn know_tokens(&mut self) {
        if let Some(h) = self
            .hl
            .as_mut()
            .filter(|_| !self.reset && self.pending.is_none())
        {
            h.reach(self.buf.lines(), usize::MAX);
        }
    }

    /// ⇧⌘\: to the other bracket.
    pub fn jump_to_bracket(&mut self) {
        self.know_tokens();
        self.each(|d| {
            if let Some((_, to)) = d.matching(d.sel.head) {
                d.move_to(to, false);
            }
        });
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

    fn typed(path: &str, keys: &str) -> Doc {
        let mut d = doc(path, "");
        for c in keys.chars() {
            match c {
                '\n' => d.newline(),
                '\u{8}' => d.delete(false, false, false),
                c => d.type_text(&c.to_string()),
            }
        }
        d
    }

    #[test]
    fn pairs_close_type_over_and_delete_together() {
        assert_eq!(typed("a.rs", "f(").text(), "f()");
        assert_eq!(typed("a.rs", "f(x)").text(), "f(x)");
        assert_eq!(typed("a.rs", "f(\u{8}").text(), "f");
        assert_eq!(typed("a.rs", "(\"a\")").text(), "(\"a\")");
        assert_eq!(typed("a.rs", "'a").text(), "'a", "a lifetime");
        assert_eq!(typed("a.ts", "don't").text(), "don't");
        assert_eq!(typed("a.ts", "// '").text(), "// '");
        assert_eq!(typed("a.txt", "\"(").text(), "\"()");
        // Not before a word, and a typed closer is never swallowed.
        let mut d = doc("a.rs", "x)");
        d.type_text("(");
        assert_eq!(d.text(), "(x)");
        d.move_to(Pos::new(0, 2), false);
        d.type_text(")");
        assert_eq!(d.text(), "(x))");
    }

    #[test]
    fn typing_a_pair_over_a_selection_wraps_it() {
        let mut d = doc("a.rs", "ab cd");
        d.select_many(vec![
            Selection {
                anchor: Pos::new(0, 0),
                head: Pos::new(0, 2),
            },
            Selection {
                anchor: Pos::new(0, 5),
                head: Pos::new(0, 3),
            },
        ]);
        d.type_text("[");
        assert_eq!(d.text(), "[ab] [cd]");
        d.type_text("x");
        assert_eq!(d.text(), "[x] [x]");
        d.undo();
        d.undo();
        assert_eq!(d.text(), "ab cd");
    }

    #[test]
    fn enter_indents_inside_brackets_and_blocks() {
        let d = typed("a.rs", "fn a() {\nb");
        assert_eq!(d.text(), "fn a() {\n    b\n}");
        assert_eq!(d.sel.head, Pos::new(1, 5));
        assert_eq!(typed("a.py", "if x:\ny").text(), "if x:\n    y");
        assert_eq!(typed("a.py", "x = y:\nz").text(), "x = y:\nz");
        assert_eq!(typed("a.html", "<br>\nx").text(), "<br>\nx");
        let mut d = doc("a.html", "<p></p>");
        d.move_to(Pos::new(0, 3), false);
        d.newline();
        assert_eq!(d.text(), "<p>\n    \n</p>");
        assert_eq!(d.sel.head, Pos::new(1, 4));
        d.undo();
        d.redo();
        assert_eq!(d.sel.head, Pos::new(1, 4));
        let d = typed("a.ts", "/**\na\nb");
        assert_eq!(d.text(), "/**\n * a\n * b\n */");
    }

    #[test]
    fn a_closing_bracket_returns_to_its_blocks_indent() {
        let mut d = doc("a.rs", "  if x {\n      y\n      ");
        d.move_to(Pos::new(2, 6), false);
        d.type_text("}");
        assert_eq!(d.text(), "  if x {\n      y\n  }");
        // Backspace steps back through indentation.
        let mut d = doc("a.rs", "a\n    b\n        x");
        d.move_to(Pos::new(2, 6), false);
        d.delete(false, false, false);
        assert_eq!(d.text(), "a\n    b\n      x");
    }

    #[test]
    fn matching_skips_strings_and_reads_both_sides_of_the_caret() {
        let mut d = doc("a.rs", "f(\")\", [\n1])");
        d.reset = false;
        d.hl = Some(super::super::highlight::Highlight::new(d.lang));
        assert_eq!(d.matching(Pos::new(0, 1)), None, "tokens are not known");
        d.know_tokens();
        let ends = (Pos::new(0, 1), Pos::new(1, 2));
        assert_eq!(d.matching(Pos::new(0, 1)), Some(ends));
        assert_eq!(d.matching(Pos::new(1, 3)), Some((ends.1, ends.0)));
        assert_eq!(d.matching(Pos::new(0, 3)), None);
        d.move_to(Pos::new(0, 1), false);
        d.jump_to_bracket();
        assert_eq!(d.sel.head, ends.1);
    }
}
