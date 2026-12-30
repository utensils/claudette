use std::path::Path;

use serde::Serialize;
use tauri::{AppHandle, State};

use claudette::config;
use claudette::db::{Database, is_duplicate_repository_path_error};
use claudette::git;
use claudette::model::{Repository, RepositoryInputField, validate_input_schema};
use claudette::process::command;

use crate::state::AppState;

pub(crate) fn resolve_default_remote(remotes: &[String]) -> Option<String> {
    match remotes.len() {
        0 => None,
        1 => Some(remotes[0].clone()),
        _ => {
            if remotes.iter().any(|r| r == "origin") {
                Some("origin".to_string())
            } else {
                Some(remotes[0].clone())
            }
        }
    }
}

pub(crate) fn resolve_default_branch(
    branches: &[String],
    default_remote: Option<&str>,
) -> Option<String> {
    if branches.is_empty() {
        return None;
    }
    if branches.len() == 1 {
        return Some(branches[0].clone());
    }
    let remote = default_remote.unwrap_or("origin");
    let main = format!("{remote}/main");
    if branches.iter().any(|b| b == &main) {
        return Some(main);
    }
    let master = format!("{remote}/master");
    if branches.iter().any(|b| b == &master) {
        return Some(master);
    }
    Some(branches[0].clone())
}

#[derive(Serialize)]
pub struct RepoConfigInfo {
    pub has_config_file: bool,
    pub setup_script: Option<String>,
    pub archive_script: Option<String>,
    pub instructions: Option<String>,
    pub parse_error: Option<String>,
}

