use super::*;
use crate::theme::{DEFAULT_DARK, ThemeRegistry};

const ALL: [Lang; 16] = [
    Lang::Rust,
    Lang::TypeScript,
    Lang::Json,
    Lang::Toml,
    Lang::Yaml,
    Lang::Css,
    Lang::Html,
    Lang::Markdown,
    Lang::Shell,
    Lang::Nix,
    Lang::Python,
    Lang::Go,
    Lang::Sql,
    Lang::C,
    Lang::Generic,
    Lang::Plain,
];

/// Tokenize `line` and check every span invariant.
fn tok(line: &str, lang: Lang, st: &mut LineState) -> Vec<Span> {
    let spans = tokenize_line(line, lang, st);
    check(line, lang, &spans);
    spans
}

fn check(line: &str, lang: Lang, spans: &[Span]) {
    let mut at = 0;
    for (n, s) in spans.iter().enumerate() {
        assert_eq!(s.start, at, "{lang:?} gap/overlap in {line:?}: {spans:?}");
        assert!(
            s.end > s.start,
            "{lang:?} empty span in {line:?}: {spans:?}"
        );
        assert!(line.is_char_boundary(s.start) && line.is_char_boundary(s.end));
        if n > 0 {
            assert_ne!(spans[n - 1].kind, s.kind, "{lang:?} unmerged in {line:?}");
        }
        at = s.end;
    }
    assert_eq!(at, line.len(), "{lang:?} doesn't cover {line:?}: {spans:?}");
}

/// Kind of the span whose text is exactly `text`.
fn kind_of(line: &str, spans: &[Span], text: &str) -> Kind {
    spans
        .iter()
        .find(|s| &line[s.start..s.end] == text)
        .map(|s| s.kind)
        .unwrap_or_else(|| {
            let pieces: Vec<_> = spans
                .iter()
                .map(|s| (&line[s.start..s.end], s.kind))
                .collect();
            panic!("no span {text:?} in {pieces:?}")
        })
}

fn one(line: &str, lang: Lang, text: &str) -> Kind {
    let mut st = LineState::default();
    let spans = tok(line, lang, &mut st);
    kind_of(line, &spans, text)
}

/// Tokenize several lines carrying state; returns the per-line spans.
fn lines(src: &[&str], lang: Lang) -> (Vec<Vec<Span>>, LineState) {
    let mut st = LineState::default();
    let out = src.iter().map(|l| tok(l, lang, &mut st)).collect();
    (out, st)
}

fn whole(line: &str, spans: &[Span], kind: Kind) {
    assert_eq!(
        spans,
        &[Span {
            start: 0,
            end: line.len(),
            kind
        }],
        "{line:?}"
    );
}

#[test]
fn keyword_tables_are_sorted_and_unique() {
    for lang in ALL {
        let kws = keywords(lang);
        for w in kws.windows(2) {
            assert!(w[0] < w[1], "{lang:?}: {:?} !< {:?}", w[0], w[1]);
        }
    }
    for k in SQL_KW {
        assert_eq!(*k, k.to_ascii_lowercase());
    }
}

#[test]
fn rust_line() {
    let line = "let x = foo(\"hi\", 42); // done";
    let mut st = LineState::default();
    let s = tok(line, Lang::Rust, &mut st);
    assert_eq!(kind_of(line, &s, "let"), Kind::Keyword);
    assert_eq!(kind_of(line, &s, "foo"), Kind::Function);
    assert_eq!(kind_of(line, &s, "\"hi\""), Kind::String);
    assert_eq!(kind_of(line, &s, "42"), Kind::Number);
    assert_eq!(kind_of(line, &s, "// done"), Kind::Comment);
    assert_eq!(st, LineState::default());
}

#[test]
fn rust_use_line() {
    let line = "use std::ffi::{c_char, CStr};";
    let mut st = LineState::default();
    let s = tok(line, Lang::Rust, &mut st);
    assert_eq!(kind_of(line, &s, "use"), Kind::Keyword);
    assert_eq!(kind_of(line, &s, "{"), Kind::Bracket(0));
    assert_eq!(kind_of(line, &s, "}"), Kind::Bracket(0));
    assert_eq!(kind_of(line, &s, ","), Kind::Delimiter);
    assert_eq!(kind_of(line, &s, "CStr"), Kind::Type);
    assert_eq!(kind_of(line, &s, "::"), Kind::Operator);
    assert_eq!(st, LineState::default());
}

