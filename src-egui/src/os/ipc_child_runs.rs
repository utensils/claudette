//! `child_run.start|update|finish|poll` over the CLI socket
//! (`claudette agent run`). The logic is
//! `claudette::child_run`; this opens the database, supplies the credential
//! registry and log directory, and tells the Agents panel about every row
//! that changed.
//!
//! Each call authenticates its `child_auth` to exactly one chat. The registry
//! is process-wide ([`registry`]); the agent spawn path hands each chat's
//! identity out of it (`registry().identity_for(chat_session_id)`).

use std::sync::OnceLock;

use claudette::child_run::{
    self, ChildAuthRegistry, ChildRunHost, FinishParams, PollParams, StartParams, UpdateParams,
    parse_params,
};
use claudette::db::Database;
use claudette::model::ChildRun;
use serde_json::{Value, json};

use super::ipc::Ctx;
use crate::backend::{Worker, subagents};

pub const METHODS: &[&str] = &[
    "child_run.start",
    "child_run.update",
    "child_run.finish",
    "child_run.poll",
];

/// The credentials of this process's agent sessions.
pub fn registry() -> &'static ChildAuthRegistry {
    static REGISTRY: OnceLock<ChildAuthRegistry> = OnceLock::new();
    REGISTRY.get_or_init(ChildAuthRegistry::new)
}

fn with_host<T>(
    db_path: &std::path::Path,
    f: impl FnOnce(&ChildRunHost<'_>) -> Result<T, String>,
) -> Result<T, String> {
    let db = Database::open(db_path).map_err(|e| e.to_string())?;
    let log_dir = child_run::log_dir_for_db(db_path);
    f(&ChildRunHost {
        db: &db,
        registry: registry(),
        log_dir: &log_dir,
    })
}

/// Refresh the Agents panel for every chat a changed row belongs to.
async fn announce(w: &Worker, rows: impl IntoIterator<Item = ChildRun>) {
    let rows: Vec<ChildRun> = rows.into_iter().collect();
    crate::backend::remote::forward::child_runs_updated(&rows);
    let mut sessions: Vec<String> = rows.into_iter().map(|r| r.session_id).collect();
    sessions.sort();
    sessions.dedup();
    for cs in sessions {
        subagents::load(w, cs).await;
    }
}

pub async fn dispatch(ctx: &Ctx, method: &str, p: &Value) -> Option<Result<Value, String>> {
    if !METHODS.contains(&method) {
        return None;
    }
    let w = &ctx.worker;
    let (path, params, m) = (w.db_path.clone(), p.clone(), method.to_string());
    let joined = crate::backend::blocking(move || run(&path, &m, &params)).await;
    let (value, rows) = match joined {
        Ok(Ok(r)) => r,
        Ok(Err(e)) => return Some(Err(e)),
        Err(e) => return Some(Err(e.to_string())),
    };
    announce(w, rows).await;
    Some(Ok(value))
}

fn run(
    db_path: &std::path::Path,
    method: &str,
    params: &Value,
) -> Result<(Value, Vec<ChildRun>), String> {
    match method {
        "child_run.start" => {
            let p: StartParams = parse_params(params)?;
            let (result, row) = with_host(db_path, |h| h.start(&p))?;
            Ok((
                serde_json::to_value(result).map_err(|e| e.to_string())?,
                vec![row],
            ))
        }
        "child_run.update" => {
            let p: UpdateParams = parse_params(params)?;
            let rows = with_host(db_path, |h| h.update(&p))?;
            Ok((json!({}), rows.into_iter().collect()))
        }
        "child_run.finish" => {
            let p: FinishParams = parse_params(params)?;
            let rows = with_host(db_path, |h| h.finish(&p))?;
            Ok((json!({}), rows.into_iter().collect()))
        }
        _ => {
            let p: PollParams = parse_params(params)?;
            let result = with_host(db_path, |h| h.poll(&p))?;
            Ok((
                serde_json::to_value(result).map_err(|e| e.to_string())?,
                Vec::new(),
            ))
        }
    }
}
