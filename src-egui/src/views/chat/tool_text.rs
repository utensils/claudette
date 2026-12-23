//! What a tool call's row says and what it expands to.
use serde_json::Value;

use super::tool_groups::parse_mcp;
use crate::chat_state::edits::{patch, text};

/// A row never lays out more than this, however long the input is.
const MAX_SUMMARY: usize = 2000;

type Shown = (&'static str, Option<&'static str>);

/// The input field worth showing for a tool, and its language.
fn field(tool: &str) -> Option<Shown> {
    let plain = |f| Some((f, None));
    match tool {
        "Bash" => return Some(("command", Some("bash"))),
        "Read" | "Edit" | "Write" => return plain("file_path"),
        "Glob" | "Grep" => return plain("pattern"),
        "WebFetch" | "mcp__fetch__fetch" => return plain("url"),
        "WebSearch" | "search_web" | "ToolSearch" => return plain("query"),
        "NotebookEdit" => return plain("notebook_path"),
        "Agent" => return plain("description"),
        "Skill" => return plain("skill"),
        "AskUserQuestion" => return plain("question"),
        "ask_question" => return plain("questions"),
        "TodoWrite" => return plain("todos"),
        "update_plan" => return plain("plan"),
        "update_steps" => return plain("steps"),
        "invoke_subagent" => return plain("Role"),
        "run_workflow" => return plain("Description"),
        "CronCreate" => return plain("schedule"),
        "mcp__bigquery__query" => return Some(("query", Some("sql"))),
        _ => {}
    }
    let (server, op) = parse_mcp(tool).filter(|_| tool.starts_with("mcp__"))?;
    let known = match (server, op) {
        ("plugin_playwright", "browser_evaluate") => ("function", Some("javascript")),
        ("plugin_playwright", "browser_run_code_unsafe") => ("code", Some("javascript")),
        ("plugin_playwright", "browser_navigate") => ("url", None),
        ("plugin_playwright", "browser_click") => ("element", None),
        ("plugin_playwright", "browser_fill_form") => ("fields", None),
        ("plugin_playwright", "browser_type") => ("text", None),
        ("github", "create_issue" | "create_pull_request") => ("title", None),
        ("github", "search_code" | "search_issues") => ("q", None),
        ("github", "get_issue") => ("issue_number", None),
        ("filesystem", "search_files") => ("pattern", None),
        ("memory", "create_entities") => ("entities", None),
        _ => {
            let has = |words: &[&str]| words.iter().any(|w| tool.contains(w));
            let databases = [
                "postgres",
                "mysql",
                "mariadb",
                "sqlite",
                "redshift",
                "bigquery",
                "snowflake",
                "clickhouse",
                "duckdb",
            ];
            if has(&databases) || matches!(op, "query" | "sql" | "execute") {
                ("sql", Some("sql"))
            } else if has(&["__evaluate", "__run_code", "__exec_js"]) {
                ("code", Some("javascript"))
            } else if has(&["shell", "bash", "exec", "cmd"]) {
                ("command", Some("bash"))
            } else {
                return None;
            }
        }
    };
    Some(known)
}

/// Fields that usually carry the point of an unknown tool's input.
const FIELDS: [Shown; 19] = [
    ("sql", Some("sql")),
    ("code", Some("javascript")),
    ("function", Some("javascript")),
    ("script", Some("javascript")),
    ("command", Some("bash")),
    ("cmd", Some("bash")),
    ("prompt", None),
    ("query", None),
    ("text", None),
    ("body", None),
    ("title", None),
    ("description", None),
    ("url", None),
    ("uri", None),
    ("path", None),
    ("file_path", None),
    ("name", None),
    ("q", None),
    ("pattern", None),
];

/// A value's text and whether it is a plain count or structure, not code.
fn value(input: &Value, name: &str) -> Option<(String, bool)> {
    let raw = input.get(name)?;
    Some(match raw {
        Value::Null => return None,
        Value::Array(items) if matches!(name, "todos" | "steps") => {
            let count = items.len();
            let text = crate::i18n::tf("chat", "tool_todos_items", &[("count", &count)]);
            (text, true)
        }
        Value::Array(items) => {
            let each = |v: &Value| v.as_str().map_or_else(|| v.to_string(), str::to_owned);
            (items.iter().map(each).collect::<Vec<_>>().join(", "), false)
        }
        Value::String(s) => (s.clone(), false),
        other => (other.to_string(), true),
    })
}

