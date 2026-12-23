//! What the project page shows about each pull request's review: how the last
//! one stands, and what the pull request gained since. The rules are core's,
//! in `claudette::ops::review_runs` and `claudette::ops::review_changes`.

use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use claudette::agent::AgentEvent;
use claudette::agent::live_tasks::task_change;
use claudette::db::Database;
use claudette::ops::review_changes::{self, HeadFetcher, ListedPr, ReviewChange};
use claudette::ops::review_runs::ReviewLinkView;
use claudette::ops::review_turns::WAKE_GRACE;
use tauri::{AppHandle, Emitter, Manager, State};

use super::review_workspace::{LINK_UPDATED_EVENT, REVIEWS};
use crate::state::AppState;

/// A little over the time a review waits for the turn that reads a report.
const SETTLE_AFTER: Duration = WAKE_GRACE.saturating_add(Duration::from_secs(1));

static HEADS: LazyLock<HeadFetcher> = LazyLock::new(HeadFetcher::default);

/// Every workspace's link, for the initial load.
pub(crate) fn links(db: &Database) -> Result<Vec<ReviewLinkView>, String> {
    let rows = db
        .load_all_workspace_scm_links()
        .map_err(|e| e.to_string())?;
    Ok(rows.into_iter().map(|row| REVIEWS.view(row)).collect())
}

/// Send [`LINK_UPDATED_EVENT`] whenever a review starts or ends. Calls after
/// the first do nothing.
pub(super) fn watch(app: &AppHandle) {
    let app = app.clone();
    REVIEWS.on_change(move |workspace_id| {
        // Read and sent under one lock, so the last event has the last state.
        static SENDING: Mutex<()> = Mutex::new(());
        let _sending = SENDING.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(state) = app.try_state::<AppState>() else {
            return;
        };
        match Database::open(&state.db_path).and_then(|db| db.review_link_row(workspace_id)) {
            Ok(Some(link)) => {
                let _ = app.emit(LINK_UPDATED_EVENT, &REVIEWS.view(link));
            }
            Ok(None) => {}
            Err(e) => tracing::warn!(
                target: "claudette::workspace",
                workspace_id, error = %e,
                "could not report a review's state"
            ),
        }
    });
}

/// A child task ended: once its CLI had time to start a turn for it, settle
/// the review that waited, whether or not the project page is open.
pub(crate) fn on_child_event(app: &AppHandle, event: &AgentEvent) {
    if !matches!(task_change(event), Some((_, false))) {
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(SETTLE_AFTER).await;
        let state = app.state::<AppState>();
        let settled =
            Database::open(&state.db_path).and_then(|db| REVIEWS.settle(&db, Instant::now()));
        if let Err(e) = settled {
            tracing::warn!(
                target: "claudette::workspace",
                error = %e,
                "could not settle a review"
            );
        }
    });
}

/// The review workspaces, archived ones included, whose pull request has a
/// commit the review didn't see, with how many. May fetch, so the page calls
/// it after it has shown the list. Empty for a repository this app doesn't
/// have (a paired machine's).
#[tauri::command]
pub async fn list_review_changes(
    repo_id: String,
    pull_requests: Vec<ListedPr>,
    state: State<'_, AppState>,
) -> Result<Vec<ReviewChange>, String> {
    let changes = {
        let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
        REVIEWS
            .settle(&db, Instant::now())
            .map_err(|e| e.to_string())?;
        review_changes::changed_since_review(&db, &repo_id, &pull_requests)
            .map_err(|e| e.to_string())?
    };
    if changes.is_empty() {
        return Ok(changes);
    }
    let (provider, repo) = super::scm::resolve_repo_provider(&state, &repo_id).await?;
    let provider = provider.unwrap_or_default();
    Ok(HEADS.count(&repo, &provider, changes, Instant::now()).await)
}
