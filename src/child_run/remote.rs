//! What paired remote clients may see of a child run.
//!
//! `command` is a display rendering of the launcher's argv and can hold
//! secrets (tokens, DSNs passed as flags); `log_path` is a path on this
//! machine. Remote clients get the program name only and no log path. Both
//! the `child-run-updated` event and the remote list reply go through
//! [`redact_for_remote`].

use serde_json::Value;

use crate::db::{ChildRunWrite, Database};
use crate::model::ChildRun;

/// Error for a stop request naming a run that is not in the client's chat.
pub const ERR_UNKNOWN_RUN: &str = "Unknown child run";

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

/// `list_child_runs` for a paired client: one chat's runs, redacted. The
/// caller reconciles lost runs first if it owns them.
pub fn list(db: &Database, session_id: &str) -> rusqlite::Result<Value> {
    Ok(rows_for_remote(&db.list_child_runs(session_id)?))
}

/// `request_child_run_stop` for a paired client, which names the chat it
/// controls (as with `stop_agent`): a run in any other chat is unknown.
/// `Some(row)` when the row changed and should be broadcast.
pub fn request_stop(db: &Database, session_id: &str, id: &str) -> Result<Option<ChildRun>, String> {
    match db
        .request_child_run_stop_in_session(session_id, id)
        .map_err(|e| e.to_string())?
    {
        ChildRunWrite::Changed(row) => Ok(Some(row)),
        ChildRunWrite::Unchanged(_) => Ok(None),
        ChildRunWrite::NotFound => Err(ERR_UNKNOWN_RUN.into()),
    }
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

    #[test]
    fn child_run_remote_list_and_stop_are_redacted_and_scoped_to_the_chat() {
        let db = crate::db::test_support::setup_db_with_workspace();
        let session = db.default_session_id_for_workspace("w1").unwrap().unwrap();
        let other = db.create_chat_session("w1").unwrap().id;
        db.insert_child_run(&crate::db::NewChildRun {
            id: "r1",
            session_id: &session,
            observer_id: "app-run",
            name: Some("review"),
            command: "/usr/local/bin/claude -p --api-key=s3cret",
            harness: Some("claude"),
            pid: 4242,
            log_path: "/data/child-runs/r1.log",
        })
        .unwrap();

        let rows = list(&db, &session).unwrap();
        assert_eq!(rows[0]["id"], "r1");
        assert_eq!(rows[0]["command"], "claude");
        assert!(rows[0].get("log_path").is_none());
        assert!(!rows.to_string().contains("s3cret"));
        assert_eq!(list(&db, &other).unwrap(), json!([]));

        assert_eq!(
            request_stop(&db, &other, "r1"),
            Err(ERR_UNKNOWN_RUN.to_string())
        );
        assert!(!db.list_child_runs(&session).unwrap()[0].stop_requested);
        let changed = request_stop(&db, &session, "r1").unwrap().unwrap();
        assert!(changed.stop_requested);
        assert_eq!(request_stop(&db, &session, "r1"), Ok(None));
    }
}
