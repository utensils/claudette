//! The background SCM poller (`start_scm_polling`): ticks every 30 s, polls each active
//! workspace on its activity tier, emits the fresh PR state, and runs the
//! two automations driven off it, archive-on-merge and CI auto-fix.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use claudette::db::Database;
use claudette::model::{FactoryStatus, Workspace, WorkspaceStatus};
use claudette::plugin_runtime::{PluginError, PluginRegistry};
use claudette::scm::auto_archive::{self, AutoArchiveVerdict, ObservedPr};
use claudette::scm::types::{CiCheckStatus, CiFailureLog, derive_overall_ci_status};

use super::scm::{
    DEFAULT_CI_AUTO_FIX_PROMPT, Detail, POLL_TTL, ScmUpdate, Shared, ci_should_fire, context,
    emit_detail, fetch_detail, format_ci_prompt, next_ci_state, registry, seed_cache, shared,
};
use super::{Event, Worker, with_db};

const TICK: Duration = Duration::from_secs(30);
const CI_COOLDOWN_DEFAULT: u64 = 300;
const CI_COOLDOWN_MIN: u64 = 60;
const CI_COOLDOWN_MAX: u64 = 3600;

/// `ScmPollSettingsSnapshot`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PollSettings {
    /// `(workspace_id, repository_id)` of every pollable workspace.
    pub workspaces: Vec<(String, String)>,
    pub created_at: HashMap<String, String>,
    pub global_archive: bool,
    pub repo_archive: HashMap<String, bool>,
    pub global_ci_fix: bool,
    pub repo_ci_fix: HashMap<String, bool>,
    pub repo_ci_prompt: HashMap<String, String>,
    pub ci_prompt: String,
    pub ci_cooldown: u64,
    pub ci_model: Option<String>,
    pub ci_backend: Option<String>,
}

impl PollSettings {
    pub fn archive_on_merge(&self, repo_id: &str) -> bool {
        self.repo_archive
            .get(repo_id)
            .copied()
            .unwrap_or(self.global_archive)
    }

    pub fn ci_auto_fix(&self, repo_id: &str) -> bool {
        self.repo_ci_fix
            .get(repo_id)
            .copied()
            .unwrap_or(self.global_ci_fix)
    }

    pub fn ci_prompt_for(&self, repo_id: &str) -> &str {
        self.repo_ci_prompt
            .get(repo_id)
            .map(String::as_str)
            .unwrap_or(&self.ci_prompt)
    }
}

/// `is_scm_pollable`: active, awake, with a worktree.
pub fn pollable(ws: &Workspace) -> bool {
    ws.status == WorkspaceStatus::Active
        && !ws.sleeping
        && ws
            .worktree_path
            .as_deref()
            .is_some_and(|p| !p.trim().is_empty())
}

pub fn parse_cooldown(raw: Option<String>) -> u64 {
    raw.and_then(|s| s.parse::<u64>().ok())
        .map(|s| s.clamp(CI_COOLDOWN_MIN, CI_COOLDOWN_MAX))
        .unwrap_or(CI_COOLDOWN_DEFAULT)
}

/// `load_scm_poll_settings_snapshot`.
pub fn load_settings(db: &Database) -> PollSettings {
    let get = |k: &str| {
        db.get_app_setting(k)
            .ok()
            .flatten()
            .filter(|v| !v.is_empty())
    };
    let active: Vec<Workspace> = db
        .list_workspaces()
        .unwrap_or_default()
        .into_iter()
        .filter(pollable)
        .collect();
    let repos: HashSet<String> = active.iter().map(|w| w.repository_id.clone()).collect();
    let per_repo = |suffix: &str| -> HashMap<String, String> {
        repos
            .iter()
            .filter_map(|r| Some((r.clone(), get(&format!("repo:{r}:{suffix}"))?)))
            .collect()
    };
    let flag = |m: HashMap<String, String>| -> HashMap<String, bool> {
        m.into_iter().map(|(k, v)| (k, v == "true")).collect()
    };
    // An explicit CI model takes its own provider; otherwise the global
    // default *pair* (`default_model` + `default_agent_backend`).
    let (ci_model, ci_backend) = match get("ci_auto_fix_model") {
        Some(m) => (Some(m), get("ci_auto_fix_model_provider")),
        None => (get("default_model"), get("default_agent_backend")),
    };
    PollSettings {
        created_at: active
            .iter()
            .map(|w| (w.id.clone(), w.created_at.clone()))
            .collect(),
        workspaces: active
            .into_iter()
            .map(|w| (w.id, w.repository_id))
            .collect(),
        global_archive: get("archive_on_merge").as_deref() == Some("true"),
        repo_archive: flag(per_repo("archive_on_merge")),
        global_ci_fix: get("ci_auto_fix_enabled").as_deref() == Some("true"),
        repo_ci_fix: flag(per_repo("ci_auto_fix_enabled")),
        repo_ci_prompt: per_repo("ci_auto_fix_prompt"),
        ci_prompt: get("ci_auto_fix_prompt")
            .unwrap_or_else(|| DEFAULT_CI_AUTO_FIX_PROMPT.to_string()),
        ci_cooldown: parse_cooldown(get("ci_auto_fix_cooldown_seconds")),
        ci_model,
        ci_backend,
    }
}

