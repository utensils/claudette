//! CSS, SCSS and Less, tokenized by the highlighter and indented by blocks.
use super::sheet::{Base, Sheet, blank};
use crate::editor::indent::Indent;
use crate::ui::syntax::{Kind as Ink, Lang, LineState, tokenize_line};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Open(u8),
    /// The bracket of `#{…}` or `@{…}`, which holds a value.
    Hole,
    Close(u8),
    Comma,
    Semi,
    Comment,
    /// A string or an address, as a whole.
    Text,
    Word,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token {
    pub kind: Kind,
    pub start: usize,
    pub end: usize,
}

/// Every token, and where a quote or comment is left open. `text` is the
/// lines joined with line breaks.
pub fn tokens(lines: &[String], text: &str) -> (Vec<Token>, Option<usize>) {
    let mut out: Vec<Token> = Vec::new();
    let mut state = LineState::default();
    let mut from = 0;
    for line in lines {
        let mut goes_on = state.inside();
        let spans = tokenize_line(line, Lang::Css, &mut state);
        for s in &spans {
            let (start, end) = (from + s.start, from + s.end);
            let whole = match s.kind {
                Ink::Comment => Some(Kind::Comment),
                Ink::String | Ink::Escape => Some(Kind::Text),
                _ => None,
            };
            if let Some(kind) = whole {
                let more = |t: &&mut Token| {
                    goes_on || kind == Kind::Text && t.kind == kind && t.end == start
                };
                match out.last_mut().filter(more) {
                    Some(t) => t.end = end,
                    None => out.push(Token { kind, start, end }),
                }
                goes_on = false;
                continue;
            }
            goes_on = false;
            let mut word: Option<usize> = None;
            for (at, c) in text[start..end].char_indices() {
                let at = start + at;
                let kind = match (s.kind, c) {
                    (Ink::Bracket(_), '(') => Kind::Open(b'('),
                    (Ink::Bracket(_), '[') => Kind::Open(b'['),
                    (Ink::Bracket(_), '{') => {
                        let hole = out.last().is_some_and(|t| {
                            t.end == at && text[t.start..t.end].ends_with(['#', '@'])
                        });
                        if hole { Kind::Hole } else { Kind::Open(b'{') }
                    }
                    (Ink::Bracket(_), ')') => Kind::Close(b'('),
                    (Ink::Bracket(_), ']') => Kind::Close(b'['),
                    (Ink::Bracket(_), '}') => Kind::Close(b'{'),
                    (Ink::Delimiter, ',') => Kind::Comma,
                    (Ink::Delimiter, ';') => Kind::Semi,
                    _ if blank(c) => {
                        word = None;
                        continue;
                    }
                    _ => Kind::Word,
                };
                let end = at + c.len_utf8();
                if kind == Kind::Word && word.is_some() {
                    if let Some(t) = out.last_mut() {
                        t.end = end;
                    }
                    continue;
                }
                word = (kind == Kind::Word).then_some(at);
                out.push(Token {
                    kind,
                    start: at,
                    end,
                });
            }
        }
        // The highlighter gives up on an open quote at the end of the line.
        if let (Some(s), Some(t)) = (spans.last(), out.last())
            && matches!(s.kind, Ink::String | Ink::Escape)
            && !state.inside()
        {
            let string = &text[t.start..t.end];
            let quote = string.chars().next().filter(|c| matches!(c, '"' | '\''));
            let closed = |q: char| string.len() > 1 && string.ends_with(q) && s.kind == Ink::String;
            if quote.is_some_and(|q| !closed(q)) {
                return (out, Some(from + s.start));
            }
        }
        from += line.len() + 1;
    }
    let open = state.inside().then(|| out.last().map_or(0, |t| t.start));
    (out, open)
}

