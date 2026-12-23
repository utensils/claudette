//! Review workspaces: the worktree and session an agent reviews one pull
//! request in, started from the project page, the CLI or a paired remote.
//!
//! [`create_review_workspace`] looks the pull request up, fetches exactly the
//! commit the provider named, and makes the workspace, or moves the existing
//! one to the new head. The caller then runs setup, launches the turn and
//! emits events. Its rules:
//!
//! - **Once.** A pull request has at most one active review workspace per
//!   repository. The database decides
//!   (`Database::insert_review_workspace`); [`ReviewCoordinator::lock`](super::review_turns::ReviewCoordinator::lock)
//!   only keeps the callers of one process from doing the work twice, and is held
//!   until the turn is launched so a second click sees a running agent.
//! - **No fork code runs.** The workspace of a pull request from a fork, or of
//!   one the provider can't place, is untrusted before its files are checked
//!   out ([`crate::code_trust`]), and again whenever they change. Only the user
//!   allows it.
//! - **Read-only.** The review link written with the workspace pins every
//!   session in it to the `review` level.
//! - **Reviewed means finished.** `reviewed_sha` moves only when a review ends
//!   successfully and nothing of it still runs ([`ReviewCoordinator::finish`](super::review_turns::ReviewCoordinator::finish)).

use std::collections::HashMap;
use std::path::Path;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::agent_backend::AgentBackendRuntimeHarness;
use crate::db::{Database, NewReviewLink, ReviewWorkspaceLink, WorkspaceScmLinkRow};
use crate::git;
use crate::model::{AgentStatus, CodeTrust, Repository, Workspace, WorkspaceStatus};
use crate::pr_review::model::harness_allowed;
use crate::pr_review::prompt::{BaseDiff, PullRequestVars, ReviewAgain, build_review_prompt};
use crate::workspace_alloc::allocate_workspace_name;

use super::code_trust::{StopSessions, hold, replace_and_hold};
use super::review_base::refresh_base;
use super::workspace::validate_repository_inputs;
// Named by the module docs.
use super::{NotificationEvent, OpsError, OpsHooks, WorkspaceChangeKind};

/// Tries at a free name and branch before giving up.
const ALLOCATION_ATTEMPTS: usize = 5;
/// Tries at fetching the commit the provider named: the first, and one more
/// for a push that landed between the lookup and the fetch.
const FETCH_ATTEMPTS: usize = 2;

/// What the op needs from the running app.
// `async_trait` puts a bare `#[must_use]` on the generated methods.
#[allow(clippy::double_must_use)]
#[async_trait]
pub trait ReviewHost: StopSessions {
    /// The SCM provider's `get_pull_request` answer for this repository.
    async fn get_pull_request(&self, number: u64) -> Result<serde_json::Value, String>;
    /// Whether an agent, a child agent or other background work of one runs in
    /// the workspace.
    async fn is_busy(&self, workspace_id: &str) -> bool;
}

pub struct ReviewWorkspaceParams<'a> {
    pub repo_id: &'a str,
    pub number: u64,
    /// The SCM plugin's name; picks the ref namespace.
    pub provider: &'a str,
    /// Branch prefix already resolved by the caller. May be empty.
    pub branch_prefix: &'a str,
    /// Values for the repository's declared `required_inputs`.
    pub input_values: Option<&'a HashMap<String, String>>,
}

/// What the op did, and so what the caller does next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewOutcome {
    /// A new workspace: run setup, then start the review.
    Created,
    /// The existing workspace is on the pull request's current head: start
    /// another review in it.
    Refreshed,
    /// A review is running already, or another caller just made the
    /// workspace: start nothing.
    AlreadyRunning,
}

#[derive(Debug, Clone, Serialize)]
pub struct ReviewWorkspaceOutput {
    pub outcome: ReviewOutcome,
    pub workspace: Workspace,
    pub default_session_id: String,
    pub worktree_path: String,
    pub link: WorkspaceScmLinkRow,
    /// Whether the pull request comes from a fork (`true` also when the
    /// provider can't tell). `None` when nothing was looked up, because a
    /// review was running already.
    pub is_fork: Option<bool>,
    /// The head commit the worktree is on; `None` like `is_fork`.
    pub head_sha: Option<String>,
    /// The pull request as the provider described it for this call; `None`
    /// like `is_fork`.
    pub pull_request: Option<PullRequestText>,
    /// Set when only the commits since the last review need reviewing.
    pub review_again: Option<ReviewAgain>,
    /// How to see the pull request's diff, when the repository has its base
    /// branch and a reviewer may run the command.
    pub base_diff: Option<BaseDiff>,
}

