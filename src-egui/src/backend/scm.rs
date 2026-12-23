//! Live SCM: the PR / CI detail for each workspace, the PR banner actions
//! (refresh, create, merge) and the repository Issues / PRs lists.
//!
//! Every provider call goes through the SCM Lua plugins (`scm-github` /
//! `scm-gitlab`, which shell out to `gh` / `glab` through the plugin
//! runtime's `host.exec`) resolved by `claudette::scm::detect`. Results are
//! written to `scm_status_cache` / `repo_scm_lists_cache` in the
//! format earlier releases wrote, so an upgraded install keeps its cache.
//!
//! The background poller (tiers, archive-on-merge, CI auto-fix) is in
//! `scm_poll.rs`; this module holds the shared cache, the fetch, the
//! commands and the pure helpers both use (tested in `scm_tests.rs`).

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use claudette::db::{Database, ScmStatusCacheRow, WorkspaceScmLinkRow};
use claudette::model::{Repository, Workspace, WorkspaceStatus};
use claudette::ops::review_runs::ReviewLinkView;
use claudette::plugin_runtime::PluginRegistry;
use claudette::plugin_runtime::host_api::WorkspaceInfo;
use claudette::scm::auto_archive::ObservedPr;
use claudette::scm::current_user::{CURRENT_USER_OPERATION, CurrentUserCache};
use claudette::scm::detect;
use claudette::scm::repo_list::{
    RepoScmListsCache, build_repo_list_entry, persist_repo_list_entry, seed_repo_lists_from_db,
};
use claudette::scm::types::{
    CiCheck, CiOverallStatus, Issue, IssueScope, PullRequest, PullRequestScope,
};

use super::{Event, PrSummary, ToastKind, Worker, with_db};

pub(super) const DETAIL_TTL: Duration = Duration::from_secs(10);
pub(super) const POLL_TTL: Duration = Duration::from_secs(30);
pub(super) const NO_PR_TTL: Duration = Duration::from_secs(10 * 60);
/// At most four CLI calls at once.
const CLI_CONCURRENCY: usize = 4;
/// The optional Issues list; pull requests are always shown. (The key is older
/// than that.)
pub const PROJECT_VIEW_KEY: &str = "project_view_issues_prs_enabled";

// ------------------------------------------------------------------ types

#[derive(Debug, Clone)]
pub enum ScmCmd {
    PollBranches,
    /// The selected workspace changed: hot polling tier plus a detail load.
    Focus {
        workspace_id: Option<String>,
    },
    /// PR banner Refresh (`scm_refresh`): drop the cache and fetch now.
    Refresh {
        workspace_id: String,
    },
    CreatePr {
        workspace_id: String,
        title: String,
        body: String,
        base: String,
        draft: bool,
    },
    MergePr {
        workspace_id: String,
        number: u64,
    },
    /// `list_repo_open_issues` / `list_repo_open_pull_requests`; `force`
    /// bypasses the TTL while retaining the last successful rows.
    LoadList {
        repo_id: String,
        kind: ListKind,
        force: bool,
    },
    /// The web page of a repository's remote. Answered with
    /// [`ScmUpdate::RepoUrl`].
    LoadRepoUrl {
        repo_id: String,
    },
    /// "Send to new workspace".
    StartFromItem {
        item: StartItem,
        input_values: Option<HashMap<String, String>>,
    },
}

/// Which repo-wide list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListKind {
    Issues(IssueScope),
    Prs(PullRequestScope),
}

impl ListKind {
    /// The `repo_scm_lists_cache.list_kind` key (`list_kind_for_*_scope`).
    pub fn cache_key(self) -> String {
        match self {
            Self::Issues(s) => format!("issues:{}", s.as_cache_segment()),
            Self::Prs(s) => format!("pull_requests:{}", s.as_cache_segment()),
        }
    }
}

// The core scopes don't derive `Hash`; the cache key is injective.
impl std::hash::Hash for ListKind {
    fn hash<H: std::hash::Hasher>(&self, h: &mut H) {
        self.cache_key().hash(h);
    }
}

