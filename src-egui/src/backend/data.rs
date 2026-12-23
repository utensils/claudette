//! Data loading and workspace operations (everything except agent turns).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use claudette::db::Database;
use claudette::model::WorkspaceStatus;
use claudette::ops::workspace as ops_workspace;

use super::{Diagnostics, Event, Hydration, PrSummary, ToastKind, Worker, with_db};

/// Page size for transcript loading.
pub const MESSAGE_PAGE: i64 = 200;

/// Cap for non-ignored worktree paths in checkpoint comparisons.
const MAX_FILES: usize = 50_000;

fn parse_pr(json: &str, ci_json: Option<&str>) -> Option<PrSummary> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    if v.is_null() {
        return None;
    }
    let str_of = |k: &str| v.get(k).and_then(|s| s.as_str()).map(str::to_string);
    Some(PrSummary {
        number: v.get("number").and_then(|n| n.as_i64()),
        state: str_of("state"),
        title: str_of("title"),
        url: str_of("url"),
        draft: v.get("draft").and_then(|d| d.as_bool()).unwrap_or(false),
        ci_status: str_of("ci_status"),
        checks: ci_json
            .map(crate::views::pr_banner::parse_checks)
            .unwrap_or_default(),
    })
}

/// Everything the window needs to show, from the database.
pub fn read(db_path: &Path) -> Result<Hydration, String> {
    let db = claudette::db::Database::open(db_path).map_err(|e| e.to_string())?;
    let mut repositories = db.list_repositories().map_err(|e| e.to_string())?;
    // Drives the `!` badge.
    for r in &mut repositories {
        r.path_valid = Path::new(&r.path).is_dir();
    }
    let workspaces = db.list_workspaces().map_err(|e| e.to_string())?;
    let last_messages = db.last_message_per_workspace().unwrap_or_default();
    let active_branches: HashMap<_, _> = workspaces
        .iter()
        .filter(|ws| ws.status == WorkspaceStatus::Active)
        .map(|ws| (ws.id.as_str(), ws.branch_name.as_str()))
        .collect();
    let scm_pr = db
        .load_all_scm_status_cache()
        .unwrap_or_default()
        .into_iter()
        .filter_map(|row| {
            if active_branches.get(row.workspace_id.as_str()).copied()
                != Some(row.branch_name.as_str())
            {
                return None;
            }
            let pr = parse_pr(row.pr_json.as_deref()?, row.ci_json.as_deref())?;
            Some((row.workspace_id, pr))
        })
        .collect();
    // Every app setting: the Settings page shows "Modified" state and
    // counts for all registry keys, and the reads are one small table.
    let settings: HashMap<String, String> = db
        .list_app_settings_with_prefix("")
        .unwrap_or_default()
        .into_iter()
        .collect();
    let metrics = claudette::metrics::dashboard_metrics_in_range(
        db_path,
        Some(crate::state::DEFAULT_METRICS_RANGE),
    )
    .ok();
    Ok(Hydration {
        repositories,
        workspaces,
        last_messages,
        scm_pr,
        scm_links: super::review::links(&db).unwrap_or_default(),
        settings,
        metrics,
    })
}

