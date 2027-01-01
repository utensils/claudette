//! Fast worktree + branch teardown for workspace deletion.
//!
//! `git worktree remove --force` deletes the worktree directory tree
//! synchronously before unregistering `.git/worktrees/<name>` and returning.
//! On a worktree with large build artifacts (`target/`, `node_modules/`), that
//! recursive unlink can take tens of seconds — during which the path and
//! branch remain occupied and quitting mid-delete leaves a half-deleted
//! directory still registered with git.
//!
//! For worktrees inside Claudette's `worktree_base_dir`, we instead:
//! 1. Atomically `rename` the worktree directory into
//!    `<worktree_base_dir>/.claudette-trash/<uuid>` (O(1) on the same volume).
//! 2. Immediately run `git worktree prune` and `git branch -D`, freeing the
//!    path and branch name right away.
//! 3. Recursively unlink the staged directory on a blocking thread.
//!
//! If staging cannot be used (worktree outside `worktree_base_dir`, cross-device
//! rename, or an open handle on Windows), we fall back cleanly to
//! `git worktree remove --force` + `git branch -D`. Any staged entries left
//! behind by an app exit mid-unlink are cleaned on the next startup via
//! [`sweep_worktree_trash`].

use std::path::{Path, PathBuf};

use super::{delete_created_branch, prune_worktrees, remove_worktree};

/// Hidden staging directory under `worktree_base_dir` holding worktrees that
/// have been atomically moved aside for background deletion.
pub const WORKTREE_TRASH_DIR_NAME: &str = ".claudette-trash";

/// Atomically move `worktree_path` into `<worktree_base_dir>/.claudette-trash/<uuid>`.
///
/// Returns `Some(staged_path)` when the rename succeeded. Returns `None`
/// without modifying disk when the path is missing, outside `worktree_base_dir`,
/// matches `repo_path`, or cannot be renamed (e.g. Windows open file handle or
/// cross-device move) — callers fall back to `git worktree remove --force`.
fn stage_worktree_for_deletion(
    repo_path: &Path,
    worktree_path: &Path,
    worktree_base_dir: &Path,
) -> Option<PathBuf> {
    let Ok(base_canon) = std::fs::canonicalize(worktree_base_dir) else {
        return None;
    };
    let Ok(wt_canon) = std::fs::canonicalize(worktree_path) else {
        return None;
    };
    if !wt_canon.is_dir() || wt_canon == base_canon || !wt_canon.starts_with(&base_canon) {
        return None;
    }
    // Defense in depth: never stage the repository's own main checkout.
    if let Ok(repo_canon) = std::fs::canonicalize(repo_path)
        && wt_canon == repo_canon
    {
        return None;
    }
    let trash_dir = base_canon.join(WORKTREE_TRASH_DIR_NAME);
    if wt_canon == trash_dir || wt_canon.starts_with(&trash_dir) {
        return None;
    }
    if let Err(e) = std::fs::create_dir_all(&trash_dir) {
        tracing::debug!(
            target: "claudette::git",
            trash_dir = %trash_dir.display(),
            error = %e,
            "could not create worktree trash dir; falling back to git worktree remove"
        );
        return None;
    }
    let staged = trash_dir.join(uuid::Uuid::new_v4().to_string());
    match std::fs::rename(&wt_canon, &staged) {
        Ok(()) => Some(staged),
        Err(e) => {
            tracing::debug!(
                target: "claudette::git",
                from = %wt_canon.display(),
                to = %staged.display(),
                error = %e,
                "could not stage worktree for deletion; falling back to git worktree remove"
            );
            None
        }
    }
}

/// Remove a staged directory best-effort. Missing paths are treated as success.
fn remove_dir_best_effort(path: &Path) {
    if let Err(e) = std::fs::remove_dir_all(path)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        tracing::warn!(
            target: "claudette::git",
            path = %path.display(),
            error = %e,
            "failed to remove staged worktree directory"
        );
    }
}

