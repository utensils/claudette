//! Static scan of a version's HTML for what it loads (D6): the remote hosts,
//! and a warning for each script, stylesheet, font or image the document
//! frame's CSP (D5) will block. Runs once when a version is saved.

use std::collections::BTreeSet;

use super::html::{Token, tokenize};
use crate::model::{DocumentWarning, WarningCode};

/// Hosts D5 adds for one directive on top of the allowlist.
const EXTRA_STYLE_HOSTS: &[&str] = &["fonts.googleapis.com"];
const EXTRA_FONT_HOSTS: &[&str] = &["fonts.gstatic.com"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResourceKind {
    Script,
    Stylesheet,
    Font,
    Image,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ResourceRef {
    pub kind: ResourceKind,
    pub url: String,
}

/// The outcome of a scan.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScanResult {
    /// Remote hosts referenced, allowlisted or not, sorted.
    pub hosts: Vec<String>,
    pub warnings: Vec<DocumentWarning>,
}

/// Scan `html` against `allowlist` (bare hosts, as stored in settings).
pub fn scan(html: &str, allowlist: &[String]) -> ScanResult {
    let refs = resource_refs(html);
    let mut hosts = BTreeSet::new();
    let mut seen = BTreeSet::new();
    let mut warnings = Vec::new();
    for r in refs {
        let target = classify(&r.url);
        if let Target::Remote { host, .. } = &target {
            hosts.insert(host.clone());
        }
        if let Some(w) = warning_for(r.kind, &r.url, &target, allowlist)
            && seen.insert((w.code, w.host.clone().unwrap_or_else(|| r.url.clone())))
        {
            warnings.push(w);
        }
    }
    ScanResult {
        hosts: hosts.into_iter().collect(),
        warnings,
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Target {
    /// `data:` or `blob:`.
    Inline {
        scheme: &'static str,
    },
    Remote {
        host: String,
        https: bool,
    },
    /// No scheme and no host: resolves against `claudette-doc://`, which no
    /// directive allows.
    Relative,
    /// Fragment, `about:`, `javascript:` and other schemes: not a fetch the
    /// scan reports.
    Ignored,
}

fn classify(url: &str) -> Target {
    let u = url.trim();
    if u.is_empty() || u.starts_with('#') {
        return Target::Ignored;
    }
    let lower = u.to_ascii_lowercase();
    if lower.starts_with("data:") {
        return Target::Inline { scheme: "data" };
    }
    if lower.starts_with("blob:") {
        return Target::Inline { scheme: "blob" };
    }
    let (absolute, https) = if lower.starts_with("https://") {
        (u.to_string(), true)
    } else if lower.starts_with("http://") {
        (u.to_string(), false)
    } else if u.starts_with("//") {
        // Protocol-relative resolves to the document's own scheme.
        (format!("https:{u}"), false)
    } else if has_scheme(&lower) {
        return Target::Ignored;
    } else {
        return Target::Relative;
    };
    match url::Url::parse(&absolute) {
        Ok(parsed) => match parsed.host_str() {
            Some(h) => {
                let host = match parsed.port() {
                    Some(p) => format!("{h}:{p}"),
                    None => h.to_string(),
                };
                Target::Remote { host, https }
            }
            None => Target::Relative,
        },
        Err(_) => Target::Relative,
    }
}

fn has_scheme(lower: &str) -> bool {
    match lower.find(':') {
        Some(p) if p > 0 => lower[..p]
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')),
        _ => false,
    }
}

fn warning_for(
    kind: ResourceKind,
    url: &str,
    target: &Target,
    allowlist: &[String],
) -> Option<DocumentWarning> {
    let (code, noun, extra, inline_ok): (_, _, &[&str], &[&str]) = match kind {
        ResourceKind::Script => (WarningCode::BlockedScriptHost, "Script", &[], &[]),
        ResourceKind::Stylesheet => (
            WarningCode::BlockedStylesheetHost,
            "Stylesheet",
            EXTRA_STYLE_HOSTS,
            &[],
        ),
        ResourceKind::Font => (
            WarningCode::BlockedFontHost,
            "Font",
            EXTRA_FONT_HOSTS,
            &["data"],
        ),
        ResourceKind::Image => (
            WarningCode::BlockedImageHost,
            "Image",
            &[],
            &["data", "blob"],
        ),
    };
    let message = match target {
        Target::Ignored => return None,
        Target::Inline { scheme } if inline_ok.contains(scheme) => return None,
        Target::Inline { scheme } => {
            format!("{noun} from a {scheme}: URL will not load; inline it instead.")
        }
        Target::Remote { host, https: true }
            if allowlist.iter().any(|a| a == host) || extra.contains(&host.as_str()) =>
        {
            return None;
        }
        Target::Remote { host, https: true } => {
            format!("{noun} from {host} will not load: the host is not on the CDN allowlist.")
        }
        Target::Remote { host, https: false } => {
            format!("{noun} from {host} will not load: only https:// URLs are allowed.")
        }
        Target::Relative => format!(
            "{noun} at relative URL \"{}\" will not load: documents are self-contained.",
            truncate(url, 120)
        ),
    };
    let host = match target {
        Target::Remote { host, .. } => Some(host.clone()),
        _ => None,
    };
    Some(DocumentWarning {
        code,
        message,
        host,
    })
}

fn truncate(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.to_string(),
    }
}

/// Every script, stylesheet, font and image URL `html` loads.
pub(crate) fn resource_refs(html: &str) -> Vec<ResourceRef> {
    let mut out = Vec::new();
    let push = |out: &mut Vec<ResourceRef>, kind, url: &str| {
        let url = url.trim();
        if !url.is_empty() {
            out.push(ResourceRef {
                kind,
                url: url.to_string(),
            });
        }
    };
    tokenize(html, |token| match token {
        Token::Start(tag) => {
            let name = tag.name.as_str();
            match name {
                "script" => {
                    if let Some(src) = tag.attr("src") {
                        push(&mut out, ResourceKind::Script, src);
                    }
                }
                "link" => {
                    let rel = tag.attr("rel").unwrap_or("").to_ascii_lowercase();
                    let rels: Vec<&str> = rel.split_ascii_whitespace().collect();
                    let kind = if rels.contains(&"stylesheet") {
                        Some(ResourceKind::Stylesheet)
                    } else if rels.contains(&"modulepreload") {
                        Some(ResourceKind::Script)
                    } else if rels.contains(&"preload") || rels.contains(&"prefetch") {
                        match tag.attr("as").map(str::to_ascii_lowercase).as_deref() {
                            Some("script") => Some(ResourceKind::Script),
                            Some("style") => Some(ResourceKind::Stylesheet),
                            Some("font") => Some(ResourceKind::Font),
                            Some("image") => Some(ResourceKind::Image),
                            _ => None,
                        }
                    } else {
                        None
                    };
                    if let (Some(kind), Some(href)) = (kind, tag.attr("href")) {
                        push(&mut out, kind, href);
                    }
                }
                "img" | "source" | "input" | "video" | "image" => {
                    let is_image = match name {
                        "input" => tag
                            .attr("type")
                            .is_some_and(|t| t.eq_ignore_ascii_case("image")),
                        _ => true,
                    };
                    if is_image {
                        // <source src> and <video src> are media, not images.
                        if matches!(name, "img" | "input")
                            && let Some(src) = tag.attr("src")
                        {
                            push(&mut out, ResourceKind::Image, src);
                        }
                        if name == "video"
                            && let Some(poster) = tag.attr("poster")
                        {
                            push(&mut out, ResourceKind::Image, poster);
                        }
                        if name == "image" {
                            for attr in ["href", "xlink:href"] {
                                if let Some(href) = tag.attr(attr) {
                                    push(&mut out, ResourceKind::Image, href);
                                }
                            }
                        }
                        if let Some(srcset) = tag.attr("srcset") {
                            for u in srcset_urls(srcset) {
                                push(&mut out, ResourceKind::Image, u);
                            }
                        }
                    }
                }
                _ => {}
            }
            if let Some(style) = tag.attr("style") {
                for r in css_refs(style) {
                    push(&mut out, r.kind, &r.url);
                }
            }
        }
        Token::Raw { name, text } if name == "style" => {
            for r in css_refs(text) {
                push(&mut out, r.kind, &r.url);
            }
        }
        _ => {}
    });
    out
}

/// The URLs of a `srcset`, per the HTML candidate grammar: a URL is a run
/// of non-whitespace (commas inside it, as in `data:` URLs, are kept), and a
/// candidate's descriptors run to the next comma.
pub(crate) fn srcset_urls(srcset: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut rest = srcset;
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == ',');
        if rest.is_empty() {
            return out;
        }
        let end = rest
            .find(|c: char| c.is_ascii_whitespace())
            .unwrap_or(rest.len());
        let url = &rest[..end];
        rest = &rest[end..];
        let trimmed = url.trim_end_matches(',');
        if !trimmed.is_empty() {
            out.push(trimmed);
        }
        // A URL ending in a comma has no descriptors; otherwise skip them.
        if trimmed.len() == url.len() {
            rest = rest.find(',').map_or("", |p| &rest[p + 1..]);
        }
    }
}