pub async fn hydrate(w: &Worker) {
    let db_path = w.db_path.clone();
    let result =
        crate::backend::blocking(move || crate::early::take().unwrap_or_else(|| read(&db_path)))
            .await
            .unwrap_or_else(|e| Err(e.to_string()));

    let hydration = match result {
        Ok(h) => h,
        Err(e) => {
            w.emitter.emit(Event::HydrateFailed(e));
            return;
        }
    };

    // Prime the interactive-shell env in the background so the first agent
    // spawn sees the user's PATH (prompt-free: a login-shell probe only).
    let deny: Vec<String> = hydration
        .settings
        .get("shell_env:denylist")
        .map(|s| {
            s.lines()
                .map(str::to_string)
                .filter(|l| !l.is_empty())
                .collect()
        })
        .unwrap_or_default();
    claudette::env::prewarm_shell_env(deny);

    let repos = hydration.repositories.clone();
    w.emitter.emit(Event::Hydrated(Box::new(hydration)));

    // Asks git, so the window does not wait for it.
    let found = crate::backend::repo_ops::backfill_remotes(&w.db_path, repos).await;
    w.emitter.emit(Event::RepoDefaults(found));

    // The foreground branch loop reconciles worktrees as soon as the window
    // is active. Do not duplicate those probes here or wake sleeping rows.
    let diag = crate::backend::blocking(|| Diagnostics {
        claude_path: Some(
            claudette::agent::resolve_claude_path_blocking()
                .to_string_lossy()
                .into_owned(),
        ),
        git_path: Some(
            claudette::git::resolve_git_path_blocking()
                .to_string_lossy()
                .into_owned(),
        ),
        codex_path: Some(
            claudette::agent::resolve_codex_path_blocking()
                .to_string_lossy()
                .into_owned(),
        ),
    })
    .await
    .unwrap_or_default();
    w.emitter.emit(Event::Diagnostics(diag));
}

pub async fn refresh_metrics(w: &Worker, range: Option<claudette::metrics::MetricsRange>) {
    let path = w.db_path.clone();
    if let Ok(Ok(m)) = crate::backend::blocking(move || {
        claudette::metrics::dashboard_metrics_in_range(&path, range)
    })
    .await
    {
        w.emitter.emit(Event::Metrics(Box::new(m)));
    }
}

pub async fn load_sessions(w: &Worker, workspace_id: String) {
    let id = workspace_id.clone();
    match with_db(w, move |db| super::sessions::list(db, &id)).await {
        Ok((sessions, recent)) => w.emitter.emit(Event::Sessions {
            workspace_id,
            sessions,
            recent,
        }),
        Err(e) => {
            w.emitter.emit(Event::SessionListFailed(workspace_id));
            w.emitter
                .toast(ToastKind::Error, format!("Failed to load sessions: {e}"));
        }
    }
}

pub async fn load_messages(w: &Worker, chat_session_id: String, before: Option<String>) {
    let id = chat_session_id.clone();
    let prepended = before.is_some();
    if !prepended
        && let Err(e) = super::turn::progress::sweep(w, &id, crate::os::background::enabled()).await
    {
        tracing::warn!(target:"claudette::egui",error=%e,"could not refresh interrupted workflow history");
    }
    let result = with_db(w, move |db| {
        let messages = db
            .list_chat_messages_page(&id, MESSAGE_PAGE, before.as_deref())
            .map_err(|e| e.to_string())?;
        let turns = if before.is_none() {
            db.list_completed_turns_for_session(&id).unwrap_or_default()
        } else {
            Vec::new()
        };
        use claudette::model::{AttachmentOrigin, ChatRole};
        let mut ids = messages.iter().map(|m| m.id.as_str()).collect::<Vec<_>>();
        // The first assistant may have a prompt just beyond the page edge.
        // Include its deliveries without importing the hidden user's own files.
        let anchor = match messages.iter().find(|m| m.role != ChatRole::System) {
            Some(m) if m.role == ChatRole::Assistant => db
                .previous_user_message_id(&id, &m.id)
                .map_err(|e| e.to_string())?,
            _ => None,
        };
        if let Some(anchor) = anchor.as_deref() {
            ids.push(anchor);
        }
        let mut attachments = db
            .list_attachment_metadata(&ids)
            .map_err(|e| e.to_string())?;
        attachments.retain(|a| {
            a.origin == AttachmentOrigin::Agent || Some(&a.message_id) != anchor.as_ref()
        });
        // Filter to the same anchors as agent files. Only the user just
        // beyond this page can have a reply in it.
        let mut conclusions = db.list_agent_conclusions_for_session(&id)
            .unwrap_or_else(|e| {
                tracing::warn!(target:"claudette::egui", error=%e, "could not load chat conclusions");
                Vec::new()
            });
        conclusions.retain(|c| c.message_id.as_deref().is_some_and(|id| ids.contains(&id)));
        let checkpoints = before
            .is_none()
            .then(|| db.list_checkpoints_for_session(&id).unwrap_or_default());
        Ok((messages, turns, attachments, conclusions, checkpoints))
    })
    .await;
    match result {
        Ok((messages, turns, attachments, conclusions, checkpoints)) => {
            let has_more = messages.len() as i64 >= MESSAGE_PAGE;
            w.emitter.emit(Event::Messages {
                chat_session_id,
                messages,
                conclusions,
                attachments,
                turns,
                checkpoints,
                prepended,
                has_more,
            });
        }
        Err(error) if !prepended => w.emitter.emit(Event::MessagesFailed {
            chat_session_id,
            error,
        }),
        Err(e) => w
            .emitter
            .toast(ToastKind::Error, format!("Failed to load messages: {e}")),
    }
}

