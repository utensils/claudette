use serde::Serialize;
use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::model::CodeTrust;

/// Resolve the `git` binary once and reuse the absolute path for every
/// subsequent call. Caching matters because git is invoked dozens of times
/// per user action (status / log / diff / branch / worktree / etc.) — doing
/// the PATH walk each time would dominate the cost on Windows where the
/// registry-backed PATH lookup is heavier than Unix.
///
/// Kept sync on purpose: the work is a handful of `Path::is_file` probes
/// plus one Windows registry read, all sub-millisecond, so `spawn_blocking`
/// would be more overhead than the operation itself.
///
/// The cache is only populated for absolute paths — a bare `"git"` (our
/// last-resort fallback) is re-evaluated on every call so retrying after
/// the user installs git actually works.
pub fn resolve_git_path_blocking() -> OsString {
    static RESOLVED: OnceLock<OsString> = OnceLock::new();
    if let Some(cached) = RESOLVED.get() {
        return cached.clone();
    }
    // On Unix, `enriched_path()` reads the PATH from the cached shell env;
    // the initial probe tries `$SHELL -l -i -c '...'` then falls back to
    // `$SHELL -l -c '...'` (up to 5 s each). `resolve_git_path_blocking`
    // is called inline from async code paths (every `run_git`), so we must
    // not pay that probe cost on a Tokio worker. When the cache is cold we
    // fall back to the process PATH —
    // git is almost always in `/usr/bin` or
    // `/usr/local/bin` (both in process PATH on macOS/Linux), and the
    // well-known fallbacks below cover nix profiles, Homebrew, etc.
    // After the startup prewarm thread completes, subsequent calls hit
    // the enriched path.
    let path = if crate::env::shell_path_is_cached() {
        Some(crate::env::enriched_path())
    } else {
        std::env::var_os("PATH")
    };
    let resolved = resolve_git_path_inner(dirs::home_dir(), path, is_executable_file);
    if Path::new(&resolved).is_absolute() {
        let _ = RESOLVED.set(resolved.clone());
    }
    resolved
}

/// Regular-file + execute-permission check. Without the execute bit a
/// PATH hit can be a package-manager placeholder (pip-installed
/// launcher, empty `git` wrapper script dropped during a broken
/// upgrade, etc.) — caching that path would then make every git-backed
/// feature fail with `PermissionDenied` even though a real executable
/// exists further down PATH. On Windows the underlying FS doesn't
/// expose a POSIX exec bit, so we fall back to `is_file`.
#[cfg(unix)]
fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.is_file()
        && path
            .metadata()
            .map(|m| m.permissions().mode() & 0o111 != 0)
            .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable_file(path: &Path) -> bool {
    path.is_file()
}

#[cfg(windows)]
fn git_binary_variants() -> &'static [&'static str] {
    &["git.exe", "git.cmd"]
}

#[cfg(not(windows))]
fn git_binary_variants() -> &'static [&'static str] {
    &["git"]
}

#[cfg(windows)]
fn git_bare_name() -> &'static str {
    "git.exe"
}

#[cfg(not(windows))]
fn git_bare_name() -> &'static str {
    "git"
}

/// Well-known git install locations per platform. Checked in order after
/// the PATH-based search misses.
fn git_fallback_paths(home: Option<&Path>) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();

    #[cfg(windows)]
    {
        // Git for Windows system installer (most common on both x64 and
        // ARM64 — the ARM64 installer also drops here).
        out.push(PathBuf::from(r"C:\Program Files\Git\cmd\git.exe"));
        // 32-bit installer on 64-bit Windows — rare today but still seen.
        out.push(PathBuf::from(r"C:\Program Files (x86)\Git\cmd\git.exe"));
        if let Some(home) = home {
            // Git for Windows user-scope installer.
            out.push(
                home.join("AppData")
                    .join("Local")
                    .join("Programs")
                    .join("Git")
                    .join("cmd")
                    .join("git.exe"),
            );
            // Scoop.
            out.push(
                home.join("scoop")
                    .join("apps")
                    .join("git")
                    .join("current")
                    .join("cmd")
                    .join("git.exe"),
            );
        }
        // Chocolatey — default install location.
        out.push(PathBuf::from(r"C:\ProgramData\chocolatey\bin\git.exe"));
    }

    #[cfg(not(windows))]
    {
        if let Some(home) = home {
            out.push(home.join(".nix-profile/bin/git"));
        }
        out.push(PathBuf::from("/usr/local/bin/git"));
        out.push(PathBuf::from("/opt/homebrew/bin/git")); // macOS Homebrew
        out.push(PathBuf::from("/usr/bin/git"));
        out.push(PathBuf::from("/run/current-system/sw/bin/git"));
        out.push(PathBuf::from("/nix/var/nix/profiles/default/bin/git"));
    }

    out
}

/// Pure resolution logic — identical shape to `resolve_claude_path_inner`.
/// 1. PATH search (enriched PATH passed by caller — registry on Windows,
///    login-shell + process PATH on Unix).
/// 2. Well-known install locations.
/// 3. Bare `git` / `git.exe` as the last-resort fallback.
fn resolve_git_path_inner(
    home: Option<PathBuf>,
    process_path: Option<OsString>,
    exists: impl Fn(&Path) -> bool,
) -> OsString {
    if let Some(process_path) = process_path {
        for dir in std::env::split_paths(&process_path) {
            if !dir.is_absolute() {
                continue;
            }
            for name in git_binary_variants() {
                let candidate = dir.join(name);
                if exists(&candidate) {
                    return candidate.into_os_string();
                }
            }
        }
    }
    for p in git_fallback_paths(home.as_deref()) {
        if exists(&p) {
            return p.into_os_string();
        }
    }
    OsString::from(git_bare_name())
}

#[derive(Debug, Clone)]
pub enum GitError {
    NotAGitRepo,
    CommandFailed(String),
    /// The `git` executable could not be located on PATH. The `Display` form
    /// uses the shared [`crate::missing_cli::format_err`] sentinel so app
    /// wrappers can detect it via [`crate::missing_cli::parse_err`].
    CliNotFound,
}

impl GitError {
    /// Map an `io::Error` from a git-subprocess spawn/output call, preserving
    /// the `NotFound` signal as [`GitError::CliNotFound`] instead of folding
    /// it into a generic `CommandFailed` string.
    pub fn from_spawn_io(err: std::io::Error) -> Self {
        if crate::missing_cli::is_not_found(&err) {
            Self::CliNotFound
        } else {
            Self::CommandFailed(err.to_string())
        }
    }
}

impl fmt::Display for GitError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotAGitRepo => write!(f, "Not a git repository"),
            Self::CommandFailed(msg) => write!(f, "Git command failed: {msg}"),
            Self::CliNotFound => write!(f, "{}", crate::missing_cli::format_err("git")),
        }
    }
}

impl std::error::Error for GitError {}

mod initialize;
pub use initialize::{NewProject, initialize_project};

mod worktree_delete;
pub use worktree_delete::{
    WORKTREE_TRASH_DIR_NAME, remove_worktree_and_branch_fast, sweep_worktree_trash,
};

mod worktree_reclaim;
pub use worktree_reclaim::{
    Survivor, WorktreeRemoval, kept_worktree, remove_or_reclaim_worktree, surviving_worktree,
};

async fn git_in(dir: &str) -> Result<tokio::process::Command, GitError> {
    crate::code_trust::git_guard::command_in(dir)
        .await
        .map_err(GitError::from_spawn_io)
}

async fn run_git(repo_path: &str, args: &[&str]) -> Result<String, GitError> {
    run_git_with(repo_path, &[], args).await
}

/// [`run_git`] with global git options (`-c key=value`) before the command.
async fn run_git_with(
    repo_path: &str,
    options: &[OsString],
    args: &[&str],
) -> Result<String, GitError> {
    let output = git_in(repo_path)
        .await?
        .args(options)
        .args(args)
        .output()
        .await
        .map_err(GitError::from_spawn_io)?;
    stdout_of(output)
}

/// [`run_git`] for a command that only reads: git ends when the caller stops
/// waiting for it.
async fn read_git(repo_path: &str, args: &[&str]) -> Result<String, GitError> {
    let output = git_in(repo_path)
        .await?
        .args(args)
        .kill_on_drop(true)
        .output()
        .await
        .map_err(GitError::from_spawn_io)?;
    stdout_of(output)
}

fn stdout_of(output: std::process::Output) -> Result<String, GitError> {
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        Err(GitError::CommandFailed(stderr))
    }
}

/// Read `git config user.name` from global config (no repo required).
/// Returns `None` if not configured.
pub async fn get_git_username() -> Result<Option<String>, GitError> {
    let output = crate::process::command(crate::git::resolve_git_path_blocking())
        .args(["config", "--global", "user.name"])
        .output()
        .await
        .map_err(GitError::from_spawn_io)?;

    if output.status.success() {
        let name = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if name.is_empty() {
            Ok(None)
        } else {
            Ok(Some(name))
        }
    } else {
        Ok(None)
    }
}

pub async fn validate_repo(path: &str) -> Result<(), GitError> {
    if !Path::new(path).is_dir() {
        return Err(GitError::NotAGitRepo);
    }
    run_git(path, &["rev-parse", "--git-dir"]).await?;
    Ok(())
}

/// Result of reading a file's blob at an arbitrary revision via
/// [`read_blob_at_revision`]. The "revision" can be `HEAD` or a full 40-char
/// commit SHA (validated by `validate_revision`).
#[derive(Debug, Clone, Serialize)]
pub struct BlobAtRevisionResult {
    /// UTF-8 text of the blob, or `None` when the blob is binary, oversized,
    /// or absent.
    pub content: Option<String>,
    /// Whether the file path resolves to a blob in the requested revision's tree.
    pub exists_at_revision: bool,
}

/// Maximum blob size we materialize via `read_blob_at_revision`. Mirrors the
/// frontend's `GUTTER_MAX_BYTES` cap — beyond this the file viewer's git
/// gutter is disabled anyway, so reading the bytes only wastes IPC.
pub const MAX_BLOB_AT_REVISION_BYTES: u64 = 1024 * 1024;

