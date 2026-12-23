//! The spans of [`tokenize_line`] as chat code blocks
//! colour them. That theme gives plain names the variable colour and constants the
//! number colour, where the editor leaves them as text and keywords.
//! `shiki/reference.json` holds captured code blocks.

mod markdown;
mod shell;
#[cfg(test)]
mod tests;

use super::{Kind, Lang, LineState, Span, tokenize_line};

/// [`tokenize_line`] for the [`super::Flavor::Markdown`] surfaces.
pub fn tokenize_shiki(line: &str, lang: Lang, state: &mut LineState) -> Vec<Span> {
    let spans = tokenize_line(line, lang, state);
    let mut out = Out(Vec::with_capacity(spans.len() * 2));
    match lang {
        Lang::Markdown => markdown::retag(line, &spans, &mut out),
        Lang::Shell => shell::retag(line, &spans, &mut out),
        Lang::Diff => patch(line, &mut out),
        Lang::Rust
        | Lang::TypeScript
        | Lang::Python
        | Lang::Go
        | Lang::Nix
        | Lang::Json
        | Lang::Toml
        | Lang::Yaml
        | Lang::Sql
        | Lang::Html
        | Lang::Css => {
            let cx = Cx::new(line, lang);
            for (i, span) in spans.iter().enumerate() {
                cx.span(span, spans.get(i + 1), &mut out);
            }
        }
        Lang::C | Lang::Generic | Lang::Plugin(_) | Lang::Plain => return spans,
    }
    out.0
}

struct Out(Vec<Span>);

impl Out {
    fn to(&mut self, start: usize, end: usize, kind: Kind) {
        if start >= end {
            return;
        }
        match self.0.last_mut() {
            Some(last) if last.kind == kind => last.end = end,
            _ => self.0.push(Span { start, end, kind }),
        }
    }

    /// `open` and `close` bytes of marks around plain text.
    fn wrapped(&mut self, s: &Span, open: usize, close: usize, inner: Kind) {
        let a = (s.start + open).min(s.end);
        let b = (s.end - close.min(s.end - s.start)).max(a);
        self.to(s.start, a, Kind::Operator);
        self.to(a, b, inner);
        self.to(b, s.end, Kind::Operator);
    }
}

fn is_word(c: char, lang: Lang) -> bool {
    c.is_alphanumeric()
        || c == '_'
        || c == '$' && lang == Lang::TypeScript
        || c == '-' && matches!(lang, Lang::Yaml | Lang::Toml | Lang::Css)
}

/// Constants take the number colour.
fn constant(word: &str, lang: Lang) -> bool {
    match lang {
        Lang::Python => matches!(word, "None" | "True" | "False" | "NotImplemented"),
        Lang::TypeScript => matches!(
            word,
            "true" | "false" | "null" | "undefined" | "NaN" | "Infinity"
        ),
        Lang::Go => matches!(word, "true" | "false" | "nil" | "iota"),
        Lang::Rust => matches!(word, "true" | "false"),
        _ => matches!(word, "true" | "false" | "null"),
    }
}

fn builtin_type(word: &str, lang: Lang) -> bool {
    match lang {
        Lang::Rust => matches!(
            word,
            "str"
                | "bool"
                | "char"
                | "u8"
                | "u16"
                | "u32"
                | "u64"
                | "u128"
                | "usize"
                | "i8"
                | "i16"
                | "i32"
                | "i64"
                | "i128"
                | "isize"
                | "f32"
                | "f64"
                | "Some"
                | "None"
                | "Ok"
                | "Err"
                | "Option"
                | "Result"
        ),
        Lang::TypeScript => matches!(
            word,
            "void"
                | "boolean"
                | "string"
                | "number"
                | "any"
                | "unknown"
                | "never"
                | "object"
                | "symbol"
                | "bigint"
        ),
        Lang::Python => matches!(
            word,
            "str"
                | "int"
                | "float"
                | "bool"
                | "list"
                | "dict"
                | "tuple"
                | "set"
                | "bytes"
                | "object"
                | "complex"
                | "frozenset"
                | "type"
        ),
        _ => false,
    }
}