/// `tier_interval`: hot 30 s (focused, running, or active within 1 h),
/// warm 5 m (24 h), cold 30 m (7 d), stale 1 h (older or never seen).
pub fn tier_interval(
    workspace_id: &str,
    focused: Option<&str>,
    running: bool,
    activity: &HashMap<String, Instant>,
) -> Duration {
    if focused == Some(workspace_id) || running {
        return Duration::from_secs(30);
    }
    let Some(last) = activity.get(workspace_id) else {
        return Duration::from_secs(60 * 60);
    };
    let idle = last.elapsed();
    let h = 60 * 60;
    Duration::from_secs(if idle < Duration::from_secs(h) {
        30
    } else if idle < Duration::from_secs(24 * h) {
        5 * 60
    } else if idle < Duration::from_secs(7 * 24 * h) {
        30 * 60
    } else {
        h
    })
}

/// Workspaces due this tick.
pub fn due(
    settings: &PollSettings,
    focused: Option<&str>,
    running: &HashSet<String>,
    activity: &HashMap<String, Instant>,
    last_polled: &HashMap<String, Instant>,
    now: Instant,
) -> Vec<(String, String)> {
    settings
        .workspaces
        .iter()
        .filter(|(id, _)| {
            let every = tier_interval(id, focused, running.contains(id), activity);
            last_polled
                .get(id)
                .is_none_or(|last| now.duration_since(*last) >= every)
        })
        .cloned()
        .collect()
}

/// Whether a factory that is active or paused owns the workspace
/// (`in_running_factory_in`): its lead decides, not the automations.
pub fn in_running_factory(db: &Database, workspace_id: &str) -> bool {
    claudette::factory::status::factory_for_workspace(db, workspace_id)
        .ok()
        .flatten()
        .is_some_and(|m| matches!(m.status, FactoryStatus::Active | FactoryStatus::Paused))
}

/// Whether a CI failure may start a fix session here. Not in a factory, and
/// not in a review workspace: the failure is the pull request author's, and
/// nothing in there may edit files.
pub fn ci_fix_allowed(db: &Database, workspace_id: &str) -> bool {
    !in_running_factory(db, workspace_id) && super::scm::reviewed_pr(db, workspace_id).is_none()
}

/// `auto_archive_allowed`.
pub fn archive_allowed(db: &Database, workspace_id: &str) -> bool {
    claudette::ops::workspace::check_removable(db, workspace_id).is_ok()
        && !in_running_factory(db, workspace_id)
}

/// The archive decision for one poll result: the setting, then
/// `auto_archive::evaluate` (merged at/after creation, or an observed
/// open → merged transition of the same PR).
pub fn archive_verdict(
    enabled: bool,
    detail: &Detail,
    created_at: &str,
    observed_before: Option<&ObservedPr>,
) -> Option<u64> {
    let pr = detail.pull_request.as_ref().filter(|_| enabled)?;
    (auto_archive::evaluate(pr, created_at, observed_before) == AutoArchiveVerdict::Archive)
        .then_some(pr.number)
}

/// The poller: seed the caches, then tick forever (spawned by `Backend::start`).
pub async fn run(w: Worker) {
    let sh = shared();
    let _ = with_db(&w, |db| {
        seed_cache(db, shared());
        let now = Instant::now();
        let mut act = shared().activity.lock().unwrap_or_else(|e| e.into_inner());
        for (id, secs) in db.workspace_last_activity_seconds_ago().unwrap_or_default() {
            let ago = Duration::from_secs(secs.max(0) as u64);
            act.entry(id).or_insert(now.checked_sub(ago).unwrap_or(now));
        }
        Ok(())
    })
    .await;
    tokio::time::sleep(Duration::from_secs(5)).await;
    loop {
        tick(&w, sh).await;
        tokio::time::sleep(TICK).await;
    }
}

