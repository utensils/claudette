//! A workspace's changes for remote clients (the phone's Changes screen):
//! its commits against its base, churn across many workspaces at once, its
//! pull request and checks, and opening a pull request exactly once.
//!
//! Both hosts call these. Reading a pull request and opening one go
//! through the desktop's own SCM flow (`src-tauri/src/commands/scm.rs`),
//! reached here through [`PullRequestHost`]; the headless server has no
//! SCM plugin host and does not serve them.

use std::collections::HashMap;
use std::future::Future;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::OpsError;
use crate::db::Database;
use crate::model::WorkspaceStatus;
use crate::scm::types::{CiCheck, CiOverallStatus, PrState, PullRequest, derive_overall_ci_status};
use crate::scm::workspace_pr::NewPullRequest;

/// Commits returned when the caller names no `limit`.
pub const DEFAULT_COMMIT_LIMIT: usize = 100;
/// The most commits one call returns.
pub const MAX_COMMIT_LIMIT: usize = 500;
/// The most workspaces one churn call may name.
pub const MAX_CHURN_WORKSPACES: usize = 500;

/// One commit on a workspace's branch, with its line churn.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitSummary {
    pub hash: String,
    pub short_hash: String,
    pub subject: String,
    pub author: String,
    /// Committer date, RFC 3339 (as `load_diff_files`' commits).
    pub date: String,
    pub additions: u64,
    pub deletions: u64,
    pub files_changed: u32,
}

/// A workspace's commits since its merge base, newest first.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceCommits {
    pub merge_base: String,
    pub commits: Vec<CommitSummary>,
    /// More commits exist than `limit` allowed.
    pub truncated: bool,
}

/// The `workspace_id` param. Only this spelling is read, and the scope
/// check covers it.
pub fn workspace_id(params: &Value) -> Result<String, OpsError> {
    match params.get("workspace_id").and_then(Value::as_str) {
        Some(id) if !id.is_empty() => Ok(id.to_string()),
        _ => Err(OpsError::Validation("workspace_id is required".into())),
    }
}

/// The optional `limit` param: [`DEFAULT_COMMIT_LIMIT`] when absent,
/// between 1 and [`MAX_COMMIT_LIMIT`] otherwise.
pub fn commit_limit(params: &Value) -> Result<usize, OpsError> {
    match params.get("limit") {
        None | Some(Value::Null) => Ok(DEFAULT_COMMIT_LIMIT),
        Some(v) => match v.as_u64() {
            Some(n) if n >= 1 && n <= MAX_COMMIT_LIMIT as u64 => Ok(n as usize),
            _ => Err(OpsError::Validation(format!(
                "limit must be a whole number from 1 to {MAX_COMMIT_LIMIT}"
            ))),
        },
    }
}

/// The commits on `workspace_id`'s branch since its merge base with the
/// repository's base branch (the merge base `load_diff_files` uses), with
/// per-commit churn, newest first, at most `limit`.
///
/// Not `async`: the database is read before the returned future, which
/// holds no `&Database` (see `diff::resolve_workspace_merge_base`).
pub fn workspace_commits(
    db: &Database,
    workspace_id: &str,
    limit: usize,
) -> impl Future<Output = Result<WorkspaceCommits, OpsError>> + Send {
    let base = crate::diff::resolve_workspace_merge_base(db, workspace_id);
    async move {
        let (merge_base, worktree) = base.await.map_err(|e| match e.as_str() {
            "Workspace not found" => OpsError::NotFound(e),
            _ => OpsError::Other(e),
        })?;
        let raw = git_log_numstat(&worktree, &merge_base, limit + 1).await?;
        let mut commits = parse_log_numstat(&raw);
        let truncated = commits.len() > limit;
        commits.truncate(limit);
        Ok(WorkspaceCommits {
            merge_base,
            commits,
            truncated,
        })
    }
}

/// `git log` is killed after this long (the child dies with its future).
const GIT_LOG_TIMEOUT: Duration = Duration::from_secs(30);

const RECORD: char = '\x1e';
const FIELD: char = '\x1f';