/// One list, as the view draws it (`RepoIssuesPayload` /
/// `RepoPullRequestsPayload`).
#[derive(Debug, Clone, Default)]
pub struct ListPayload {
    pub issues: Vec<Issue>,
    pub pull_requests: Vec<PullRequest>,
    pub error: Option<String>,
    pub unsupported: bool,
    pub provider: Option<String>,
    /// The Issues list is switched off: nothing was fetched.
    pub disabled: bool,
    /// Served from the cache while a fresh fetch runs.
    pub stale: bool,
    /// The list is as long as the fetch limit, so there may be more.
    pub hit_limit: bool,
    /// When the rows were last fetched successfully (RFC 3339), if known.
    pub fetched_at: Option<String>,
    /// The user's login on the provider, when it can be determined (pull
    /// requests only).
    pub current_user: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemKind {
    Issue,
    Pr,
}

impl ItemKind {
    /// `workspace_scm_links.kind`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Issue => "issue",
            Self::Pr => "pr",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct StartItem {
    pub repo_id: String,
    pub kind: ItemKind,
    pub number: u64,
    pub title: String,
    pub url: String,
    /// PR head branch, named in the starter prompt.
    pub branch: Option<String>,
}

impl StartItem {
    /// Identifies this item's send, so it is not started twice.
    pub fn key(&self) -> String {
        format!(
            "project-send:{}:{}:{}:{}",
            self.repo_id,
            self.kind.as_str(),
            self.number,
            self.url
        )
    }

    /// The first prompt sent for this item.
    pub fn starter_prompt(&self) -> String {
        match self.kind {
            ItemKind::Issue => format!(
                "Please investigate and address issue #{}: {}\n\nSource: {}",
                self.number, self.title, self.url
            ),
            ItemKind::Pr => {
                let branch = self
                    .branch
                    .as_deref()
                    .filter(|b| !b.is_empty())
                    .map(|b| format!("\nBranch: {b}"))
                    .unwrap_or_default();
                format!(
                    "Please review PR #{} and continue or refactor as needed: {}\n\nSource: {}{branch}",
                    self.number, self.title, self.url
                )
            }
        }
    }
}

#[derive(Debug, Clone)]
pub enum ScmUpdate {
    Branches(Result<Vec<(String, String)>, String>),
    /// Fresh PR state for a workspace (`scm-data-updated`); `None` clears.
    Detail {
        workspace_id: String,
        branch: String,
        pr: Option<PrSummary>,
        error: Option<String>,
    },
    /// Refresh could not run at all (the PR state shown is kept).
    RefreshFailed {
        workspace_id: String,
        error: String,
    },
    PrCreated {
        workspace_id: String,
        result: Result<u64, String>,
    },
    PrMerged {
        workspace_id: String,
        number: u64,
        result: Result<(), String>,
    },
    List {
        repo_id: String,
        kind: ListKind,
        payload: ListPayload,
    },
    /// The repository's issue / PR → workspace links ("In progress").
    Links {
        repo_id: String,
        links: Vec<ReviewLinkView>,
    },
    /// `None` when the remote maps to no web page.
    RepoUrl {
        repo_id: String,
        url: Option<String>,
    },
    /// A dispatched workspace exists: send its starter prompt the way the
    /// composer does (so the live turn shows).
    Starter {
        workspace_id: String,
        chat_session_id: String,
        prompt: String,
        number: u64,
        key: String,
    },
    StartFailed {
        key: String,
        error: String,
    },
    /// CI failed (`ci-auto-fix-session-created`): send the fix prompt in
    /// the session that `Event::SessionCreated` just added.
    CiAutoFix {
        branch: String,
        workspace_id: String,
        chat_session_id: String,
        prompt: String,
        model: Option<String>,
        backend_id: Option<String>,
    },
    /// The workspace's own PR merged with `archive_on_merge` on: the UI
    /// closes its terminals and archives it through the sidebar path.
    AutoArchive {
        branch: String,
        workspace_id: String,
        pr_number: Option<u64>,
    },
}

/// What one fetch learned (`ScmDetail`).
#[derive(Debug, Clone, Default)]
pub struct Detail {
    pub branch: String,
    pub workspace_id: String,
    pub pull_request: Option<PullRequest>,
    pub ci_checks: Vec<CiCheck>,
    pub provider: Option<String>,
    pub error: Option<String>,
}

// ----------------------------------------------------------- shared state

#[derive(Debug, Clone)]
pub struct CacheEntry {
    pub pull_request: Option<PullRequest>,
    pub ci_checks: Vec<CiCheck>,
    pub last_fetched: Instant,
    pub error: Option<String>,
    pub head_sha: Option<String>,
}

/// `CiTransitionState`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CiTransition {
    pub overall_status: Option<CiOverallStatus>,
    pub last_auto_fix_triggered: Option<Instant>,
    /// Bounded attempt counter so flaky or stubborn CI never loops forever
    /// (reset when CI succeeds).
    pub attempts: u32,
}

type Key = (String, String);

/// Process-wide SCM state.
pub struct Shared {
    pub cache: Mutex<HashMap<Key, CacheEntry>>,
    pub lists: RepoScmListsCache,
    /// The lists of the last session were read back.
    lists_seeded: tokio::sync::OnceCell<()>,
    pub current_user: CurrentUserCache,
    pub last_polled: Mutex<HashMap<String, Instant>>,
    pub activity: Mutex<HashMap<String, Instant>>,
    pub focus: Mutex<Option<String>>,
    pub observed: Mutex<HashMap<String, ObservedPr>>,
    pub ci_last: Mutex<HashMap<String, CiTransition>>,
    fetch_locks: Mutex<HashMap<Key, Arc<tokio::sync::Mutex<()>>>>,
    starts: Mutex<HashSet<String>>,
    semaphore: tokio::sync::Semaphore,
}

impl Default for Shared {
    fn default() -> Self {
        Self {
            cache: Mutex::default(),
            lists: RepoScmListsCache::new(),
            lists_seeded: tokio::sync::OnceCell::new(),
            current_user: CurrentUserCache::default(),
            last_polled: Mutex::default(),
            activity: Mutex::default(),
            focus: Mutex::default(),
            observed: Mutex::default(),
            ci_last: Mutex::default(),
            fetch_locks: Mutex::default(),
            starts: Mutex::default(),
            semaphore: tokio::sync::Semaphore::new(CLI_CONCURRENCY),
        }
    }
}

pub fn shared() -> &'static Shared {
    static S: OnceLock<Shared> = OnceLock::new();
    S.get_or_init(Shared::default)
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

impl Shared {
    /// `scm_fetch_lock_for_key`: one fetch per (repo, branch) at a time;
    /// idle locks are pruned.
    fn fetch_lock(&self, key: &Key) -> Arc<tokio::sync::Mutex<()>> {
        let mut locks = lock(&self.fetch_locks);
        locks.retain(|k, l| k == key || Arc::strong_count(l) > 1);
        locks.entry(key.clone()).or_default().clone()
    }

