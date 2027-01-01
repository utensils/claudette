//! What in a worktree would be lost with it.
//!
//! `git worktree remove` refuses for modified and untracked files, but its
//! check misses edits to files marked skip-worktree or assume-unchanged,
//! commits made on a detached HEAD, clones in ignored directories, and files
//! in the directory of a submodule that is not checked out. It also refuses
//! every worktree with initialised submodules, whatever is in them, and has
//! to be forced. So this must fail closed: `Ok(None)` means that every
//! checkout in the worktree, at any depth, passed the same checks, and that
//! every submodule's directory is one of those checkouts, empty or missing.
//! Whatever can't be told is unsaved work or an error, never `None`.

use std::path::{Path, PathBuf};

use super::{GitError, git_in, run_git};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Unsaved {
    /// Files with content that is not committed.
    Files,
    /// Commits that could be in no other place.
    Commits,
    /// A repository in a directory git ignores has either, or could not be
    /// checked. Ones that have neither are common: package managers check
    /// dependencies out this way.
    Nested(String),
}

/// A directory with a checkout in it.
struct Checkout {
    dir: String,
    /// The worktree itself: its branches stay in the repository.
    is_worktree: bool,
    /// The ignored repository it is, or is a submodule of.
    nested: Option<String>,
}

/// What removing the worktree at `dir` would lose.
pub(super) async fn unsaved_work(dir: &str) -> Result<Option<Unsaved>, GitError> {
    let mut to_check = vec![Checkout {
        dir: dir.to_string(),
        is_worktree: true,
        nested: None,
    }];
    while let Some(checkout) = to_check.pop() {
        let found = match unsaved_in(&checkout, &mut to_check).await {
            // The rest of the worktree is fine and can be cleaned.
            Err(_) if checkout.nested.is_some() => Some(Unsaved::Files),
            found => found?,
        };
        if let Some(found) = found {
            return Ok(Some(checkout.nested.map_or(found, Unsaved::Nested)));
        }
    }
    Ok(None)
}

/// What `checkout` would lose. The checkouts inside it are added to
/// `to_check`.
async fn unsaved_in(
    checkout: &Checkout,
    to_check: &mut Vec<Checkout>,
) -> Result<Option<Unsaved>, GitError> {
    let dir = &checkout.dir;
    if has_unsaved_files(dir).await? {
        return Ok(Some(Unsaved::Files));
    }
    for path in submodule_paths(dir).await? {
        match submodule_at(dir, &path).await? {
            Submodule::Absent => {}
            Submodule::CheckedOut(dir) => to_check.push(Checkout {
                dir,
                is_worktree: false,
                nested: checkout.nested.clone(),
            }),
            Submodule::Unaccounted => return Ok(Some(Unsaved::Files)),
        }
    }
    let own_commits = if checkout.is_worktree {
        has_loose_commits(dir).await?
    } else {
        let git_dir = run_git(dir, &["rev-parse", "--absolute-git-dir"]).await?;
        has_unsaved_commits(&git_dir).await?
    };
    if own_commits {
        return Ok(Some(Unsaved::Commits));
    }
    // Also the repositories of submodules that are not checked out any more.
    let modules = modules_dir(dir).await?;
    let mut git_dirs = Vec::new();
    if modules.is_dir() {
        find_git_dirs(&modules, &mut git_dirs).map_err(io_error)?;
    }
    for git_dir in &git_dirs {
        if has_unsaved_commits(git_dir).await? {
            return Ok(Some(Unsaved::Commits));
        }
    }
    for path in repositories_in_ignored(dir).await? {
        to_check.push(Checkout {
            dir: path.clone(),
            is_worktree: false,
            nested: Some(path),
        });
    }
    Ok(None)
}

/// Whether the worktree's HEAD has commits that no branch, tag or remote has.
/// Branches outlive the worktree, so only a detached HEAD can hold the last
/// reference to one. No HEAD commit yet: nothing to lose.
async fn has_loose_commits(dir: &str) -> Result<bool, GitError> {
    let head = run_git(dir, &["rev-parse", "--verify", "--quiet", "HEAD"]).await;
    if head.is_err() {
        return Ok(false);
    }
    let args = ["rev-list", "--max-count=1", "HEAD", "--not"];
    let kept = ["--branches", "--tags", "--remotes"];
    Ok(!run_git(dir, &[&args[..], &kept].concat()).await?.is_empty())
}

/// Where the index of the checkout at `dir` has submodules, initialised or not.
async fn submodule_paths(dir: &str) -> Result<Vec<String>, GitError> {
    let entries = run_git(dir, &["ls-files", "-s", "-z"]).await?;
    let gitlink = |entry: &str| {
        let (info, path) = entry.split_once('\t')?;
        info.starts_with("160000 ").then(|| path.to_string())
    };
    Ok(entries.split('\0').filter_map(gitlink).collect())
}