fn unpaired(tokens: &[Token]) -> Option<usize> {
    let mut open = Vec::new();
    for t in tokens {
        match t.kind {
            Kind::Open(c) => open.push((c, t.start)),
            Kind::Hole => open.push((b'{', t.start)),
            Kind::Close(c) if open.pop().is_none_or(|o| o.0 != c) => return Some(t.start),
            _ => {}
        }
    }
    open.last().map(|o| o.1)
}

struct Frame {
    root: bool,
    /// Its closing bracket ends the statement around it.
    block: bool,
    base: Base,
    /// The statement being read, and whether it is a selector.
    stmt: Option<(Base, bool)>,
    comma: bool,
}

/// Does a block follow what starts at `i`, and not a value?
fn selects(tokens: &[Token], text: &str, i: usize) -> bool {
    let mut depth = 0;
    for t in &tokens[i..] {
        match t.kind {
            Kind::Open(b'{') if depth == 0 => return !text[tokens[i].start..].starts_with('@'),
            Kind::Open(_) | Kind::Hole => depth += 1,
            Kind::Close(_) if depth == 0 => return false,
            Kind::Close(_) => depth -= 1,
            Kind::Semi if depth == 0 => return false,
            _ => {}
        }
    }
    false
}

pub(super) fn format(lines: &[String], text: &str, indent: Indent) -> Result<Vec<String>, usize> {
    let (tokens, broken) = tokens(lines, text);
    if let Some(at) = broken.or_else(|| unpaired(&tokens)) {
        return Err(at);
    }
    let mut sheet = Sheet::new(text, indent);
    let unit = sheet.unit();
    let frame = |root, block, base| Frame {
        root,
        block,
        base,
        stmt: None,
        comma: false,
    };
    let mut stack = vec![frame(true, true, Base::default())];
    let mut comments: Vec<usize> = Vec::new();
    let mut here = Base::default();
    let mut last = None;
    for (i, t) in tokens.iter().enumerate() {
        let (line, end) = sheet.cover(t.start, t.end);
        if t.kind == Kind::Comment {
            if sheet.leads(t.start) {
                comments.push(line);
            }
            continue;
        }
        let Some(f) = stack.last_mut() else {
            return Err(t.start);
        };
        let level = if f.root { 0 } else { f.base.now + unit };
        let leads = last.is_none_or(|l| line > l);
        last = Some(end);
        let closes = matches!(t.kind, Kind::Close(_));
        if leads {
            let was = (!sheet.stays(line)).then(|| sheet.was(line));
            let now = match f.stmt {
                _ if closes => f.base.now,
                None => level,
                Some((base, _)) if t.kind == Kind::Open(b'{') => base.now,
                // The next selector of a list.
                Some((base, true)) if f.comma => base.now,
                Some((base, true)) => base.carry(was.unwrap_or(0), 0),
                Some((base, false)) => base.carry(was.unwrap_or(0), unit),
            };
            for c in comments.drain(..).filter(|c| *c < line) {
                sheet.place(c, if closes { level } else { now });
            }
            here = Base {
                was: was.unwrap_or(now),
                now,
            };
            sheet.place(line, now);
        }
        if !closes && f.stmt.is_none() {
            f.stmt = Some((here, selects(&tokens, text, i)));
        }
        f.comma = t.kind == Kind::Comma;
        match t.kind {
            Kind::Open(b'{') => {
                // Under the statement, however many lines it took.
                let base = f.stmt.map_or(here, |s| s.0);
                stack.push(frame(false, true, base));
            }
            Kind::Open(_) => stack.push(frame(false, false, here)),
            Kind::Hole => stack.push(frame(false, false, here)),
            Kind::Close(_) => {
                if let Some(f) = stack.pop() {
                    here = f.base;
                    if f.block
                        && let Some(outer) = stack.last_mut()
                    {
                        outer.stmt = None;
                    }
                }
            }
            Kind::Semi => f.stmt = None,
            // Arguments and map entries are statements of their own.
            Kind::Comma if !f.block => f.stmt = None,
            _ => {}
        }
    }
    for c in comments {
        sheet.place(c, 0);
    }
    Ok(sheet.finish())
}