    // Run on the command receiver before spawning the slower detail load.
    // Rapid A → B selections must leave B in the hot tier.
    pub(super) fn focus_workspace(&self, id: Option<&str>) {
        *lock(&self.focus) = id.map(str::to_owned);
        if let Some(id) = id {
            lock(&self.activity).insert(id.to_owned(), Instant::now());
            lock(&self.last_polled).remove(id);
        }
    }

    fn forget(&self, key: &Key) {
        lock(&self.cache).remove(key);
    }
}

pub use super::scm_model::*;

// --------------------------------------------------------------- context

/// The workspace, its repository and the provider override
/// (`lookup_workspace_context`).
#[derive(Debug, Clone)]
pub(super) struct Ctx {
    pub workspace: Workspace,
    pub repo: Repository,
    pub manual: Option<String>,
    /// The pull request a review workspace reviews. Its own branch is not the
    /// pull request's, so its status is looked up by number.
    pub review_pr: Option<u64>,
}

impl Ctx {
    pub fn key(&self) -> Key {
        (self.repo.id.clone(), self.workspace.branch_name.clone())
    }

    pub fn info(&self) -> WorkspaceInfo {
        WorkspaceInfo {
            id: self.workspace.id.clone(),
            name: self.workspace.name.clone(),
            branch: self.workspace.branch_name.clone(),
            worktree_path: self
                .workspace
                .worktree_path
                .clone()
                .unwrap_or_else(|| self.repo.path.clone()),
            repo_path: self.repo.path.clone(),
            repo_id: Some(self.repo.id.clone()),
            code_trust: Some(self.workspace.code_trust),
        }
    }
}

pub(super) fn repo_info(repo: &Repository) -> WorkspaceInfo {
    WorkspaceInfo {
        id: format!("repo-aggregate:{}", repo.id),
        name: repo.name.clone(),
        branch: String::new(),
        worktree_path: repo.path.clone(),
        repo_path: repo.path.clone(),
        repo_id: Some(repo.id.clone()),
        code_trust: None,
    }
}

fn provider_override(db: &Database, repo_id: &str) -> Option<String> {
    db.get_app_setting(&format!("repo:{repo_id}:scm_provider"))
        .ok()
        .flatten()
        .filter(|p| !p.is_empty())
}

/// The pull request a review workspace reviews.
pub(super) fn reviewed_pr(db: &Database, workspace_id: &str) -> Option<u64> {
    let link = db.review_link_row(workspace_id).ok()??;
    u64::try_from(link.number).ok()
}

/// A repository with its SCM provider, if it has one, and the plugins.
pub(super) async fn repo_provider(
    w: &Worker,
    repo_id: &str,
) -> Result<(Option<String>, Repository, Arc<PluginRegistry>), String> {
    let id = repo_id.to_string();
    let (repo, manual) = with_db(w, move |db| {
        let repo = db
            .get_repository(&id)
            .map_err(|e| e.to_string())?
            .ok_or("Repository not found")?;
        let manual = provider_override(db, &repo.id);
        Ok((repo, manual))
    })
    .await?;
    let registry = registry(w).await?;
    let provider = resolve_provider(manual.as_deref(), &repo, &registry).await?;
    Ok((provider, repo, registry))
}

/// The SCM plugins, hydrated from `app_settings` (built fresh so plugin
/// toggles in Settings apply on the next call).
pub(super) async fn registry(w: &Worker) -> Result<Arc<PluginRegistry>, String> {
    with_db(w, |db| {
        Ok(Arc::new(crate::terminal::launch::plugin_registry(Some(db))))
    })
    .await
}

/// Load the context and reconcile the stored branch with the worktree's
/// real one (an agent may have run `git branch -m`).
pub(super) async fn context(w: &Worker, workspace_id: &str) -> Result<Ctx, String> {
    let id = workspace_id.to_string();
    let mut ctx = with_db(w, move |db| {
        let workspace = db
            .list_workspaces()
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|x| x.id == id)
            .ok_or("Workspace not found")?;
        let repo = db
            .get_repository(&workspace.repository_id)
            .map_err(|e| e.to_string())?
            .ok_or("Repository not found")?;
        let manual = provider_override(db, &repo.id);
        let review_pr = reviewed_pr(db, &workspace.id);
        Ok(Ctx {
            workspace,
            repo,
            manual,
            review_pr,
        })
    })
    .await?;
    if ctx.workspace.status != WorkspaceStatus::Active {
        return Err("Workspace is archived".into());
    }
    if let Some(wt) = ctx.workspace.worktree_path.as_deref()
        && let Ok(actual) = claudette::git::current_branch(wt).await
    {
        if actual != ctx.workspace.branch_name {
            let (id, branch) = (ctx.workspace.id.clone(), actual.clone());
            with_db(w, move |db| {
                db.update_workspace_branch_name(&id, &branch)
                    .map_err(|e| e.to_string())?;
                db.delete_scm_status_cache(&id).map_err(|e| e.to_string())
            })
            .await?;
        }
        // Level triggered, including when another poll already fixed SQLite.
        w.emitter.emit(Event::BranchResolved {
            workspace_id: ctx.workspace.id.clone(),
            branch: actual.clone(),
        });
        ctx.workspace.branch_name = actual;
    }
    Ok(ctx)
}

