//! The outline behind Go to Symbol. A scan of the words, not a parser: it
//! needs no language service, and finds what the common declarations of each
//! language name.
use super::buffer::{Pos, Selection};
use super::format::{extension, holds_jsx, json, markup, script, style};
use super::{Doc, Reveal, view};
use crate::ui::syntax::{Kind as Ink, Lang, LineState, tokenize_line};

/// More than anyone looks through.
const MOST: usize = 5_000;
/// A larger file is scanned up to here.
const MOST_BYTES: usize = 4 << 20;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Symbol {
    pub name: String,
    /// What it is part of, or empty.
    pub within: String,
    pub at: Pos,
    pub icon: &'static str,
}

const FUNCTION: &str = "code";
const TYPE: &str = "box";
const VALUE: &str = "variable";
const KEY: &str = "braces";
const RULE: &str = "hash";
const TAG: &str = "code-xml";

/// Cursors, scroll position and folds, to come back to.
pub struct Place {
    sels: Vec<Selection>,
    scroll: f32,
    closed: Vec<usize>,
}

impl Doc {
    pub fn symbols(&self) -> Vec<Symbol> {
        let mut left = MOST_BYTES;
        let count = (0..self.buf.line_count()).take_while(|&i| {
            let len = self.buf.line(i).len() + 1;
            let fits = len <= left;
            left = left.saturating_sub(len);
            fits
        });
        let lines: Vec<&str> = (0..count.count()).map(|i| self.buf.line(i)).collect();
        scan(self.lang, &self.path, &lines)
    }

    pub fn place(&self) -> Place {
        Place {
            sels: self.all(),
            scroll: view::scroll_metrics(self).1,
            closed: self.folds.closed.clone(),
        }
    }

    pub fn return_to(&mut self, place: &Place) {
        self.select_many(place.sels.clone());
        self.link_highlight = None;
        self.folds.reclose(place.closed.clone());
        self.reveal = Some(Reveal::Offset(place.scroll));
    }

    /// Show a symbol without leaving the picker: its line lights up.
    pub fn peek(&mut self, at: Pos) {
        self.move_to(at, false);
        self.link_highlight = Some(self.sel);
        self.reveal = Some(Reveal::Center(self.sel.head.line));
    }
}

/// A symbol by its byte offset in the text.
struct Raw {
    name: String,
    within: String,
    at: usize,
    icon: &'static str,
}

fn scan(lang: Lang, path: &str, lines: &[&str]) -> Vec<Symbol> {
    let by_line = match lang {
        Lang::TypeScript | Lang::Json | Lang::Css | Lang::Html => None,
        Lang::Markdown => Some(headings(lines)),
        Lang::Yaml => Some(yaml(lines)),
        Lang::Toml => Some(toml(lines)),
        Lang::Plain | Lang::Diff => Some(Vec::new()),
        _ => Some(declarations(lang, lines)),
    };
    let mut out = by_line.unwrap_or_else(|| {
        let text = lines.join("\n");
        let raw = match lang {
            Lang::TypeScript => scripts(&text, holds_jsx(path)),
            Lang::Json => keys(&text),
            Lang::Css if extension(path) == "sass" => Vec::new(),
            Lang::Css => rules(lines, &text),
            _ => tags(&text),
        };
        let mut starts = vec![0];
        starts.extend(text.match_indices('\n').map(|n| n.0 + 1));
        let symbol = |r: Raw| {
            let line = starts.partition_point(|&s| s <= r.at) - 1;
            Symbol {
                at: Pos::new(line, text[starts[line]..r.at].chars().count()),
                name: r.name,
                within: r.within,
                icon: r.icon,
            }
        };
        raw.into_iter().map(symbol).collect()
    });
    out.retain(|s| !s.name.is_empty());
    out.sort_by_key(|s| s.at);
    out.truncate(MOST);
    out
}

/// What a bracket holds.
#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum Holds {
    #[default]
    Code,
    Module,
    /// The members of a class, interface or enum.
    Members,
}

#[derive(Default)]
struct Scope {
    name: Option<String>,
    holds: Holds,
    /// A member may start here.
    fresh: bool,
}

struct Script<'a> {
    text: &'a str,
    tokens: Vec<script::Token>,
}

