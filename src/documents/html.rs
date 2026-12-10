//! Reads stored HTML: visible text, the `<title>`, and the URLs it loads.
//! Nothing here rewrites a document; versions are stored as written.
//!
//! A small hand-written tokenizer rather than a full HTML5 parser: the store
//! needs text boundaries and a handful of attributes, never a DOM, and the
//! tokenizer cannot fail, so unparseable input yields empty text instead of an
//! error. It follows the HTML5 tokenizer where that matters here: raw-text
//! elements (`script`, `style`, ...) end only at their own end tag, quoted
//! attribute values may contain `>`, and a tag cut off by the end of input is
//! dropped.

/// Elements whose content is never shown (D7).
const HIDDEN: &[&str] = &["script", "style", "template", "noscript", "head", "svg"];

/// Elements whose content is raw text (or escapable raw text), ending only at
/// the matching end tag.
const RAW_TEXT: &[&str] = &[
    "script", "style", "xmp", "iframe", "noembed", "noframes", "noscript", "title", "textarea",
];

/// Raw-text elements whose content is rendered.
const RAW_VISIBLE: &[&str] = &["textarea", "xmp"];

/// Elements allowed inside `<head>`; any other start tag closes it.
const HEAD_CONTENT: &[&str] = &[
    "title", "meta", "link", "style", "script", "noscript", "base", "template",
];