#[test]
fn rust_literals_macros_and_lifetimes() {
    let line = "let v = vec![b'a', '\\n', 'x']; fn f<'a>(s: &'a str) -> u32 { 0xFF_u8 as u32 + 1e-9f64 as u32 }";
    let mut st = LineState::default();
    let s = tok(line, Lang::Rust, &mut st);
    assert_eq!(kind_of(line, &s, "vec!"), Kind::Keyword);
    assert_eq!(kind_of(line, &s, "b'a'"), Kind::String);
    assert_eq!(kind_of(line, &s, "\\n"), Kind::Escape);
    assert_eq!(kind_of(line, &s, "'x'"), Kind::String);
    assert_eq!(kind_of(line, &s, "f"), Kind::Function);
    assert_eq!(kind_of(line, &s, "'a"), Kind::Type);
    assert_eq!(kind_of(line, &s, "str"), Kind::Keyword);
    assert_eq!(kind_of(line, &s, "0xFF_u8"), Kind::Number);
    assert_eq!(kind_of(line, &s, "1e-9f64"), Kind::Number);
    assert_eq!(kind_of(line, &s, "->"), Kind::Operator);
    assert_eq!(st.depth, 0);
    assert_eq!(one("x = 1u32..10;", Lang::Rust, "1u32"), Kind::Number);
    assert_eq!(one("Some(Ok(self))", Lang::Rust, "Some"), Kind::Keyword);
}

#[test]
fn doc_comment_italic_only_in_editor() {
    let line = "//! foo";
    let mut st = LineState::default();
    let s = tok(line, Lang::Rust, &mut st);
    whole(line, &s, Kind::Comment);
    let t = ThemeRegistry::load().get(DEFAULT_DARK);
    let ed = style(Kind::Comment, Lang::Rust, Flavor::Editor, &t);
    assert!(ed.italic);
    assert_eq!(ed.color, t.c.syntax_comment);
    let md = style(Kind::Comment, Lang::Rust, Flavor::Markdown, &t);
    assert!(!md.italic);
    assert_eq!(md.color, t.c.syntax_comment);
}

#[test]
fn style_mapping_quirks() {
    let reg = ThemeRegistry::load();
    let dark = reg.get(DEFAULT_DARK);
    let light = reg
        .all()
        .iter()
        .find(|t| !t.dark)
        .expect("a light theme")
        .clone();
    let ed = |k, l| style(k, l, Flavor::Editor, &dark).color;
    let md = |k, l| style(k, l, Flavor::Markdown, &dark).color;
    let c = &dark.c;
    assert_eq!(ed(Kind::Function, Lang::Rust), c.text_primary);
    assert_eq!(ed(Kind::Type, Lang::Rust), c.text_primary);
    assert_eq!(ed(Kind::Operator, Lang::Rust), c.text_primary);
    assert_eq!(ed(Kind::Delimiter, Lang::Rust), c.syntax_operator);
    assert_eq!(ed(Kind::Type, Lang::TypeScript), c.syntax_type);
    assert_eq!(ed(Kind::Function, Lang::TypeScript), c.text_primary);
    assert_eq!(ed(Kind::Operator, Lang::TypeScript), c.syntax_operator);
    assert_eq!(ed(Kind::Escape, Lang::Rust), c.syntax_operator);
    assert_eq!(ed(Kind::Tag, Lang::Html), c.syntax_type);
    assert_eq!(ed(Kind::Attribute, Lang::Html), c.syntax_variable);
    assert_eq!(ed(Kind::Bracket(0), Lang::Rust), EDITOR_BRACKETS_DARK[0]);
    assert_eq!(ed(Kind::Bracket(4), Lang::Go), EDITOR_BRACKETS_DARK[1]);
    assert_eq!(
        style(Kind::Bracket(5), Lang::Rust, Flavor::Editor, &light).color,
        EDITOR_BRACKETS_LIGHT[2]
    );
    assert_eq!(md(Kind::Function, Lang::Rust), c.syntax_function);
    assert_eq!(md(Kind::Type, Lang::Rust), c.syntax_type);
    assert_eq!(md(Kind::Bracket(1), Lang::Rust), c.syntax_operator);
    assert_eq!(md(Kind::Attribute, Lang::Css), c.syntax_keyword);
    assert_eq!(md(Kind::Escape, Lang::Rust), c.syntax_string);
    assert_eq!(md(Kind::Plain, Lang::Rust), c.text_primary);
}

