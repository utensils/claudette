//! Pretty-print validated JSON without sorting keys or rounding numbers.
//! Limit the added whitespace when a document is nested very deeply.

pub(super) fn pretty(text: &str) -> Option<String> {
    serde_json::from_str::<serde::de::IgnoredAny>(text).ok()?;
    let mut out = String::with_capacity(text.len());
    let (mut quoted, mut escape, mut depth) = (false, false, 0usize);
    let mut previous = ' ';
    let line = |out: &mut String, depth: usize| {
        out.push('\n');
        out.extend(std::iter::repeat_n(' ', depth * 2));
    };
    for c in text.chars() {
        if quoted {
            out.push(c);
            if c == '"' && !escape {
                quoted = false;
            }
            escape = c == '\\' && !escape;
            previous = c;
            continue;
        }
        if c.is_ascii_whitespace() {
            continue;
        }
        let close = matches!(c, ']' | '}');
        if close {
            depth = depth.checked_sub(1)?;
        }
        if matches!(previous, '[' | '{') {
            if !close {
                line(&mut out, depth);
            }
        } else if previous == ',' || close {
            line(&mut out, depth);
        }
        match c {
            '[' | '{' => depth += 1,
            '"' => quoted = true,
            _ => {}
        }
        out.push(c);
        if c == ':' {
            out.push(' ');
        }
        if depth > 128 || out.len() > 2 * 1024 * 1024 {
            return None;
        }
        previous = c;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn json_preserves_source_order_and_escaped_punctuation() {
        let text = r#"{"z": [[], {}], "a":"a:[{ , \"x\" \\","n":123456789012345678901234}"#;
        assert_eq!(
            pretty(text).unwrap(),
            r#"{
  "z": [
    [],
    {}
  ],
  "a": "a:[{ , \"x\" \\",
  "n": 123456789012345678901234
}"#
        );
        assert!(pretty("not json").is_none());
        assert!(pretty(&format!("{}{}", "[".repeat(256), "]".repeat(256))).is_none());
    }
}
