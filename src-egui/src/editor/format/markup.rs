//! HTML, indented by its elements. Scripts, styles, `<pre>` and
//! `<textarea>` keep every character, line breaks and spaces included.
use super::sheet::{Base, Sheet, blank};
use crate::editor::indent::Indent;
use crate::editor::language::void;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// `<name`.
    Open,
    Attr,
    /// A quoted value.
    Value,
    /// The `>` of an opening tag.
    End,
    /// `/>`.
    Shut,
    /// `</name>`.
    Close,
    Comment,
    Text,
    /// What an element holds that is not markup.
    Raw,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token {
    pub kind: Kind,
    pub start: usize,
    pub end: usize,
}

impl Token {
    /// The element an opening or closing tag names, in small letters.
    pub fn name(&self, text: &str) -> String {
        let tag = text[self.start..self.end].trim_start_matches(['<', '/']);
        let end = tag.find(|c: char| c == '>' || c.is_whitespace());
        tag[..end.unwrap_or(tag.len())].to_ascii_lowercase()
    }
}

fn find(b: &[u8], from: usize, what: &[u8]) -> Option<usize> {
    let at = |w: &[u8]| w.eq_ignore_ascii_case(what);
    b.get(from..)?
        .windows(what.len())
        .position(at)
        .map(|n| from + n)
}

/// Every token, and where a tag, quote or comment is left open.
pub fn lex(text: &str) -> (Vec<Token>, Option<usize>) {
    let b = text.as_bytes();
    let mut out: Vec<Token> = Vec::new();
    // The opening tag being read.
    let mut tag: Option<Token> = None;
    let mut i = 0;
    let space = |c: u8| c == b'\n' || blank(c as char);
    while i < b.len() {
        let start = i;
        let c = b[i];
        let next = b.get(i + 1).copied().unwrap_or(0);
        if space(c) {
            i += 1;
            continue;
        }
        let after = |what: &[u8]| find(b, start, what).map(|n| n + what.len());
        let mut raw = None;
        let (kind, end) = if let Some(open) = tag {
            match c {
                b'>' => {
                    tag = None;
                    let name = open.name(text);
                    if matches!(name.as_str(), "script" | "style" | "pre" | "textarea") {
                        raw = Some(format!("</{name}"));
                    }
                    (Kind::End, Some(i + 1))
                }
                b'/' if next == b'>' => {
                    tag = None;
                    (Kind::Shut, Some(i + 2))
                }
                b'"' | b'\'' => (Kind::Value, find(b, i + 1, &[c]).map(|n| n + 1)),
                _ => {
                    let stop = |n: &usize| {
                        space(b[*n])
                            || b">=\"'".contains(&b[*n])
                            || b[*n] == b'/' && b.get(n + 1) == Some(&b'>')
                    };
                    (
                        Kind::Attr,
                        Some((i + 1..b.len()).find(stop).unwrap_or(b.len())),
                    )
                }
            }
        } else if b[i..].starts_with(b"<!--") {
            (Kind::Comment, after(b"-->"))
        } else if c == b'<' && next == b'?' {
            (Kind::Text, after(b"?>"))
        } else if c == b'<' && next == b'!' {
            (Kind::Text, after(b">"))
        } else if c == b'<' && next == b'/' {
            (Kind::Close, after(b">"))
        } else if c == b'<' && next.is_ascii_alphabetic() {
            let stop = |n: &usize| {
                space(b[*n]) || b[*n] == b'>' || b[*n] == b'/' && b.get(n + 1) == Some(&b'>')
            };
            let end = (i + 1..b.len()).find(stop).unwrap_or(b.len());
            tag = Some(Token {
                kind: Kind::Open,
                start,
                end,
            });
            (Kind::Open, Some(end))
        } else {
            let stop = |n: &usize| space(b[*n]) || b[*n] == b'<';
            (
                Kind::Text,
                Some((i + 1..b.len()).find(stop).unwrap_or(b.len())),
            )
        };
        let Some(end) = end else {
            return (out, Some(start));
        };
        out.push(Token { kind, start, end });
        i = end;
        if let Some(close) = raw {
            let Some(end) = find(b, i, close.as_bytes()) else {
                return (out, Some(start));
            };
            if end > i {
                out.push(Token {
                    kind: Kind::Raw,
                    start: i,
                    end,
                });
            }
            i = end;
        }
    }
    (out, tag.map(|t| t.start))
}

/// Elements whose closing tag may be left out.
fn optional(name: &str) -> bool {
    matches!(
        name,
        "li" | "p"
            | "dt"
            | "dd"
            | "option"
            | "optgroup"
            | "tr"
            | "td"
            | "th"
            | "thead"
            | "tbody"
            | "tfoot"
            | "colgroup"
            | "html"
            | "head"
            | "body"
            | "rt"
            | "rp"
    )
}