#[test]
fn rust_generics_are_punctuation_and_arrows_are_not() {
    let line = "fn f(m: &Map<K, V>) -> u8";
    let spans = tok(line, Lang::Rust, &mut LineState::default());
    assert_eq!(kind_of(line, &spans, "<"), Kind::Delimiter);
    assert_eq!(kind_of(line, &spans, ">"), Kind::Delimiter);
    assert_eq!(kind_of(line, &spans, "->"), Kind::Operator);
}

#[test]
fn block_comment_spans_lines() {
    let (s, st) = lines(&["a /* start", "still */ b"], Lang::C);
    assert_eq!(st, LineState::default());
    assert_eq!(kind_of("a /* start", &s[0], "/* start"), Kind::Comment);
    assert_eq!(kind_of("still */ b", &s[1], "still */"), Kind::Comment);
}

#[test]
fn rust_nested_block_comments() {
    let src = ["x /* a /* b */", "still */ y", "z */ w"];
    let (s, _) = lines(&src, Lang::Rust);
    assert_eq!(kind_of(src[1], &s[1], "still */"), Kind::Comment);
    assert_eq!(kind_of(src[1], &s[1], " y"), Kind::Plain);
    assert_eq!(kind_of(src[2], &s[2], "z "), Kind::Plain);
    // C doesn't nest: the first `*/` closes it.
    let (s, _) = lines(&src, Lang::C);
    assert_eq!(kind_of(src[1], &s[1], "still "), Kind::Plain);
}

#[test]
fn rust_raw_and_multiline_strings() {
    let src = [
        "let s = r##\"one \"# still",
        "two\"## + 1;",
        "let t = \"a",
        "b\";",
    ];
    let (s, st) = lines(&src, Lang::Rust);
    assert_eq!(kind_of(src[1], &s[1], "two\"##"), Kind::String);
    assert_eq!(kind_of(src[1], &s[1], "1"), Kind::Number);
    assert_eq!(kind_of(src[3], &s[3], "b\""), Kind::String);
    assert_eq!(st, LineState::default());
    assert_eq!(one("r#type", Lang::Rust, "r#type"), Kind::Plain);
}

#[test]
fn python_triple_quotes() {
    let src = [
        "x = f'''hi {y}",
        "  'still' \\n",
        "''' + 1  # c",
        "def go(): pass",
    ];
    let (s, st) = lines(&src, Lang::Python);
    assert_eq!(kind_of(src[0], &s[0], "f'''hi {y}"), Kind::String);
    assert_eq!(kind_of(src[1], &s[1], "\\n"), Kind::Escape);
    assert_eq!(kind_of(src[2], &s[2], "'''"), Kind::String);
    assert_eq!(kind_of(src[2], &s[2], "# c"), Kind::Comment);
    assert_eq!(kind_of(src[3], &s[3], "def"), Kind::Keyword);
    assert_eq!(kind_of(src[3], &s[3], "go"), Kind::Function);
    assert_eq!(st, LineState::default());
    assert_eq!(
        one("if x is None: return True", Lang::Python, "True"),
        Kind::Keyword
    );
    assert_eq!(
        one("@dataclass", Lang::Python, "@dataclass"),
        Kind::Function
    );
}

#[test]
fn ts_template_interface_const() {
    let src = [
        "const s = `a ${b}",
        "c` + /re[/]x/g.test(d);",
        "interface Foo { x: number }",
    ];
    let (s, st) = lines(&src, Lang::TypeScript);
    assert_eq!(kind_of(src[0], &s[0], "const"), Kind::Keyword);
    assert_eq!(kind_of(src[0], &s[0], "`a ${b}"), Kind::String);
    assert_eq!(kind_of(src[1], &s[1], "c`"), Kind::String);
    assert_eq!(kind_of(src[1], &s[1], "/re[/]x/g"), Kind::String);
    assert_eq!(kind_of(src[2], &s[2], "interface"), Kind::Keyword);
    assert_eq!(kind_of(src[2], &s[2], "Foo"), Kind::Type);
    assert_eq!(kind_of(src[2], &s[2], "number"), Kind::Keyword);
    assert_eq!(st, LineState::default());
    assert_eq!(one("a / b / c", Lang::TypeScript, "/"), Kind::Operator);
}

