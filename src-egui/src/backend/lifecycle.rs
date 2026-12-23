//! Workspace lifecycle operations through `claudette::ops`: sleep / wake,
//! rename, archive and delete.
//!
//! Each operation is split into a DB/git core that takes a database path and
//! an [`OpsHooks`] (tested against throwaway repos in `lifecycle_tests.rs`)
//! and the dispatch wrapper that also stops this process's agents for the
//! workspace and reports a [`LifecycleUpdate`]. Restore stays on
//! `Command::RestoreWorkspace` (`data::restore_workspace`).

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use claudette::db::{Database, PostDeleteHousekeeping};
use claudette::model::EndReason;
use claudette::ops::{
    NotificationEvent, OpsHooks, WorkspaceChangeKind, workspace as ops_workspace, workspace_sleep,
};

use super::{Emitter, Event, ToastKind, Worker};

#[derive(Debug, Clone)]
pub enum LifecycleCmd {
    Sleep {
        workspace_id: String,
    },
    Wake {
        workspace_id: String,
    },
    Rename {
        workspace_id: String,
        name: String,
    },
    Archive {
        workspace_id: String,
        /// Whether the repository's archive script runs (the consent modal's
        /// answer, or only when the repository auto-runs it).
        script: ScriptChoice,
        /// "Always run archive scripts for this repo": set
        /// `archive_script_auto_run` before archiving.
        remember_auto_run: bool,
        /// True for unattended `archive_on_merge`: refuse if any agent is
        /// running in this workspace rather than interrupting it.
        require_idle: bool,
    },
    Delete {
        workspace_id: String,
    },
}

/// The archive script decision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptChoice {
    /// Run it only if the repository opted into auto-run (the CLI path,
    /// and the sidebar when no script exists).
    AutoRunOnly,
    /// The user chose "Run & Archive".
    Run,
    /// The user chose "Archive without running".
    Skip,
}

#[derive(Debug, Clone)]
pub enum LifecycleUpdate {
    /// `OpsHooks::workspace_changed` from the core op.
    Changed {
        workspace_id: String,
        kind: WorkspaceChangeKind,
    },
    Slept {
        workspace_id: String,
        result: Result<(), String>,
    },
    /// `Ok(true)` when the workspace was asleep.
    Woke {
        workspace_id: String,
        result: Result<bool, String>,
    },
    /// `Ok(new_name)`.
    Renamed {
        workspace_id: String,
        result: Result<String, String>,
    },
    /// The first prompt named the workspace and its branch.
    AutoRenamed {
        workspace_id: String,
        name: String,
        branch: String,
    },
    /// `Ok(true)` when "delete branch on archive" removed the row for good.
    Archived {
        workspace_id: String,
        result: Result<bool, String>,
    },
    Deleted {
        workspace_id: String,
        result: Result<(), String>,
    },
}

/// The egui shell's [`OpsHooks`]: records every change (tests read it) and,
/// with an emitter, forwards it to the UI as [`LifecycleUpdate::Changed`]
/// (the sidebar and tray reconcile from it) and notifications as
/// [`Event::Notify`] (the session-start sound).
#[derive(Default)]
pub struct EguiHooks {
    emitter: Option<Emitter>,
    changes: Mutex<Vec<(String, WorkspaceChangeKind)>>,
    notes: Mutex<Vec<NotificationEvent>>,
}

impl EguiHooks {
    pub fn emitting(emitter: Emitter) -> Self {
        Self {
            emitter: Some(emitter),
            changes: Mutex::default(),
            notes: Mutex::default(),
        }
    }

    #[cfg(test)]
    pub fn changes(&self) -> Vec<(String, WorkspaceChangeKind)> {
        self.changes.lock().map(|c| c.clone()).unwrap_or_default()
    }

    #[cfg(test)]
    pub fn notifications(&self) -> Vec<NotificationEvent> {
        self.notes.lock().map(|c| c.clone()).unwrap_or_default()
    }
}