enum Submodule {
    /// Nothing is there, or an empty directory.
    Absent,
    CheckedOut(String),
    /// Something else, which `git status` may say nothing about.
    Unaccounted,
}

/// What is where the checkout at `dir` has a submodule.
async fn submodule_at(dir: &str, path: &str) -> Result<Submodule, GitError> {
    // The name isn't UTF-8 and can't be looked up.
    if path.contains('\u{FFFD}') {
        return Ok(Submodule::Unaccounted);
    }
    let expected = Path::new(dir).canonicalize().map_err(io_error)?.join(path);
    match expected.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Submodule::Absent),
        Err(e) => return Err(io_error(e)),
        Ok(found) if !found.is_dir() => return Ok(Submodule::Unaccounted),
        Ok(_) => {}
    }
    let mut entries = std::fs::read_dir(&expected).map_err(io_error)?;
    if entries.next().is_none() {
        return Ok(Submodule::Absent);
    }
    // Reached through a symlink, it is somewhere else.
    let is_expected = |p: &Path| p.canonicalize().is_ok_and(|p| p == expected);
    let inner = Path::new(dir).join(path).to_string_lossy().into_owned();
    if !is_expected(&expected) {
        return Ok(Submodule::Unaccounted);
    }
    // Without a repository of its own, git answers for the one around it.
    let top = run_git(&inner, &["rev-parse", "--show-toplevel"]).await?;
    Ok(if is_expected(Path::new(&top)) {
        Submodule::CheckedOut(inner)
    } else {
        Submodule::Unaccounted
    })
}

async fn repositories_in_ignored(dir: &str) -> Result<Vec<String>, GitError> {
    let output = git_in(dir)
        .await?
        .args(["-c", "core.quotePath=false", "clean", "-ndX"])
        // The message is translated.
        .env("LC_ALL", "C")
        .env_remove("LANGUAGE")
        .output()
        .await
        .map_err(GitError::from_spawn_io)?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(GitError::CommandFailed(stderr));
    }
    // An odd name is printed in quotes, so it is not found, and kept.
    Ok(String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| line.strip_prefix("Would skip repository "))
        .map(|path| Path::new(dir).join(path).to_string_lossy().into_owned())
        .collect())
}

