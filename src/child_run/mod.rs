//! Launcher-registered child runs (`claudette agent run`).
//!
//! The `child_run.*` IPC methods land here after the transport layer. Each
//! call authenticates its `child_auth` credential to exactly one chat and may
//! only touch runs in that chat. The host assigns run ids and log paths; it
//! never signals, kills or opens anything based on a client-supplied pid or
//! path. Only the launcher stops its own child, after polling
//! `stop_requested`.

mod identity;
pub mod liveness;
pub mod logs;
pub mod remote;

pub use identity::{
    AgentIdentity, ChildAuthRegistry, ENV_CHAT_SESSION_ID, ENV_CHILD_AUTH, REDACTED,
    apply_agent_identity, codex_shell_env_config_args, codex_thread_shell_env_entries,
    redact_child_auth_args, redact_child_auth_text,
};

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::db::{ChildRunWrite, Database, NewChildRun};
use crate::model::{ChildRun, ChildRunStatus};

pub const MAX_NAME_CHARS: usize = 128;
pub const MAX_COMMAND_CHARS: usize = 1024;
pub const MAX_SUMMARY_CHARS: usize = 512;
pub const MAX_HARNESS_CHARS: usize = 64;
/// Open runs one chat may hold at once. Bounds what a runaway script can
/// write; finished runs do not count.
pub const MAX_RUNNING_PER_SESSION: i64 = 64;

/// Directory under the data dir that holds run logs.
pub const LOG_DIR_NAME: &str = "child-runs";

const ERR_CREDENTIAL: &str = "child_run: invalid credential";
const ERR_UNKNOWN_RUN: &str = "child_run: unknown run";

#[derive(Deserialize)]
pub struct StartParams {
    pub child_auth: String,
    #[serde(default)]
    pub name: Option<String>,
    pub command: String,
    #[serde(default)]
    pub harness: Option<String>,
    pub pid: u32,
}

#[derive(Deserialize)]
pub struct UpdateParams {
    pub child_auth: String,
    pub id: String,
    pub summary: String,
}

#[derive(Deserialize)]
pub struct FinishParams {
    pub child_auth: String,
    pub id: String,
    pub status: String,
    #[serde(default)]
    pub exit_code: Option<i32>,
}

#[derive(Deserialize)]
pub struct PollParams {
    pub child_auth: String,
    pub id: String,
}

/// `Debug` for the IPC param structs: every field except the credential.
macro_rules! redacting_debug {
    ($ty:ident { $($field:ident),* }) => {
        impl std::fmt::Debug for $ty {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.debug_struct(stringify!($ty))
                    .field("child_auth", &REDACTED)
                    $(.field(stringify!($field), &self.$field))*
                    .finish()
            }
        }
    };
}
redacting_debug!(StartParams {
    name,
    command,
    harness,
    pid
});
redacting_debug!(UpdateParams { id, summary });
redacting_debug!(FinishParams {
    id,
    status,
    exit_code
});
redacting_debug!(PollParams { id });

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StartResult {
    pub id: String,
    pub log_path: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PollResult {
    pub stop_requested: bool,
}

/// What a `child_run.*` call needs from its host.
pub struct ChildRunHost<'a> {
    pub db: &'a Database,
    pub registry: &'a ChildAuthRegistry,
    /// `<data dir>/child-runs`. Created on first start.
    pub log_dir: &'a Path,
}

/// Parse IPC params. The error names the bad field, never a value, so a
/// credential can't leak through it.
pub fn parse_params<T: serde::de::DeserializeOwned>(
    params: &serde_json::Value,
) -> Result<T, String> {
    serde_json::from_value(params.clone()).map_err(|e| {
        let detail = e.to_string();
        // serde messages quote offending values (`invalid type: string "…"`);
        // keep only the part before the quoted value.
        let safe = detail.split('"').next().unwrap_or("").trim_end();
        format!("child_run: invalid params ({safe})")
    })
}