impl OpsHooks for EguiHooks {
    fn workspace_changed(&self, workspace_id: &str, kind: WorkspaceChangeKind) {
        if let Ok(mut c) = self.changes.lock() {
            c.push((workspace_id.to_string(), kind));
        }
        if let Some(e) = &self.emitter {
            e.emit(Event::Lifecycle(Box::new(LifecycleUpdate::Changed {
                workspace_id: workspace_id.to_string(),
                kind,
            })));
        }
    }

    fn notification(&self, event: NotificationEvent) {
        if let Ok(mut n) = self.notes.lock() {
            n.push(event);
        }
        if let Some(e) = &self.emitter {
            e.emit(Event::Notify(event));
        }
    }
}

// ------------------------------------------------------------------ cores

/// Set or clear the sleep flag (`workspace_sleep::set_sleeping`). Returns
/// whether the flag changed.
pub fn set_sleeping(
    db_path: &Path,
    hooks: &dyn OpsHooks,
    workspace_id: &str,
    sleeping: bool,
) -> Result<bool, String> {
    let db = Database::open(db_path).map_err(|e| e.to_string())?;
    let changed = workspace_sleep::set_sleeping(&db, hooks, workspace_id, sleeping)
        .map_err(|e| e.to_string())?;
    // Nothing watches a sleeping tree, so resolve fresh on wake.
    if sleeping
        && let Some(wt) = db
            .list_workspaces()
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|w| w.id == workspace_id)
            .and_then(|w| w.worktree_path)
    {
        super::env_watch::forget(Path::new(&wt));
    }
    Ok(changed)
}

/// `rename_workspace`: validate and rename. Returns the stored (trimmed) name.
pub fn rename(
    db_path: &Path,
    hooks: &dyn OpsHooks,
    workspace_id: &str,
    new_name: &str,
) -> Result<String, String> {
    let trimmed = new_name.trim().to_string();
    if !claudette::workspace_alloc::is_valid_workspace_name(&trimmed) {
        return Err("Invalid workspace name. Use letters, numbers, and hyphens only.".into());
    }
    if trimmed.len() > 60 {
        return Err("Workspace name must be 60 characters or fewer".into());
    }
    let db = Database::open(db_path).map_err(|e| e.to_string())?;
    db.update_workspace_name(workspace_id, &trimmed)
        .map_err(|e| {
            if e.to_string().contains("UNIQUE constraint failed") {
                "A workspace with this name already exists in this repository".to_string()
            } else {
                e.to_string()
            }
        })?;
    hooks.workspace_changed(workspace_id, WorkspaceChangeKind::Renamed);
    Ok(trimmed)
}

/// What [`archive`] did besides the op itself.
#[derive(Debug, Clone, PartialEq)]
pub struct ArchiveOutcome {
    /// "Delete branch on archive" was on: the row is gone, not Archived.
    pub deleted: bool,
    /// The archive script ran and failed or timed out (toasted).
    pub script_failure: Option<String>,
}

/// [`archive_with`] running the script only when the repository auto-runs
/// it (the CLI's `archive_workspace`).
#[cfg(test)]
pub async fn archive(
    db_path: &Path,
    hooks: &dyn OpsHooks,
    workspace_id: &str,
) -> Result<ArchiveOutcome, String> {
    archive_with(db_path, hooks, workspace_id, ScriptChoice::AutoRunOnly).await
}

/// `archive_workspace_inner` minus the per-process teardown (the caller
/// stops agents first): the factory-lead guard, the
/// `git_delete_branch_on_archive` setting, the repository's archive script
/// per `choice`, then `ops::workspace::archive`.
pub async fn archive_with(
    db_path: &Path,
    hooks: &dyn OpsHooks,
    workspace_id: &str,
    choice: ScriptChoice,
) -> Result<ArchiveOutcome, String> {
    archive_with_override(db_path, hooks, workspace_id, choice, None).await
}

