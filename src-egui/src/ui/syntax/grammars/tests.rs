use super::*;
use crate::ui::syntax::{LineState, tokenize_line};
use std::fs;

fn fixture() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let plugin = dir.path().join("lang-palette-qa");
    fs::create_dir_all(plugin.join("grammars")).unwrap();
    fs::write(
        plugin.join("plugin.json"),
        r##"{
  "name": "lang-palette-qa",
  "display_name": "Palette QA",
  "version": "1.0.0",
  "description": "Local editor color fixture",
  "kind": "language-grammar",
  "author": "Local QA",
  "license": "MIT",
  "operations": [],
  "languages": [
    {
      "id": "palette",
      "extensions": [
        ".pqa"
      ],
      "filenames": [
        "Palettefile"
      ],
      "aliases": [
        "Painter"
      ],
      "first_line_pattern": "^#!.*\\bpaint\\b"
    }
  ],
  "grammars": [
    {
      "language": "palette",
      "scope_name": "source.palette",
      "path": "grammars/palette.json"
    }
  ]
}"##,
    )
    .unwrap();
    fs::write(
        plugin.join("grammars/palette.json"),
        r##"{
  "name": "palette",
  "scopeName": "source.palette",
  "patterns": [
    {
      "include": "#strings"
    },
    {
      "name": "comment.line.double-slash.palette",
      "match": "//.*$"
    },
    {
      "name": "comment.block.palette",
      "begin": "/\\*",
      "end": "\\*/"
    },
    {
      "name": "keyword.control.palette",
      "match": "\\b(paint|blend)\\b"
    },
    {
      "name": "constant.numeric.palette",
      "match": "\\b[0-9]+\\b"
    }
  ],
  "repository": {
    "strings": {
      "patterns": [
        {
          "name": "string.quoted.double.palette",
          "begin": "\"",
          "end": "\""
        }
      ]
    }
  }
}"##,
    )
    .unwrap();
    dir
}

#[test]
fn grammar_plugins_recolor_open_files_fences_and_diffs_without_reopening() {
    let dir = fixture();
    let plugins = PluginRegistry::discover(dir.path());
    let mut s = crate::state::AppState::default();
    let path = "swatches/shades.pqa";
    let key = crate::editor::key("w", path);
    s.docs
        .insert(key.clone(), crate::editor::Doc::new("w", path));
    assert_eq!(s.docs[&key].lang, Lang::Plain);
    let catalog = Arc::new(Catalog::load(&plugins, 1));
    catalog.clone().apply(&mut s);
    let lang = s.docs[&key].lang;
    assert!(matches!(lang, Lang::Plugin(_)));
    assert_eq!(Lang::from_hint("Painter {1,2}"), lang);
    assert_eq!(Lang::from_hint("palette"), lang);
    let mut script = crate::editor::Doc::new("w", "script");
    script.load("#!/usr/bin/env paint\npaint 31");
    assert_eq!(script.lang, lang);
    script.reload_external("#!/bin/bash\npaint 31");
    assert_eq!(script.lang, Lang::Plain);
    assert_eq!(
        Lang::for_document("abc.rs", "#!/usr/bin/env paint"),
        Lang::Rust
    );
    assert_eq!(Lang::from_path("sample/Palettefile"), lang);
    assert_eq!(Lang::from_path("swatches/upper.PQA"), lang);
    let mut state = LineState::default();
    let line = r#"paint "pêche" 701 // warm colors"#;
    let spans = tokenize_line(line, lang, &mut state);
    let actual: Vec<_> = spans
        .iter()
        .filter(|s| s.kind != Kind::Plain)
        .map(|s| (s.kind, &line[s.start..s.end]))
        .collect();
    assert_eq!(
        actual,
        [
            (Kind::Keyword, "paint"),
            (Kind::String, r#""pêche""#),
            (Kind::Number, "701"),
            (Kind::Comment, "// warm colors")
        ]
    );
    assert_eq!(
        tokenize_line("/* begin", lang, &mut state)[0].kind,
        Kind::Comment
    );
    let end = tokenize_line("paint */ blend", lang, &mut state);
    assert_eq!(end[0].kind, Kind::Comment);
    assert_eq!(end.last().unwrap().kind, Kind::Keyword);
    assert_eq!(state, LineState::default());
    let themes = crate::theme::ThemeRegistry::load();
    let t = themes.get(crate::theme::DEFAULT_DARK);
    let font = crate::theme::fonts::mono(12., crate::theme::fonts::Weight::Regular);
    use crate::ui::syntax::{Flavor, style};
    assert_eq!(
        style(Kind::Number, lang, Flavor::Editor, &t).color,
        egui::Color32::from_rgb(0x56, 0x9c, 0xd6)
    );
    assert_eq!(
        style(Kind::Number, lang, Flavor::Markdown, &t).color,
        t.c.syntax_number
    );
    let diff = crate::views::diff_viewer::content_job(
        &t,
        lang,
        &font,
        line,
        &[],
        egui::Color32::TRANSPARENT,
    );
    assert_eq!(diff.text, line);
    assert_eq!(diff.sections[0].format.color, t.c.syntax_keyword);
    assert_eq!(
        crate::ui::syntax::highlight_line(
            line,
            Lang::from_hint("painter"),
            &mut LineState::default()
        )[0]
        .0,
        Kind::Keyword
    );
    plugins.set_disabled("lang-palette-qa", true);
    Arc::new(Catalog::load(&plugins, 2)).apply(&mut s);
    catalog.apply(&mut s);
    assert_eq!(s.docs[&key].lang, Lang::Plain);
    assert_eq!(Lang::from_hint("Painter"), Lang::Plain);
    assert_eq!(Lang::from_path("flake.nix"), Lang::Nix);
    ACTIVE.with_borrow_mut(|active| *active = None);
}

#[test]
fn grammar_cycles_empty_matches_and_unsupported_patterns_cannot_stall_or_split_utf8() {
    let grammar = serde_json::json!({"patterns":[{"include":"#loop"}],"repository":{"loop":{"patterns":[
        {"include":"#loop"},{"name":"keyword","match":"(?<=invalid)abc"},{"name":"comment","match":"("},
        {"name":"string","match":"^"},{"name":"keyword","match":"paint"}
    ]}}});
    let lexer = Lexer::new(&grammar).unwrap();
    let mut tk = Tk::new("é paint", Default::default());
    lexer.scan(&mut tk);
    assert_eq!(tk.pos, tk.n());
    assert_eq!(tk.out.last().unwrap().kind, Kind::Keyword);
    for s in &tk.out {
        assert!(s.start < s.end && tk.s.is_char_boundary(s.start) && tk.s.is_char_boundary(s.end));
    }
    assert!(Lexer::new(&serde_json::json!({"patterns":[{"include":"#missing"}]})).is_none());
}
