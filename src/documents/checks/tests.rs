use super::*;
use crate::documents::guide;
use crate::documents::settings::default_cdn_allowlist;
use crate::secrets::SecretKind;
use crate::secrets::tests_support::{assert_no_slice, fake};

const HEAD: &str = "eb25768c0d0e7a1b2c3d4e5f60718293a4b5c6d7";

fn codes_for(html: &str, head: Head) -> Vec<WarningCode> {
    let x = blocks::extract(html);
    warnings(html, &x, &mut || head.clone())
        .into_iter()
        .map(|w| w.code)
        .collect()
}

fn codes(html: &str) -> Vec<WarningCode> {
    codes_for(html, Head::Commit(HEAD.into()))
}

fn messages(html: &str, head: Head) -> Vec<String> {
    let x = blocks::extract(html);
    warnings(html, &x, &mut || head.clone())
        .into_iter()
        .map(|w| w.message)
        .collect()
}

/// The guide's sample document with the theme pasted in, as an agent
/// following `doc_guide` writes it.
fn guide_document() -> String {
    let b = guide::bundle(&default_cdn_allowlist());
    include_str!("../guide/fixture.html").replace("/*THEME*/", &b.theme_css)
}

/// The guide's theme as a `<style>`, so a fragment that uses `var(--cd-…)`
/// reads as a themed page.
fn themed() -> String {
    format!(
        "<style>{}</style>",
        guide::bundle(&default_cdn_allowlist()).theme_css
    )
}

#[test]
fn missing_theme_when_the_page_uses_tokens_it_never_defines() {
    for html in [
        "<style>body { color: var(--cd-text); }</style>",
        "<style>body { background: var( --cd-bg ) }</style>",
        r#"<p style="color: var(--cd-muted)">x</p>"#,
        // Defining one token does not define the one that is used.
        "<style>:root { --cd-text: #000 } body { background: var(--cd-bg) }</style>",
        // A fallback on one use does not cover another without.
        "<style>a { color: var(--cd-text, currentColor) } b { color: var(--cd-text) }</style>",
    ] {
        assert_eq!(codes(html), vec![WarningCode::MissingTheme], "{html}");
    }
    let named = messages(
        "<style>b { color: var(--cd-primary) }</style>",
        Head::NoWorkspace,
    );
    assert!(named[0].contains("var(--cd-primary)"), "{}", named[0]);
    let m = messages(
        "<p>x</p>\n<style>\nbody { color: var(--cd-text); }\n</style>",
        Head::NoWorkspace,
    );
    assert!(m[0].contains("line 3"), "{}", m[0]);
    assert!(m[0].contains("theme_css"), "{}", m[0]);
    for html in [
        // The theme pasted, as the guide says, before or after its use.
        &guide_document(),
        &format!(
            "<style>body {{ color: var(--cd-text) }}</style>{}",
            themed()
        ),
        // Every token used is defined on the page, without the full theme.
        "<style>:root { --cd-text: #000 } body { color: var(--cd-text) }</style>",
        "<p style=\"--cd-ink: #000; color: var(--cd-ink)\">x</p>",
        // A fallback draws when the token is missing.
        "<style>body { color: var(--cd-text, currentColor) }</style>",
        "<style>body { color: var( --cd-text , var(--cd-muted, currentColor) ) }</style>",
        // No tokens used: nothing depends on the theme. Blocks theme
        // themselves.
        "<p>plain</p>",
        r#"<cd-callout kind="note">Fine.</cd-callout>"#,
        "<style>.x { --my-cd-thing: 1; content: \"var(--cd-text)\" }</style>",
    ] {
        assert_eq!(codes(html), vec![], "{html}");
    }
}

