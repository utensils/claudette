//! What the project page shows about each pull request's review: how the last
//! one stands, and what the pull request gained since. The rules are core's,
//! in `claudette::ops::review_runs` and `claudette::ops::review_changes`.

use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::Instant;

use claudette::db::Database;
use claudette::ops::review_changes::{self, HeadFetcher, ListedPr, ReviewChange};
use claudette::ops::review_runs::ReviewLinkView;
use tauri::{AppHandle, Emitter, Manager, State};

use super::review_workspace::{LINK_UPDATED_EVENT, REVIEWS};
use crate::state::AppState;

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
    REVIEWS.drop_lost(Instant::now());
    let changes = {
        let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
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
