//! SCM in the UI: live PR updates from the poller, the PR banner actions
//! (refresh, merge with confirmation, create), CI auto-fix and
//! archive-on-merge hand-offs, and the repository Issues / PRs view
//! (including send-to-new-workspace and `workspace-auto-archived`).

pub mod branches;

use std::collections::{HashMap, HashSet};

use claudette::db::WorkspaceScmLinkRow;
use claudette::model::WorkspaceStatus;
use claudette::ops::review_runs::ReviewLinkView;
use claudette::scm::types::{Issue, IssueScope, PullRequest, PullRequestScope};

use crate::backend::scm::{ItemKind, ListKind, ListPayload, ScmCmd, ScmUpdate, StartItem};
use crate::backend::{Command, ToastKind, TurnOptions};
use crate::i18n::{t, tf};
use crate::state::{AppState, View};
use crate::views::chat::model_picker::PickerModel;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Issues,
    Prs,
}

/// The author chooses a model before workspace creation. Keep that choice
/// with its source item through input validation and async creation.
#[derive(Debug, Clone, PartialEq)]
pub struct StartRequest {
    pub item: StartItem,
    pub model: Option<PickerModel>,
    pub inputs: Option<HashMap<String, String>>,
}

/// The Create pull request form.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CreateForm {
    pub workspace_id: String,
    pub title: String,
    pub body: String,
    pub base: String,
    pub draft: bool,
    pub submitting: bool,
    pub error: Option<String>,
    pub focused: bool,
}

#[derive(Debug)]
pub struct ScmState {
    /// The repository the Issues / PRs view shows.
    pub repo: Option<String>,
    pub tab: Tab,
    pub issue_scope: IssueScope,
    pub pr_scope: PullRequestScope,
    pub query: String,
    pub lists: HashMap<(String, ListKind), std::sync::Arc<ListPayload>>,
    pub loading: HashSet<(String, ListKind)>,
    pub links: HashMap<String, Vec<ReviewLinkView>>,
    /// The web page of each repository's remote, once asked for.
    pub repo_urls: HashMap<String, Option<String>>,
    /// "Send to new workspace" in flight, by idempotency key.
    pub starting: HashSet<String>,
    start_models: HashMap<String, PickerModel>,
    pub refreshing: HashSet<String>,
    pub merging: HashSet<String>,
    pub create: Option<CreateForm>,
    /// Workspaces being archived because their PR merged → (name, PR #).
    pub auto_archiving: HashMap<String, (String, Option<u64>)>,
    /// Debounce repeated "Skipped auto-archive" toasts per (workspace_id, pr_number).
    pub skipped_archive_toasted: HashSet<(String, Option<u64>)>,
    /// The last SCM error per workspace (banner tooltip).
    pub errors: HashMap<String, String>,
    branches: branches::Poll,
    last_focus: Option<Option<String>>,
}

impl Default for ScmState {
    fn default() -> Self {
        Self {
            repo: None,
            tab: Tab::Issues,
            issue_scope: IssueScope::Open,
            pr_scope: PullRequestScope::Open,
            query: String::new(),
            lists: HashMap::new(),
            loading: HashSet::new(),
            links: HashMap::new(),
            repo_urls: HashMap::new(),
            starting: HashSet::new(),
            start_models: HashMap::new(),
            refreshing: HashSet::new(),
            merging: HashSet::new(),
            create: None,
            auto_archiving: HashMap::new(),
            skipped_archive_toasted: HashSet::new(),
            errors: HashMap::new(),
            branches: Default::default(),
            last_focus: None,
        }
    }
}

