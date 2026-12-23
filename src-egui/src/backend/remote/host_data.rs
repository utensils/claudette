//! Read-side methods the share host answers itself.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Value, json};

use claudette::model::WorkspaceStatus;

use crate::backend::Worker;
use crate::terminal::launch::WorkspaceLaunch;
use crate::terminal::pty_session::{SpawnSpec, resolve_cwd};

/// Bounds the startup git probes.
const GIT_PROBE_CONCURRENCY: usize = 6;

/// `InitialData`: repositories (with `path_valid`), workspaces (with the
/// worktree's current branch), the worktree base, default branches, last
/// messages, the SCM cache and links, and manually ordered repositories.
pub async fn load_initial_data(w: &Worker) -> Result<Value, String> {
    let (mut repositories, workspaces, base, rest) = crate::backend::with_db(w, |db| {
        let repos = db.list_repositories().map_err(|e| e.to_string())?;
        let workspaces = db.list_workspaces().map_err(|e| e.to_string())?;
        let base = crate::backend::data::worktree_base(db);
        let last_messages = db.last_message_per_workspace().map_err(|e| e.to_string())?;
        let scm_cache = db.load_all_scm_status_cache().map_err(|e| e.to_string())?;
        let links = crate::backend::review::links(db)?;
        let prefix = claudette::db::WORKSPACE_ORDER_MODE_PREFIX;
        let manual: Vec<String> = db
            .list_app_settings_with_prefix(prefix)
            .map_err(|e| e.to_string())?
            .into_iter()
            .filter(|(_, v)| v == "manual")
            .filter_map(|(k, _)| k.strip_prefix(prefix).map(str::to_string))
            .collect();
        let rest = json!({
            "last_messages": last_messages,
            "scm_cache": scm_cache,
            "workspace_scm_links": links,
            "manual_workspace_order_repo_ids": manual,
        });
        Ok((repos, workspaces, base, rest))
    })
    .await?;
    for r in &mut repositories {
        r.path_valid = std::path::Path::new(&r.path).is_dir();
    }

    let sem = Arc::new(tokio::sync::Semaphore::new(GIT_PROBE_CONCURRENCY));
    let mut probes = tokio::task::JoinSet::new();
    for r in repositories.iter().filter(|r| r.path_valid) {
        let (id, path, base, remote) = (
            r.id.clone(),
            r.path.clone(),
            r.base_branch.clone(),
            r.default_remote.clone(),
        );
        let sem = sem.clone();
        probes.spawn(async move {
            let _permit = sem.acquire_owned().await.ok();
            let branch = match base {
                Some(b) => Some(b),
                None => claudette::git::default_branch(&path, remote.as_deref())
                    .await
                    .ok(),
            };
            branch.map(|b| (false, id, b))
        });
    }
    for ws in workspaces
        .iter()
        .filter(|ws| ws.status == WorkspaceStatus::Active)
    {
        let Some(path) = ws
            .worktree_path
            .clone()
            .filter(|p| std::path::Path::new(p).is_dir())
        else {
            continue;
        };
        let (id, sem) = (ws.id.clone(), sem.clone());
        probes.spawn(async move {
            let _permit = sem.acquire_owned().await.ok();
            let branch = claudette::git::current_branch(&path)
                .await
                .unwrap_or_else(|_| "(detached)".to_string());
            Some((true, id, branch))
        });
    }
    let mut default_branches: HashMap<String, String> = HashMap::new();
    let mut current: HashMap<String, String> = HashMap::new();
    while let Some(done) = probes.join_next().await {
        match done {
            Ok(Some((false, id, b))) => {
                default_branches.insert(id, b);
            }
            Ok(Some((true, id, b))) => {
                current.insert(id, b);
            }
            _ => {}
        }
    }
    let workspaces: Vec<_> = workspaces
        .into_iter()
        .map(|mut ws| {
            if let Some(b) = current.remove(&ws.id) {
                ws.branch_name = b;
            }
            ws
        })
        .collect();

    let mut out = json!({
        "repositories": repositories,
        "workspaces": workspaces,
        "worktree_base_dir": base.to_string_lossy(),
        "default_branches": default_branches,
    });
    if let (Some(obj), Value::Object(rest)) = (out.as_object_mut(), rest) {
        obj.extend(rest);
    }
    Ok(out)
}