/// [`archive_with`] allowing an explicit `delete_branch` override (used by
/// CLI `claudette workspace archive --no-delete-branch`).
pub async fn archive_with_override(
    db_path: &Path,
    hooks: &dyn OpsHooks,
    workspace_id: &str,
    choice: ScriptChoice,
    delete_branch_override: Option<bool>,
) -> Result<ArchiveOutcome, String> {
    let mut db = Database::open(db_path).map_err(|e| e.to_string())?;
    ops_workspace::check_removable(&db, workspace_id).map_err(|e| e.to_string())?;
    let delete_branch = delete_branch_override.unwrap_or_else(|| {
        db.get_app_setting("git_delete_branch_on_archive")
            .ok()
            .flatten()
            .as_deref()
            == Some("true")
    });

    // The sidebar asks first (`ScriptChoice::Run` / `Skip`) unless the
    // repository opted into auto-run; the CLI runs only the auto-run case.
    let ws = db
        .list_workspaces()
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|w| w.id == workspace_id);
    let repo = match &ws {
        Some(ws) => db
            .get_repository(&ws.repository_id)
            .map_err(|e| e.to_string())?,
        None => None,
    };
    let mut script_failure = None;
    let run = match choice {
        ScriptChoice::Run => true,
        ScriptChoice::Skip => false,
        ScriptChoice::AutoRunOnly => repo.as_ref().is_some_and(|r| r.archive_script_auto_run),
    };
    if let (Some(ws), Some(repo)) = (&ws, &repo)
        && run
        && let Some(wt) = &ws.worktree_path
    {
        let _in_use = claudette::code_trust::in_use::in_use(db_path, Path::new(wt)).await?;
        let env = super::workspace_env::for_archive(&db, ws, repo, wt).await;
        let result = ops_workspace::resolve_and_run_archive(
            ws,
            Path::new(&repo.path),
            Path::new(wt),
            repo.archive_script.as_deref(),
            repo.base_branch.as_deref(),
            repo.default_remote.as_deref(),
            Some(&env),
        )
        .await;
        if let Some(r) = &result {
            record_archive_result(&db, workspace_id, r);
        }
        if let Some(r) = result
            && !r.success
        {
            script_failure = Some(if r.timed_out {
                "Archive script timed out".to_string()
            } else {
                format!("Archive script failed: {}", r.output.trim())
            });
        }
    }

    ops_workspace::archive(
        &mut db,
        hooks,
        ops_workspace::ArchiveParams {
            workspace_id,
            delete_branch,
        },
    )
    .await
    .map_err(|e| e.to_string())?;
    if let Some(wt) = ws.as_ref().and_then(|w| w.worktree_path.as_deref()) {
        super::env_watch::forget(Path::new(wt));
    }
    if delete_branch && let Some(ws) = &ws {
        crate::backend::settings::agents::mcp::forget_if_unused(db_path, &ws.repository_id).await;
    }
    Ok(ArchiveOutcome {
        deleted: delete_branch,
        script_failure,
    })
}

fn record_archive_result(db: &Database, workspace_id: &str, result: &ops_workspace::SetupResult) {
    use claudette::model::{ChatMessage, ChatRole};
    let Ok(Some(chat_session_id)) = db.default_session_id_for_workspace(workspace_id) else {
        return;
    };
    let label = if result.source == "repo" {
        ".claudette.json"
    } else {
        "settings"
    };
    let status = if result.timed_out {
        "timed out"
    } else if result.success {
        "completed"
    } else {
        "failed"
    };
    let mut content = format!("Archive script ({label}) {status}");
    if !result.output.is_empty() {
        content.push_str(":\n");
        content.push_str(&result.output);
    }
    let message = ChatMessage {
        id: uuid::Uuid::new_v4().to_string(),
        workspace_id: workspace_id.to_string(),
        chat_session_id,
        role: ChatRole::System,
        content,
        cost_usd: None,
        duration_ms: None,
        created_at: chrono::Utc::now().timestamp().to_string(),
        thinking: None,
        input_tokens: None,
        output_tokens: None,
        cache_read_tokens: None,
        cache_creation_tokens: None,
        scheduled_task_id: None,
    };
    if let Err(error) = db.insert_chat_message(&message) {
        tracing::warn!(target: "claudette::workspace", %error, "failed to record archive script result");
    }
}