#[test]
fn json_keys_and_values() {
    let line = r#"{"name": "x\n", "n": -1.5e3, "ok": true, "z": null}"#;
    let mut st = LineState::default();
    let s = tok(line, Lang::Json, &mut st);
    assert_eq!(kind_of(line, &s, "\"name\""), Kind::Variable);
    assert_eq!(kind_of(line, &s, "\"x"), Kind::String);
    assert_eq!(kind_of(line, &s, "\\n"), Kind::Escape);
    assert_eq!(kind_of(line, &s, "-1.5e3"), Kind::Number);
    assert_eq!(kind_of(line, &s, "true"), Kind::Keyword);
    assert_eq!(kind_of(line, &s, "{"), Kind::Bracket(0));
    assert_eq!(st, LineState::default());
}

#[test]
fn toml_table_and_keys() {
    let src = [
        "[package] # hdr",
        "name = \"claudette\"",
        "a.b = 1_000",
        "[[bin]]",
        "s = '''",
        "raw \\n'''",
    ];
    let (s, st) = lines(&src, Lang::Toml);
    assert_eq!(kind_of(src[0], &s[0], "[package]"), Kind::Type);
    assert_eq!(kind_of(src[0], &s[0], "# hdr"), Kind::Comment);
    assert_eq!(kind_of(src[1], &s[1], "name"), Kind::Variable);
    assert_eq!(kind_of(src[1], &s[1], "="), Kind::Operator);
    assert_eq!(kind_of(src[1], &s[1], "\"claudette\""), Kind::String);
    assert_eq!(kind_of(src[2], &s[2], "a"), Kind::Variable);
    assert_eq!(kind_of(src[2], &s[2], "1_000"), Kind::Number);
    assert_eq!(kind_of(src[3], &s[3], "[[bin]]"), Kind::Type);
    whole(src[5], &s[5], Kind::String);
    assert_eq!(st, LineState::default());
}

#[test]
fn yaml_keys_comments_and_blocks() {
    let src = [
        "name: CI # top",
        "on: [push, pull_request]",
        "steps:",
        "  - run: |",
        "      echo: hi",
        "",
        "  - uses: \"actions/checkout@v4\"",
        "    count: 3",
    ];
    let (s, st) = lines(&src, Lang::Yaml);
    assert_eq!(kind_of(src[0], &s[0], "name"), Kind::Variable);
    assert_eq!(kind_of(src[0], &s[0], "CI"), Kind::String);
    assert_eq!(kind_of(src[0], &s[0], "# top"), Kind::Comment);
    assert_eq!(kind_of(src[1], &s[1], "push"), Kind::String);
    assert_eq!(kind_of(src[1], &s[1], ","), Kind::Delimiter);
    assert_eq!(kind_of(src[3], &s[3], "-"), Kind::Operator);
    assert_eq!(kind_of(src[3], &s[3], "run"), Kind::Variable);
    whole(src[4], &s[4], Kind::String);
    assert_eq!(kind_of(src[6], &s[6], "uses"), Kind::Variable);
    assert_eq!(kind_of(src[7], &s[7], "3"), Kind::Number);
    assert_eq!(st, LineState::default());
}

#[test]
fn css_selector_property_hex() {
    let src = [
        ".panel > a:hover, #id {",
        "  color: #fff;",
        "  --gap: 4px;",
        "  margin: -1.5em calc(100% - var(--gap)) !important;",
        "}",
        "@media (max-width: 600px) { a { color: red } }",
    ];
    let (s, st) = lines(&src, Lang::Css);
    assert_eq!(kind_of(src[0], &s[0], ".panel"), Kind::Tag);
    assert_eq!(kind_of(src[0], &s[0], "a:hover"), Kind::Tag);
    assert_eq!(kind_of(src[0], &s[0], ">"), Kind::Operator);
    assert_eq!(kind_of(src[1], &s[1], "color"), Kind::Attribute);
    assert_eq!(kind_of(src[1], &s[1], "#fff"), Kind::Number);
    assert_eq!(kind_of(src[2], &s[2], "--gap"), Kind::Variable);
    assert_eq!(kind_of(src[2], &s[2], "4px"), Kind::Number);
    assert_eq!(kind_of(src[3], &s[3], "-1.5em"), Kind::Number);
    assert_eq!(kind_of(src[3], &s[3], "calc"), Kind::Function);
    assert_eq!(kind_of(src[3], &s[3], "100%"), Kind::Number);
    assert_eq!(kind_of(src[3], &s[3], "!important"), Kind::Keyword);
    assert_eq!(kind_of(src[5], &s[5], "@media"), Kind::Keyword);
    assert_eq!(kind_of(src[5], &s[5], "color"), Kind::Attribute);
    assert_eq!(st, LineState::default());
}

