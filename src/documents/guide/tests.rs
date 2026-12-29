use std::collections::BTreeSet;

use super::*;
use crate::documents::rules;
use crate::documents::scan::scan;
use crate::documents::settings::default_cdn_allowlist;

const FIXTURE: &str = include_str!("fixture.html");

const TOKENS: &[&str] = &[
    "--cd-bg",
    "--cd-surface",
    "--cd-text",
    "--cd-muted",
    "--cd-border",
    "--cd-primary",
    "--cd-primary-contrast",
    "--cd-success",
    "--cd-warning",
    "--cd-danger",
    "--cd-chart-1",
    "--cd-chart-2",
    "--cd-chart-3",
    "--cd-chart-4",
    "--cd-chart-5",
];

/// The app's coral family from `src/ui/src/styles/theme.css` (default dark
/// `--accent-primary`, `--accent-dim`, `--accent-text`; default light
/// `--accent-primary`, `--accent-dim`).
const APP_ACCENTS: &[&str] = &["#e07850", "#c45a35", "#f0956e", "#b4502d", "#a04828"];

#[derive(Clone, Copy, Debug)]
enum Mode {
    Light,
    Dark,
}

/// Declarations of the `:root` block for a mode: light is the plain `:root`,
/// dark is the `:root` inside `@media (prefers-color-scheme: dark)`.
fn block(mode: Mode) -> &'static str {
    let (light, dark) = THEME_CSS
        .split_once("@media (prefers-color-scheme: dark)")
        .expect("dark media query");
    match mode {
        Mode::Light => light,
        Mode::Dark => dark,
    }
}

fn token(mode: Mode, name: &str) -> Option<String> {
    let needle = format!("{name}:");
    for line in block(mode).lines() {
        let t = line.trim();
        if let Some(rest) = t.strip_prefix(&needle) {
            return Some(rest.trim().trim_end_matches(';').trim().to_string());
        }
    }
    None
}

fn rgb(hex: &str) -> [f64; 3] {
    let h = hex.strip_prefix('#').expect("hex colour");
    assert_eq!(h.len(), 6, "{hex}");
    let c = |i: usize| f64::from(u8::from_str_radix(&h[i..i + 2], 16).unwrap()) / 255.0;
    [c(0), c(2), c(4)]
}

