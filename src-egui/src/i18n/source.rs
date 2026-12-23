//! Reads the app's own source, for the tests that keep English out of it.

/// The string literals of a source file, comments and inline test modules
/// left out. Escapes stay as written; a continued line is joined.
pub fn literals(source: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = source;
    // The character before `rest`, to tell `r""` from the end of a name.
    let mut last = '\n';
    while let Some(c) = rest.chars().next() {
        let skip = if rest.starts_with("#[cfg(test)]\nmod ") && last == '\n' {
            let head = rest.lines().nth(1).unwrap_or_default();
            if head.ends_with('{') {
                // Closed by the first brace at the start of a line.
                rest.find("\n}").map_or(rest.len(), |i| i + 2)
            } else {
                "#[cfg(test)]\n".len() + head.len()
            }
        } else if rest.starts_with("//") {
            rest.find('\n').unwrap_or(rest.len())
        } else if rest.starts_with("/*") {
            rest.find("*/").map_or(rest.len(), |i| i + 2)
        } else if let Some(n) = raw_hashes(rest).filter(|_| !last.is_alphanumeric() && last != '_')
        {
            let start = n + 2;
            let close = format!("\"{}", "#".repeat(n));
            let len = rest[start..].find(&close).expect("a raw string ends");
            out.push(rest[start..start + len].to_string());
            start + len + close.len()
        } else if c == '"' {
            let len = quoted(&rest[1..]);
            out.push(join_lines(&rest[1..1 + len]));
            len + 2
        } else if c == '\'' {
            character(rest)
        } else {
            c.len_utf8()
        };
        last = rest[..skip].chars().next_back().unwrap_or(c);
        rest = &rest[skip..];
    }
    out
}

/// The number of `#` in a raw string's opening, when `s` starts with one.
fn raw_hashes(s: &str) -> Option<usize> {
    let after = s.strip_prefix('r')?;
    let n = after.len() - after.trim_start_matches('#').len();
    after[n..].starts_with('"').then_some(n)
}

/// The length of a string's body, up to its closing quote.
fn quoted(body: &str) -> usize {
    let mut escaped = false;
    body.char_indices()
        .find(|(_, c)| {
            let ends = *c == '"' && !escaped;
            escaped = *c == '\\' && !escaped;
            ends
        })
        .expect("a string ends")
        .0
}

/// A backslash at the end of a line takes the next line's indent with it.
fn join_lines(s: &str) -> String {
    let mut parts = s.split("\\\n");
    let mut out = parts.next().unwrap_or_default().to_string();
    for p in parts {
        out.push_str(p.trim_start());
    }
    out
}

/// The length of a character literal, or of the quote that starts a lifetime.
fn character(s: &str) -> usize {
    let mut chars = s.char_indices().skip(1);
    match (chars.next(), chars.next()) {
        (Some((_, '\\')), Some((i, c))) => {
            let after = i + c.len_utf8();
            s[after..].find('\'').map_or(1, |n| after + n + 1)
        }
        (Some(_), Some((i, '\''))) => i + 1,
        _ => 1,
    }
}

/// `{{name}}` and `{name}` alike as `{}`, so a format string compares with a
/// catalog text.
pub fn open(s: &str) -> String {
    let mut out = String::new();
    let mut depth = 0;
    for c in s.chars() {
        match c {
            '{' => {
                depth += 1;
                if depth == 1 {
                    out.push_str("{}");
                }
            }
            '}' => depth -= 1,
            _ if depth <= 0 => out.push(c),
            _ => {}
        }
    }
    out
}

/// Whether `text` holds `words` at word boundaries.
pub fn holds(text: &str, words: &str) -> bool {
    text.match_indices(words).any(|(i, w)| {
        !text[..i].ends_with(char::is_alphanumeric)
            && !text[i + w.len()..].starts_with(char::is_alphanumeric)
    })
}

#[test]
fn literals_are_read_past_comments_characters_and_continued_lines() {
    let source = r##"
#[cfg(test)]
mod tests;
fn f<'a>(x: &'a str) { a("x \" y", '"', '\'', "z") } // "no"
/* "no" */ g(r#"raw "in" it"#, "one \
    line", for_"x");
#[cfg(test)]
mod inline {
    const N: &str = "no";
}
const LAST: &str = "last";
"##;
    assert_eq!(
        literals(source),
        ["x \\\" y", "z", "raw \"in\" it", "one line", "x", "last"]
    );
    assert_eq!(open("By {by}"), open("By {{by}}"));
    assert!(holds("Plan", "Plan") && !holds("Planned", "Plan"));
}