/// One line, for the words that need to know what is around them.
struct Cx<'a> {
    line: &'a str,
    lang: Lang,
    /// `use` and `import` paths, attributes and selectors.
    first: &'a str,
}

impl<'a> Cx<'a> {
    fn new(line: &'a str, lang: Lang) -> Self {
        let trimmed = line.trim_start();
        let end = trimmed
            .find(|c: char| !(is_word(c, lang) || c == '#' || c == '@'))
            .unwrap_or(trimmed.len());
        Self {
            line,
            lang,
            first: &trimmed[..end],
        }
    }

    fn before(&self, at: usize) -> &'a str {
        self.line[..at].trim_end()
    }

    fn after(&self, at: usize) -> &'a str {
        self.line[at..].trim_start()
    }

    /// Inside the parentheses of a call: the last open one follows a name.
    fn in_call(&self, at: usize) -> bool {
        let mut depth = 0;
        for (i, c) in self.line[..at].char_indices().rev() {
            match c {
                ')' | ']' => depth += 1,
                '(' | '[' if depth > 0 => depth -= 1,
                '(' => return self.line[..i].ends_with(|c| is_word(c, self.lang)),
                '[' => return false,
                _ => {}
            }
        }
        false
    }

    fn span(&self, s: &Span, next: Option<&Span>, out: &mut Out) {
        let text = &self.line[s.start..s.end];
        match (s.kind, self.lang) {
            (Kind::Comment, _) => out.to(s.start, s.end, Kind::Comment),
            (_, Lang::Json) => self.json(s, text, out),
            (_, Lang::Html) => html(s, text, out),
            (_, Lang::Css) => self.css(s, text, out),
            (_, Lang::Toml) if self.line.trim_start().starts_with('[') => {
                let marks = |c: char| usize::from(text.trim_matches(' ').contains(c));
                let double = usize::from(text.trim_start().starts_with("[["));
                let lead = text.len() - text.trim_start().len();
                out.wrapped(
                    s,
                    lead + marks('[') + double,
                    marks(']') + double,
                    Kind::Plain,
                );
            }
            (Kind::String, lang) => {
                if matches!(lang, Lang::Yaml | Lang::Toml | Lang::Sql | Lang::Nix) {
                    out.to(s.start, s.end, Kind::String);
                } else {
                    self.string(s, text, out);
                }
            }
            (Kind::Escape, Lang::Rust | Lang::Go | Lang::Python | Lang::TypeScript) => {
                out.to(s.start, s.end, Kind::Number);
            }
            (_, Lang::Yaml) => {
                let word = text.trim();
                let key = next.is_some_and(|n| self.line[n.start..].trim_start().starts_with(':'));
                let kind = match s.kind {
                    // A block scalar's `|-`.
                    Kind::Operator if word.starts_with(['|', '>']) => Kind::Keyword,
                    _ if constant(word, Lang::Yaml) => Kind::Number,
                    _ if key && matches!(word, "on" | "off" | "yes" | "no" | "y" | "n") => {
                        Kind::Number
                    }
                    Kind::Operator | Kind::Delimiter | Kind::Bracket(_) | Kind::Number => s.kind,
                    _ if key => Kind::Type,
                    kind => kind,
                };
                out.to(s.start, s.end, kind);
            }
            (Kind::Delimiter | Kind::Bracket(_), Lang::Sql) => {
                out.to(s.start, s.end, Kind::Plain);
            }
            (Kind::Delimiter, Lang::Nix) if self.before(s.start).contains("with ") => {
                let after_with = self.before(s.start).rsplit("with ").next().unwrap_or("");
                let bare = after_with
                    .chars()
                    .all(|c| is_word(c, Lang::Nix) || c == '.');
                out.to(s.start, s.end, if bare { Kind::Plain } else { s.kind });
            }
            (Kind::Operator, Lang::TypeScript) if text == "=>" => {
                out.to(s.start, s.end, Kind::Keyword);
            }
            (Kind::Number | Kind::Operator | Kind::Delimiter | Kind::Bracket(_), _) => {
                out.to(s.start, s.end, s.kind);
            }
            _ => self.words(s, text, out),
        }
    }

    fn words(&self, s: &Span, text: &str, out: &mut Out) {
        let mut at = 0;
        while at < text.len() {
            let rest = &text[at..];
            let word = rest.find(|c| !is_word(c, self.lang)).unwrap_or(rest.len());
            let from = s.start + at;
            if word == 0 {
                let gap = rest.find(|c| is_word(c, self.lang)).unwrap_or(rest.len());
                let mark = &rest[..gap];
                let kind = match mark.trim() {
                    "" => out.0.last().map_or(Kind::Plain, |s| s.kind),
                    "!" if self.lang == Lang::Rust => Kind::Function,
                    _ => Kind::Operator,
                };
                out.to(from, from + gap, kind);
                at += gap;
                continue;
            }
            let kind = self.word(&rest[..word], from, from + word, s.kind);
            out.to(from, from + word, kind);
            at += word;
        }
    }

    fn word(&self, word: &str, from: usize, to: usize, kind: Kind) -> Kind {
        let (lang, before, after) = (self.lang, self.before(from), self.after(to));
        if constant(word, lang) {
            return Kind::Number;
        }
        if builtin_type(word, lang) {
            return Kind::Type;
        }
        match lang {
            Lang::Rust => {
                if after.starts_with('!') && !after.starts_with("!=") {
                    return Kind::Function;
                }
                match kind {
                    _ if self.first.starts_with('#') && after.starts_with('(') => Kind::Plain,
                    // A lifetime, whose mark came just before.
                    _ if before.ends_with('\'') => Kind::Type,
                    _ if word == "Self" || word == "self" => Kind::Variable,
                    Kind::Plain | Kind::Variable | Kind::Attribute
                        if self.first == "use" || self.first.starts_with('#') =>
                    {
                        if word.starts_with(char::is_uppercase) {
                            Kind::Type
                        } else {
                            Kind::Plain
                        }
                    }
                    Kind::Plain => Kind::Variable,
                    Kind::Attribute if self.first.starts_with('#') => Kind::Plain,
                    kind => kind,
                }
            }
            Lang::TypeScript => {
                let property = before.ends_with('.');
                match kind {
                    _ if word == "this" || word == "super" => Kind::Variable,
                    Kind::Plain | Kind::Variable | Kind::Function | Kind::Attribute => {
                        if calls(after) {
                            Kind::Function
                        } else if property && word == "length" {
                            Kind::Plain
                        } else {
                            Kind::Variable
                        }
                    }
                    kind => kind,
                }
            }
            Lang::Python => {
                let import = matches!(self.first, "import" | "from");
                match kind {
                    _ if word == "self" || word == "cls" => Kind::Variable,
                    Kind::Keyword => kind,
                    _ if before.ends_with('@') => Kind::Function,
                    Kind::Type if self.first == "class" => kind,
                    Kind::Function if after.starts_with('(') && !import => kind,
                    _ if import => Kind::Plain,
                    _ if self.parameter(from, after) => Kind::Variable,
                    _ if self.in_call(from) => Kind::Function,
                    _ => Kind::Plain,
                }
            }
            Lang::Go => match kind {
                Kind::Plain | Kind::Variable if self.first == "package" => Kind::Type,
                Kind::Plain => Kind::Variable,
                // An exported field, not a type.
                Kind::Type if before.ends_with('.') || word == self.first => Kind::Variable,
                Kind::Type if before.ends_with(',') && after.starts_with(char::is_alphabetic) => {
                    Kind::Variable
                }
                kind => kind,
            },
            Lang::Nix => match kind {
                Kind::Keyword => kind,
                _ if after.starts_with('=') && !after.starts_with("==") => Kind::Plain,
                Kind::Plain | Kind::Variable | Kind::Attribute | Kind::Function => Kind::Variable,
                kind => kind,
            },
            Lang::Sql => match kind {
                Kind::Plain | Kind::Variable if before.ends_with('.') || after.starts_with('.') => {
                    Kind::Number
                }
                kind => kind,
            },
            _ => kind,
        }
    }

    /// A name being declared in `def f(a, b: int = 1)`.
    fn parameter(&self, from: usize, after: &str) -> bool {
        let defines = matches!(self.first, "def" | "async") || self.line.contains("lambda");
        let before = self.before(from).trim_end_matches('*');
        defines
            && self.before(from).contains('(')
            && !before.contains("->")
            && before.trim_end().ends_with(['(', ','])
            && (after.is_empty() || after.starts_with([',', ')', ':', '=']))
    }

    fn string(&self, s: &Span, text: &str, out: &mut Out) {
        let mut at = s.start;
        let mut rest = text;
        let format = match self.lang {
            Lang::Python => {
                let quote = text.find(['"', '\'']).unwrap_or(0);
                out.to(s.start, s.start + quote, Kind::Keyword);
                at += quote;
                rest = &text[quote..];
                text[..quote].contains(['f', 'F'])
            }
            Lang::TypeScript => text.starts_with('`') || !text.starts_with(['"', '\'']),
            Lang::Rust => true,
            _ => false,
        };
        while let Some(c) = rest.chars().next() {
            let step = match c {
                '\\' if self.lang != Lang::Rust || rest.len() > 1 => {
                    let n = 1 + rest[1..].chars().next().map_or(0, char::len_utf8);
                    out.to(at, at + n, Kind::Number);
                    n
                }
                '%' if self.lang == Lang::Go => {
                    let n = rest[1..]
                        .find(|c: char| c.is_ascii_alphabetic() || c == '%')
                        .filter(|&n| n < 6)
                        .map_or(0, |n| n + 2);
                    out.to(
                        at,
                        at + n.max(1),
                        if n > 0 { Kind::Number } else { Kind::String },
                    );
                    n.max(1)
                }
                '$' if format && self.lang == Lang::TypeScript && rest.starts_with("${") => {
                    self.hole(rest, at, 2, Kind::Operator, out)
                }
                '{' if format && self.lang != Lang::TypeScript && !rest.starts_with("{{") => {
                    let mark = if self.lang == Lang::Python {
                        Kind::Number
                    } else {
                        Kind::Operator
                    };
                    self.hole(rest, at, 1, mark, out)
                }
                _ => {
                    let skip = if rest.starts_with("{{") {
                        2
                    } else {
                        c.len_utf8()
                    };
                    out.to(at, at + skip, Kind::String);
                    skip
                }
            };
            at += step;
            rest = &rest[step..];
        }
    }

    /// `{expression}` in a string: `open` bytes of mark, code, a closing brace.
    fn hole(&self, rest: &str, at: usize, open: usize, mark: Kind, out: &mut Out) -> usize {
        let Some(end) = rest.find('}') else {
            let n = rest.chars().next().map_or(1, char::len_utf8);
            out.to(at, at + n, Kind::String);
            return n;
        };
        out.to(at, at + open, mark);
        let code = &rest[open..end];
        for inner in tokenize_line(code, self.lang, &mut LineState::default()) {
            let inner = Span {
                start: at + open + inner.start,
                end: at + open + inner.end,
                kind: inner.kind,
            };
            if inner.kind == Kind::String {
                out.to(inner.start, inner.end, Kind::String);
            } else {
                self.span(&inner, None, out);
            }
        }
        out.to(at + end, at + end + 1, mark);
        end + 1
    }

    fn json(&self, s: &Span, text: &str, out: &mut Out) {
        let word = text.trim();
        if constant(word, Lang::Json) {
            out.to(s.start, s.end, Kind::Number);
        } else if word.len() > 1
            && word.starts_with('"')
            && word.ends_with('"')
            && self.after(s.end).starts_with(':')
        {
            let lead = text.len() - text.trim_start().len();
            let tail = text.len() - text.trim_end().len();
            out.wrapped(s, lead + 1, tail + 1, Kind::Keyword);
        } else {
            out.to(s.start, s.end, s.kind);
        }
    }

    fn css(&self, s: &Span, text: &str, out: &mut Out) {
        let word = text.trim();
        let query = self.first.starts_with('@');
        let before = self.before(s.start);
        let after = self.after(s.end);
        // Before the `{`, and in no declaration.
        let selector = !before.contains('{') && self.line.contains('{') && !query;
        if word.starts_with('@') {
            out.wrapped(s, text.find('@').map_or(0, |i| i + 1), 0, Kind::Keyword);
        } else if selector && (word.starts_with(['.', '#']) || word.contains(':')) {
            let mut mark = false;
            for (i, c) in text.char_indices() {
                let (from, to) = (s.start + i, s.start + i + c.len_utf8());
                if matches!(c, '.' | '#' | ':' | '>' | '+' | '~' | ',' | '*') {
                    mark = true;
                    out.to(from, to, Kind::Operator);
                } else {
                    out.to(from, to, if mark { Kind::Plain } else { Kind::Type });
                }
            }
        } else if word.starts_with('#') {
            let lead = text.find('#').map_or(0, |i| i + 1);
            out.wrapped(s, lead, 0, Kind::Number);
        } else if s.kind == Kind::Number {
            let unit = text
                .find(|c: char| c.is_ascii_alphabetic() || c == '%')
                .unwrap_or(text.len());
            out.to(s.start, s.start + unit, Kind::Number);
            out.to(s.start + unit, s.end, Kind::Keyword);
        } else if query && !before.contains('{') && after.starts_with(':') {
            out.to(s.start, s.end, Kind::Keyword);
        } else {
            out.to(s.start, s.end, s.kind);
        }
    }
}

