//! Child runs registered by `claudette agent run`: Tauri commands for the
//! GUI and the `child_run.*` IPC handlers. Logic lives in
//! `claudette::child_run`; this module opens the DB, wires the host's
//! credential registry and log directory, and emits `child-run-updated` for
//! every row that changes.

use claudette::child_run::{
    self, ChildRunHost, FinishParams, PollParams, StartParams, UpdateParams, parse_params,
};
use claudette::db::{ChildRunWrite, Database};
use claudette::model::ChildRun;
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter, Manager, State};

use crate::state::AppState;

pub const CHILD_RUN_UPDATED_EVENT: &str = "child-run-updated";

fn emit_all(app: &AppHandle, rows: impl IntoIterator<Item = ChildRun>) {
    for row in rows {
        let _ = app.emit(CHILD_RUN_UPDATED_EVENT, row);
    }
}

fn open(state: &AppState) -> Result<Database, String> {
    Database::open(&state.db_path).map_err(|e| e.to_string())
}

/// Runs for one chat, oldest first. Open runs whose launcher is gone are
/// marked `lost` first (and broadcast).
#[tauri::command]
pub async fn list_child_runs(
    session_id: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<Vec<ChildRun>, String> {
    reconcile(&app, &state, &session_id)?;
    open(&state)?
        .list_child_runs(&session_id)
        .map_err(|e| e.to_string())
}

/// Mark this chat's abandoned open runs `lost` and broadcast them.
fn reconcile(app: &AppHandle, state: &AppState, session_id: &str) -> Result<(), String> {
    let db = open(state)?;
    let lost = child_run::reconcile_lost(
        &db,
        state.child_auth.instance_id(),
        Some(session_id),
        child_run::liveness::pid_is_alive,
    )
    .map_err(|e| e.to_string())?;
    emit_all(app, lost);
    Ok(())
}

/// `list_child_runs` for a paired remote client: same rows (lost runs
/// reconciled first), with `command` reduced to its program name and no
/// `log_path`.
pub(crate) fn remote_list(app: &AppHandle, session_id: &str) -> Result<Value, String> {
    let state = app.state::<AppState>();
    reconcile(app, &state, session_id)?;
    child_run::remote::list(&open(&state)?, session_id).map_err(|e| e.to_string())
}

/// `request_child_run_stop` for a paired remote client. Remote clients name
/// the chat they control (as `stop_agent` does) and may only stop a run in
/// that chat. The local event carries the full row; `remote_host` redacts
/// it on the way out.
pub(crate) fn remote_request_stop(
    app: &AppHandle,
    session_id: &str,
    id: &str,
) -> Result<Value, String> {
    let state = app.state::<AppState>();
    let changed = child_run::remote::request_stop(&open(&state)?, session_id, id)?;
    emit_all(app, changed);
    Ok(Value::Null)
}

/// Ask a run's launcher to stop its child. Claudette never signals the
/// process itself; the launcher sees the flag through `child_run.poll`.
#[tauri::command]
pub async fn request_child_run_stop(
    id: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), String> {
    match open(&state)?
        .request_child_run_stop(&id)
        .map_err(|e| e.to_string())?
    {
        ChildRunWrite::Changed(row) => {
            emit_all(&app, [row]);
            Ok(())
        }
        ChildRunWrite::Unchanged(_) => Ok(()),
        ChildRunWrite::NotFound => Err("Unknown child run".into()),
    }
}

/// Startup sweep: every open run belongs to an earlier app run, whose
/// credentials are gone, so none can be finished any more. Also removes
/// logs whose rows are gone (a delete whose own cleanup failed, or a
/// build without it).
pub(crate) fn reconcile_on_start(app: &AppHandle) {
    let state = app.state::<AppState>();
    let result = open(&state).and_then(|db| {
        child_run::logs::sweep_orphan_logs_best_effort(
            &db,
            &child_run::log_dir_for_db(&state.db_path),
        );
        child_run::reconcile_lost(
            &db,
            state.child_auth.instance_id(),
            None,
            child_run::liveness::pid_is_alive,
        )
        .map_err(|e| e.to_string())
    });
    match result {
        Ok(rows) => emit_all(app, rows),
        Err(error) => tracing::warn!(%error, "failed to reconcile child runs at startup"),
    }
}

fn with_host<T>(
    app: &AppHandle,
    f: impl FnOnce(&ChildRunHost<'_>) -> Result<T, String>,
) -> Result<T, String> {
    let state = app
        .try_state::<AppState>()
        .ok_or_else(|| "AppState not initialised".to_string())?;
    let db = open(&state)?;
    let log_dir = child_run::log_dir_for_db(&state.db_path);
    f(&ChildRunHost {
        db: &db,
        registry: &state.child_auth,
        log_dir: &log_dir,
    })
}

/// `child_run.start {child_auth, name?, command, harness?, pid}` → `{id, log_path}`
pub(crate) fn ipc_start(app: &AppHandle, params: &Value) -> Result<Value, String> {
    let params: StartParams = parse_params(params)?;
    let (result, row) = with_host(app, |host| host.start(&params))?;
    emit_all(app, [row]);
    serde_json::to_value(result).map_err(|e| e.to_string())
}

/// `child_run.update {child_auth, id, summary}` → `{}`
pub(crate) fn ipc_update(app: &AppHandle, params: &Value) -> Result<Value, String> {
    let params: UpdateParams = parse_params(params)?;
    emit_all(app, with_host(app, |host| host.update(&params))?);
    Ok(json!({}))
}

/// `child_run.finish {child_auth, id, status, exit_code?}` → `{}`
pub(crate) fn ipc_finish(app: &AppHandle, params: &Value) -> Result<Value, String> {
    let params: FinishParams = parse_params(params)?;
    emit_all(app, with_host(app, |host| host.finish(&params))?);
    Ok(json!({}))
}

/// `child_run.poll {child_auth, id}` → `{stop_requested}`
pub(crate) fn ipc_poll(app: &AppHandle, params: &Value) -> Result<Value, String> {
    let params: PollParams = parse_params(params)?;
    let result = with_host(app, |host| host.poll(&params))?;
    serde_json::to_value(result).map_err(|e| e.to_string())
}