/// What a pull request's author wrote: untrusted, for the prompt's variables.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PullRequestText {
    pub title: String,
    pub url: String,
    pub author: String,
    pub branch: String,
    pub base: String,
}

impl ReviewWorkspaceOutput {
    /// The message that starts this review: `template` with this pull
    /// request's values, then what is new since the last review or how to see
    /// the whole diff, then `note`.
    /// `None` when there is no review to start.
    pub fn prompt(&self, template: &str, note: Option<&str>) -> Option<String> {
        let pr = self.pull_request.as_ref()?;
        let vars = PullRequestVars {
            number: u64::try_from(self.link.number).ok()?,
            title: &pr.title,
            url: &pr.url,
            author: &pr.author,
            branch: &pr.branch,
            base: &pr.base,
        };
        Some(build_review_prompt(
            template,
            &vars,
            self.review_again.as_ref(),
            self.base_diff.as_ref(),
            note,
        ))
    }
}

/// The parts of `get_pull_request` this op reads. Plugins that predate
/// `head_sha` and `is_fork` leave them out.
#[derive(Debug, Clone, Deserialize)]
struct PrHead {
    number: u64,
    #[serde(default)]
    title: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    head_sha: Option<String>,
    #[serde(default)]
    is_fork: Option<bool>,
    #[serde(default)]
    author: Option<String>,
    #[serde(default)]
    branch: Option<String>,
    #[serde(default)]
    base: Option<String>,
}

impl PrHead {
    fn into_text(self) -> PullRequestText {
        PullRequestText {
            title: self.title,
            url: self.url,
            author: self.author.unwrap_or_default(),
            branch: self.branch.unwrap_or_default(),
            base: self.base.unwrap_or_default(),
        }
    }

    fn parse(value: serde_json::Value, number: u64) -> Result<Self, OpsError> {
        let pr: Self = serde_json::from_value(value)
            .map_err(|e| OpsError::Other(format!("Could not read pull request #{number}: {e}")))?;
        if pr.number != number {
            return Err(OpsError::Other(format!(
                "The SCM provider returned pull request #{} for #{number}",
                pr.number
            )));
        }
        Ok(pr)
    }

    /// The head commit, when it is a full object id.
    fn head(&self) -> Result<&str, OpsError> {
        self.head_sha
            .as_deref()
            .filter(|sha| {
                matches!(sha.len(), 40 | 64) && sha.bytes().all(|b| b.is_ascii_hexdigit())
            })
            .ok_or_else(|| {
                OpsError::Validation(format!(
                    "The SCM provider did not say which commit pull request #{} is at, so it \
                     can't be reviewed. Update the SCM plugin.",
                    self.number
                ))
            })
    }

    /// Only the provider's clear "not a fork" is trusted.
    fn code_trust(&self) -> CodeTrust {
        if self.is_fork == Some(false) {
            CodeTrust::Trusted
        } else {
            CodeTrust::Untrusted
        }
    }
}

/// Refuse to restore an archived review workspace while another one reviews the
/// same pull request: only one may be active. Any other workspace passes.
pub fn check_restorable(db: &Database, workspace_id: &str) -> Result<(), OpsError> {
    match db.other_active_review(workspace_id)? {
        Some(name) => Err(OpsError::Validation(format!(
            "Workspace '{name}' already reviews this pull request. Archive it first to restore \
             this one."
        ))),
        None => Ok(()),
    }
}

/// Refuse a review on a harness whose approvals the review gate can't be
/// relied on for a project review. Called for the first launch and for every
/// follow-up turn, since the backend can be switched in between.
pub fn check_review_harness(harness: AgentBackendRuntimeHarness) -> Result<(), OpsError> {
    if harness_allowed(harness) {
        return Ok(());
    }
    Err(OpsError::Validation(
        "Pull request reviews can't run on an ACP agent, because it can't be held to read-only. \
         Pick a Claude or Codex model."
            .to_string(),
    ))
}

/// The remote ref of a pull request and the local ref it is fetched to.
pub(super) fn pull_refs(provider: &str, number: u64) -> (String, String) {
    if provider.contains("gitlab") {
        (
            format!("refs/merge-requests/{number}/head"),
            format!("refs/claudette/mr/{number}"),
        )
    } else {
        (
            format!("refs/pull/{number}/head"),
            format!("refs/claudette/pr/{number}"),
        )
    }
}