pub async fn archive_session(
    w: &Worker,
    workspace_id: String,
    chat_session_id: String,
    auto_replace: bool,
) -> Result<Option<claudette::model::ChatSession>, String> {
    super::turn::close_session(w, chat_session_id.clone()).await;
    let (ws, cs) = (workspace_id.clone(), chat_session_id.clone());
    let replacement = with_db(w, move |db| {
        if auto_replace {
            db.archive_chat_session_ensuring_active(&cs, &ws)
                .map_err(|e| e.to_string())
        } else {
            db.archive_chat_session_only(&cs)
                .map_err(|e| e.to_string())?;
            Ok(None)
        }
    })
    .await?;
    w.emitter.emit(Event::SessionArchived {
        workspace_id,
        chat_session_id,
        replacement: replacement.clone(),
    });
    Ok(replacement)
}

pub async fn rename_session(w: &Worker, id: String, name: &str) -> Result<(), String> {
    let name = claudette::model::validate_session_name(name).map_err(String::from)?;
    let (cs, new) = (id.clone(), name.clone());
    with_db(w, move |db| {
        db.rename_chat_session(&cs, &new).map_err(|e| e.to_string())
    })
    .await?;
    w.emitter.emit(Event::SessionRenamed {
        chat_session_id: id,
        name,
    });
    Ok(())
}

pub async fn reorder_sessions(w: &Worker, ws: String, mut ids: Vec<String>) {
    let workspace_id = ws.clone();
    if let Err(e) = with_db(w, move |db| {
        for session in db
            .list_chat_sessions_for_workspace(&ws, true)
            .map_err(|e| e.to_string())?
        {
            if !ids.contains(&session.id) {
                ids.push(session.id);
            }
        }
        db.reorder_chat_sessions(&ws, &ids)
            .map_err(|e| e.to_string())
    })
    .await
    {
        w.emitter
            .toast(ToastKind::Error, format!("Failed to reorder sessions: {e}"));
        load_sessions(w, workspace_id).await;
    }
}

pub(crate) fn worktree_base(db: &Database) -> PathBuf {
    db.get_app_setting("worktree_base_dir")
        .ok()
        .flatten()
        .map(PathBuf::from)
        .unwrap_or_else(|| claudette::path::claudette_home().join("workspaces"))
}

/// `ops::workspace::{create, restore}` hold `&mut Database` across awaits
/// (not `Send`), so they run on a blocking thread driving the future with
/// the runtime handle.
pub async fn create_workspace(
    w: &Worker,
    repo_id: String,
    name: String,
    input_values: Option<HashMap<String, String>>,
) {
    if let Err(e) = create_workspace_result(w, repo_id, name, input_values, true).await {
        w.emitter.emit(Event::WorkspaceSubmitted(Err(e)));
    }
}

/// The branch always uses the safe slug. Only a message from the generator becomes a local chat note.
fn generated_workspace_name(
    generated: claudette::names::GeneratedName,
) -> (String, Option<String>) {
    let slug = generated.slug();
    let note = match generated.easter_egg {
        Some(claudette::names::EasterEgg::Message(message)) => Some(message),
        _ => None,
    };
    (slug, note)
}