impl Script<'_> {
    fn of(&self, i: usize) -> &str {
        self.tokens.get(i).map_or("", |t| t.text(self.text))
    }

    fn word(&self, i: usize) -> Option<&str> {
        let t = self.tokens.get(i)?;
        (t.kind == script::Kind::Word).then(|| t.text(self.text))
    }

    fn arrow(&self, i: usize) -> bool {
        self.of(i) == "=>"
    }

    /// Past the bracket that opens at `i`.
    fn past(&self, i: usize) -> usize {
        let mut depth = 0;
        for n in i..self.tokens.len() {
            match self.tokens[n].kind {
                script::Kind::Open(_) => depth += 1,
                script::Kind::Close(_) => depth -= 1,
                _ => {}
            }
            if depth <= 0 {
                return n + 1;
            }
        }
        self.tokens.len()
    }

    /// The value of the declaration whose name is just before `i`.
    fn value(&self, mut i: usize) -> Option<usize> {
        for _ in 0..200 {
            match self.tokens.get(i)?.kind {
                script::Kind::Open(_) => i = self.past(i),
                script::Kind::Close(_) | script::Kind::Semi | script::Kind::Comma => return None,
                _ if self.of(i) == "=" => return Some(i + 1),
                _ => i += 1,
            }
        }
        None
    }

    /// Is the value at `i` a function, or a call that wraps one?
    fn function(&self, mut i: usize, wrapped: bool) -> bool {
        if self.of(i) == "async" {
            i += 1;
        }
        if self.of(i) == "function" || self.of(i) == "<" {
            return true;
        }
        if self.of(i) == "(" {
            let end = self.past(i);
            // A return type may come before the arrow.
            return self.arrow(end)
                || self.of(end) == ":" && (end..end + 40).any(|n| self.arrow(n));
        }
        if self.word(i).is_none() {
            return false;
        }
        if self.arrow(i + 1) {
            return true;
        }
        while self.of(i + 1) == "." {
            i += 2;
        }
        !wrapped && self.of(i + 1) == "(" && self.function(i + 2, true)
    }

    /// Does the token at `i` start a line, after a finished statement?
    fn new_line(&self, i: usize) -> bool {
        use script::Kind::{Comma, Dot, Op};
        let Some(last) = i.checked_sub(1).map(|n| self.tokens[n]) else {
            return true;
        };
        self.text[last.end..self.tokens[i].start].contains('\n')
            && !matches!(last.kind, Comma | Dot | Op)
    }
}

fn modifier(word: &str) -> bool {
    matches!(
        word,
        "public"
            | "private"
            | "protected"
            | "static"
            | "readonly"
            | "async"
            | "get"
            | "set"
            | "override"
            | "abstract"
            | "declare"
            | "accessor"
    )
}

