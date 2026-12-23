//! A document's HTML as native sections: headings, paragraphs, lists,
//! tables, code, quotes and the embedded `cd-*` rich blocks, so the pane
//! can draw a document without a webview. Inline markup becomes the
//! markdown subset `ui::markdown` already draws (`**b**`, `*i*`, `` `c` ``,
//! `~~s~~`, `[text](url)`).
//!
//! It never runs anything: `<script>`, `<style>`, `<template>` and form or
//! media elements are skipped, and a page that uses them is flagged
//! `interactive` so the pane offers "Open in browser" for the real thing.
//! Blocks come from `claudette::documents::blocks::extract`, the same
//! parser the publish checks use, matched by byte offset.

use super::figures::{Artwork, Sources};
use claudette::documents::blocks::{Extraction, extract};

/// One drawable, selectable section.
#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    Heading {
        level: u8,
        text: String,
    },
    Paragraph(String),
    List {
        items: Vec<Item>,
    },
    Quote(String),
    Code {
        lang: String,
        code: String,
    },
    Rule,
    Table {
        header: Vec<String>,
        rows: Vec<Vec<String>>,
    },
    /// `extraction.blocks[i]`.
    Block(usize),
    Image(Artwork),
    /// Alt text for an unsupported image or unavailable resource.
    Figure(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub depth: usize,
    pub ordinal: Option<u32>,
    pub text: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Preview {
    pub nodes: Vec<Node>,
    pub extraction: Extraction,
    /// The page runs scripts or uses canvas, forms, iframes or media.
    pub interactive: bool,
}

impl Preview {
    pub fn parse(html: &str) -> Self {
        Self::with_resources(html, None)
    }

    pub fn with_resources(html: &str, resources: Option<&serde_json::Value>) -> Self {
        let extraction = extract(html);
        let mut b = Builder::new(&extraction, resources);
        b.run(html);
        b.flush();
        Self {
            nodes: b.nodes,
            interactive: b.interactive,
            extraction,
        }
    }

    /// Plain text of a section, for "Ask about this" quotes.
    pub fn quote(&self, index: usize) -> Option<String> {
        let text = match self.nodes.get(index)? {
            Node::Heading { text, .. } | Node::Paragraph(text) | Node::Quote(text) => plain(text),
            Node::List { items } => items
                .iter()
                .map(|i| plain(&i.text))
                .collect::<Vec<_>>()
                .join("\n"),
            Node::Code { code, .. } => code.clone(),
            Node::Table { header, rows } => std::iter::once(header.join(" | "))
                .chain(rows.iter().map(|r| r.join(" | ")))
                .collect::<Vec<_>>()
                .join("\n"),
            Node::Block(i) => {
                let b = self.extraction.blocks.get(*i)?;
                match &b.json {
                    Some(j) => format!("<{}> {}", b.kind.tag(), j),
                    None => format!("<{}>", b.kind.tag()),
                }
            }
            Node::Rule | Node::Image(_) | Node::Figure(_) => return None,
        };
        let text = text.trim().to_string();
        (!text.is_empty()).then_some(text)
    }
}

/// Markdown inline markers removed: what the reader sees.
pub fn plain(md: &str) -> String {
    let mut out = String::with_capacity(md.len());
    let mut rest = md;
    while let Some(c) = rest.chars().next() {
        if c == '['
            && let Some(close) = rest.find("](")
            && let Some(end) = rest[close..].find(')')
        {
            out.push_str(&rest[1..close]);
            rest = &rest[close + end + 1..];
            continue;
        }
        if !matches!(c, '*' | '`' | '~') {
            out.push(c);
        }
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// Elements whose content is never shown.
const SKIP: [&str; 12] = [
    "head", "script", "style", "template", "noscript", "iframe", "object", "video", "audio",
    "canvas", "select", "svg",
];
/// Elements that make a page interactive.
const INTERACTIVE: [&str; 10] = [
    "canvas", "iframe", "form", "input", "button", "select", "textarea", "video", "audio", "object",
];
/// Elements that end the paragraph being collected.
const BLOCK: [&str; 26] = [
    "p",
    "div",
    "section",
    "article",
    "main",
    "header",
    "footer",
    "nav",
    "aside",
    "figure",
    "figcaption",
    "details",
    "summary",
    "dl",
    "dt",
    "dd",
    "body",
    "html",
    "address",
    "form",
    "fieldset",
    "legend",
    "caption",
    "center",
    "hgroup",
    "label",
];

/// A table being read: header, rows, the open row, and whether the open
/// row has a `th`.
type TableAcc = (Vec<String>, Vec<Vec<String>>, Vec<String>, bool);

struct Builder<'a> {
    ex: &'a Extraction,
    sources: Sources<'a>,
    nodes: Vec<Node>,
    interactive: bool,
    /// Inline text being collected.
    text: String,
    /// Open `ul`/`ol` (ordered, next ordinal).
    lists: Vec<(bool, u32)>,
    items: Vec<Item>,
    in_item: bool,
    heading: Option<u8>,
    quote_depth: usize,
    pre: Option<(String, String)>,
    table: Option<TableAcc>,
    cell: Option<String>,
    /// `<a href>` targets awaiting their `</a>`.
    links: Vec<Option<String>>,
}

impl<'a> Builder<'a> {
    fn new(ex: &'a Extraction, resources: Option<&'a serde_json::Value>) -> Self {
        Self {
            ex,
            sources: Sources::new(resources),
            nodes: Vec::new(),
            interactive: false,
            text: String::new(),
            lists: Vec::new(),
            items: Vec::new(),
            in_item: false,
            heading: None,
            quote_depth: 0,
            pre: None,
            table: None,
            cell: None,
            links: Vec::new(),
        }
    }

    fn sink(&mut self) -> &mut String {
        if let Some((_, code)) = &mut self.pre {
            return code;
        }
        if let Some(c) = &mut self.cell {
            return c;
        }
        &mut self.text
    }

    fn push_text(&mut self, raw: &str) {
        if self.pre.is_some() {
            self.sink().push_str(raw);
            return;
        }
        let s = self.sink();
        for c in raw.chars() {
            if c.is_whitespace() {
                if !s.is_empty() && !s.ends_with([' ', '\n']) {
                    s.push(' ');
                }
            } else {
                s.push(c);
            }
        }
    }

    fn mark(&mut self, m: &str) {
        if self.pre.is_none() {
            self.sink().push_str(m);
        }
    }

    /// End the text being collected as a heading, list item, quote or
    /// paragraph.
    fn flush_text(&mut self) {
        let text = std::mem::take(&mut self.text).trim().to_string();
        if text.is_empty() {
            return;
        }
        if self.in_item {
            let depth = self.lists.len().saturating_sub(1);
            let ordinal = self.lists.last().and_then(|(o, n)| o.then_some(*n));
            self.items.push(Item {
                depth,
                ordinal,
                text,
            });
            if let Some((true, n)) = self.lists.last_mut() {
                *n += 1;
            }
            return;
        }
        if let Some(level) = self.heading {
            self.nodes.push(Node::Heading { level, text });
        } else if self.quote_depth > 0 {
            self.nodes.push(Node::Quote(text));
        } else {
            self.nodes.push(Node::Paragraph(text));
        }
    }

    fn flush_list(&mut self) {
        if !self.items.is_empty() {
            let items = std::mem::take(&mut self.items);
            self.nodes.push(Node::List { items });
        }
    }

    fn flush(&mut self) {
        self.flush_text();
        self.flush_list();
    }

    fn run(&mut self, html: &str) {
        let mut i = 0;
        let bytes = html.as_bytes();
        while i < html.len() {
            let Some(lt) = html[i..].find('<').map(|o| i + o) else {
                self.push_text(&decode(&html[i..]));
                break;
            };
            if lt > i {
                self.push_text(&decode(&html[i..lt]));
            }
            if html[lt..].starts_with("<!--") {
                i = html[lt..].find("-->").map_or(html.len(), |e| lt + e + 3);
                continue;
            }
            if html[lt..].starts_with("<!") || html[lt..].starts_with("<?") {
                i = html[lt..].find('>').map_or(html.len(), |e| lt + e + 1);
                continue;
            }
            let Some(gt) = tag_end(html, lt) else {
                self.push_text(&decode(&html[lt..]));
                break;
            };
            let inner = &html[lt + 1..gt];
            i = gt + 1;
            let closing = inner.starts_with('/');
            let body = inner.trim_start_matches('/');
            let name_end = body
                .find(|c: char| c.is_whitespace() || c == '/')
                .unwrap_or(body.len());
            let name = body[..name_end].to_ascii_lowercase();
            if name.is_empty() || !bytes[lt + 1].is_ascii_alphabetic() && !closing {
                self.push_text(&decode(&html[lt..=gt]));
                continue;
            }
            let attrs = &body[name_end..];
            if closing {
                self.close(&name);
            } else {
                i = self.open(html, lt, i, &name, attrs);
            }
        }
    }

    /// Handle an opening tag; returns where scanning resumes.
    fn open(&mut self, html: &str, lt: usize, after: usize, name: &str, attrs: &str) -> usize {
        if INTERACTIVE.contains(&name) {
            self.interactive = true;
        }
        if name.starts_with("cd-") {
            self.flush();
            if let Some(idx) = self.ex.blocks.iter().position(|b| b.offset == lt) {
                self.nodes.push(Node::Block(idx));
            }
            return skip_to_close(html, after, name);
        }
        if name == "script" {
            let ty = attr(attrs, "type").unwrap_or_default().to_ascii_lowercase();
            if ty != "application/json" && ty != "application/ld+json" {
                self.interactive = true;
            }
            return skip_to_close(html, after, name);
        }
        if name == "svg" {
            self.flush();
            let label = attr(attrs, "aria-label").unwrap_or_else(|| "SVG figure".into());
            let end = if attrs.trim_end().ends_with('/') {
                after
            } else {
                skip_to_close(html, after, name)
            };
            self.nodes.push(
                self.sources
                    .image(attrs, &label, Some(&html[lt..end]))
                    .map(Node::Image)
                    .unwrap_or(Node::Figure(label)),
            );
            return end;
        }
        if name == "title" || SKIP.contains(&name) {
            return skip_to_close(html, after, name);
        }
        match name {
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.flush();
                self.heading = name[1..].parse().ok();
            }
            "br" => self.sink().push('\n'),
            "hr" => {
                self.flush();
                self.nodes.push(Node::Rule);
            }
            "ul" | "ol" => {
                self.flush_text();
                let start = attr(attrs, "start")
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(1);
                self.lists.push((name == "ol", start));
            }
            "li" => {
                self.flush_text();
                self.in_item = !self.lists.is_empty();
            }
            "blockquote" => {
                self.flush();
                self.quote_depth += 1;
            }
            "pre" => {
                self.flush();
                self.pre = Some((String::new(), String::new()));
            }
            "code" => {
                if let Some((lang, _)) = &mut self.pre {
                    if lang.is_empty()
                        && let Some(class) = attr(attrs, "class")
                    {
                        *lang = class
                            .split_whitespace()
                            .find_map(|c| c.strip_prefix("language-"))
                            .unwrap_or("")
                            .to_string();
                    }
                } else {
                    self.mark("`");
                }
            }
            "strong" | "b" => self.mark("**"),
            "em" | "i" => self.mark("*"),
            "del" | "s" | "strike" => self.mark("~~"),
            "a" => {
                let href = attr(attrs, "href").filter(|h| super::links::openable(h).is_some());
                if href.is_some() {
                    self.mark("[");
                }
                self.links.push(href);
            }
            "img" => {
                self.flush_text();
                let alt = attr(attrs, "alt").unwrap_or_default();
                let label = if alt.is_empty() {
                    "Image".to_owned()
                } else {
                    alt
                };
                self.nodes.push(
                    self.sources
                        .image(attrs, &label, None)
                        .map(Node::Image)
                        .unwrap_or(Node::Figure(label)),
                );
            }
            "table" => {
                self.flush();
                self.table = Some((Vec::new(), Vec::new(), Vec::new(), false));
            }
            "tr" => {
                if let Some(t) = &mut self.table {
                    t.2.clear();
                    t.3 = false;
                }
            }
            "th" | "td" => {
                if let Some(t) = &mut self.table
                    && name == "th"
                {
                    t.3 = true;
                }
                self.cell = Some(String::new());
            }
            n if BLOCK.contains(&n) => self.flush_text(),
            _ => {}
        }
        after
    }

    fn close(&mut self, name: &str) {
        match name {
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.flush_text();
                self.heading = None;
            }
            "ul" | "ol" => {
                self.flush_text();
                self.lists.pop();
                self.in_item = false;
                if self.lists.is_empty() {
                    self.flush_list();
                } else {
                    self.in_item = true;
                }
            }
            "li" => {
                self.flush_text();
                self.in_item = false;
            }
            "blockquote" => {
                self.flush();
                self.quote_depth = self.quote_depth.saturating_sub(1);
            }
            "pre" => {
                if let Some((lang, code)) = self.pre.take() {
                    let code = code
                        .strip_prefix('\n')
                        .unwrap_or(&code)
                        .trim_end()
                        .to_string();
                    // Text was decoded as it was read.
                    self.nodes.push(Node::Code { lang, code });
                }
            }
            "code" if self.pre.is_none() => self.mark("`"),
            "strong" | "b" => self.mark("**"),
            "em" | "i" => self.mark("*"),
            "del" | "s" | "strike" => self.mark("~~"),
            "a" => {
                if let Some(Some(href)) = self.links.pop() {
                    let m = format!("]({href})");
                    self.mark(&m);
                }
            }
            "th" | "td" => {
                if let (Some(c), Some(t)) = (self.cell.take(), &mut self.table) {
                    t.2.push(c.trim().to_string());
                }
            }
            "tr" => {
                if let Some(t) = &mut self.table {
                    let row = std::mem::take(&mut t.2);
                    if t.3 && t.0.is_empty() {
                        t.0 = row;
                    } else if !row.is_empty() {
                        t.1.push(row);
                    }
                }
            }
            "table" => {
                if let Some((mut header, rows, _, _)) = self.table.take() {
                    if header.is_empty() && !rows.is_empty() {
                        header = vec![String::new(); rows[0].len()];
                    }
                    if !header.is_empty() || !rows.is_empty() {
                        self.nodes.push(Node::Table { header, rows });
                    }
                }
            }
            n if BLOCK.contains(&n) => self.flush_text(),
            _ => {}
        }
    }
}