/// Look the pull request up and fetch its head, until the fetched commit is
/// the one the provider named. Its base branch is fetched beside it, so it
/// rarely costs time; only the head has to arrive.
async fn fetch_commits(
    host: &dyn ReviewHost,
    repo: &Repository,
    params: &ReviewWorkspaceParams<'_>,
) -> Result<(PrHead, String, Option<BaseDiff>), OpsError> {
    let number = params.number;
    let (remote_ref, local_ref) = pull_refs(params.provider, number);
    let refspec = format!("+{remote_ref}:{local_ref}");
    for _ in 0..FETCH_ATTEMPTS {
        let value = host.get_pull_request(number).await.map_err(|e| {
            OpsError::Other(format!("Could not look up pull request #{number}: {e}"))
        })?;
        let pr = PrHead::parse(value, number)?;
        let expected = pr.head()?.to_ascii_lowercase();
        let (fetched, base_diff) = tokio::join!(
            git::fetch_refspec(&repo.path, repo.default_remote.as_deref(), &refspec),
            refresh_base(repo, pr.base.as_deref()),
        );
        fetched?;
        if git::resolve_commit(&repo.path, &local_ref).await? == expected {
            return Ok((pr, expected, base_diff));
        }
    }
    Err(OpsError::Repo(format!(
        "Pull request #{number} changed while it was being fetched: the fetched commit is not \
         the one the SCM provider reports as its head. Try again."
    )))
}

/// Create the review workspace of a pull request, or bring the existing one to
/// the pull request's current head.
///
/// Call with [`ReviewCoordinator::lock`](super::review_turns::ReviewCoordinator::lock) held. Fires `Created` on `hooks` only
/// for a new workspace. Never selects a workspace and launches nothing.
pub async fn create_review_workspace(
    db: &mut Database,
    hooks: &dyn OpsHooks,
    host: &dyn ReviewHost,
    worktree_base: &Path,
    params: ReviewWorkspaceParams<'_>,
) -> Result<ReviewWorkspaceOutput, OpsError> {
    let number = i64::try_from(params.number)
        .ok()
        .filter(|n| *n > 0)
        .ok_or_else(|| OpsError::Validation("Invalid pull request number".to_string()))?;
    let repo = db
        .get_repository(params.repo_id)?
        .ok_or_else(|| OpsError::NotFound("Repository not found".to_string()))?;

    if let Some(existing) = db.active_review_workspace(&repo.id, number)? {
        return refresh(db, hooks, host, &repo, &params, existing).await;
    }

    // Before the fetch and the worktree, like `ops::workspace::create`.
    let inputs =
        validate_repository_inputs(&repo, params.input_values).map_err(OpsError::Validation)?;
    let (pr, head, base_diff) = fetch_commits(host, &repo, &params).await?;
    let ws = add_worktree(db, &repo, &params, worktree_base, &head, pr.code_trust()).await?;

    let inserted = db
        .insert_review_workspace(
            &ws,
            NewReviewLink {
                number,
                url: &pr.url,
                title: &pr.title,
                head_sha: &head,
            },
        )
        .map_err(OpsError::Db);
    match inserted {
        Ok(None) if ws.code_trust.is_trusted() => {
            // Without the record, restoring a checkpoint asks needlessly.
            let _ = super::code_trust::needs_no_permission(db, &ws.id);
        }
        Ok(None) => {}
        // Another process won. Its workspace is the review; ours goes.
        Ok(Some(winner)) => {
            discard_worktree(&repo, &ws).await;
            return output(
                db,
                &winner.workspace_id,
                ReviewOutcome::AlreadyRunning,
                None,
            );
        }
        Err(e) => {
            discard_worktree(&repo, &ws).await;
            return Err(e);
        }
    }
    if let Some(values) = inputs.as_ref()
        && let Err(e) = db.set_workspace_input_values(&ws.id, Some(values))
    {
        let _ = db.delete_workspace(&ws.id);
        discard_worktree(&repo, &ws).await;
        return Err(OpsError::Db(e));
    }

    let mut created = output(db, &ws.id, ReviewOutcome::Created, Some((&pr, head)))?;
    created.base_diff = base_diff;
    created.pull_request = Some(pr.into_text());
    hooks.workspace_changed(&ws.id, WorkspaceChangeKind::Created);
    hooks.notification(NotificationEvent::SessionStart);
    Ok(created)
}