/// Whether the repository in `git_dir`, which goes with the worktree, has
/// commits its remotes don't: its branches and stashes go too.
async fn has_unsaved_commits(git_dir: &str) -> Result<bool, GitError> {
    // Its configured work tree may be gone (another branch is checked out),
    // and git then refuses to start.
    let here = ["--git-dir=.", "--work-tree=."];
    let run = |args: &[&str]| {
        let args: Vec<String> = here.iter().chain(args).map(|a| a.to_string()).collect();
        async move {
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            run_git(git_dir, &args).await
        }
    };
    // A worktree of it that lies elsewhere would lose its repository, and may
    // have the only reference to a commit.
    match std::fs::read_dir(Path::new(git_dir).join("worktrees")) {
        Ok(mut worktrees) => {
            if worktrees.next().is_some() {
                return Ok(true);
            }
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(io_error(e)),
    }
    let head = run(&["rev-parse", "--verify", "--quiet", "HEAD"]).await;
    let mut remotes = Vec::new();
    for name in run(&["remote"]).await?.lines() {
        // Fails for a remote without a URL.
        if let Ok(url) = run(&["remote", "get-url", name]).await {
            remotes.push(comparable_url(&url));
        }
    }
    // A shallow submodule's commit is fetched by its id, so no
    // remote-tracking branch has it. This file says where it came from.
    let fetched = std::fs::read_to_string(Path::new(git_dir).join("FETCH_HEAD"));
    let fetched = fetched_from(&fetched.unwrap_or_default(), &remotes);
    let mut args = vec!["rev-list", "--max-count=1", "--ignore-missing"];
    args.extend(head.iter().map(String::as_str));
    args.extend(["--branches", "--glob=refs/stas[h]"]);
    args.extend(["--not", "--remotes", "--tags"]);
    args.extend(fetched.iter().map(String::as_str));
    Ok(!run(&args).await?.is_empty())
}

/// The commits in a FETCH_HEAD that came from one of `remotes`. Its lines are
/// `<id>\t[not-for-merge]\t[<what> of ]<url>`. A fetch from anywhere else,
/// this repository itself included, proves nothing.
fn fetched_from(fetch_head: &str, remotes: &[String]) -> Vec<String> {
    let commit = |line: &str| {
        let (id, rest) = line.split_once('\t')?;
        let (_, from) = rest.split_once('\t')?;
        let url = from.rsplit_once(" of ").map_or(from, |(_, url)| url);
        let is_id = id.len() >= 40 && id.bytes().all(|b| b.is_ascii_hexdigit());
        (is_id && remotes.contains(&comparable_url(url))).then(|| id.to_string())
    };
    fetch_head.lines().filter_map(commit).collect()
}

/// A URL as FETCH_HEAD has it: without the user and a last `/` or `.git`.
fn comparable_url(url: &str) -> String {
    let (scheme, rest) = match url.split_once("://") {
        Some((scheme, rest)) => (format!("{scheme}://"), rest),
        None => (String::new(), url),
    };
    let host = rest.split('/').next().unwrap_or_default();
    let rest = host.rfind('@').map_or(rest, |at| &rest[at + 1..]);
    let rest = rest.trim_end_matches('/');
    let rest = rest.strip_suffix(".git").unwrap_or(rest);
    format!("{scheme}{}", rest.trim_end_matches('/'))
}

/// Whether git keeps repositories of submodules for this worktree. If it
/// can't be said, no: git then refuses the worktree itself.
pub(super) async fn has_submodules(dir: &str) -> bool {
    matches!(modules_dir(dir).await, Ok(modules) if modules.is_dir())
}

fn io_error(e: std::io::Error) -> GitError {
    GitError::CommandFailed(e.to_string())
}

async fn has_unsaved_files(dir: &str) -> Result<bool, GitError> {
    // Both options override settings that make git call a worktree clean.
    let status = [
        "status",
        "--porcelain",
        "--untracked-files=normal",
        "--ignore-submodules=none",
    ];
    Ok(!run_git(dir, &status).await?.is_empty() || has_hidden_edits(dir).await?)
}

/// Whether a file git was told not to look at (`git update-index
/// --skip-worktree` or `--assume-unchanged`) differs from the index. Files a
/// sparse checkout left out are marked the same way, but are not on disk.
async fn has_hidden_edits(dir: &str) -> Result<bool, GitError> {
    let files = run_git(dir, &["ls-files", "-v", "-z"]).await?;
    let hidden: Vec<&str> = files
        .split('\0')
        .filter_map(|entry| entry.split_once(' '))
        .filter(|(tag, _)| *tag == "S" || tag.starts_with(|c: char| c.is_ascii_lowercase()))
        .map(|(_, path)| path)
        // A name that isn't UTF-8 can't be looked up: taken as present.
        .filter(|path| {
            path.contains('\u{FFFD}') || Path::new(dir).join(path).symlink_metadata().is_ok()
        })
        .collect();
    if hidden.is_empty() {
        return Ok(false);
    }
    if hidden.iter().any(|path| path.contains('\u{FFFD}')) {
        return Ok(true);
    }
    // Ask again with an index that doesn't have the marks.
    let scratch = tempfile::tempdir().map_err(io_error)?;
    let index = scratch.path().join("index");
    let real = run_git(dir, &["rev-parse", "--git-path", "index"]).await?;
    std::fs::copy(Path::new(dir).join(real), &index).map_err(io_error)?;
    let paths = hidden.join("\0");
    // One mark per run: git ignores the second.
    for unmark in ["--no-skip-worktree", "--no-assume-unchanged"] {
        let args = ["update-index", "-z", unmark, "--stdin"];
        with_index(dir, &index, &args, &paths).await?;
    }
    let status = ["status", "--porcelain", "--untracked-files=no"];
    Ok(!with_index(dir, &index, &status, "").await?.is_empty())
}

/// Run git with another index file and `input` on stdin.
async fn with_index(
    dir: &str,
    index: &Path,
    args: &[&str],
    input: &str,
) -> Result<String, GitError> {
    use std::process::Stdio;
    use tokio::io::AsyncWriteExt;

    let mut child = git_in(dir)
        .await?
        .args(args)
        .env("GIT_INDEX_FILE", index)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(GitError::from_spawn_io)?;
    let mut stdin = child.stdin.take().expect("stdin is piped");
    let write = async move {
        // Git may stop reading early; its exit status then says why.
        let _ = stdin.write_all(input.as_bytes()).await;
    };
    let (output, ()) = tokio::join!(child.wait_with_output(), write);
    let output = output.map_err(|e| GitError::CommandFailed(e.to_string()))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(GitError::CommandFailed(stderr));
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

async fn modules_dir(dir: &str) -> Result<PathBuf, GitError> {
    let path = run_git(dir, &["rev-parse", "--git-path", "modules"]).await?;
    Ok(Path::new(dir).join(path))
}

/// The repositories under a `modules` directory. A submodule's name may have
/// slashes, and its own submodules are in its `modules`.
fn find_git_dirs(dir: &Path, found: &mut Vec<String>) -> std::io::Result<()> {
    if dir.join("HEAD").is_file() && dir.join("objects").is_dir() {
        found.push(dir.to_string_lossy().into_owned());
        let nested = dir.join("modules");
        return if nested.is_dir() {
            find_git_dirs(&nested, found)
        } else {
            Ok(())
        };
    }
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        if !entry.file_type()?.is_dir() {
            let at = entry.path().display().to_string();
            return Err(std::io::Error::other(format!("not a repository: {at}")));
        }
        find_git_dirs(&entry.path(), found)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "worktree_unsaved_tests.rs"]
mod tests;