/// The `>` closing the tag that opens at `lt`, skipping quoted attributes.
fn tag_end(html: &str, lt: usize) -> Option<usize> {
    let mut quote: Option<char> = None;
    for (o, c) in html[lt + 1..].char_indices() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '>') => return Some(lt + 1 + o),
            (None, '<') if o == 0 => return None,
            _ => {}
        }
    }
    None
}

/// Resume after `</name>` (case-insensitive), or at the end.
fn skip_to_close(html: &str, from: usize, name: &str) -> usize {
    let needle = format!("</{name}");
    let lower = html[from..].to_ascii_lowercase();
    match lower.find(&needle) {
        Some(o) => {
            let at = from + o;
            html[at..].find('>').map_or(html.len(), |e| at + e + 1)
        }
        None => html.len(),
    }
}

/// An attribute's decoded value.
pub fn attr(attrs: &str, name: &str) -> Option<String> {
    let lower = attrs.to_ascii_lowercase();
    let mut from = 0;
    while let Some(o) = lower[from..].find(name) {
        let at = from + o;
        let before_ok = at == 0 || lower.as_bytes()[at - 1].is_ascii_whitespace();
        let rest = attrs[at + name.len()..].trim_start();
        if before_ok && let Some(v) = rest.strip_prefix('=') {
            let v = v.trim_start();
            let value = match v.chars().next() {
                Some(q @ ('"' | '\'')) => v[1..].split(q).next().unwrap_or(""),
                _ => v
                    .split(|c: char| c.is_whitespace() || c == '>')
                    .next()
                    .unwrap_or(""),
            };
            return Some(decode(value));
        }
        from = at + name.len();
    }
    None
}