pub(crate) async fn git_log_numstat(
    worktree: &str,
    merge_base: &str,
    max: usize,
) -> Result<String, OpsError> {
    let range = format!("{merge_base}..HEAD");
    let max = format!("--max-count={max}");
    let mut cmd = crate::code_trust::git_guard::command_in(worktree)
        .await
        .map_err(|e| OpsError::Other(format!("git log failed to start: {e}")))?;
    crate::env::enriched_env().apply(&mut cmd);
    // `log.showSignature` would run the user's `gpg.program`, which the guard
    // does not cover, and mix its output into the log.
    cmd.args(["log", "--no-color", "--no-show-signature", "--numstat"])
        .arg("--format=%x1e%H%x1f%h%x1f%s%x1f%an%x1f%cI")
        .arg(&max)
        .arg(&range)
        .arg("--")
        .kill_on_drop(true);
    let output = tokio::time::timeout(GIT_LOG_TIMEOUT, cmd.output())
        .await
        .map_err(|_| OpsError::Other("git log took too long".into()))?
        .map_err(|e| OpsError::Other(format!("git log failed to start: {e}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        return Err(OpsError::Other(format!("git log failed: {stderr}")));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Parse `git log --numstat` in the format [`git_log_numstat`] asks for.
/// A binary file counts as changed with no lines.
fn parse_log_numstat(raw: &str) -> Vec<CommitSummary> {
    let mut commits = Vec::new();
    for record in raw.split(RECORD) {
        let mut lines = record.lines();
        let Some(header) = lines.next() else { continue };
        let fields: Vec<&str> = header.splitn(5, FIELD).collect();
        let [hash, short_hash, subject, author, date] = fields[..] else {
            continue;
        };
        let mut commit = CommitSummary {
            hash: hash.to_string(),
            short_hash: short_hash.to_string(),
            subject: subject.to_string(),
            author: author.to_string(),
            date: date.to_string(),
            additions: 0,
            deletions: 0,
            files_changed: 0,
        };
        for line in lines.filter(|l| !l.trim().is_empty()) {
            let mut parts = line.splitn(3, '\t');
            let (Some(added), Some(deleted), Some(_path)) =
                (parts.next(), parts.next(), parts.next())
            else {
                continue;
            };
            commit.additions += added.parse::<u64>().unwrap_or(0);
            commit.deletions += deleted.parse::<u64>().unwrap_or(0);
            commit.files_changed += 1;
        }
        commits.push(commit);
    }
    commits
}

/// Lines added and removed in a workspace by its agents' commits: the
/// figures the desktop's workspace cards show (`get_workspace_metrics_batch`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceChurn {
    pub workspace_id: String,
    pub additions: u64,
    pub deletions: u64,
    pub commits: u32,
}

/// The `workspace_ids` param: a non-empty array of at most
/// [`MAX_CHURN_WORKSPACES`] ids, duplicates dropped, order kept.
pub fn churn_workspace_ids(params: &Value) -> Result<Vec<String>, OpsError> {
    let invalid = || {
        OpsError::Validation(format!(
            "workspace_ids must be a list of 1 to {MAX_CHURN_WORKSPACES} workspace ids"
        ))
    };
    let list = params
        .get("workspace_ids")
        .and_then(Value::as_array)
        .ok_or_else(invalid)?;
    if list.is_empty() || list.len() > MAX_CHURN_WORKSPACES {
        return Err(invalid());
    }
    let mut ids: Vec<String> = Vec::with_capacity(list.len());
    for v in list {
        let id = v.as_str().filter(|s| !s.is_empty()).ok_or_else(invalid)?;
        if !ids.iter().any(|i| i == id) {
            ids.push(id.to_string());
        }
    }
    Ok(ids)
}

/// Churn for each of `ids`, in order, from one query. An id with no
/// commits (or no workspace) reads as zero, as on the desktop. Rows carry
/// `workspace_id`, so a scoped caller's result is filtered row by row.
pub fn workspace_churn(db_path: &Path, ids: &[String]) -> Result<Vec<WorkspaceChurn>, OpsError> {
    let metrics = crate::metrics::workspace_metrics_batch(db_path, ids)?;
    Ok(ids
        .iter()
        .map(|id| {
            let m = metrics.get(id).cloned().unwrap_or_default();
            WorkspaceChurn {
                workspace_id: id.clone(),
                additions: m.additions,
                deletions: m.deletions,
                commits: m.commits_count,
            }
        })
        .collect())
}

/// A workspace's pull request (if its branch has one) and that pull
/// request's checks, as the desktop's SCM panel shows them.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PrStatus {
    pub workspace_id: String,
    /// The SCM provider plugin, `None` when no provider matches the repo.
    pub provider: Option<String>,
    pub pull_request: Option<PullRequest>,
    pub checks: Vec<CiCheck>,
    /// Overall status of `checks` (pending wins, then failure); the pull
    /// request's own rollup when there are no checks; `None` without both.
    pub ci_status: Option<CiOverallStatus>,
    /// The provider's last error; earlier data may still be shown.
    pub error: Option<String>,
}

impl PrStatus {
    pub fn new(
        workspace_id: String,
        provider: Option<String>,
        pull_request: Option<PullRequest>,
        checks: Vec<CiCheck>,
        error: Option<String>,
    ) -> Self {
        let ci_status = derive_overall_ci_status(&checks)
            .or_else(|| pull_request.as_ref().and_then(|pr| pr.ci_status.clone()));
        Self {
            workspace_id,
            provider,
            pull_request,
            checks,
            ci_status,
            error,
        }
    }
}

/// Longest title accepted (GitHub's limit).
const MAX_TITLE_CHARS: usize = 256;
/// Largest body accepted, in bytes (GitHub's limit is 65,536 characters).
const MAX_BODY_BYTES: usize = 65_536;
const MAX_BASE_BYTES: usize = 255;

/// The `title`, `body`, `base` and `draft` params. Every one is required:
/// the host never invents them.
pub fn new_pull_request(params: &Value) -> Result<NewPullRequest, OpsError> {
    let text = |key: &str| {
        params
            .get(key)
            .and_then(Value::as_str)
            .ok_or_else(|| OpsError::Validation(format!("{key} is required")))
    };
    let title = text("title")?.trim();
    if title.is_empty() || title.chars().count() > MAX_TITLE_CHARS {
        return Err(OpsError::Validation(format!(
            "title must be 1 to {MAX_TITLE_CHARS} characters"
        )));
    }
    let body = text("body")?;
    if body.len() > MAX_BODY_BYTES {
        return Err(OpsError::Validation("body is too long".into()));
    }
    let base = text("base")?;
    if base.is_empty()
        || base.len() > MAX_BASE_BYTES
        || base.starts_with('-')
        || base.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(OpsError::Validation("base is not a branch name".into()));
    }
    let draft = params
        .get("draft")
        .and_then(Value::as_bool)
        .ok_or_else(|| OpsError::Validation("draft is required".into()))?;
    Ok(NewPullRequest {
        title: title.to_string(),
        body: body.to_string(),
        base: base.to_string(),
        draft,
    })
}

/// Whether a pull request still stands in the way of opening another.
fn is_open(pr: &PullRequest) -> bool {
    matches!(pr.state, PrState::Open | PrState::Draft)
}

/// What a fresh lookup says about the branch's pull request, from the
/// desktop's SCM detail: an open one wins (even beside an error, it is
/// still there); otherwise an error means "could not tell".
pub fn pr_lookup(
    pull_request: Option<PullRequest>,
    error: Option<String>,
) -> Result<Option<PullRequest>, String> {
    match (pull_request, error) {
        (Some(pr), _) if is_open(&pr) => Ok(Some(pr)),
        (_, Some(error)) => Err(error),
        (pr, None) => Ok(pr),
    }
}

/// A workspace a pull request may be opened for: it exists, is Active,
/// and its worktree is on disk. Only [`active_workspace`] makes one, so
/// [`create_pull_request_once`] cannot run (or create a gate) for an id
/// that was not checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActiveWorkspace {
    id: String,
}