/// URLs in CSS: `@import` is a stylesheet, `url()` inside `@font-face` a
/// font, any other `url()` an image.
pub(crate) fn css_refs(css: &str) -> Vec<ResourceRef> {
    let css = strip_css_comments(css);
    let lower = css.to_ascii_lowercase();
    let font_faces = font_face_ranges(&lower);
    let mut out = Vec::new();
    let mut import_urls = BTreeSet::new();

    let mut k = 0;
    while let Some(p) = lower[k..].find("@import") {
        let mut j = k + p + "@import".len();
        j += lower[j..].len() - lower[j..].trim_start().len();
        let rest = &css[j..];
        if lower[j..].starts_with("url(") {
            import_urls.insert(j);
            if let Some(u) = read_url_fn(&rest[4..]) {
                out.push(ResourceRef {
                    kind: ResourceKind::Stylesheet,
                    url: u,
                });
            }
        } else if let Some(q @ ('"' | '\'')) = rest.chars().next()
            && let Some(end) = rest[1..].find(q)
        {
            out.push(ResourceRef {
                kind: ResourceKind::Stylesheet,
                url: rest[1..1 + end].to_string(),
            });
        }
        k = j;
    }

    let mut k = 0;
    while let Some(p) = lower[k..].find("url(") {
        let at = k + p;
        k = at + 4;
        if import_urls.contains(&at) {
            continue;
        }
        let Some(u) = read_url_fn(&css[at + 4..]) else {
            continue;
        };
        let kind = if font_faces.iter().any(|r| r.contains(&at)) {
            ResourceKind::Font
        } else {
            ResourceKind::Image
        };
        out.push(ResourceRef { kind, url: u });
    }
    out
}