/// Decode the character references a document is likely to use.
pub fn decode(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let tail = &rest[amp..];
        let semi = tail.as_bytes()[..tail.len().min(12)]
            .iter()
            .position(|&b| b == b';');
        let decoded = semi.and_then(|e| {
            let ent = &tail[1..e];
            let c = if let Some(hex) = ent.strip_prefix("#x").or_else(|| ent.strip_prefix("#X")) {
                u32::from_str_radix(hex, 16).ok().and_then(char::from_u32)
            } else if let Some(dec) = ent.strip_prefix('#') {
                dec.parse::<u32>().ok().and_then(char::from_u32)
            } else {
                named(ent)
            };
            c.map(|c| (c, e + 1))
        });
        match decoded {
            Some((c, len)) => {
                out.push(c);
                rest = &tail[len..];
            }
            None => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn named(ent: &str) -> Option<char> {
    Some(match ent {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{a0}',
        "mdash" => '—',
        "ndash" => '–',
        "hellip" => '…',
        "lsquo" => '‘',
        "rsquo" => '’',
        "ldquo" => '“',
        "rdquo" => '”',
        "middot" => '·',
        "bull" => '•',
        "copy" => '©',
        "reg" => '®',
        "trade" => '™',
        "times" => '×',
        "minus" => '−',
        "rarr" => '→',
        "larr" => '←',
        "uarr" => '↑',
        "darr" => '↓',
        "le" => '≤',
        "ge" => '≥',
        "ne" => '≠',
        "deg" => '°',
        "check" => '✓',
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn structure_becomes_sections() {
        let html = r#"<!doctype html><html><head><title>T</title><style>p{color:red}</style></head>
<body><h1>Weekly <em>report</em></h1>
<p>Latency fell by <strong>12%</strong> &mdash; see <a href="https://example.com">the run</a>.</p>
<ul><li>one</li><li>two<ul><li>nested</li></ul></li></ul>
<ol start="3"><li>three</li><li>four</li></ol>
<blockquote>Quoted</blockquote>
<pre><code class="language-rust">fn main() {
    let a = 1 &lt; 2;
}</code></pre>
<hr>
<table><tr><th>Name</th><th>Value</th></tr><tr><td>p50</td><td>41</td></tr></table>
</body></html>"#;
        let p = Preview::parse(html);
        assert!(!p.interactive);
        assert_eq!(
            p.nodes[0],
            Node::Heading {
                level: 1,
                text: "Weekly *report*".into()
            }
        );
        assert_eq!(
            p.nodes[1],
            Node::Paragraph("Latency fell by **12%** — see [the run](https://example.com).".into())
        );
        let Node::List { items } = &p.nodes[2] else {
            panic!("{:?}", p.nodes[2]);
        };
        assert_eq!(
            items
                .iter()
                .map(|i| (i.depth, i.text.as_str()))
                .collect::<Vec<_>>(),
            vec![(0, "one"), (0, "two"), (1, "nested")]
        );
        let Node::List { items } = &p.nodes[3] else {
            panic!();
        };
        assert_eq!(items[0].ordinal, Some(3));
        assert_eq!(items[1].ordinal, Some(4));
        assert_eq!(p.nodes[4], Node::Quote("Quoted".into()));
        assert_eq!(
            p.nodes[5],
            Node::Code {
                lang: "rust".into(),
                code: "fn main() {\n    let a = 1 < 2;\n}".into()
            }
        );
        assert_eq!(p.nodes[6], Node::Rule);
        assert_eq!(
            p.nodes[7],
            Node::Table {
                header: vec!["Name".into(), "Value".into()],
                rows: vec![vec!["p50".into(), "41".into()]]
            }
        );
        assert_eq!(p.nodes.len(), 8, "the title and style never show");
    }

    #[test]
    fn blocks_are_matched_by_offset_and_scripts_flag_interactive() {
        let html = r##"<p>Intro</p>
<script type="application/json" id="m">{"items":[{"label":"Runs","value":12}]}</script>
<cd-metrics src="#m"></cd-metrics>
<cd-callout kind="risk">Rollout touches billing</cd-callout>
<script>document.body.innerHTML = ""</script>"##;
        let p = Preview::parse(html);
        assert!(p.interactive);
        assert_eq!(p.extraction.blocks.len(), 2);
        assert_eq!(p.nodes[1], Node::Block(0));
        assert_eq!(p.nodes[2], Node::Block(1));
        assert!(p.extraction.blocks[0].is_valid());
        assert_eq!(p.nodes.len(), 3, "block inner text is not repeated");
        assert!(p.quote(1).unwrap().starts_with("<cd-metrics>"));
    }

    #[test]
    fn quotes_are_plain_text() {
        let p = Preview::parse(
            "<p>See <a href=\"https://x.y\">this</a> and **not** <code>x</code></p>",
        );
        assert_eq!(p.quote(0).unwrap(), "See this and not x");
        assert_eq!(plain("[a](https://b) *c*"), "a c");
    }

    #[test]
    fn entities_and_attributes() {
        assert_eq!(
            decode("a &amp; b &#x41;&#66; &bogus; &"),
            "a & b AB &bogus; &"
        );
        assert_eq!(
            attr(" class=\"x y\" href='h'", "href").as_deref(),
            Some("h")
        );
        assert_eq!(attr(" data-href=\"no\"", "href"), None);
        assert_eq!(attr(" start=3", "start").as_deref(), Some("3"));
    }

    #[test]
    fn embedded_artwork_survives_parsing_but_remote_images_stay_placeholders() {
        let p = Preview::parse(
            r#"<img alt="Local" src="data:image/png;base64,iVBORw0KGgo="><svg width="48" height="32"><rect width="48" height="32"/></svg><img src="https://example.invalid/image.png" alt="Remote">"#,
        );
        assert_eq!(p.nodes.len(), 3);
        assert!(matches!(&p.nodes[0], Node::Image(_)));
        assert!(matches!(&p.nodes[1], Node::Image(_)));
        assert_eq!(p.nodes[2], Node::Figure("Remote".to_owned()));
    }

    #[test]
    fn javascript_links_are_dropped_and_canvas_is_interactive() {
        let p = Preview::parse(
            "<p><a href=\"javascript:alert(1)\">x</a></p><canvas id=c></canvas><img alt=\"Chart\">",
        );
        assert_eq!(p.nodes[0], Node::Paragraph("x".into()));
        assert!(p.interactive);
        assert_eq!(p.nodes[1], Node::Figure("Chart".into()));
    }

    #[test]
    fn malformed_html_never_panics() {
        for html in [
            "<",
            "<p",
            "<p>unterminated",
            "</div></p>",
            "<a href=\"x>y</a>",
            "<<>>",
            "&#xFFFFFFFF;",
            "<p>&日本語テスト</p>",
            "<p>&éééééé</p>",
        ] {
            let _ = Preview::parse(html);
        }
        assert_eq!(decode("&日本語テスト"), "&日本語テスト");
        assert_eq!(decode("&éééééé"), "&éééééé");
    }
}