fn scripts(text: &str, jsx: bool) -> Vec<Raw> {
    use script::Kind;
    let mut tokens = script::lex(text, jsx).0;
    tokens.retain(|t| t.kind != Kind::Comment);
    let s = Script { text, tokens };
    let mut out = Vec::new();
    let mut stack: Vec<Scope> = Vec::new();
    // The body to come: at which depth, and what it is.
    let mut body: Option<(usize, Scope)> = None;
    for i in 0..s.tokens.len() {
        let t = s.tokens[i];
        let depth = stack.len();
        let word = match t.kind {
            Kind::Open(c) => {
                // Not the braces of a type: `extends Base<{}>`.
                let last = i.checked_sub(1).map_or("", |n| s.of(n));
                let typed = matches!(last, "<" | ":" | "," | "|" | "&");
                let named = body.take_if(|b| c == b'{' && b.0 == depth && !typed);
                if c == b'['
                    && let Some(top) = stack.last_mut()
                {
                    top.fresh = false;
                }
                stack.push(named.map(|b| b.1).unwrap_or_default());
                continue;
            }
            Kind::Close(c) => {
                stack.pop();
                body.take_if(|b| b.0 > stack.len());
                if c == b'{'
                    && let Some(top) = stack.last_mut()
                {
                    top.fresh = true;
                }
                continue;
            }
            Kind::Semi | Kind::Comma => {
                body.take_if(|b| b.0 == depth && t.kind == Kind::Semi);
                if let Some(top) = stack.last_mut() {
                    top.fresh = true;
                }
                continue;
            }
            Kind::Text => {
                if let Some(top) = stack.last_mut() {
                    top.fresh = false;
                }
                continue;
            }
            Kind::Word => t.text(text),
            _ => continue,
        };
        let within = stack.iter().rev().find_map(|s| s.name.clone());
        let mut add = |name: &str, at: usize, icon| {
            out.push(Raw {
                name: name.to_owned(),
                within: within.clone().unwrap_or_default(),
                at: s.tokens[at].start,
                icon,
            });
        };
        let scope = |name: &str, holds| Scope {
            name: Some(name.to_owned()),
            holds,
            fresh: true,
        };
        if let Some(top) = stack.last_mut().filter(|s| s.holds == Holds::Members) {
            let after = s.of(i + 1);
            let ends = |a: &str| matches!(a, "(" | "<" | "=" | ":" | "?" | "!" | ";" | "," | "}");
            let starts = top.fresh || s.new_line(i);
            if !starts || word.starts_with('@') || modifier(word) && !ends(after) {
                top.fresh = starts;
                continue;
            }
            top.fresh = false;
            if !(ends(after) || i + 1 < s.tokens.len() && s.new_line(i + 1)) {
                continue;
            }
            let call =
                matches!(after, "(" | "<") || s.value(i + 1).is_some_and(|v| s.function(v, false));
            add(word, i, if call { FUNCTION } else { VALUE });
            body = call.then(|| (depth, scope(word, Holds::Code)));
            continue;
        }
        let last = i.checked_sub(1).map_or("", |n| s.of(n));
        if last == "." {
            continue;
        }
        let named = s
            .word(i + 1)
            .filter(|n| !matches!(*n, "extends" | "implements"));
        match (word, named) {
            ("function", _) => {
                let at = if s.of(i + 1) == "*" { i + 2 } else { i + 1 };
                if let Some(name) = s.word(at) {
                    add(name, at, FUNCTION);
                    body = Some((depth, scope(name, Holds::Code)));
                } else if last == "default" {
                    add("default", i, FUNCTION);
                    body = Some((depth, scope("default", Holds::Code)));
                }
            }
            ("class", None) if s.of(i + 1) != ":" && s.of(i + 1) != "=" => {
                let known = body.take().and_then(|b| b.1.name);
                let name = known.or_else(|| (last == "default").then(|| "default".to_owned()));
                body = Some((
                    depth,
                    Scope {
                        name,
                        holds: Holds::Members,
                        fresh: true,
                    },
                ));
            }
            ("class" | "enum", Some(name)) => {
                add(name, i + 1, TYPE);
                body = Some((depth, scope(name, Holds::Members)));
            }
            ("interface", Some(name)) if matches!(s.of(i + 2), "{" | "<" | "extends") => {
                add(name, i + 1, TYPE);
                body = Some((depth, scope(name, Holds::Members)));
            }
            ("namespace" | "module", Some(name)) if matches!(s.of(i + 2), "{" | ".") => {
                add(name, i + 1, TYPE);
                body = Some((depth, scope(name, Holds::Module)));
            }
            ("type", Some(name)) if matches!(s.of(i + 2), "=" | "<") => {
                add(name, i + 1, TYPE);
                let value = s.value(i + 2);
                body = value
                    .filter(|v| s.of(*v) == "{")
                    .map(|_| (depth, scope(name, Holds::Members)));
            }
            ("const" | "let" | "var", Some(name)) if name != "enum" => {
                let value = s.value(i + 2);
                let call = value.is_some_and(|v| s.function(v, false));
                if call || stack.iter().all(|s| s.holds == Holds::Module) {
                    add(name, i + 1, if call { FUNCTION } else { VALUE });
                }
                let holds = call || value.is_some_and(|v| matches!(s.of(v), "{" | "class"));
                body = holds.then(|| (depth, scope(name, Holds::Code)));
            }
            _ => {}
        }
    }
    out
}

