//! The HTML tags an assistant or a README may use, for the block parser.
//! `rehype-raw` and `rehype-sanitize` keep GitHub's list; the rest is dropped
//! and only its text stays.

#[derive(Debug, PartialEq)]
pub(super) enum Token<'a> {
    Text(String),
    Open { name: String, attrs: &'a str },
    Close(String),
}

/// `name="value"` in a tag, unquoted and decoded.
pub(super) fn attr(attrs: &str, name: &str) -> Option<String> {
    let mut rest = attrs.trim_start();
    while !rest.is_empty() {
        let end = rest
            .find(|c: char| c == '=' || c.is_whitespace() || c == '/')
            .unwrap_or(rest.len());
        let key = &rest[..end];
        rest = rest[end..].trim_start();
        let mut value = "";
        if let Some(after) = rest.strip_prefix('=') {
            let after = after.trim_start();
            let quote = after.chars().next().filter(|c| matches!(c, '"' | '\''));
            if let Some(q) = quote {
                let end = after[1..].find(q).map_or(after.len(), |i| i + 1);
                value = &after[1..end];
                rest = after.get(end + 1..).unwrap_or("");
            } else {
                let end = after.find(char::is_whitespace).unwrap_or(after.len());
                value = &after[..end];
                rest = &after[end..];
            }
        } else if key.is_empty() {
            rest = rest.get(1..).unwrap_or("");
        }
        if key.eq_ignore_ascii_case(name) {
            return Some(decode(value));
        }
        rest = rest.trim_start();
    }
    None
}

/// Where the tag that starts at `<` ends, skipping quoted `>`s.
fn tag_end(s: &str) -> Option<usize> {
    let mut quote = None;
    for (i, c) in s.char_indices().skip(1) {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if matches!(c, '"' | '\'') => quote = Some(c),
            None if c == '>' => return Some(i),
            None => {}
        }
    }
    None
}

pub(super) fn tokens(src: &str) -> Vec<Token<'_>> {
    let mut out = Vec::new();
    let mut text = String::new();
    let mut rest = src;
    while let Some(i) = rest.find('<') {
        text.push_str(&rest[..i]);
        rest = &rest[i..];
        if rest.starts_with("<!--") {
            rest = rest[4..].find("-->").map_or("", |i| &rest[i + 7..]);
            continue;
        }
        let next = rest[1..].chars().next().unwrap_or(' ');
        let Some(end) =
            tag_end(rest).filter(|_| next.is_ascii_alphabetic() || matches!(next, '/' | '!' | '?'))
        else {
            text.push('<');
            rest = &rest[1..];
            continue;
        };
        if !text.is_empty() {
            out.push(Token::Text(decode(&std::mem::take(&mut text))));
        }
        let tag = &rest[1..end];
        rest = &rest[end + 1..];
        let (close, tag) = match tag.strip_prefix('/') {
            Some(tag) => (true, tag),
            None => (false, tag),
        };
        let cut = tag
            .find(|c: char| !c.is_ascii_alphanumeric())
            .unwrap_or(tag.len());
        let name = tag[..cut].to_ascii_lowercase();
        if name.is_empty() {
            continue;
        }
        // Their contents are not prose. Inline, the close comes separately.
        if !close && matches!(name.as_str(), "script" | "style") {
            let end = rest.to_ascii_lowercase().find(&format!("</{name}"));
            rest = end.map_or("", |i| &rest[i..]);
        }
        out.push(if close {
            Token::Close(name)
        } else {
            let attrs = tag[cut..].trim_end_matches('/');
            Token::Open { name, attrs }
        });
    }
    text.push_str(rest);
    if !text.is_empty() {
        out.push(Token::Text(decode(&text)));
    }
    out
}

/// The entities people type by hand; anything else stays as written.
fn decode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let found = rest[..rest.len().min(12)].find(';').and_then(|end| {
            let name = &rest[1..end];
            let c = match name {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                "nbsp" => '\u{a0}',
                "copy" => '©',
                "reg" => '®',
                "trade" => '™',
                "hellip" => '…',
                "mdash" => '—',
                "ndash" => '–',
                "middot" => '·',
                "bull" => '•',
                "larr" => '←',
                "rarr" => '→',
                "times" => '×',
                _ => {
                    let n = name.strip_prefix('#')?;
                    let code = match n.strip_prefix(['x', 'X']) {
                        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                        None => n.parse().ok()?,
                    };
                    char::from_u32(code).filter(|c| *c != '\0')?
                }
            };
            Some((c, end + 1))
        });
        let (c, skip) = found.unwrap_or(('&', 1));
        out.push(c);
        rest = &rest[skip..];
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_text_and_attributes() {
        let src = "a &lt;b> <!-- no > --><A HREF='x?a=1&amp;b=\">\"' id=t>é</a><br/> 1 < 2 <script>x<b></script>!";
        let t = tokens(src);
        assert_eq!(t[0], Token::Text("a <b> ".into()));
        let Token::Open { name, attrs } = &t[1] else {
            panic!("{t:?}")
        };
        assert_eq!(name, "a");
        assert_eq!(attr(attrs, "href").as_deref(), Some("x?a=1&b=\">\""));
        assert_eq!(attr(attrs, "id").as_deref(), Some("t"));
        assert_eq!(attr(attrs, "class"), None);
        assert_eq!(t[2], Token::Text("é".into()));
        assert_eq!(t[3], Token::Close("a".into()));
        assert!(matches!(&t[4], Token::Open { name, .. } if name == "br"));
        assert_eq!(t[5], Token::Text(" 1 < 2 ".into()));
        assert!(matches!(&t[6], Token::Open { name, .. } if name == "script"));
        assert_eq!(t[7], Token::Close("script".into()));
        assert_eq!(t[8], Token::Text("!".into()));
        for odd in [
            "<", "<a", "<a b='", "<!--", "&", "&#xD800;", "&é;", "<style>", "<é>",
        ] {
            tokens(odd);
            attr(odd, "x");
        }
        assert_eq!(decode("&#39;&#x41;&nope;&"), "'A&nope;&");
    }
}