/// Allow-list for revisions accepted by [`read_blob_at_revision`]. Two
/// shapes only: literal `"HEAD"` or a full 40-char hex SHA. The merge-base
/// values the gutter passes in are pre-resolved SHAs (via `diff::merge_base`,
/// which returns the SHA from `git merge-base`), so this covers every
/// in-product caller while keeping arbitrary user input out of the
/// `git cat-file` argv.
fn validate_revision(revision: &str) -> Result<(), GitError> {
    if revision == "HEAD" {
        return Ok(());
    }
    if revision.len() == 40 && revision.chars().all(|c| c.is_ascii_hexdigit()) {
        return Ok(());
    }
    Err(GitError::CommandFailed(format!(
        "invalid revision (expected 'HEAD' or 40-char hex SHA): {revision}"
    )))
}

/// Read a file's contents as they exist at the given `revision` (`HEAD` or a
/// 40-char hex SHA — see [`validate_revision`]).
///
/// Three return shapes:
/// 1. **Tracked text:** `exists_at_revision = true`, `content = Some(text)`.
///    The blob exists in the revision's tree and decodes as UTF-8 (lossy —
///    invalid bytes are replaced with `U+FFFD`).
/// 2. **Tracked binary or oversized:** `exists_at_revision = true`,
///    `content = None`. Either the blob contains a NUL byte in its first
///    8 KiB (treated as binary) or its size exceeds [`MAX_BLOB_AT_REVISION_BYTES`].
/// 3. **Not at revision:** `exists_at_revision = false`, `content = None`.
///    The path is untracked, staged-only, or otherwise absent from the
///    revision's tree.
///
/// Returns [`GitError::NotAGitRepo`] / [`GitError::CommandFailed`] when the
/// directory is not a git worktree, when the revision fails the allow-list,
/// or when an underlying git command fails.
#[tracing::instrument(
    level = "trace",
    target = "claudette::git",
    skip_all,
    fields(worktree_path = %worktree_path, file_path = %file_path, revision = %revision),
)]
pub async fn read_blob_at_revision(
    worktree_path: &str,
    file_path: &str,
    revision: &str,
) -> Result<BlobAtRevisionResult, GitError> {
    validate_revision(revision)?;
    validate_repo(worktree_path).await?;

    let spec = format!("{revision}:{file_path}");
    let exists = git_in(worktree_path)
        .await?
        .args(["cat-file", "-e", &spec])
        .output()
        .await
        .map_err(GitError::from_spawn_io)?;

    if !exists.status.success() {
        return Ok(BlobAtRevisionResult {
            content: None,
            exists_at_revision: false,
        });
    }

    // Size probe before materializing: `git cat-file -s` prints a single
    // decimal byte count followed by a newline. For oversized blobs the
    // frontend disables the gutter regardless, so we short-circuit here to
    // skip a wasteful IPC roundtrip.
    let size_out = git_in(worktree_path)
        .await?
        .args(["cat-file", "-s", &spec])
        .output()
        .await
        .map_err(GitError::from_spawn_io)?;

    if !size_out.status.success() {
        let stderr = String::from_utf8_lossy(&size_out.stderr).into_owned();
        return Err(GitError::CommandFailed(stderr));
    }

    let size: u64 = String::from_utf8_lossy(&size_out.stdout)
        .trim()
        .parse()
        .map_err(|e| GitError::CommandFailed(format!("could not parse cat-file -s output: {e}")))?;

    if size > MAX_BLOB_AT_REVISION_BYTES {
        return Ok(BlobAtRevisionResult {
            content: None,
            exists_at_revision: true,
        });
    }

    let bytes_out = git_in(worktree_path)
        .await?
        .args(["cat-file", "blob", &spec])
        .output()
        .await
        .map_err(GitError::from_spawn_io)?;

    if !bytes_out.status.success() {
        let stderr = String::from_utf8_lossy(&bytes_out.stderr).into_owned();
        return Err(GitError::CommandFailed(stderr));
    }

    let raw = bytes_out.stdout;
    let check_len = raw.len().min(8192);
    let is_binary = raw[..check_len].contains(&0);

    if is_binary {
        return Ok(BlobAtRevisionResult {
            content: None,
            exists_at_revision: true,
        });
    }

    let text = String::from_utf8_lossy(&raw).into_owned();
    Ok(BlobAtRevisionResult {
        content: Some(text),
        exists_at_revision: true,
    })
}

/// Resolve the default branch for a repository.
///
/// Tries, in order: remote HEAD symbolic-ref, remote-tracking `main`/`master`,
/// local `main`/`master`, and finally `symbolic-ref HEAD` (the currently
/// checked-out branch). The last fallback is a best-effort guess for local-only
/// repos with non-standard branch names — it may not reflect the true default
/// if HEAD has been moved to a feature branch.
pub async fn default_branch(
    repo_path: &str,
    remote_override: Option<&str>,
) -> Result<String, GitError> {
    let remote = match remote_override {
        Some(r) => r.to_string(),
        None => run_git(repo_path, &["remote"])
            .await
            .ok()
            .and_then(|out| out.lines().next().map(|l| l.to_string()))
            .unwrap_or_else(|| "origin".to_string()),
    };

    // Try symbolic-ref of <remote>/HEAD first (returns e.g. "origin/main")
    if let Ok(remote_head) = run_git(
        repo_path,
        &[
            "symbolic-ref",
            &format!("refs/remotes/{remote}/HEAD"),
            "--short",
        ],
    )
    .await
        && !remote_head.is_empty()
    {
        return Ok(remote_head);
    }

    // Fall back to checking if remote-tracking main or master exists
    if run_git(
        repo_path,
        &[
            "rev-parse",
            "--verify",
            &format!("refs/remotes/{remote}/main"),
        ],
    )
    .await
    .is_ok()
    {
        return Ok(format!("{remote}/main"));
    }
    if run_git(
        repo_path,
        &[
            "rev-parse",
            "--verify",
            &format!("refs/remotes/{remote}/master"),
        ],
    )
    .await
    .is_ok()
    {
        return Ok(format!("{remote}/master"));
    }

    // Last resort: local branches (no remote configured)
    if run_git(repo_path, &["rev-parse", "--verify", "refs/heads/main"])
        .await
        .is_ok()
    {
        return Ok("main".into());
    }
    if run_git(repo_path, &["rev-parse", "--verify", "refs/heads/master"])
        .await
        .is_ok()
    {
        return Ok("master".into());
    }

    // Ultimate fallback: use the current branch (best guess for local repos
    // with non-standard branch names like "trunk" or "develop").
    if let Ok(current) = run_git(repo_path, &["symbolic-ref", "HEAD", "--short"]).await {
        return Ok(current);
    }

    Err(GitError::CommandFailed(
        "Could not determine default branch".into(),
    ))
}

/// Fetch from the primary remote (best-effort).
///
/// Resolves the first configured remote and runs `git fetch` with a 15-second
/// timeout. Failures are logged but never propagated — callers can proceed with
/// potentially stale refs when the network is unavailable.
#[tracing::instrument(
    level = "debug",
    target = "claudette::git",
    skip_all,
    fields(repo_path = %repo_path, remote = remote_override),
)]
pub async fn fetch_remote(repo_path: &str, remote_override: Option<&str>) -> Result<(), GitError> {
    let remote = match remote_override {
        Some(r) => r.to_string(),
        None => match run_git(repo_path, &["remote"]).await {
            Ok(output) => match output.lines().next() {
                Some(r) => r.to_string(),
                None => return Ok(()),
            },
            Err(e) => {
                tracing::warn!(
                    target: "claudette::git",
                    repo_path = %repo_path,
                    error = %e,
                    "failed to list remotes"
                );
                return Ok(());
            }
        },
    };

    // Spawn with kill_on_drop so the child is terminated if the timeout fires.
    let mut child = match git_in(repo_path)
        .await?
        .args(["fetch", &remote])
        .kill_on_drop(true)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!(
                target: "claudette::git",
                repo_path = %repo_path,
                remote = %remote,
                error = %e,
                "failed to spawn fetch"
            );
            return Ok(());
        }
    };

    match tokio::time::timeout(std::time::Duration::from_secs(15), child.wait()).await {
        Ok(Ok(status)) if status.success() => Ok(()),
        Ok(Ok(status)) => {
            tracing::warn!(
                target: "claudette::git",
                repo_path = %repo_path,
                remote = %remote,
                status = %status,
                "fetch exited with non-success status — continuing with local refs"
            );
            Ok(())
        }
        Ok(Err(e)) => {
            tracing::warn!(
                target: "claudette::git",
                repo_path = %repo_path,
                remote = %remote,
                error = %e,
                "fetch failed — continuing with local refs"
            );
            Ok(())
        }
        Err(_) => {
            tracing::warn!(
                target: "claudette::git",
                repo_path = %repo_path,
                remote = %remote,
                timeout_secs = 15,
                "fetch timed out — continuing with local refs"
            );
            Ok(())
        }
    }
}

/// How long [`fetch_refspec`] waits for the remote.
const FETCH_REFSPEC_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);

/// Fetch one explicit refspec (e.g. `+refs/pull/7/head:refs/claudette/pr/7`)
/// from `remote_override`, or from the first configured remote.
///
/// Unlike [`fetch_remote`] every failure is returned, including a timeout:
/// the caller needs this ref and cannot continue on a stale one. Fetches
/// nothing else (no tags, no submodules), writes no other ref even when the
/// remote has a configured refspec that covers this one, and leaves
/// `FETCH_HEAD` alone, so two fetches can run at once. Never waits on a
/// credential prompt, and starts no maintenance.
#[tracing::instrument(
    level = "debug",
    target = "claudette::git",
    skip_all,
    fields(repo_path = %repo_path, refspec = %refspec, remote = remote_override),
)]
pub async fn fetch_refspec(
    repo_path: &str,
    remote_override: Option<&str>,
    refspec: &str,
) -> Result<(), GitError> {
    let remote = match remote_override {
        Some(r) => r.to_string(),
        None => list_remotes(repo_path)
            .await?
            .into_iter()
            .next()
            .ok_or_else(|| GitError::CommandFailed("No remote configured".into()))?,
    };
    let fetch = crate::process::command(crate::git::resolve_git_path_blocking())
        .args([
            "-C",
            repo_path,
            "fetch",
            "--no-tags",
            "--no-recurse-submodules",
            "--no-write-fetch-head",
            "--no-auto-maintenance",
            "--refmap=",
            "--",
            &remote,
            refspec,
        ])
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(FETCH_REFSPEC_TIMEOUT, fetch)
        .await
        .map_err(|_| {
            GitError::CommandFailed(format!(
                "git fetch from '{remote}' timed out after {} seconds",
                FETCH_REFSPEC_TIMEOUT.as_secs()
            ))
        })?
        .map_err(GitError::from_spawn_io)?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    Err(GitError::CommandFailed(format!(
        "git fetch from '{remote}' failed: {stderr}"
    )))
}