async fn running_workspaces(w: &Worker) -> HashSet<String> {
    let running: HashSet<String> = w
        .running
        .lock()
        .map(|r| r.keys().cloned().collect())
        .unwrap_or_default();
    let sessions = w.runtime.sessions.lock().await;
    sessions
        .iter()
        .filter(|(cs, _)| running.contains(*cs))
        .map(|(_, l)| l.workspace_id.clone())
        .collect()
}

async fn tick(w: &Worker, sh: &'static Shared) {
    let Ok(settings) = with_db(w, |db| Ok(load_settings(db))).await else {
        return;
    };
    let running = running_workspaces(w).await;
    let now = Instant::now();
    for id in &running {
        sh.activity
            .lock()
            .map(|mut a| a.insert(id.clone(), now))
            .ok();
    }
    let due = {
        let focus = sh.focus.lock().map(|f| f.clone()).unwrap_or_default();
        let activity = sh.activity.lock().map(|a| a.clone()).unwrap_or_default();
        let polled = sh.last_polled.lock().map(|p| p.clone()).unwrap_or_default();
        due(
            &settings,
            focus.as_deref(),
            &running,
            &activity,
            &polled,
            now,
        )
    };
    if due.is_empty() {
        return;
    }
    let Ok(reg) = registry(w).await else { return };
    let mut set = tokio::task::JoinSet::new();
    for (ws, repo) in due {
        let (w, reg) = (w.clone(), reg.clone());
        set.spawn(async move {
            let d = fetch_detail(&w, shared(), &reg, &ws, POLL_TTL).await;
            (ws, repo, d)
        });
    }
    let settings = Arc::new(settings);
    while let Some(res) = set.join_next().await {
        let Ok((ws, repo, detail)) = res else {
            continue;
        };
        // Always stamp `last_polled` (even on `None` or auth errors) so a
        // failing/unauthenticated workspace never tight-loops every 30s.
        // On error, push the next poll out by 15 minutes as backoff.
        let next_stamp = match &detail {
            Some(d) if d.error.is_none() => Instant::now(),
            _ => Instant::now() + std::time::Duration::from_secs(900),
        };
        sh.last_polled
            .lock()
            .map(|mut p| p.insert(ws.clone(), next_stamp))
            .ok();
        let Some(detail) = detail else { continue };
        emit_detail(w, &detail);
        if detail.error.is_none() {
            after_poll(w, sh, &reg, &settings, &ws, &repo, &detail).await;
        }
    }
}

// A provider response can arrive after checkout, sleep or a detached HEAD.
// Recheck Git immediately before an unattended action, including after logs.
pub(super) async fn still_on_branch(w: &Worker, detail: &Detail) -> bool {
    let id = detail.workspace_id.clone();
    let Ok(Some(path)) = with_db(w, move |db| {
        Ok(db
            .list_workspaces()
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|ws| ws.id == id && pollable(ws))
            .and_then(|ws| ws.worktree_path))
    })
    .await
    else {
        return false;
    };
    claudette::git::current_branch(&path)
        .await
        .is_ok_and(|name| name == detail.branch)
}

