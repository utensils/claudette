//! JSON with comments: its tokens, and the layout the formatter
//! gives them. Keys, numbers and strings are copied, never read as values.
use crate::editor::indent::Indent;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Open(u8),
    Close(u8),
    Colon,
    Comma,
    /// Double quoted.
    String,
    /// A number, a literal, or something that is not JSON.
    Word,
    LineComment,
    BlockComment,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token {
    pub kind: Kind,
    pub start: usize,
    pub end: usize,
    /// Its closing quote or `*/` is missing.
    pub cut: bool,
}

pub fn tokens(text: &str) -> Vec<Token> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let start = i;
        let mut cut = false;
        let next = b.get(i + 1).copied();
        i += 1;
        let kind = match b[start] {
            b' ' | b'\t' | b'\r' | b'\n' => continue,
            c @ (b'{' | b'[') => Kind::Open(c),
            b'}' => Kind::Close(b'{'),
            b']' => Kind::Close(b'['),
            b':' => Kind::Colon,
            b',' => Kind::Comma,
            b'/' if next == Some(b'/') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
                if b[i - 1] == b'\r' {
                    i -= 1;
                }
                Kind::LineComment
            }
            b'/' if next == Some(b'*') => {
                let end = text[start + 2..].find("*/");
                cut = end.is_none();
                i = end.map_or(b.len(), |n| start + 2 + n + 2);
                Kind::BlockComment
            }
            q @ (b'"' | b'\'') => {
                cut = true;
                while i < b.len() && !matches!(b[i], b'\n' | b'\r') {
                    if b[i] == b'\\' && i + 1 < b.len() && !matches!(b[i + 1], b'\n' | b'\r') {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    if b[i - 1] == q {
                        cut = false;
                        break;
                    }
                }
                if q == b'"' { Kind::String } else { Kind::Word }
            }
            _ => {
                let ends = |i: usize| {
                    b" \t\r\n{}[]:,\"'".contains(&b[i])
                        || b[i] == b'/' && matches!(b.get(i + 1), Some(b'/' | b'*'))
                };
                while i < b.len() && !ends(i) {
                    i += 1;
                }
                Kind::Word
            }
        };
        out.push(Token {
            kind,
            start,
            end: i,
            cut,
        });
    }
    out
}

/// Where a bracket or quote has no partner.
fn unpaired(tokens: &[Token]) -> Option<usize> {
    let mut open = Vec::new();
    for t in tokens {
        match t.kind {
            _ if t.cut => return Some(t.start),
            Kind::Open(c) => open.push((c, t.start)),
            Kind::Close(c) if open.pop().is_none_or(|o| o.0 != c) => return Some(t.start),
            _ => {}
        }
    }
    open.last().map(|o| o.1)
}

pub(super) fn format(text: &str, indent: Indent) -> Result<Vec<String>, usize> {
    let tokens = tokens(text);
    if let Some(at) = unpaired(&tokens) {
        return Err(at);
    }
    let comment = |k: Kind| matches!(k, Kind::LineComment | Kind::BlockComment);
    let mut out = String::with_capacity(text.len() * 2);
    let mut depth = 0;
    let mut prev: Option<Token> = None;
    // An entry comes next, with nothing but comments beside the last token.
    let mut due = false;
    for t in tokens {
        // A bracket and what opens it are on one level.
        if matches!(t.kind, Kind::Close(_)) {
            depth -= 1;
        }
        if let Some(p) = prev {
            let broken = text[p.end..t.start].contains('\n');
            let own_line = match (p.kind, t.kind) {
                (Kind::LineComment, _) => true,
                // A comment stays beside what it was written beside.
                (_, k) if comment(k) => {
                    due &= !broken;
                    broken
                }
                (Kind::Open(_), Kind::Close(_)) => false,
                (_, Kind::Close(_)) => true,
                _ if due => true,
                (_, Kind::Colon | Kind::Comma) | (Kind::Colon, _) => false,
                // After a comment, or a missing comma.
                _ => broken,
            };
            let space = match (p.kind, t.kind) {
                (Kind::Open(_), Kind::Close(_)) | (_, Kind::Comma) => false,
                (Kind::BlockComment, _) => true,
                (_, k) if comment(k) => true,
                (_, Kind::Colon) => false,
                _ => true,
            };
            if own_line {
                out.push('\n');
                for _ in 0..depth {
                    out.push_str(indent.unit());
                }
            } else if space {
                out.push(' ');
            }
        }
        out.push_str(&text[t.start..t.end]);
        due = matches!(t.kind, Kind::Open(_) | Kind::Comma) || due && comment(t.kind);
        if matches!(t.kind, Kind::Open(_)) {
            depth += 1;
        }
        prev = Some(t);
    }
    // A file that ends its last line still does.
    if text.ends_with('\n') && prev.is_some() {
        out.push('\n');
    }
    let line = |l: &str| l.strip_suffix('\r').unwrap_or(l).to_owned();
    Ok(out.split('\n').map(line).collect())
}