/// Everything the background half of a delete needs
/// (`workspace_delete.rs` `DeleteCleanupPlan`).
#[derive(Debug, Clone)]
pub struct DeletePlan {
    pub workspace_id: String,
    pub repository_id: String,
    pub repo_path: Option<String>,
    pub worktree_path: Option<String>,
    pub branch_name: String,
    pub worktree_base: PathBuf,
    pub housekeeping: PostDeleteHousekeeping,
}

/// The foreground half of a delete: refuse a factory lead, then remove the
/// row (and its frozen summary) in one transaction. `Ok(None)` when the row
/// is already gone. Fires `Deleted` either way, so a ghost row reconciles
/// away.
pub fn commit_delete(
    db_path: &Path,
    hooks: &dyn OpsHooks,
    workspace_id: &str,
) -> Result<Option<DeletePlan>, String> {
    let db = Database::open(db_path).map_err(|e| e.to_string())?;
    let Some(ws) = db
        .list_workspaces()
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|w| w.id == workspace_id)
    else {
        hooks.workspace_changed(workspace_id, WorkspaceChangeKind::Deleted);
        return Ok(None);
    };
    ops_workspace::check_removable(&db, workspace_id).map_err(|e| e.to_string())?;
    let repo_path = db
        .get_repository(&ws.repository_id)
        .map_err(|e| e.to_string())?
        .map(|r| r.path);
    let worktree_base = super::data::worktree_base(&db);
    let housekeeping = db
        .delete_workspace_with_summary_deferring_housekeeping(workspace_id)
        .map_err(|e| e.to_string())?;
    hooks.workspace_changed(workspace_id, WorkspaceChangeKind::Deleted);
    Ok(Some(DeletePlan {
        workspace_id: workspace_id.to_string(),
        repository_id: ws.repository_id,
        repo_path,
        worktree_path: ws.worktree_path,
        branch_name: ws.branch_name,
        worktree_base,
        housekeeping,
    }))
}

/// The background half: remove the worktree and force-delete the branch,
/// then run the deferred SQLite housekeeping.
pub async fn cleanup_delete(db_path: &Path, plan: DeletePlan) {
    if let Some(wt) = &plan.worktree_path {
        super::env_watch::forget(Path::new(wt));
    }
    crate::backend::settings::agents::mcp::forget_if_unused(db_path, &plan.repository_id).await;
    if let Some(repo_path) = &plan.repo_path {
        claudette::git::remove_worktree_and_branch_fast(
            repo_path,
            plan.worktree_path.as_deref(),
            &plan.branch_name,
            Some(&plan.worktree_base),
        )
        .await;
    }
    if !plan.housekeeping.is_empty() {
        let path = db_path.to_path_buf();
        let work = plan.housekeeping;
        let _ = crate::backend::blocking(move || {
            if let Ok(db) = Database::open(&path) {
                db.run_post_delete_housekeeping(work);
            }
        })
        .await;
    }
    tracing::debug!(
        target: "claudette::workspace",
        workspace_id = %plan.workspace_id,
        "egui workspace delete cleanup finished"
    );
}

// --------------------------------------------------------------- dispatch

/// Stop every agent process this shell runs for the workspace and drop its
/// pending prompts (`stop_workspace_agents` in `workspace_sleep.rs`). The
/// next turn resumes the conversation with `--resume`.
pub(crate) async fn stop_workspace_agents(
    w: &Worker,
    workspace_id: &str,
    reason: fn(bool) -> EndReason,
) {
    let removed: Vec<(String, super::agent_runtime::Live)> = {
        let mut sessions = w.runtime.sessions.lock().await;
        let keys: Vec<String> = sessions
            .iter()
            .filter(|(_, l)| l.workspace_id == workspace_id)
            .map(|(k, _)| k.clone())
            .collect();
        keys.into_iter()
            .filter_map(|k| sessions.remove(&k).map(|l| (k, l)))
            .collect()
    };
    if removed.is_empty() {
        return;
    }
    let mut ended = Vec::new();
    for (chat_session_id, live) in removed {
        let mid_turn = w
            .running
            .lock()
            .map(|r| r.contains_key(&chat_session_id))
            .unwrap_or(false);
        let _ = claudette::agent::stop_agent_graceful(live.session.pid()).await;
        let ids = w.runtime.drain_pending(&chat_session_id);
        super::mcp_bridge::resolved(w, &chat_session_id, ids);
        if !live.session_id.is_empty() {
            ended.push((live.session_id.clone(), reason(mid_turn)));
        }
    }
    let _ = super::with_db(w, move |db| {
        for (sid, why) in ended {
            let _ = db.end_agent_session(&sid, why);
        }
        Ok(())
    })
    .await;
}

