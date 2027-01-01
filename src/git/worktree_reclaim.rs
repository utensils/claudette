//! Archiving a worktree that still holds work found nowhere else.
//!
//! Archive must not destroy that work, and must not leave tens of gigabytes
//! of build output behind either, so it keeps the directory, deletes only
//! what git ignores (`target/`, `node_modules`, ...), and restore later picks
//! the same directory up again. What counts as such work is decided in
//! `worktree_unsaved`: `git worktree remove` alone misses some of it.

use std::path::Path;

use super::worktree_unsaved::{Unsaved, has_submodules, unsaved_work};
use super::{GitError, list_worktrees, remove_worktree, run_git};
use crate::path::canon_or_raw;

/// Why a worktree was not removed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeptWhy {
    /// Modified or untracked files.
    UncommittedFiles,
    /// Commits that would, or for a submodule might, go with it.
    UnsavedCommits,
    /// This other worktree, or clone with unsaved work, lies inside it.
    NestedWorktree(String),
    /// It could not be checked, is not a worktree of the repository (any
    /// more), or git would not remove it (it is locked, say). Nothing in it
    /// was touched.
    NotRemoved(String),
}

/// What [`remove_or_reclaim_worktree`] did with the worktree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorktreeRemoval {
    /// The worktree directory is gone.
    Removed,
    /// The directory is still there and still a worktree. Unless it is
    /// [`KeptWhy::NotRemoved`], its git-ignored files were deleted.
    Kept(KeptWhy),
    /// This removal unregistered the worktree, after it was found to hold
    /// nothing unsaved, and then could not delete all of it. Nothing can
    /// reopen what is left.
    Leftover(String),
}

/// Remove a worktree, unless it holds work found nowhere else: then delete
/// the git-ignored files inside it and keep everything else.
///
/// Nothing is cleaned in a directory that is not a worktree this repository
/// has registered: `git clean` run there would act on whatever repository
/// encloses it.
pub async fn remove_or_reclaim_worktree(repo_path: &str, worktree_path: &str) -> WorktreeRemoval {
    let path = Path::new(worktree_path);
    if !holds_files(path) {
        // Nothing to lose; this only drops git's own record, if it can.
        let _ = remove_worktree(repo_path, worktree_path, false).await;
        return WorktreeRemoval::Removed;
    }
    let not_removed = |e: GitError| WorktreeRemoval::Kept(KeptWhy::NotRemoved(e.to_string()));
    match is_listed(repo_path, worktree_path).await {
        Ok(true) => {}
        // Unregistered before: pruned while its disk was away, or the
        // repository was cloned anew. Git can't say what is in it.
        Ok(false) => {
            return WorktreeRemoval::Kept(KeptWhy::NotRemoved(
                "the repository does not list it as a worktree".to_string(),
            ));
        }
        Err(e) => return not_removed(e),
    }
    if !is_this_repositorys_worktree(repo_path, worktree_path).await {
        return WorktreeRemoval::Kept(KeptWhy::NotRemoved(
            "git inside it does not report this repository's worktree".to_string(),
        ));
    }
    let why = match unsaved_work(worktree_path).await {
        Ok(Some(Unsaved::Files)) => Some(KeptWhy::UncommittedFiles),
        Ok(Some(Unsaved::Commits)) => Some(KeptWhy::UnsavedCommits),
        Ok(Some(Unsaved::Nested(path))) => Some(KeptWhy::NestedWorktree(path)),
        Ok(None) => match nested_worktree(repo_path, worktree_path).await {
            Ok(nested) => nested.map(KeptWhy::NestedWorktree),
            Err(e) => return not_removed(e),
        },
        Err(e) => return not_removed(e),
    };
    if let Some(why) = why {
        // -X: only files git ignores. -d: whole ignored directories, without
        // the repositories and worktrees in them (that takes a second -f).
        if let Err(e) = run_git(worktree_path, &["clean", "-fdX"]).await {
            tracing::warn!(target: "claudette::git", worktree = %worktree_path, error = %e, "could not delete all ignored files of a kept worktree");
        }
        return WorktreeRemoval::Kept(why);
    }
    // Git refuses any worktree with initialised submodules, clean or not.
    // Getting here means that all of them, at any depth, were accounted for
    // (`worktree_unsaved` fails closed), so it is forced. A single --force
    // still leaves a locked worktree alone.
    let force = has_submodules(worktree_path).await;
    let Err(refusal) = remove_worktree(repo_path, worktree_path, force).await else {
        return WorktreeRemoval::Removed;
    };
    if !holds_files(path) {
        return WorktreeRemoval::Removed;
    }
    match is_listed(repo_path, worktree_path).await {
        Ok(false) => WorktreeRemoval::Leftover(refusal.to_string()),
        Ok(true) | Err(_) => not_removed(refusal),
    }
}

