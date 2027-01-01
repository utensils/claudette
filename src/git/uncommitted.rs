//! Whether a worktree has changes nobody committed.

use std::time::Duration;

use super::{GitError, git_in};

/// Long enough for a big repository, and short enough for somebody who waits.
const LIMIT: Duration = Duration::from_secs(60);

/// Whether anything in the worktree at `path` is changed, staged or new.
/// Files git ignores do not count. Says so whatever the person's own settings
/// hide from `git status`.
pub async fn has_uncommitted_changes(path: &str) -> Result<bool, GitError> {
    let mut status = git_in(path).await?;
    status
        .args(["--no-optional-locks", "status", "--porcelain=v1", "-z"])
        .args(["--untracked-files=normal", "--ignore-submodules=none"])
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    let output = match tokio::time::timeout(LIMIT, status.output()).await {
        Ok(output) => output.map_err(GitError::from_spawn_io)?,
        Err(_) => return Err(GitError::CommandFailed("git status took too long".into())),
    };
    if !output.status.success() {
        let said = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(GitError::CommandFailed(said));
    }
    Ok(!output.stdout.is_empty())
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use super::*;

    fn git(dir: &Path, args: &[&str]) {
        let done = crate::process::std_command("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(["-c", "commit.gpgsign=false", "-c", "core.hooksPath=.none"])
            .args(["-c", "protocol.file.allow=always"])
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(done.status.success(), "{args:?}: {done:?}");
    }

    async fn changed(dir: &Path) -> bool {
        has_uncommitted_changes(dir.to_str().unwrap())
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn a_repository_without_commits_has_what_is_in_it() {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init"]);
        assert!(!changed(dir.path()).await);
        std::fs::write(dir.path().join("new"), "x").unwrap();
        assert!(changed(dir.path()).await);
    }

    #[tokio::test]
    async fn settings_that_hide_changes_hide_none() {
        let dir = tempfile::tempdir().unwrap();
        let (library, main) = (dir.path().join("library"), dir.path().join("main"));
        for repo in [&library, &main] {
            std::fs::create_dir(repo).unwrap();
            git(repo, &["init"]);
            std::fs::write(repo.join("a"), "x").unwrap();
            git(repo, &["add", "."]);
            git(repo, &["commit", "-m", "a"]);
        }
        let from = library.to_str().unwrap();
        git(&main, &["submodule", "add", from, "inner"]);
        git(&main, &["commit", "-m", "inner"]);
        git(&main, &["config", "status.showUntrackedFiles", "no"]);
        git(&main, &["config", "diff.ignoreSubmodules", "all"]);
        git(&main, &["config", "submodule.inner.ignore", "all"]);
        assert!(!changed(&main).await);

        std::fs::write(main.join("new"), "x").unwrap();
        assert!(changed(&main).await, "an untracked file");
        std::fs::remove_file(main.join("new")).unwrap();
        std::fs::write(main.join("inner/a"), "y").unwrap();
        assert!(changed(&main).await, "an edit in a submodule");
    }

    #[tokio::test]
    async fn outside_a_repository_nobody_can_say() {
        let dir = tempfile::tempdir().unwrap();
        let found = has_uncommitted_changes(dir.path().to_str().unwrap()).await;
        assert!(found.is_err());
    }
}
