//! What the project page shows about each pull request's review: how the last
//! one stands, and what the pull request gained since. The rules are core's,
//! in `claudette::ops::review_runs` and `claudette::ops::review_changes`.

use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::Instant;

use claudette::db::Database;
use claudette::ops::review_changes::{self, HeadFetcher, ListedPr, ReviewChange};
use claudette::ops::review_runs::ReviewLinkView;
use claudette::ops::review_turns::ReviewCoordinator;

use super::ReviewUpdate;
use crate::backend::{Worker, scm, with_db};

pub(super) static REVIEWS: LazyLock<ReviewCoordinator> = LazyLock::new(ReviewCoordinator::default);

static HEADS: LazyLock<HeadFetcher> = LazyLock::new(HeadFetcher::default);

/// Every workspace's issue or pull request link.
pub(crate) fn links(db: &Database) -> Result<Vec<ReviewLinkView>, String> {
    let rows = db
        .load_all_workspace_scm_links()
        .map_err(|e| e.to_string())?;
    Ok(rows.into_iter().map(|row| REVIEWS.view(row)).collect())
}

/// Send [`ReviewUpdate::Link`] whenever a review starts or ends. Calls after
/// the first do nothing.
pub(super) fn watch(w: &Worker) {
    let w = w.clone();
    REVIEWS.on_change(move |workspace_id| {
        // Read and sent under one lock, so the last event has the last state.
        static SENDING: Mutex<()> = Mutex::new(());
        let _sending = SENDING.lock().unwrap_or_else(PoisonError::into_inner);
        match Database::open(&w.db_path).and_then(|db| db.review_link_row(workspace_id)) {
            Ok(Some(link)) => {
                super::emit(&w, ReviewUpdate::Link(Box::new(REVIEWS.view(link))));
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
/// commit the review didn't see, with how many. Empty for a repository this
/// app doesn't have (a paired machine's).
pub(super) async fn changes(
    w: &Worker,
    repo_id: &str,
    pull_requests: Vec<ListedPr>,
) -> Result<Vec<ReviewChange>, String> {
    let id = repo_id.to_string();
    let changes = with_db(w, move |db| {
        REVIEWS
            .settle(db, Instant::now())
            .map_err(|e| e.to_string())?;
        review_changes::changed_since_review(db, &id, &pull_requests).map_err(|e| e.to_string())
    })
    .await?;
    if changes.is_empty() {
        return Ok(changes);
    }
    let (provider, repo, _) = scm::repo_provider(w, repo_id).await?;
    let provider = provider.unwrap_or_default();
    Ok(HEADS.count(&repo, &provider, changes, Instant::now()).await)
}