#[test]
fn the_guide_document_with_its_theme_is_clean() {
    let html = guide_document();
    assert_eq!(codes(&html), vec![]);
    assert!(
        run(&html, &PublishContext::without_workspace())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn block_schema_names_tag_line_and_field() {
    let html = "<p>x</p>\n<cd-choice data='{\"caption\":\"c\",\"criteria\":[\"a\"],\"options\":[]}'></cd-choice>";
    let m = messages(html, Head::NoWorkspace);
    assert_eq!(codes(html), vec![WarningCode::BlockSchema]);
    assert!(m[0].contains("<cd-choice> on line 2"), "{}", m[0]);
    assert!(m[0].contains("options has 0 entries"), "{}", m[0]);
    assert_eq!(
        codes(r#"<cd-widget data="{}"></cd-widget>"#),
        vec![WarningCode::BlockSchema]
    );
    let valid = r#"<cd-callout kind="note">Fine.</cd-callout>"#;
    assert_eq!(codes(valid), vec![]);
}

#[test]
fn raw_colour_flags_hex_outside_theme_tokens() {
    for html in [
        "<style>.x { color: #ff0000; }</style>",
        "<style>.x { border: 1px solid #abc }</style>",
        r#"<p style="background:#12345678">x</p>"#,
        "<style>:root { --brand: #fff; }</style>",
    ] {
        assert_eq!(codes(html), vec![WarningCode::RawColour], "{html}");
    }
    for html in [
        "<style>:root { --cd-primary: #1d5f96; }</style>",
        &format!(
            "{}<style>#fade, a#bad {{ color: var(--cd-text); }}</style>",
            themed()
        ),
        "<style>.x { fill: url(#abc); content: \"#fff\"; }</style>",
        r##"<a href="#fff">fragment</a><p>#fff in text</p>"##,
        &format!(
            "{}<style>.x {{ color: var(--cd-text) }} /* color: #fff */</style>",
            themed()
        ),
    ] {
        assert_eq!(codes(html), vec![], "{html}");
    }
}

#[test]
fn raw_colour_is_one_warning_listing_lines() {
    let html = "<style>\n.a { color: #111 }\n.b { color: #222 }\n</style>";
    let m = messages(html, Head::NoWorkspace);
    assert_eq!(m.len(), 1);
    assert!(m[0].starts_with("2 hex colours"), "{}", m[0]);
    assert!(m[0].contains("lines 2, 3"), "{}", m[0]);
}

#[test]
fn stray_style_flags_named_colours_and_colour_functions() {
    for html in [
        "<style>.x { color: red }</style>",
        "<style>.x { background-color: rgb(0 0 0 / 50%) }</style>",
        "<style>.x { border: 1px solid tomato }</style>",
        r#"<p style="color: hsl(10 50% 50%)">x</p>"#,
        "<style>.x { box-shadow: 0 1px 2px black }</style>",
        "<style>:root { --accent: rebeccapurple }</style>",
    ] {
        assert_eq!(codes(html), vec![WarningCode::StrayStyle], "{html}");
    }
    for html in [
        &format!(
            "{}<style>.x {{ color: var(--cd-danger); background: transparent; border-color: currentColor }}</style>",
            themed()
        ),
        "<style>.x { color-scheme: light dark; font-family: \"Red Hat\", sans-serif }</style>",
        &format!(
            "{}<style>.x {{ background: color-mix(in srgb, var(--cd-primary) 20%, transparent) }}</style>",
            themed()
        ),
        "<style>.x { animation-name: red; grid-area: gold }</style>",
        "<p>red text</p>",
    ] {
        assert_eq!(codes(html), vec![], "{html}");
    }
}

#[test]
fn missing_source_for_data_blocks() {
    let m = r#"<cd-metrics data='[{"label":"p95","value":1}]'></cd-metrics>"#;
    let c = r#"<cd-chart data='{"type":"bar","x":["a"],"series":[{"name":"s","values":[1]}]}'></cd-chart>"#;
    let t = r#"<cd-table data='{"columns":[{"key":"a"}],"rows":[]}'></cd-table>"#;
    for html in [m, c, t] {
        assert_eq!(codes(html), vec![WarningCode::MissingSource], "{html}");
    }
    for html in [
        r#"<cd-metrics data='{"tiles":[{"label":"p95","value":1}],"source":"Grafana"}'></cd-metrics>"#,
        r#"<cd-chart data='{"type":"bar","x":["a"],"series":[{"name":"s","values":[1]}],"source":"CI"}'></cd-chart>"#,
        r#"<cd-table data='{"columns":[{"key":"a"}],"source":"a.csv"}'></cd-table>"#,
        r#"<cd-table data='{"columns":[{"key":"a"}],"rows":[],"source":{"label":"run 4"}}'></cd-table>"#,
    ] {
        assert_eq!(codes(html), vec![], "{html}");
    }
}

#[test]
fn code_unpinned_names_head_or_says_there_is_none() {
    let html = r#"<cd-code data='{"path":"src/a.rs","lines":[1,4]}'></cd-code>"#;
    assert_eq!(codes(html), vec![WarningCode::CodeUnpinned]);
    let m = messages(html, Head::Commit(HEAD.into()));
    assert!(m[0].contains(HEAD), "{}", m[0]);
    let m = messages(html, Head::NoWorkspace);
    assert!(m[0].contains("no workspace"), "{}", m[0]);
    let m = messages(html, Head::Unreadable);
    assert!(m[0].contains("could not be read"), "{}", m[0]);
    let pinned =
        r#"<cd-code data='{"path":"src/a.rs","lines":[1,4],"commit":"eb25768"}'></cd-code>"#;
    assert_eq!(codes(pinned), vec![]);
}

#[test]
fn head_is_asked_for_only_when_a_code_block_needs_it() {
    let one = r#"<cd-code data='{"path":"a.rs","lines":[1,2]}'></cd-code>"#;
    let html = format!("{one}{one}");
    let x = blocks::extract(&html);
    let mut calls = 0;
    let mut head = || {
        calls += 1;
        Head::Commit(HEAD.into())
    };
    // `warnings` asks per block; `run` caches the answer.
    warnings(&html, &x, &mut head);
    assert_eq!(calls, 2);
    let mut calls = 0;
    warnings(
        "<p>no code</p>",
        &blocks::extract("<p>no code</p>"),
        &mut || {
            calls += 1;
            Head::NoWorkspace
        },
    );
    assert_eq!(calls, 0);
}

#[test]
fn missing_alt_for_images_compare_and_annotate() {
    for html in [
        r#"<img src="data:image/png;base64,AAAA">"#,
        r#"<cd-compare data='{"before":"a.png","after":"b.png"}'></cd-compare>"#,
        r#"<cd-annotate data='{"image":"a.png","pins":[{"x":1,"y":1,"text":"t"}]}'></cd-annotate>"#,
    ] {
        assert_eq!(codes(html), vec![WarningCode::MissingAlt], "{html}");
    }
    for html in [
        r#"<img src="data:image/png;base64,AAAA" alt="Chart">"#,
        r#"<img src="data:image/png;base64,AAAA" alt="">"#,
        r#"<cd-compare data='{"before":"a.png","after":"b.png","alt":["a","b"]}'></cd-compare>"#,
        r#"<cd-annotate data='{"image":"a.png","alt":"x","pins":[{"x":1,"y":1,"text":"t"}]}'></cd-annotate>"#,
    ] {
        assert_eq!(codes(html), vec![], "{html}");
    }
}

#[test]
fn missing_alt_only_where_an_image_is_shown() {
    // A compare of two text files shows no image, so it needs no alt text.
    let text = r#"<cd-compare data='{"before":"a.rs","after":"b.rs"}'></cd-compare>"#;
    assert_eq!(codes(text), vec![], "{text}");
    let text_labelled = r#"<cd-compare data='{"before":"old.md","after":"new.md","labels":["Old","New"]}'></cd-compare>"#;
    assert_eq!(codes(text_labelled), vec![], "{text_labelled}");
    // Images still need it, whatever the extension's case.
    let upper = r#"<cd-compare data='{"before":"a.PNG","after":"b.PNG"}'></cd-compare>"#;
    assert_eq!(codes(upper), vec![WarningCode::MissingAlt], "{upper}");
    let annotate = r#"<cd-annotate data='{"image":"shot.webp","pins":[{"x":1,"y":1,"text":"t"}]}'></cd-annotate>"#;
    assert_eq!(codes(annotate), vec![WarningCode::MissingAlt], "{annotate}");
}

#[test]
fn per_occurrence_warnings_are_capped() {
    let html = "<img src=x>".repeat(MAX_WARNINGS_PER_CODE + 5);
    let m = messages(&html, Head::NoWorkspace);
    assert_eq!(m.len(), MAX_WARNINGS_PER_CODE + 1);
    assert!(m.last().unwrap().contains("5 more"));
}

#[test]
fn declarations_skip_selectors_and_at_rules() {
    let d = declarations(
        "@media (prefers-color-scheme: dark) { a:hover, #x { color: red; background: url(\"a;b\") } }",
    );
    let props: Vec<&str> = d.iter().map(|d| d.property.as_str()).collect();
    assert_eq!(props, vec!["color", "background"]);
}

// ---- Secrets ----

fn refusal(html: &str, ctx: &PublishContext) -> SecretFinding {
    match run(html, ctx) {
        Err(DocumentError::SecretDetected(f)) => f,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

#[test]
fn a_secret_in_the_html_refuses() {
    let secret = fake(SecretKind::GithubToken);
    let html = format!("<p>a</p>\n<p>token: {secret}</p>");
    let f = refusal(&html, &PublishContext::without_workspace());
    assert_eq!(f.kind, SecretKind::GithubToken);
    assert_eq!(f.line, 2);
    let e = DocumentError::SecretDetected(f);
    assert_no_slice(&secret, &e.to_string());
    assert_no_slice(&secret, &serde_json::to_string(&e.body()).unwrap());
}

#[test]
fn a_secret_escaped_in_block_json_refuses() {
    let secret = fake(SecretKind::AwsAccessKeyId);
    // `A` is "A": the raw HTML never holds the token as written.
    let escaped = format!("\\u0041{}", &secret[1..]);
    let html = format!(
        "<p>x</p>\n<cd-callout src=\"#c\"></cd-callout>\n<script type=\"application/json\" id=\"c\">\
         {{\"kind\":\"note\",\"text\":\"key {escaped}\"}}</script>"
    );
    assert!(!html.contains(&secret));
    let f = refusal(&html, &PublishContext::without_workspace());
    assert_eq!(f.kind, SecretKind::AwsAccessKeyId);
    assert_eq!(f.line, 2, "the block's line");
}

#[test]
fn a_secret_hidden_by_entities_refuses() {
    let secret = fake(SecretKind::SkApiKey);
    let encoded = format!("&#115;{}", &secret[1..]);
    let html = format!("<p>\n{encoded}</p>");
    assert!(!html.contains(&secret));
    assert_eq!(
        refusal(&html, &PublishContext::without_workspace()).kind,
        SecretKind::SkApiKey
    );
    let attr = format!("<p title=\"{encoded}\">x</p>");
    assert_eq!(
        refusal(&attr, &PublishContext::without_workspace()).kind,
        SecretKind::SkApiKey
    );
}

#[test]
fn an_env_value_refuses_only_with_that_workspace() {
    let dir = tempfile::tempdir().unwrap();
    let value = fake(SecretKind::EnvValue);
    std::fs::write(dir.path().join(".env"), format!("DB_PASSWORD={value}\n")).unwrap();
    let html = format!("<p>password is</p>\n\n<p>{value}</p>");
    let ctx = PublishContext::for_worktree(dir.path().to_str());
    let f = refusal(&html, &ctx);
    assert_eq!(
        f,
        SecretFinding {
            kind: SecretKind::EnvValue,
            line: 3
        }
    );
    assert_no_slice(&value, &DocumentError::SecretDetected(f).to_string());
    // No workspace: the value is just text.
    assert!(run(&html, &PublishContext::without_workspace()).is_ok());
}

#[test]
fn a_restore_context_never_refuses() {
    let html = format!("<p>{}</p>", fake(SecretKind::Jwt));
    let ctx = PublishContext {
        refuse_secrets: false,
        ..PublishContext::without_workspace()
    };
    assert!(run(&html, &ctx).is_ok());
}

#[test]
fn a_missing_worktree_reads_as_missing() {
    assert_eq!(
        PublishContext::for_worktree(Some("/definitely/not/here")).workspace,
        Workspace::Missing
    );
    assert_eq!(
        PublishContext::for_worktree(None).workspace,
        Workspace::Missing
    );
}

#[test]
fn head_commit_reads_a_real_repository() {
    let dir = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        let out = crate::process::std_command("git")
            .current_dir(dir.path())
            .args(args)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    };
    assert_eq!(head_commit(dir.path()), Head::Unreadable, "not a repo yet");
    git(&["init", "-q"]);
    git(&[
        "-c",
        "user.email=t@example.com",
        "-c",
        "user.name=t",
        "-c",
        "commit.gpgsign=false",
        "commit",
        "-q",
        "--allow-empty",
        "-m",
        "one",
    ]);
    let hash = git(&["rev-parse", "HEAD"]).trim().to_string();
    assert_eq!(head_commit(dir.path()), Head::Commit(hash.clone()));
    let html = r#"<cd-code data='{"path":"a.rs","lines":[1,2]}'></cd-code>"#;
    let w = run(html, &PublishContext::for_worktree(dir.path().to_str())).unwrap();
    assert_eq!(w.len(), 1);
    assert!(w[0].message.contains(&hash), "{}", w[0].message);
}

#[test]
fn non_ascii_css_never_panics() {
    for html in [
        r#"<p style="font-family: 微软雅黑">x</p>"#,
        "<style>.x { font-family: 微软雅黑, sans-serif; content: é }</style>",
        "<style>.x { color: 红; background: url(图.png) }</style>",
        r#"<p style="color:😀#fff;url(é">x</p>"#,
    ] {
        assert!(
            run(html, &PublishContext::without_workspace()).is_ok(),
            "{html}"
        );
    }
    assert_eq!(
        codes("<style>.x { font-family: 微软雅黑; color: red }</style>"),
        vec![WarningCode::StrayStyle]
    );
}

/// Every check over inputs built to break byte-index slicing and
/// unterminated constructs: none may panic.
#[test]
fn nasty_inputs_never_panic() {
    let multi = ["é", "微", "😀", "\u{feff}", "\u{85}", "\0"];
    let pieces = [
        "<",
        "<!--",
        "<style>",
        "</style>",
        "<cd-callout kind=\"",
        "<cd-chart data='",
        "<script type=\"application/json\" id=\"",
        "url(",
        "#ff",
        "-----BEGIN ",
        "sk-",
        "e\u{301}",
        "&#",
        "style=\"color:",
    ];
    let mut inputs: Vec<String> = Vec::new();
    for p in pieces {
        for m in multi {
            inputs.push(format!("{p}{m}"));
            inputs.push(format!("{m}{p}"));
            inputs.push(format!("{p}{m}{p}{m}"));
            inputs.push(format!("<p style=\"{p}{m}\">{m}{p}"));
            inputs.push(format!("<style>a{{{p}{m}:{m}{p}}}</style>"));
        }
    }
    inputs.push(format!("<p title=\"{}\">x</p>", "微".repeat(200_000)));
    inputs.push(format!("<cd-callout kind=\"note\">{}", "😀".repeat(50_000)));
    inputs.push("<".repeat(10_000));
    inputs.push("\0".repeat(1000));
    for html in &inputs {
        let r = std::panic::catch_unwind(|| run(html, &PublishContext::without_workspace()));
        assert!(
            r.is_ok(),
            "panicked on {:?}",
            html.chars().take(60).collect::<String>()
        );
    }
}