/// Elements that start a new line of visible text.
const BLOCK: &[&str] = &[
    "address",
    "article",
    "aside",
    "blockquote",
    "body",
    "br",
    "caption",
    "dd",
    "details",
    "dialog",
    "div",
    "dl",
    "dt",
    "fieldset",
    "figcaption",
    "figure",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "header",
    "hgroup",
    "hr",
    "html",
    "legend",
    "li",
    "main",
    "nav",
    "ol",
    "option",
    "p",
    "pre",
    "section",
    "summary",
    "table",
    "tbody",
    "td",
    "tfoot",
    "th",
    "thead",
    "tr",
    "ul",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Tag {
    /// Lowercased.
    pub name: String,
    /// Names lowercased, values as written (entities decoded).
    pub attrs: Vec<(String, String)>,
    pub self_closing: bool,
}

impl Tag {
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Token<'a> {
    Text(&'a str),
    Start(Tag),
    End(String),
    /// Content of a raw-text element, undecoded. `name` is the element.
    Raw {
        name: String,
        text: &'a str,
    },
}

/// Walk `html`, calling `f` per token. Never fails.
pub(crate) fn tokenize<'a>(html: &'a str, mut f: impl FnMut(Token<'a>)) {
    tokenize_at(html, |token, _| f(token));
}

/// [`tokenize`], also passing the byte offset in `html` where each token
/// starts: the `<` of a start or end tag, the first byte of text or raw
/// content.
pub(crate) fn tokenize_at<'a>(html: &'a str, mut f: impl FnMut(Token<'a>, usize)) {
    let bytes = html.as_bytes();
    let mut i = 0;
    let mut text_start = 0;
    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        let next = bytes.get(i + 1).copied();
        let flush = |f: &mut dyn FnMut(Token<'a>, usize), end: usize| {
            if end > text_start {
                f(Token::Text(&html[text_start..end]), text_start);
            }
        };
        match next {
            Some(b'!') if html[i..].starts_with("<!--") => {
                flush(&mut f, i);
                i = match html[i + 4..].find("-->") {
                    Some(p) => i + 4 + p + 3,
                    None => bytes.len(),
                };
                text_start = i;
            }
            Some(b'!') | Some(b'?') => {
                flush(&mut f, i);
                i = skip_past(bytes, i + 2, b'>');
                text_start = i;
            }
            Some(b'/') => {
                flush(&mut f, i);
                match bytes.get(i + 2) {
                    Some(c) if c.is_ascii_alphabetic() => {
                        let name_end = scan_name(bytes, i + 2);
                        let name = html[i + 2..name_end].to_ascii_lowercase();
                        let end = skip_past(bytes, name_end, b'>');
                        if end <= bytes.len() && bytes.get(end - 1) == Some(&b'>') {
                            f(Token::End(name), i);
                        }
                        i = end;
                    }
                    // `</>` is ignored; `</` + anything else is a bogus comment.
                    _ => i = skip_past(bytes, i + 2, b'>'),
                }
                text_start = i;
            }
            Some(c) if c.is_ascii_alphabetic() => {
                flush(&mut f, i);
                let tag_at = i;
                let Some((tag, end)) = parse_start_tag(html, i + 1) else {
                    // Cut off by the end of input: dropped.
                    return;
                };
                i = end;
                text_start = i;
                let raw = RAW_TEXT.contains(&tag.name.as_str());
                let name = tag.name.clone();
                f(Token::Start(tag), tag_at);
                if raw {
                    let (content_end, after) = find_raw_end(html, i, &name);
                    if content_end > i {
                        f(
                            Token::Raw {
                                name: name.clone(),
                                text: &html[i..content_end],
                            },
                            i,
                        );
                    }
                    if after.is_some() {
                        f(Token::End(name), content_end);
                    }
                    i = after.unwrap_or(bytes.len());
                    text_start = i;
                }
            }
            // A `<` that starts no tag is text.
            _ => i += 1,
        }
    }
    if text_start < bytes.len() {
        f(Token::Text(&html[text_start..]), text_start);
    }
}

/// Where a `<meta>` must go to land in the document's `<head>` as the HTML
/// parser sees it: after a leading doctype, then after an `<html>` and a
/// `<head>` start tag if those come next. Comments are never skipped: where
/// one ends differs between `-->`, `--!>` and the `<!-->` forms, so the
/// offset stops at the first comment and the parser puts a meta placed before
/// it in the head. Anything else also starts the implicit head, so the offset
/// is just before it. Start tags are read with the same rules as everywhere
/// else here (a quoted `>` does not end a tag).
pub(crate) fn head_insert_offset(html: &str) -> usize {
    let bytes = html.as_bytes();
    let mut i = if html.starts_with('\u{feff}') { 3 } else { 0 };
    let mut at = i;
    let mut seen_html = false;
    let mut seen_doctype = false;
    loop {
        while i < bytes.len() && is_space(bytes[i]) {
            i += 1;
        }
        if !seen_html
            && !seen_doctype
            && bytes
                .get(i..i + 9)
                .is_some_and(|d| d.eq_ignore_ascii_case(b"<!doctype"))
        {
            seen_doctype = true;
            i = skip_past(bytes, i + 2, b'>');
            at = i;
            continue;
        }
        let starts_tag = bytes.get(i) == Some(&b'<')
            && bytes.get(i + 1).is_some_and(|c| c.is_ascii_alphabetic());
        if starts_tag && let Some((tag, end)) = parse_start_tag(html, i + 1) {
            if tag.name == "html" && !seen_html {
                seen_html = true;
                i = end;
                at = i;
                continue;
            }
            if tag.name == "head" {
                return end;
            }
        }
        return at;
    }
}

/// Index just past the next `stop` at or after `from`, or the end.
fn skip_past(bytes: &[u8], from: usize, stop: u8) -> usize {
    match bytes
        .get(from..)
        .and_then(|s| s.iter().position(|&b| b == stop))
    {
        Some(p) => from + p + 1,
        None => bytes.len(),
    }
}

fn scan_name(bytes: &[u8], from: usize) -> usize {
    let mut j = from;
    while j < bytes.len()
        && !matches!(
            bytes[j],
            b' ' | b'\t' | b'\n' | b'\r' | b'\x0c' | b'/' | b'>'
        )
    {
        j += 1;
    }
    j
}

fn is_space(b: u8) -> bool {
    matches!(b, b' ' | b'\t' | b'\n' | b'\r' | b'\x0c')
}

/// Parse a start tag whose name begins at `from` (just after `<`). Returns
/// the tag and the index just past its `>`, or `None` at end of input.
fn parse_start_tag(html: &str, from: usize) -> Option<(Tag, usize)> {
    let bytes = html.as_bytes();
    let name_end = scan_name(bytes, from);
    let name = html[from..name_end].to_ascii_lowercase();
    let mut attrs: Vec<(String, String)> = Vec::new();
    let mut j = name_end;
    let mut self_closing = false;
    loop {
        while j < bytes.len() && is_space(bytes[j]) {
            j += 1;
        }
        let b = *bytes.get(j)?;
        match b {
            b'>' => {
                return Some((
                    Tag {
                        name,
                        attrs,
                        self_closing,
                    },
                    j + 1,
                ));
            }
            b'/' => {
                self_closing = bytes.get(j + 1) == Some(&b'>');
                j += 1;
                continue;
            }
            _ => {}
        }
        self_closing = false;
        let an_start = j;
        // An attribute name may start with `=`; it runs to space, `/`, `>` or `=`.
        j += 1;
        while j < bytes.len()
            && !matches!(
                bytes[j],
                b' ' | b'\t' | b'\n' | b'\r' | b'\x0c' | b'/' | b'>' | b'='
            )
        {
            j += 1;
        }
        let attr_name = html[an_start..j].to_ascii_lowercase();
        while j < bytes.len() && is_space(bytes[j]) {
            j += 1;
        }
        let mut value = String::new();
        if bytes.get(j) == Some(&b'=') {
            j += 1;
            while j < bytes.len() && is_space(bytes[j]) {
                j += 1;
            }
            match *bytes.get(j)? {
                q @ (b'"' | b'\'') => {
                    let close = bytes[j + 1..].iter().position(|&c| c == q)?;
                    value = decode_entities(&html[j + 1..j + 1 + close]);
                    j += close + 2;
                }
                _ => {
                    let vs = j;
                    while j < bytes.len() && !is_space(bytes[j]) && bytes[j] != b'>' {
                        j += 1;
                    }
                    value = decode_entities(&html[vs..j]);
                }
            }
        }
        // The first of duplicate attributes wins.
        if !attrs.iter().any(|(n, _)| *n == attr_name) {
            attrs.push((attr_name, value));
        }
    }
}

/// Where the raw text of `<name>` that starts at `from` ends: the index of
/// `</name` and the index just past that end tag's `>`. Unterminated content
/// runs to the end with no end tag.
fn find_raw_end(html: &str, from: usize, name: &str) -> (usize, Option<usize>) {
    let bytes = html.as_bytes();
    let mut k = from;
    while let Some(p) = html[k..].find("</") {
        let at = k + p;
        let ns = at + 2;
        let ne = ns + name.len();
        if ne <= bytes.len()
            && html.is_char_boundary(ne)
            && html[ns..ne].eq_ignore_ascii_case(name)
            && bytes
                .get(ne)
                .is_none_or(|&c| is_space(c) || c == b'/' || c == b'>')
        {
            return (at, Some(skip_past(bytes, ne, b'>')));
        }
        k = at + 2;
    }
    (bytes.len(), None)
}

/// The visible text of a document (D7): `script`, `style`, `template`,
/// `noscript`, `head` and `svg` are dropped, each block element starts a new
/// line, and whitespace inside a line collapses to single spaces. Never
/// fails; input that holds no visible text gives `""`.
pub fn visible_text(html: &str) -> String {
    let mut out = TextBuilder::default();
    let mut hidden = HiddenStack::default();
    tokenize(html, |token| match token {
        Token::Text(t) => {
            if hidden.top_is("head") && t.chars().any(|c| !c.is_whitespace()) {
                // Text in <head> implies <body>.
                hidden.pop();
            }
            if hidden.is_empty() {
                out.push(&decode_entities(t));
            }
        }
        Token::Start(tag) => {
            let name = tag.name.as_str();
            if hidden.top_is("head") && !HEAD_CONTENT.contains(&name) {
                hidden.pop();
            }
            // `<svg/>` is really empty; other hidden elements ignore `/>`.
            if let Some(kind) = hidden_kind(name)
                && !(name == "svg" && tag.self_closing)
            {
                hidden.push(kind);
                return;
            }
            if hidden.is_empty() && BLOCK.contains(&name) {
                out.break_line();
            }
        }
        Token::End(name) => {
            if !hidden.close(&name) && hidden.is_empty() && BLOCK.contains(&name.as_str()) {
                out.break_line();
            }
        }
        Token::Raw { name, text } => {
            if hidden.is_empty() && RAW_VISIBLE.contains(&name.as_str()) {
                if name == "xmp" {
                    out.push(text);
                } else {
                    out.push(&decode_entities(text));
                }
            }
        }
    });
    out.finish()
}

fn hidden_kind(name: &str) -> Option<usize> {
    HIDDEN.iter().position(|h| *h == name)
}

/// Open hidden elements, by index into [`HIDDEN`], with a count per kind so
/// an end tag that matches nothing open costs O(1). Closing scans down only
/// through the elements it removes, so the stack stays linear overall.
#[derive(Default)]
struct HiddenStack {
    stack: Vec<usize>,
    open: [usize; HIDDEN.len()],
}

impl HiddenStack {
    fn is_empty(&self) -> bool {
        self.stack.is_empty()
    }

    fn top_is(&self, name: &str) -> bool {
        self.stack.last().is_some_and(|&k| HIDDEN[k] == name)
    }

    fn push(&mut self, kind: usize) {
        self.stack.push(kind);
        self.open[kind] += 1;
    }

    fn pop(&mut self) {
        if let Some(k) = self.stack.pop() {
            self.open[k] -= 1;
        }
    }

    /// Close the innermost open `name` and everything inside it. False when
    /// no such element is open.
    fn close(&mut self, name: &str) -> bool {
        let Some(kind) = hidden_kind(name) else {
            return false;
        };
        if self.open[kind] == 0 {
            return false;
        }
        while let Some(k) = self.stack.pop() {
            self.open[k] -= 1;
            if k == kind {
                break;
            }
        }
        true
    }
}

/// The document's `<title>` text, if it has a non-empty one.
pub fn title(html: &str) -> Option<String> {
    let mut found: Option<String> = None;
    let mut svg_depth = 0usize;
    tokenize(html, |token| {
        if found.is_some() {
            return;
        }
        match token {
            Token::Start(tag) if tag.name == "svg" && !tag.self_closing => svg_depth += 1,
            Token::End(name) if name == "svg" => svg_depth = svg_depth.saturating_sub(1),
            Token::Raw { name, text } if name == "title" && svg_depth == 0 => {
                let t = collapse_whitespace(&decode_entities(text));
                if !t.is_empty() {
                    found = Some(t);
                }
            }
            _ => {}
        }
    });
    found
}

fn collapse_whitespace(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[derive(Default)]
struct TextBuilder {
    lines: Vec<String>,
    current: String,
}

impl TextBuilder {
    fn push(&mut self, s: &str) {
        self.current.push_str(s);
    }

    fn break_line(&mut self) {
        let line = collapse_whitespace(&self.current);
        if !line.is_empty() {
            self.lines.push(line);
        }
        self.current.clear();
    }

    fn finish(mut self) -> String {
        self.break_line();
        self.lines.join("\n")
    }
}

/// Decode character references: numeric ones and the common named ones.
/// Anything else is left as written.
pub(crate) fn decode_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(p) = rest.find('&') {
        out.push_str(&rest[..p]);
        rest = &rest[p..];
        let end = rest[1..]
            .find(|c: char| !c.is_ascii_alphanumeric() && c != '#')
            .map(|e| e + 1)
            .unwrap_or(rest.len());
        let body = &rest[1..end];
        let has_semi = rest[end..].starts_with(';');
        if let Some(c) = decode_reference(body) {
            out.push(c);
            rest = &rest[end + usize::from(has_semi)..];
        } else {
            out.push('&');
            rest = &rest[1..];
        }
    }
    out.push_str(rest);
    out
}

fn decode_reference(body: &str) -> Option<char> {
    if let Some(num) = body.strip_prefix('#') {
        let code = match num.strip_prefix(['x', 'X']) {
            Some(hex) => u32::from_str_radix(hex, 16).ok()?,
            None => num.parse().ok()?,
        };
        return Some(
            char::from_u32(code)
                .filter(|c| *c != '\0')
                .unwrap_or('\u{FFFD}'),
        );
    }
    Some(match body {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{a0}',
        "copy" => '©',
        "reg" => '®',
        "trade" => '™',
        "mdash" => '—',
        "ndash" => '–',
        "hellip" => '…',
        "lsquo" => '‘',
        "rsquo" => '’',
        "ldquo" => '“',
        "rdquo" => '”',
        "laquo" => '«',
        "raquo" => '»',
        "middot" => '·',
        "bull" => '•',
        "times" => '×',
        "divide" => '÷',
        "minus" => '−',
        "deg" => '°',
        "euro" => '€',
        "pound" => '£',
        "yen" => '¥',
        "cent" => '¢',
        "sect" => '§',
        "para" => '¶',
        "larr" => '←',
        "rarr" => '→',
        "uarr" => '↑',
        "darr" => '↓',
        "check" => '✓',
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_block_boundaries_and_collapses_inline_whitespace() {
        let html = "<html><body><h1>Flake   report</h1><p>Two <b>tests</b>\n  failed.</p>\
                    <ul><li>alpha</li><li>beta</li></ul>one<br>two</body></html>";
        assert_eq!(
            visible_text(html),
            "Flake report\nTwo tests failed.\nalpha\nbeta\none\ntwo"
        );
    }

    #[test]
    fn drops_hidden_elements() {
        let html = r#"<!doctype html><html><head><title>T</title>
            <style>body { color: red } .secretstyle {}</style>
            <script>const secretscript = "<p>nope</p>";</script></head>
            <body><p>shown</p>
            <script type="module">let x = "</scrip" + "t>";</script>
            <template><p>secrettemplate</p></template>
            <noscript><p>secretnoscript</p></noscript>
            <svg viewBox="0 0 1 1"><text>secretsvg</text><svg><text>nested</text></svg></svg>
            <svg/>
            <p>after</p></body></html>"#;
        let text = visible_text(html);
        assert_eq!(text, "shown\nafter", "got {text:?}");
    }

    #[test]
    fn head_closes_implicitly_on_body_content() {
        let html = "<head><meta charset=utf-8><title>T</title><div>body text</div>";
        assert_eq!(visible_text(html), "body text");
        assert_eq!(
            visible_text("<head><title>T</title>loose text"),
            "loose text"
        );
    }

    #[test]
    fn quoted_attribute_may_contain_angle_brackets() {
        let html = r#"<p data-x="a > b" title='<i>'>visible</p>"#;
        assert_eq!(visible_text(html), "visible");
    }

    #[test]
    fn decodes_entities() {
        assert_eq!(
            visible_text("<p>a &amp; b &lt;c&gt; &#233;&#x41; &nbsp;x &unknown; AT&T</p>"),
            "a & b <c> éA x &unknown; AT&T"
        );
    }

    #[test]
    fn unparseable_input_gives_empty_text() {
        for html in [
            "",
            "<!-- never closed <p>hidden</p>",
            "<script>var a = '<p>x</p>'",
            "<div class=\"unterminated",
            "<p title='unterminated>text",
            "<head><style>",
        ] {
            assert_eq!(visible_text(html), "", "input {html:?}");
        }
    }

    #[test]
    fn stray_less_than_is_text() {
        assert_eq!(visible_text("<p>1 < 2 and 3 <= 4</p>"), "1 < 2 and 3 <= 4");
    }

    #[test]
    fn textarea_content_is_visible_and_not_parsed() {
        assert_eq!(
            visible_text("<p>a</p><textarea><b>raw</b> &amp;</textarea>"),
            "a\n<b>raw</b> &"
        );
    }

    #[test]
    fn title_reads_head_title_only() {
        assert_eq!(
            title("<svg><title>icon</title></svg><title> My   &amp; Doc </title>"),
            Some("My & Doc".into())
        );
        assert_eq!(title("<p>no title</p>"), None);
        assert_eq!(title("<title>  </title>"), None);
    }

    #[test]
    fn tokenizer_reports_attributes() {
        let mut tags = Vec::new();
        tokenize(
            r#"<link REL="stylesheet" href=https://a.b/c.css><img src='x.png' src="dup.png"/>"#,
            |t| {
                if let Token::Start(tag) = t {
                    tags.push(tag);
                }
            },
        );
        assert_eq!(tags[0].attr("rel"), Some("stylesheet"));
        assert_eq!(tags[0].attr("href"), Some("https://a.b/c.css"));
        assert_eq!(tags[1].attr("src"), Some("x.png"));
        assert!(tags[1].self_closing);
    }
}
