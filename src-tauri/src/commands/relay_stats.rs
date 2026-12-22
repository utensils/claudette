//! Relay path counters (#1130): the totals for Settings > Relay
//! "Connections" (`relay_path_stats`) and for `claudette relay stats`
//! (the local-CLI-only IPC method `relay.stats`, see
//! [`crate::ipc_local_cli`]). Thin wrappers over
//! [`claudette::relay::path_stats::read_stats`]; nothing here touches the
//! network.

use std::path::PathBuf;

use claudette::model::RelayPathStats;
use tauri::State;

use crate::state::AppState;

/// Read the totals off the async threads.
pub(crate) async fn read(db_path: PathBuf) -> Result<RelayPathStats, String> {
    tokio::task::spawn_blocking(move || claudette::relay::path_stats::read_stats(&db_path))
        .await
        .map_err(|e| e.to_string())?
}

/// Totals of which path relayed sessions ran on, kept on this machine.
#[tauri::command]
pub async fn relay_path_stats(state: State<'_, AppState>) -> Result<RelayPathStats, String> {
    read(state.db_path.clone()).await
}