#[test]
fn html_tags_attrs_comments_and_embeds() {
    let src = [
        "<div class=\"a\" hidden><!-- one",
        "two --> &amp; <br/>",
        "<img",
        "  src='x.png'>",
        "<script>const x = 1; /* c",
        "*/ </script><style>a { color: red }</style>",
    ];
    let (s, st) = lines(&src, Lang::Html);
    assert_eq!(kind_of(src[0], &s[0], "<"), Kind::Delimiter);
    assert_eq!(kind_of(src[0], &s[0], "div"), Kind::Tag);
    assert_eq!(kind_of(src[0], &s[0], "class"), Kind::Attribute);
    assert_eq!(kind_of(src[0], &s[0], "\"a\""), Kind::String);
    assert_eq!(kind_of(src[0], &s[0], "<!-- one"), Kind::Comment);
    assert_eq!(kind_of(src[1], &s[1], "two -->"), Kind::Comment);
    assert_eq!(kind_of(src[1], &s[1], "&amp;"), Kind::Escape);
    assert_eq!(kind_of(src[3], &s[3], "src"), Kind::Attribute);
    assert_eq!(kind_of(src[4], &s[4], "const"), Kind::Keyword);
    assert_eq!(kind_of(src[5], &s[5], "*/"), Kind::Comment);
    assert_eq!(kind_of(src[5], &s[5], "script"), Kind::Tag);
    assert_eq!(kind_of(src[5], &s[5], "color"), Kind::Attribute);
    assert_eq!(st, LineState::default());
}

#[test]
fn markdown_heading_fence_inline() {
    let src = [
        "# Title",
        "Some **bold** and `code` and [link](http://x).",
        "```rust",
        "fn main() {}",
        "```",
        "- item *em*",
        "> quote <!-- c",
        "c -->",
    ];
    let (s, st) = lines(&src, Lang::Markdown);
    whole(src[0], &s[0], Kind::Keyword);
    assert_eq!(kind_of(src[1], &s[1], "**bold**"), Kind::Type);
    assert_eq!(kind_of(src[1], &s[1], "`code`"), Kind::Variable);
    assert_eq!(kind_of(src[1], &s[1], "[link](http://x)"), Kind::Function);
    whole(src[2], &s[2], Kind::String);
    whole(src[3], &s[3], Kind::Plain);
    whole(src[4], &s[4], Kind::String);
    let heading = tok(
        "### System-wide (`mold-server.service`)",
        Lang::Markdown,
        &mut LineState::default(),
    );
    assert_eq!(
        kind_of(
            "### System-wide (`mold-server.service`)",
            &heading,
            "### System-wide "
        ),
        Kind::Keyword
    );
    assert_eq!(
        kind_of("### System-wide (`mold-server.service`)", &heading, "("),
        Kind::Bracket(0)
    );
    assert_eq!(
        kind_of("### System-wide (`mold-server.service`)", &heading, ")"),
        Kind::Bracket(0)
    );
    assert_eq!(kind_of(src[5], &s[5], "-"), Kind::Operator);
    assert_eq!(kind_of(src[5], &s[5], "*em*"), Kind::Type);
    assert_eq!(kind_of(src[6], &s[6], ">"), Kind::Operator);
    whole(src[7], &s[7], Kind::Comment);
    assert_eq!(st, LineState::default());
    let mut fence = LineState::default();
    tok("~~~~", Lang::Markdown, &mut fence);
    tok("~~~", Lang::Markdown, &mut fence);
    assert_ne!(fence, LineState::default(), "shorter fence must not close");
    tok("~~~~~", Lang::Markdown, &mut fence);
    assert_eq!(fence, LineState::default());
}