/// Run a DB core on the blocking pool with hooks that emit.
async fn blocking<T, F>(w: &Worker, f: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(&Path, &EguiHooks) -> Result<T, String> + Send + 'static,
{
    let path = w.db_path.clone();
    let hooks = EguiHooks::emitting(w.emitter.clone());
    crate::backend::blocking(move || f(&path, &hooks))
        .await
        .map_err(|e| e.to_string())?
}

fn emit(w: &Worker, u: LifecycleUpdate) {
    w.emitter.emit(Event::Lifecycle(Box::new(u)));
}

pub async fn dispatch(w: &Worker, cmd: LifecycleCmd) {
    match cmd {
        LifecycleCmd::Sleep { workspace_id } => {
            // The flag first, so a background loop that ticks during the
            // teardown already sees the workspace asleep.
            let id = workspace_id.clone();
            let result = blocking(w, move |p, h| set_sleeping(p, h, &id, true)).await;
            if result.is_ok() {
                stop_workspace_agents(w, &workspace_id, EndReason::for_sleep).await;
            }
            emit(
                w,
                LifecycleUpdate::Slept {
                    workspace_id,
                    result: result.map(|_| ()),
                },
            );
        }
        LifecycleCmd::Wake { workspace_id } => {
            let id = workspace_id.clone();
            let result = blocking(w, move |p, h| set_sleeping(p, h, &id, false)).await;
            emit(
                w,
                LifecycleUpdate::Woke {
                    workspace_id,
                    result,
                },
            );
        }
        LifecycleCmd::Rename { workspace_id, name } => {
            let id = workspace_id.clone();
            let result = blocking(w, move |p, h| rename(p, h, &id, &name)).await;
            emit(
                w,
                LifecycleUpdate::Renamed {
                    workspace_id,
                    result,
                },
            );
        }
        LifecycleCmd::Archive {
            workspace_id,
            script,
            remember_auto_run,
            require_idle,
        } => {
            // Refuse before stopping anything (a factory lead keeps running).
            let id = workspace_id.clone();
            let guard = super::with_db(w, move |db| {
                ops_workspace::check_removable(db, &id).map_err(|e| e.to_string())?;
                let sessions = if require_idle {
                    db.list_chat_sessions_for_workspace(&id, true)
                        .map_err(|e| e.to_string())?
                        .into_iter()
                        .map(|s| s.id)
                        .collect::<Vec<_>>()
                } else {
                    Vec::new()
                };
                Ok::<_, String>(sessions)
            })
            .await;
            struct IdleOpGuard<'a> {
                worker: &'a Worker,
                workspace_id: String,
            }
            impl Drop for IdleOpGuard<'_> {
                fn drop(&mut self) {
                    self.worker.runtime.release_workspace_op(&self.workspace_id);
                }
            }
            let result = match guard {
                Err(e) => Err(e),
                Ok(sessions) => {
                    let _idle_guard = if require_idle {
                        let extra_running = w
                            .running
                            .lock()
                            .is_ok_and(|r| sessions.iter().any(|sid| r.contains_key(sid)));
                        match w.runtime.reserve_workspace_op(&workspace_id, extra_running) {
                            Ok(()) => Some(IdleOpGuard {
                                worker: w,
                                workspace_id: workspace_id.clone(),
                            }),
                            Err(e) => {
                                emit(
                                    w,
                                    LifecycleUpdate::Archived {
                                        workspace_id,
                                        result: Err(e),
                                    },
                                );
                                return;
                            }
                        }
                    } else {
                        None
                    };
                    if remember_auto_run {
                        remember_archive_auto_run(w, &workspace_id).await;
                    }
                    stop_workspace_agents(w, &workspace_id, |_| EndReason::Completed).await;
                    // `ops::workspace::archive` holds `&mut Database` across
                    // awaits; drive it on a blocking thread like `restore`.
                    let handle = tokio::runtime::Handle::current();
                    let id = workspace_id.clone();
                    blocking(w, move |p, h| {
                        handle.block_on(archive_with(p, h, &id, script))
                    })
                    .await
                }
            };
            if let Ok(out) = &result
                && let Some(msg) = &out.script_failure
            {
                w.emitter.toast(ToastKind::Error, msg.clone());
            }
            emit(
                w,
                LifecycleUpdate::Archived {
                    workspace_id,
                    result: result.map(|o| o.deleted),
                },
            );
        }
        LifecycleCmd::Delete { workspace_id } => {
            let id = workspace_id.clone();
            let result = blocking(w, move |p, h| commit_delete(p, h, &id)).await;
            let plan = match result {
                Ok(plan) => {
                    emit(
                        w,
                        LifecycleUpdate::Deleted {
                            workspace_id: workspace_id.clone(),
                            result: Ok(()),
                        },
                    );
                    plan
                }
                Err(e) => {
                    emit(
                        w,
                        LifecycleUpdate::Deleted {
                            workspace_id,
                            result: Err(e),
                        },
                    );
                    return;
                }
            };
            // Agents release their directory handles before the worktree
            // goes (Windows), then the slow disk + SQLite work.
            stop_workspace_agents(w, &workspace_id, |_| EndReason::Completed).await;
            if let Some(plan) = plan {
                cleanup_delete(&w.db_path, plan).await;
            }
        }
    }
}

