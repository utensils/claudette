//! Against captured code blocks.
use crate::theme::ThemeTokens;
use crate::ui::syntax::{Flavor, Lang, LineState, highlight_line, style};
use egui::Color32;

#[derive(serde::Deserialize)]
struct Sample {
    lang: String,
    runs: Vec<(String, String)>,
}

fn token(t: &ThemeTokens, name: &str) -> Color32 {
    match name {
        "comment" => t.c.syntax_comment,
        "function" => t.c.syntax_function,
        "keyword" => t.c.syntax_keyword,
        "number" => t.c.syntax_number,
        "operator" => t.c.syntax_operator,
        "string" => t.c.syntax_string,
        "type" => t.c.syntax_type,
        "variable" => t.c.syntax_variable,
        "" => t.c.text_primary,
        other => panic!("{other}"),
    }
}

#[test]
fn code_blocks_take_the_captured_colours() {
    let t = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK);
    let samples: Vec<Sample> = serde_json::from_str(include_str!("reference.json")).unwrap();
    assert_eq!(samples.len(), 14);
    for sample in samples {
        let text: String = sample.runs.iter().map(|r| r.0.as_str()).collect();
        let want: Vec<&str> = sample
            .runs
            .iter()
            .flat_map(|(s, name)| s.chars().map(|_| name.as_str()))
            .collect();
        let lang = Lang::from_hint(&sample.lang);
        let mut state = LineState::default();
        let mut at = 0;
        for line in text.split('\n') {
            for (kind, piece) in highlight_line(line, lang, &mut state) {
                let color = style(kind, lang, Flavor::Markdown, &t).color;
                for c in piece.chars() {
                    assert!(
                        c.is_whitespace() || color == token(&t, want[at]),
                        "{}: {c:?} of {piece:?} should be {:?} in {line:?}",
                        sample.lang,
                        want[at],
                    );
                    at += 1;
                }
            }
            at += 1;
        }
    }
}

/// Half-typed code, which a streaming reply is full of.
#[test]
fn spans_cover_any_line() {
    let langs = [
        "rust", "ts", "python", "bash", "json", "toml", "yaml", "sql", "go", "html", "css", "nix",
        "diff", "markdown",
    ];
    let lines = [
        "",
        "é",
        "\"",
        "\"\\",
        "f\"{",
        "`${a",
        "${",
        "$",
        "@",
        "#",
        "# é",
        "[",
        "[[a]",
        "'",
        "%",
        "\"%é\"",
        "a=é",
        "- a: é",
        "&é;",
        "&;",
        ".é:",
        "@@",
        "@@ é",
        "---",
        "{{}}",
        "\"{é}\"",
        "f'é{é",
        "::",
        "x.",
        "\"a\": \"",
        "<a é=\"é\">",
        "for é in",
        "A=$é b",
        "\"\\é\"",
        "'a",
        "é!(",
        "#[é(",
    ];
    for hint in langs {
        let lang = Lang::from_hint(hint);
        for line in lines {
            let spans = super::tokenize_shiki(line, lang, &mut LineState::default());
            let mut at = 0;
            for s in spans {
                assert_eq!(s.start, at, "{hint} {line:?}");
                assert!(
                    s.end > at && line.is_char_boundary(s.end),
                    "{hint} {line:?}"
                );
                at = s.end;
            }
            assert_eq!(at, line.len(), "{hint} {line:?}");
        }
    }
}
