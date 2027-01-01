//! What is changed in the files git tracks, to tell whether a command changed
//! any.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{GitError, git_in};

const LIMIT: Duration = Duration::from_secs(60);
/// The mode git gives a submodule.
const SUBMODULE: &str = "160000";

/// Every tracked file that differs from a commit: its mode and what is in it.
/// Saved with a workflow's command.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackedChanges(BTreeMap<String, String>);

impl TrackedChanges {
    /// The files that are not in both the same.
    ///
    /// With `moved`, the two are about different commits. Then a file that is
    /// no longer changed was most likely committed, and only those that are
    /// changed now count.
    pub fn changed_since(&self, before: &Self, moved: bool) -> Vec<String> {
        let gone = before
            .0
            .keys()
            .filter(|path| !moved && !self.0.contains_key(*path));
        let other = self
            .0
            .iter()
            .filter(|(path, is)| before.0.get(*path) != Some(is));
        let mut paths: Vec<_> = other.map(|(path, _)| path).chain(gone).cloned().collect();
        paths.sort_unstable();
        paths
    }
}

/// How the tracked files in the worktree at `path` differ from `commit`.
/// New files that were not added do not count, also in a submodule, and neither
/// does a file that was written again with the same text.
pub async fn tracked_changes(path: &str, commit: &str) -> Result<TrackedChanges, GitError> {
    let mut diff = git_in(path).await?;
    diff.args(["--no-optional-locks", "-c", "diff.autoRefreshIndex=true"])
        .args(["diff", "--raw", "-z", "--abbrev=40", "--no-renames"])
        .args(["--no-ext-diff", "--ignore-submodules=untracked", commit])
        .arg("--")
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    let output = match tokio::time::timeout(LIMIT, diff.output()).await {
        Ok(output) => output.map_err(GitError::from_spawn_io)?,
        Err(_) => return Err(GitError::CommandFailed("git diff took too long".into())),
    };
    if !output.status.success() {
        let said = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(GitError::CommandFailed(said));
    }
    let root = PathBuf::from(path);
    let read = tokio::task::spawn_blocking(move || read(&root, &output.stdout));
    let (mut changes, submodules) = read
        .await
        .map_err(|e| GitError::CommandFailed(e.to_string()))?;
    for (name, folder) in submodules {
        changes.insert(name, in_submodule(&folder).await?);
    }
    Ok(TrackedChanges(changes))
}

/// The commit a submodule is at, and what is changed in there.
async fn in_submodule(folder: &Path) -> Result<String, GitError> {
    // Without it, git would answer for the repository around the folder.
    let Some(path) = folder.to_str().filter(|_| folder.join(".git").exists()) else {
        return Ok("submodule".into());
    };
    let head = super::head_commit(path).await?;
    let changes = Box::pin(tracked_changes(path, &head)).await?;
    Ok(format!("submodule {head} {:?}", changes.0))
}

/// The branch that is checked out, or `None` when none is.
pub async fn checked_out_branch(path: &str) -> Result<Option<String>, GitError> {
    let full = super::run_git(path, &["rev-parse", "--symbolic-full-name", "HEAD"]).await?;
    Ok(full.trim().strip_prefix("refs/heads/").map(String::from))
}

/// `:mode mode sha sha status NUL path NUL`, again and again. Submodules are
/// returned as their folders.
fn read(root: &Path, raw: &[u8]) -> (BTreeMap<String, String>, Vec<(String, PathBuf)>) {
    let mut fields = raw.split(|b| *b == 0);
    let (mut changes, mut submodules) = (BTreeMap::new(), Vec::new());
    while let (Some(how), Some(path)) = (fields.next(), fields.next()) {
        // Git prints paths from the root of the worktree, which `root` is.
        let file = root.join(as_path(path));
        let name = String::from_utf8_lossy(path).into_owned();
        let how = String::from_utf8_lossy(how);
        let mode = how.split(' ').nth(1).unwrap_or_default();
        if mode == SUBMODULE {
            submodules.push((name, file));
        } else {
            changes.insert(
                name,
                format!("{mode} {}", digest(&file).unwrap_or_default()),
            );
        }
    }
    (changes, submodules)
}

#[cfg(unix)]
fn as_path(bytes: &[u8]) -> PathBuf {
    use std::os::unix::ffi::OsStrExt;
    std::ffi::OsStr::from_bytes(bytes).into()
}

#[cfg(not(unix))]
fn as_path(bytes: &[u8]) -> PathBuf {
    String::from_utf8_lossy(bytes).into_owned().into()
}

