//! What paired remote clients may see of a child run.
//!
//! `command` is a display rendering of the launcher's argv and can hold
//! secrets (tokens, DSNs passed as flags); `log_path` is a path on this
//! machine. Remote clients get the program name only and no log path. Both
//! the `child-run-updated` event and the remote list reply go through
//! [`redact_for_remote`].

use serde_json::Value;

use crate::model::ChildRun;

/// Shown instead of a command whose program name can't be parsed.
pub const UNKNOWN_PROGRAM: &str = "…";

/// Longest program name sent remotely, in characters.
const MAX_PROGRAM_CHARS: usize = 64;

/// The program name of a command rendered by the launcher's
/// `display_command`: the first shell word (plain, or single-quoted with
/// `'\''` escapes), reduced to its file name. Anything unparseable becomes
/// [`UNKNOWN_PROGRAM`], never the raw text.
pub fn program_name(command: &str) -> String {
    first_word(command.trim_start())
        .as_deref()
        .and_then(|word| {
            let base = word.rsplit(['/', '\\']).next().unwrap_or("");
            let base = base.trim();
            // `=` would make it look like an assignment (`KEY=value`).
            (!base.is_empty() && !base.contains('=') && !base.chars().any(char::is_control))
                .then(|| base.chars().take(MAX_PROGRAM_CHARS).collect())
        })
        .unwrap_or_else(|| UNKNOWN_PROGRAM.to_string())
}

fn first_word(s: &str) -> Option<String> {
    let mut word = String::new();
    let mut chars = s.chars().peekable();
    loop {
        match chars.peek() {
            None => break,
            Some(c) if c.is_whitespace() => break,
            Some('\'') => {
                chars.next();
                // A quoted run ends at the next `'`; an unterminated one is
                // not something the launcher writes.
                loop {
                    match chars.next()? {
                        '\'' => break,
                        c => word.push(c),
                    }
                }
            }
            Some('\\') => {
                // `'\''` leaves a backslash-escaped quote between two runs.
                chars.next();
                match chars.next() {
                    Some('\'') => word.push('\''),
                    Some(c) => {
                        word.push('\\');
                        word.push(c);
                    }
                    None => word.push('\\'),
                }
            }
            Some(&c) => {
                chars.next();
                word.push(c);
            }
        }
    }
    (!word.is_empty()).then_some(word)
}

/// Strip a serialized `ChildRun` (an object) for a remote client: `command`
/// becomes its program name and `log_path` is removed. Arrays of runs are
/// redacted element-wise. Other shapes are left untouched.
pub fn redact_for_remote(value: &mut Value) {
    match value {
        Value::Array(rows) => rows.iter_mut().for_each(redact_for_remote),
        Value::Object(row) => {
            row.remove("log_path");
            if let Some(command) = row.get_mut("command") {
                let program = command
                    .as_str()
                    .map(program_name)
                    .unwrap_or_else(|| UNKNOWN_PROGRAM.to_string());
                *command = Value::String(program);
            }
        }
        _ => {}
    }
}

/// Runs as a paired remote client receives them (a JSON array).
pub fn rows_for_remote(rows: &[ChildRun]) -> Value {
    let mut value = serde_json::to_value(rows).unwrap_or_else(|_| Value::Array(Vec::new()));
    redact_for_remote(&mut value);
    value
}

/// A `child-run-updated` payload for a paired remote client.
pub fn row_for_remote(row: &ChildRun) -> Value {
    let mut value = serde_json::to_value(row).unwrap_or(Value::Null);
    redact_for_remote(&mut value);
    value
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn child_run_program_name_keeps_only_the_programs_file_name() {
        for (command, program) in [
            ("claude -p 'review the diff' --token=s3cret", "claude"),
            ("/opt/homebrew/bin/codex exec --json", "codex"),
            (r"C:\Tools\agy.exe acp", "agy.exe"),
            (
                "'/Users/a b/bin/my tool' --dsn postgres://u:pw@h/db",
                "my tool",
            ),
            (r"'it'\''s' x", "it's"),
            ("  make review", "make"),
            ("env", "env"),
        ] {
            assert_eq!(program_name(command), program, "{command}");
        }
    }

    #[test]
    fn child_run_program_name_never_falls_back_to_the_raw_command() {
        for command in [
            "",
            "   ",
            "'unterminated --token=s3cret",
            "/usr/bin/",
            "TOKEN=s3cret cmd",
            "''",
        ] {
            assert_eq!(program_name(command), UNKNOWN_PROGRAM, "{command:?}");
        }
        assert_eq!(program_name(&"x".repeat(500)).chars().count(), 64);
    }

    #[test]
    fn child_run_rows_for_remote_keep_everything_but_argv_and_log_path() {
        let row = ChildRun {
            id: "r1".into(),
            session_id: "c".into(),
            name: Some("review".into()),
            command: "'/opt/my tools/codex' exec --token s3cret".into(),
            harness: Some("codex".into()),
            pid: 42,
            status: crate::model::ChildRunStatus::Completed,
            exit_code: Some(0),
            summary: Some("2 findings".into()),
            log_path: "/Users/me/data/child-runs/r1.log".into(),
            started_at: "a".into(),
            updated_at: "b".into(),
            finished_at: Some("b".into()),
            stop_requested: false,
        };
        let full = serde_json::to_value(&row).unwrap();
        let mut expected = full.clone();
        expected["command"] = json!("codex");
        expected.as_object_mut().unwrap().remove("log_path");
        assert_eq!(row_for_remote(&row), expected);
        assert_eq!(
            rows_for_remote(std::slice::from_ref(&row)),
            json!([expected])
        );
    }

    #[test]
    fn child_run_remote_redaction_drops_argv_and_log_path() {
        let mut runs = json!([
            {"id": "r1", "command": "claude -p --key=s3cret", "log_path": "/data/child-runs/r1.log", "name": "review"},
            {"id": "r2", "command": 7, "log_path": "/x"},
        ]);
        redact_for_remote(&mut runs);
        assert_eq!(runs[0]["command"], "claude");
        assert_eq!(runs[0]["name"], "review");
        assert!(runs[0].get("log_path").is_none());
        assert_eq!(runs[1]["command"], UNKNOWN_PROGRAM);
        assert!(!runs.to_string().contains("s3cret"));
        assert!(!runs.to_string().contains("child-runs"));
    }
}