/// Desktop actions (new workspace or start work on an SCM item) can
/// review a setup script. Only the creation form owns its submit latch.
pub async fn create_workspace_result(
    w: &Worker,
    repo_id: String,
    name: String,
    input_values: Option<HashMap<String, String>>,
    submitted: bool,
) -> Result<serde_json::Value, String> {
    let (name, name_message) = if submitted && name.trim().is_empty() {
        generated_workspace_name(claudette::names::NameGenerator::new().generate())
    } else {
        (name, None)
    };
    let announce = |w: &Worker, ws: &claudette::model::Workspace, sid: &str| {
        if submitted {
            w.emitter.emit(Event::WorkspaceSubmitted(Ok(())));
        }
        w.emitter.emit(Event::WorkspaceCreated {
            workspace: Box::new(ws.clone()),
            default_session_id: sid.to_string(),
            name_message,
        })
    };
    create_workspace_inner(
        w,
        repo_id,
        name,
        super::setup::Policy::Interactive,
        input_values,
        false,
        announce,
    )
    .await
}

/// The CLI's `create_workspace`: `preserve_name` (keep the supplied
/// name and branch after the first prompt,
/// `ops::workspace::create_preserving_supplied_name`) and `input_values`.
/// Announced without selecting it or closing the creation form: the
/// user did not ask for this create here, so only the row is added.
pub async fn create_workspace_for_ipc(
    w: &Worker,
    repo_id: String,
    name: String,
    skip_setup: bool,
    preserve_name: bool,
    input_values: Option<HashMap<String, String>>,
) -> Result<serde_json::Value, String> {
    let announce = |w: &Worker, ws: &claudette::model::Workspace, sid: &str| {
        w.emitter.emit(Event::Scheduler(Box::new(
            super::scheduler::SchedUpdate::WorkspaceAdded {
                workspace: Box::new(ws.clone()),
                default_session_id: sid.to_string(),
            },
        )));
    };
    create_workspace_inner(
        w,
        repo_id,
        name,
        super::setup::Policy::unattended(skip_setup),
        input_values,
        preserve_name,
        announce,
    )
    .await
}

/// [`create_workspace_result`] with the repository input values and how the
/// new row reaches the UI (`announce`, called before the setup script runs).
/// The scheduler passes the repository's input defaults and announces the
/// workspace without selecting it.
pub async fn create_workspace_with(
    w: &Worker,
    repo_id: String,
    name: String,
    skip_setup: bool,
    input_values: Option<HashMap<String, String>>,
    announce: impl FnOnce(&Worker, &claudette::model::Workspace, &str),
) -> Result<serde_json::Value, String> {
    create_workspace_inner(
        w,
        repo_id,
        name,
        super::setup::Policy::unattended(skip_setup),
        input_values,
        false,
        announce,
    )
    .await
}

async fn create_workspace_inner(
    w: &Worker,
    repo_id: String,
    name: String,
    policy: super::setup::Policy,
    input_values: Option<HashMap<String, String>>,
    preserve_name: bool,
    announce: impl FnOnce(&Worker, &claudette::model::Workspace, &str),
) -> Result<serde_json::Value, String> {
    let path = w.db_path.clone();
    let handle = tokio::runtime::Handle::current();
    let hooks = super::lifecycle::EguiHooks::emitting(w.emitter.clone());
    let (out, repo) = crate::backend::blocking(move || {
        handle.block_on(async move {
            let mut db = Database::open(&path).map_err(|e| e.to_string())?;
            let (mode, custom) = ops_workspace::read_branch_prefix_settings(&db);
            let prefix = ops_workspace::resolve_branch_prefix(&mode, &custom).await;
            let base = worktree_base(&db);
            let name = if name.trim().is_empty() {
                claudette::names::NameGenerator::new().generate().slug()
            } else {
                name.trim().to_string()
            };
            let params = ops_workspace::CreateParams {
                repo_id: &repo_id,
                name: &name,
                branch_prefix: &prefix,
                input_values: input_values.as_ref(),
                base_branch_override: None,
                branch_name_override: None,
                // Fork PRs come in through the review op, which passes
                // `Untrusted`.
                code_trust: claudette::model::CodeTrust::Trusted,
            };
            let out = if preserve_name {
                ops_workspace::create_preserving_supplied_name(&mut db, &hooks, &base, params).await
            } else {
                ops_workspace::create(&mut db, &hooks, &base, params).await
            }
            .map_err(|e| e.to_string())?;
            let repo = db.get_repository(&repo_id).map_err(|e| e.to_string())?;
            Ok::<_, String>((out, repo))
        })
    })
    .await
    .map_err(|e| e.to_string())??;

    let workspace = out.workspace.clone();
    let session = out.default_session_id.as_str();
    let setup_result = match repo {
        Some(repo) => {
            let waits = super::setup::env_waits(&workspace, &repo, policy).await;
            announce(w, &workspace, session);
            super::setup::after_create(w, &workspace, session, &repo, policy, waits).await
        }
        None => {
            announce(w, &workspace, session);
            None
        }
    };
    Ok(serde_json::json!({
        "workspace": workspace,
        "default_session_id": out.default_session_id,
        "setup_result": setup_result,
    }))
}

