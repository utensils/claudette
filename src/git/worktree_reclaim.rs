//! Archiving a worktree that still holds uncommitted work.
//!
//! `git worktree remove` refuses a worktree with modified or untracked
//! files. Archive must not destroy that work, and must not leave tens of
//! gigabytes of build output behind either, so it keeps the directory,
//! deletes only what git ignores (`target/`, `node_modules`, ...), and
//! restore later picks the same directory up again.

use std::path::Path;

use super::{GitError, list_worktrees, remove_worktree, run_git};

/// What [`remove_or_reclaim_worktree`] did with the worktree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorktreeRemoval {
    /// The worktree directory is gone.
    Removed,
    /// Git refused to remove it. The directory and its uncommitted files
    /// are still there; git-ignored files were deleted.
    KeptUncommittedWork,
}

/// Remove a worktree without `--force`. When git refuses, delete the
/// git-ignored files inside it and keep everything else.
///
/// Errors when git refuses and the path is not a worktree this repository
/// has registered: nothing is cleaned then, because `git clean` run from
/// an unknown directory would act on whatever repository encloses it.
pub async fn remove_or_reclaim_worktree(
    repo_path: &str,
    worktree_path: &str,
) -> Result<WorktreeRemoval, GitError> {
    let Err(refusal) = remove_worktree(repo_path, worktree_path, false).await else {
        return Ok(WorktreeRemoval::Removed);
    };
    if !is_this_repositorys_worktree(repo_path, worktree_path).await {
        return Err(refusal);
    }
    // -X: only files git ignores. -d: whole ignored directories.
    run_git(worktree_path, &["clean", "-fdX"]).await?;
    Ok(WorktreeRemoval::KeptUncommittedWork)
}

/// The worktree at `worktree_path`, if archive left it on disk with
/// `branch_name` still checked out. Only the exact path is considered, so
/// a worktree the user made elsewhere for the same branch is never
/// adopted, and neither is the repository's own main checkout.
pub async fn kept_worktree(
    repo_path: &str,
    branch_name: &str,
    worktree_path: &str,
) -> Option<String> {
    let wanted = Path::new(worktree_path);
    let is_main = match (wanted.canonicalize(), Path::new(repo_path).canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    };
    if is_main {
        return None;
    }
    match surviving_worktree(repo_path, wanted, branch_name).await {
        Survivor::Ours(path) => Some(path),
        Survivor::None | Survivor::NotOurs(_) => None,
    }
}

/// What is at the path a restore wanted.
pub enum Survivor {
    /// Nothing: the restore failed for another reason.
    None,
    /// This repository's worktree on the workspace's branch (its canonical
    /// path).
    Ours(String),
    /// Something that must not be taken over, and why.
    NotOurs(String),
}

