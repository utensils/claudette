//! Find & replace over the buffer (single-line queries: plain text or a
//! regular expression, by case, whole word and selection), recomputed only
//! when the query, a toggle, or the buffer version changes.

use super::buffer::{Buffer, Pos, byte_of, is_word};
use regex_automata::nfa::thompson::{self, pikevm::PikeVM};
use regex_automata::{Anchored, Input};
use std::borrow::Cow;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Match {
    pub start: Pos,
    pub end: Pos,
}

/// Version, query, toggles, scope.
pub type Key = (u64, String, [bool; 3], Option<(Pos, Pos)>);

/// Counting stops here.
const MOST: usize = 19_999;

#[derive(Debug, Default)]
pub struct FindState {
    pub query: String,
    pub replace: String,
    pub case_sensitive: bool,
    pub whole_word: bool,
    pub regex: bool,
    /// Find in Selection: only look here.
    pub scope: Option<(Pos, Pos)>,
    /// The query is not a valid expression.
    pub invalid: bool,
    engine: Option<Box<PikeVM>>,
    /// The replace row is showing (`⌥⌘F`).
    pub replace_open: bool,
    pub matches: Vec<Match>,
    /// Index into `matches` of the highlighted match.
    pub current: Option<usize>,
    /// What the matches were computed for.
    computed: Option<Key>,
    /// Focus the query field on the next frame.
    pub focus: bool,
}

fn fold(c: char, case_sensitive: bool) -> char {
    if case_sensitive {
        c
    } else {
        // One-to-one lowercase keeps char columns aligned with the buffer.
        let mut l = c.to_lowercase();
        match (l.next(), l.next()) {
            (Some(x), None) => x,
            _ => c,
        }
    }
}

/// Every non-overlapping occurrence of `query` in `buf`.
pub fn find_all(buf: &Buffer, query: &str, case_sensitive: bool) -> Vec<Match> {
    if query.is_empty() || query.contains('\n') {
        return Vec::new();
    }
    let q: Vec<char> = query.chars().map(|c| fold(c, case_sensitive)).collect();
    let mut out = Vec::new();
    let folded: String = q.iter().collect();
    let mut ascii = String::new();
    for li in 0..buf.line_count() {
        let line = buf.line(li);
        if line.len() < q.len() {
            continue;
        }
        if line.is_ascii() && folded.is_ascii() {
            let hay = if case_sensitive {
                line
            } else {
                ascii.clear();
                ascii.push_str(line);
                ascii.make_ascii_lowercase();
                ascii.as_str()
            };
            for (i, _) in hay.match_indices(folded.as_str()) {
                out.push(Match {
                    start: Pos::new(li, i),
                    end: Pos::new(li, i + q.len()),
                });
            }
            continue;
        }
        let hay: Vec<char> = line.chars().map(|c| fold(c, case_sensitive)).collect();
        if hay.len() < q.len() {
            continue;
        }
        let mut i = 0;
        while i + q.len() <= hay.len() {
            if hay[i..i + q.len()] == q[..] {
                out.push(Match {
                    start: Pos::new(li, i),
                    end: Pos::new(li, i + q.len()),
                });
                i += q.len();
            } else {
                i += 1;
            }
        }
    }
    out
}

/// Word boundary: a separator, or the match itself ends in one.
fn whole(line: &str, a: usize, b: usize) -> bool {
    let edge = |outside: Option<char>, inside: Option<char>| {
        outside.is_none_or(|c| !is_word(c)) || inside.is_some_and(|c| !is_word(c))
    };
    let text = &line[a..b];
    edge(line[..a].chars().next_back(), text.chars().next())
        && edge(line[b..].chars().next(), text.chars().next_back())
}

pub fn find_all_with(buf: &Buffer, query: &str, case: bool, word: bool) -> Vec<Match> {
    let mut found = find_all(buf, query, case);
    if word {
        found.retain(|m| {
            let line = buf.line(m.start.line);
            whole(line, byte_of(line, m.start.col), byte_of(line, m.end.col))
        });
    }
    found
}

/// A JavaScript pattern for this engine, which is built without Unicode
/// tables: the classes are ASCII there too, and case is folded beforehand.
fn translate(pattern: &str, case: bool) -> String {
    const WORD: &str = "0-9A-Za-z_";
    const SPACE: &str = r"\t\n\x0B\x0C\r \x{A0}\x{FEFF}";
    let mut out = String::with_capacity(pattern.len());
    let mut chars = pattern.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(fold(c, case));
            continue;
        }
        match chars.next() {
            Some('w') => out.extend(["[", WORD, "]"]),
            Some('W') => out.extend(["[^", WORD, "]"]),
            Some('d') => out.push_str("[0-9]"),
            Some('D') => out.push_str("[^0-9]"),
            Some('s') => out.extend(["[", SPACE, "]"]),
            Some('S') => out.extend(["[^", SPACE, "]"]),
            Some('b') => out.push_str(r"(?-u:\b)"),
            Some('B') => out.push_str(r"(?-u:\B)"),
            Some('/') => out.push('/'),
            Some(c) => out.extend(['\\', c]),
            None => out.push('\\'),
        }
    }
    out
}