impl ChildRunHost<'_> {
    fn authenticate(&self, child_auth: &str) -> Result<String, String> {
        self.registry
            .session_for(child_auth)
            .ok_or_else(|| ERR_CREDENTIAL.to_string())
    }

    /// Register a run. Returns the response and the new row to broadcast.
    pub fn start(&self, params: &StartParams) -> Result<(StartResult, ChildRun), String> {
        let session_id = self.authenticate(&params.child_auth)?;
        // A launcher may wrap a command line that spells out its own
        // credential (`env CLAUDETTE_CHILD_AUTH=… cmd`); never store or
        // broadcast it.
        let scrub = |v: &str| redact_child_auth_text(v, Some(&params.child_auth)).into_owned();
        let name = params.name.as_deref().map(scrub);
        let harness = params.harness.as_deref().map(scrub);
        let command = scrub(&params.command);
        let name = optional_text(name.as_deref(), "name", MAX_NAME_CHARS)?;
        let harness = optional_text(harness.as_deref(), "harness", MAX_HARNESS_CHARS)?;
        let command = command.trim();
        if command.is_empty() {
            return Err("child_run: command is required".into());
        }
        check_len(command, "command", MAX_COMMAND_CHARS)?;
        // pid is display-only, but liveness reads it: 0 and values past
        // i32::MAX address process groups on Unix.
        if params.pid == 0 || i32::try_from(params.pid).is_err() {
            return Err("child_run: invalid pid".into());
        }
        let running = self
            .db
            .count_running_child_runs(&session_id)
            .map_err(db_err)?;
        if running >= MAX_RUNNING_PER_SESSION {
            return Err(format!(
                "child_run: too many running runs in this chat (max {MAX_RUNNING_PER_SESSION})"
            ));
        }
        let id = uuid::Uuid::new_v4().to_string();
        let log_path = log_path_for(self.log_dir, &id)?;
        let log_path = log_path.to_string_lossy().into_owned();
        let row = self
            .db
            .insert_child_run(&NewChildRun {
                id: &id,
                session_id: &session_id,
                observer_id: self.registry.instance_id(),
                name,
                command,
                harness,
                pid: params.pid,
                log_path: &log_path,
            })
            .map_err(|e| match e {
                rusqlite::Error::SqliteFailure(f, _)
                    if f.code == rusqlite::ErrorCode::ConstraintViolation =>
                {
                    "child_run: chat session no longer exists".to_string()
                }
                other => db_err(other),
            })?;
        Ok((StartResult { id, log_path }, row))
    }

    /// Set the run's one-line summary. `Some` when the row changed. A
    /// summary for a run that already finished is ignored.
    pub fn update(&self, params: &UpdateParams) -> Result<Option<ChildRun>, String> {
        let session_id = self.authenticate(&params.child_auth)?;
        let summary = redact_child_auth_text(&params.summary, Some(&params.child_auth));
        check_len(&summary, "summary", MAX_SUMMARY_CHARS)?;
        written(
            self.db
                .update_child_run_summary(&session_id, &params.id, &summary)
                .map_err(db_err)?,
        )
    }

    /// Close the run. Finishing a run the launcher already finished is a
    /// no-op success, so a launcher retrying after a lost response is safe.
    /// A run this app run marked `lost` (an inference from a failed
    /// liveness probe) takes the launcher's status, since the launcher was
    /// evidently still there to report it.
    pub fn finish(&self, params: &FinishParams) -> Result<Option<ChildRun>, String> {
        let session_id = self.authenticate(&params.child_auth)?;
        let status = ChildRunStatus::parse(&params.status)
            .filter(|s| s.is_launcher_final())
            .ok_or_else(|| "child_run: status must be completed, failed or stopped".to_string())?;
        let was_lost = self
            .db
            .get_child_run_in_session(&session_id, &params.id)
            .map_err(db_err)?
            .is_some_and(|row| row.status == ChildRunStatus::Lost);
        let row = written(
            self.db
                .finish_child_run(
                    &session_id,
                    &params.id,
                    self.registry.instance_id(),
                    status,
                    params.exit_code,
                )
                .map_err(db_err)?,
        )?;
        if was_lost && row.is_some() {
            tracing::info!(
                run_id = %params.id,
                status = status.as_str(),
                "child run marked lost was finished by its launcher"
            );
        }
        Ok(row)
    }

    pub fn poll(&self, params: &PollParams) -> Result<PollResult, String> {
        let session_id = self.authenticate(&params.child_auth)?;
        let row = self
            .db
            .get_child_run_in_session(&session_id, &params.id)
            .map_err(db_err)?
            .ok_or_else(|| ERR_UNKNOWN_RUN.to_string())?;
        Ok(PollResult {
            stop_requested: row.stop_requested,
        })
    }
}