#[test]
fn shell_vars_comments_keywords() {
    let line = "echo \"$HOME/${X}\" $1 # done";
    let mut st = LineState::default();
    let s = tok(line, Lang::Shell, &mut st);
    assert_eq!(kind_of(line, &s, "echo"), Kind::Keyword);
    assert_eq!(kind_of(line, &s, "$HOME"), Kind::Variable);
    assert_eq!(kind_of(line, &s, "${X}"), Kind::Variable);
    assert_eq!(kind_of(line, &s, "$1"), Kind::Variable);
    assert_eq!(kind_of(line, &s, "# done"), Kind::Comment);
    assert_eq!(one("FOO=bar make", Lang::Shell, "FOO"), Kind::Variable);
    assert_eq!(
        one("x=${#arr[@]}", Lang::Shell, "${#arr[@]}"),
        Kind::Variable
    );
    let (s, st) = lines(&["echo 'a", "b' done"], Lang::Shell);
    assert_eq!(kind_of("echo 'a", &s[0], "'a"), Kind::String);
    assert_eq!(kind_of("b' done", &s[1], "b'"), Kind::String);
    assert_eq!(st, LineState::default());
}

#[test]
fn shell_heredoc_body_is_string() {
    let src = [
        "cat <<-'EOF' | grep x # c",
        "  it's $NOT code",
        "EOFX",
        "\tEOF",
        "echo $((1 << 2))",
    ];
    let (s, st) = lines(&src, Lang::Shell);
    assert_eq!(kind_of(src[0], &s[0], "<<-"), Kind::Operator);
    assert_eq!(kind_of(src[0], &s[0], "'EOF'"), Kind::String);
    assert_eq!(kind_of(src[0], &s[0], "# c"), Kind::Comment);
    whole(src[1], &s[1], Kind::String);
    whole(src[2], &s[2], Kind::String);
    whole(src[3], &s[3], Kind::String);
    assert_eq!(kind_of(src[4], &s[4], "echo"), Kind::Keyword);
    assert_eq!(st, LineState::default());
}

#[test]
fn nix_let_in_indented_string_inherit() {
    let src = [
        "let pkgs = import <nixpkgs> {}; # c",
        "  script = ''",
        "    echo ''${x} '''",
        "  '';",
        "in { inherit pkgs; a-b = ./foo; }",
    ];
    let (s, st) = lines(&src, Lang::Nix);
    assert_eq!(kind_of(src[0], &s[0], "let"), Kind::Keyword);
    assert_eq!(kind_of(src[0], &s[0], "pkgs"), Kind::Variable);
    assert_eq!(kind_of(src[0], &s[0], "import"), Kind::Keyword);
    assert_eq!(kind_of(src[0], &s[0], "# c"), Kind::Comment);
    assert_eq!(kind_of(src[1], &s[1], "''"), Kind::String);
    whole(src[2], &s[2], Kind::String);
    assert_eq!(kind_of(src[3], &s[3], "  ''"), Kind::String);
    assert_eq!(kind_of(src[4], &s[4], "in"), Kind::Keyword);
    assert_eq!(kind_of(src[4], &s[4], "inherit"), Kind::Keyword);
    assert_eq!(kind_of(src[4], &s[4], "a-b"), Kind::Variable);
    assert_eq!(kind_of(src[4], &s[4], "./foo"), Kind::String);
    assert_eq!(kind_of(src[0], &s[0], "<nixpkgs>"), Kind::String);
    assert_eq!(st, LineState::default());
    let line = "inputs.nixpkgs.url = \"x\";";
    assert_eq!(one(line, Lang::Nix, "inputs"), Kind::Variable);
    assert_eq!(one(line, Lang::Nix, "url"), Kind::Variable);
    assert_eq!(one("x = a.b c;", Lang::Nix, " a"), Kind::Plain);
}

#[test]
fn go_func_and_raw_strings() {
    let src = ["func main() {", "  s := `raw", "  line`", "}"];
    let (s, st) = lines(&src, Lang::Go);
    assert_eq!(kind_of(src[0], &s[0], "func"), Kind::Keyword);
    assert_eq!(kind_of(src[0], &s[0], "main"), Kind::Function);
    assert_eq!(kind_of(src[0], &s[0], "{"), Kind::Bracket(0));
    assert_eq!(kind_of(src[2], &s[2], "  line`"), Kind::String);
    assert_eq!(kind_of(src[3], &s[3], "}"), Kind::Bracket(0));
    assert_eq!(st, LineState::default());
}