impl ActiveWorkspace {
    pub fn id(&self) -> &str {
        &self.id
    }
}

/// Check `workspace_id` may have a pull request opened for it. An archived
/// workspace has no worktree, and the desktop's SCM flow would then run
/// the provider in the repository's main checkout, whose branch is not the
/// workspace's: refused, fail closed.
pub fn active_workspace(db: &Database, workspace_id: &str) -> Result<ActiveWorkspace, OpsError> {
    let ws = db
        .list_workspaces()?
        .into_iter()
        .find(|w| w.id == workspace_id)
        .ok_or_else(|| OpsError::NotFound("Workspace not found".into()))?;
    let has_worktree = ws
        .worktree_path
        .as_deref()
        .is_some_and(|p| Path::new(p).is_dir());
    if ws.status != WorkspaceStatus::Active || !has_worktree {
        return Err(OpsError::Validation(
            "Workspace is archived or has no worktree, so no pull request can be opened for it"
                .into(),
        ));
    }
    Ok(ActiveWorkspace { id: ws.id })
}

/// The host's SCM flow, as [`create_pull_request_once`] needs it.
pub trait PullRequestHost: Sync {
    /// The workspace branch's pull request, looked up fresh (not from a
    /// cache): `Ok(None)` when it has none, `Err` when the provider could
    /// not tell.
    fn current_pull_request(
        &self,
        workspace_id: &str,
    ) -> impl Future<Output = Result<Option<PullRequest>, String>> + Send;