fn compile(pattern: &str, case: bool) -> Option<Box<PikeVM>> {
    PikeVM::builder()
        .thompson(thompson::Config::new().nfa_size_limit(Some(8 << 20)))
        .build(&translate(pattern, case))
        .ok()
        .map(Box::new)
}

/// As many characters as before, so columns stay true.
fn folded(line: &str, case: bool) -> Cow<'_, str> {
    if case {
        return line.into();
    }
    line.chars()
        .map(|c| fold(c, false))
        .collect::<String>()
        .into()
}

/// For a query seeded from the text.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if "\\{}*+?|^$.[]()".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

impl FindState {
    /// What a search now would be for, and what the last one was for.
    pub fn key(&self, version: u64) -> Key {
        (
            version,
            self.query.clone(),
            [self.case_sensitive, self.whole_word, self.regex],
            self.scope,
        )
    }

    pub fn searched(&self) -> Option<Key> {
        self.computed.clone()
    }

    fn search(&mut self, buf: &Buffer) -> Vec<Match> {
        self.invalid = false;
        self.engine = None;
        let mut found = if !self.regex {
            find_all_with(buf, &self.query, self.case_sensitive, self.whole_word)
        } else if self.query.is_empty() {
            Vec::new()
        } else {
            self.engine = compile(&self.query, self.case_sensitive);
            self.invalid = self.engine.is_none();
            self.expressions(buf)
        };
        if let Some((a, b)) = self.scope {
            found.retain(|m| a <= m.start && m.end <= b);
        }
        found
    }

    fn expressions(&self, buf: &Buffer) -> Vec<Match> {
        let mut out = Vec::new();
        let Some(re) = &self.engine else { return out };
        let mut cache = re.create_cache();
        let (first, last) = self
            .scope
            .map_or((0, buf.line_count() - 1), |(a, b)| (a.line, b.line));
        for li in first..=last {
            let line = folded(buf.line(li), self.case_sensitive);
            let line = &*line;
            let (mut byte, mut col) = (0, 0);
            let mut col_of = |to: usize| {
                col += line[byte..to].chars().count();
                byte = to;
                col
            };
            for m in re.find_iter(&mut cache, line) {
                if self.whole_word && !whole(line, m.start(), m.end()) {
                    continue;
                }
                out.push(Match {
                    start: Pos::new(li, col_of(m.start())),
                    end: Pos::new(li, col_of(m.end())),
                });
                if out.len() >= MOST {
                    return out;
                }
            }
        }
        out
    }

    /// What replaces `m`: `$1`, `$&`, `$$`, `\n` and `\t` count in a
    /// regular expression's replacement.
    pub fn replacement(&self, buf: &Buffer, m: Match) -> String {
        let Some(re) = self.engine.as_ref().filter(|_| self.regex) else {
            return self.replace.clone();
        };
        let source = buf.line(m.start.line);
        let line = folded(source, self.case_sensitive);
        let line = &*line;
        let start = byte_of(line, m.start.col);
        let mut caps = re.create_captures();
        let input = Input::new(line).range(start..).anchored(Anchored::Yes);
        re.captures(&mut re.create_cache(), input, &mut caps);
        let group = |i: usize| {
            let Some(s) = caps.get_group(i) else {
                return "";
            };
            let at = |byte: usize| byte_of(source, line[..byte].chars().count());
            &source[at(s.start)..at(s.end)]
        };
        let mut out = String::new();
        let mut rest = self.replace.chars().peekable();
        while let Some(c) = rest.next() {
            let next = rest.peek().copied();
            match (c, next) {
                ('$', Some('$')) => out.push('$'),
                ('$', Some('&')) => out.push_str(group(0)),
                ('$', Some(d)) if d.is_ascii_digit() => {
                    let mut n = d as usize - '0' as usize;
                    let two = rest.clone().nth(1).and_then(|e| e.to_digit(10));
                    if let Some(e) = two.map(|e| n * 10 + e as usize)
                        && e < caps.group_len()
                    {
                        n = e;
                        rest.next();
                    }
                    out.push_str(group(n));
                }
                ('\\', Some('n')) => out.push('\n'),
                ('\\', Some('t')) => out.push('\t'),
                ('\\', Some('\\')) => out.push('\\'),
                _ => {
                    out.push(c);
                    continue;
                }
            }
            rest.next();
        }
        out
    }

