//! How many commits a pull request gained since it was last reviewed.
//!
//! For the project page, which asks for all its rows at once. Reads only the
//! repository's object database: a fetch here downloads commits and writes no
//! ref, so it can't disturb a worktree, a branch, or a review being started.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use futures::{StreamExt, stream};
use serde::{Deserialize, Serialize};

use crate::db::{Database, WorkspaceScmLinkRow};
use crate::git;
use crate::model::Repository;

use super::OpsError;
use super::review_workspace::pull_refs;

/// How long a head that could not be fetched is left alone, doubled with each
/// try up to [`RETRY_AT_MOST`]. The page asks about once a minute, a fetch
/// can run into its timeout, and git leaves a partial pack behind when it is
/// killed then.
const RETRY_AFTER: Duration = Duration::from_secs(10 * 60);
const RETRY_AT_MOST: Duration = Duration::from_secs(24 * 60 * 60);
/// Pull requests looked at together.
const CONCURRENCY: usize = 4;

/// A pull request as the list payload has it.
#[derive(Debug, Clone, Deserialize)]
pub struct ListedPr {
    pub number: u64,
    /// Missing from plugins that don't report it.
    #[serde(default)]
    pub head_sha: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum NewCommits {
    Counted {
        count: u32,
    },
    /// The reviewed commit is no longer part of the pull request (a force
    /// push), or no longer exists here.
    NotCountable,
    /// The new head could not be fetched.
    Unknown,
}

/// A review workspace whose pull request has moved on since its review.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReviewChange {
    pub workspace_id: String,
    pub number: u64,
    /// The two commits compared, so a caller can drop an answer that a newer
    /// review or push has overtaken.
    pub reviewed_sha: String,
    pub head_sha: String,
    #[serde(flatten)]
    pub commits: NewCommits,
}

fn is_object_id(sha: &str) -> bool {
    matches!(sha.len(), 40 | 64) && sha.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The finished reviews, archived workspaces included, whose pull request is
/// at another commit now, still to be counted. A pull request without a
/// usable head is left out: whether it changed can't be told.
pub fn changed_since_review(
    db: &Database,
    repo_id: &str,
    prs: &[ListedPr],
) -> Result<Vec<ReviewChange>, OpsError> {
    let heads: HashMap<u64, String> = prs
        .iter()
        .filter_map(|pr| {
            let head = pr.head_sha.as_deref().filter(|sha| is_object_id(sha))?;
            Some((pr.number, head.to_ascii_lowercase()))
        })
        .collect();
    let changed = |link: WorkspaceScmLinkRow| {
        if link.repo_id != repo_id || link.purpose != "review" || link.kind != "pr" {
            return None;
        }
        let number = u64::try_from(link.number).ok()?;
        let head = heads.get(&number)?;
        let reviewed_sha = link.reviewed_sha.filter(|sha| is_object_id(sha))?;
        (reviewed_sha != *head).then(|| ReviewChange {
            workspace_id: link.workspace_id,
            number,
            reviewed_sha,
            head_sha: head.clone(),
            commits: NewCommits::Unknown,
        })
    };
    let links = db.load_all_workspace_scm_links()?;
    Ok(links.into_iter().filter_map(changed).collect())
}

/// Fetches of a pull request that did not bring the head they were for.
struct Miss {
    head: String,
    /// How many in a row.
    tries: u32,
    /// The last one.
    at: Instant,
}

impl Miss {
    fn is_due(&self, now: Instant) -> bool {
        let wait = RETRY_AFTER
            .saturating_mul(2u32.saturating_pow(self.tries - 1))
            .min(RETRY_AT_MOST);
        now.saturating_duration_since(self.at) >= wait
    }
}

type PrFetches = HashMap<(String, u64), Arc<tokio::sync::Mutex<Option<Miss>>>>;

/// Fetches each head once, however many callers ask for it at a time.
#[derive(Default)]
pub struct HeadFetcher {
    prs: Mutex<PrFetches>,
    #[cfg(test)]
    fetches: std::sync::atomic::AtomicUsize,
}

impl HeadFetcher {
    /// Fill in [`ReviewChange::commits`]. Never fails: what can't be found out
    /// stays [`NewCommits::Unknown`].
    pub async fn count(
        &self,
        repo: &Repository,
        provider: &str,
        changes: Vec<ReviewChange>,
        now: Instant,
    ) -> Vec<ReviewChange> {
        stream::iter(changes)
            .map(|mut change| async move {
                if self
                    .has_head(repo, provider, change.number, &change.head_sha, now)
                    .await
                {
                    change.commits =
                        new_commits(&repo.path, &change.reviewed_sha, &change.head_sha).await;
                }
                change
            })
            .buffered(CONCURRENCY)
            .collect()
            .await
    }

    /// Whether commit `head` is in the repository, after fetching the pull
    /// request if it was not.
    async fn has_head(
        &self,
        repo: &Repository,
        provider: &str,
        number: u64,
        head: &str,
        now: Instant,
    ) -> bool {
        let pr = self
            .prs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry((repo.id.clone(), number))
            .or_default()
            .clone();
        // Held over the fetch: a second caller waits and finds the commit.
        let mut miss = pr.lock().await;
        if git::resolve_commit(&repo.path, head).await.is_ok() {
            return true;
        }
        let earlier = miss.take().filter(|m| m.head == head);
        if earlier.as_ref().is_some_and(|m| !m.is_due(now)) {
            *miss = earlier;
            return false;
        }
        #[cfg(test)]
        self.fetches
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        // Without a destination git writes no ref. A local ref would be the
        // one a review being started fetches to, and one of the two would fail
        // on its lock.
        let (remote_ref, _) = pull_refs(provider, number);
        let fetched =
            git::fetch_refspec(&repo.path, repo.default_remote.as_deref(), &remote_ref).await;
        if let Err(e) = &fetched {
            tracing::debug!(
                target: "claudette::scm",
                repo_id = %repo.id, number, error = %e,
                "could not fetch a pull request to count its new commits"
            );
        }
        let found = git::resolve_commit(&repo.path, head).await.is_ok();
        *miss = (!found).then(|| Miss {
            head: head.to_string(),
            tries: earlier.map_or(0, |m| m.tries).saturating_add(1),
            at: now,
        });
        found
    }
}

/// Compare two commits, of which `head` exists.
async fn new_commits(repo_path: &str, reviewed: &str, head: &str) -> NewCommits {
    if git::resolve_commit(repo_path, reviewed).await.is_err() {
        return NewCommits::NotCountable;
    }
    match git::is_ancestor(repo_path, reviewed, head).await {
        Ok(true) => match git::count_commits(repo_path, reviewed, head).await {
            Ok(count) => NewCommits::Counted { count },
            Err(_) => NewCommits::Unknown,
        },
        Ok(false) => NewCommits::NotCountable,
        Err(_) => NewCommits::Unknown,
    }
}

#[cfg(test)]
#[path = "review_changes_tests.rs"]
mod tests;
