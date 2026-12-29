//! Static scan of a version's HTML for what it loads (D6): the remote hosts,
//! and a warning for each script, stylesheet, font or image the document
//! frame's CSP (D5) will block. Runs once when a version is saved.

use std::collections::BTreeSet;

use super::html::{Token, tokenize};
use crate::model::{DocumentWarning, WarningCode};

/// The shared block kit documents load (rich blocks D3). Served by the app,
/// never a CDN, so never reported as a blocked host.
pub const KIT_BLOCKS_URL: &str = "claudette-doc://kit/blocks.js";
/// The same kit as WebView2 on Windows addresses custom schemes.
pub const KIT_BLOCKS_URL_WINDOWS: &str = "http://claudette-doc.localhost/kit/blocks.js";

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
    if loads_kit_as_module(html) {
        warnings.push(DocumentWarning {
            code: WarningCode::BlockedScriptHost,
            message: format!(
                "The block kit will not load as a module: use a classic \
                 <script src=\"{KIT_BLOCKS_URL}\"></script>, without type=\"module\" or import."
            ),
            host: None,
        });
    }
    ScanResult {
        hosts: hosts.into_iter().collect(),
        warnings,
    }
}

/// Whether module source `js` imports the kit (`import "…"`, `from "…"`,
/// `import("…")`). [`script_imports`] keeps only http(s) URLs, so the
/// `claudette-doc:` shape is looked for here.
fn imports_kit(js: &str) -> bool {
    let b = js.as_bytes();
    [KIT_BLOCKS_URL, KIT_BLOCKS_URL_WINDOWS].iter().any(|url| {
        ['"', '\'', '`'].iter().any(|q| {
            js.match_indices(&format!("{q}{url}{q}"))
                .any(|(at, _)| follows_import(b, at))
        })
    })
}

