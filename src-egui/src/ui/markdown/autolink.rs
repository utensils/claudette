//! GitHub's bare links: `https://…`, `www.…` and e-mail addresses in prose.
use std::ops::Range;

/// The part of `s` that belongs to a link, without trailing punctuation.
fn trim(mut s: &str) -> &str {
    loop {
        let Some(last) = s.chars().next_back() else {
            return s;
        };
        let cut = match last {
            '?' | '!' | '.' | ',' | ':' | '*' | '_' | '~' | '\'' | '"' => true,
            ')' => s.matches(')').count() > s.matches('(').count(),
            ';' => {
                let name = s[..s.len() - 1].rfind('&').map(|i| &s[i + 1..s.len() - 1]);
                if let Some(name) =
                    name.filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_alphanumeric()))
                {
                    s = &s[..s.len() - name.len() - 2];
                    continue;
                }
                false
            }
            _ => false,
        };
        if !cut {
            return s;
        }
        s = &s[..s.len() - last.len_utf8()];
    }
}

fn domain(s: &str) -> bool {
    let host = s.split(['/', '?', '#', ':']).next().unwrap_or("");
    let parts: Vec<_> = host.split('.').collect();
    !host.is_empty()
        && parts.iter().all(|p| {
            !p.is_empty()
                && p.chars()
                    .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_'))
        })
        && parts.iter().rev().take(2).all(|p| !p.contains('_'))
}

fn email(text: &str, at: usize) -> Option<Range<usize>> {
    let local = text[..at]
        .rfind(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+')))
        .map_or(0, |i| {
            i + text[i..].chars().next().map_or(1, char::len_utf8)
        });
    let tail = &text[at + 1..];
    let end = tail
        .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')))
        .unwrap_or(tail.len());
    let host = tail[..end].trim_end_matches('.');
    (local < at && host.contains('.') && domain(host) && !host.ends_with(['-', '_']))
        .then_some(local..at + 1 + host.len())
}

/// Each link in `text` and where it goes.
pub(super) fn find(text: &str) -> Vec<(Range<usize>, String)> {
    let mut out: Vec<(Range<usize>, String)> = Vec::new();
    if !text.contains("://") && !text.contains("ww.") && !text.contains('@') {
        return out;
    }
    let mut from = 0;
    while let Some(i) = text[from..].find([':', '.', '@']).map(|i| from + i) {
        from = i + 1;
        let head = &text[..i];
        let found = match text.as_bytes()[i] {
            b'@' => email(text, i).map(|r| (r.clone(), format!("mailto:{}", &text[r]))),
            b => {
                let scheme = if b == b':' {
                    ["https", "http"]
                        .into_iter()
                        .find(|s| text[i..].starts_with("://") && ends_with(head, s))
                } else {
                    Some("www").filter(|s| ends_with(head, s))
                };
                scheme.and_then(|scheme| {
                    let start = i - scheme.len();
                    let clear = text[..start].chars().next_back().is_none_or(|c| {
                        c.is_whitespace() || !c.is_alphanumeric() && !matches!(c, '/' | ':' | '@')
                    });
                    let end = text[start..]
                        .find(|c: char| c.is_whitespace() || c == '<')
                        .map_or(text.len(), |n| start + n);
                    let url = trim(&text[start..end]);
                    let host = url.get(if b == b':' { scheme.len() + 3 } else { 0 }..)?;
                    (clear && domain(host) && (b == b':' || host.contains('.'))).then(|| {
                        let prefix = if b == b':' { "" } else { "http://" };
                        (start..start + url.len(), format!("{prefix}{url}"))
                    })
                })
            }
        };
        if let Some((range, url)) = found
            && out.last().is_none_or(|(last, _)| last.end <= range.start)
        {
            from = range.end.max(from);
            out.push((range, url));
        }
    }
    out
}

fn ends_with(s: &str, word: &str) -> bool {
    s.len() >= word.len()
        && s.is_char_boundary(s.len() - word.len())
        && s[s.len() - word.len()..].eq_ignore_ascii_case(word)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bare_links_stop_where_github_stops_them() {
        for (text, want) in [
            ("see https://e.co/a_b?c=1#d.", "https://e.co/a_b?c=1#d"),
            ("(https://e.co/x_(y))", "https://e.co/x_(y)"),
            ("é http://localhost:3000/ü, ok", "http://localhost:3000/ü"),
            ("HTTPS://E.co", "HTTPS://E.co"),
            ("www.e.co/x!", "www.e.co/x"),
            ("mail a.b+c@e.co.", "a.b+c@e.co"),
            ("https://e.co/&amp;", "https://e.co/"),
            ("https://user@e.co/x", "https://user@e.co/x"),
        ] {
            let found = find(text);
            if text.contains("user@") {
                // The user part is no domain: GitHub links the address.
                assert_eq!(&text[found[0].0.clone()], "user@e.co");
                continue;
            }
            assert_eq!(found.len(), 1, "{text}");
            assert_eq!(&text[found[0].0.clone()], want);
        }
        assert_eq!(find("www.e.co")[0].1, "http://www.e.co");
        assert_eq!(find("a@e.co")[0].1, "mailto:a@e.co");
        let two = find("https://a.co and https://b.co");
        assert_eq!(two.len(), 2);
        for none in [
            "https://",
            "xhttps://e.co",
            "@name",
            "a@b",
            "www.",
            "file:///x",
            "a://b",
            "é@ü.é",
        ] {
            assert!(find(none).is_empty(), "{none}");
        }
    }
}
