//! Deleting a workspace's branch only when Claudette created it.
//!
//! `workspaces.branch_name` follows whatever is checked out in the worktree, so
//! it can name a branch the user made. `workspaces.created_branch` records the
//! one Claudette made, and only that one may be force-deleted.

use super::{GitError, branch_delete, run_git};

/// Delete `current`, the branch of a workspace being removed, if it is the
/// `created` one Claudette made for it (also after `git branch -m`).
///
/// Returns whether the branch was deleted; `Ok(false)` means it was kept.
pub async fn delete_created_branch(
    repo_path: &str,
    created: Option<&str>,
    current: &str,
) -> Result<bool, GitError> {
    let ours = match created {
        Some(created) => created == current || renamed_from(repo_path, created, current).await,
        None => false,
    };
    if !ours {
        tracing::info!(
            target: "claudette::git",
            branch = %current,
            created_branch = created,
            "kept a branch Claudette did not create",
        );
        return Ok(false);
    }
    branch_delete(repo_path, current).await?;
    Ok(true)
}

/// Whether `current` is `created` after one or more `git branch -m`.
///
/// Reads the branch's reflog, where git records each rename. "`created` no
/// longer exists" would not do: that is also true after someone checks out
/// their own branch and deletes ours. Without a reflog the answer is no, which
/// keeps the branch.
async fn renamed_from(repo_path: &str, created: &str, current: &str) -> bool {
    let full = format!("refs/heads/{current}");
    let Ok(log) = run_git(repo_path, &["reflog", "show", "--format=%gs", &full, "--"]).await else {
        return false;
    };
    let mut name = current;
    // Newest first, so this walks the names backwards.
    for line in log.lines() {
        let older = line
            .strip_prefix("Branch: renamed refs/heads/")
            .and_then(|rest| rest.strip_suffix(name))
            .and_then(|rest| rest.strip_suffix(" to refs/heads/"));
        if let Some(older) = older {
            if older == created {
                return true;
            }
            name = older;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::local_branch_exists;

    async fn repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_str().unwrap();
        for args in [
            &["init", "-b", "main"][..],
            &["config", "user.email", "test@example.com"],
            &["config", "user.name", "Test"],
            &["config", "commit.gpgsign", "false"],
            &["commit", "--allow-empty", "-m", "initial"],
            &["branch", "test/ws"],
            &["branch", "feature"],
        ] {
            run_git(path, args).await.unwrap();
        }
        dir
    }

    async fn git(dir: &tempfile::TempDir, args: &[&str]) {
        run_git(dir.path().to_str().unwrap(), args).await.unwrap();
    }

    /// Whether `current` was deleted, checked against the repository.
    async fn deletes(dir: &tempfile::TempDir, created: Option<&str>, current: &str) -> bool {
        let path = dir.path().to_str().unwrap();
        let deleted = delete_created_branch(path, created, current).await.unwrap();
        assert_eq!(deleted, !local_branch_exists(path, current).await.unwrap());
        deleted
    }

    #[tokio::test]
    async fn deletes_the_branch_claudette_created() {
        let dir = repo().await;
        assert!(deletes(&dir, Some("test/ws"), "test/ws").await);
    }

    #[tokio::test]
    async fn keeps_a_branch_that_was_only_checked_out() {
        let dir = repo().await;
        assert!(!deletes(&dir, Some("test/ws"), "feature").await);
        // Ours stays too: nobody was told about the commits on it.
        let path = dir.path().to_str().unwrap();
        assert!(local_branch_exists(path, "test/ws").await.unwrap());
    }

    #[tokio::test]
    async fn keeps_it_when_the_created_branch_is_already_gone() {
        let dir = repo().await;
        git(&dir, &["branch", "-D", "test/ws"]).await;
        assert!(!deletes(&dir, Some("test/ws"), "feature").await);
    }

    #[tokio::test]
    async fn keeps_the_branch_of_an_imported_worktree() {
        let dir = repo().await;
        assert!(!deletes(&dir, None, "feature").await);
    }

    #[tokio::test]
    async fn follows_the_created_branch_through_renames() {
        let dir = repo().await;
        git(&dir, &["branch", "-m", "test/ws", "mid"]).await;
        git(&dir, &["branch", "-m", "mid", "fix/login"]).await;
        assert!(deletes(&dir, Some("test/ws"), "fix/login").await);
    }

    #[tokio::test]
    async fn keeps_a_renamed_branch_claudette_did_not_create() {
        let dir = repo().await;
        git(&dir, &["branch", "-m", "feature", "feature-2"]).await;
        assert!(!deletes(&dir, Some("test/ws"), "feature-2").await);
    }
}