fn keys(text: &str) -> Vec<Raw> {
    use json::Kind;
    let mut tokens = json::tokens(text);
    tokens.retain(|t| !matches!(t.kind, Kind::LineComment | Kind::BlockComment));
    let mut out: Vec<Raw> = Vec::new();
    let mut stack: Vec<String> = Vec::new();
    let mut name = String::new();
    for (i, t) in tokens.iter().enumerate() {
        match t.kind {
            Kind::Open(_) => stack.push(std::mem::take(&mut name)),
            Kind::Close(_) => drop(stack.pop()),
            Kind::Comma => name.clear(),
            Kind::String | Kind::Word
                if tokens.get(i + 1).is_some_and(|n| n.kind == Kind::Colon) && out.len() < MOST =>
            {
                name = text[t.start..t.end].trim_matches(['"', '\'']).to_owned();
                let path: Vec<&str> = stack.iter().map(String::as_str).collect();
                out.push(Raw {
                    name: name.clone(),
                    within: path
                        .into_iter()
                        .filter(|p| !p.is_empty())
                        .collect::<Vec<_>>()
                        .join("."),
                    at: t.start,
                    icon: KEY,
                });
            }
            _ => {}
        }
    }
    out
}

/// One line, one space between words.
fn squeeze(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn rules(lines: &[&str], text: &str) -> Vec<Raw> {
    use style::Kind;
    let lines: Vec<String> = lines.iter().map(|l| (*l).to_owned()).collect();
    let mut out: Vec<Raw> = Vec::new();
    // The names of the blocks; other brackets have none.
    let mut stack: Vec<Option<String>> = Vec::new();
    let mut start: Option<usize> = None;
    for t in style::tokens(&lines, text).0 {
        let within = |stack: &[Option<String>]| {
            let name = stack.iter().rev().flatten().next();
            name.cloned().unwrap_or_default()
        };
        let in_block = stack.last().is_none_or(Option::is_some);
        match t.kind {
            Kind::Comment => {}
            Kind::Open(b'{') => {
                let from = start.take().unwrap_or(t.start);
                let name = squeeze(&text[from..t.start]);
                out.push(Raw {
                    name: name.clone(),
                    within: within(&stack),
                    at: from,
                    icon: RULE,
                });
                stack.push(Some(name));
            }
            Kind::Open(_) | Kind::Hole => {
                start = start.or(Some(t.start));
                stack.push(None);
            }
            Kind::Semi | Kind::Close(b'{') if in_block => {
                let end = t.start;
                if let Some(from) = start.take()
                    && let Some((name, _)) = text[from..end].split_once(':')
                    && (name.starts_with(['$', '@']) || name.starts_with("--"))
                    && !name.contains(char::is_whitespace)
                {
                    out.push(Raw {
                        name: name.to_owned(),
                        within: within(&stack),
                        at: from,
                        icon: VALUE,
                    });
                }
                if t.kind != Kind::Semi {
                    stack.pop();
                }
            }
            Kind::Close(_) => drop(stack.pop()),
            _ => start = start.or(Some(t.start)),
        }
    }
    out
}

fn tags(text: &str) -> Vec<Raw> {
    use markup::Kind;
    let mut out: Vec<Raw> = Vec::new();
    // Open elements: the tag, and what the outline calls it.
    let mut stack: Vec<(String, String)> = Vec::new();
    let mut attr = "";
    for t in markup::lex(text).0 {
        match t.kind {
            Kind::Open => {
                let name = t.name(text);
                out.push(Raw {
                    name: name.clone(),
                    within: stack.last().map(|s| s.1.clone()).unwrap_or_default(),
                    at: t.start,
                    icon: TAG,
                });
                stack.push((name.clone(), name));
            }
            Kind::Attr => {
                let word = &text[t.start..t.end];
                if word != "=" {
                    attr = word.trim_start_matches('=');
                }
            }
            Kind::Value => {
                let value = text[t.start..t.end].trim_matches(['"', '\'']);
                let mark = match attr {
                    "id" => '#',
                    "class" => '.',
                    _ => continue,
                };
                if let (Some(raw), Some(open)) = (out.last_mut(), stack.last_mut()) {
                    for part in value.split_whitespace().take(8) {
                        raw.name.push(mark);
                        raw.name.push_str(part);
                    }
                    open.1.clone_from(&raw.name);
                }
            }
            Kind::End if stack.last().is_some_and(|s| super::language::void(&s.0)) => {
                stack.pop();
            }
            Kind::Shut => drop(stack.pop()),
            Kind::Close => {
                let name = t.name(text);
                if let Some(at) = stack.iter().rposition(|s| s.0 == name) {
                    stack.truncate(at);
                }
            }
            _ => {}
        }
    }
    out
}

/// Names by line, inside one another by how far they are indented.
#[derive(Default)]
struct Outline {
    found: Vec<Symbol>,
    stack: Vec<(usize, String)>,
}

impl Outline {
    fn add(&mut self, level: usize, at: Pos, name: &str, icon: &'static str) {
        self.stack.retain(|s| s.0 < level);
        self.found.push(Symbol {
            name: name.to_owned(),
            within: self.stack.last().map(|s| s.1.clone()).unwrap_or_default(),
            at,
            icon,
        });
        self.stack.push((level, name.to_owned()));
    }
}

/// Columns of space before the text.
fn margin(line: &str) -> usize {
    line.chars().take_while(|c| matches!(c, ' ' | '\t')).count()
}

fn headings(lines: &[&str]) -> Vec<Symbol> {
    let mut out = Outline::default();
    let mut fence: Option<&str> = None;
    for (i, line) in lines.iter().enumerate() {
        let text = line.trim();
        let mark = ["```", "~~~"].into_iter().find(|m| text.starts_with(m));
        if let Some(mark) = mark {
            fence = match fence {
                None => Some(mark),
                Some(open) if open == mark => None,
                open => open,
            };
            continue;
        }
        let level = text.bytes().take_while(|b| *b == b'#').count();
        let name = &text[level..];
        if fence.is_none() && (1..=6).contains(&level) && name.starts_with([' ', '\t']) {
            let name = name.trim_end_matches('#').trim();
            out.add(level, Pos::new(i, margin(line)), name, RULE);
        }
    }
    out.found
}

fn yaml(lines: &[&str]) -> Vec<Symbol> {
    let mut out = Outline::default();
    // Lines indented more than this belong to a block of text.
    let mut text_of: Option<usize> = None;
    for (i, line) in lines.iter().enumerate() {
        let mut at = margin(line);
        let rest = line.trim();
        if rest.is_empty() || text_of.is_some_and(|t| at > t) {
            continue;
        }
        text_of = None;
        let mut key = rest;
        while let Some(item) = key.strip_prefix("- ") {
            let item = item.trim_start();
            at += key.len() - item.len();
            key = item;
        }
        let quoted = key.starts_with(['"', '\'']);
        if key.starts_with(['#', '{', '[', '&', '*', '!', '|', '>', '%']) {
            continue;
        }
        let from = if quoted {
            key[1..].find(&key[..1]).map_or(0, |n| n + 2)
        } else {
            0
        };
        let ends = |n: &(usize, &str)| {
            let after = key[from + n.0 + 1..].chars().next();
            after.is_none_or(char::is_whitespace)
        };
        let Some((n, _)) = key[from..].match_indices(':').find(ends) else {
            continue;
        };
        let value = key[from + n + 1..].trim();
        let value = value.split(" #").next().unwrap_or("").trim_end();
        let block = value.trim_end_matches(|c: char| c.is_ascii_digit() || "+-".contains(c));
        if matches!(block, "|" | ">") {
            text_of = Some(at);
        }
        let name = key[..from + n].trim().trim_matches(['"', '\'']);
        out.add(at, Pos::new(i, at), name, KEY);
    }
    out.found
}

fn toml(lines: &[&str]) -> Vec<Symbol> {
    let mut out = Outline::default();
    let mut state = LineState::default();
    for (i, line) in lines.iter().enumerate() {
        let inside = state.inside();
        tokenize_line(line, Lang::Toml, &mut state);
        let text = line.trim();
        if inside || text.starts_with(['#', ';']) {
            continue;
        }
        let at = Pos::new(i, margin(line));
        if let Some(name) = text.strip_prefix('[') {
            let name = name.trim_start_matches('[');
            // An item of a list over several lines is no table.
            if let Some((name, rest)) = name.split_once(']')
                && matches!(
                    rest.trim_start_matches(']').trim_start().chars().next(),
                    None | Some('#')
                )
                && !name.contains(',')
            {
                out.add(0, at, name.trim(), TYPE);
            }
            continue;
        }
        let key = |c: char| c.is_alphanumeric() || "_-.\"' ".contains(c);
        if let Some((name, _)) = text.split_once('=')
            && name.chars().all(key)
        {
            out.add(1, at, name.trim(), KEY);
        }
    }
    out.found
}

/// Words that stand before a declaration.
fn before(word: &str) -> bool {
    matches!(
        word,
        "pub"
            | "export"
            | "public"
            | "private"
            | "protected"
            | "internal"
            | "fileprivate"
            | "static"
            | "async"
            | "unsafe"
            | "extern"
            | "abstract"
            | "final"
            | "open"
            | "override"
            | "inline"
            | "virtual"
            | "default"
            | "partial"
            | "sealed"
            | "data"
            | "suspend"
            | "local"
            | "mutating"
            | "readonly"
            | "crate"
            | "super"
            | "in"
            | "typedef"
            | "implicit"
            | "case"
            | "synchronized"
            | "constexpr"
            | "explicit"
            | "friend"
            | "native"
            | "companion"
            | "inner"
            | "annotation"
            | "indirect"
            | "base"
            | "required"
            | "convenience"
            | "new"
    )
}

fn declares(lang: Lang, word: &str) -> Option<&'static str> {
    let function = matches!(
        word,
        "fn" | "func" | "fun" | "function" | "def" | "defp" | "macro"
    );
    let kind = matches!(
        word,
        "struct"
            | "enum"
            | "trait"
            | "class"
            | "interface"
            | "protocol"
            | "extension"
            | "object"
            | "module"
            | "namespace"
            | "record"
            | "union"
            | "actor"
            | "message"
            | "service"
            | "defmodule"
            | "mixin"
    );
    match lang {
        _ if function => Some(FUNCTION),
        Lang::Shell | Lang::Sql => None,
        _ if kind => Some(TYPE),
        Lang::Rust | Lang::Go if word == "type" => Some(TYPE),
        Lang::Rust if word == "mod" => Some(TYPE),
        Lang::Generic if matches!(word, "typealias" | "mod" | "type") => Some(TYPE),
        _ => None,
    }
}