/// Archive-on-merge and CI auto-fix for one poll result.
async fn after_poll(
    w: &Worker,
    sh: &Shared,
    reg: &PluginRegistry,
    settings: &PollSettings,
    ws: &str,
    repo: &str,
    detail: &Detail,
) {
    // Read the prior observation before recording this one, so the
    // non-merged → merged transition is still visible to the gate.
    let observed_before = {
        let mut observed = sh.observed.lock().unwrap_or_else(|e| e.into_inner());
        let before = observed.get(ws).cloned();
        match &detail.pull_request {
            Some(pr) => observed.insert(ws.to_string(), ObservedPr::from_pr(pr)),
            None => observed.remove(ws),
        };
        before
    };
    let created = settings
        .created_at
        .get(ws)
        .map(String::as_str)
        .unwrap_or_default();
    if let Some(number) = archive_verdict(
        settings.archive_on_merge(repo),
        detail,
        created,
        observed_before.as_ref(),
    ) {
        let id = ws.to_string();
        if with_db(w, move |db| Ok(archive_allowed(db, &id))).await == Ok(true)
            && still_on_branch(w, detail).await
        {
            tracing::info!(target: "claudette::scm", workspace_id = ws, pr_number = number, "PR merged — auto-archiving workspace");
            w.emitter.emit(Event::Scm(Box::new(ScmUpdate::AutoArchive {
                branch: detail.branch.clone(),
                workspace_id: ws.to_string(),
                pr_number: Some(number),
            })));
            return;
        }
    }

    if !settings.ci_auto_fix(repo) {
        return;
    }
    let current = derive_overall_ci_status(&detail.ci_checks);
    let prev = sh
        .ci_last
        .lock()
        .map(|m| m.get(ws).cloned())
        .unwrap_or_default();
    let mut fire = ci_should_fire(prev.as_ref(), current.as_ref(), settings.ci_cooldown);
    if fire {
        let id = ws.to_string();
        let ws_busy = w.running.lock().ok().is_some_and(|m| !m.is_empty())
            && with_db(w, move |db| {
                let ids: std::collections::HashSet<String> = db
                    .list_chat_sessions_for_workspace(&id, false)
                    .map_err(|e| e.to_string())?
                    .into_iter()
                    .map(|c| c.id)
                    .collect();
                Ok(ids)
            })
            .await
            .is_ok_and(|ids| {
                w.running
                    .lock()
                    .ok()
                    .is_some_and(|r| r.keys().any(|k| ids.contains(k)))
            });
        let id2 = ws.to_string();
        fire = !ws_busy && with_db(w, move |db| Ok(ci_fix_allowed(db, &id2))).await == Ok(true);
    }
    let handled = fire && ci_auto_fix(w, reg, settings, ws, repo, detail).await;
    let next = next_ci_state(current, prev.as_ref(), handled, Instant::now());
    sh.ci_last
        .lock()
        .map(|mut m| m.insert(ws.to_string(), next))
        .ok();
}

/// `auto_create_ci_fix_session`: fetch the failure logs, render the prompt,
/// create the session, and let the UI send it.
async fn ci_auto_fix(
    w: &Worker,
    reg: &PluginRegistry,
    settings: &PollSettings,
    ws: &str,
    repo: &str,
    detail: &Detail,
) -> bool {
    let Ok(ctx) = context(w, ws).await else {
        return false;
    };
    let branch = ctx.workspace.branch_name.clone();
    if branch != detail.branch {
        return false;
    }
    let failed: Vec<String> = detail
        .ci_checks
        .iter()
        .filter(|c| c.status == CiCheckStatus::Failure)
        .map(|c| c.name.clone())
        .collect();
    let mut logs: Vec<CiFailureLog> = Vec::new();
    if let Some(provider) = &detail.provider {
        let args = serde_json::json!({ "branch": branch, "failed_checks": failed });
        match reg
            .call_operation(provider, "ci_failure_logs", args, ctx.info())
            .await
        {
            Ok(v) => logs = serde_json::from_value(v).unwrap_or_default(),
            Err(PluginError::OperationNotSupported(_)) => {}
            Err(e) => {
                tracing::warn!(target: "claudette::scm", provider, error = %e, "CI auto-fix failed to fetch failure logs")
            }
        }
    }
    if !still_on_branch(w, detail).await {
        return false;
    }
    let prompt = format_ci_prompt(
        settings.ci_prompt_for(repo),
        &detail.ci_checks,
        &logs,
        &branch,
        detail.pull_request.as_ref(),
    );
    let id = ws.to_string();
    let session = match with_db(w, move |db| {
        db.create_chat_session(&id).map_err(|e| e.to_string())
    })
    .await
    {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!(target: "claudette::scm", workspace_id = ws, error = %e, "CI auto-fix failed to create chat session");
            return false;
        }
    };
    let chat_session_id = session.id.clone();
    w.emitter.emit(Event::SessionCreated(session));
    w.emitter.emit(Event::Scm(Box::new(ScmUpdate::CiAutoFix {
        branch: detail.branch.clone(),
        workspace_id: ws.to_string(),
        chat_session_id,
        prompt,
        model: settings.ci_model.clone(),
        backend_id: settings.ci_backend.clone(),
    })));
    tracing::info!(target: "claudette::scm", workspace_id = ws, failed = failed.len(), "CI auto-fix created session");
    true
}