/// The commit a ref (or any revision) points at.
pub async fn resolve_commit(repo_path: &str, rev: &str) -> Result<String, GitError> {
    let spec = format!("{rev}^{{commit}}");
    run_git(repo_path, &["rev-parse", "--verify", "--quiet", &spec]).await
}

/// Whether `ancestor` is reachable from `descendant`. A failure to answer
/// (either commit is missing) is an error, not `false`.
pub async fn is_ancestor(
    repo_path: &str,
    ancestor: &str,
    descendant: &str,
) -> Result<bool, GitError> {
    let range = format!("{descendant}..{ancestor}");
    let extra = run_git(repo_path, &["rev-list", "--max-count=1", &range, "--"]).await?;
    Ok(extra.is_empty())
}

/// How many commits `to` has on top of `from`. A merge counts as one commit,
/// whatever it brings in.
pub async fn count_commits(repo_path: &str, from: &str, to: &str) -> Result<u32, GitError> {
    let range = format!("{from}..{to}");
    let count = run_git(
        repo_path,
        &["rev-list", "--count", "--first-parent", &range, "--"],
    )
    .await?;
    count
        .parse()
        .map_err(|_| GitError::CommandFailed(format!("unexpected commit count: {count}")))
}

/// Put a worktree on `commit`: on `branch`, which is moved there, or detached
/// without one. Not forced: git refuses when that would overwrite an
/// uncommitted change or an untracked file, ignored ones included (by default
/// `checkout` replaces an ignored file that the new commit tracks). A moved
/// branch's old commits are dropped, so the caller checks them.
pub async fn move_worktree(
    worktree_path: &str,
    branch: Option<&str>,
    commit: &str,
) -> Result<(), GitError> {
    let mut args = vec!["checkout", "--no-overwrite-ignore"];
    match branch {
        Some(branch) => args.extend(["--no-track", "-B", branch]),
        None => args.push("--detach"),
    }
    args.extend([commit, "--"]);
    run_git(worktree_path, &args).await?;
    Ok(())
}

#[tracing::instrument(
    level = "debug",
    target = "claudette::git",
    skip_all,
    fields(
        repo_path = %repo_path,
        branch = %branch_name,
        worktree_path = %worktree_path,
        base_branch_override = base_branch_override,
        remote_override = remote_override,
    ),
)]
pub async fn create_worktree(
    repo_path: &str,
    branch_name: &str,
    worktree_path: &str,
    base_branch_override: Option<&str>,
    remote_override: Option<&str>,
    code_trust: CodeTrust,
) -> Result<String, GitError> {
    let base_is_local = match base_branch_override {
        Some(b) => local_branch_exists(repo_path, b).await.unwrap_or(false),
        None => false,
    };

    let base = if base_is_local {
        let b = base_branch_override.expect("checked Some above");
        format!("refs/heads/{b}")
    } else {
        let base_branch_remote = base_branch_override
            .and_then(|b| b.split_once('/'))
            .map(|(r, _)| r.to_string());
        let effective_remote = remote_override
            .map(|r| r.to_string())
            .or_else(|| base_branch_remote.clone());

        let _ = fetch_remote(repo_path, effective_remote.as_deref()).await;
        if base_branch_remote.as_deref() != effective_remote.as_deref() {
            let _ = fetch_remote(repo_path, base_branch_remote.as_deref()).await;
        }
        match base_branch_override {
            Some(b) => b.to_string(),
            None => default_branch(repo_path, effective_remote.as_deref()).await?,
        }
    };

    // Verify the base ref points to a real commit (symbolic-ref HEAD returns
    // a branch name even on unborn branches with zero commits).
    if run_git(repo_path, &["rev-parse", "--verify", &base])
        .await
        .is_err()
    {
        // A stale remote or an incorrect base override can also fail
        // verification. Never silently branch from a different commit.
        if !run_git(repo_path, &["rev-list", "-1", "--all"])
            .await?
            .is_empty()
        {
            return Err(GitError::CommandFailed(format!(
                "Base branch '{base}' was not found. Check the repository's base branch and remote."
            )));
        }
        return Err(GitError::CommandFailed(
            "Repository has no commits — create at least one commit before creating a workspace"
                .into(),
        ));
    }

    add_worktree(
        repo_path,
        worktree_path,
        &["--no-track", "-b", branch_name, worktree_path, &base],
        code_trust,
    )
    .await
}

pub fn is_worktree_create_collision_error(err: &GitError) -> bool {
    match err {
        GitError::CommandFailed(msg) => {
            msg.contains("already exists") || msg.contains("is already checked out")
        }
        GitError::NotAGitRepo | GitError::CliNotFound => false,
    }
}

/// Create a worktree + new branch rooted at an explicit git ref (commit hash,
/// tag, or branch name). Unlike [`create_worktree`], this does NOT fetch or
/// resolve the default branch — the caller supplies the exact base ref.
///
/// Used by workspace forking to anchor a new worktree to a checkpoint's commit.
pub async fn create_worktree_from_ref(
    repo_path: &str,
    branch_name: &str,
    worktree_path: &str,
    base_ref: &str,
    code_trust: CodeTrust,
) -> Result<String, GitError> {
    add_worktree(
        repo_path,
        worktree_path,
        &["--no-track", "-b", branch_name, worktree_path, base_ref],
        code_trust,
    )
    .await
}

/// Restore a worktree for an existing branch (no -b flag).
///
/// This is also the path that the missing-worktree recovery banner runs
/// when the user has `rm -rf`'d the worktree directory out from under
/// us. In that case Git still has the stale entry in
/// `.git/worktrees/<name>/` (its `gitdir` file points at the directory
/// that no longer exists), and `git worktree add <same-path> -- <branch>`
/// refuses with `fatal: '<path>' is a missing but locked worktree` or
/// `'<path>' already exists`. Prune the stale registration first.
///
/// `git worktree prune` is safe to run unconditionally: it only deletes
/// registrations whose directory is missing on disk. If nothing is
/// stale, it's a no-op. We intentionally swallow its error so a
/// transient prune failure doesn't block the user from retrying — if
/// the subsequent `add` still hits the stale entry, *that* error is the
/// useful one to surface.
pub async fn restore_worktree(
    repo_path: &str,
    branch_name: &str,
    worktree_path: &str,
    code_trust: CodeTrust,
) -> Result<String, GitError> {
    let _ = run_git(repo_path, &["worktree", "prune"]).await;
    // Archive keeps a worktree that held uncommitted work; pick it back up.
    if let Some(kept) = worktree_reclaim::kept_worktree(repo_path, branch_name, worktree_path).await
    {
        if code_trust.is_untrusted() {
            crate::code_trust::write_marker(Path::new(&kept))
                .map_err(|e| GitError::CommandFailed(e.to_string()))?;
        }
        return Ok(kept);
    }
    add_worktree(
        repo_path,
        worktree_path,
        &[worktree_path, "--", branch_name],
        code_trust,
    )
    .await
}

/// `git worktree add <args>`, returning the canonical path.
///
/// For untrusted code the add checks out nothing, the marker is written, and
/// only then do the files arrive, all with hooks and drivers off. So no
/// moment exists where PR files are on disk and a gate reads "trusted".
async fn add_worktree(
    repo_path: &str,
    worktree_path: &str,
    args: &[&str],
    code_trust: CodeTrust,
) -> Result<String, GitError> {
    if code_trust.is_trusted() {
        run_git(repo_path, &[&["worktree", "add"], args].concat()).await?;
        return canonicalize_worktree_path(worktree_path);
    }

    let guard = crate::code_trust::git_guard::checkout_args(Path::new(repo_path))
        .await
        .map_err(GitError::from_spawn_io)?;
    run_git_with(
        repo_path,
        &guard,
        &[&["worktree", "add", "--no-checkout"], args].concat(),
    )
    .await?;
    let filled = async {
        crate::code_trust::write_marker(Path::new(worktree_path))
            .map_err(|e| GitError::CommandFailed(e.to_string()))?;
        // Guarded by the marker from here on.
        run_git(
            worktree_path,
            &["reset", "--hard", "--quiet", "--no-recurse-submodules"],
        )
        .await?;
        canonicalize_worktree_path(worktree_path)
    }
    .await;
    if filled.is_err() {
        let _ = remove_worktree(repo_path, worktree_path, true).await;
    }
    filled
}

/// Canonicalize a freshly-created worktree path and strip Windows verbatim
/// `\\?\` prefixes so the result is a plain drive-letter path. The stored
/// path is later passed to shells as a CWD; `cmd.exe` refuses verbatim
/// paths, so we must normalize at the source.
fn canonicalize_worktree_path(worktree_path: &str) -> Result<String, GitError> {
    let abs_path = std::path::Path::new(worktree_path)
        .canonicalize()
        .map_err(|e| GitError::CommandFailed(e.to_string()))?;
    Ok(crate::path::strip_verbatim_prefix(&abs_path.to_string_lossy()).to_string())
}

pub async fn remove_worktree(
    repo_path: &str,
    worktree_path: &str,
    force: bool,
) -> Result<(), GitError> {
    crate::lsp::stop_at(Path::new(worktree_path));
    let args = if force {
        vec!["worktree", "remove", "--force", worktree_path]
    } else {
        vec!["worktree", "remove", worktree_path]
    };
    run_git(repo_path, &args).await?;
    Ok(())
}

/// Run `git worktree prune` to clear `.git/worktrees/` entries whose
/// directory is missing on disk. Safe to call unconditionally — a no-op
/// when nothing is stale.
pub async fn prune_worktrees(repo_path: &str) -> Result<(), GitError> {
    run_git(repo_path, &["worktree", "prune"]).await?;
    Ok(())
}