fn resolve(tool: &str, input: &Value) -> Option<(String, Option<&'static str>)> {
    let known = field(tool).into_iter().chain(FIELDS);
    for (name, lang) in known {
        if let Some((text, structure)) = value(input, name) {
            return Some((text, lang.filter(|_| !structure)));
        }
    }
    let longest = input.as_object()?.values().filter_map(Value::as_str);
    let longest = longest.max_by_key(|s| s.len())?;
    Some((longest.to_owned(), None))
}

/// The row's summary of a tool call.
pub fn summary(tool: &str, input: &Value) -> String {
    let (mut text, _) = resolve(tool, input).unwrap_or_default();
    if let Some((end, _)) = text.char_indices().nth(MAX_SUMMARY) {
        text.truncate(end);
        text.push('…');
    }
    text
}

/// The expanded input: its text and language.
pub fn details(tool: &str, raw: &str, input: &Value) -> (String, &'static str) {
    if !input.is_object() {
        let raw = if raw.is_empty() { "{}" } else { raw };
        return (raw.to_owned(), "");
    }
    if let Some(yaml) = readable(&tool.to_ascii_lowercase(), input) {
        return (yaml, "yaml");
    }
    if let Some(patch) = patch(input) {
        return (patch, "diff");
    }
    let one = input.as_object().is_some_and(|o| o.len() < 2);
    let textual = input
        .as_object()
        .is_some_and(|o| o.values().all(Value::is_string));
    match resolve(tool, input) {
        Some((text, lang)) if (one && textual) || lang.is_some() => {
            (text, lang.unwrap_or_default())
        }
        _ => {
            let json = serde_json::to_string_pretty(input);
            (json.unwrap_or_default(), "json")
        }
    }
}

fn block(out: &mut String, indent: &str, label: &str, value: Option<&str>) {
    let Some(value) = value else { return };
    out.push_str(&format!("\n{indent}{label}: |-"));
    if !value.is_empty() {
        for line in value.split('\n') {
            out.push_str(&format!("\n{indent}  {line}"));
        }
    }
}

fn quoted(s: &str) -> String {
    Value::from(s).to_string()
}

/// Edits and questions as YAML, with their text unescaped.
fn readable(tool: &str, input: &Value) -> Option<String> {
    let replace = |path: &[&str], old: &[&str], new: &[&str]| {
        let path = text(input, path).filter(|p| !p.is_empty())?;
        let (before, after) = (text(input, old), text(input, new));
        before.or(after)?;
        let mut out = format!("file_path: {}", quoted(path));
        block(&mut out, "", old[0], before);
        block(&mut out, "", new[0], after);
        Some(out)
    };
    match tool {
        "askuserquestion" => {
            let mut out = "questions:".to_owned();
            for q in input.get("questions")?.as_array()? {
                let question = text(q, &["question"])?;
                out.push_str(&format!("\n  - question: {}", quoted(question)));
                if let Some(header) = text(q, &["header"]).filter(|h| !h.is_empty()) {
                    out.push_str(&format!("\n    header: {}", quoted(header)));
                }
                if q.get("multiSelect").and_then(Value::as_bool) == Some(true) {
                    out.push_str("\n    multiSelect: true");
                }
                let options = q.get("options").and_then(Value::as_array);
                let mut heading = "\n    options:";
                for o in options.into_iter().flatten() {
                    let label = text(o, &["label"]).unwrap_or_default();
                    out.push_str(std::mem::take(&mut heading));
                    out.push_str(&format!("\n      - label: {}", quoted(label)));
                    if let Some(d) = text(o, &["description"]).filter(|d| !d.is_empty()) {
                        out.push_str(&format!("\n        description: {}", quoted(d)));
                    }
                }
            }
            (out.len() > "questions:".len()).then_some(out)
        }
        "edit" => replace(&["file_path"], &["old_string"], &["new_string"]),
        "write" => replace(&["file_path"], &["content"], &[""]),
        "notebookedit" => replace(
            &["notebook_path"],
            &["old_source", "source"],
            &["new_source"],
        ),
        "multiedit" => {
            let path = text(input, &["file_path"]).filter(|p| !p.is_empty())?;
            let edits = input.get("edits")?.as_array().filter(|e| !e.is_empty())?;
            let mut out = format!("file_path: {}\nedits:", quoted(path));
            for (i, edit) in edits.iter().enumerate() {
                out.push_str(&format!("\n  - index: {}", i + 1));
                block(&mut out, "    ", "old_string", text(edit, &["old_string"]));
                block(&mut out, "    ", "new_string", text(edit, &["new_string"]));
            }
            Some(out)
        }
        t if t.contains("str_replace") => replace(
            &["path", "file_path"],
            &["old_str", "old_string"],
            &["new_str", "new_string"],
        ),
        _ => None,
    }
}