/// Restoring a workspace that is still active means its worktree went missing
/// (the chat banner's Recreate), which is worded differently.
fn restore_failed_key(active: bool) -> (&'static str, &'static str) {
    if active {
        ("chat", "missing_worktree_recreate_failed")
    } else {
        ("common", "dashboard_restore_failed")
    }
}

fn is_active(w: &Worker, workspace_id: &str) -> bool {
    Database::open(&w.db_path)
        .and_then(|db| db.list_workspaces())
        .is_ok_and(|all| {
            all.iter()
                .any(|ws| ws.id == workspace_id && ws.status == WorkspaceStatus::Active)
        })
}

pub async fn restore_workspace(w: &Worker, workspace_id: String) {
    let (ns, failed) = restore_failed_key(is_active(w, &workspace_id));
    match restore_workspace_result(w, workspace_id.clone()).await {
        Ok(out) => {
            w.emitter
                .emit(Event::WorkspaceRestored(Box::new(out.workspace)));
            w.emitter.toast(ToastKind::Success, "Workspace restored");
        }
        Err(e) => {
            w.emitter.emit(Event::WorkspaceRestoreFailed(workspace_id));
            w.emitter.toast(
                ToastKind::Error,
                crate::i18n::tf(ns, failed, &[("error", &e)]),
            );
        }
    }
}

/// [`restore_workspace`] without the UI reporting (a paired client's call).
pub(crate) async fn restore_workspace_result(
    w: &Worker,
    workspace_id: String,
) -> Result<ops_workspace::RestoreOutput, String> {
    let path = w.db_path.clone();
    let handle = tokio::runtime::Handle::current();
    let hooks = super::lifecycle::EguiHooks::emitting(w.emitter.clone());
    crate::backend::blocking(move || {
        handle.block_on(async move {
            let mut db = Database::open(&path).map_err(|e| e.to_string())?;
            let base = worktree_base(&db);
            ops_workspace::restore(
                &mut db,
                &hooks,
                &base,
                ops_workspace::RestoreParams {
                    workspace_id: &workspace_id,
                },
            )
            .await
            .map_err(|e| e.to_string())
        })
    })
    .await
    .map_err(|e| e.to_string())
    .and_then(|r| r)
}

/// Tracked + untracked (non-ignored) files, NUL-separated from git.
pub async fn list_worktree_paths(worktree: &str) -> Result<Vec<String>, String> {
    let output = claudette::code_trust::git_guard::command_in(worktree)
        .await
        .map_err(|e| e.to_string())?
        .args([
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ])
        .output()
        .await;
    match output {
        Ok(out) if out.status.success() => {
            let mut files: Vec<String> = String::from_utf8_lossy(&out.stdout)
                .split('\0')
                .filter(|s| !s.is_empty())
                .take(MAX_FILES)
                .map(str::to_string)
                .collect();
            files.sort();
            files.dedup();
            Ok(files)
        }
        Ok(out) => Err(String::from_utf8_lossy(&out.stderr).trim().to_string()),
        Err(e) => Err(e.to_string()),
    }
}

