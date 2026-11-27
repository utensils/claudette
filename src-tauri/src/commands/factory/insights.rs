//! Commands behind the factory view's Tracks and Dashboard tabs, the app
//! dashboard's factories tile, and the card's "Request changes". Thin:
//! parse, call `claudette::factory`, map errors to `{code, message}`.

use std::path::Path;

use tauri::{AppHandle, State};

use claudette::db::Database;
use claudette::factory::FactoryError;
use claudette::factory::insights::{
    FactoryInsights, FactoryOverviewRow, factories_overview, factory_insights,
};
use claudette::factory::owner_review::request_task_changes;
use claudette::model::FactoryEvent;

use super::manage::{CmdResult, CommandError, FactoryHost, TauriHost};
use crate::state::AppState;

fn open_db(path: &Path) -> CmdResult<Database> {
    Database::open(path).map_err(|e| FactoryError::from(e).into())
}

pub(crate) fn get_factory_insights_in(
    db: &Database,
    factory_id: &str,
) -> CmdResult<FactoryInsights> {
    Ok(factory_insights(db, factory_id)?)
}

/// `since` is RFC 3339 (the caller's local midnight); anything else is
/// refused with `invalid` rather than silently widening "today".
pub(crate) fn get_factories_overview_in(
    db: &Database,
    since: &str,
) -> CmdResult<Vec<FactoryOverviewRow>> {
    let since = chrono::DateTime::parse_from_rfc3339(since)
        .map_err(|e| CommandError::new("invalid", format!("since is not RFC 3339: {e}")))?
        .with_timezone(&chrono::Utc);
    Ok(factories_overview(db, since)?)
}

/// Record the owner's change request on a task awaiting approval, announce
/// the factory and wake its lead (D37). Completes no owner action.
pub(crate) fn request_factory_task_changes_with<H: FactoryHost>(
    host: &H,
    factory_id: &str,
    task_id: &str,
    note: &str,
) -> CmdResult<FactoryEvent> {
    let event = request_task_changes(&open_db(host.db_path())?, factory_id, task_id, note)?;
    host.factory_updated(factory_id);
    host.wake_lead(factory_id);
    Ok(event)
}

/// The owner asks for changes to a task awaiting approval. Owner surface
/// only: no agent tool, and no CLI/IPC yet (T14).
#[tauri::command]
pub async fn request_factory_task_changes(
    factory_id: String,
    task_id: String,
    note: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<FactoryEvent> {
    request_factory_task_changes_with(
        &TauriHost {
            app: &app,
            state: &state,
        },
        &factory_id,
        &task_id,
        &note,
    )
}

#[tauri::command]
pub async fn get_factory_insights(
    factory_id: String,
    state: State<'_, AppState>,
) -> CmdResult<FactoryInsights> {
    get_factory_insights_in(&open_db(&state.db_path)?, &factory_id)
}

#[tauri::command]
pub async fn get_factories_overview(
    since: String,
    state: State<'_, AppState>,
) -> CmdResult<Vec<FactoryOverviewRow>> {
    get_factories_overview_in(&open_db(&state.db_path)?, &since)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_are_coded_and_an_empty_database_lists_nothing() {
        let db = Database::open_in_memory().unwrap();
        let bad = get_factories_overview_in(&db, "yesterday").unwrap_err();
        assert_eq!(bad.code, "invalid");
        assert!(
            get_factories_overview_in(&db, "2026-11-27T00:00:00+01:00")
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            get_factory_insights_in(&db, "missing").unwrap_err().code,
            "not_found"
        );
    }
}