/// Whether `html` loads the block kit as a module: `<script type="module"
/// src=kit>` or an `import` of it in an inline module. Neither loads: the
/// document's opaque origin fails the module CORS check on the kit, so only
/// the classic form works (and only it is inlined on export).
fn loads_kit_as_module(html: &str) -> bool {
    let is_kit = |u: &str| {
        let lower = u.trim().to_ascii_lowercase();
        lower == KIT_BLOCKS_URL || lower == KIT_BLOCKS_URL_WINDOWS
    };
    let mut found = false;
    let mut module = false;
    tokenize(html, |token| match token {
        Token::Start(tag) if tag.name == "script" => {
            module = tag
                .attr("type")
                .is_some_and(|t| t.trim().eq_ignore_ascii_case("module"));
            found |= module && tag.attr("src").is_some_and(is_kit);
        }
        Token::Raw { name, text } if name == "script" => {
            found |= module && imports_kit(text);
        }
        _ => {}
    });
    found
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
    if lower == KIT_BLOCKS_URL || lower == KIT_BLOCKS_URL_WINDOWS {
        return Target::Ignored;
    }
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
        Token::Raw { name, text } if name == "script" => {
            for u in script_imports(text) {
                push(&mut out, ResourceKind::Script, u);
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

/// Absolute URLs an inline script imports: `import x from "…"`,
/// `export … from "…"`, `import "…"` and `import("…")`. Bare and relative
/// specifiers are left out (an import map may resolve them). One pass: each
/// string literal is skipped whole, and the look-back before a quote only
/// crosses the whitespace since the previous token.
pub(crate) fn script_imports(js: &str) -> Vec<&str> {
    let b = js.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let q = b[i];
        if !matches!(q, b'"' | b'\'' | b'`') {
            i += 1;
            continue;
        }
        let mut j = i + 1;
        while j < b.len() && b[j] != q && !(q != b'`' && b[j] == b'\n') {
            j += if b[j] == b'\\' { 2 } else { 1 };
        }
        if j < b.len() && b[j] == q {
            let literal = &js[i + 1..j];
            if is_absolute_url(literal) && follows_import(b, i) {
                out.push(literal);
            }
            i = j + 1;
        } else {
            i = j;
        }
    }
    out
}

fn is_absolute_url(s: &str) -> bool {
    let lower = s.get(..8).unwrap_or(s).to_ascii_lowercase();
    lower.starts_with("https://") || lower.starts_with("http://") || lower.starts_with("//")
}

/// Whether the quote at `quote` follows `from`, `import` or `import(`.
fn follows_import(b: &[u8], quote: usize) -> bool {
    let skip_ws = |mut k: usize| {
        while k > 0 && b[k - 1].is_ascii_whitespace() {
            k -= 1;
        }
        k
    };
    let mut k = skip_ws(quote);
    let mut paren = false;
    if k > 0 && b[k - 1] == b'(' {
        paren = true;
        k = skip_ws(k - 1);
    }
    let word_ends_at = |word: &[u8]| {
        k >= word.len()
            && &b[k - word.len()..k] == word
            && (k == word.len() || {
                let c = b[k - word.len() - 1];
                !(c.is_ascii_alphanumeric() || c == b'_' || c == b'$' || c == b'.')
            })
    };
    word_ends_at(b"import") || (!paren && word_ends_at(b"from"))
}

/// URLs in CSS: `@import` is a stylesheet, `url()` inside `@font-face` a
/// font, any other `url()` an image. Linear in the input: every search for a
/// closing `)` or quote goes through a [`NextByte`] cursor, and font-face
/// ranges are walked in order.
pub(crate) fn css_refs(css: &str) -> Vec<ResourceRef> {
    let css = strip_css_comments(css);
    let lower = css.to_ascii_lowercase();
    let font_faces = font_face_ranges(&lower);
    let mut out = Vec::new();
    let mut import_urls = BTreeSet::new();

    let mut closers = Closers::new(css.as_bytes());
    let mut k = 0;
    while let Some(p) = lower[k..].find("@import") {
        let mut j = k + p + "@import".len();
        j += lower[j..].len() - lower[j..].trim_start().len();
        if lower[j..].starts_with("url(") {
            import_urls.insert(j);
            if let Some(u) = read_url_fn(&css, j + 4, &mut closers) {
                out.push(ResourceRef {
                    kind: ResourceKind::Stylesheet,
                    url: u,
                });
            }
        } else if let Some(q @ (b'"' | b'\'')) = css.as_bytes().get(j).copied()
            && let Some(end) = closers.quote(q).at_or_after(j + 1)
        {
            out.push(ResourceRef {
                kind: ResourceKind::Stylesheet,
                url: css[j + 1..end].to_string(),
            });
        }
        k = j;
    }

    let mut closers = Closers::new(css.as_bytes());
    let mut face = 0;
    let mut k = 0;
    while let Some(p) = lower[k..].find("url(") {
        let at = k + p;
        k = at + 4;
        if import_urls.contains(&at) {
            continue;
        }
        let Some(u) = read_url_fn(&css, at + 4, &mut closers) else {
            continue;
        };
        while face < font_faces.len() && font_faces[face].end <= at {
            face += 1;
        }
        let kind = if font_faces.get(face).is_some_and(|r| r.contains(&at)) {
            ResourceKind::Font
        } else {
            ResourceKind::Image
        };
        out.push(ResourceRef { kind, url: u });
    }
    out
}

/// The next index of one byte at or after a position, for nondecreasing
/// positions. Each byte of the input is examined at most once over all
/// queries, so many unclosed `url(` cost linear time, not quadratic.
struct NextByte<'a> {
    hay: &'a [u8],
    byte: u8,
    /// The answer to the last query; `Some(None)` means none to the end.
    cached: Option<Option<usize>>,
}

impl<'a> NextByte<'a> {
    fn new(hay: &'a [u8], byte: u8) -> Self {
        Self {
            hay,
            byte,
            cached: None,
        }
    }

    fn at_or_after(&mut self, from: usize) -> Option<usize> {
        match self.cached {
            Some(None) => return None,
            Some(Some(p)) if p >= from => return Some(p),
            _ => {}
        }
        let found = self
            .hay
            .get(from..)
            .and_then(|s| s.iter().position(|&b| b == self.byte))
            .map(|i| from + i);
        self.cached = Some(found);
        found
    }
}

/// Cursors for the bytes that close a CSS `url(` value or string.
struct Closers<'a> {
    paren: NextByte<'a>,
    double: NextByte<'a>,
    single: NextByte<'a>,
}

impl<'a> Closers<'a> {
    fn new(hay: &'a [u8]) -> Self {
        Self {
            paren: NextByte::new(hay, b')'),
            double: NextByte::new(hay, b'"'),
            single: NextByte::new(hay, b'\''),
        }
    }