#[test]
fn sql_case_insensitive() {
    for line in ["SELECT id FROM t -- c", "select id from t -- c"] {
        let mut st = LineState::default();
        let s = tok(line, Lang::Sql, &mut st);
        assert_eq!(s[0].kind, Kind::Keyword);
        assert_eq!(s.last().unwrap().kind, Kind::Comment);
    }
    assert_eq!(one("WHERE n = 'it''s'", Lang::Sql, "'it''s'"), Kind::String);
    assert_eq!(one("count(*)", Lang::Sql, "count"), Kind::Function);
}

#[test]
fn c_include_and_types() {
    let line = "#include <stdio.h>";
    let mut st = LineState::default();
    let s = tok(line, Lang::C, &mut st);
    assert_eq!(kind_of(line, &s, "#include"), Kind::Keyword);
    assert_eq!(kind_of(line, &s, "<stdio.h>"), Kind::String);
    assert_eq!(
        one("int main(void) { return 0; }", Lang::C, "int"),
        Kind::Keyword
    );
    assert_eq!(
        one("@interface Foo : NSObject", Lang::C, "@interface"),
        Kind::Keyword
    );
    assert_eq!(one("x = a#b", Lang::C, " a#b"), Kind::Plain);
}

#[test]
fn generic_fallback() {
    assert_eq!(
        one("public class Foo {", Lang::Generic, "class"),
        Kind::Keyword
    );
    assert_eq!(one("fun main() {", Lang::Generic, "main"), Kind::Function);
    assert_eq!(one("$x = 1;", Lang::Generic, "$x"), Kind::Variable);
    assert_eq!(
        one("-- lua comment", Lang::Generic, "-- lua comment"),
        Kind::Comment
    );
    assert_eq!(one("i--;", Lang::Generic, "--"), Kind::Operator);
}

#[test]
fn bracket_depth_across_lines() {
    let src = ["fn f() {", "    if x { [a, (b)] }", "}", "})"];
    let (s, st) = lines(&src, Lang::Rust);
    assert_eq!(kind_of(src[0], &s[0], "{"), Kind::Bracket(0));
    assert_eq!(kind_of(src[1], &s[1], "{"), Kind::Bracket(1));
    assert_eq!(kind_of(src[1], &s[1], "["), Kind::Bracket(2));
    assert_eq!(kind_of(src[1], &s[1], "("), Kind::Bracket(3));
    assert_eq!(kind_of(src[1], &s[1], "]"), Kind::Bracket(2));
    assert_eq!(kind_of(src[2], &s[2], "}"), Kind::Bracket(0));
    // Unbalanced closers stay at depth 0.
    assert_eq!(kind_of(src[3], &s[3], "})"), Kind::Bracket(0));
    assert_eq!(st, LineState::default());
}

const CORPUS: &[&str] = &[
    "",
    "   ",
    "\t\tx",
    "let s = \"unterminated",
    "/* open comment",
    "still */ \"str\" 'c' `tick` x",
    "r#\"raw\"# b\"\\x41\" '\\u{1F600}' 'é' '😀'",
    "\"\"\" triple ''' x",
    "<!-- html --> <a href=x>t</a> &lt;",
    "# heading **bold** _em_ `code",
    "```",
    "~~~",
    "key: value # c",
    "[table] k = 'v' \"\"\"",
    "${VAR} $1 $@ $(cmd) '' x''",
    "émoji 😀 中文 日本語 Ñandú — “quotes” ‘single’",
    "fn é() -> 中 { \"😀\\é\" } // ✓",
    "a /* 中文 */ b /* 😀",
    "x = 'é",
    "x = \"é\\",
    "\\",
    "'",
    "\"",
    "`",
    "/",
    "/*",
    "*/",
    "<",
    "</",
    "<script>",
    "</script>",
    "<style>a{}</style>",
    "#",
    "@",
    "$",
    "0x",
    "1e",
    "1.",
    ".5",
    "-",
    "--",
    "''",
    "'''",
    "r#",
    "r##\"",
    "b'",
    "!",
    "|",
    ">",
    "- |",
    "{[(",
    ")]}",
    "&",
    "&#x1F600;",
    "**",
    "[",
    "![x](",
    "\u{0}\u{7f}\u{80}",
];