/// Whether `expected` holds a worktree that survived the archive. The path
/// alone proves nothing: the repository must list it as one of its
/// worktrees on `branch`, and git run inside it must agree (the same main
/// worktree, the same branch).
pub async fn surviving_worktree(repo_path: &str, expected: &Path, branch: &str) -> Survivor {
    if !expected.exists() {
        return Survivor::None;
    }
    let shown = expected.display();
    let Ok(canonical) = expected.canonicalize() else {
        return Survivor::NotOurs(format!("{shown} is in the way and cannot be read"));
    };
    // `restore` has just pruned, so every entry listed has a live checkout.
    let listed = match list_worktrees(repo_path).await {
        Ok(list) => list,
        Err(e) => {
            return Survivor::NotOurs(format!("the repository's worktrees are unreadable: {e}"));
        }
    };
    let Some(entry) = listed.iter().find(|w| {
        Path::new(&w.path)
            .canonicalize()
            .is_ok_and(|p| p == canonical)
    }) else {
        return Survivor::NotOurs(format!(
            "{shown} is in the way and is not a worktree of this repository"
        ));
    };
    if entry.branch.as_deref() != Some(branch) {
        return Survivor::NotOurs(format!(
            "the worktree left at {shown} is on {}, not `{branch}`",
            entry
                .branch
                .as_deref()
                .map_or("a detached HEAD".to_string(), |b| format!("`{b}`"))
        ));
    }
    let same = |a: &str, b: &Path| Path::new(a).canonicalize().is_ok_and(|p| p == b);
    let path = crate::path::strip_verbatim_prefix(&canonical.to_string_lossy()).to_string();
    // Asked from inside the directory. The full ref from the worktree list,
    // not an abbreviated name: a tag named like the branch changes those.
    let inside = match list_worktrees(&path).await {
        Ok(list) => list,
        Err(e) => {
            return Survivor::NotOurs(format!("the worktree left at {shown} is unreadable: {e}"));
        }
    };
    let same_repository = match (listed.first(), inside.first()) {
        (Some(ours), Some(theirs)) => Path::new(&ours.path)
            .canonicalize()
            .is_ok_and(|main| same(&theirs.path, &main)),
        _ => false,
    };
    let on_branch = inside
        .iter()
        .any(|w| same(&w.path, &canonical) && w.branch.as_deref() == Some(branch));
    if same_repository && on_branch {
        Survivor::Ours(path)
    } else {
        Survivor::NotOurs(format!(
            "git inside {shown} does not report this repository's worktree on `{branch}`"
        ))
    }
}

/// Whether `worktree_path` is a linked worktree of this repository: the
/// repository lists it, and git run inside the directory names the same
/// main checkout and the same path. A listing alone is not enough, because
/// a stale entry can point at a directory that now holds something else.
async fn is_this_repositorys_worktree(repo_path: &str, worktree_path: &str) -> bool {
    let Ok(wanted) = Path::new(worktree_path).canonicalize() else {
        return false;
    };
    let same = |path: &str, other: &Path| Path::new(path).canonicalize().is_ok_and(|p| p == other);
    let (Ok(listed), Ok(inside)) = (
        list_worktrees(repo_path).await,
        list_worktrees(worktree_path).await,
    ) else {
        return false;
    };
    let (Some(ours), Some(theirs)) = (listed.first(), inside.first()) else {
        return false;
    };
    let Ok(main) = Path::new(&ours.path).canonicalize() else {
        return false;
    };
    main != wanted
        && same(&theirs.path, &main)
        && listed.iter().any(|wt| same(&wt.path, &wanted))
        && inside.iter().any(|wt| same(&wt.path, &wanted))
}

#[cfg(test)]
mod tests {
    use super::super::{create_worktree, current_branch, restore_worktree};
    use super::*;

    /// A repo with one commit that ignores `target/`, plus a worktree of
    /// it on `branch`. Returns (repo dir, worktree base dir, worktree path).
    async fn repo_with_worktree(branch: &str) -> (tempfile::TempDir, tempfile::TempDir, String) {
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
        std::fs::write(repo.path().join(".gitignore"), "target/\n").unwrap();
        run_git(repo_path, &["add", "."]).await.unwrap();
        run_git(repo_path, &["commit", "-m", "initial"])
            .await
            .unwrap();

        let base = tempfile::tempdir().unwrap();
        let wt = base.path().join("wt");
        let wt_path = create_worktree(
            repo_path,
            branch,
            wt.to_str().unwrap(),
            None,
            None,
            crate::model::CodeTrust::Trusted,
        )
        .await
        .unwrap();
        (repo, base, wt_path)
    }

    fn write_build_output(wt_path: &str) {
        let target = Path::new(wt_path).join("target");
        std::fs::create_dir_all(target.join("debug")).unwrap();
        std::fs::write(target.join("debug/big.o"), "object code").unwrap();
    }

