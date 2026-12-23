//! Shell: commands, options and arguments each have a colour of their own.
use super::Out;
use crate::ui::syntax::{Kind, Span};

const KEYWORDS: [&str; 16] = [
    "if", "then", "elif", "else", "fi", "for", "in", "do", "done", "while", "until", "case",
    "esac", "function", "select", "time",
];

pub(super) fn retag(line: &str, spans: &[Span], out: &mut Out) {
    // The next word is a command.
    let mut command = true;
    // Inside `[ … ]`.
    let mut test = false;
    // The word `for` names.
    let mut naming = false;
    let mut at = 0;
    while at < line.len() {
        let rest = &line[at..];
        let span = spans.iter().find(|s| s.start <= at && at < s.end);
        if let Some(s) = span.filter(|s| {
            matches!(s.kind, Kind::Comment | Kind::String)
                || matches!(s.kind, Kind::Variable) && line[s.start..].starts_with('$')
        }) {
            if s.kind == Kind::Comment || s.kind == Kind::String {
                out.to(at, s.end, s.kind);
            } else {
                variable(line, at, s.end, out);
            }
            at = s.end;
            command = false;
            continue;
        }
        let c = rest.chars().next().unwrap_or(' ');
        if c.is_whitespace() {
            let kind = out.0.last().map_or(Kind::Plain, |s| s.kind);
            out.to(at, at + c.len_utf8(), kind);
            at += c.len_utf8();
            continue;
        }
        if matches!(c, '|' | '&' | ';' | '<' | '>' | '(' | ')' | '{' | '}' | '!') {
            out.to(at, at + 1, Kind::Operator);
            command = matches!(c, '|' | '&' | ';' | '(' | '{' | '!');
            at += 1;
            continue;
        }
        let end = rest
            .char_indices()
            .find(|&(i, c)| {
                c.is_whitespace()
                    || matches!(c, '|' | '&' | ';' | '<' | '>' | '(' | ')' | '"' | '\'')
                    || c == '$' && i > 0
            })
            .map_or(rest.len(), |(i, _)| i.max(1));
        let word = &rest[..end];
        let assigned = word.find('=').filter(|&i| {
            i > 0
                && command
                && word[..i]
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '+'))
        });
        if let Some(i) = assigned {
            out.to(at, at + i, Kind::Variable);
            out.to(at + i, at + i + 1, Kind::Operator);
            out.to(at + i + 1, at + end, Kind::String);
            // `A=1 command`; an empty value goes on in the next span.
            at += end;
            continue;
        }
        let kind = match word {
            "[" | "[[" => {
                test = true;
                Kind::Operator
            }
            "]" | "]]" => {
                test = false;
                Kind::Operator
            }
            _ if KEYWORDS.contains(&word) && (command || matches!(word, "in" | "do")) => {
                naming = matches!(word, "for" | "select");
                command = !matches!(word, "for" | "in" | "case" | "select" | "function");
                out.to(at, at + end, Kind::Keyword);
                at += end;
                continue;
            }
            _ if naming => {
                naming = false;
                Kind::Variable
            }
            _ if test && word.starts_with(['-', '=', '!']) => Kind::Operator,
            _ if command => Kind::Function,
            _ if word.starts_with('-') && word.len() > 1 => Kind::Number,
            _ if word.bytes().all(|b| b.is_ascii_digit()) => Kind::Number,
            _ => Kind::String,
        };
        out.to(at, at + end, kind);
        command = false;
        at += end;
    }
}

/// `$name`, or `${name%.txt}` in its parts.
fn variable(line: &str, from: usize, to: usize, out: &mut Out) {
    let text = &line[from..to];
    if !text.starts_with("${") {
        out.to(from, to, Kind::Variable);
        return;
    }
    for (i, c) in text.char_indices() {
        let kind = match c {
            '$' if i == 0 => Kind::Operator,
            '{' | '}' | '%' | '#' | ':' | '/' | '-' | '=' | '+' | '?' | '@' => Kind::Operator,
            '.' | '*' => Kind::String,
            _ => Kind::Variable,
        };
        out.to(from + i, from + i + c.len_utf8(), kind);
    }
}