/// The argument of a `url(` whose text starts just after the parenthesis.
fn read_url_fn(rest: &str) -> Option<String> {
    let rest = rest.trim_start();
    let first = rest.chars().next()?;
    let value = if first == '"' || first == '\'' {
        let end = rest[1..].find(first)?;
        &rest[1..1 + end]
    } else {
        let end = rest.find(')')?;
        rest[..end].trim_end()
    };
    Some(value.to_string())
}

fn strip_css_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(p) = rest.find("/*") {
        out.push_str(&rest[..p]);
        match rest[p + 2..].find("*/") {
            Some(e) => {
                // Keep byte offsets stable for the range checks.
                out.push_str(&" ".repeat(e + 4));
                rest = &rest[p + 2 + e + 2..];
            }
            None => {
                out.push_str(&" ".repeat(rest.len() - p));
                rest = "";
            }
        }
    }
    out.push_str(rest);
    out
}

/// Byte ranges of each `@font-face { ... }` block.
fn font_face_ranges(lower: &str) -> Vec<std::ops::Range<usize>> {
    let mut ranges = Vec::new();
    let mut k = 0;
    while let Some(p) = lower[k..].find("@font-face") {
        let start = k + p;
        let Some(open) = lower[start..].find('{').map(|o| start + o) else {
            break;
        };
        let mut depth = 0usize;
        let mut end = lower.len();
        for (i, c) in lower[open..].char_indices() {
            match c {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        end = open + i;
                        break;
                    }
                }
                _ => {}
            }
        }
        ranges.push(open..end);
        k = end.max(open + 1);
    }
    ranges
}

#[cfg(test)]
mod tests {
    use super::*;

    fn allow() -> Vec<String> {
        vec![
            "cdn.jsdelivr.net".into(),
            "cdnjs.cloudflare.com".into(),
            "unpkg.com".into(),
        ]
    }

    fn codes(html: &str) -> Vec<(WarningCode, Option<String>)> {
        scan(html, &allow())
            .warnings
            .into_iter()
            .map(|w| (w.code, w.host))
            .collect()
    }