/// Whether the repository lists `worktree_path` as a worktree.
async fn is_listed(repo_path: &str, worktree_path: &str) -> Result<bool, GitError> {
    let wanted = canon_or_raw(worktree_path);
    let listed = list_worktrees(repo_path).await?;
    Ok(listed.iter().any(|w| canon_or_raw(&w.path) == wanted))
}

/// Another worktree of this repository inside `worktree_path`, in an ignored
/// directory say, where git's own checks don't look.
async fn nested_worktree(repo_path: &str, worktree_path: &str) -> Result<Option<String>, GitError> {
    let outer = canon_or_raw(worktree_path);
    let nested = |w: &super::WorktreeInfo| {
        let path = canon_or_raw(&w.path);
        path != outer && Path::new(&path).starts_with(&outer) && holds_files(Path::new(&path))
    };
    let listed = list_worktrees(repo_path).await?;
    Ok(listed.into_iter().find(nested).map(|w| w.path))
}

/// The error of a failed `git worktree add` without git's progress line
/// ("Preparing worktree (...)"), which comes first and hides the cause where
/// only the start of a message is shown.
pub(super) fn cause_only(error: GitError) -> GitError {
    let GitError::CommandFailed(text) = error else {
        return error;
    };
    let cause: Vec<&str> = text
        .lines()
        .filter(|line| !line.starts_with("Preparing worktree"))
        .collect();
    if cause.is_empty() {
        return GitError::CommandFailed(text);
    }
    GitError::CommandFailed(cause.join("\n"))
}

/// Whether anything is at `path`. An empty directory is nothing: git makes a
/// worktree in one.
pub fn holds_files(path: &Path) -> bool {
    match std::fs::read_dir(path) {
        Ok(mut entries) => entries.next().is_some(),
        Err(_) => path.exists(),
    }
}

/// What is at the path a restore wanted.
pub enum Survivor {
    /// Nothing, or an empty directory.
    None,
    /// This repository's worktree on the workspace's branch (its canonical
    /// path).
    Ours(String),
    /// Something that must not be taken over, and why.
    NotOurs(String),
    /// Something the repository does not list as a worktree: in the way, but
    /// nobody's.
    Stray(String),
}