impl ScmState {
    pub fn kind(&self) -> ListKind {
        match self.tab {
            Tab::Issues => ListKind::Issues(self.issue_scope),
            Tab::Prs => ListKind::Prs(self.pr_scope),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ScmAction {
    /// Open the Issues / PRs view for a repository.
    OpenView(String),
    SetTab(Tab),
    SetIssueScope(IssueScope),
    SetPrScope(PullRequestScope),
    /// Reload the current list (`force`: the Refresh button).
    Reload {
        force: bool,
    },
    Start(StartItem),
    /// A plain workspace on the repository base. No agent or issue link.
    NewInRepo {
        repo_id: String,
        head: String,
    },
    StartConfigured(Box<StartRequest>),
    GoToWorkspace(String),
    /// PR banner Refresh.
    Refresh(String),
    /// Merge… on the banner: ask first.
    AskMerge(String),
    Merge {
        workspace_id: String,
        number: u64,
    },
    OpenCreate(String),
    SubmitCreate,
    CloseCreate,
}

fn send(s: &mut AppState, c: ScmCmd) {
    s.send(Command::Scm(c));
}

fn load(s: &mut AppState, force: bool) {
    let Some(repo) = s.scm.repo.clone() else {
        return;
    };
    load_list(s, &repo, s.scm.kind(), force);
}

pub(super) fn load_list(s: &mut AppState, id: &str, kind: ListKind, force: bool) {
    let repo = id.to_owned();
    if !s.scm.loading.insert((repo.clone(), kind)) && !force {
        return;
    }
    send(
        s,
        ScmCmd::LoadList {
            repo_id: repo,
            kind,
            force,
        },
    );
}

/// Once per frame: tell the poller which workspace is focused (its hot
/// tier, plus a detail load on selection).
pub fn sync(s: &mut AppState) {
    if !s.hydrated {
        return;
    }
    let focus = s
        .selected_local()
        .filter(|w| s.view == View::Workspace && w.status == WorkspaceStatus::Active)
        .map(|w| w.id.clone());
    if s.scm.last_focus.as_ref() != Some(&focus) {
        s.scm.last_focus = Some(focus.clone());
        send(
            s,
            ScmCmd::Focus {
                workspace_id: focus,
            },
        );
    }
}

/// The base a new PR targets: the repository's base branch, then the
/// resolved remote default, then `main`.
pub fn default_base(s: &AppState, workspace_id: &str) -> String {
    let repo_id = s
        .workspace(workspace_id)
        .map(|w| w.repository_id.clone())
        .unwrap_or_default();
    s.repo(&repo_id)
        .and_then(|r| r.base_branch.clone())
        .filter(|b| !b.is_empty())
        .or_else(|| s.base_branches.get(&repo_id).cloned())
        .map(|b| b.rsplit_once('/').map(|(_, b)| b.to_string()).unwrap_or(b))
        .unwrap_or_else(|| "main".to_string())
}

fn start(s: &mut AppState, req: StartRequest) {
    let key = req.item.key();
    if s.scm.starting.contains(&key) {
        s.toasts.push(
            ToastKind::Info,
            tf(
                "common",
                "repo_send_duplicate",
                &[("number", &req.item.number)],
            ),
        );
        return;
    }
    if req.inputs.is_none()
        && let Some(repo) = s.repo(&req.item.repo_id)
        && repo
            .required_inputs
            .as_ref()
            .is_some_and(|inputs| !inputs.is_empty())
    {
        if s.new_workspace.is_none() && s.setup.reviews.is_empty() {
            crate::views::new_workspace::begin(s, Some(req.item.repo_id.clone()));
            if let Some(st) = s.new_workspace.as_mut() {
                st.scm = Some(Box::new(req));
            }
        }
        return;
    }
    s.scm.starting.insert(key.clone());
    if let Some(model) = req.model {
        s.scm.start_models.insert(key, model);
    }
    send(
        s,
        ScmCmd::StartFromItem {
            item: req.item,
            input_values: req.inputs,
        },
    );
}

pub fn apply(s: &mut AppState, a: ScmAction) {
    match a {
        ScmAction::OpenView(repo) => {
            s.scm.repo = Some(repo);
            s.scm.query.clear();
            s.view = View::ScmLists;
            load(s, false);
        }
        ScmAction::SetTab(tab) => {
            s.scm.tab = tab;
            load(s, false);
        }
        ScmAction::SetIssueScope(scope) => {
            s.scm.issue_scope = scope;
            load(s, false);
        }
        ScmAction::SetPrScope(scope) => {
            s.scm.pr_scope = scope;
            load(s, false);
        }
        ScmAction::Reload { force } => load(s, force),
        ScmAction::NewInRepo { repo_id, head } => {
            if s.new_workspace.is_none() && s.setup.reviews.is_empty() && s.repo(&repo_id).is_some()
            {
                crate::views::new_workspace::begin(s, Some(repo_id));
                if let Some(st) = s.new_workspace.as_mut() {
                    st.pr_head = Some(head);
                }
            }
        }
        ScmAction::Start(item) => start(
            s,
            StartRequest {
                item,
                model: None,
                inputs: None,
            },
        ),
        ScmAction::StartConfigured(req) => start(s, *req),
        ScmAction::GoToWorkspace(id) => {
            if s.workspace(&id).is_some() {
                s.select_workspace(&id);
            }
        }
        ScmAction::Refresh(ws) => {
            s.scm.refreshing.insert(ws.clone());
            send(s, ScmCmd::Refresh { workspace_id: ws });
        }
        ScmAction::AskMerge(ws) => {
            let Some(pr) = s.pr.get(&ws).cloned() else {
                return;
            };
            let Some(number) = pr.number.filter(|_| crate::backend::scm::mergeable(&pr)) else {
                return;
            };
            let title = pr.title.unwrap_or_default();
            s.confirm = Some(crate::ui::modal::Confirm {
                title: format!("Merge pull request #{number}?"),
                body: format!(
                    "“{title}” will be merged on the provider with its default merge method."
                ),
                confirm: "Merge".into(),
                danger: false,
                action: crate::state::Action::Scm(ScmAction::Merge {
                    workspace_id: ws,
                    number: number as u64,
                }),
            });
        }
        ScmAction::Merge {
            workspace_id,
            number,
        } => {
            if s.scm.merging.insert(workspace_id.clone()) {
                send(
                    s,
                    ScmCmd::MergePr {
                        workspace_id,
                        number,
                    },
                );
            }
        }
        ScmAction::OpenCreate(ws) => {
            let Some(w) = s.workspace(&ws) else { return };
            let title = w.name.replace(['-', '_'], " ");
            s.scm.create = Some(CreateForm {
                base: default_base(s, &ws),
                workspace_id: ws,
                title,
                ..CreateForm::default()
            });
        }
        ScmAction::SubmitCreate => {
            let Some(f) = s.scm.create.as_mut() else {
                return;
            };
            if f.submitting || f.title.trim().is_empty() || f.base.trim().is_empty() {
                return;
            }
            f.submitting = true;
            f.error = None;
            let cmd = ScmCmd::CreatePr {
                workspace_id: f.workspace_id.clone(),
                title: f.title.trim().to_string(),
                body: f.body.clone(),
                base: f.base.trim().to_string(),
                draft: f.draft,
            };
            send(s, cmd);
        }
        ScmAction::CloseCreate => {
            if !s.scm.create.as_ref().is_some_and(|f| f.submitting) {
                s.scm.create = None;
            }
        }
    }
}

/// The toast for the auto-archive message.
pub fn auto_archive_message(name: &str, pr: Option<u64>, deleted: bool) -> String {
    match (deleted, pr) {
        (true, Some(n)) => tf(
            "sidebar",
            "auto_deleted_merged",
            &[("name", &name), ("prNumber", &n)],
        ),
        (true, None) => tf("sidebar", "auto_deleted_merged_nopr", &[("name", &name)]),
        (false, Some(n)) => tf(
            "sidebar",
            "auto_archived_merged",
            &[("name", &name), ("prNumber", &n)],
        ),
        (false, None) => tf("sidebar", "auto_archived_merged_nopr", &[("name", &name)]),
    }
}

/// `workspace_ops` reports a finished archive: announce the ones that
/// archive-on-merge started (toast + the "Claudette" banner and sound).
pub fn on_archived(s: &mut AppState, workspace_id: &str, deleted: bool) {
    let Some((name, pr)) = s.scm.auto_archiving.remove(workspace_id) else {
        return;
    };
    let msg = auto_archive_message(&name, pr, deleted);
    s.toasts.push(ToastKind::Info, msg.clone());
    if !cfg!(test) {
        use crate::os::notifications::{Banner, Kind, Plan, execute, resolve_sound};
        let plan = Plan {
            workspace_id: Some(workspace_id.to_owned()),
            banner: Some(Banner {
                title: "Claudette".into(),
                body: msg,
            }),
            sound: resolve_sound(&s.settings, Kind::Finished),
            command: None,
            guessed: None,
        };
        execute(plan, &s.settings);
    }
}

/// Present the CLI diagnostic without the embedded Lua source path and stack.
/// Keep unrecognized provider errors intact.
fn pr_write_error(error: String) -> String {
    if !error.starts_with("Plugin script error:") {
        return error;
    }
    let message = error.split("\nstack traceback:").next().unwrap_or(&error);
    for marker in ["gh failed: ", "glab failed: "] {
        if let Some((_, reason)) = message.split_once(marker)
            && !reason.trim().is_empty()
        {
            return reason.trim().to_owned();
        }
    }
    error
}

pub fn apply_update(s: &mut AppState, u: ScmUpdate) {
    match u {
        ScmUpdate::Branches(result) => branches::finish(s, result, std::time::Instant::now()),
        ScmUpdate::Detail {
            workspace_id,
            branch,
            pr,
            error,
        } => {
            if s.workspace(&workspace_id)
                .is_some_and(|ws| ws.branch_name != branch)
            {
                return;
            }
            s.scm.refreshing.remove(&workspace_id);
            match error {
                Some(e) => s.scm.errors.insert(workspace_id.clone(), e),
                None => s.scm.errors.remove(&workspace_id),
            };
            // An archived row keeps no badge (`mark_archived`).
            let active = s
                .workspace(&workspace_id)
                .is_some_and(|w| w.status == WorkspaceStatus::Active);
            match pr {
                Some(pr) if active => {
                    s.pr.insert(workspace_id, pr);
                }
                _ => {
                    s.pr.remove(&workspace_id);
                }
            }
        }
        ScmUpdate::RefreshFailed {
            workspace_id,
            error,
        } => {
            s.scm.refreshing.remove(&workspace_id);
            s.toasts.push(
                ToastKind::Error,
                format!("Couldn't refresh the PR: {error}"),
            );
            s.scm.errors.insert(workspace_id, error);
        }
        ScmUpdate::PrCreated {
            workspace_id,
            result,
        } => match result {
            Ok(number) => {
                if s.scm
                    .create
                    .as_ref()
                    .is_some_and(|f| f.workspace_id == workspace_id)
                {
                    s.scm.create = None;
                }
                s.toasts.push(
                    ToastKind::Success,
                    format!("Pull request #{number} created"),
                );
            }
            Err(e) => {
                let e = pr_write_error(e);
                match s.scm.create.as_mut() {
                    Some(f) if f.workspace_id == workspace_id => {
                        f.submitting = false;
                        f.error = Some(e);
                    }
                    _ => s
                        .toasts
                        .push(ToastKind::Error, format!("Failed to create PR: {e}")),
                }
            }
        },
        ScmUpdate::PrMerged {
            workspace_id,
            number,
            result,
        } => {
            s.scm.merging.remove(&workspace_id);
            match result {
                Ok(()) => s.toasts.push(
                    ToastKind::Success,
                    format!("Merge requested for pull request #{number}"),
                ),
                Err(e) => s.toasts.push(
                    ToastKind::Error,
                    format!("Failed to merge PR #{number}: {}", pr_write_error(e)),
                ),
            }
        }
        ScmUpdate::List {
            repo_id,
            kind,
            payload,
        } => {
            if !payload.stale {
                s.scm.loading.remove(&(repo_id.clone(), kind));
            }
            s.scm
                .lists
                .insert((repo_id, kind), std::sync::Arc::new(payload));
        }
        ScmUpdate::Links { repo_id, links } => {
            s.scm.links.insert(repo_id, links);
        }
        ScmUpdate::RepoUrl { repo_id, url } => {
            s.scm.repo_urls.insert(repo_id, url);
        }
        ScmUpdate::Starter {
            workspace_id,
            chat_session_id,
            prompt,
            number,
            key,
        } => {
            s.scm.starting.remove(&key);
            let options = if let Some(model) = s.scm.start_models.remove(&key) {
                crate::views::chat::set_model(s, &chat_session_id, &model);
                s.composer(&chat_session_id).options.clone()
            } else {
                TurnOptions::for_composer(&s.settings, &chat_session_id)
            };
            s.dispatch(&workspace_id, &chat_session_id, prompt, options, Vec::new());
            s.toasts.push(
                ToastKind::Success,
                tf("common", "repo_send_done", &[("number", &number)]),
            );
        }
        ScmUpdate::StartFailed { key, error } => {
            s.scm.starting.remove(&key);
            s.scm.start_models.remove(&key);
            s.toasts.push(
                ToastKind::Error,
                tf("common", "repo_send_failed", &[("error", &error)]),
            );
        }
        ScmUpdate::CiAutoFix {
            branch,
            workspace_id,
            chat_session_id,
            prompt,
            model,
            backend_id,
        } => {
            if !s.workspace(&workspace_id).is_some_and(|w| {
                w.status == WorkspaceStatus::Active && !w.sleeping && w.branch_name == branch
            }) {
                return;
            }
            // Start from backend defaults
            // so enabling plan_mode or readonly for interactive chats never stalls
            // unattended overnight CI auto-fix turns. Override only model, backend,
            // and `disable_1m_context` (from model's context window).
            let disable_1m_context =
                crate::claude_models::short_context(model.as_deref(), backend_id.as_deref())
                    || model.as_deref().is_some_and(|m| {
                        s.agents.backends.iter().any(|b| {
                            b.manual_models
                                .iter()
                                .find(|entry| entry.id == m)
                                .is_some_and(|entry| {
                                    entry.context_window_tokens > 0
                                        && entry.context_window_tokens < 1_000_000
                                })
                        })
                    });
            let options = TurnOptions {
                model,
                backend_id,
                disable_1m_context,
                ..TurnOptions::default()
            };
            s.dispatch(&workspace_id, &chat_session_id, prompt, options, Vec::new());
            s.toasts.push(
                ToastKind::Info,
                t("settings", "ci_auto_fix_session_created"),
            );
        }
        ScmUpdate::AutoArchive {
            branch,
            workspace_id,
            pr_number,
        } => {
            let Some(name) = s
                .workspace(&workspace_id)
                .filter(|w| {
                    w.status == WorkspaceStatus::Active && !w.sleeping && w.branch_name == branch
                })
                .map(|w| w.name.clone())
            else {
                return;
            };
            if s.ws_ops.in_flight(&workspace_id) {
                return;
            }
            // Never discard unsaved editor buffers or interrupt a running agent
            // during unattended archive-on-merge.
            let has_unsaved = !crate::guards::unsaved_paths(s, Some(&workspace_id)).is_empty();
            let has_running = s.live.values().any(|l| l.workspace_id == workspace_id);
            if has_unsaved || has_running {
                if s.scm
                    .skipped_archive_toasted
                    .insert((workspace_id.clone(), pr_number))
                {
                    s.toasts.push(
                        ToastKind::Info,
                        format!(
                            "Skipped auto-archive for {name}: unsaved edits or active agent running."
                        ),
                    );
                }
                return;
            }
            s.scm
                .skipped_archive_toasted
                .remove(&(workspace_id.clone(), pr_number));
            s.scm
                .auto_archiving
                .insert(workspace_id.clone(), (name, pr_number));
            // The sidebar's archive path: deselect, close the terminals,
            // archive through `claudette::ops` with `require_idle: true` so a
            // newly started turn is never interrupted. Auto-archive
            // never runs the archive script.
            crate::workspace_ops::apply(
                s,
                crate::workspace_ops::WsAction::ArchiveNow {
                    workspace_id: workspace_id.clone(),
                    script: crate::backend::lifecycle::ScriptChoice::Skip,
                    remember_auto_run: false,
                    require_idle: true,
                },
            );
            if !s.ws_ops.in_flight(&workspace_id) {
                s.scm.auto_archiving.remove(&workspace_id);
            }
        }
    }
}

// ------------------------------------------------------------ list model

fn matches(query: &str, number: u64, fields: &[&str]) -> bool {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return true;
    }
    let num = q.trim_start_matches('#');
    if !num.is_empty() && num.chars().all(|c| c.is_ascii_digit()) {
        return number.to_string().starts_with(num);
    }
    q.split_whitespace()
        .all(|term| fields.iter().any(|f| f.to_lowercase().contains(term)))
}

/// Search over an issue's number, title, author and labels.
pub fn issue_matches(i: &Issue, query: &str) -> bool {
    let labels: Vec<&str> = i.labels.iter().map(|l| l.name.as_str()).collect();
    let mut fields = vec![i.title.as_str(), i.author.as_deref().unwrap_or("")];
    fields.extend(labels);
    matches(query, i.number, &fields)
}

/// Search over a PR's number, title, author and branch.
pub fn pr_matches(p: &PullRequest, query: &str) -> bool {
    matches(
        query,
        p.number,
        &[p.title.as_str(), p.author.as_str(), p.branch.as_str()],
    )
}

/// Issue links belong to the optional Issues list, and show only while the
/// user has opted in; pull request links always show.
pub fn workspace_link<'a>(
    s: &'a AppState,
    ws: &claudette::model::Workspace,
) -> Option<&'a WorkspaceScmLinkRow> {
    let issues = s
        .settings
        .get(crate::backend::scm::PROJECT_VIEW_KEY)
        .is_some_and(|v| v == "true");
    s.scm
        .links
        .get(&ws.repository_id)?
        .iter()
        .find(|l| l.workspace_id == ws.id)
        .map(|l| &l.link)
        .filter(|l| l.kind == "pr" || issues)
}