    fn quote(&mut self, q: u8) -> &mut NextByte<'a> {
        if q == b'"' {
            &mut self.double
        } else {
            &mut self.single
        }
    }
}

/// The argument of the `url(` whose value starts at byte `from` of `css`.
fn read_url_fn(css: &str, from: usize, closers: &mut Closers<'_>) -> Option<String> {
    let rest = css.get(from..)?;
    let start = from + (rest.len() - rest.trim_start().len());
    let first = *css.as_bytes().get(start)?;
    let value = if first == b'"' || first == b'\'' {
        let end = closers.quote(first).at_or_after(start + 1)?;
        &css[start + 1..end]
    } else {
        let end = closers.paren.at_or_after(start)?;
        css[start..end].trim_end()
    };
    Some(value.to_string())
}

pub(crate) fn strip_css_comments(css: &str) -> String {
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
    fn module_imports_in_inline_scripts_are_scanned() {
        let html = r#"<script type="module">
            import { a } from "https://esm.example/a.js";
            import 'https://side.example/b.js';
            export * from 'https://re.example/d.js';
            const m = await import ( `https://dyn.example/c.js` );
            import ok from "https://cdn.jsdelivr.net/npm/ok/+esm";
            import local from "./local.js";
            import react from "react";
            const s = "https://not-an-import.example/x";
            obj.import("https://method.example/y");
            // it's a comment with an apostrophe
            </script>"#;
        assert_eq!(
            codes(html),
            vec![
                (WarningCode::BlockedScriptHost, Some("esm.example".into())),
                (WarningCode::BlockedScriptHost, Some("side.example".into())),
                (WarningCode::BlockedScriptHost, Some("re.example".into())),
                (WarningCode::BlockedScriptHost, Some("dyn.example".into())),
            ]
        );
    }

    #[test]
    fn the_block_kit_is_never_a_blocked_host() {
        let html = format!(
            r#"<script src="{KIT_BLOCKS_URL}"></script>
               <script src="{KIT_BLOCKS_URL_WINDOWS}"></script>"#
        );
        let r = scan(&html, &allow());
        assert!(r.warnings.is_empty(), "{:?}", r.warnings);
        assert!(r.hosts.is_empty(), "{:?}", r.hosts);
        // Only that one file: anything else on the host still warns.
        assert_eq!(
            codes(r#"<script src="http://claudette-doc.localhost/kit/other.js"></script>"#),
            vec![(
                WarningCode::BlockedScriptHost,
                Some("claudette-doc.localhost".into())
            )]
        );
    }

    #[test]
    fn the_block_kit_as_a_module_warns_once_with_the_classic_form() {
        for html in [
            format!(r#"<script type="module" src="{KIT_BLOCKS_URL}"></script>"#),
            format!(r#"<script type=" MODULE " src="{KIT_BLOCKS_URL_WINDOWS}"></script>"#),
            format!(r#"<script type="module">import "{KIT_BLOCKS_URL}";</script>"#),
            format!(
                r#"<script type="module" src="{KIT_BLOCKS_URL}"></script>
                   <script type="module">import "{KIT_BLOCKS_URL_WINDOWS}";</script>"#
            ),
        ] {
            let r = scan(&html, &allow());
            assert_eq!(r.warnings.len(), 1, "{html}: {:?}", r.warnings);
            let w = &r.warnings[0];
            assert_eq!(
                (w.code, w.host.as_deref()),
                (WarningCode::BlockedScriptHost, None)
            );
            assert!(
                w.message
                    .contains(r#"use a classic <script src="claudette-doc://kit/blocks.js">"#),
                "{}",
                w.message
            );
            assert!(r.hosts.is_empty());
        }
        // A classic kit script and a module that does not import the kit are fine.
        assert!(codes(&format!(
            r#"<script src="{KIT_BLOCKS_URL}"></script><script type="module">const k = "{KIT_BLOCKS_URL}";</script>"#
        ))
        .is_empty());
    }

    #[test]
    fn script_source_text_is_not_scanned() {
        // A URL inside inline script text is not a load the scan can see.
        assert!(codes(r#"<script>fetch("https://api.example/x")</script>"#).is_empty());
    }
}