/// Numbered source lines in a Read result, without appended notes.
pub fn read_lines(tool: &str, result: &str) -> Option<usize> {
    if tool != "Read" {
        return None;
    }
    let numbered = |line: &&str| {
        let line = line.trim_start();
        let rest = line.trim_start_matches(|c: char| c.is_ascii_digit());
        rest.len() < line.len() && ["→", "\t", ": "].iter().any(|s| rest.starts_with(s))
    };
    let count = result.lines().filter(numbered).count();
    (count > 0).then_some(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_row_shows_the_field_that_matters() {
        let shown = |tool: &str, input: Value| summary(tool, &input);
        assert_eq!(
            shown("Bash", json!({"command": "ls\npwd", "description": "d"})),
            "ls\npwd"
        );
        assert_eq!(shown("Skill", json!({"skill": "review"})), "review");
        assert_eq!(shown("TodoWrite", json!({"todos": [1, 2]})), "2 items");
        assert_eq!(
            shown("mcp__my_postgres__run", json!({"a": 1, "sql": "select 1"})),
            "select 1"
        );
        assert_eq!(
            shown("mcp__github__get_issue", json!({"issue_number": 7})),
            "7"
        );
        assert_eq!(shown("mcp__x__y", json!({"z": "ab", "w": "abc"})), "abc");
        assert_eq!(
            shown("X", json!({"text": "é".repeat(3000)}))
                .chars()
                .count(),
            2001
        );
        assert_eq!(shown("X", Value::Null), "");
    }

    #[test]
    fn details_read_as_yaml_diff_or_json() {
        let of = |tool: &str, input: Value| details(tool, "", &input);
        let edit = json!({"file_path": "a", "old_string": "x\ny", "new_string": ""});
        assert_eq!(
            of("Edit", edit),
            (
                "file_path: \"a\"\nold_string: |-\n  x\n  y\nnew_string: |-".into(),
                "yaml"
            )
        );
        let write = json!({"file_path": "a", "content": "hi"});
        assert_eq!(of("Write", write).0, "file_path: \"a\"\ncontent: |-\n  hi");
        let ask = json!({"questions": [{"question": "Q?", "options": [{"label": "A"}]}]});
        assert_eq!(
            of("AskUserQuestion", ask).0,
            "questions:\n  - question: \"Q?\"\n    options:\n      - label: \"A\""
        );
        assert_eq!(
            of("Bash", json!({"command": "ls", "timeout": 1})),
            ("ls".into(), "bash")
        );
        assert_eq!(of("Grep", json!({"pattern": "x", "path": "p"})).1, "json");
        assert_eq!(of("TodoWrite", json!({"todos": [1, 2]})).1, "json");
        assert_eq!(
            details("Bash", "{\"comm", &Value::Null),
            ("{\"comm".into(), "")
        );
        assert_eq!(read_lines("Read", "  1→a\n  2→b\n\n<note>"), Some(2));
        assert_eq!(read_lines("Read", "missing"), None);
    }
}