#[allow(dead_code)]
#[tracing::instrument(
    level = "trace",
    target = "claudette::git",
    skip_all,
    fields(repo_path = %repo_path),
)]
pub async fn list_branches(repo_path: &str) -> Result<Vec<String>, GitError> {
    let output = run_git(repo_path, &["branch", "--format=%(refname:short)"]).await?;
    Ok(output.lines().map(|l| l.to_string()).collect())
}

/// Whether the local branch `refs/heads/<branch>` exists. Exact: a tag or a
/// remote branch of the same name does not count, and neither does a branch
/// that only shares the prefix. (`list_branches` prints `heads/<branch>`
/// when a tag has the same name, so it cannot answer this.)
pub async fn local_branch_exists(repo_path: &str, branch: &str) -> Result<bool, GitError> {
    let full = format!("refs/heads/{branch}");
    // Lists nothing, successfully, for a ref that is not there.
    let output = run_git(repo_path, &["for-each-ref", "--format=%(refname)", &full]).await?;
    Ok(output.lines().any(|line| line == full))
}

#[allow(dead_code)]
pub async fn has_unmerged_commits(
    repo_path: &str,
    branch: &str,
    base: &str,
) -> Result<bool, GitError> {
    let output = run_git(
        repo_path,
        &["rev-list", "--count", &format!("{base}..{branch}")],
    )
    .await?;
    let count: u32 = output.parse().unwrap_or(0);
    Ok(count > 0)
}

/// Delete a branch. Tries safe `-d` first; falls back to force `-D`
/// if `-d` fails.
pub async fn branch_delete(repo_path: &str, branch: &str) -> Result<(), GitError> {
    if run_git(repo_path, &["branch", "-d", "--", branch])
        .await
        .is_ok()
    {
        return Ok(());
    }
    run_git(repo_path, &["branch", "-D", "--", branch]).await?;
    Ok(())
}

/// Hard-reset a worktree to a specific commit and clean untracked files.
pub async fn restore_to_commit(worktree_path: &str, commit_hash: &str) -> Result<(), GitError> {
    run_git(worktree_path, &["reset", "--hard", commit_hash]).await?;
    run_git(worktree_path, &["clean", "-fd"]).await?;
    Ok(())
}

/// Rename a branch. The worktree's HEAD follows automatically.
/// `path` can be a repo root or a worktree — when the branch is checked
/// out in a linked worktree, pass the worktree path to avoid errors.
pub async fn rename_branch(path: &str, old_name: &str, new_name: &str) -> Result<(), GitError> {
    run_git(path, &["branch", "-m", "--", old_name, new_name]).await?;
    Ok(())
}

/// Get the remote URL for a repository. When `remote_override` is provided,
/// uses that remote name; otherwise falls back to the first configured remote.
pub async fn get_remote_url(
    repo_path: &str,
    remote_override: Option<&str>,
) -> Result<String, GitError> {
    let remote = match remote_override {
        Some(r) => r.to_string(),
        None => {
            let output = run_git(repo_path, &["remote"]).await?;
            output
                .lines()
                .next()
                .map(|l| l.to_string())
                .ok_or_else(|| GitError::CommandFailed("No remote configured".into()))?
        }
    };

    run_git(repo_path, &["remote", "get-url", &remote]).await
}

/// List all configured remotes for a repository.
pub async fn list_remotes(repo_path: &str) -> Result<Vec<String>, GitError> {
    let output = read_git(repo_path, &["remote"]).await?;
    Ok(output.lines().map(|l| l.to_string()).collect())
}

/// List all remote-tracking branches (e.g. "origin/main", "upstream/develop").
pub async fn list_remote_tracking_branches(repo_path: &str) -> Result<Vec<String>, GitError> {
    // :short can collapse origin/HEAD to just "origin". Strip only the
    // refs/remotes/ prefix so the HEAD filter sees every symbolic alias.
    let output = read_git(repo_path, &["branch", "-r", "--format=%(refname:strip=2)"]).await?;
    Ok(output
        .lines()
        .filter(|l| !l.ends_with("/HEAD"))
        .map(|l| l.to_string())
        .collect())
}

/// Resolve HEAD to a commit hash for a worktree or repository. Works even in
/// detached HEAD state — unlike [`current_branch`] which only returns branch
/// names.
pub async fn head_commit(repo_path: &str) -> Result<String, GitError> {
    run_git(repo_path, &["rev-parse", "HEAD"]).await
}

/// `(path, added, deleted)` per file changed between two commits
/// (`git diff --numstat`, renames off). A binary file counts 0 and 0.
pub async fn diff_numstat(
    repo_path: &str,
    from: &str,
    to: &str,
) -> Result<Vec<(String, u64, u64)>, GitError> {
    let text = run_git(
        repo_path,
        &["diff", "--numstat", "--no-renames", from, to, "--"],
    )
    .await?;
    Ok(text
        .lines()
        .filter_map(|line| {
            let mut parts = line.splitn(3, '\t');
            let added = parts.next()?.parse().unwrap_or(0);
            let deleted = parts.next()?.parse().unwrap_or(0);
            Some((parts.next()?.to_string(), added, deleted))
        })
        .collect())
}

/// `(path, added, deleted)` per file per commit of `from..to` that is not
/// a merge and not reachable from `exclude` (`git log --no-merges
/// --numstat`): the lines the branch's own commits changed, leaving out
/// what a merge of the base branch brought in. A file changed by two
/// commits is listed twice.
pub async fn log_numstat_own_commits(
    repo_path: &str,
    from: &str,
    to: &str,
    exclude: &str,
) -> Result<Vec<(String, u64, u64)>, GitError> {
    let range = format!("{from}..{to}");
    let not = format!("^{exclude}");
    let text = run_git(
        repo_path,
        &[
            "log",
            "--no-merges",
            "--numstat",
            "--no-renames",
            "--format=",
            &range,
            &not,
            "--",
        ],
    )
    .await?;
    Ok(text
        .lines()
        .filter_map(|line| {
            let mut parts = line.splitn(3, '\t');
            let added = parts.next()?.parse().unwrap_or(0);
            let deleted = parts.next()?.parse().unwrap_or(0);
            Some((parts.next()?.to_string(), added, deleted))
        })
        .collect())
}

/// Get the current branch name for a worktree or repository.
/// Returns an error if in a detached HEAD state.
pub async fn current_branch(repo_path: &str) -> Result<String, GitError> {
    let branch = run_git(repo_path, &["rev-parse", "--abbrev-ref", "HEAD"]).await?;
    if branch == "HEAD" {
        // Detached HEAD state - not on a branch
        return Err(GitError::CommandFailed(
            "In detached HEAD state (not on a branch)".into(),
        ));
    }
    Ok(branch)
}

/// A commit observed in a worktree, with line-change stats.
///
/// `committed_at` is the committer date in RFC3339 form (from `%cI`).
/// Parsed from `git log --pretty=format:"%H|%cI" --numstat`.
#[derive(Debug, Clone)]
pub struct CommitInfo {
    pub hash: String,
    pub committed_at: String,
    pub additions: i64,
    pub deletions: i64,
    pub files_changed: i64,
}

/// Returns `since` with an explicit UTC marker appended if it lacks one,
/// so `git log --since` doesn't fall back to local-time interpretation.
/// Recognizes trailing `Z`/`z` and `±HH:MM` / `±HHMM` offsets.
fn ensure_utc_tz(since: &str) -> String {
    let s = since.trim();
    if s.ends_with('Z') || s.ends_with('z') {
        return s.to_string();
    }
    let b = s.as_bytes();
    let has_colon_offset = b.len() >= 6 && {
        let t = &b[b.len() - 6..];
        (t[0] == b'+' || t[0] == b'-')
            && t[1].is_ascii_digit()
            && t[2].is_ascii_digit()
            && t[3] == b':'
            && t[4].is_ascii_digit()
            && t[5].is_ascii_digit()
    };
    let has_compact_offset = b.len() >= 5 && {
        let t = &b[b.len() - 5..];
        (t[0] == b'+' || t[0] == b'-') && t[1..].iter().all(|c| c.is_ascii_digit())
    };
    if has_colon_offset || has_compact_offset {
        s.to_string()
    } else {
        format!("{s} UTC")
    }
}

/// List commits in a worktree whose committer date is after `since`, with
/// per-commit aggregated additions/deletions/files_changed from numstat.
///
/// `since` is passed to `git log --since` and accepts any format git's
/// approxidate understands — RFC3339, ISO-8601, or SQLite's
/// `datetime('now')` output (`YYYY-MM-DD HH:MM:SS` UTC). Naive strings
/// (no `Z` or `±HH:MM` offset) are assumed UTC, since that matches how
/// SQLite stores timestamps; git's default interpretation would be local
/// time, which silently shifts the window.
///
/// Used for post-turn metric scraping in the agent lifecycle. Committer
/// date (not author date) is used so commits that were cherry-picked or
/// rebased into the worktree during the session are attributed to the
/// session that landed them, not the one that originally wrote them.
/// Binary files (numstat emits "-\t-\t") contribute 0 additions/deletions
/// but still count toward `files_changed`.
pub async fn commits_since(worktree_path: &str, since: &str) -> Result<Vec<CommitInfo>, GitError> {
    let since_utc = ensure_utc_tz(since);
    let raw = run_git(
        worktree_path,
        &[
            "log",
            &format!("--since={since_utc}"),
            "--pretty=format:COMMIT|%H|%cI",
            "--numstat",
        ],
    )
    .await?;

    let mut commits: Vec<CommitInfo> = Vec::new();
    let mut current: Option<CommitInfo> = None;

    for line in raw.lines() {
        if line.is_empty() {
            continue;
        }
        if let Some(rest) = line.strip_prefix("COMMIT|") {
            if let Some(c) = current.take() {
                commits.push(c);
            }
            let mut parts = rest.splitn(2, '|');
            let hash = parts.next().unwrap_or_default().to_string();
            let committed_at = parts.next().unwrap_or_default().to_string();
            current = Some(CommitInfo {
                hash,
                committed_at,
                additions: 0,
                deletions: 0,
                files_changed: 0,
            });
        } else if let Some(c) = current.as_mut() {
            // numstat line: "<added>\t<deleted>\t<path>", binary files use "-".
            let mut cols = line.split('\t');
            let adds = cols.next().unwrap_or("0");
            let dels = cols.next().unwrap_or("0");
            c.additions += adds.parse::<i64>().unwrap_or(0);
            c.deletions += dels.parse::<i64>().unwrap_or(0);
            c.files_changed += 1;
        }
    }
    if let Some(c) = current {
        commits.push(c);
    }
    Ok(commits)
}