pub async fn load_changes(w: &Worker, workspace_id: String, history: Option<Arc<super::History>>) {
    let id = workspace_id.clone();
    let inputs = with_db(w, move |db| {
        let ws = db
            .list_workspaces()
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|ws| ws.id == id)
            .ok_or("Workspace not found")?;
        let worktree = ws.worktree_path.ok_or("Workspace has no worktree")?;
        let repo = db
            .get_repository(&ws.repository_id)
            .map_err(|e| e.to_string())?
            .ok_or("Repository not found")?;
        Ok((worktree, repo.path, repo.base_branch, repo.default_remote))
    })
    .await;
    let result = match inputs {
        Ok((worktree, repo_path, base_branch, default_remote)) => {
            changes_for(
                &worktree,
                &repo_path,
                base_branch,
                default_remote.as_deref(),
                history,
            )
            .await
        }
        Err(e) => Err(e),
    };
    w.emitter.emit(Event::Changes {
        workspace_id,
        result,
    });
}

/// Same resolution as `claudette::diff::resolve_workspace_merge_base`:
/// the repo's configured base branch, else the remote default branch.
async fn changes_for(
    worktree: &str,
    repo_path: &str,
    base_branch: Option<String>,
    default_remote: Option<&str>,
    previous: Option<Arc<super::History>>,
) -> Result<super::ChangesSnapshot, String> {
    let base = match base_branch {
        Some(b) => b,
        None => claudette::git::default_branch(repo_path, default_remote)
            .await
            .map_err(|e| e.to_string())?,
    };
    let merge_base = claudette::diff::merge_base(worktree, "HEAD", &base)
        .await
        .map_err(|e| e.to_string())?;
    let (history, files, staged) = tokio::join!(
        super::History::load(worktree, &merge_base, previous),
        claudette::diff::changed_files(worktree, &merge_base),
        claudette::diff::staged_changed_files(worktree, &merge_base),
    );
    Ok(super::ChangesSnapshot {
        history,
        files: files.map_err(|e| e.to_string())?,
        // The grouped view is best-effort; the flat list still renders.
        staged: staged.ok(),
        merge_base,
    })
}

/// Resolve the viewer's workspace and read-only agent routes on a worker.
pub async fn read_file(
    w: &Worker,
    workspace_id: String,
    worktree: String,
    path: String,
    request: u64,
    known: Option<(u64, u64)>,
) {
    let result = super::viewer::load(&w.emitter.ctx, Path::new(&worktree), &path, known).await;
    w.emitter.emit(Event::FileContent {
        request,
        workspace_id,
        path,
        result,
    });
}

pub async fn read_worktree_file(worktree: &Path, rel: &str) -> Result<String, String> {
    super::viewer::full_text(worktree, rel).await
}

pub async fn save_setting(w: &Worker, key: String, value: String) {
    // The one setting the sidebar's view menu writes through here.
    let from_view_menu = key == "show_sidebar_running_commands";
    let key_name = key.clone();
    let res = with_db(w, move |db| {
        match super::turn::migration::save_setting(db, &key, &value) {
            Ok(()) => Ok(Ok(())),
            Err(e) => {
                let prev = if from_view_menu {
                    db.get_app_setting(&key).ok().flatten()
                } else {
                    None
                };
                Ok(Err((e.to_string(), prev)))
            }
        }
    })
    .await;
    let (e, previous) = match res {
        Ok(Ok(())) => return,
        Ok(Err((e, prev))) => (e, prev),
        Err(e) => (e, None),
    };
    let message = if from_view_menu {
        // The toggle goes back to what is stored in SQLite.
        w.emitter.emit(Event::SettingSaveFailed {
            key: key_name.clone(),
            previous,
        });
        crate::i18n::tf("sidebar", "view_setting_save_failed", &[("error", &e)])
    } else {
        format!("Failed to save setting: {e}")
    };
    w.emitter.toast(ToastKind::Error, message);
}

pub async fn delete_setting(w: &Worker, key: String) {
    if let Err(e) = with_db(w, move |db| {
        db.delete_app_setting(&key).map_err(|e| e.to_string())
    })
    .await
    {
        w.emitter
            .toast(ToastKind::Error, format!("Failed to save setting: {e}"));
    }
}