/// `load_diff_files`: the merge base against the base branch and the
/// changed (and staged) files.
pub async fn load_diff_files(w: &Worker, workspace_id: String) -> Result<Value, String> {
    let (worktree, repo) = crate::backend::with_db(w, move |db| {
        let ws = db
            .list_workspaces()
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|w| w.id == workspace_id)
            .ok_or("Workspace not found")?;
        let worktree = ws.worktree_path.ok_or("Workspace has no worktree")?;
        let repo = db
            .get_repository(&ws.repository_id)
            .map_err(|e| e.to_string())?
            .ok_or("Repository not found")?;
        Ok((worktree, repo))
    })
    .await?;
    let base_branch = match repo.base_branch.as_deref() {
        Some(b) => b.to_string(),
        None => claudette::git::default_branch(&repo.path, repo.default_remote.as_deref())
            .await
            .map_err(|e| format!("{e:?}"))?,
    };
    let merge_base = claudette::diff::merge_base(&worktree, "HEAD", &base_branch)
        .await
        .map_err(|e| format!("{e:?}"))?;
    let (files, staged, commits) = tokio::join!(
        claudette::diff::changed_files(&worktree, &merge_base),
        claudette::diff::staged_changed_files(&worktree, &merge_base),
        claudette::diff::commits_in_range(&worktree, &merge_base),
    );
    Ok(json!({
        "files": files.map_err(|e| format!("{e:?}"))?,
        "merge_base": merge_base,
        "staged_files": staged.ok(),
        "commits": commits.unwrap_or_default(),
    }))
}

/// `read_plan_file`: only `.claude/plans/*.md`.
pub async fn read_plan_file(path: String) -> Result<Value, String> {
    use claudette::agent_files::{AgentFileKind, classify_agent_file};
    let text =
        crate::backend::blocking(
            move || match classify_agent_file(std::path::Path::new(&path)) {
                Ok((canonical, AgentFileKind::Plan)) => std::fs::read_to_string(&canonical)
                    .map_err(|e| format!("Failed to read plan file: {e}")),
                Ok(_) => Err("Only .claude/plans/*.md files can be read".to_string()),
                Err(e) => Err(e),
            },
        )
        .await
        .map_err(|e| format!("Failed to read plan file: {e}"))??;
    Ok(json!(text))
}

/// The shell for a paired client's terminal in `workspace_id`: the same
/// env providers, devshell and `CLAUDETTE_*` markers as a local pane.
pub async fn pty_spec(
    w: &Worker,
    workspace_id: String,
    cwd: Option<String>,
) -> Result<SpawnSpec, String> {
    let db_path = w.db_path.clone();
    let (ws, repo) = crate::backend::with_db(w, move |db| {
        let ws = db
            .list_workspaces()
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|w| w.id == workspace_id)
            .ok_or("Workspace not found")?;
        let repo = db
            .get_repository(&ws.repository_id)
            .map_err(|e| e.to_string())?
            .ok_or("Repository not found")?;
        Ok((ws, repo))
    })
    .await?;
    let worktree = ws
        .worktree_path
        .clone()
        .ok_or("Workspace has no worktree")?;
    let default_branch = match repo.base_branch.clone() {
        Some(b) => b
            .split_once('/')
            .map_or(b.clone(), |(_, rest)| rest.to_string()),
        None => claudette::git::default_branch(&repo.path, repo.default_remote.as_deref())
            .await
            .unwrap_or_else(|_| "main".into()),
    };
    let env = claudette::env::WorkspaceEnv {
        workspace_name: ws.name.clone(),
        workspace_id: ws.id.clone(),
        workspace_path: claudette::path::strip_verbatim_prefix(&worktree).to_string(),
        root_path: repo.path.clone(),
        default_branch,
        branch_name: ws.branch_name.clone(),
        session_vars: Vec::new(),
    };
    let cwd = cwd
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .unwrap_or_else(|| resolve_cwd(Some(&worktree), Some(&repo.path)));
    Ok(SpawnSpec {
        cwd,
        cols: 80,
        rows: 24,
        env: env
            .vars()
            .into_iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect(),
        program: None,
        workspace: Some(WorkspaceLaunch {
            db_path,
            workspace_id: ws.id.clone(),
            repo_id: Some(ws.repository_id.clone()),
            workspace_name: ws.name.clone(),
            branch_name: ws.branch_name.clone(),
            worktree,
            repo_path: repo.path.clone(),
            no_base_branch: false,
        }),
    })
}
