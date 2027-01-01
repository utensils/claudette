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