/// Information about a single git worktree, parsed from `git worktree list --porcelain`.
#[derive(Debug, Clone, Serialize)]
pub struct WorktreeInfo {
    pub path: String,
    pub head: String,
    pub branch: Option<String>,
    pub is_bare: bool,
}

/// List all worktrees for a repository.
///
/// The first entry is always the main worktree (the repository itself or, for
/// bare repos, the bare directory). Callers that only want linked worktrees
/// should skip entries whose path matches the repository path.
pub async fn list_worktrees(repo_path: &str) -> Result<Vec<WorktreeInfo>, GitError> {
    let output = run_git(repo_path, &["worktree", "list", "--porcelain"]).await?;

    let mut worktrees = Vec::new();
    let mut path = None;
    let mut head = None;
    let mut branch = None;
    let mut is_bare = false;

    for line in output.lines() {
        if line.is_empty() {
            if let (Some(p), Some(h)) = (path.take(), head.take()) {
                worktrees.push(WorktreeInfo {
                    path: p,
                    head: h,
                    branch: branch.take(),
                    is_bare,
                });
            }
            is_bare = false;
            continue;
        }
        if let Some(rest) = line.strip_prefix("worktree ") {
            path = Some(rest.to_string());
        } else if let Some(rest) = line.strip_prefix("HEAD ") {
            head = Some(rest.to_string());
        } else if let Some(rest) = line.strip_prefix("branch refs/heads/") {
            branch = Some(rest.to_string());
        } else if line == "bare" {
            is_bare = true;
        }
    }

    // Flush the last entry (porcelain output may not end with a blank line).
    if let (Some(p), Some(h)) = (path, head) {
        worktrees.push(WorktreeInfo {
            path: p,
            head: h,
            branch,
            is_bare,
        });
    }

    Ok(worktrees)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Create a temporary git repo for testing.
    async fn setup_temp_repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_str().unwrap();
        run_git(path, &["init", "-b", "main"]).await.unwrap();
        run_git(path, &["config", "user.email", "test@test.com"])
            .await
            .unwrap();
        run_git(path, &["config", "user.name", "Test"])
            .await
            .unwrap();

        // Create an initial commit so HEAD exists.
        let readme = dir.path().join("README.md");
        std::fs::write(&readme, "# test").unwrap();
        run_git(path, &["add", "-A"]).await.unwrap();
        run_git(path, &["commit", "-m", "initial"]).await.unwrap();

        dir
    }

    #[tokio::test]
    async fn test_restore_to_commit() {
        let dir = setup_temp_repo().await;
        let path = dir.path().to_str().unwrap();
        let file = dir.path().join("data.txt");

        // Create a commit with known content.
        std::fs::write(&file, "version 1").unwrap();
        run_git(path, &["add", "-A"]).await.unwrap();
        run_git(path, &["commit", "-m", "v1"]).await.unwrap();
        let hash1 = run_git(path, &["rev-parse", "HEAD"]).await.unwrap();

        // Create another commit.
        std::fs::write(&file, "version 2").unwrap();
        run_git(path, &["add", "-A"]).await.unwrap();
        run_git(path, &["commit", "-m", "v2"]).await.unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "version 2");

        // Restore to first commit.
        restore_to_commit(path, &hash1).await.unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "version 1");
    }

    #[tokio::test]
    async fn test_restore_to_commit_cleans_untracked() {
        let dir = setup_temp_repo().await;
        let path = dir.path().to_str().unwrap();

        let head = run_git(path, &["rev-parse", "HEAD"]).await.unwrap();

        // Create an untracked file.
        let extra = dir.path().join("extra.txt");
        std::fs::write(&extra, "should be cleaned").unwrap();
        assert!(extra.exists());

        restore_to_commit(path, &head).await.unwrap();
        assert!(!extra.exists());
    }

    #[tokio::test]
    async fn test_branch_delete_force_deletes_checkpoint_only_branch() {
        let dir = setup_temp_repo().await;
        let path = dir.path().to_str().unwrap();

        // Create a branch with only checkpoint commits.
        run_git(path, &["checkout", "-b", "ws-branch"])
            .await
            .unwrap();
        std::fs::write(dir.path().join("a.txt"), "a").unwrap();
        run_git(path, &["add", "-A"]).await.unwrap();
        run_git(path, &["commit", "-m", "[checkpoint] Turn 0"])
            .await
            .unwrap();
        std::fs::write(dir.path().join("b.txt"), "b").unwrap();
        run_git(path, &["add", "-A"]).await.unwrap();
        run_git(path, &["commit", "-m", "[checkpoint] Turn 1"])
            .await
            .unwrap();
        run_git(path, &["checkout", "main"]).await.unwrap();

        // Branch has unmerged checkpoint commits — should force-delete.
        branch_delete(path, "ws-branch").await.unwrap();

        // Confirm branch is gone.
        let branches = run_git(path, &["branch", "--list", "ws-branch"])
            .await
            .unwrap();
        assert!(branches.trim().is_empty());
    }

    #[tokio::test]
    async fn test_branch_delete_force_deletes_branch_with_real_commits() {
        let dir = setup_temp_repo().await;
        let path = dir.path().to_str().unwrap();

        // Create a branch with a mix of checkpoint and real commits.
        run_git(path, &["checkout", "-b", "ws-branch"])
            .await
            .unwrap();
        std::fs::write(dir.path().join("a.txt"), "a").unwrap();
        run_git(path, &["add", "-A"]).await.unwrap();
        run_git(path, &["commit", "-m", "[checkpoint] Turn 0"])
            .await
            .unwrap();
        std::fs::write(dir.path().join("b.txt"), "b").unwrap();
        run_git(path, &["add", "-A"]).await.unwrap();
        run_git(path, &["commit", "-m", "feat: user's real commit"])
            .await
            .unwrap();
        run_git(path, &["checkout", "main"]).await.unwrap();

        // Branch has real commits — should still force-delete.
        branch_delete(path, "ws-branch").await.unwrap();

        // Confirm branch is gone.
        let branches = run_git(path, &["branch", "--list", "ws-branch"])
            .await
            .unwrap();
        assert!(branches.trim().is_empty());
    }

    #[tokio::test]
    async fn test_restore_worktree() {
        let dir = setup_temp_repo().await;
        let repo_path = dir.path().to_str().unwrap();

        // Create a branch via create_worktree, then remove the worktree.
        let wt_dir = tempfile::tempdir().unwrap();
        let wt_path = wt_dir.path().to_str().unwrap();
        create_worktree(
            repo_path,
            "claudette/restore-test",
            wt_path,
            None,
            None,
            CodeTrust::Trusted,
        )
        .await
        .unwrap();
        remove_worktree(repo_path, wt_path, true).await.unwrap();

        // Restore the worktree for the existing branch.
        let wt_dir2 = tempfile::tempdir().unwrap();
        let wt_path2 = wt_dir2.path().to_str().unwrap();
        let abs = restore_worktree(
            repo_path,
            "claudette/restore-test",
            wt_path2,
            CodeTrust::Trusted,
        )
        .await
        .unwrap();
        assert!(!abs.is_empty());

        // The restored worktree should be on the expected branch.
        let branch = current_branch(wt_path2).await.unwrap();
        assert_eq!(branch, "claudette/restore-test");

        // Clean up.
        remove_worktree(repo_path, wt_path2, true).await.unwrap();
    }

    #[tokio::test]
    async fn test_restore_worktree_after_manual_rm() {
        // Regression for the missing-worktree recovery banner: when the
        // user has `rm -rf`'d the worktree directory directly (without
        // going through Claudette's archive flow), Git still has the
        // stale registration in `.git/worktrees/<name>/`. A bare
        // `git worktree add <same-path>` then fails with
        // `'<path>' is a missing but locked worktree`. `restore_worktree`
        // must transparently prune the stale entry first so the recovery
        // path the new ChatErrorBanner exposes (Recreate worktree button)
        // actually works.
        let dir = setup_temp_repo().await;
        let repo_path = dir.path().to_str().unwrap();

        let wt_dir = tempfile::tempdir().unwrap();
        let wt_path = wt_dir.path().to_str().unwrap().to_string();
        create_worktree(
            repo_path,
            "claudette/manual-rm",
            &wt_path,
            None,
            None,
            CodeTrust::Trusted,
        )
        .await
        .unwrap();

        // Simulate user running `rm -rf` on the worktree directory.
        // The git registration in `.git/worktrees/...` is intentionally
        // *not* cleaned — that's exactly the broken state we're testing.
        std::fs::remove_dir_all(&wt_path).unwrap();

        // Without the prune in `restore_worktree`, this would error with
        // `'<path>' is a missing but locked worktree` and the user's
        // Recreate button would fail.
        let abs = restore_worktree(
            repo_path,
            "claudette/manual-rm",
            &wt_path,
            CodeTrust::Trusted,
        )
        .await
        .expect("restore_worktree should prune stale registration and re-add");
        assert!(!abs.is_empty());
        let branch = current_branch(&wt_path).await.unwrap();
        assert_eq!(branch, "claudette/manual-rm");

        remove_worktree(repo_path, &wt_path, true).await.unwrap();
    }

    #[tokio::test]
    async fn test_rename_branch() {
        let dir = setup_temp_repo().await;
        let path = dir.path().to_str().unwrap();

        // Create a feature branch.
        run_git(path, &["checkout", "-b", "claudette/old-name"])
            .await
            .unwrap();
        run_git(path, &["checkout", "main"]).await.unwrap();

        rename_branch(path, "claudette/old-name", "claudette/new-name")
            .await
            .unwrap();

        // Old branch should be gone, new branch should exist.
        let branches = list_branches(path).await.unwrap();
        assert!(!branches.contains(&"claudette/old-name".to_string()));
        assert!(branches.contains(&"claudette/new-name".to_string()));
    }

    #[tokio::test]
    async fn test_rename_branch_checked_out_in_worktree() {
        let dir = setup_temp_repo().await;
        let repo_path = dir.path().to_str().unwrap();

        // Create a worktree which checks out the branch.
        let wt_dir = tempfile::tempdir().unwrap();
        let wt_path = wt_dir.path().to_str().unwrap();
        create_worktree(
            repo_path,
            "claudette/feature",
            wt_path,
            None,
            None,
            CodeTrust::Trusted,
        )
        .await
        .unwrap();

        // Renaming from the worktree (where the branch is checked out) should work.
        rename_branch(wt_path, "claudette/feature", "claudette/renamed")
            .await
            .unwrap();

        let branches = list_branches(repo_path).await.unwrap();
        assert!(!branches.contains(&"claudette/feature".to_string()));
        assert!(branches.contains(&"claudette/renamed".to_string()));

        // Clean up worktree before temp dirs are dropped.
        remove_worktree(repo_path, wt_path, true).await.unwrap();
    }

    #[tokio::test]
    async fn test_rename_branch_conflict() {
        let dir = setup_temp_repo().await;
        let path = dir.path().to_str().unwrap();

        run_git(path, &["checkout", "-b", "branch-a"])
            .await
            .unwrap();
        run_git(path, &["checkout", "main"]).await.unwrap();
        run_git(path, &["checkout", "-b", "branch-b"])
            .await
            .unwrap();
        run_git(path, &["checkout", "main"]).await.unwrap();

        // Renaming branch-a to branch-b should fail (already exists).
        let result = rename_branch(path, "branch-a", "branch-b").await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_fetch_remote_no_remote() {
        // fetch_remote should succeed (best-effort) even with no remote.
        let dir = setup_temp_repo().await;
        let path = dir.path().to_str().unwrap();
        fetch_remote(path, None).await.unwrap();
    }

    #[tokio::test]
    async fn test_create_worktree_missing_base_in_initialized_repo() {
        let dir = setup_temp_repo().await;
        let path = dir.path().to_str().unwrap();
        let wt = dir.path().join("worktree");
        let err = create_worktree(
            path,
            "test-branch",
            wt.to_str().unwrap(),
            Some("origin/missing"),
            None,
            CodeTrust::Trusted,
        )
        .await
        .unwrap_err();
        assert!(err.to_string().contains("origin/missing"), "{err}");
        assert!(!err.to_string().contains("no commits"), "{err}");
        assert!(!wt.exists());
        assert!(!local_branch_exists(path, "test-branch").await.unwrap());
    }

    #[tokio::test]
    async fn test_create_worktree_empty_repo() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_str().unwrap();
        run_git(path, &["init", "-b", "main"]).await.unwrap();

        let wt = dir.path().join("worktree");
        let err = create_worktree(
            path,
            "test-branch",
            wt.to_str().unwrap(),
            None,
            None,
            CodeTrust::Trusted,
        )
        .await
        .unwrap_err();
        assert!(
            err.to_string().contains("no commits"),
            "expected 'no commits' error, got: {err}"
        );
    }

    #[test]
    fn test_worktree_create_collision_classifier() {
        assert!(is_worktree_create_collision_error(
            &GitError::CommandFailed(
                "fatal: a branch named 'user/dusty-dandelion' already exists".into(),
            ),
        ));
        assert!(is_worktree_create_collision_error(
            &GitError::CommandFailed("fatal: 'main' is already checked out at '/tmp/repo'".into(),),
        ));
        assert!(!is_worktree_create_collision_error(
            &GitError::CommandFailed("fatal: not a valid object name: origin/main".into()),
        ));
        assert!(!is_worktree_create_collision_error(&GitError::NotAGitRepo));
    }

    #[tokio::test]
    async fn test_default_branch_nonstandard_local_branch() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_str().unwrap();
        run_git(path, &["init", "-b", "trunk"]).await.unwrap();
        run_git(path, &["config", "user.email", "test@test.com"])
            .await
            .unwrap();
        run_git(path, &["config", "user.name", "Test"])
            .await
            .unwrap();
        let readme = dir.path().join("README.md");
        std::fs::write(&readme, "# test").unwrap();
        run_git(path, &["add", "-A"]).await.unwrap();
        run_git(path, &["commit", "-m", "initial"]).await.unwrap();

        let branch = default_branch(path, None).await.unwrap();
        assert_eq!(branch, "trunk");
    }

    #[tokio::test]
    async fn test_get_remote_url_no_remote() {
        let dir = setup_temp_repo().await;
        let path = dir.path().to_str().unwrap();
        let err = get_remote_url(path, None).await.unwrap_err();
        assert!(
            err.to_string().contains("No remote configured"),
            "expected 'No remote configured', got: {err}"
        );
    }

    #[tokio::test]
    async fn test_create_worktree_with_remote() {
        // Set up a bare "remote" and a clone that tracks it.
        let remote_dir = tempfile::tempdir().unwrap();
        let remote_path = remote_dir.path().to_str().unwrap();
        run_git(remote_path, &["init", "--bare", "-b", "main"])
            .await
            .unwrap();

        // Clone from bare remote.
        let clone_dir = tempfile::tempdir().unwrap();
        let clone_path = clone_dir.path().to_str().unwrap();
        let output = crate::process::command(crate::git::resolve_git_path_blocking())
            .args(["clone", remote_path, clone_path])
            .output()
            .await
            .unwrap();
        assert!(output.status.success(), "clone failed");

        // Configure user for clone.
        run_git(clone_path, &["config", "user.email", "test@test.com"])
            .await
            .unwrap();
        run_git(clone_path, &["config", "user.name", "Test"])
            .await
            .unwrap();

        // Push an initial commit.
        let file = clone_dir.path().join("a.txt");
        std::fs::write(&file, "v1").unwrap();
        run_git(clone_path, &["add", "-A"]).await.unwrap();
        run_git(clone_path, &["commit", "-m", "v1"]).await.unwrap();
        run_git(clone_path, &["push", "origin", "main"])
            .await
            .unwrap();

        // Record the clone's current HEAD.
        let clone_head = run_git(clone_path, &["rev-parse", "origin/main"])
            .await
            .unwrap();

        // Push a new commit directly to the bare remote via a temp worktree.
        let pusher = tempfile::tempdir().unwrap();
        let pusher_path = pusher.path().to_str().unwrap();
        let out = crate::process::command(crate::git::resolve_git_path_blocking())
            .args(["clone", remote_path, pusher_path])
            .output()
            .await
            .unwrap();
        assert!(out.status.success());
        run_git(pusher_path, &["config", "user.email", "test@test.com"])
            .await
            .unwrap();
        run_git(pusher_path, &["config", "user.name", "Test"])
            .await
            .unwrap();
        std::fs::write(pusher.path().join("b.txt"), "v2").unwrap();
        run_git(pusher_path, &["add", "-A"]).await.unwrap();
        run_git(pusher_path, &["commit", "-m", "v2"]).await.unwrap();
        run_git(pusher_path, &["push", "origin", "main"])
            .await
            .unwrap();

        // At this point the clone's origin/main is stale (v1), remote has v2.
        // create_worktree should fetch and branch from the latest commit.
        let wt_dir = tempfile::tempdir().unwrap();
        let wt_path = wt_dir.path().to_str().unwrap();
        create_worktree(
            clone_path,
            "test/fresh-branch",
            wt_path,
            None,
            None,
            CodeTrust::Trusted,
        )
        .await
        .unwrap();

        // The worktree's HEAD should be the new v2 commit, not the stale v1.
        let wt_head = run_git(wt_path, &["rev-parse", "HEAD"]).await.unwrap();
        assert_ne!(
            wt_head, clone_head,
            "worktree should be based on the latest remote commit, not the stale one"
        );

        // The new branch must NOT track the remote base — branching off
        // `origin/main` should not silently set it as upstream.
        let upstream = run_git(
            wt_path,
            &[
                "rev-parse",
                "--abbrev-ref",
                "--symbolic-full-name",
                "@{upstream}",
            ],
        )
        .await;
        assert!(
            upstream.is_err(),
            "expected no upstream to be configured, but got: {upstream:?}"
        );

        // Clean up.
        remove_worktree(clone_path, wt_path, true).await.unwrap();
    }

    #[tokio::test]
    async fn test_list_worktrees() {
        let dir = setup_temp_repo().await;
        let repo_path = dir.path().to_str().unwrap();

        // Initially just the main worktree.
        let wts = list_worktrees(repo_path).await.unwrap();
        assert_eq!(wts.len(), 1);
        assert_eq!(wts[0].branch.as_deref(), Some("main"));
        assert!(!wts[0].is_bare);

        // Add two linked worktrees.
        let wt1 = tempfile::tempdir().unwrap();
        let wt2 = tempfile::tempdir().unwrap();
        create_worktree(
            repo_path,
            "feature-a",
            wt1.path().to_str().unwrap(),
            None,
            None,
            CodeTrust::Trusted,
        )
        .await
        .unwrap();
        create_worktree(
            repo_path,
            "feature-b",
            wt2.path().to_str().unwrap(),
            None,
            None,
            CodeTrust::Trusted,
        )
        .await
        .unwrap();

        let wts = list_worktrees(repo_path).await.unwrap();
        assert_eq!(wts.len(), 3);

        let branches: Vec<_> = wts.iter().filter_map(|w| w.branch.as_deref()).collect();
        assert!(branches.contains(&"main"));
        assert!(branches.contains(&"feature-a"));
        assert!(branches.contains(&"feature-b"));

        // All should have non-empty head SHAs and paths.
        for wt in &wts {
            assert!(!wt.head.is_empty());
            assert!(!wt.path.is_empty());
        }

        // Clean up.
        remove_worktree(repo_path, wt1.path().to_str().unwrap(), true)
            .await
            .unwrap();
        remove_worktree(repo_path, wt2.path().to_str().unwrap(), true)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn test_create_worktree_from_ref_anchors_to_commit() {
        let dir = setup_temp_repo().await;
        let repo_path = dir.path().to_str().unwrap();
        let file = dir.path().join("data.txt");

        // Commit v1 and capture hash.
        std::fs::write(&file, "v1").unwrap();
        run_git(repo_path, &["add", "-A"]).await.unwrap();
        run_git(repo_path, &["commit", "-m", "v1"]).await.unwrap();
        let hash1 = run_git(repo_path, &["rev-parse", "HEAD"]).await.unwrap();

        // Commit v2 on main.
        std::fs::write(&file, "v2").unwrap();
        run_git(repo_path, &["add", "-A"]).await.unwrap();
        run_git(repo_path, &["commit", "-m", "v2"]).await.unwrap();

        // Fork from the v1 commit — worktree should see "v1" not "v2".
        let fork_dir = tempfile::tempdir().unwrap();
        let fork_path = fork_dir.path().to_str().unwrap();
        let out =
            create_worktree_from_ref(repo_path, "forked", fork_path, &hash1, CodeTrust::Trusted)
                .await
                .unwrap();
        assert!(!out.is_empty());

        let forked_file = fork_dir.path().join("data.txt");
        assert_eq!(std::fs::read_to_string(&forked_file).unwrap(), "v1");

        let forked_head = run_git(fork_path, &["rev-parse", "HEAD"]).await.unwrap();
        assert_eq!(forked_head, hash1);

        // Forked branch must NOT track any upstream — checkpoint forks are
        // local-only by design.
        let upstream = run_git(
            fork_path,
            &[
                "rev-parse",
                "--abbrev-ref",
                "--symbolic-full-name",
                "@{upstream}",
            ],
        )
        .await;
        assert!(
            upstream.is_err(),
            "expected no upstream to be configured, but got: {upstream:?}"
        );

        remove_worktree(repo_path, fork_path, true).await.unwrap();
    }

    #[tokio::test]
    async fn test_list_worktrees_bare_repo() {
        let dir = tempfile::tempdir().unwrap();
        let bare_path = dir.path().to_str().unwrap();
        run_git(bare_path, &["init", "--bare", "-b", "main"])
            .await
            .unwrap();

        // Bare repos should return at least the main entry with is_bare=true.
        // Note: bare repos with no commits may have limited output, but should
        // not error.
        let result = list_worktrees(bare_path).await;
        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_commits_since_captures_new_commits_with_numstat() {
        let dir = setup_temp_repo().await;
        let path = dir.path().to_str().unwrap();

        // Note the time BEFORE making new commits.
        let since = run_git(path, &["log", "-1", "--pretty=format:%aI"])
            .await
            .unwrap();

        // Two new commits: one adds lines, one deletes.
        let f1 = dir.path().join("a.txt");
        std::fs::write(&f1, "one\ntwo\nthree\n").unwrap();
        run_git(path, &["add", "-A"]).await.unwrap();
        run_git(path, &["commit", "-m", "add a.txt"]).await.unwrap();

        std::fs::write(&f1, "one\n").unwrap();
        run_git(path, &["add", "-A"]).await.unwrap();
        run_git(path, &["commit", "-m", "shrink a.txt"])
            .await
            .unwrap();

        let commits = commits_since(path, &since).await.unwrap();
        // --since is inclusive by timestamp, so the initial commit might or
        // might not appear depending on second resolution. Assert we got at
        // least the two new ones with numstat populated.
        assert!(commits.len() >= 2);
        let total_adds: i64 = commits.iter().map(|c| c.additions).sum();
        let total_dels: i64 = commits.iter().map(|c| c.deletions).sum();
        assert!(total_adds >= 3, "expected >=3 additions, got {total_adds}");
        assert!(total_dels >= 2, "expected >=2 deletions, got {total_dels}");
        for c in &commits {
            assert!(!c.hash.is_empty());
            assert!(!c.committed_at.is_empty());
        }
    }

    #[tokio::test]
    async fn test_commits_since_empty_when_nothing_new() {
        let dir = setup_temp_repo().await;
        let path = dir.path().to_str().unwrap();
        // Use a future timestamp so no commits qualify.
        let commits = commits_since(path, "2099-01-01T00:00:00Z").await.unwrap();
        assert!(commits.is_empty());
    }

    #[tokio::test]
    async fn test_commits_since_handles_binary_files() {
        let dir = setup_temp_repo().await;
        let path = dir.path().to_str().unwrap();

        let since = run_git(path, &["log", "-1", "--pretty=format:%aI"])
            .await
            .unwrap();

        // Commit a binary file (contains null bytes) — git --numstat emits
        // "-\t-\t<path>" for these, which must parse as 0 adds / 0 dels but
        // still bump files_changed.
        let bin = dir.path().join("data.bin");
        std::fs::write(&bin, [0u8, 1, 2, 3, 0, 5, 6, 0, 255]).unwrap();
        run_git(path, &["add", "-A"]).await.unwrap();
        run_git(path, &["commit", "-m", "add binary"])
            .await
            .unwrap();
        let bin_hash = run_git(path, &["rev-parse", "HEAD"]).await.unwrap();

        let commits = commits_since(path, &since).await.unwrap();
        let bin_commit = commits
            .iter()
            .find(|c| c.hash == bin_hash)
            .expect("binary commit should appear in results");
        assert_eq!(bin_commit.additions, 0, "binary file adds must be 0");
        assert_eq!(bin_commit.deletions, 0, "binary file dels must be 0");
        assert_eq!(
            bin_commit.files_changed, 1,
            "binary file must still count toward files_changed"
        );
    }

    #[test]
    fn test_ensure_utc_tz() {
        // Already-qualified strings pass through unchanged.
        assert_eq!(
            ensure_utc_tz("2026-04-18T03:36:10Z"),
            "2026-04-18T03:36:10Z"
        );
        assert_eq!(
            ensure_utc_tz("2026-04-18T03:36:10+00:00"),
            "2026-04-18T03:36:10+00:00"
        );
        assert_eq!(
            ensure_utc_tz("2026-04-17T23:36:10-04:00"),
            "2026-04-17T23:36:10-04:00"
        );
        assert_eq!(
            ensure_utc_tz("2026-04-18T03:36:10+0000"),
            "2026-04-18T03:36:10+0000"
        );
        // Naive SQLite format gets a UTC suffix.
        assert_eq!(
            ensure_utc_tz("2026-04-18 03:36:10"),
            "2026-04-18 03:36:10 UTC"
        );
        assert_eq!(
            ensure_utc_tz("2026-04-18T03:36:10"),
            "2026-04-18T03:36:10 UTC"
        );
    }

    // -----------------------------------------------------------------------
    // resolve_git_path_inner tests
    // -----------------------------------------------------------------------

    /// Happy path on Unix: process PATH hit wins before any fallback is
    /// consulted.
    #[cfg(unix)]
    #[test]
    fn test_resolve_git_process_path_wins_unix() {
        let result = resolve_git_path_inner(
            Some(PathBuf::from("/home/user")),
            Some(OsString::from("/usr/bin:/usr/local/bin")),
            |p| p == Path::new("/usr/bin/git"),
        );
        assert_eq!(result, OsString::from("/usr/bin/git"));
    }

    /// Fallback to a well-known system location when PATH misses.
    #[cfg(unix)]
    #[test]
    fn test_resolve_git_falls_back_system_unix() {
        let result = resolve_git_path_inner(None, None, |p| p == Path::new("/usr/local/bin/git"));
        assert_eq!(result, OsString::from("/usr/local/bin/git"));
    }

    /// Last resort: nothing exists anywhere — we return the bare name so
    /// the caller can surface a legible "git not installed" error instead
    /// of a phantom absolute path.
    #[cfg(unix)]
    #[test]
    fn test_resolve_git_falls_back_bare_name_unix() {
        let result = resolve_git_path_inner(None, None, |_| false);
        assert_eq!(result, OsString::from("git"));
    }

    /// On Windows, Git for Windows is by far the most likely install; its
    /// default location is `C:\Program Files\Git\cmd\git.exe` regardless
    /// of whether the user ran the x64 or ARM64 installer.
    #[cfg(windows)]
    #[test]
    fn test_resolve_git_falls_back_program_files_windows() {
        let expected = Path::new(r"C:\Program Files\Git\cmd\git.exe");
        let result = resolve_git_path_inner(None, None, |p| p == expected);
        assert_eq!(result, expected.as_os_str().to_os_string());
    }

    /// Scoop installs git under `%USERPROFILE%\scoop\apps\git\current\cmd`.
    /// Users who prefer Scoop shouldn't have to install Git for Windows
    /// just to use claudette.
    #[cfg(windows)]
    #[test]
    fn test_resolve_git_falls_back_scoop_windows() {
        let home = PathBuf::from(r"C:\Users\user");
        let expected = home.join(r"scoop\apps\git\current\cmd\git.exe");
        let expected_clone = expected.clone();
        let result = resolve_git_path_inner(Some(home), None, move |p| p == expected_clone);
        assert_eq!(result, expected.into_os_string());
    }

    /// Last-resort on Windows must be `git.exe`, not `git` — a bare `"git"`
    /// handed to `CreateProcessW` without PATHEXT completion would fail.
    #[cfg(windows)]
    #[test]
    fn test_resolve_git_bare_name_is_exe_on_windows() {
        let result = resolve_git_path_inner(None, None, |_| false);
        assert_eq!(result, OsString::from("git.exe"));
    }

    // -----------------------------------------------------------------------
    // Executable-bit check on Unix
    //
    // Regression guard: `is_executable_file` must reject regular files that
    // lack the execute bit. Without this, a non-exec placeholder earlier on
    // PATH (empty script left behind by a broken package upgrade, a build
    // artefact like `/target/git/Cargo.toml`, etc.) would beat the real
    // binary and poison the `OnceLock` cache — every subsequent git call
    // would then fail with `PermissionDenied`.
    // -----------------------------------------------------------------------

    #[cfg(unix)]
    #[test]
    fn is_executable_file_rejects_non_exec_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let placeholder = dir.path().join("git");
        std::fs::write(&placeholder, b"").unwrap();
        // Readable/writable but not executable — the exact shape of a
        // "leftover wrapper" file.
        std::fs::set_permissions(&placeholder, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(
            !is_executable_file(&placeholder),
            "non-exec regular file must be rejected",
        );
    }

    #[cfg(unix)]
    #[test]
    fn is_executable_file_accepts_exec_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("git");
        std::fs::write(&real, b"#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(
            is_executable_file(&real),
            "regular file with exec bit set must be accepted",
        );
    }

    /// End-to-end guard: with the production `is_executable_file` predicate
    /// wired in, a non-exec placeholder earlier in PATH must be skipped in
    /// favour of a real binary later in PATH. Before the executability
    /// check, `resolve_git_path_inner` returned the placeholder because
    /// `Path::is_file` was true, which is exactly the caching hazard we
    /// are guarding against.
    #[cfg(unix)]
    #[test]
    fn resolve_git_skips_non_executable_placeholder() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();

        let broken_dir = dir.path().join("broken");
        let real_dir = dir.path().join("real");
        std::fs::create_dir(&broken_dir).unwrap();
        std::fs::create_dir(&real_dir).unwrap();

        // Non-exec placeholder — what a corrupted install leaves behind.
        let broken = broken_dir.join("git");
        std::fs::write(&broken, b"").unwrap();
        std::fs::set_permissions(&broken, std::fs::Permissions::from_mode(0o644)).unwrap();

        // Real executable further down PATH.
        let real = real_dir.join("git");
        std::fs::write(&real, b"#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o755)).unwrap();

        let path = std::env::join_paths([&broken_dir, &real_dir]).unwrap();
        let resolved = resolve_git_path_inner(None, Some(path), is_executable_file);
        assert_eq!(
            resolved,
            real.into_os_string(),
            "resolver must skip the non-exec placeholder and pick the real binary",
        );
    }
}