/// `resolve_provider_async`: `Ok(None)` when no plugin matches the remote,
/// `Err` when the remote could not be read (keep the cache).
pub(super) async fn resolve_provider(
    manual: Option<&str>,
    repo: &Repository,
    registry: &PluginRegistry,
) -> Result<Option<String>, String> {
    if let Some(p) = manual {
        return Ok(Some(p.to_string()));
    }
    let url = claudette::git::get_remote_url(&repo.path, repo.default_remote.as_deref())
        .await
        .map_err(|e| e.to_string())?;
    Ok(detect::detect_provider(&url, &registry.plugins))
}

// ----------------------------------------------------------------- fetch

fn detail_from(
    workspace_id: &str,
    branch: &str,
    e: Option<&CacheEntry>,
    provider: Option<String>,
) -> Detail {
    Detail {
        branch: branch.into(),
        workspace_id: workspace_id.to_string(),
        pull_request: e.and_then(|e| e.pull_request.clone()),
        ci_checks: e.map(|e| e.ci_checks.clone()).unwrap_or_default(),
        provider,
        error: e.and_then(|e| e.error.clone()),
    }
}

async fn persist(
    w: &Worker,
    sh: &Shared,
    ctx: &Ctx,
    provider: &str,
    out: &FetchOutcome,
    head_sha: Option<String>,
) {
    lock(&sh.cache).insert(
        ctx.key(),
        CacheEntry {
            pull_request: out.pull_request.clone(),
            ci_checks: out.ci_checks.clone(),
            last_fetched: Instant::now(),
            error: out.error.clone(),
            head_sha,
        },
    );
    let row = ScmStatusCacheRow {
        workspace_id: ctx.workspace.id.clone(),
        repo_id: ctx.repo.id.clone(),
        branch_name: ctx.workspace.branch_name.clone(),
        provider: Some(provider.to_string()),
        pr_json: serde_json::to_string(&out.pull_request).ok(),
        ci_json: serde_json::to_string(&out.ci_checks).ok(),
        error: out.error.clone(),
        fetched_at: String::new(),
    };
    if let Err(e) = with_db(w, move |db| {
        db.upsert_scm_status_cache(&row).map_err(|e| e.to_string())
    })
    .await
    {
        tracing::warn!(target: "claudette::scm", error = %e, "failed to persist SCM cache");
    }
}

