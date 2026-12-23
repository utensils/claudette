//! Bringing a pull request's base branch up to date when its review starts.
//!
//! The reviewer sees the change as `git diff <remote>/<base>...HEAD`. With an
//! old base that diff also holds commits other people merged since, so the
//! base is fetched from the remote the pull request comes from. For a fork's
//! pull request too, that is the repository's own remote, never the fork.
//! Only the remote-tracking ref moves, never a branch of the user's. No
//! failure stops a review: the prompt then says the base may be old.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use crate::git::{self, GitError};
use crate::model::Repository;
use crate::permissions::base_diff_command;
use crate::pr_review::prompt::BaseDiff;

/// How long a review waits for its base branch, other reviews' fetches of it
/// included.
const BASE_TIMEOUT: Duration = Duration::from_secs(15);
/// Before trying again when another process holds the ref's lock.
const LOCKED_RETRY: Duration = Duration::from_millis(250);

/// When the last fetch of a ref started, and whether it worked.
type LastFetch = Arc<tokio::sync::Mutex<Option<(Instant, bool)>>>;

/// By repository path and refspec. Two fetches that write one ref at a time
/// fail on its lock.
static FETCHES: LazyLock<Mutex<HashMap<(String, String), LastFetch>>> =
    LazyLock::new(Mutex::default);

/// Fetch `base` and say how to diff against it. `None` when the branch is not
/// here even so, or has a name a reviewer can't use in a command.
pub(super) async fn refresh_base(repo: &Repository, base: Option<&str>) -> Option<BaseDiff> {
    let base = base?;
    let remote = match &repo.default_remote {
        Some(remote) => remote.clone(),
        None => git::list_remotes(&repo.path)
            .await
            .ok()?
            .into_iter()
            .next()?,
    };
    let command = base_diff_command(&remote, base).filter(|_| is_branch_name(base))?;
    let tracking = format!("refs/remotes/{remote}/{base}");
    let refspec = format!("+refs/heads/{base}:{tracking}");
    let fetched = tokio::time::timeout(BASE_TIMEOUT, fetch_once(&repo.path, &remote, &refspec))
        .await
        .unwrap_or_else(|_| {
            tracing::warn!(
                target: "claudette::git",
                repo_path = %repo.path, refspec,
                "fetching a review's base branch timed out"
            );
            false
        });
    git::resolve_commit(&repo.path, &tracking).await.ok()?;
    Some(BaseDiff {
        command,
        stale: !fetched,
    })
}

/// Fetch `refspec`, or share a fetch of it that started after this call: that
/// one saw everything this one would. Returns whether it worked.
async fn fetch_once(repo_path: &str, remote: &str, refspec: &str) -> bool {
    let asked = Instant::now();
    let slot = FETCHES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .entry((repo_path.to_string(), refspec.to_string()))
        .or_default()
        .clone();
    let mut last = slot.lock().await;
    if let Some((started, worked)) = *last
        && started >= asked
    {
        return worked;
    }
    let started = Instant::now();
    let mut result = git::fetch_refspec(repo_path, Some(remote), refspec).await;
    if matches!(&result, Err(GitError::CommandFailed(e)) if e.contains("lock")) {
        tokio::time::sleep(LOCKED_RETRY).await;
        result = git::fetch_refspec(repo_path, Some(remote), refspec).await;
    }
    if let Err(e) = &result {
        tracing::warn!(
            target: "claudette::git",
            repo_path, refspec, error = %e,
            "could not fetch a review's base branch"
        );
    }
    *last = Some((started, result.is_ok()));
    result.is_ok()
}

/// Whether `base`, already held to the characters of a review command, is a
/// branch name that names only itself in a refspec: git's own rules for one.
/// `HEAD` is refused in any case, because `refs/remotes/<remote>/HEAD` is a
/// link that git would write through.
fn is_branch_name(base: &str) -> bool {
    !base.starts_with('-')
        && !base.contains("..")
        && !base.contains([':', '~'])
        && !base.ends_with('.')
        && base != "@"
        && !base.eq_ignore_ascii_case("HEAD")
        && base
            .split('/')
            .all(|part| !part.is_empty() && !part.starts_with('.') && !part.ends_with(".lock"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_branch_names_are_fetched() {
        for base in ["main", "feat/mobile", "release/1.2_x", "a@b"] {
            assert!(is_branch_name(base), "{base}");
        }
        for base in [
            "",
            "-f",
            "--upload-pack=x",
            "HEAD",
            "head",
            "@",
            "main:refs/heads/main",
            "main~1",
            "a..b",
            "a//b",
            "/a",
            "a/",
            "../heads/main",
            ".a",
            "a/.b",
            "a.lock",
            "a.lock/b",
            "a.",
        ] {
            assert!(!is_branch_name(base), "{base}");
        }
    }
}