#[cfg(test)]
mod blob_at_revision_tests {
    use super::*;
    use tempfile::tempdir;

    fn git_cmd(dir: &Path, args: &[&str]) -> String {
        let out = crate::process::std_command("git")
            .current_dir(dir)
            .args(args)
            .output()
            .expect("run git");
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    }

    fn init_repo(dir: &Path) {
        git_cmd(dir, &["init", "-q", "-b", "main"]);
        git_cmd(dir, &["config", "user.email", "t@t"]);
        git_cmd(dir, &["config", "user.name", "t"]);
    }

    #[tokio::test]
    async fn returns_committed_text_for_tracked_file() {
        let tmp = tempdir().unwrap();
        init_repo(tmp.path());
        std::fs::write(tmp.path().join("a.txt"), "hello\nworld\n").unwrap();
        git_cmd(tmp.path(), &["add", "a.txt"]);
        git_cmd(tmp.path(), &["commit", "-q", "-m", "init"]);

        let result = read_blob_at_revision(tmp.path().to_str().unwrap(), "a.txt", "HEAD")
            .await
            .expect("read");
        assert!(result.exists_at_revision);
        assert_eq!(result.content.as_deref(), Some("hello\nworld\n"));
    }

    #[tokio::test]
    async fn returns_not_at_head_for_untracked_file() {
        let tmp = tempdir().unwrap();
        init_repo(tmp.path());
        std::fs::write(tmp.path().join("seed.txt"), "x").unwrap();
        git_cmd(tmp.path(), &["add", "seed.txt"]);
        git_cmd(tmp.path(), &["commit", "-q", "-m", "init"]);

        std::fs::write(tmp.path().join("new.txt"), "fresh\n").unwrap();
        let result = read_blob_at_revision(tmp.path().to_str().unwrap(), "new.txt", "HEAD")
            .await
            .expect("read");
        assert!(!result.exists_at_revision);
        assert!(result.content.is_none());
    }