/// Check a confirmed chat artifact and hand it to the OS on a blocking thread.
pub async fn open_local_file(w: &Worker, file: crate::file_links::ExternalFile) {
    let result = super::blocking(move || {
        let path = file.path();
        let metadata = std::fs::symlink_metadata(path).map_err(|e| e.to_string())?;
        if !metadata.is_file() {
            return Err("Choose a regular file".to_owned());
        }
        open::that(path).map_err(|e| e.to_string())
    })
    .await;
    if let Err(e) = result.unwrap_or_else(|_| Err("Opener unavailable".into())) {
        w.emitter
            .toast(ToastKind::Error, format!("Could not open file: {e}"));
    }
}

pub fn open_path(w: &Worker, path: String) {
    if let Err(e) = open::that_detached(&path) {
        w.emitter
            .toast(ToastKind::Error, format!("Failed to open {path}: {e}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn read_worktree_file_rejects_traversal_and_binaries() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.txt"), "hello").unwrap();
        std::fs::write(dir.path().join("b.bin"), [0u8, 1, 2]).unwrap();
        assert_eq!(
            read_worktree_file(dir.path(), "a.txt").await.unwrap(),
            "hello"
        );
        assert!(read_worktree_file(dir.path(), "../a.txt").await.is_err());
        assert!(read_worktree_file(dir.path(), "/etc/passwd").await.is_err());
        assert_eq!(
            read_worktree_file(dir.path(), "b.bin").await.unwrap_err(),
            "Binary file"
        );
        #[cfg(unix)]
        {
            let outside = tempfile::tempdir().unwrap();
            let secret = outside.path().join("secret.txt");
            std::fs::write(&secret, "top-secret").unwrap();
            std::os::unix::fs::symlink(&secret, dir.path().join("escape.txt")).unwrap();
            assert!(
                read_worktree_file(dir.path(), "escape.txt").await.is_err(),
                "symlink escaping worktree must be rejected"
            );
        }
    }

    #[test]
    fn generated_names_keep_the_slug_separate_from_local_messages() {
        use claudette::names::{EasterEgg, GeneratedName};
        let make = |egg| {
            generated_workspace_name(GeneratedName {
                adjective: "wild".into(),
                plant: "fern".into(),
                display: "🌿".into(),
                easter_egg: Some(egg),
            })
        };
        assert_eq!(
            make(EasterEgg::Custom("🌿".into())),
            ("wild-fern".into(), None)
        );
        assert_eq!(
            make(EasterEgg::Message("hello".into())),
            ("wild-fern".into(), Some("hello".into()))
        );
    }

    #[test]
    fn a_failed_recreate_is_not_worded_as_a_failed_restore() {
        assert_eq!(
            restore_failed_key(true).1,
            "missing_worktree_recreate_failed"
        );
        assert_eq!(restore_failed_key(false).1, "dashboard_restore_failed");
    }

    #[test]
    fn parses_pr_summary() {
        let pr = parse_pr(r#"{"number": 12, "state": "open", "title": "Fix"}"#, None).unwrap();
        assert_eq!(pr.number, Some(12));
        assert_eq!(pr.state.as_deref(), Some("open"));
        assert!(pr.checks.is_empty());
        assert!(parse_pr("null", None).is_none());
    }

    #[test]
    fn parses_pr_banner_fields_and_checks() {
        let pr = parse_pr(
            r#"{"number": 7, "title": "T", "state": "draft", "url": "https://x/7",
                "author": "a", "branch": "b", "base": "main", "draft": true,
                "ci_status": "pending"}"#,
            Some(r#"[{"name":"ci","status":"failure","url":null,"started_at":null}]"#),
        )
        .unwrap();
        assert_eq!(pr.url.as_deref(), Some("https://x/7"));
        assert!(pr.draft);
        assert_eq!(pr.ci_status.as_deref(), Some("pending"));
        assert_eq!(pr.checks.len(), 1);
        assert_eq!(
            pr.checks[0].status,
            crate::views::pr_banner::CheckStatus::Failure
        );
    }
}