/// Mark open runs `lost` when their app run is gone (its credentials died
/// with it, so the launcher can never report again) or their launcher pid
/// no longer exists. `session_id: None` sweeps every chat (app start).
/// Returns the rows that changed.
pub fn reconcile_lost(
    db: &Database,
    instance_id: &str,
    session_id: Option<&str>,
    is_alive: impl Fn(u32) -> bool,
) -> rusqlite::Result<Vec<ChildRun>> {
    let mut changed = Vec::new();
    for (run, observer) in db.running_child_runs(session_id)? {
        if (observer != instance_id || !is_alive(run.pid))
            && let Some(row) = db.mark_child_run_lost(&run.id)?
        {
            changed.push(row);
        }
    }
    Ok(changed)
}

/// How much later than its row a launcher may seem to have started: Linux
/// derives the start from a boot time in whole seconds.
const START_SLACK_MS: u64 = 5_000;

/// Whether a child run started from one of the workspace's chats still works.
/// One whose launcher is gone does not, though nobody marked it `lost` yet.
///
/// A run of an earlier app instance is `lost` because it can't report any more,
/// and may still work. Its pid may also belong to another process by now, which
/// then started after the run did. If `started_ms` can't tell, the run is over.
pub fn works_in_workspace(
    db: &Database,
    instance_id: &str,
    workspace_id: &str,
    is_alive: impl Fn(u32) -> bool,
    started_ms: impl Fn(u32) -> Option<u64>,
) -> rusqlite::Result<bool> {
    let is_launcher = |run: &ChildRun| {
        let registered = chrono::DateTime::parse_from_rfc3339(&run.started_at)
            .ok()
            .and_then(|at| u64::try_from(at.timestamp_millis()).ok());
        registered
            .zip(started_ms(run.pid))
            .is_some_and(|(registered, started)| started <= registered + START_SLACK_MS)
    };
    let runs = db.unfinished_child_runs(workspace_id)?;
    Ok(runs.iter().any(|(run, observer)| {
        let own = observer == instance_id && run.status == ChildRunStatus::Running;
        is_alive(run.pid) && (own || is_launcher(run))
    }))
}

/// `<data dir>/child-runs`, derived from the database location so dev
/// sandboxes (`CLAUDETTE_DATA_DIR`) stay self-contained.
pub fn log_dir_for_db(db_path: &Path) -> PathBuf {
    db_path
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_else(crate::path::data_dir)
        .join(LOG_DIR_NAME)
}

fn log_path_for(log_dir: &Path, id: &str) -> Result<PathBuf, String> {
    std::fs::create_dir_all(log_dir)
        .map_err(|e| format!("child_run: cannot create log directory: {e}"))?;
    // Logs can hold whatever the wrapped command prints; keep them private.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(log_dir, std::fs::Permissions::from_mode(0o700));
    }
    Ok(log_dir.join(format!("{id}.log")))
}

fn written(write: ChildRunWrite) -> Result<Option<ChildRun>, String> {
    match write {
        ChildRunWrite::Changed(row) => Ok(Some(row)),
        ChildRunWrite::Unchanged(_) => Ok(None),
        ChildRunWrite::NotFound => Err(ERR_UNKNOWN_RUN.into()),
    }
}

fn optional_text<'a>(
    value: Option<&'a str>,
    field: &str,
    max: usize,
) -> Result<Option<&'a str>, String> {
    match value.map(str::trim).filter(|v| !v.is_empty()) {
        Some(v) => check_len(v, field, max).map(|()| Some(v)),
        None => Ok(None),
    }
}

fn check_len(value: &str, field: &str, max: usize) -> Result<(), String> {
    if value.chars().count() > max {
        return Err(format!("child_run: {field} exceeds {max} characters"));
    }
    Ok(())
}

fn db_err(e: rusqlite::Error) -> String {
    format!("child_run: database error: {e}")
}

#[cfg(test)]
mod tests;