/// `load_scm_detail` / `poll_workspace_scm`: the PR for the workspace's
/// branch, then its CI checks when it has one. `ttl` is the freshness the
/// cache must meet to skip the CLI (`Duration::ZERO`: always fetch).
pub(super) async fn fetch_detail(
    w: &Worker,
    sh: &Shared,
    registry: &PluginRegistry,
    workspace_id: &str,
    ttl: Duration,
) -> Option<Detail> {
    let ctx = context(w, workspace_id).await.ok()?;
    fetch_for_context(w, sh, registry, ctx, ttl).await
}

async fn fetch_for_context(
    w: &Worker,
    sh: &Shared,
    registry: &PluginRegistry,
    ctx: Ctx,
    ttl: Duration,
) -> Option<Detail> {
    let workspace_id = ctx.workspace.id.as_str();
    let key = ctx.key();
    let provider = match resolve_provider(ctx.manual.as_deref(), &ctx.repo, registry).await {
        Ok(Some(p)) => p,
        Ok(None) => {
            let id = workspace_id.to_string();
            let _ = with_db(w, move |db| {
                db.delete_scm_status_cache(&id).map_err(|e| e.to_string())
            })
            .await;
            sh.forget(&key);
            return Some(Detail {
                branch: key.1.clone(),
                workspace_id: workspace_id.to_string(),
                ..Detail::default()
            });
        }
        Err(e) => {
            let mut d = detail_from(workspace_id, &key.1, lock(&sh.cache).get(&key), None);
            d.error = Some(e);
            return Some(d);
        }
    };
    let head = match ctx.workspace.worktree_path.as_deref() {
        Some(wt) => claudette::git::head_commit(wt).await.ok(),
        None => None,
    };
    let fetch_lock = sh.fetch_lock(&key);
    let _guard = fetch_lock.lock().await;
    if let Some(e) = lock(&sh.cache).get(&key)
        && entry_fresh(e, ttl, head.as_deref())
    {
        return Some(detail_from(workspace_id, &key.1, Some(e), Some(provider)));
    }

    let branch = ctx.workspace.branch_name.clone();
    let (operation, args) = pr_lookup(ctx.review_pr, &branch);
    let prs = {
        let _permit = sh.semaphore.acquire().await.ok()?;
        registry
            .call_operation(&provider, operation, args, ctx.info())
            .await
    };
    let (prs, pr_branch, args) = found_by(ctx.review_pr, prs, &branch);
    let fetch_ci = match &prs {
        Ok(v) => pull_request_for_branch(v, &pr_branch).is_some(),
        // Do not spawn a second failing `ci_status` subprocess when the
        // provider CLI is unauthenticated, missing, or offline.
        Err(_) => false,
    };
    let ci = if fetch_ci {
        let _permit = sh.semaphore.acquire().await.ok()?;
        Some(
            registry
                .call_operation(&provider, "ci_status", args, ctx.info())
                .await,
        )
    } else {
        None
    };
    let out = {
        let cache = lock(&sh.cache);
        merge_results(prs, ci, &pr_branch, cache.get(&key))
    };
    if let Some(e) = &out.error {
        tracing::debug!(target: "claudette::scm", workspace_id, provider = %provider, error = %e, "SCM fetch error");
    }
    if out.should_persist {
        persist(w, sh, &ctx, &provider, &out, head).await;
    }
    Some(Detail {
        branch,
        workspace_id: workspace_id.to_string(),
        pull_request: out.pull_request,
        ci_checks: out.ci_checks,
        provider: Some(provider),
        error: out.error,
    })
}

pub(super) fn emit_detail(w: &Worker, d: &Detail) {
    w.emitter.emit(Event::Scm(Box::new(ScmUpdate::Detail {
        workspace_id: d.workspace_id.clone(),
        branch: d.branch.clone(),
        pr: d
            .pull_request
            .as_ref()
            .map(|pr| summary_of(pr, &d.ci_checks)),
        error: d.error.clone(),
    })));
}