/// Remove a workspace's worktree (if present) and force-delete its branch, if
/// that is `created_branch`, the one Claudette made (see [`delete_created_branch`]).
///
/// Stages worktrees located under `worktree_base_dir` out of the way first so
/// `git worktree prune` and `git branch -D` complete immediately, then unlinks
/// the staged directory tree on a blocking thread. Falls back to
/// `git worktree remove --force` when staging is unavailable.
pub async fn remove_worktree_and_branch_fast(
    repo_path: &str,
    worktree_path: Option<&str>,
    created_branch: Option<&str>,
    branch_name: &str,
    worktree_base_dir: Option<&Path>,
) {
    let staged = match (worktree_path, worktree_base_dir) {
        (Some(wt), Some(base)) => {
            let repo_buf = PathBuf::from(repo_path);
            let wt_buf = PathBuf::from(wt);
            let base_buf = base.to_path_buf();
            tokio::task::spawn_blocking(move || {
                stage_worktree_for_deletion(&repo_buf, &wt_buf, &base_buf)
            })
            .await
            .ok()
            .flatten()
        }
        _ => None,
    };

    if let Some(staged_path) = staged {
        let _ = prune_worktrees(repo_path).await;
        let _ = delete_created_branch(repo_path, created_branch, branch_name).await;
        if let Err(e) =
            tokio::task::spawn_blocking(move || remove_dir_best_effort(&staged_path)).await
        {
            tracing::warn!(
                target: "claudette::git",
                error = %e,
                "background worktree unlink task failed to join"
            );
        }
        return;
    }

    if let Some(wt) = worktree_path {
        let _ = remove_worktree(repo_path, wt, true).await;
    }
    let _ = delete_created_branch(repo_path, created_branch, branch_name).await;
}

/// Remove any leftover directories inside `<worktree_base_dir>/.claudette-trash`
/// from a previous session that exited while background deletion was in flight.
pub async fn sweep_worktree_trash(worktree_base_dir: PathBuf) {
    let _ = tokio::task::spawn_blocking(move || sweep_worktree_trash_blocking(&worktree_base_dir))
        .await;
}

fn sweep_worktree_trash_blocking(worktree_base_dir: &Path) {
    let trash_dir = worktree_base_dir.join(WORKTREE_TRASH_DIR_NAME);
    let entries = match std::fs::read_dir(&trash_dir) {
        Ok(entries) => entries,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let meta = match std::fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(_) => continue,
        };
        if meta.is_dir() {
            remove_dir_best_effort(&path);
        } else if let Err(e) = std::fs::remove_file(&path)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            tracing::warn!(
                target: "claudette::git",
                path = %path.display(),
                error = %e,
                "failed to remove leftover file in worktree trash"
            );
        }
    }
    // Best-effort remove of the trash dir itself when empty (fails harmlessly
    // if a concurrent deletion just staged a new entry).
    let _ = std::fs::remove_dir(&trash_dir);
}

#[cfg(test)]
mod tests {
    use super::super::{create_worktree, local_branch_exists, run_git};
    use super::*;

    async fn init_repo_and_base() -> (tempfile::TempDir, tempfile::TempDir) {
        let repo = tempfile::tempdir().unwrap();
        let repo_path = repo.path().to_str().unwrap();
        run_git(repo_path, &["init", "-b", "main"]).await.unwrap();
        run_git(repo_path, &["config", "user.email", "t@example.com"])
            .await
            .unwrap();
        run_git(repo_path, &["config", "user.name", "Test"])
            .await
            .unwrap();
        run_git(repo_path, &["config", "commit.gpgsign", "false"])
            .await
            .unwrap();
        std::fs::write(repo.path().join("README.md"), "hello\n").unwrap();
        run_git(repo_path, &["add", "."]).await.unwrap();
        run_git(repo_path, &["commit", "-m", "initial"])
            .await
            .unwrap();
        let base = tempfile::tempdir().unwrap();
        (repo, base)
    }