/// Words that a call or a block can start with, but no definition.
fn control(word: &str) -> bool {
    matches!(
        word,
        "if" | "else"
            | "for"
            | "foreach"
            | "while"
            | "do"
            | "switch"
            | "case"
            | "return"
            | "catch"
            | "throw"
            | "new"
            | "try"
            | "using"
            | "lock"
            | "when"
            | "until"
            | "elseif"
            | "await"
            | "yield"
            | "with"
            | "match"
            | "guard"
            | "defer"
            | "go"
            | "select"
            | "echo"
            | "print"
    )
}

/// The other languages: what follows `fn`, `class`, `def` and the like, and
/// functions that C and its relatives define without such a word.
fn declarations(lang: Lang, lines: &[&str]) -> Vec<Symbol> {
    let mut out = Outline::default();
    let mut state = LineState::default();
    for (i, line) in lines.iter().enumerate() {
        let inside = state.inside();
        let spans = tokenize_line(line, lang, &mut state);
        if inside || out.found.len() >= MOST {
            continue;
        }
        let quiet = spans
            .iter()
            .find(|s| matches!(s.kind, Ink::Comment | Ink::String));
        let code = &line[..quiet.map_or(line.len(), |s| s.start)];
        let level = margin(line);
        let mut found = |name: &str, at: usize, icon| {
            let col = line[..at].chars().count();
            out.add(level, Pos::new(i, col), name, icon);
        };
        let whole = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$');
        // Each word and where it starts.
        let mut words: Vec<(usize, &str)> = Vec::new();
        for (at, part) in code.char_indices().filter(|(at, c)| {
            let last = code[..*at].chars().next_back();
            whole(*c) && last.is_none_or(|l| !whole(l))
        }) {
            let _ = part;
            let end = code[at..]
                .find(|c| !whole(c))
                .map_or(code.len(), |n| at + n);
            words.push((at, &code[at..end]));
        }
        let Some(&(first_at, first)) = words.first() else {
            continue;
        };
        if first_at != line.len() - line.trim_start().len() {
            // A line that starts with a sign declares nothing, except
            // attributes and visibility marks before a word.
            if !line.trim_start().starts_with(['@', '#', '~']) {
                continue;
            }
        }
        let next = |at: usize, word: &str| code[at + word.len()..].trim_start();
        match lang {
            Lang::Nix => {
                let name = code.split('=').next().unwrap_or("").trim();
                let part = |c: char| whole(c) || matches!(c, '-' | '.' | '\'' | '"');
                if code.contains('=')
                    && !code.contains("==")
                    && !name.is_empty()
                    && name.chars().all(part)
                {
                    found(name, first_at, KEY);
                }
                continue;
            }
            Lang::Sql => {
                if !first.eq_ignore_ascii_case("create") {
                    continue;
                }
                let kind = words.iter().position(|w| {
                    let w = w.1.to_ascii_lowercase();
                    let kinds = [
                        "table",
                        "view",
                        "function",
                        "index",
                        "trigger",
                        "procedure",
                        "type",
                    ];
                    kinds.contains(&w.as_str())
                });
                let small =
                    |w: &str| ["if", "not", "exists"].contains(&w.to_ascii_lowercase().as_str());
                let name = kind.and_then(|k| words[k + 1..].iter().find(|w| !small(w.1)));
                if let Some((at, name)) = name {
                    found(name, *at, TYPE);
                }
                continue;
            }
            Lang::Shell if next(first_at, first).starts_with("()") => {
                found(first, first_at, FUNCTION);
                continue;
            }
            _ => {}
        }
        let mut n = 0;
        // `const fn` is a function, `const N` a value.
        let value = |n: usize| {
            let word = words[n].1;
            let known = match lang {
                Lang::Rust => matches!(word, "const" | "static"),
                Lang::Go => level == 0 && matches!(word, "const" | "var"),
                Lang::Generic => matches!(word, "val" | "const"),
                _ => false,
            };
            known
                && words
                    .get(n + 1)
                    .is_some_and(|w| declares(lang, w.1).is_none())
        };
        while n < words.len() && declares(lang, words[n].1).is_none() {
            if value(n) || !(before(words[n].1) || matches!(words[n].1, "const" | "static")) {
                break;
            }
            n += 1;
        }
        let Some(&(at, word)) = words.get(n) else {
            continue;
        };
        let after = words.get(n + 1).copied();
        if lang == Lang::Rust && word == "impl" {
            let head = code[at..].split('{').next().unwrap_or("");
            let head = head.split(" where ").next().unwrap_or("");
            found(&squeeze(head), at, TYPE);
            continue;
        }
        if lang == Lang::Rust && word == "macro_rules" {
            if let Some((at, name)) = after {
                found(name, at, FUNCTION);
            }
            continue;
        }
        if value(n) {
            let skip = |w: &&(usize, &str)| w.1 != "mut";
            let name = words[n + 1..].iter().find(skip);
            if let Some(&(at, name)) = name.filter(|w| w.1 != "_") {
                found(name, at, VALUE);
            }
            continue;
        }
        if let Some(icon) = declares(lang, word) {
            // Go's receiver, and an `enum class`.
            let receiver = next(at, word).starts_with('(') && lang == Lang::Go;
            let close = code[at..].find(')').map(|n| at + n);
            let name = if receiver {
                close.and_then(|c| words.iter().find(|w| w.0 > c))
            } else {
                let more = |w: &&(usize, &str)| {
                    !matches!(w.1, "class" | "struct" | "interface" | "self" | "object")
                };
                words[n + 1..].iter().find(more)
            };
            // `struct point *make(…)` and `struct point p;` use one.
            let uses = lang == Lang::C && code.trim_end().ends_with(';') && !code.contains('{');
            if let Some(&(at, name)) = name
                && !(icon == TYPE && (uses || lang == Lang::C && code.contains('(')))
            {
                found(name, at, icon);
                continue;
            }
        }
        if !matches!(lang, Lang::C | Lang::Generic) || words.iter().take(1).any(|w| control(w.1)) {
            continue;
        }
        // `int main(void) {`: words, a name and its parameters.
        let Some(open) = code.find('(') else {
            continue;
        };
        let end = code.trim_end();
        let head = &code[..open];
        let name = words
            .iter()
            .rfind(|w| w.0 + w.1.len() == head.trim_end().len());
        if let Some(&(at, name)) = name
            && at > first_at
            && !control(name)
            && !head.contains(['=', '.', '"', '+', '|', '!'])
            && (end.ends_with(['{', ')', ',', '(']) || end.ends_with("const"))
            && !end.starts_with('#')
        {
            found(name, at, FUNCTION);
        }
    }
    out.found
}

#[cfg(test)]
mod tests;