    /// Open `request` from the workspace's branch, the way the host's own
    /// UI does.
    fn open_pull_request(
        &self,
        workspace_id: &str,
        request: &NewPullRequest,
    ) -> impl Future<Output = Result<PullRequest, String>> + Send;
}

/// The reply to a create request.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreatedPullRequest {
    /// `false`: the branch already had an open pull request (this one),
    /// and nothing was opened.
    pub created: bool,
    pub pull_request: PullRequest,
}

/// How long a pull request this host opened is remembered, in case the
/// provider's listing lags behind its creation.
const REMEMBER_CREATED: Duration = Duration::from_secs(120);

struct Created {
    pull_request: PullRequest,
    at: Instant,
}

/// One gate per workspace, so creates for a workspace run one at a time.
#[derive(Default)]
pub struct PullRequestGates {
    gates: Mutex<HashMap<String, Arc<tokio::sync::Mutex<Option<Created>>>>>,
}

impl PullRequestGates {
    fn gate(&self, workspace_id: &str) -> Arc<tokio::sync::Mutex<Option<Created>>> {
        let mut gates = self.gates.lock().unwrap_or_else(|e| e.into_inner());
        Arc::clone(gates.entry(workspace_id.to_string()).or_default())
    }
}

/// Open a pull request for `workspace_id` unless its branch already has an
/// open one, which is returned instead (`created: false`). A phone that
/// retries after losing the reply therefore never opens a second one.
///
/// Creates for one workspace run one at a time behind its gate. Inside
/// it, a fresh lookup decides: an open pull request is returned; a lookup
/// that fails opens nothing (fail closed); one this host opened in the
/// last two minutes is returned while the provider's listing does not yet
/// show it, unless the listing shows that same pull request closed.
pub async fn create_pull_request_once<H: PullRequestHost>(
    host: &H,
    gates: &PullRequestGates,
    workspace: &ActiveWorkspace,
    request: &NewPullRequest,
) -> Result<CreatedPullRequest, OpsError> {
    let workspace_id = workspace.id();
    let gate = gates.gate(workspace_id);
    let mut last = gate.lock().await;
    let current = host
        .current_pull_request(workspace_id)
        .await
        .map_err(|e| {
            OpsError::Other(format!(
                "Could not check whether this branch already has a pull request, so none was opened: {e}"
            ))
        })?;
    let existing = |pull_request| CreatedPullRequest {
        created: false,
        pull_request,
    };
    if let Some(pr) = current.as_ref().filter(|pr| is_open(pr)) {
        return Ok(existing(pr.clone()));
    }
    if let Some(created) = last.as_ref()
        && created.at.elapsed() < REMEMBER_CREATED
        && current.as_ref().map(|pr| pr.number) != Some(created.pull_request.number)
    {
        return Ok(existing(created.pull_request.clone()));
    }
    let pull_request = host
        .open_pull_request(workspace_id, request)
        .await
        .map_err(OpsError::Other)?;
    *last = Some(Created {
        pull_request: pull_request.clone(),
        at: Instant::now(),
    });
    Ok(CreatedPullRequest {
        created: true,
        pull_request,
    })
}

#[cfg(test)]
mod tests;
