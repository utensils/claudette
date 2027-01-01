//! Commands behind the factory view's Overview, Tracks and Dashboard tabs,
//! the task drawer's story, the app dashboard's factories tile and the
//! all-factories table, and the card's "Request changes". Thin:
//! parse, call `claudette::factory`, map errors to `{code, message}`.

use std::path::Path;

use chrono::{DateTime, Utc};

use tauri::{AppHandle, State};

use claudette::db::Database;
use claudette::factory::FactoryError;
use claudette::factory::insights::{
    FactoriesPortfolio, FactoryInsights, FactoryOverviewRow, factories_overview_with,
    factories_portfolio_with, factory_insights,
};
use claudette::factory::overview::{factory_overview_with, task_story_with};
use claudette::factory::owner_review::request_task_changes_by;
use claudette::model::FactoryEvent;
use claudette::model::factory_overview::{FactoryOverview, TaskStory};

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
fn parse_since(since: &str) -> CmdResult<DateTime<Utc>> {
    Ok(chrono::DateTime::parse_from_rfc3339(since)
        .map_err(|e| CommandError::new("invalid", format!("since is not RFC 3339: {e}")))?
        .with_timezone(&Utc))
}

/// [`parse_since`], or today's local midnight when the caller sent none.
fn since_or_midnight(since: Option<&str>) -> CmdResult<DateTime<Utc>> {
    match since {
        Some(s) => parse_since(s),
        None => {
            let now = chrono::Local::now();
            Ok(now
                .date_naive()
                .and_hms_opt(0, 0, 0)
                .and_then(|t| t.and_local_timezone(chrono::Local).earliest())
                .unwrap_or(now)
                .with_timezone(&Utc))
        }
    }
}

/// Stalls are judged with the live sessions, as the status snapshot is
/// (`stall::status_inputs`), so the table, the Overview and the board agree.
pub(crate) fn get_factories_overview_in(
    db: &Database,
    since: &str,
) -> CmdResult<Vec<FactoryOverviewRow>> {
    let since = parse_since(since)?;
    Ok(factories_overview_with(
        db,
        since,
        Utc::now(),
        &super::stall::status_inputs(db)?,
    )?)
}

/// The all-factories rows and the inbox line across them.
pub(crate) fn get_factories_portfolio_in(
    db: &Database,
    since: Option<&str>,
) -> CmdResult<FactoriesPortfolio> {
    let since = since_or_midnight(since)?;
    Ok(factories_portfolio_with(
        db,
        since,
        Utc::now(),
        &super::stall::status_inputs(db)?,
    )?)
}

/// One factory's Overview. `since` (RFC 3339) starts "today"; `None` is
/// the app's local midnight.
pub(crate) fn get_factory_overview_in(
    db: &Database,
    factory_id: &str,
    since: Option<&str>,
) -> CmdResult<FactoryOverview> {
    let since = since_or_midnight(since)?;
    Ok(factory_overview_with(
        db,
        factory_id,
        since,
        Utc::now(),
        &super::stall::status_inputs(db)?,
    )?)
}

/// One task's story for the drawer.
pub(crate) fn get_factory_task_story_in(db: &Database, task_id: &str) -> CmdResult<TaskStory> {
    Ok(task_story_with(
        db,
        task_id,
        Utc::now(),
        &super::stall::status_inputs(db)?,
    )?)
}

/// Record the owner's change request on a task awaiting approval, announce
/// the factory and wake its lead (D37). Completes no owner action.
pub(crate) fn request_factory_task_changes_with<H: FactoryHost>(
    host: &H,
    factory_id: &str,
    task_id: &str,
    note: &str,
) -> CmdResult<FactoryEvent> {
    let event = request_task_changes_by(
        &open_db(host.db_path())?,
        factory_id,
        task_id,
        note,
        super::started_by::decided_by().as_ref(),
    )?;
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

#[tauri::command]
pub async fn get_factory_overview(
    factory_id: String,
    since: Option<String>,
    state: State<'_, AppState>,
) -> CmdResult<FactoryOverview> {
    get_factory_overview_in(&open_db(&state.db_path)?, &factory_id, since.as_deref())
}

#[tauri::command]
pub async fn get_factory_task_story(
    task_id: String,
    state: State<'_, AppState>,
) -> CmdResult<TaskStory> {
    get_factory_task_story_in(&open_db(&state.db_path)?, &task_id)
}

#[tauri::command]
pub async fn get_factories_portfolio(
    since: Option<String>,
    state: State<'_, AppState>,
) -> CmdResult<FactoriesPortfolio> {
    get_factories_portfolio_in(&open_db(&state.db_path)?, since.as_deref())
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
        assert_eq!(
            get_factory_overview_in(&db, "missing", None)
                .unwrap_err()
                .code,
            "not_found"
        );
        assert_eq!(
            get_factory_overview_in(&db, "missing", Some("today"))
                .unwrap_err()
                .code,
            "invalid"
        );
        assert_eq!(
            get_factory_task_story_in(&db, "missing").unwrap_err().code,
            "not_found"
        );
        let p = get_factories_portfolio_in(&db, None).unwrap();
        assert!(p.rows.is_empty());
        assert_eq!((p.needs_you_total, p.needs_you_oldest_seconds), (0, None));
        assert_eq!(
            get_factories_portfolio_in(&db, Some("x")).unwrap_err().code,
            "invalid"
        );
    }
}