    #[tokio::test]
    async fn returns_not_at_head_for_staged_only_file() {
        let tmp = tempdir().unwrap();
        init_repo(tmp.path());
        std::fs::write(tmp.path().join("seed.txt"), "x").unwrap();
        git_cmd(tmp.path(), &["add", "seed.txt"]);
        git_cmd(tmp.path(), &["commit", "-q", "-m", "init"]);

        std::fs::write(tmp.path().join("staged.txt"), "staged\n").unwrap();
        git_cmd(tmp.path(), &["add", "staged.txt"]);

        let result = read_blob_at_revision(tmp.path().to_str().unwrap(), "staged.txt", "HEAD")
            .await
            .expect("read");
        assert!(!result.exists_at_revision);
        assert!(result.content.is_none());
    }

    #[tokio::test]
    async fn returns_none_content_for_binary_blob() {
        let tmp = tempdir().unwrap();
        init_repo(tmp.path());
        let bytes: Vec<u8> = vec![
            0xFF, 0x00, 0x01, 0x02, b'h', b'i', 0x00, 0xEE, 0, 1, 2, 3, 4, 5, 6, 7,
        ];
        std::fs::write(tmp.path().join("blob.bin"), &bytes).unwrap();
        git_cmd(tmp.path(), &["add", "blob.bin"]);
        git_cmd(tmp.path(), &["commit", "-q", "-m", "init"]);

        let result = read_blob_at_revision(tmp.path().to_str().unwrap(), "blob.bin", "HEAD")
            .await
            .expect("read");
        assert!(result.exists_at_revision);
        assert!(result.content.is_none());
    }