/// A workspace just made for a known pull request asks for its status once, so
/// its tag (and its place in the list) doesn't wait for the poller's next tick.
pub(super) fn fetch_once(
    w: &Worker,
    registry: Arc<PluginRegistry>,
    workspace_id: &str,
) -> tokio::task::JoinHandle<()> {
    let (w, id) = (w.clone(), workspace_id.to_string());
    tokio::spawn(async move {
        if let Some(d) = fetch_detail(&w, shared(), &registry, &id, DETAIL_TTL).await {
            emit_detail(&w, &d);
        }
    })
}

fn emit(w: &Worker, u: ScmUpdate) {
    w.emitter.emit(Event::Scm(Box::new(u)));
}

// -------------------------------------------------------------- commands

pub async fn dispatch(w: &Worker, cmd: ScmCmd) {
    let sh = shared();
    match cmd {
        ScmCmd::PollBranches => {
            let result =
                claudette::workspace_sync::reconcile_all_workspace_branches(&w.db_path).await;
            emit(w, ScmUpdate::Branches(result));
        }
        ScmCmd::Focus { workspace_id } => {
            let Some(id) = workspace_id else { return };
            // Reconcile before plugin discovery, even with no SCM provider.
            // Share this git probe with the selection's detail request.
            if let Ok(ctx) = context(w, &id).await
                && let Ok(reg) = registry(w).await
                && let Some(d) = fetch_for_context(w, sh, &reg, ctx, DETAIL_TTL).await
            {
                emit_detail(w, &d);
            }
        }
        ScmCmd::Refresh { workspace_id } => refresh(w, sh, &workspace_id).await,
        ScmCmd::CreatePr {
            workspace_id,
            title,
            body,
            base,
            draft,
        } => {
            let result = pr_op(w, sh, &workspace_id, |ctx| {
                (
                    "create_pull_request",
                    serde_json::json!({
                        "title": title, "body": body, "base": base,
                        "branch": ctx.workspace.branch_name, "draft": draft,
                    }),
                )
            })
            .await
            .and_then(|v| {
                serde_json::from_value::<PullRequest>(v)
                    .map(|pr| pr.number)
                    .map_err(|e| e.to_string())
            });
            emit(
                w,
                ScmUpdate::PrCreated {
                    workspace_id: workspace_id.clone(),
                    result,
                },
            );
            refresh(w, sh, &workspace_id).await;
        }
        ScmCmd::MergePr {
            workspace_id,
            number,
        } => {
            let result = pr_op(w, sh, &workspace_id, |_| {
                (
                    "merge_pull_request",
                    serde_json::json!({ "number": number }),
                )
            })
            .await
            .map(|_| ());
            emit(
                w,
                ScmUpdate::PrMerged {
                    workspace_id: workspace_id.clone(),
                    number,
                    result,
                },
            );
            refresh(w, sh, &workspace_id).await;
        }
        ScmCmd::LoadList {
            repo_id,
            kind,
            force,
        } => load_list(w, sh, repo_id, kind, force).await,
        ScmCmd::LoadRepoUrl { repo_id } => {
            let url = web_url(w, &repo_id).await;
            emit(w, ScmUpdate::RepoUrl { repo_id, url });
        }
        ScmCmd::StartFromItem { item, input_values } => {
            start_from_item(w, sh, item, input_values).await
        }
    }
}

/// `scm_refresh`: drop both caches, then fetch.
async fn refresh(w: &Worker, sh: &Shared, workspace_id: &str) {
    if let Ok(ctx) = context(w, workspace_id).await {
        sh.forget(&ctx.key());
        let id = workspace_id.to_string();
        let _ = with_db(w, move |db| {
            db.delete_scm_status_cache(&id).map_err(|e| e.to_string())
        })
        .await;
    }
    match registry(w).await {
        Ok(reg) => match fetch_detail(w, sh, &reg, workspace_id, Duration::ZERO).await {
            Some(d) => emit_detail(w, &d),
            None => emit(
                w,
                ScmUpdate::RefreshFailed {
                    workspace_id: workspace_id.to_string(),
                    error: "Workspace not found".into(),
                },
            ),
        },
        Err(error) => emit(
            w,
            ScmUpdate::RefreshFailed {
                workspace_id: workspace_id.to_string(),
                error,
            },
        ),
    }
}