/// Does an opening `new` end the element `top` that is still open?
fn ends(top: &str, new: &str) -> bool {
    match new {
        "li" => matches!(top, "li" | "p"),
        "dt" | "dd" => matches!(top, "dt" | "dd" | "p"),
        "option" => top == "option",
        "optgroup" => matches!(top, "option" | "optgroup"),
        "td" | "th" => matches!(top, "td" | "th" | "p"),
        "tr" => matches!(top, "td" | "th" | "tr" | "p"),
        "tbody" | "tfoot" | "thead" => {
            matches!(top, "td" | "th" | "tr" | "thead" | "tbody" | "tfoot" | "p")
        }
        "body" => top == "head",
        "p" | "div" | "ul" | "ol" | "dl" | "table" | "section" | "article" | "aside" | "nav"
        | "header" | "footer" | "main" | "form" | "fieldset" | "figure" | "blockquote" | "pre"
        | "hr" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "address" | "details" => top == "p",
        _ => false,
    }
}

/// Elements that sit in a line of text and are broken wherever it is.
fn inline(name: &str) -> bool {
    matches!(
        name,
        "a" | "abbr"
            | "b"
            | "cite"
            | "code"
            | "em"
            | "i"
            | "kbd"
            | "label"
            | "mark"
            | "q"
            | "s"
            | "small"
            | "span"
            | "strong"
            | "sub"
            | "sup"
            | "time"
            | "u"
            | "var"
    )
}

struct Node {
    name: String,
    start: usize,
    base: Base,
    /// What is in it goes one level in.
    deeper: bool,
}

/// The columns of a child of the innermost element that counts. The parts of
/// `<html>` may be flush with it, as the author had them.
fn level(nodes: &[Node], was: usize, unit: usize) -> usize {
    match nodes.iter().rfind(|n| n.deeper) {
        None => 0,
        Some(n) if n.name == "html" && was <= n.base.was => n.base.now,
        Some(n) => n.base.now + unit,
    }
}

pub(super) fn format(text: &str, indent: Indent) -> Result<Vec<String>, usize> {
    let (tokens, broken) = lex(text);
    if let Some(at) = broken {
        return Err(at);
    }
    let mut sheet = Sheet::new(text, indent);
    let unit = sheet.unit();
    let mut nodes: Vec<Node> = Vec::new();
    let mut tag: Option<Node> = None;
    let mut here = Base::default();
    let mut last = None;
    for t in &tokens {
        let (line, end) = sheet.cover(t.start, t.end);
        if t.kind == Kind::Raw {
            // The space before the closing tag is part of it.
            let end = sheet.line(t.end);
            if end > line {
                sheet.stay(end);
            }
            last = Some(end);
            continue;
        }
        let leads = last.is_none_or(|l| line > l);
        last = Some(end);
        let name = match t.kind {
            Kind::Open | Kind::Close => t.name(text),
            _ => String::new(),
        };
        if t.kind == Kind::Open {
            while nodes.last().is_some_and(|n| ends(&n.name, &name)) {
                nodes.pop();
            }
        }
        let closed = if t.kind == Kind::Close && !void(&name) {
            let at = nodes.iter().rposition(|n| n.name == name).ok_or(t.start)?;
            if nodes[at + 1..].iter().any(|n| !optional(&n.name)) {
                return Err(t.start);
            }
            nodes.truncate(at + 1);
            nodes.pop()
        } else {
            None
        };
        if leads {
            let was = (!sheet.stays(line)).then(|| sheet.was(line));
            let cols = was.unwrap_or(0);
            let now = match (&closed, &tag) {
                (Some(node), _) => node.base.now,
                (_, Some(tag)) if matches!(t.kind, Kind::End | Kind::Shut) => {
                    tag.base.carry(cols, 0)
                }
                (_, Some(tag)) => tag.base.carry(cols, unit),
                _ => level(&nodes, cols, unit),
            };
            here = Base {
                was: was.unwrap_or(now),
                now,
            };
            sheet.place(line, now);
        }
        match t.kind {
            Kind::Open => {
                tag = Some(Node {
                    deeper: leads || !inline(&name),
                    name,
                    start: t.start,
                    base: here,
                });
            }
            Kind::End => {
                if let Some(node) = tag.take() {
                    here = node.base;
                    if !void(&node.name) {
                        nodes.push(node);
                    }
                }
            }
            Kind::Shut => {
                if let Some(node) = tag.take() {
                    here = node.base;
                }
            }
            _ => {}
        }
        if let Some(node) = closed {
            here = node.base;
        }
    }
    match nodes.iter().rfind(|n| !optional(&n.name)) {
        Some(node) => Err(node.start),
        None => Ok(sheet.finish()),
    }
}