#[test]
fn spans_cover_every_line_in_every_lang() {
    for lang in ALL {
        let mut st = LineState::default();
        for line in CORPUS {
            tok(line, lang, &mut st);
        }
        for line in CORPUS {
            let mut fresh = LineState::default();
            tok(line, lang, &mut fresh);
        }
    }
}

#[test]
fn no_panics_on_multibyte_prefixes_and_any_state() {
    // Collect a variety of mid-construct states, then feed every
    // char-boundary prefix of every corpus line from each of them.
    let mut states = vec![LineState::default()];
    for lang in ALL {
        let mut st = LineState::default();
        for line in CORPUS {
            tokenize_line(line, lang, &mut st);
            if !states.contains(&st) {
                states.push(st);
            }
        }
    }
    for lang in ALL {
        for start in &states {
            for line in CORPUS {
                for (k, _) in line.char_indices().chain([(line.len(), ' ')]) {
                    let prefix = &line[..k];
                    let mut st = *start;
                    tok(prefix, lang, &mut st);
                    let mut again = *start;
                    let joined: String = highlight_line(prefix, lang, &mut again)
                        .into_iter()
                        .map(|(_, s)| s)
                        .collect();
                    assert_eq!(joined, prefix);
                }
            }
        }
    }
}

#[test]
fn plain_is_one_span_and_stateless() {
    let mut st = LineState::default();
    assert_eq!(
        highlight_line("x # y", Lang::Plain, &mut st),
        vec![(Kind::Plain, "x # y".into())]
    );
    assert!(highlight_line("", Lang::Plain, &mut st).is_empty());
    assert_eq!(st, LineState::default());
}

#[test]
fn lang_hints() {
    let cases = [
        ("src/main.rs", Lang::Rust),
        ("rust", Lang::Rust),
        ("rust,ignore", Lang::Rust),
        ("{.rust}", Lang::Rust),
        ("ts", Lang::TypeScript),
        ("App.tsx", Lang::TypeScript),
        ("javascript", Lang::TypeScript),
        ("jsonc", Lang::Json),
        ("package.json", Lang::Json),
        ("flake.lock", Lang::Json),
        ("Cargo.lock", Lang::Toml),
        ("Cargo.toml", Lang::Toml),
        ("yml", Lang::Yaml),
        (".github/workflows/ci.yaml", Lang::Yaml),
        ("styles.module.css", Lang::Css),
        ("scss", Lang::Css),
        ("index.html", Lang::Html),
        ("App.vue", Lang::Html),
        ("Comp.svelte", Lang::Html),
        ("xml", Lang::Html),
        ("README.md", Lang::Markdown),
        ("sh", Lang::Shell),
        ("bash", Lang::Shell),
        ("console", Lang::Shell),
        ("Makefile", Lang::Shell),
        ("Dockerfile", Lang::Shell),
        ("/home/u/.bashrc", Lang::Shell),
        (".env.local", Lang::Shell),
        ("flake.nix", Lang::Nix),
        ("python", Lang::Python),
        ("x.py", Lang::Python),
        ("main.go", Lang::Go),
        ("go.mod", Lang::Go),
        ("SQL", Lang::Sql),
        ("main.c", Lang::C),
        ("foo.hpp", Lang::C),
        ("View.m", Lang::C),
        ("Main.java", Lang::Generic),
        ("kotlin", Lang::Generic),
        ("init.lua", Lang::Generic),
        ("notes", Lang::Plain),
        ("", Lang::Plain),
        ("random.lock", Lang::Plain),
    ];
    for (hint, want) in cases {
        assert_eq!(Lang::from_hint(hint), want, "{hint:?}");
    }
}

#[test]
fn file_paths_use_the_whole_name_even_when_it_contains_fence_separators() {
    assert_eq!(
        Lang::from_path("changes-uat/draft notes.md"),
        Lang::Markdown
    );
    assert_eq!(Lang::from_path(r"QA Data\Version, 2\{app}.rs"), Lang::Rust);
    assert_eq!(Lang::from_path("New Folder/Makefile"), Lang::Shell);
    assert_eq!(Lang::from_path("A, B/notes.ts"), Lang::TypeScript);
    assert_eq!(Lang::from_hint("rust title=\"draft notes.md\""), Lang::Rust);
}