/// `scm_create_pr` / `scm_merge_pr`: one provider operation, then the cache
/// is invalidated.
async fn pr_op(
    w: &Worker,
    sh: &Shared,
    workspace_id: &str,
    op: impl FnOnce(&Ctx) -> (&'static str, serde_json::Value),
) -> Result<serde_json::Value, String> {
    let ctx = context(w, workspace_id).await?;
    let reg = registry(w).await?;
    let provider = resolve_provider(ctx.manual.as_deref(), &ctx.repo, &reg)
        .await
        .map_err(|e| format!("Failed to resolve SCM provider: {e}"))?
        .ok_or("No SCM provider configured for this repository")?;
    let (name, args) = op(&ctx);
    let result = {
        let _permit = sh.semaphore.acquire().await.map_err(|e| e.to_string())?;
        reg.call_operation(&provider, name, args, ctx.info())
            .await
            .map_err(|e| e.to_string())
    };
    sh.forget(&ctx.key());
    result
}

/// One operation for a repository rather than a workspace.
pub(super) async fn repo_call(
    registry: &PluginRegistry,
    provider: &str,
    operation: &str,
    args: serde_json::Value,
    repo: &Repository,
) -> Result<serde_json::Value, claudette::plugin_runtime::PluginError> {
    let _permit = shared().semaphore.acquire().await.ok();
    registry
        .call_operation(provider, operation, args, repo_info(repo))
        .await
}

fn project_view_enabled(db: &Database) -> bool {
    db.get_app_setting(PROJECT_VIEW_KEY)
        .ok()
        .flatten()
        .as_deref()
        == Some("true")
}

/// Only issue links belong to the optional Issues list.
fn link_allowed(db: &Database, kind: &str) -> bool {
    kind != ItemKind::Issue.as_str() || project_view_enabled(db)
}

async fn web_url(w: &Worker, repo_id: &str) -> Option<String> {
    let id = repo_id.to_string();
    let repo = with_db(w, move |db| {
        db.get_repository(&id).map_err(|e| e.to_string())
    })
    .await
    .ok()??;
    let remote = claudette::git::get_remote_url(&repo.path, repo.default_remote.as_deref()).await;
    detect::remote_web_url(&remote.ok()?)
}

pub(super) async fn emit_links(w: &Worker, repo_id: &str) {
    let rid = repo_id.to_string();
    if let Ok(links) = with_db(w, move |db| {
        let mut links = super::review::links(db)?;
        links.retain(|l| l.repo_id == rid);
        Ok(links)
    })
    .await
    {
        emit(
            w,
            ScmUpdate::Links {
                repo_id: repo_id.to_string(),
                links,
            },
        );
    }
}

async fn load_list(w: &Worker, sh: &Shared, repo_id: String, kind: ListKind, force: bool) {
    let key = (repo_id.clone(), kind.cache_key());
    let send = |payload: ListPayload| {
        emit(
            w,
            ScmUpdate::List {
                repo_id: repo_id.clone(),
                kind,
                payload,
            },
        )
    };
    if matches!(kind, ListKind::Issues(_))
        && with_db(w, |db| Ok(project_view_enabled(db))).await != Ok(true)
    {
        return send(ListPayload {
            disabled: true,
            ..ListPayload::default()
        });
    }
    sh.lists_seeded
        .get_or_init(|| seed_repo_lists_from_db(&w.db_path, &sh.lists, LIST_LIMIT))
        .await;
    if force {
        sh.lists.expire_repo(&repo_id).await;
        sh.current_user.forget_repo(&repo_id).await;
    }
    emit_links(w, &repo_id).await;
    // Show what is known while the provider is found and asked. A failure
    // keeps those rows.
    let known = async |stale: bool| {
        let entries = sh.lists.entries.read().await;
        let entry = entries.get(&key)?;
        let mut payload = payload_of(kind, entry, stale);
        if let (ListKind::Prs(_), Some(provider)) = (kind, &entry.provider) {
            payload.current_user = sh.current_user.known(&w.db_path, provider, &repo_id).await;
        }
        Some((payload, entry.is_fresh(), entry.provider.clone()))
    };
    if let Some((payload, fresh, provider)) = known(true).await
        && !fresh
    {
        let id = repo_id.clone();
        let chosen = with_db(w, move |db| Ok(provider_override(db, &id))).await;
        if chosen.is_ok_and(|chosen| chosen.is_none() || chosen == provider) {
            send(payload);
        }
    }
    let (provider, repo, reg) = match repo_provider(w, &repo_id).await {
        Ok((Some(provider), repo, reg)) => (provider, repo, reg),
        Ok((None, ..)) => return send(ListPayload::default()),
        Err(e) => {
            let known = known(false).await.map(|(payload, ..)| payload);
            return send(ListPayload {
                error: Some(e),
                ..known.unwrap_or_default()
            });
        }
    };
    match known(false).await {
        // Rows of a provider the repository no longer uses.
        Some((_, _, before)) if before.as_ref() != Some(&provider) => {
            sh.lists.entries.write().await.remove(&key);
        }
        Some((payload, true, _)) => return send(payload),
        _ => {}
    }
    let (op, args) = list_args(kind);
    let call = async |op: &str, args: serde_json::Value| {
        let _permit = sh.semaphore.acquire().await.ok();
        reg.call_operation(&provider, op, args, repo_info(&repo))
            .await
    };
    let list = call(op, args);
    let user = async {
        if !matches!(kind, ListKind::Prs(_)) {
            return None;
        }
        sh.current_user
            .resolve(&w.db_path, &provider, &repo_id, || {
                call(CURRENT_USER_OPERATION, serde_json::json!({}))
            })
            .await
    };
    let (result, current_user) = tokio::join!(list, user);
    let entry =
        build_repo_list_entry(result, Some(provider.clone()), LIST_LIMIT, &key, &sh.lists).await;
    persist_repo_list_entry(&w.db_path, &key, &entry);
    send(ListPayload {
        current_user,
        ..payload_of(kind, &entry, false)
    });
    sh.lists.entries.write().await.insert(key, entry);
}

/// Create the workspace (the sidebar's path), record
/// the link, then hand the starter prompt to the UI.
async fn start_from_item(
    w: &Worker,
    sh: &Shared,
    item: StartItem,
    input_values: Option<HashMap<String, String>>,
) {
    let key = item.key();
    if !lock(&sh.starts).insert(key.clone()) {
        w.emitter.toast(
            ToastKind::Info,
            crate::i18n::tf("common", "repo_send_duplicate", &[("number", &item.number)]),
        );
        return;
    }
    let result = start_inner(w, &item, input_values).await;
    lock(&sh.starts).remove(&key);
    match result {
        Ok((workspace_id, chat_session_id)) => {
            emit_links(w, &item.repo_id).await;
            emit(
                w,
                ScmUpdate::Starter {
                    workspace_id,
                    chat_session_id,
                    prompt: item.starter_prompt(),
                    number: item.number,
                    key,
                },
            );
        }
        Err(error) => emit(w, ScmUpdate::StartFailed { key, error }),
    }
}

async fn start_inner(
    w: &Worker,
    item: &StartItem,
    input_values: Option<HashMap<String, String>>,
) -> Result<(String, String), String> {
    let out = super::data::create_workspace_result(
        w,
        item.repo_id.clone(),
        String::new(),
        input_values,
        false,
    )
    .await?;
    let workspace_id = out["workspace"]["id"]
        .as_str()
        .ok_or("workspace id missing")?
        .to_string();
    let session = out["default_session_id"]
        .as_str()
        .ok_or("session id missing")?
        .to_string();
    let link = WorkspaceScmLinkRow {
        workspace_id: workspace_id.clone(),
        repo_id: item.repo_id.clone(),
        kind: item.kind.as_str().to_string(),
        number: item.number as i64,
        url: item.url.clone(),
        title: item.title.clone(),
        created_at: String::new(),
        purpose: claudette::db::work_purpose(),
        reviewed_sha: None,
        reviewed_at: None,
        review_head_sha: None,
    };
    // Best-effort: a failed link only costs the badge.
    let _ = with_db(w, move |db| {
        if link_allowed(db, &link.kind) {
            db.upsert_workspace_scm_link(&link)
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    })
    .await;
    Ok((workspace_id, session))
}

/// Seed the in-memory cache from SQLite, anchored stale so the first poll
/// refreshes (`seed_scm_cache_from_db`).
pub(super) fn seed_cache(db: &Database, sh: &Shared) {
    let anchor = Instant::now()
        .checked_sub(Duration::from_secs(60))
        .unwrap_or_else(Instant::now);
    let rows = db.load_all_scm_status_cache().unwrap_or_default();
    let mut cache = lock(&sh.cache);
    for row in rows {
        let pull_request = row
            .pr_json
            .as_deref()
            .and_then(|s| serde_json::from_str::<Option<PullRequest>>(s).ok())
            .flatten();
        let ci_checks = row
            .ci_json
            .as_deref()
            .and_then(|s| serde_json::from_str(s).ok())
            .unwrap_or_default();
        cache.insert(
            (row.repo_id, row.branch_name),
            CacheEntry {
                pull_request,
                ci_checks,
                last_fetched: anchor,
                error: row.error,
                head_sha: None,
            },
        );
    }
}

#[cfg(test)]
#[path = "scm_tests.rs"]
mod tests;