/// Add a worktree on a new `review-<N>` branch at `head`. A taken name gets a
/// `-2`, `-3`… suffix; the pull request's own branch name is never used.
async fn add_worktree(
    // `&mut` keeps the future `Send`, as in `ops::workspace::create`.
    db: &mut Database,
    repo: &Repository,
    params: &ReviewWorkspaceParams<'_>,
    worktree_base: &Path,
    head: &str,
    code_trust: CodeTrust,
) -> Result<Workspace, OpsError> {
    let name = format!("review-{}", params.number);
    let mut last_collision = None;
    for _ in 0..ALLOCATION_ATTEMPTS {
        let workspaces = db.list_workspaces()?;
        let slot = allocate_workspace_name(
            repo,
            &workspaces,
            &name,
            params.branch_prefix,
            worktree_base,
        )
        .await
        .map_err(|e| OpsError::Repo(e.to_string()))?;
        let path = slot.worktree_path.to_string_lossy().to_string();
        match git::create_worktree_from_ref(&repo.path, &slot.branch_name, &path, head, code_trust)
            .await
        {
            Ok(worktree_path) => {
                return Ok(Workspace {
                    id: uuid::Uuid::new_v4().to_string(),
                    repository_id: repo.id.clone(),
                    name: slot.name,
                    branch_name: slot.branch_name,
                    worktree_path: Some(worktree_path),
                    status: WorkspaceStatus::Active,
                    agent_status: AgentStatus::Idle,
                    status_line: String::new(),
                    created_at: super::workspace::now_iso(),
                    sort_order: 0,
                    input_values: None,
                    sleeping: false,
                    code_trust,
                });
            }
            // Someone took the name between the check and `git worktree add`.
            Err(e) if git::is_worktree_create_collision_error(&e) => last_collision = Some(e),
            Err(e) => return Err(OpsError::Git(e)),
        }
    }
    Err(OpsError::Repo(last_collision.map_or_else(
        || "Could not allocate a unique workspace name".to_string(),
        |e| e.to_string(),
    )))
}

/// Remove a worktree and branch this call made and nothing refers to.
async fn discard_worktree(repo: &Repository, ws: &Workspace) {
    if let Some(path) = ws.worktree_path.as_deref() {
        let _ = git::remove_worktree(&repo.path, path, true).await;
    }
    let _ = git::branch_delete(&repo.path, &ws.branch_name).await;
}

/// Bring an existing review workspace to the pull request's current head.
async fn refresh(
    db: &mut Database,
    hooks: &dyn OpsHooks,
    host: &dyn ReviewHost,
    repo: &Repository,
    params: &ReviewWorkspaceParams<'_>,
    link: ReviewWorkspaceLink,
) -> Result<ReviewWorkspaceOutput, OpsError> {
    let id = link.workspace_id.as_str();
    if host.is_busy(id).await {
        return output(db, id, ReviewOutcome::AlreadyRunning, None);
    }
    let current = output(db, id, ReviewOutcome::Refreshed, None)?;
    if !Path::new(&current.worktree_path).is_dir() {
        return Err(OpsError::Repo(format!(
            "The worktree of review workspace '{}' is missing. Restore or archive the workspace, \
             then review again.",
            current.workspace.name
        )));
    }
    let (pr, head, base_diff) = fetch_commits(host, repo, params).await?;
    let seen = git::head_commit(&current.worktree_path).await?;
    check_nothing_lost(&current, link.head_sha.as_deref(), &head).await?;
    // The fetch can take a while; a turn may have started in the meantime.
    if host.is_busy(id).await {
        return output(db, id, ReviewOutcome::AlreadyRunning, None);
    }
    // The row follows the branch the worktree is on, so it can name one the
    // user switched to. That one is not ours to move: leave it, detached.
    let branch = Some(current.workspace.branch_name.as_str())
        .filter(|branch| is_review_branch(branch, params.number));
    let move_files = async {
        // Moved in another window since the checks above.
        if git::head_commit(&current.worktree_path).await? != seen {
            return Err(OpsError::Repo(format!(
                "Review workspace '{}' was changed in the meantime. Review again.",
                current.workspace.name
            )));
        }
        let moved = git::move_worktree(&current.worktree_path, branch, &head).await;
        moved.map_err(|e| {
            let name = &current.workspace.name;
            let detail = e.to_string();
            // git lists the files; an ignored one (a local `.env`) is among them
            // when the new commit adds a file of that name.
            OpsError::Repo(if detail.contains("would be overwritten") {
                format!(
                    "The pull request's latest commit would overwrite files in review workspace \
                     '{name}'. Nothing was changed. Move or delete them, then review again. \
                     {detail}"
                )
            } else {
                format!(
                    "Could not move review workspace '{name}' to the pull request's latest \
                     commit: {detail}"
                )
            })
        })
    };
    // Unchanged code keeps the user's answer. Changed code never opens the
    // gate, even when the provider now says it is no fork.
    let same_code = link.head_sha.as_deref() == Some(head.as_str()) && seen == head;
    // Either way no other window moves the files until the link names their
    // commit.
    let held = if same_code || pr.code_trust().is_trusted() {
        let shared = hold(db, id).await?;
        move_files.await?;
        (shared, None)
    } else {
        let ((), alone) = replace_and_hold(db, hooks, host, id, move_files).await?;
        (None, alone)
    };
    db.set_review_head(id, &head, &pr.url, &pr.title)?;
    drop(held);
    let review_again = match current.link.reviewed_sha.as_deref() {
        Some(reviewed) => new_commits(&current.worktree_path, reviewed, &head).await,
        None => None,
    };
    let mut refreshed = output(db, id, ReviewOutcome::Refreshed, Some((&pr, head)))?;
    refreshed.base_diff = base_diff;
    refreshed.pull_request = Some(pr.into_text());
    refreshed.review_again = review_again;
    Ok(refreshed)
}