/// Whether `expected` holds a worktree that survived the archive. The path
/// alone proves nothing: the repository must list it as one of its
/// worktrees on `branch`, and git run inside it must agree (the same main
/// worktree, the same branch).
pub async fn surviving_worktree(repo_path: &str, expected: &Path, branch: &str) -> Survivor {
    if !holds_files(expected) {
        return Survivor::None;
    }
    let shown = expected.display();
    let Ok(canonical) = expected.canonicalize() else {
        return Survivor::NotOurs(format!("{shown} is in the way and cannot be read"));
    };
    let listed = match list_worktrees(repo_path).await {
        Ok(list) => list,
        Err(e) => {
            return Survivor::NotOurs(format!("the repository's worktrees are unreadable: {e}"));
        }
    };
    let is_canonical = |w: &super::WorktreeInfo| {
        Path::new(&w.path)
            .canonicalize()
            .is_ok_and(|p| p == canonical)
    };
    if listed.first().is_some_and(is_canonical) {
        return Survivor::NotOurs(format!("{shown} is the repository's main checkout"));
    }
    let Some(entry) = listed.iter().find(|w| is_canonical(w)) else {
        return Survivor::Stray(format!(
            "{shown} is in the way and is not a worktree of this repository"
        ));
    };
    match entry.branch.as_deref() {
        Some(on) if on == branch => {}
        Some(on) => {
            return Survivor::NotOurs(format!(
                "the worktree left at {shown} is on `{on}`, not `{branch}`. Check out `{branch}` \
                 in it first, then restore again"
            ));
        }
        None if is_rebasing(expected).await => {
            return Survivor::NotOurs(format!(
                "the worktree left at {shown} is in the middle of a rebase, so `{branch}` is not \
                 checked out in it. Finish the rebase there (`git rebase --continue`) or undo it \
                 (`git rebase --abort`), then restore again"
            ));
        }
        None => {
            return Survivor::NotOurs(format!(
                "the worktree left at {shown} is on a detached HEAD, not `{branch}`. Check out \
                 `{branch}` in it first (put commits you made there on a branch before that), \
                 then restore again"
            ));
        }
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

async fn is_rebasing(worktree: &Path) -> bool {
    let dir = worktree.to_string_lossy();
    for state in ["rebase-merge", "rebase-apply"] {
        if let Ok(path) = run_git(&dir, &["rev-parse", "--git-path", state]).await
            && worktree.join(path).is_dir()
        {
            return true;
        }
    }
    false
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

        let outcome = remove_or_reclaim_worktree(repo.path().to_str().unwrap(), &wt_path).await;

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

        let outcome = remove_or_reclaim_worktree(repo.path().to_str().unwrap(), &wt_path).await;

        assert_eq!(outcome, WorktreeRemoval::Kept(KeptWhy::UncommittedFiles));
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

        assert!(
            matches!(result, WorktreeRemoval::Kept(KeptWhy::NotRemoved(_))),
            "{result:?}"
        );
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

        assert!(
            matches!(result, WorktreeRemoval::Kept(KeptWhy::NotRemoved(_))),
            "{result:?}"
        );
        assert!(wt.join("target/debug/big.o").exists());
    }

    /// With this setting git calls a worktree with untracked files clean.
    #[tokio::test]
    async fn untracked_files_are_kept_when_git_status_hides_them() {
        let (repo, _base, wt_path) = repo_with_worktree("claudette/hidden").await;
        let repo_path = repo.path().to_str().unwrap();
        run_git(repo_path, &["config", "status.showUntrackedFiles", "no"])
            .await
            .unwrap();
        let notes = Path::new(&wt_path).join("notes.txt");
        std::fs::write(&notes, "untracked work").unwrap();

        let outcome = remove_or_reclaim_worktree(repo_path, &wt_path).await;

        assert_eq!(outcome, WorktreeRemoval::Kept(KeptWhy::UncommittedFiles));
        assert_eq!(std::fs::read_to_string(&notes).unwrap(), "untracked work");
    }

    /// The refusal names the cause and leaves the files and git's own record
    /// of the worktree as they were.
    #[tokio::test]
    async fn restore_refuses_a_kept_worktree_on_another_branch_and_changes_nothing() {
        let (repo, _base, wt_path) = repo_with_worktree("claudette/moved").await;
        let repo_path = repo.path().to_str().unwrap();
        let wt = Path::new(&wt_path);
        std::fs::write(wt.join("notes.txt"), "untracked work").unwrap();
        run_git(&wt_path, &["checkout", "-b", "mine"])
            .await
            .unwrap();
        let before = run_git(repo_path, &["worktree", "list", "--porcelain"])
            .await
            .unwrap();

        for trust in [
            crate::model::CodeTrust::Trusted,
            crate::model::CodeTrust::Untrusted,
        ] {
            let error = restore_worktree(repo_path, "claudette/moved", &wt_path, trust)
                .await
                .unwrap_err()
                .to_string();
            assert!(error.contains(&wt_path), "{error}");
            assert!(
                error.contains("is on `mine`, not `claudette/moved`"),
                "{error}"
            );
        }

        assert_eq!(current_branch(&wt_path).await.unwrap(), "mine");
        assert!(wt.join("notes.txt").exists());
        assert!(crate::code_trust::trust_at(wt).is_trusted());
        let after = run_git(repo_path, &["worktree", "list", "--porcelain"])
            .await
            .unwrap();
        assert_eq!(before, after);
    }

    /// A worktree whose `.git` file is gone can still be repaired, unless a
    /// prune drops its registration.
    #[tokio::test]
    async fn restore_does_not_unregister_a_broken_worktree() {
        let (repo, _base, wt_path) = repo_with_worktree("claudette/broken").await;
        let repo_path = repo.path().to_str().unwrap();
        std::fs::remove_file(Path::new(&wt_path).join(".git")).unwrap();

        let result = restore_worktree(
            repo_path,
            "claudette/broken",
            &wt_path,
            crate::model::CodeTrust::Trusted,
        )
        .await;

        assert!(result.is_err());
        let listed = run_git(repo_path, &["worktree", "list", "--porcelain"])
            .await
            .unwrap();
        assert!(listed.contains("refs/heads/claudette/broken"), "{listed}");
    }

    #[tokio::test]
    async fn a_failed_restore_starts_with_the_cause() {
        let (repo, base, _wt_path) = repo_with_worktree("claudette/twice").await;
        let error = restore_worktree(
            repo.path().to_str().unwrap(),
            "claudette/twice",
            base.path().join("other").to_str().unwrap(),
            crate::model::CodeTrust::Trusted,
        )
        .await
        .unwrap_err()
        .to_string();
        assert!(!error.contains("Preparing worktree"), "{error}");
        assert!(error.contains("claudette/twice"), "{error}");
    }

    #[tokio::test]
    async fn restore_adopts_the_worktree_archive_kept() {
        let (repo, _base, wt_path) = repo_with_worktree("claudette/kept").await;
        let repo_path = repo.path().to_str().unwrap();
        std::fs::write(Path::new(&wt_path).join("notes.txt"), "untracked work").unwrap();
        remove_or_reclaim_worktree(repo_path, &wt_path).await;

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