pub fn link_title(link: &WorkspaceScmLinkRow, key: &'static str) -> String {
    let kind = t(
        "common",
        if link.kind == "pr" {
            "workspace_header_kind_pr"
        } else {
            "workspace_header_kind_issue"
        },
    );
    tf(
        "common",
        key,
        &[
            ("kind", &kind),
            ("number", &link.number),
            ("title", &link.title),
        ],
    )
}

/// The newest link to a live workspace.
pub fn linked_workspace<'a>(
    s: &'a AppState,
    repo_id: &str,
    kind: ItemKind,
    number: u64,
) -> Option<&'a claudette::model::Workspace> {
    let mut links: Vec<&ReviewLinkView> = s
        .scm
        .links
        .get(repo_id)?
        .iter()
        .filter(|l| l.kind == kind.as_str() && l.number == number as i64)
        .collect();
    links.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    links.into_iter().find_map(|l| {
        s.workspace(&l.workspace_id)
            .filter(|w| w.status != WorkspaceStatus::Archived)
    })
}

/// Relative age, e.g. for list rows.
pub fn time_ago(iso: &str, now: chrono::DateTime<chrono::Utc>) -> String {
    let Ok(at) = chrono::DateTime::parse_from_rfc3339(iso) else {
        return String::new();
    };
    let secs = (now - at.with_timezone(&chrono::Utc)).num_seconds().max(0) as f64;
    let n = |v: f64| v.round() as i64;
    let (key, v) = if secs < 60.0 {
        return t("common", "time_ago_now").to_string();
    } else if secs < 3600.0 {
        ("time_ago_minutes", n(secs / 60.0))
    } else if secs < 86_400.0 {
        ("time_ago_hours", n(secs / 3600.0))
    } else if secs < 7.0 * 86_400.0 {
        ("time_ago_days", n(secs / 86_400.0))
    } else if secs < 35.0 * 86_400.0 {
        ("time_ago_weeks", n(secs / (7.0 * 86_400.0)))
    } else if secs < 360.0 * 86_400.0 {
        ("time_ago_months", n(secs / (30.0 * 86_400.0)))
    } else {
        ("time_ago_years", n(secs / (365.0 * 86_400.0)))
    };
    tf("common", key, &[("n", &v)])
}

#[cfg(test)]
#[path = "scm_state_tests.rs"]
mod tests;