/// The commits since the last finished review. `None`, so the whole pull
/// request is reviewed, when that commit is not part of the new head, or is no
/// longer in the repository to tell.
async fn new_commits(worktree: &str, reviewed: &str, head: &str) -> Option<ReviewAgain> {
    let candidate = ReviewAgain::since(reviewed, head, true)?;
    let in_head = git::is_ancestor(worktree, reviewed, head)
        .await
        .unwrap_or(false);
    in_head.then_some(candidate)
}

/// Whether `branch` is one [`add_worktree`] made for this pull request:
/// `<prefix>review-<N>`, or that with a `-<k>` suffix.
fn is_review_branch(branch: &str, number: u64) -> bool {
    let base = format!("review-{number}");
    let is_base = |b: &str| b.ends_with(&base);
    is_base(branch)
        || branch.rsplit_once('-').is_some_and(|(rest, suffix)| {
            !suffix.is_empty() && suffix.bytes().all(|b| b.is_ascii_digit()) && is_base(rest)
        })
}

/// Refuse to move a worktree whose `HEAD` or branch holds commits that would
/// become unreachable: neither where the last review left it, nor part of the
/// new head.
async fn check_nothing_lost(
    current: &ReviewWorkspaceOutput,
    last_head: Option<&str>,
    new_head: &str,
) -> Result<(), OpsError> {
    let path = &current.worktree_path;
    let branch = &current.workspace.branch_name;
    let mut tips = vec![git::head_commit(path).await?];
    if git::local_branch_exists(path, branch).await? {
        tips.push(git::resolve_commit(path, &format!("refs/heads/{branch}")).await?);
    }
    for tip in tips {
        if Some(tip.as_str()) != last_head && !git::is_ancestor(path, &tip, new_head).await? {
            return Err(OpsError::Repo(format!(
                "Review workspace '{}' has commits that are not in the pull request. Move or \
                 remove them, or archive the workspace, then review again.",
                current.workspace.name
            )));
        }
    }
    Ok(())
}

fn output(
    db: &Database,
    workspace_id: &str,
    outcome: ReviewOutcome,
    looked_up: Option<(&PrHead, String)>,
) -> Result<ReviewWorkspaceOutput, OpsError> {
    let missing = || OpsError::NotFound("The review workspace no longer exists".to_string());
    let workspace = db
        .list_workspaces()?
        .into_iter()
        .find(|w| w.id == workspace_id)
        .ok_or_else(missing)?;
    Ok(ReviewWorkspaceOutput {
        outcome,
        default_session_id: db
            .default_session_id_for_workspace(workspace_id)?
            .ok_or_else(|| OpsError::Other("The review workspace has no chat session".into()))?,
        worktree_path: workspace.worktree_path.clone().unwrap_or_default(),
        workspace,
        link: db.review_link_row(workspace_id)?.ok_or_else(missing)?,
        is_fork: looked_up
            .as_ref()
            .map(|(pr, _)| pr.code_trust().is_untrusted()),
        head_sha: looked_up.map(|(_, head)| head),
        pull_request: None,
        review_again: None,
        base_diff: None,
    })
}

#[cfg(test)]
#[path = "review_workspace_tests.rs"]
mod tests;