    #[tokio::test]
    async fn errors_in_non_git_directory() {
        let tmp = tempdir().unwrap();
        std::fs::write(tmp.path().join("a.txt"), "hi").unwrap();
        let result = read_blob_at_revision(tmp.path().to_str().unwrap(), "a.txt", "HEAD").await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn skips_materializing_oversized_blob() {
        let tmp = tempdir().unwrap();
        init_repo(tmp.path());
        // One byte over the cap — size check fires before binary detection,
        // so any bytes work.
        let bytes = vec![b'a'; (MAX_BLOB_AT_REVISION_BYTES + 1) as usize];
        std::fs::write(tmp.path().join("big.txt"), &bytes).unwrap();
        git_cmd(tmp.path(), &["add", "big.txt"]);
        git_cmd(tmp.path(), &["commit", "-q", "-m", "init"]);

        let result = read_blob_at_revision(tmp.path().to_str().unwrap(), "big.txt", "HEAD")
            .await
            .expect("read");
        assert!(result.exists_at_revision);
        assert!(result.content.is_none());
    }

    #[tokio::test]
    async fn read_blob_at_revision_with_sha_returns_blob() {
        let tmp = tempdir().unwrap();
        init_repo(tmp.path());
        std::fs::write(tmp.path().join("a.txt"), "hello\n").unwrap();
        git_cmd(tmp.path(), &["add", "a.txt"]);
        git_cmd(tmp.path(), &["commit", "-q", "-m", "init"]);

        let sha = git_cmd(tmp.path(), &["rev-parse", "HEAD"])
            .trim()
            .to_string();

        let result = read_blob_at_revision(tmp.path().to_str().unwrap(), "a.txt", &sha)
            .await
            .expect("read");
        assert!(result.exists_at_revision);
        assert_eq!(result.content.as_deref(), Some("hello\n"));
    }

    #[tokio::test]
    async fn read_blob_at_revision_rejects_non_head_non_sha_inputs() {
        let tmp = tempdir().unwrap();
        init_repo(tmp.path());
        std::fs::write(tmp.path().join("a.txt"), "x\n").unwrap();
        git_cmd(tmp.path(), &["add", "a.txt"]);
        git_cmd(tmp.path(), &["commit", "-q", "-m", "init"]);

        for bad in ["main", "HEAD~1", "; rm -rf /", "refs/heads/main", ""] {
            let err = read_blob_at_revision(tmp.path().to_str().unwrap(), "a.txt", bad)
                .await
                .expect_err(&format!("expected error for revision {bad:?}"));
            assert!(
                matches!(err, GitError::CommandFailed(_)),
                "expected CommandFailed for {bad:?}, got {err:?}"
            );
        }
    }

    #[tokio::test]
    async fn read_blob_at_revision_rejects_short_sha() {
        let tmp = tempdir().unwrap();
        init_repo(tmp.path());
        std::fs::write(tmp.path().join("a.txt"), "x\n").unwrap();
        git_cmd(tmp.path(), &["add", "a.txt"]);
        git_cmd(tmp.path(), &["commit", "-q", "-m", "init"]);

        let short = "abc1234"; // 7 hex chars — valid in git, but our allow-list rejects.
        let err = read_blob_at_revision(tmp.path().to_str().unwrap(), "a.txt", short)
            .await
            .expect_err("short sha must be rejected");
        assert!(matches!(err, GitError::CommandFailed(_)));
    }

    #[tokio::test]
    async fn create_worktree_from_local_branch_with_slash_in_name() {
        let tmp = tempdir().unwrap();
        init_repo(tmp.path());
        std::fs::write(tmp.path().join("README.md"), "# base\n").unwrap();
        git_cmd(tmp.path(), &["add", "README.md"]);
        git_cmd(tmp.path(), &["commit", "-q", "-m", "initial"]);

        // Create a local branch whose name contains a slash (like an integration
        // branch `feat/integration`) and add a commit on it.
        git_cmd(tmp.path(), &["checkout", "-q", "-b", "feat/integration"]);
        std::fs::write(tmp.path().join("integrated.txt"), "from integration\n").unwrap();
        git_cmd(tmp.path(), &["add", "integrated.txt"]);
        git_cmd(tmp.path(), &["commit", "-q", "-m", "integration commit"]);
        let integration_sha = git_cmd(tmp.path(), &["rev-parse", "HEAD"])
            .trim()
            .to_string();

        // Switch back to main so `feat/integration` is a non-HEAD local branch.
        git_cmd(tmp.path(), &["checkout", "-q", "main"]);

        let wt_parent = tempdir().unwrap();
        let wt_path = wt_parent.path().join("worker-1");
        let created = create_worktree(
            tmp.path().to_str().unwrap(),
            "worker/task-1",
            wt_path.to_str().unwrap(),
            Some("feat/integration"),
            None,
            CodeTrust::Trusted,
        )
        .await
        .expect("create_worktree from local branch with slash must succeed");

        let wt_head = head_commit(&created).await.unwrap();
        assert_eq!(wt_head, integration_sha);
        assert_eq!(
            std::fs::read_to_string(std::path::Path::new(&created).join("integrated.txt")).unwrap(),
            "from integration\n"
        );
    }
}