fn luminance(hex: &str) -> f64 {
    let [r, g, b] = rgb(hex).map(|c| {
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

fn contrast(a: &str, b: &str) -> f64 {
    let (x, y) = (luminance(a), luminance(b));
    (x.max(y) + 0.05) / (x.min(y) + 0.05)
}

/// CIE L* (0 to 100).
fn lightness(hex: &str) -> f64 {
    let y = luminance(hex);
    if y > 0.008856 {
        116.0 * y.cbrt() - 16.0
    } else {
        903.3 * y
    }
}

fn hue(hex: &str) -> f64 {
    let [r, g, b] = rgb(hex);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let d = max - min;
    if d == 0.0 {
        return 0.0;
    }
    let h = if max == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    h * 60.0
}

fn tok(mode: Mode, name: &str) -> String {
    token(mode, name).unwrap_or_else(|| panic!("{name} missing in {mode:?}"))
}

#[test]
fn every_token_is_defined_in_both_modes() {
    for mode in [Mode::Light, Mode::Dark] {
        for name in TOKENS {
            assert!(
                tok(mode, name).starts_with('#'),
                "{name} in {mode:?} is not a hex colour"
            );
        }
    }
    // Non-colour tokens live in the light block and are shared.
    for name in [
        "--cd-font-sans",
        "--cd-font-mono",
        "--cd-radius",
        "--cd-radius-sm",
        "--cd-space-1",
        "--cd-space-2",
        "--cd-space-3",
        "--cd-space-4",
        "--cd-space-6",
        "--cd-space-8",
        "--cd-space-12",
        "--cd-measure",
        "--cd-page-width",
    ] {
        assert!(token(Mode::Light, name).is_some(), "{name} missing");
    }
}

#[test]
fn theme_css_braces_balance_and_use_the_prefix() {
    assert_eq!(
        THEME_CSS.matches('{').count(),
        THEME_CSS.matches('}').count()
    );
    for line in THEME_CSS.lines() {
        let t = line.trim();
        if t.starts_with("--") {
            assert!(t.starts_with("--cd-"), "unprefixed token: {t}");
        }
    }
}

#[test]
fn text_pairs_meet_aa() {
    for mode in [Mode::Light, Mode::Dark] {
        for bg in ["--cd-bg", "--cd-surface"] {
            for fg in [
                "--cd-text",
                "--cd-muted",
                "--cd-primary",
                "--cd-success",
                "--cd-warning",
                "--cd-danger",
            ] {
                let c = contrast(&tok(mode, fg), &tok(mode, bg));
                assert!(c >= 4.5, "{fg} on {bg} in {mode:?} is {c:.2}:1");
            }
        }
        let c = contrast(
            &tok(mode, "--cd-primary-contrast"),
            &tok(mode, "--cd-primary"),
        );
        assert!(
            c >= 4.5,
            "primary-contrast on primary in {mode:?} is {c:.2}:1"
        );
    }
}

#[test]
fn chart_colours_differ_in_lightness_and_stay_visible() {
    for mode in [Mode::Light, Mode::Dark] {
        let cs: Vec<String> = (1..=5)
            .map(|i| tok(mode, &format!("--cd-chart-{i}")))
            .collect();
        for (i, a) in cs.iter().enumerate() {
            for bg in ["--cd-bg", "--cd-surface"] {
                let c = contrast(a, &tok(mode, bg));
                assert!(c >= 3.0, "chart-{} on {bg} in {mode:?} is {c:.2}:1", i + 1);
            }
            for (j, b) in cs.iter().enumerate().skip(i + 1) {
                let d = (lightness(a) - lightness(b)).abs();
                assert!(
                    d >= 7.0,
                    "chart-{} and chart-{} differ by only {d:.1} L* in {mode:?}",
                    i + 1,
                    j + 1
                );
            }
        }
    }
}

#[test]
fn coral_is_reserved_for_app_chrome() {
    let coral_hue = hue(APP_ACCENTS[0]);
    for mode in [Mode::Light, Mode::Dark] {
        for name in TOKENS {
            let v = tok(mode, name);
            assert!(
                !APP_ACCENTS.contains(&v.as_str()),
                "{name} in {mode:?} equals an app accent"
            );
        }
        for name in [
            "--cd-primary",
            "--cd-chart-1",
            "--cd-chart-2",
            "--cd-chart-3",
            "--cd-chart-4",
            "--cd-chart-5",
        ] {
            let h = hue(&tok(mode, name));
            let dist = (h - coral_hue).abs().min(360.0 - (h - coral_hue).abs());
            assert!(dist >= 20.0, "{name} in {mode:?} is coral-ish (hue {h:.0})");
        }
    }
}

/// Every `--cd-*` name in `text`.
fn cd_names(text: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let b = text.as_bytes();
    let mut i = 0;
    while let Some(p) = text[i..].find("--cd-") {
        let start = i + p;
        let mut end = start + 5;
        while end < b.len() && (b[end].is_ascii_alphanumeric() || b[end] == b'-') {
            end += 1;
        }
        out.insert(text[start..end].trim_end_matches('-').to_string());
        i = end;
    }
    out
}

#[test]
fn every_token_named_in_the_guide_exists_in_the_css() {
    let named = cd_names(GUIDE_TEMPLATE);
    assert!(!named.is_empty());
    let defined = cd_names(THEME_CSS);
    for n in &named {
        assert!(
            defined.contains(n),
            "guide names {n}, theme does not define it"
        );
    }
    // And the reverse: the guide documents the whole set.
    for n in &defined {
        assert!(
            named.contains(n),
            "theme defines {n}, guide does not mention it"
        );
    }
}

#[test]
fn guide_names_every_tool_and_the_limits() {
    let g = bundle(&default_cdn_allowlist()).guide_markdown;
    for tool in [
        "doc_search",
        "doc_guide",
        "doc_create",
        "doc_edit",
        "doc_replace",
        "doc_get",
        "doc_versions",
        "doc_update_meta",
    ] {
        assert!(g.contains(&format!("`{tool}`")), "guide omits {tool}");
    }
    for needle in [
        "HTML: at most 5,000,000 bytes".to_string(),
        format!("Title: at most {} characters", rules::MAX_TITLE_CHARS),
        format!("Description: at most {}", rules::MAX_DESCRIPTION_CHARS),
        format!(
            "Change summary: at most {}",
            rules::MAX_CHANGE_SUMMARY_CHARS
        ),
        format!("Tags: at most {} characters each", rules::MAX_TAG_CHARS),
        format!("takes at most {} edits", rules::MAX_EDITS),
        "base_version".to_string(),
        "change_summary".to_string(),
        "version_conflict".to_string(),
    ] {
        assert!(g.contains(needle.as_str()), "guide omits {needle}");
    }
    assert_eq!(rules::MAX_HTML_BYTES, 5_000_000);
}

#[test]
fn guide_stays_short_and_off_topic_features_are_absent() {
    let g = bundle(&default_cdn_allowlist()).guide_markdown;
    assert!(g.split_whitespace().count() < 1700);
    let lower = g.to_lowercase();
    for word in ["comment", "folder", "sharing", "account", "theme editor"] {
        assert!(!lower.contains(word), "guide mentions {word}");
    }
    assert!(lower.contains("coral"));
}

#[test]
fn allowlist_is_rendered_into_the_guide() {
    let b = bundle(&["unpkg.com".into(), "cdn.example.org".into()]);
    assert!(!b.guide_markdown.contains(ALLOWLIST_MARKER));
    assert!(b.guide_markdown.contains("`https://unpkg.com`"));
    assert!(b.guide_markdown.contains("`https://cdn.example.org`"));
    assert!(!b.guide_markdown.contains("cdnjs.cloudflare.com"));
    assert_eq!(b.cdn_allowlist, vec!["unpkg.com", "cdn.example.org"]);
    assert_eq!(b.theme_css, THEME_CSS);
    let empty = bundle(&[]);
    assert!(empty.guide_markdown.contains("none"));
}

#[test]
fn sample_document_uses_only_theme_tokens_and_scans_clean() {
    let doc = FIXTURE.replace("/*THEME*/", THEME_CSS);
    let defined = cd_names(THEME_CSS);
    let used = cd_names(FIXTURE);
    assert!(!used.is_empty());
    for n in &used {
        assert!(defined.contains(n), "fixture uses unknown token {n}");
    }
    // No hard-coded colours outside the pasted theme.
    assert!(
        !FIXTURE.contains('#') || FIXTURE.matches('#').count() == FIXTURE.matches("&#").count(),
        "fixture hard-codes a colour"
    );
    let result = scan(&doc, &default_cdn_allowlist());
    assert!(result.warnings.is_empty(), "{:?}", result.warnings);
    assert!(result.hosts.contains(&"cdn.jsdelivr.net".to_string()));
    rules::check_html(&doc).unwrap();
}

#[test]
fn fixture_scan_flags_a_host_off_the_allowlist() {
    // Guards the scan assertion above: the same document warns when its CDN
    // is not allowlisted.
    let doc = FIXTURE.replace("/*THEME*/", THEME_CSS);
    let r = scan(&doc, &["unpkg.com".to_string()]);
    assert!(!r.warnings.is_empty());
}

#[test]
fn bundle_stays_under_one_harness_result_cap() {
    // doc_guide is not paged, and one harness cuts tool results at roughly
    // 10K tokens, so the serialized bundle must stay well under 30,000 bytes.
    let b = bundle(&default_cdn_allowlist());
    let bytes = serde_json::to_string(&b).unwrap().len();
    assert!(bytes < 30_000, "doc_guide bundle is {bytes} bytes");
}

#[test]
fn guide_says_secrets_are_refused() {
    let g = bundle(&default_cdn_allowlist()).guide_markdown;
    assert!(g.contains("`secret_detected`"));
}