#[tauri::command]
pub async fn add_repository(
    path: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<Repository, String> {
    git::validate_repo(&path).await.map_err(|e| {
        let err = e.to_string();
        crate::missing_cli::handle_err(&app, &err).unwrap_or(err)
    })?;

    let canon = std::fs::canonicalize(&path).map_err(|e| format!("Invalid path: {e}"))?;
    let canon_str = canon.to_string_lossy().to_string();

    let name = canon
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| canon_str.clone());

    let path_slug = slug_from_path(&canon_str);

    let remotes = git::list_remotes(&canon_str).await.unwrap_or_default();
    let branches = git::list_remote_tracking_branches(&canon_str)
        .await
        .unwrap_or_default();

    let default_remote = resolve_default_remote(&remotes);
    let base_branch = resolve_default_branch(&branches, default_remote.as_deref());

    let repo = Repository {
        id: uuid::Uuid::new_v4().to_string(),
        path: canon_str,
        name,
        path_slug,
        icon: None,
        created_at: now_iso(),
        setup_script: None,
        custom_instructions: None,
        sort_order: 0,
        branch_rename_preferences: None,
        setup_script_auto_run: false,
        archive_script: None,
        archive_script_auto_run: false,
        base_branch,
        default_remote,
        required_inputs: None,
        path_valid: true,
    };

    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    db.insert_repository(&repo).map_err(|e| {
        if is_duplicate_repository_path_error(&e) {
            "This repository is already in Claudette.".to_string()
        } else {
            e.to_string()
        }
    })?;

    crate::tray::rebuild_tray(&app);

    // Warm the env-provider cache against the repo's main checkout
    // so the first EnvPanel open doesn't pay the cold cost — and so
    // any trust issues (blocked `.envrc`, untrusted `mise.toml`) show
    // up before the user tries to spawn a workspace. Fire-and-forget
    // because a `.envrc` can prompt for `direnv allow` which takes
    // time; blocking `add_repository` on it would make the repo-add
    // UX sluggish.
    crate::commands::env::spawn_repo_env_warmup(app.clone(), repo.id.clone());

    Ok(repo)
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub async fn update_repository_settings(
    id: String,
    name: String,
    icon: Option<String>,
    setup_script: Option<String>,
    archive_script: Option<String>,
    custom_instructions: Option<String>,
    branch_rename_preferences: Option<String>,
    setup_script_auto_run: bool,
    archive_script_auto_run: bool,
    base_branch: Option<String>,
    default_remote: Option<String>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let base_branch = base_branch.filter(|s| !s.trim().is_empty());
    let default_remote = default_remote.filter(|s| !s.trim().is_empty());

    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    db.update_repository_name(&id, &name)
        .map_err(|e| e.to_string())?;
    db.update_repository_icon(&id, icon.as_deref())
        .map_err(|e| e.to_string())?;
    db.update_repository_setup_script(&id, setup_script.as_deref())
        .map_err(|e| e.to_string())?;
    db.update_repository_archive_script(&id, archive_script.as_deref())
        .map_err(|e| e.to_string())?;
    db.update_repository_custom_instructions(&id, custom_instructions.as_deref())
        .map_err(|e| e.to_string())?;
    db.update_repository_branch_rename_preferences(&id, branch_rename_preferences.as_deref())
        .map_err(|e| e.to_string())?;
    db.update_repository_setup_script_auto_run(&id, setup_script_auto_run)
        .map_err(|e| e.to_string())?;
    db.update_repository_archive_script_auto_run(&id, archive_script_auto_run)
        .map_err(|e| e.to_string())?;
    db.update_repository_base_branch(&id, base_branch.as_deref())
        .map_err(|e| e.to_string())?;
    db.update_repository_default_remote(&id, default_remote.as_deref())
        .map_err(|e| e.to_string())?;

    crate::tray::rebuild_tray(&app);

    Ok(())
}

#[tauri::command]
pub async fn set_setup_script_auto_run(
    repo_id: String,
    enabled: bool,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    db.update_repository_setup_script_auto_run(&repo_id, enabled)
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub async fn set_archive_script_auto_run(
    repo_id: String,
    enabled: bool,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    db.update_repository_archive_script_auto_run(&repo_id, enabled)
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Replace the repo's declared input schema. An empty `schema` (or omitted)
/// clears the column so the workspace-create prompt is suppressed again.
///
/// Validates env-var-name shape and rejects duplicate keys before writing —
/// the editor enforces this client-side too, but the server is the authority.
#[tauri::command]
pub async fn update_repository_required_inputs(
    repo_id: String,
    schema: Vec<RepositoryInputField>,
    state: State<'_, AppState>,
) -> Result<(), String> {
    validate_input_schema(&schema)?;
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    let serialized = if schema.is_empty() {
        None
    } else {
        Some(schema.as_slice())
    };
    db.update_repository_required_inputs(&repo_id, serialized)
        .map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
pub async fn relink_repository(
    id: String,
    path: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), String> {
    git::validate_repo(&path).await.map_err(|e| {
        let err = e.to_string();
        crate::missing_cli::handle_err(&app, &err).unwrap_or(err)
    })?;

    let canon = std::fs::canonicalize(&path).map_err(|e| format!("Invalid path: {e}"))?;
    let canon_str = canon.to_string_lossy().to_string();

    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    db.update_repository_path(&id, &canon_str)
        .map_err(|e| e.to_string())?;

    Ok(())
}

#[tauri::command]
pub async fn remove_repository(
    id: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;

    // Find repo and its workspaces to clean up worktrees.
    let repos = db.list_repositories().map_err(|e| e.to_string())?;
    let repo = repos
        .iter()
        .find(|r| r.id == id)
        .ok_or("Repository not found")?;
    // D27: never tear down a running factory's worktrees.
    claudette::factory::lead::check_repository_removable(&db, &id).map_err(|e| e.to_string())?;

    let workspaces = db.list_workspaces().map_err(|e| e.to_string())?;
    let repo_workspaces: Vec<_> = workspaces
        .iter()
        .filter(|w| w.repository_id == id)
        .collect();

    // End the agents before their worktrees go.
    for ws in &repo_workspaces {
        crate::commands::workflow::stop_workspace_runs(&app, &ws.id).await;
        crate::commands::chat::background_stop::end_workspace_sessions(&state, &ws.id).await;
    }

    // Remove each worktree (best-effort).
    for ws in &repo_workspaces {
        if let Some(ref wt_path) = ws.worktree_path {
            let _ = git::remove_worktree(&repo.path, wt_path, true).await;
        }
    }

    // Drop every env-provider watch rooted at the repo's main
    // checkout or any of its workspace worktrees. Without this, the
    // watcher would keep consuming OS watch slots (inotify cap on
    // Linux) and could emit `env-cache-invalidated` events for a
    // repo Claudette no longer knows about, surfacing trust/errors
    // in the wrong panel after an add/remove churn.
    if let Some(watcher) = state.env_watcher.read().await.as_ref() {
        watcher.unregister(Path::new(&repo.path), None);
        for ws in &repo_workspaces {
            if let Some(ref wt_path) = ws.worktree_path {
                watcher.unregister(Path::new(wt_path), None);
            }
        }
    }
    // Also drop the cache entries so re-adding the same repo path
    // doesn't return stale exports.
    state.env_cache.invalidate(Path::new(&repo.path), None);
    for ws in &repo_workspaces {
        if let Some(ref wt_path) = ws.worktree_path {
            state.env_cache.invalidate(Path::new(wt_path), None);
        }
    }

    // Clean up in-memory agent sessions for this repo's workspaces
    // so the tray doesn't show stale running/attention state.
    {
        let repo_workspace_ids: std::collections::HashSet<String> =
            repo_workspaces.iter().map(|w| w.id.clone()).collect();
        let mut agents = state.agents.write().await;
        crate::commands::chat::send::turn_usage::forget(
            agents
                .iter()
                .filter(|(_, s)| repo_workspace_ids.contains(&s.workspace_id))
                .map(|(k, _)| k),
        );
        agents.retain(|_, session| !repo_workspace_ids.contains(&session.workspace_id));
    }

    // Cascade delete handles workspaces, chat messages, terminal tabs.
    // We materialize per-workspace metric summaries first so lifetime
    // stats survive the cascade.
    db.delete_repository_with_summaries(&id)
        .map_err(|e| e.to_string())?;
    crate::commands::workflow::forget_deleted(&app).await;

    crate::tray::rebuild_tray(&app);

    Ok(())
}

/// Read .claudette.json config for a registered repository (by ID).
#[tauri::command]
pub async fn get_repo_config(
    repo_id: String,
    state: State<'_, AppState>,
) -> Result<RepoConfigInfo, String> {
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    let repos = db.list_repositories().map_err(|e| e.to_string())?;
    let repo = repos
        .iter()
        .find(|r| r.id == repo_id)
        .ok_or("Repository not found")?;

    // Run sync file I/O off the async runtime thread.
    let repo_path = repo.path.clone();
    let config_result =
        tokio::task::spawn_blocking(move || config::load_config(Path::new(&repo_path)))
            .await
            .map_err(|e| format!("Config load task failed: {e}"))?;

    match config_result {
        Ok(Some(cfg)) => {
            let scripts = cfg.scripts;
            Ok(RepoConfigInfo {
                has_config_file: true,
                setup_script: scripts.as_ref().and_then(|s| s.setup.clone()),
                archive_script: scripts.and_then(|s| s.archive),
                instructions: cfg.instructions,
                parse_error: None,
            })
        }
        Ok(None) => Ok(RepoConfigInfo {
            has_config_file: false,
            setup_script: None,
            archive_script: None,
            instructions: None,
            parse_error: None,
        }),
        Err(e) => Ok(RepoConfigInfo {
            has_config_file: true,
            setup_script: None,
            archive_script: None,
            instructions: None,
            parse_error: Some(e),
        }),
    }
}

/// Get the default branch for a repository (e.g., "main" or "master").
#[tauri::command]
pub async fn get_default_branch(
    repo_id: String,
    state: State<'_, AppState>,
) -> Result<Option<String>, String> {
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    let repos = db.list_repositories().map_err(|e| e.to_string())?;
    let repo = repos
        .iter()
        .find(|r| r.id == repo_id)
        .ok_or("Repository not found")?;

    if let Some(ref base) = repo.base_branch {
        return Ok(Some(base.clone()));
    }

    match git::default_branch(&repo.path, repo.default_remote.as_deref()).await {
        Ok(branch) => Ok(Some(branch)),
        Err(_) => Ok(None),
    }
}

#[tauri::command]
pub async fn list_git_remotes(
    repo_id: String,
    state: State<'_, AppState>,
) -> Result<Vec<String>, String> {
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    let repo = db
        .get_repository(&repo_id)
        .map_err(|e| e.to_string())?
        .ok_or("Repository not found")?;
    git::list_remotes(&repo.path)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn list_git_remote_branches(
    repo_id: String,
    state: State<'_, AppState>,
) -> Result<Vec<String>, String> {
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    let repo = db
        .get_repository(&repo_id)
        .map_err(|e| e.to_string())?
        .ok_or("Repository not found")?;
    git::list_remote_tracking_branches(&repo.path)
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn reorder_repositories(
    ids: Vec<String>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<(), String> {
    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    db.reorder_repositories(&ids).map_err(|e| e.to_string())?;
    crate::tray::rebuild_tray(&app);
    Ok(())
}

#[tauri::command]
pub async fn init_repository(
    parent_path: String,
    name: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<Repository, String> {
    let name = name.trim().to_string();
    if name.is_empty() || name.contains('/') || name.contains('\\') || name.contains('\0') {
        return Err("Invalid project name".to_string());
    }

    let dir = Path::new(&parent_path).join(&name);
    std::fs::create_dir(&dir).map_err(|e| format!("Failed to create directory: {e}"))?;

    // All error paths from here must clean up the directory we just created.
    let result = init_repository_inner(&dir, &name, &app, state).await;
    if result.is_err() {
        let _ = std::fs::remove_dir_all(&dir);
    }
    result
}

async fn init_repository_inner(
    dir: &Path,
    name: &str,
    app: &AppHandle,
    state: State<'_, AppState>,
) -> Result<Repository, String> {
    let git_bin = claudette::git::resolve_git_path_blocking();
    let init_ok = command(&git_bin)
        .arg("-C")
        .arg(dir)
        .args(["init", "-b", "main"])
        .output()
        .await
        .map(|o| o.status.success())
        .unwrap_or(false);
    if !init_ok {
        return Err("git init failed — is git installed?".to_string());
    }

    // Set a repo-local identity so the empty commit succeeds even when the
    // user has no global git config. These values live only in .git/config.
    let _ = command(&git_bin)
        .arg("-C")
        .arg(dir)
        .args(["config", "user.email", "claudette@localhost"])
        .output()
        .await;
    let _ = command(&git_bin)
        .arg("-C")
        .arg(dir)
        .args(["config", "user.name", "Claudette"])
        .output()
        .await;

    let commit_ok = command(&git_bin)
        .arg("-C")
        .arg(dir)
        .args(["commit", "--allow-empty", "-m", "init"])
        .output()
        .await
        .map(|o| o.status.success())
        .unwrap_or(false);
    if !commit_ok {
        return Err("Failed to create initial commit".to_string());
    }

    let canon = std::fs::canonicalize(dir).map_err(|e| format!("Invalid path: {e}"))?;
    let canon_str = canon.to_string_lossy().to_string();
    let repo_name = canon
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| name.to_string());
    let path_slug = slug_from_path(&canon_str);

    let repo = Repository {
        id: uuid::Uuid::new_v4().to_string(),
        path: canon_str,
        name: repo_name,
        path_slug,
        icon: None,
        created_at: now_iso(),
        setup_script: None,
        custom_instructions: None,
        sort_order: 0,
        branch_rename_preferences: None,
        setup_script_auto_run: false,
        archive_script: None,
        archive_script_auto_run: false,
        base_branch: Some("main".to_string()),
        default_remote: None,
        required_inputs: None,
        path_valid: true,
    };

    let db = Database::open(&state.db_path).map_err(|e| e.to_string())?;
    db.insert_repository(&repo).map_err(|e| {
        if is_duplicate_repository_path_error(&e) {
            "This repository is already in Claudette.".to_string()
        } else {
            e.to_string()
        }
    })?;

    crate::tray::rebuild_tray(app);
    crate::commands::env::spawn_repo_env_warmup(app.clone(), repo.id.clone());

    Ok(repo)
}

fn slug_from_path(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "repo".to_string())
}

fn now_iso() -> String {
    // Simple UTC timestamp without pulling in chrono.
    let dur = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    format!("{}", dur.as_secs())
}