    /// Refresh matches if stale; keeps `current` on the first match at or
    /// after `caret` when the set changed.
    pub fn refresh(&mut self, buf: &Buffer, version: u64, caret: Pos) {
        let key = self.key(version);
        if self.computed.as_ref() == Some(&key) {
            return;
        }
        self.matches = self.search(buf);
        self.current = if self.matches.is_empty() {
            None
        } else {
            Some(
                self.matches
                    .iter()
                    .position(|m| m.start >= caret)
                    .unwrap_or(0),
            )
        };
        self.computed = Some(key);
    }

    /// `"3 of 18"`, `"No results"`, or empty for an empty query.
    pub fn count_label(&self) -> String {
        if self.query.is_empty() {
            String::new()
        } else if self.matches.is_empty() {
            if self.invalid {
                "Invalid expression".into()
            } else {
                "No results".into()
            }
        } else {
            format!(
                "{} of {}",
                self.current.map(|c| c + 1).unwrap_or(0),
                self.matches.len()
            )
        }
    }

    pub fn step(&mut self, forward: bool) -> Option<Match> {
        let n = self.matches.len();
        if n == 0 {
            return None;
        }
        let c = match self.current {
            Some(c) if forward => (c + 1) % n,
            Some(c) => (c + n - 1) % n,
            None => 0,
        };
        self.current = Some(c);
        Some(self.matches[c])
    }

    pub fn current_match(&self) -> Option<Match> {
        self.current.and_then(|c| self.matches.get(c).copied())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_case_insensitive_by_default() {
        let b = Buffer::from_text("Foo foo\nbar FOO");
        let m = find_all(&b, "foo", false);
        assert_eq!(m.len(), 3);
        assert_eq!(m[2].start, Pos::new(1, 4));
        assert_eq!(find_all(&b, "foo", true).len(), 1);
        assert!(find_all(&b, "", false).is_empty());
    }

    #[test]
    fn counts_and_wraps() {
        let b = Buffer::from_text("a a a");
        let mut f = FindState {
            query: "a".into(),
            ..Default::default()
        };
        f.refresh(&b, 1, Pos::new(0, 1));
        assert_eq!(f.count_label(), "2 of 3");
        f.step(true);
        assert_eq!(f.count_label(), "3 of 3");
        f.step(true);
        assert_eq!(f.count_label(), "1 of 3");
        f.step(false);
        assert_eq!(f.count_label(), "3 of 3");
        f.query = "zz".into();
        f.refresh(&b, 1, Pos::default());
        assert_eq!(f.count_label(), "No results");
    }

    fn state(query: &str, buf: &Buffer, set: impl FnOnce(&mut FindState)) -> FindState {
        let mut f = FindState {
            query: query.into(),
            ..Default::default()
        };
        set(&mut f);
        f.refresh(buf, 1, Pos::default());
        f
    }

    fn cols(f: &FindState) -> Vec<(usize, usize)> {
        f.matches
            .iter()
            .map(|m| (m.start.line, m.start.col))
            .collect()
    }

    #[test]
    fn whole_words_and_the_selection_narrow_the_matches() {
        let buf = Buffer::from_text("cat concat cat_\n(cat)");
        assert_eq!(
            cols(&state("cat", &buf, |f| f.whole_word = true)),
            [(0, 0), (1, 1)]
        );
        let scoped = state("cat", &buf, |f| {
            f.scope = Some((Pos::new(0, 1), Pos::new(1, 3)))
        });
        assert_eq!(cols(&scoped), [(0, 7), (0, 11)]);
    }

    #[test]
    fn expressions_match_in_characters_and_fill_in_groups() {
        let buf = Buffer::from_text("é k1=v1\nK22=v");
        let mut f = state(r"(\w)(\d+)=", &buf, |f| f.regex = true);
        assert_eq!(cols(&f), [(0, 2), (1, 0)]);
        f.replace = r"$2$1$$\t$&".into();
        assert_eq!(f.replacement(&buf, f.matches[0]), "1k$\tk1=");
        let mut f = state(r"\bK(\d)\d\b", &buf, |f| f.regex = true);
        f.replace = "$1$&".into();
        assert_eq!(f.replacement(&buf, f.matches[0]), "2K22");
        assert_eq!(cols(&state(r"^k", &buf, |f| f.regex = true)), [(1, 0)]);
        let bad = state("(", &buf, |f| f.regex = true);
        assert!(bad.invalid && bad.matches.is_empty());
        assert_eq!(escape("a.b"), r"a\.b");
    }
}
