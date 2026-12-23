//! Best-effort repair of a block body that is almost JSON: the block kit's
//! `jsonRepair` rules, plus two value-safe extensions.
//!
//! The base repair fixes only bracket structure, never values:
//!
//! - a closer that skips an open bracket (`["a"},` → `["a"]},`) gets the
//!   missing closers inserted before it;
//! - brackets still open at the end are closed;
//! - a trailing comma before a closer is dropped.
//!
//! **egui extensions** (not in the kit, so a block an exported document
//! shows as an error card can draw here):
//!
//! - a raw newline, carriage return or tab inside a string becomes its
//!   `\n` / `\r` / `\t` escape;
//! - a single-quoted string outside any string becomes a double-quoted one
//!   (inner `"` escaped, `\'` unescaped).
//!
//! Neither changes what a valid value means: both only make text that JSON
//! refuses into the one reading it can have.
//!
//! Returns the repaired text, or `None` when it cannot repair it (an
//! unterminated string, a closer with no opener, or nothing to change). The
//! result is only a candidate: the caller still parses and validates it.

#[derive(Clone, Copy, PartialEq, Eq)]
enum Str {
    None,
    Double,
    Single,
}

pub fn repair_json(text: &str) -> Option<String> {
    let mut stack: Vec<char> = Vec::new();
    let mut out = String::with_capacity(text.len() + 8);
    let mut in_str = Str::None;
    let mut escaped = false;
    let mut changed = false;

    for ch in text.chars() {
        match in_str {
            Str::Double => {
                if escaped {
                    escaped = false;
                    out.push(ch);
                    continue;
                }
                match ch {
                    '\\' => {
                        escaped = true;
                        out.push(ch);
                    }
                    '"' => {
                        in_str = Str::None;
                        out.push(ch);
                    }
                    '\n' | '\r' | '\t' => {
                        out.push_str(control_escape(ch));
                        changed = true;
                    }
                    _ => out.push(ch),
                }
                continue;
            }
            Str::Single => {
                if escaped {
                    escaped = false;
                    if ch == '\'' {
                        out.push('\'');
                    } else {
                        out.push('\\');
                        out.push(ch);
                    }
                    continue;
                }
                match ch {
                    '\\' => escaped = true,
                    '\'' => {
                        in_str = Str::None;
                        out.push('"');
                    }
                    '"' => out.push_str("\\\""),
                    '\n' | '\r' | '\t' => out.push_str(control_escape(ch)),
                    _ => out.push(ch),
                }
                continue;
            }
            Str::None => {}
        }
        match ch {
            '"' => {
                in_str = Str::Double;
                out.push(ch);
            }
            '\'' => {
                in_str = Str::Single;
                out.push('"');
                changed = true;
            }
            '{' => {
                stack.push('}');
                out.push(ch);
            }
            '[' => {
                stack.push(']');
                out.push(ch);
            }
            '}' | ']' => {
                if !stack.contains(&ch) {
                    return None;
                }
                changed |= drop_trailing_comma(&mut out);
                while stack.last() != Some(&ch) {
                    if let Some(c) = stack.pop() {
                        out.push(c);
                        changed = true;
                    }
                }
                stack.pop();
                out.push(ch);
            }
            _ => out.push(ch),
        }
    }
    if in_str != Str::None {
        return None;
    }
    while let Some(c) = stack.pop() {
        drop_trailing_comma(&mut out);
        out.push(c);
        changed = true;
    }
    changed.then_some(out)
}

fn control_escape(ch: char) -> &'static str {
    match ch {
        '\n' => "\\n",
        '\r' => "\\r",
        _ => "\\t",
    }
}

/// `dropTrailingComma`: when the text ends (before whitespace) with a comma,
/// remove the comma and the whitespace after it.
fn drop_trailing_comma(out: &mut String) -> bool {
    let trimmed = out.trim_end();
    if !trimmed.ends_with(',') {
        return false;
    }
    let keep = trimmed.len() - 1;
    out.truncate(keep);
    true
}

#[cfg(test)]
mod tests {
    use super::repair_json;
    use serde_json::{Value, json};

    fn repaired(s: &str) -> Value {
        let r = repair_json(s).unwrap_or_else(|| panic!("no repair for {s:?}"));
        serde_json::from_str(&r).unwrap_or_else(|e| panic!("{r:?} still invalid: {e}"))
    }

    // The base repair cases.
    #[test]
    fn inserts_a_closer_that_was_skipped() {
        assert_eq!(
            repaired(r#"{"options":[{"id":"a","cells":["x","y"}]}"#),
            json!({"options":[{"id":"a","cells":["x","y"]}]})
        );
    }

    #[test]
    fn closes_brackets_left_open_at_the_end() {
        assert_eq!(
            repaired(r#"{"items":[{"label":"a","value":1}"#),
            json!({"items":[{"label":"a","value":1}]})
        );
    }

    #[test]
    fn drops_trailing_commas() {
        assert_eq!(repaired(r#"{"a":[1,2,],}"#), json!({"a":[1,2]}));
        assert_eq!(repaired("{\"a\":[1,2,\n  ]\n}"), json!({"a":[1,2]}));
        assert_eq!(repaired(r#"{"a":[1,2,"#), json!({"a":[1,2]}));
    }

    #[test]
    fn brackets_inside_strings_are_left_alone() {
        assert_eq!(
            repaired(r#"{"a":"}]{[","b":[1"#),
            json!({"a":"}]{[","b":[1]})
        );
        assert_eq!(
            repaired(r#"{"a":"say \"hi\" ]","b":[1"#),
            json!({"a":"say \"hi\" ]","b":[1]})
        );
    }

    #[test]
    fn refuses_what_it_cannot_repair() {
        // Unterminated string.
        assert_eq!(repair_json(r#"{"a":"open"#), None);
        // A closer with no opener.
        assert_eq!(repair_json(r#"{"a":1}}"#), None);
        assert_eq!(repair_json("]"), None);
        // Already valid: nothing to change.
        assert_eq!(repair_json(r#"{"a":[1,2]}"#), None);
        assert_eq!(repair_json("not json"), None);
    }

    #[test]
    fn nested_skips_close_every_level() {
        assert_eq!(
            repaired(r#"{"a":{"b":[{"c":[1,2}}"#),
            json!({"a":{"b":[{"c":[1,2]}]}})
        );
    }

    #[test]
    fn extension_escapes_raw_control_characters_in_strings() {
        assert_eq!(
            repaired("{\"text\":\"line one\nline two\ttab\"}"),
            json!({"text":"line one\nline two\ttab"})
        );
        assert_eq!(repaired("{\"t\":\"a\r\nb\"}"), json!({"t":"a\r\nb"}));
    }

    #[test]
    fn extension_converts_single_quoted_strings() {
        assert_eq!(
            repaired("{'kind':'note','text':'it\\'s \"fine\"'}"),
            json!({"kind":"note","text":"it's \"fine\""})
        );
        // Other escapes inside a single-quoted string are kept.
        assert_eq!(repaired(r"{'t':'a\nb'}"), json!({"t":"a\nb"}));
        // An apostrophe inside a double-quoted string is not a quote.
        assert_eq!(
            repaired(r#"{"t":"don't","a":[1"#),
            json!({"t":"don't","a":[1]})
        );
        // Unterminated single-quoted string.
        assert_eq!(repair_json("{'a':'b"), None);
    }

    #[test]
    fn extensions_combine_with_structure_repair() {
        assert_eq!(
            repaired("{'items':[{'label':'Cost','value':'$4\n'},"),
            json!({"items":[{"label":"Cost","value":"$4\n"}]})
        );
    }
}