/// Git does not say what is in a file that nobody added. `None` for one that
/// is gone, and for what is no file.
fn digest(file: &Path) -> Option<String> {
    let meta = std::fs::symlink_metadata(file).ok()?;
    let mut hash = Sha256::new();
    if meta.is_symlink() {
        let to = std::fs::read_link(file).ok()?;
        hash.update(to.as_os_str().as_encoded_bytes());
    } else if meta.is_file() {
        std::io::copy(&mut std::fs::File::open(file).ok()?, &mut hash).ok()?;
    } else {
        return None;
    }
    Some(format!("{:x}", hash.finalize()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn git(dir: &Path, args: &[&str]) {
        let done = crate::process::std_command("git")
            .args(["-c", "user.name=a", "-c", "user.email=a@example.com"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(dir)
            .output()
            .unwrap();
        assert!(done.status.success(), "{done:?}");
    }

    #[tokio::test]
    async fn only_what_changed_in_between_is_named() {
        let dir = tempfile::tempdir().unwrap();
        let (root, path) = (dir.path(), dir.path().to_str().unwrap());
        let write = |name: &str, text: &str| std::fs::write(root.join(name), text).unwrap();
        git(root, &["init", "-b", "main"]);
        for name in ["same", "dirty", "other", "gone"] {
            write(name, "one\n");
        }
        git(root, &["add", "."]);
        git(root, &["commit", "-m", "base"]);
        write("dirty", "two\n");
        let read = || async { tracked_changes(path, "HEAD").await.unwrap() };
        let before = read().await;
        assert_eq!(before.changed_since(&before, false), [""; 0]);

        // The same text again, a new file, and nothing else.
        write("same", "one\n");
        write("dirty", "two\n");
        write("new", "x");
        assert_eq!(read().await.changed_since(&before, false), [""; 0]);

        write("dirty", "six\n");
        write("other", "two\n");
        std::fs::remove_file(root.join("gone")).unwrap();
        let changed = read().await.changed_since(&before, false);
        assert_eq!(changed, ["dirty", "gone", "other"]);
        // Also when a dirty file is clean again.
        write("dirty", "one\n");
        write("other", "one\n");
        write("gone", "one\n");
        assert_eq!(read().await.changed_since(&before, false), ["dirty"]);

        assert!(tracked_changes(path, "nothing").await.is_err());
    }
    /// Somebody's commit in between takes the files it has with it.
    #[tokio::test]
    async fn after_a_commit_only_what_is_still_changed_counts() {
        let dir = tempfile::tempdir().unwrap();
        let (root, path) = (dir.path(), dir.path().to_str().unwrap());
        let write = |name: &str, text: &str| std::fs::write(root.join(name), text).unwrap();
        git(root, &["init", "-b", "main"]);
        for name in ["kept", "committed", "formatted"] {
            write(name, "one\n");
        }
        git(root, &["add", "."]);
        git(root, &["commit", "-m", "base"]);
        write("kept", "two\n");
        write("committed", "two\n");
        let before = tracked_changes(path, "HEAD").await.unwrap();
        git(root, &["commit", "-m", "theirs", "committed"]);
        write("formatted", "two\n");
        let now = tracked_changes(path, "HEAD").await.unwrap();
        assert_eq!(now.changed_since(&before, true), ["formatted"]);
    }

    #[tokio::test]
    async fn a_submodule_is_changed_by_its_tracked_files_only() {
        let dir = tempfile::tempdir().unwrap();
        let (inner, outer) = (dir.path().join("inner"), dir.path().join("outer"));
        for root in [&inner, &outer] {
            std::fs::create_dir(root).unwrap();
            git(root, &["init", "-b", "main"]);
            std::fs::write(root.join("file"), "one\n").unwrap();
            git(root, &["add", "."]);
            git(root, &["commit", "-m", "base"]);
        }
        let from = inner.to_str().unwrap();
        let add = ["-c", "protocol.file.allow=always", "submodule", "add"];
        git(&outer, &[&add[..], &[from, "sub"]].concat());
        git(&outer, &["commit", "-m", "a submodule"]);
        let path = outer.to_str().unwrap();
        let read = || async { tracked_changes(path, "HEAD").await.unwrap() };
        let clean = read().await;

        std::fs::write(outer.join("sub/new"), "x").unwrap();
        assert_eq!(read().await, clean);
        std::fs::write(outer.join("sub/file"), "two\n").unwrap();
        let dirty = read().await;
        assert_eq!(dirty.changed_since(&clean, false), ["sub"]);
        // Also when it was changed before.
        std::fs::write(outer.join("sub/file"), "six\n").unwrap();
        assert_eq!(read().await.changed_since(&dirty, false), ["sub"]);
    }

    #[tokio::test]
    async fn a_detached_head_is_on_no_branch() {
        let dir = tempfile::tempdir().unwrap();
        let (root, path) = (dir.path(), dir.path().to_str().unwrap());
        git(root, &["init", "-b", "feat/one"]);
        git(root, &["commit", "--allow-empty", "-m", "base"]);
        let branch = checked_out_branch(path).await.unwrap();
        assert_eq!(branch.as_deref(), Some("feat/one"));
        git(root, &["checkout", "--detach"]);
        assert_eq!(checked_out_branch(path).await.unwrap(), None);
    }
}