    #[tokio::test]
    async fn clean_worktree_is_removed_with_its_build_output() {
        let (repo, _base, wt_path) = repo_with_worktree("claudette/clean").await;
        write_build_output(&wt_path);

        let outcome = remove_or_reclaim_worktree(repo.path().to_str().unwrap(), &wt_path)
            .await
            .unwrap();

        assert_eq!(outcome, WorktreeRemoval::Removed);
        assert!(!Path::new(&wt_path).exists());
    }

    #[tokio::test]
    async fn dirty_worktree_keeps_work_and_drops_ignored_files() {
        let (repo, _base, wt_path) = repo_with_worktree("claudette/dirty").await;
        write_build_output(&wt_path);
        let wt = Path::new(&wt_path);
        std::fs::write(wt.join("notes.txt"), "untracked work").unwrap();
        std::fs::write(wt.join(".gitignore"), "target/\n# edited\n").unwrap();

        let outcome = remove_or_reclaim_worktree(repo.path().to_str().unwrap(), &wt_path)
            .await
            .unwrap();

        assert_eq!(outcome, WorktreeRemoval::KeptUncommittedWork);
        assert!(!wt.join("target").exists(), "ignored build output stays");
        assert_eq!(
            std::fs::read_to_string(wt.join("notes.txt")).unwrap(),
            "untracked work"
        );
        assert_eq!(
            std::fs::read_to_string(wt.join(".gitignore")).unwrap(),
            "target/\n# edited\n"
        );
    }

    #[tokio::test]
    async fn unregistered_directory_is_never_cleaned() {
        let (repo, base, _wt_path) = repo_with_worktree("claudette/other").await;
        let stray = base.path().join("stray");
        std::fs::create_dir_all(stray.join("target")).unwrap();

        let result =
            remove_or_reclaim_worktree(repo.path().to_str().unwrap(), stray.to_str().unwrap())
                .await;

        assert!(result.is_err());
        assert!(stray.join("target").exists());
    }

    /// The repository still lists the path, but another repository lives
    /// there now. Its ignored files are not ours to delete.
    #[tokio::test]
    async fn stale_registration_over_another_repository_is_never_cleaned() {
        let (repo, _base, wt_path) = repo_with_worktree("claudette/stale").await;
        let wt = Path::new(&wt_path);
        std::fs::remove_file(wt.join(".git")).unwrap();
        run_git(&wt_path, &["init", "-b", "main"]).await.unwrap();
        write_build_output(&wt_path);

        let result = remove_or_reclaim_worktree(repo.path().to_str().unwrap(), &wt_path).await;

        assert!(result.is_err());
        assert!(wt.join("target/debug/big.o").exists());
    }

    #[tokio::test]
    async fn restore_adopts_the_worktree_archive_kept() {
        let (repo, _base, wt_path) = repo_with_worktree("claudette/kept").await;
        let repo_path = repo.path().to_str().unwrap();
        std::fs::write(Path::new(&wt_path).join("notes.txt"), "untracked work").unwrap();
        remove_or_reclaim_worktree(repo_path, &wt_path)
            .await
            .unwrap();

        let restored = restore_worktree(
            repo_path,
            "claudette/kept",
            &wt_path,
            crate::model::CodeTrust::Trusted,
        )
        .await
        .unwrap();

        assert_eq!(restored, wt_path);
        assert_eq!(current_branch(&wt_path).await.unwrap(), "claudette/kept");
        assert!(Path::new(&wt_path).join("notes.txt").exists());
    }

    #[tokio::test]
    async fn restore_does_not_adopt_a_worktree_at_another_path() {
        let (repo, base, _wt_path) = repo_with_worktree("claudette/elsewhere").await;
        let other = base.path().join("other");

        let result = restore_worktree(
            repo.path().to_str().unwrap(),
            "claudette/elsewhere",
            other.to_str().unwrap(),
            crate::model::CodeTrust::Trusted,
        )
        .await;

        assert!(result.is_err(), "branch is checked out in another worktree");
    }
}
