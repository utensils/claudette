//! Markdown source in chat code blocks: the
//! marks stand out and the text stays plain. The editor paints whole
//! headings, links and code spans instead, so it keeps the shared spans.
use super::Out;
use crate::ui::syntax::{Kind, Lang, LineState, Span, tokenize_line};

pub(super) fn retag(line: &str, spans: &[Span], out: &mut Out) {
    for span in spans {
        split(line, span, out);
    }
}

fn split(line: &str, s: &Span, out: &mut Out) {
    let text = &line[s.start..s.end];
    let run = |c: char| text.chars().take_while(|&x| x == c).count();
    match s.kind {
        Kind::Keyword if text.starts_with('#') => {
            let marks = run('#');
            out.to(s.start, s.start + marks, Kind::Operator);
            let at = s.start + marks;
            // The leading space keeps a list mark in a heading from counting.
            let inner = tokenize_line(&line[at..s.end], Lang::Markdown, &mut LineState::default());
            for span in inner {
                let span = Span {
                    start: at + span.start,
                    end: at + span.end,
                    kind: span.kind,
                };
                split(line, &span, out);
            }
        }
        Kind::Type => {
            let marks = text
                .find(|c| c != '*' && c != '_')
                .unwrap_or(text.len())
                .min(3);
            out.wrapped(s, marks, marks, Kind::Plain);
        }
        Kind::String | Kind::Variable => {
            let c = text.trim_start().chars().next().unwrap_or(' ');
            let lead = text.len() - text.trim_start().len();
            let marks = text[lead..].chars().take_while(|&x| x == c).count();
            if !matches!(c, '`' | '~') {
                out.to(s.start, s.end, Kind::Plain);
            } else if text.len() > lead + marks && text.ends_with('`') {
                out.wrapped(s, marks, marks, Kind::Plain);
            } else {
                let a = s.start + lead;
                out.to(s.start, a, Kind::Plain);
                out.to(a, a + marks, Kind::Operator);
                out.to(a + marks, s.end, Kind::Plain);
            }
        }
        Kind::Function => link(text, s, out),
        Kind::Escape => out.to(s.start, s.end, Kind::Number),
        Kind::Operator
            if text
                .trim()
                .chars()
                .all(|c| matches!(c, '-' | '*' | '_' | '=')) =>
        {
            // A lone mark opens a list item; three or more are a rule.
            let rule = text.chars().filter(|c| !c.is_whitespace()).count() > 2;
            let kind = if rule { Kind::Plain } else { Kind::Operator };
            out.to(s.start, s.end, kind);
        }
        Kind::Keyword | Kind::Tag | Kind::Bracket(_) => out.to(s.start, s.end, Kind::Plain),
        kind => out.to(s.start, s.end, kind),
    }
}

/// `[text](url)`, `![alt](src)`, `[text][ref]`, `[ref]: url`, `<url>`.
fn link(text: &str, s: &Span, out: &mut Out) {
    let (Some(open), Some(close)) = (text.find('['), text.find(']')) else {
        out.wrapped(s, 1, 1, Kind::Plain);
        return;
    };
    let at = |i: usize| s.start + i;
    let rest = close + 1;
    let definition = text[rest..].starts_with(':');
    let label = if definition {
        Kind::Number
    } else {
        Kind::String
    };
    out.to(s.start, at(open + 1), Kind::Operator);
    out.to(at(open + 1), at(close), label);
    let marks = usize::from(rest < text.len());
    out.to(at(close), at(rest + marks), Kind::Operator);
    if definition || marks == 0 {
        out.to(at(rest + marks), s.end, Kind::Plain);
    } else {
        out.to(at(rest + 1), s.end - 1, Kind::Plain);
        out.to(s.end - 1, s.end, Kind::Operator);
    }
}

#[cfg(test)]
mod tests {
    use super::super::tokenize_shiki;
    use super::*;

    /// `o` operator, `s` string, `n` number, `.` plain; one mark a byte.
    fn marks(line: &str) -> String {
        let spans = tokenize_shiki(line, Lang::Markdown, &mut LineState::default());
        spans
            .iter()
            .flat_map(|s| {
                let c = match s.kind {
                    Kind::Operator => 'o',
                    Kind::String => 's',
                    Kind::Number => 'n',
                    Kind::Plain => '.',
                    _ => '?',
                };
                std::iter::repeat_n(c, s.end - s.start)
            })
            .collect()
    }

    /// A captured sample.
    #[test]
    fn marks_stand_out_and_text_stays_plain() {
        for (line, want) in [
            ("# Title here", "o..........."),
            ("## Sub *em* text", "oo.....o..o....."),
            ("**bold** and _it_", "oo....oo.....o..o"),
            ("a `code` b", "..o....o.."),
            ("[link](https://e.co)", "ossssoo............o"),
            ("<https://e.co>", "o............o"),
            ("- item", "o....."),
            ("1. first", "oo......"),
            ("- [ ] todo", "o........."),
            ("> quote", "o......"),
            ("---", "..."),
            ("|---|", "ooooo"),
            ("| a |", "o...o"),
            ("```rust", "ooo...."),
            ("![pic](a.png)", "oosssoo.....o"),
            ("\\* esc <b>x</b>", "nn............."),
            ("[ref]: https://e.co", "onnnoo............."),
        ] {
            assert_eq!(marks(line), want, "{line}");
        }
    }

    #[test]
    fn a_fence_keeps_its_state_and_c_is_untouched() {
        let mut st = LineState::default();
        tokenize_shiki("```rust", Lang::Markdown, &mut st);
        let body = tokenize_shiki("let `x` = 1;", Lang::Markdown, &mut st);
        assert!(body.iter().all(|s| s.kind == Kind::Plain));
        let (mut a, mut b) = (LineState::default(), LineState::default());
        let src = "int x = 1; // é";
        assert_eq!(
            tokenize_shiki(src, Lang::C, &mut a),
            tokenize_line(src, Lang::C, &mut b)
        );
        for odd in ["#", "**", "[é](ü)", "[a][b]", "```", "# é *ü*", "[x]:"] {
            let spans = tokenize_shiki(odd, Lang::Markdown, &mut LineState::default());
            let mut at = 0;
            for s in &spans {
                assert_eq!(s.start, at);
                at = s.end;
                assert!(odd.is_char_boundary(at));
            }
            assert_eq!(at, odd.len(), "{odd}");
        }
    }
}