    #[tokio::test]
    async fn fast_delete_removes_dirty_worktree_and_branch_and_frees_reuse() {
        let (repo, base) = init_repo_and_base().await;
        let repo_path = repo.path().to_str().unwrap();
        let wt_dir = base.path().join("my-repo").join("feature-a");
        let wt_path = create_worktree(
            repo_path,
            "claudette/feature-a",
            wt_dir.to_str().unwrap(),
            None,
            None,
            crate::model::CodeTrust::Trusted,
        )
        .await
        .unwrap();

        // Populate uncommitted + nested build files so plain non-force remove
        // would refuse.
        std::fs::create_dir_all(Path::new(&wt_path).join("target/debug")).unwrap();
        std::fs::write(Path::new(&wt_path).join("target/debug/out.o"), "bytes").unwrap();
        std::fs::write(Path::new(&wt_path).join("dirty.txt"), "uncommitted").unwrap();

        remove_worktree_and_branch_fast(
            repo_path,
            Some(&wt_path),
            Some("claudette/feature-a"),
            "claudette/feature-a",
            Some(base.path()),
        )
        .await;

        assert!(!Path::new(&wt_path).exists(), "worktree dir must be gone");
        assert!(
            !local_branch_exists(repo_path, "claudette/feature-a")
                .await
                .unwrap(),
            "branch must be deleted"
        );
        // Trash dir should be empty after background unlink completes.
        let trash_entries: Vec<_> = std::fs::read_dir(base.path().join(WORKTREE_TRASH_DIR_NAME))
            .map(|rd| rd.flatten().collect())
            .unwrap_or_default();
        assert!(trash_entries.is_empty(), "staged entry must be unlinked");

        // Re-creating a worktree with the exact same path and branch succeeds.
        let recreated = create_worktree(
            repo_path,
            "claudette/feature-a",
            wt_dir.to_str().unwrap(),
            None,
            None,
            crate::model::CodeTrust::Trusted,
        )
        .await
        .unwrap();
        assert!(Path::new(&recreated).is_dir());
    }

    #[tokio::test]
    async fn external_worktree_outside_base_falls_back_to_git_remove() {
        let (repo, base) = init_repo_and_base().await;
        let external = tempfile::tempdir().unwrap();
        let repo_path = repo.path().to_str().unwrap();
        let wt_dir = external.path().join("ext-wt");
        let wt_path = create_worktree(
            repo_path,
            "claudette/ext",
            wt_dir.to_str().unwrap(),
            None,
            None,
            crate::model::CodeTrust::Trusted,
        )
        .await
        .unwrap();

        assert!(
            stage_worktree_for_deletion(repo.path(), Path::new(&wt_path), base.path()).is_none(),
            "external worktree must not be staged into base trash"
        );

        remove_worktree_and_branch_fast(
            repo_path,
            Some(&wt_path),
            Some("claudette/ext"),
            "claudette/ext",
            Some(base.path()),
        )
        .await;

        assert!(!Path::new(&wt_path).exists());
        assert!(
            !local_branch_exists(repo_path, "claudette/ext")
                .await
                .unwrap()
        );
    }

    #[tokio::test]
    async fn refuses_to_stage_main_repo_checkout() {
        let base = tempfile::tempdir().unwrap();
        let repo_dir = base.path().join("repo");
        std::fs::create_dir_all(&repo_dir).unwrap();
        assert!(stage_worktree_for_deletion(&repo_dir, &repo_dir, base.path()).is_none());
        assert!(repo_dir.is_dir());
    }

    #[tokio::test]
    async fn sweep_worktree_trash_removes_leftover_entries() {
        let base = tempfile::tempdir().unwrap();
        let trash = base.path().join(WORKTREE_TRASH_DIR_NAME);
        let leftover = trash.join("interrupted-uuid");
        std::fs::create_dir_all(leftover.join("nested")).unwrap();
        std::fs::write(leftover.join("nested/file.txt"), "stale").unwrap();
        // Unrelated live workspace directory must stay untouched.
        let live = base.path().join("my-repo/live-wt");
        std::fs::create_dir_all(&live).unwrap();

        sweep_worktree_trash(base.path().to_path_buf()).await;

        assert!(!leftover.exists(), "leftover trash entry must be removed");
        assert!(!trash.exists(), "empty trash dir should be cleaned up");
        assert!(live.is_dir(), "live worktree must remain untouched");
    }
}
