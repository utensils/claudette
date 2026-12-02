//! Child runs (`claudette agent run`) on the standalone server.
//!
//! This server never gives its agents a child-run credential and has no IPC
//! socket for launchers, so it registers no runs of its own. It still
//! answers the same methods as a desktop host, so a client treats both
//! alike: rows already in its database (a data dir shared with a desktop
//! install) are listed, redacted for remote clients exactly like the
//! desktop's `remote_host` does. It does not mark runs `lost`; the desktop
//! instance that owns them does that.

use claudette::child_run::remote;
use claudette::db::Database;
use serde_json::{Value, json};

use crate::ws::ServerState;

const EVENT: &str = "child-run-updated";

pub(crate) fn list(state: &ServerState, session_id: &str) -> Result<Value, String> {
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    remote::list(&db, session_id).map_err(|e| e.to_string())
}

/// Ask a run's launcher to stop. Scoped to the chat the client names, like
/// `stop_agent`.
pub(crate) fn request_stop(
    state: &ServerState,
    session_id: &str,
    id: &str,
) -> Result<Value, String> {
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    if let Some(row) = remote::request_stop(&db, session_id, id)? {
        state.emit(json!({ "event": EVENT, "payload": remote::row_for_remote(&row) }));
    }
    Ok(Value::Null)
}