    #[test]
    fn off_allowlist_hosts_each_warn_once() {
        let html = r#"<html><head>
            <script src="https://evil.example/a.js"></script>
            <script src="https://evil.example/b.js"></script>
            <link rel="stylesheet" href="https://styles.example/s.css">
            <style>@font-face { font-family: X; src: url("https://fonts.example/x.woff2") format("woff2"); }</style>
            </head><body><img src="https://images.example/p.png"></body></html>"#;
        assert_eq!(
            codes(html),
            vec![
                (WarningCode::BlockedScriptHost, Some("evil.example".into())),
                (
                    WarningCode::BlockedStylesheetHost,
                    Some("styles.example".into())
                ),
                (WarningCode::BlockedFontHost, Some("fonts.example".into())),
                (WarningCode::BlockedImageHost, Some("images.example".into())),
            ]
        );
    }

    #[test]
    fn allowlisted_and_data_sources_do_not_warn() {
        let html = r#"<script src="https://cdn.jsdelivr.net/npm/chart.js"></script>
            <link rel="stylesheet" href="https://unpkg.com/x.css">
            <link rel="stylesheet" href="https://fonts.googleapis.com/css2?family=Inter">
            <style>
              @font-face { src: url(data:font/woff2;base64,AAAA); }
              @font-face { src: url('https://fonts.gstatic.com/s/inter.woff2'); }
              .hero { background: url("data:image/png;base64,iVBOR"); }
            </style>
            <img src="data:image/svg+xml,%3Csvg%3E" srcset="https://cdnjs.cloudflare.com/a.png 2x">
            <img src="blob:abc">
            <img srcset="data:image/png;base64,AAAA 1x, https://unpkg.com/b.png 2x">
            <a href="https://anywhere.example/">links are not loads</a>"#;
        let result = scan(html, &allow());
        assert!(result.warnings.is_empty(), "{:?}", result.warnings);
        assert_eq!(
            result.hosts,
            vec![
                "cdn.jsdelivr.net",
                "cdnjs.cloudflare.com",
                "fonts.googleapis.com",
                "fonts.gstatic.com",
                "unpkg.com"
            ]
        );
    }

    #[test]
    fn http_relative_and_data_script_are_blocked() {
        let found = codes(
            r#"<script src="http://cdn.jsdelivr.net/x.js"></script>
               <script src="app.js"></script>
               <script src="data:text/javascript,alert(1)"></script>
               <img src="//images.example/a.png">"#,
        );
        assert_eq!(
            found,
            vec![
                (
                    WarningCode::BlockedScriptHost,
                    Some("cdn.jsdelivr.net".into())
                ),
                (WarningCode::BlockedScriptHost, None),
                (WarningCode::BlockedScriptHost, None),
                (WarningCode::BlockedImageHost, Some("images.example".into())),
            ]
        );
    }

    #[test]
    fn css_imports_and_inline_style_attributes() {
        let refs = css_refs(
            "/* url(https://commented.example/x.png) */ @import url(\"https://a.example/i.css\"); \
             @import 'https://b.example/j.css'; .x { background-image: url(https://c.example/bg.png) }",
        );
        let pairs: Vec<_> = refs.iter().map(|r| (r.kind, r.url.as_str())).collect();
        assert_eq!(
            pairs,
            vec![
                (ResourceKind::Stylesheet, "https://a.example/i.css"),
                (ResourceKind::Stylesheet, "https://b.example/j.css"),
                (ResourceKind::Image, "https://c.example/bg.png"),
            ]
        );
        assert_eq!(
            codes(r#"<div style="background:url('https://bg.example/a.png')"></div>"#),
            vec![(WarningCode::BlockedImageHost, Some("bg.example".into()))]
        );
    }

    #[test]
    fn srcset_keeps_commas_inside_urls() {
        assert_eq!(
            srcset_urls("data:image/png;base64,AAAA 1x, a.png 2x,b.png, c.png 100w"),
            vec!["data:image/png;base64,AAAA", "a.png", "b.png", "c.png"]
        );
        assert!(srcset_urls(" , ").is_empty());
    }

    #[test]
    fn script_source_text_is_not_scanned() {
        // A URL inside inline script text is not a load the scan can see.
        assert!(codes(r#"<script>fetch("https://api.example/x")</script>"#).is_empty());
    }
}