/// What follows a name that is called: `(`, `<T>(`, or `: (` for a method type.
fn calls(after: &str) -> bool {
    let rest = after.trim_start_matches("?.");
    if rest.starts_with(['(', '`']) {
        return true;
    }
    if let Some(typed) = rest.trim_start_matches('?').strip_prefix(':') {
        return typed.trim_start().starts_with('(') && typed.contains("=>");
    }
    rest.starts_with('<')
        && rest
            .find('>')
            .is_some_and(|i| rest[i + 1..].starts_with('(') && !rest[..i].contains([';', '=']))
}

/// A patch: only the marks are coloured.
fn patch(line: &str, out: &mut Out) {
    let whole = Span {
        start: 0,
        end: line.len(),
        kind: Kind::Plain,
    };
    if line.starts_with("---") || line.starts_with("+++") {
        out.wrapped(&whole, 3, 0, Kind::Plain);
    } else if let Some(end) = line.strip_prefix("@@").and_then(|l| l.find("@@")) {
        out.to(0, 2, Kind::Operator);
        out.to(2, end + 2, Kind::Plain);
        out.to(end + 2, end + 4, Kind::Operator);
        out.to(end + 4, line.len(), Kind::Plain);
    } else {
        let mark = usize::from(line.starts_with(['+', '-']));
        out.wrapped(&whole, mark, 0, Kind::Plain);
    }
}

fn html(s: &Span, text: &str, out: &mut Out) {
    match s.kind {
        Kind::Attribute => out.to(s.start, s.end, Kind::Plain),
        _ if text.starts_with('&') && text.ends_with(';') => out.wrapped(s, 1, 1, Kind::Number),
        kind => out.to(s.start, s.end, kind),
    }
}