/// `setArchiveScriptAutoRun(repo, true)` from the consent modal's
/// "Always run archive scripts for this repo".
async fn remember_archive_auto_run(w: &Worker, workspace_id: &str) {
    let id = workspace_id.to_string();
    let _ = super::with_db(w, move |db| {
        let repo_id = db
            .list_workspaces()
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|x| x.id == id)
            .map(|x| x.repository_id)
            .ok_or("Workspace not found")?;
        db.update_repository_archive_script_auto_run(&repo_id, true)
            .map_err(|e| e.to_string())
    })
    .await;
}

/// `archive_workspace` over IPC: honors `delete_branch` and
/// `skip_archive_script` overrides (e.g. `--no-delete-branch`), runs factory
/// guard + agent teardown + core op with emitting hooks.
pub async fn archive_for_ipc(
    w: &Worker,
    workspace_id: String,
    delete_branch: Option<bool>,
    skip_archive_script: bool,
) -> Result<serde_json::Value, String> {
    let id = workspace_id.clone();
    let info = super::with_db(w, move |db| {
        ops_workspace::check_removable(db, &id).map_err(|e| e.to_string())?;
        let ws = db
            .list_workspaces()
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|x| x.id == id)
            .ok_or_else(|| "Workspace not found".to_string())?;
        Ok((ws.worktree_path.clone(), ws.repository_id.clone()))
    })
    .await?;
    stop_workspace_agents(w, &workspace_id, |_| EndReason::Completed).await;
    let handle = tokio::runtime::Handle::current();
    let id = workspace_id.clone();
    let choice = if skip_archive_script {
        ScriptChoice::Skip
    } else {
        ScriptChoice::AutoRunOnly
    };
    let out = blocking(w, move |p, h| {
        handle.block_on(archive_with_override(p, h, &id, choice, delete_branch))
    })
    .await?;
    if let Some(msg) = &out.script_failure {
        w.emitter.toast(ToastKind::Error, msg.clone());
    }
    emit(
        w,
        LifecycleUpdate::Archived {
            workspace_id,
            result: Ok(out.deleted),
        },
    );
    Ok(serde_json::json!({
        "branch_deleted": out.deleted,
        "worktree_path": info.0,
        "repository_id": info.1,
        "delete_branch": out.deleted,
        "archive_result": out.script_failure,
    }))
}

#[cfg(test)]
#[path = "lifecycle_tests.rs"]
mod tests;
