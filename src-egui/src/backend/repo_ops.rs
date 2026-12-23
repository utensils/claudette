//! Repository lifecycle: add (native folder picker or a typed path), remove,
//! discover and import existing git worktrees, and the per-repository
//! required-input schema. The operations are (`add_repository`,
//! `remove_repository`, `update_repository_required_inputs`) and
//! `discover_worktrees`, `import_worktrees`).
//!
//! The DB/git cores take a database path (tested against throwaway repos in
//! `repo_ops_tests.rs`); `dispatch` runs them and reports a [`RepoUpdate`].

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use claudette::db::{Database, is_duplicate_repository_path_error};
use claudette::model::{
    AgentStatus, EndReason, Repository, RepositoryInputField, Workspace, WorkspaceStatus,
    validate_input_schema,
};

use super::{Event, Worker, settings::agents::mcp};
use claudette::mcp::McpServer;

#[derive(Debug, Clone)]
pub enum SidebarOrder {
    Projects(Vec<String>),
    Workspaces { repo_id: String, ids: Vec<String> },
    Automatic(String),
}

pub fn order_key(repo_id: &str) -> String {
    format!("{}{repo_id}", claudette::db::WORKSPACE_ORDER_MODE_PREFIX)
}

impl SidebarOrder {
    fn save(&self, path: &Path) -> Result<(), String> {
        let db = Database::open(path).map_err(|e| e.to_string())?;
        match self {
            Self::Projects(ids) => db.reorder_repositories(ids),
            Self::Workspaces { repo_id, ids } => db.reorder_workspaces(repo_id, ids),
            Self::Automatic(repo_id) => db.delete_app_setting(&order_key(repo_id)),
        }
        .map_err(|e| e.to_string())
    }
}

#[derive(Debug, Clone)]
pub enum RepoCmd {
    Order(SidebarOrder),
    Relink {
        repo_id: String,
        path: String,
    },
    /// The native folder dialog, for the Add repository modal.
    PickFolder,
    Initialize {
        parent: String,
        name: String,
    },
    SaveServers {
        repo_id: String,
        servers: Vec<McpServer>,
    },
    Add {
        path: String,
    },
    Remove {
        repo_id: String,
    },
    Discover {
        repo_id: String,
    },
    Purge {
        repo_id: String,
        target: DiscoveredWorktree,
    },
    Import {
        repo_id: String,
        imports: Vec<WorktreeImport>,
    },
    SaveRequiredInputs {
        repo_id: String,
        schema: Vec<RepositoryInputField>,
    },
}

#[derive(Debug, Clone)]
pub enum RepoUpdate {
    Ordered(Result<SidebarOrder, String>),
    Relinked {
        repo_id: String,
        result: Result<String, String>,
    },
    /// `Ok(None)`: the dialog was cancelled.
    Picked(Result<Option<String>, String>),
    Suggested {
        repo_id: String,
        servers: Vec<McpServer>,
    },
    SavedServers {
        repo_id: String,
        result: Result<(), String>,
    },
    Added(Result<Box<Repository>, String>),
    /// `Ok(workspace ids)` that went with the repository.
    Removed {
        repo_id: String,
        result: Result<Vec<String>, String>,
    },
    Discovered {
        repo_id: String,
        result: Result<Vec<DiscoveredWorktree>, String>,
    },
    Purged {
        repo_id: String,
        path: String,
        result: Result<(), String>,
    },
    Imported {
        repo_id: String,
        result: Result<Vec<Workspace>, String>,
    },
    RequiredInputsSaved {
        repo_id: String,
        result: Result<Option<Vec<RepositoryInputField>>, String>,
    },
}

/// A linked worktree Claudette does not track yet (`DiscoveredWorktree`).
#[derive(Debug, Clone, PartialEq)]
pub struct DiscoveredWorktree {
    pub path: String,
    pub branch_name: String,
    pub head_sha: String,
    pub suggested_name: String,
    pub name_valid: bool,
    pub size_bytes: Option<u64>,
}

/// One row the user chose to import (`WorktreeImport`).
#[derive(Debug, Clone, PartialEq)]
pub struct WorktreeImport {
    pub path: String,
    pub branch_name: String,
    pub name: String,
}

// ------------------------------------------------------------------ cores

/// `load_initial_data`'s backfill: fill in the remote and base branch of
/// repositories stored before they were recorded.
/// Returns what it found.
pub async fn backfill_remotes(db_path: &Path, repos: Vec<Repository>) -> Vec<RepoDefaults> {
    let mut probes = tokio::task::JoinSet::new();
    for (i, r) in repos.iter().enumerate() {
        if !r.path_valid || (r.default_remote.is_some() && r.base_branch.is_some()) {
            continue;
        }
        let (path, remote, branch) = (
            r.path.clone(),
            r.default_remote.clone(),
            r.base_branch.clone(),
        );
        probes.spawn(async move {
            let (remote, branch) = find_defaults(&path, remote, branch).await;
            (i, remote, branch)
        });
    }
    let found = probes.join_all().await;
    let mut found: Vec<_> = found
        .into_iter()
        .filter(|(i, remote, branch)| {
            let repo = &repos[*i];
            *remote != repo.default_remote || *branch != repo.base_branch
        })
        .map(|(i, remote, branch)| RepoDefaults {
            repo_id: repos[i].id.clone(),
            remote,
            branch,
        })
        .collect();
    if found.is_empty() {
        return found;
    }
    let db = match Database::open(db_path) {
        Ok(db) => db,
        Err(e) => {
            tracing::warn!(target: "claudette::egui", error = %e, "repository backfill");
            return found;
        }
    };
    for f in &mut found {
        // Settings may have stored others while git was asked.
        match db.fill_repository_defaults(&f.repo_id, f.remote.as_deref(), f.branch.as_deref()) {
            Ok((remote, branch)) => (f.remote, f.branch) = (remote, branch),
            Err(e) => tracing::warn!(target: "claudette::egui", error = %e, "repository backfill"),
        }
    }
    found
}

/// Ask git for the remote and base branch that are missing.
pub async fn find_defaults(
    path: &str,
    remote: Option<String>,
    branch: Option<String>,
) -> (Option<String>, Option<String>) {
    let remote = match remote {
        Some(remote) => Some(remote),
        None => {
            resolve_default_remote(&claudette::git::list_remotes(path).await.unwrap_or_default())
        }
    };
    let branch = match branch {
        Some(branch) => Some(branch),
        None => resolve_default_branch(
            &claudette::git::list_remote_tracking_branches(path)
                .await
                .unwrap_or_default(),
            remote.as_deref(),
        ),
    };
    (remote, branch)
}

/// The base branch of a repository that had none at launch, for who can't wait
/// for [`backfill_remotes`]: what is stored by now, else what git says.
pub async fn base_branch(
    db: Option<&Database>,
    repo_id: Option<&str>,
    path: &str,
) -> Option<String> {
    let repo = db
        .zip(repo_id)
        .and_then(|(db, id)| db.get_repository(id).ok()?);
    let (remote, branch) = repo.map_or((None, None), |r| (r.default_remote, r.base_branch));
    find_defaults(path, remote, branch).await.1
}

/// The remote and base branch found for a repository that had none stored.
#[derive(Debug, Clone, PartialEq)]
pub struct RepoDefaults {
    pub repo_id: String,
    pub remote: Option<String>,
    pub branch: Option<String>,
}

/// `resolve_default_remote`: the only remote, else `origin`, else the first.
pub fn resolve_default_remote(remotes: &[String]) -> Option<String> {
    match remotes {
        [] => None,
        [only] => Some(only.clone()),
        _ if remotes.iter().any(|r| r == "origin") => Some("origin".into()),
        [first, ..] => Some(first.clone()),
    }
}

/// `resolve_default_branch`: `<remote>/main`, then `<remote>/master`, else
/// the first remote-tracking branch.
pub fn resolve_default_branch(branches: &[String], remote: Option<&str>) -> Option<String> {
    match branches {
        [] => None,
        [only] => Some(only.clone()),
        _ => {
            let remote = remote.unwrap_or("origin");
            [format!("{remote}/main"), format!("{remote}/master")]
                .into_iter()
                .find(|c| branches.contains(c))
                .or_else(|| branches.first().cloned())
        }
    }
}

fn now_secs() -> String {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or_default()
        .to_string()
}

/// Expand a leading `~` (typed paths in the modal).
pub fn expand_home(path: &str) -> PathBuf {
    let path = path.trim();
    match path.strip_prefix("~") {
        Some(rest) if rest.is_empty() || rest.starts_with('/') || rest.starts_with('\\') => {
            dirs::home_dir()
                .map(|h| h.join(rest.trim_start_matches(['/', '\\'])))
                .unwrap_or_else(|| PathBuf::from(path))
        }
        _ => PathBuf::from(path),
    }
}

async fn validated_path(path: &str) -> Result<PathBuf, String> {
    let path = expand_home(path);
    let raw = path.to_string_lossy().into_owned();
    if raw.is_empty() {
        return Err("Enter a repository path".into());
    }
    claudette::git::validate_repo(&raw)
        .await
        .map_err(|e| e.to_string())?;
    let canon = std::fs::canonicalize(&path).map_err(|e| format!("Invalid path: {e}"))?;
    let stripped = claudette::path::strip_verbatim_prefix(&canon.to_string_lossy()).to_owned();
    Ok(PathBuf::from(stripped))
}

/// Update only the main checkout path. Worktrees and the immutable slug
/// still belong to the original project.
async fn relink(db_path: &Path, id: &str, path: &str) -> Result<String, String> {
    let path = validated_path(path).await?.to_string_lossy().into_owned();
    let db = Database::open(db_path).map_err(|e| e.to_string())?;
    if db.get_repository(id).map_err(|e| e.to_string())?.is_none() {
        return Err("Repository not found".into());
    }
    db.update_repository_path(id, &path).map_err(|e| {
        if is_duplicate_repository_path_error(&e) {
            "This repository is already in Claudette.".to_string()
        } else {
            e.to_string()
        }
    })?;
    Ok(path)
}

/// AddRepoModal's Create new tab. Keep registration and failure cleanup
/// together, including duplicate or inaccessible database errors.
async fn initialize(db_path: &Path, parent: &str, name: &str) -> Result<Repository, String> {
    let project = claudette::git::initialize_project(&expand_home(parent), name).await?;
    let repo = register(db_path, project.path(), Some("main".into()), None)?;
    project.registered();
    Ok(repo)
}

/// Pick the default remote and base branch, then insert the repository.
pub async fn add_repository(db_path: &Path, path: &str) -> Result<Repository, String> {
    let canon = validated_path(path).await?;
    let canon_str = canon.to_string_lossy().into_owned();
    let remotes = claudette::git::list_remotes(&canon_str)
        .await
        .unwrap_or_default();
    let branches = claudette::git::list_remote_tracking_branches(&canon_str)
        .await
        .unwrap_or_default();
    let default_remote = resolve_default_remote(&remotes);
    let base_branch = resolve_default_branch(&branches, default_remote.as_deref());
    register(db_path, &canon, base_branch, default_remote)
}

fn register(
    db_path: &Path,
    canon: &Path,
    base_branch: Option<String>,
    default_remote: Option<String>,
) -> Result<Repository, String> {
    let canon_str = canon.to_string_lossy().into_owned();
    let file_name = canon.file_name().map(|n| n.to_string_lossy().into_owned());
    let name = file_name.clone().unwrap_or_else(|| canon_str.clone());
    let repo = Repository {
        id: uuid::Uuid::new_v4().to_string(),
        path: canon_str,
        path_slug: file_name.unwrap_or_else(|| "repo".into()),
        name,
        icon: None,
        created_at: now_secs(),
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
    let db = Database::open(db_path).map_err(|e| e.to_string())?;
    db.insert_repository(&repo).map_err(|e| {
        if is_duplicate_repository_path_error(&e) {
            "This repository is already in Claudette.".to_string()
        } else {
            e.to_string()
        }
    })?;
    // The stored row carries the DB-assigned sort order.
    Ok(db.get_repository(&repo.id).ok().flatten().unwrap_or(repo))
}

/// `remove_repository` minus the agent teardown (the dispatcher stops this
/// shell's agents first): refuse a running factory, remove every worktree
/// (best effort), then cascade-delete the rows keeping lifetime metrics.
/// Returns the removed workspace ids.
pub async fn remove_repository(db_path: &Path, repo_id: &str) -> Result<Vec<String>, String> {
    let (repo, workspaces) = repo_and_workspaces(db_path, repo_id)?;
    {
        let db = Database::open(db_path).map_err(|e| e.to_string())?;
        claudette::factory::lead::check_repository_removable(&db, repo_id)
            .map_err(|e| e.to_string())?;
    }
    for ws in &workspaces {
        if let Some(wt) = &ws.worktree_path {
            let _ = claudette::git::remove_worktree(&repo.path, wt, true).await;
        }
    }
    let db = Database::open(db_path).map_err(|e| e.to_string())?;
    db.delete_repository_with_summaries(repo_id)
        .map_err(|e| e.to_string())?;
    super::env_watch::forget(Path::new(&repo.path));
    for wt in workspaces.iter().filter_map(|w| w.worktree_path.as_deref()) {
        super::env_watch::forget(Path::new(wt));
    }
    Ok(workspaces.into_iter().map(|w| w.id).collect())
}

fn repo_and_workspaces(
    db_path: &Path,
    repo_id: &str,
) -> Result<(Repository, Vec<Workspace>), String> {
    let db = Database::open(db_path).map_err(|e| e.to_string())?;
    let repo = db
        .get_repository(repo_id)
        .map_err(|e| e.to_string())?
        .ok_or("Repository not found")?;
    let workspaces = db
        .list_workspaces()
        .map_err(|e| e.to_string())?
        .into_iter()
        .filter(|w| w.repository_id == repo_id)
        .collect();
    Ok((repo, workspaces))
}

fn canon_or_raw(p: &str) -> String {
    std::fs::canonicalize(p)
        .map(|c| c.to_string_lossy().into_owned())
        .unwrap_or_else(|_| p.to_string())
}

/// Bytes under `root`, not following symlinks (`directory_size_bytes`).
pub fn directory_size_bytes(root: &Path) -> u64 {
    let mut total = 0u64;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(meta) = std::fs::symlink_metadata(entry.path()) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                stack.push(entry.path());
            } else if meta.is_file() {
                total = total.saturating_add(meta.len());
            }
        }
    }
    total
}

/// `discover_worktrees`: linked worktrees on a branch, present on disk and
/// not already tracked (by canonical path or branch). Sizes are walked in
/// parallel on the blocking pool.
pub async fn discover(db_path: &Path, repo_id: &str) -> Result<Vec<DiscoveredWorktree>, String> {
    let (repo, workspaces) = repo_and_workspaces(db_path, repo_id)?;
    let worktrees = claudette::git::list_worktrees(&repo.path)
        .await
        .map_err(|e| e.to_string())?;
    let tracked_paths: HashSet<String> = workspaces
        .iter()
        .filter_map(|w| w.worktree_path.as_deref().map(canon_or_raw))
        .collect();
    let tracked_branches: HashSet<&str> =
        workspaces.iter().map(|w| w.branch_name.as_str()).collect();
    let repo_canon = canon_or_raw(&repo.path);
    let mut pending = Vec::new();
    for wt in worktrees {
        let wt_canon = canon_or_raw(&wt.path);
        if wt_canon == repo_canon || wt.is_bare {
            continue;
        }
        let Some(branch) = wt.branch.clone() else {
            continue;
        };
        if !Path::new(&wt.path).is_dir() {
            continue;
        }
        if tracked_paths.contains(&wt_canon) || tracked_branches.contains(branch.as_str()) {
            continue;
        }
        let suggested_name = Path::new(&wt.path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let size_path = PathBuf::from(&wt.path);
        let size = crate::backend::blocking(move || directory_size_bytes(&size_path));
        pending.push((wt, branch, suggested_name, size));
    }
    let mut out = Vec::with_capacity(pending.len());
    for (wt, branch, suggested_name, size) in pending {
        out.push(DiscoveredWorktree {
            name_valid: claudette::workspace_alloc::is_valid_workspace_name(&suggested_name),
            path: wt.path,
            branch_name: branch,
            head_sha: wt.head,
            suggested_name,
            size_bytes: size.await.ok(),
        });
    }
    Ok(out)
}

/// `import_worktrees`: re-validate each row against `git worktree list`,
/// insert all-or-nothing, read back sort orders, pre-claim the branch
/// auto-rename slot.
pub async fn import(
    db_path: &Path,
    repo_id: &str,
    imports: &[WorktreeImport],
) -> Result<Vec<Workspace>, String> {
    let (repo, _) = repo_and_workspaces(db_path, repo_id)?;
    let worktrees = claudette::git::list_worktrees(&repo.path)
        .await
        .map_err(|e| e.to_string())?;
    let valid: HashSet<String> = worktrees
        .iter()
        .filter(|wt| wt.branch.is_some() && !wt.is_bare)
        .filter_map(|wt| std::fs::canonicalize(&wt.path).ok())
        .map(|p| p.to_string_lossy().into_owned())
        .collect();
    let mut created = Vec::with_capacity(imports.len());
    for imp in imports {
        if !claudette::workspace_alloc::is_valid_workspace_name(&imp.name) {
            return Err(format!("Invalid workspace name: '{}'", imp.name));
        }
        let canon = std::fs::canonicalize(&imp.path)
            .map_err(|e| format!("Invalid path '{}': {e}", imp.path))?;
        // A review worktree whose workspace row was removed stays untrusted
        // when it is imported again.
        let code_trust = claudette::code_trust::trust_at(&canon);
        let canon = canon.to_string_lossy().into_owned();
        if !valid.contains(&canon) {
            return Err(format!(
                "'{}' is not a linked worktree of this repository",
                imp.path
            ));
        }
        created.push(Workspace {
            id: uuid::Uuid::new_v4().to_string(),
            repository_id: repo_id.to_string(),
            name: imp.name.clone(),
            branch_name: imp.branch_name.clone(),
            worktree_path: Some(canon),
            status: WorkspaceStatus::Active,
            agent_status: AgentStatus::Idle,
            status_line: String::new(),
            created_at: now_secs(),
            sort_order: 0,
            input_values: None,
            sleeping: false,
            code_trust,
        });
    }
    let db = Database::open(db_path).map_err(|e| e.to_string())?;
    db.insert_workspaces_batch(&created)
        .map_err(|e| e.to_string())?;
    for ws in &mut created {
        if let Ok(Some(o)) = db.lookup_workspace_sort_order(&ws.id) {
            ws.sort_order = o;
        }
        if let Err(e) = db.claim_branch_auto_rename(&ws.id) {
            tracing::warn!(target: "claudette::workspace", workspace_id = %ws.id, error = %e, "claim_branch_auto_rename failed during import");
        }
    }
    Ok(created)
}

/// `update_repository_required_inputs`: an empty schema clears the column.
/// Returns what is now stored.
pub fn save_required_inputs(
    db_path: &Path,
    repo_id: &str,
    schema: &[RepositoryInputField],
) -> Result<Option<Vec<RepositoryInputField>>, String> {
    validate_input_schema(schema)?;
    let db = Database::open(db_path).map_err(|e| e.to_string())?;
    let stored = (!schema.is_empty()).then_some(schema);
    db.update_repository_required_inputs(repo_id, stored)
        .map_err(|e| e.to_string())?;
    Ok(stored.map(<[_]>::to_vec))
}

// --------------------------------------------------------------- dispatch

fn emit(w: &Worker, u: RepoUpdate) {
    w.emitter.emit(Event::Repo(Box::new(u)));
}

/// Stop this shell's agent processes for the repository's workspaces before
/// the cascade delete.
async fn stop_repo_agents(w: &Worker, repo_id: &str) {
    let path = w.db_path.clone();
    let id = repo_id.to_string();
    let ids = crate::backend::blocking(move || repo_and_workspaces(&path, &id))
        .await
        .ok()
        .and_then(Result::ok)
        .map(|(_, ws)| ws.into_iter().map(|w| w.id).collect::<Vec<_>>())
        .unwrap_or_default();
    for ws in ids {
        super::lifecycle::stop_workspace_agents(w, &ws, |_| EndReason::Completed).await;
    }
}

pub async fn dispatch(w: &Worker, cmd: RepoCmd) {
    match cmd {
        RepoCmd::Order(order) => {
            let path = w.db_path.clone();
            let result = super::blocking(move || order.save(&path).map(|()| order))
                .await
                .unwrap_or_else(|e| Err(e.to_string()));
            emit(w, RepoUpdate::Ordered(result));
        }
        RepoCmd::PickFolder => {
            let result = super::chat_ops::pick(super::chat_ops::PickKind::Folder)
                .await
                .map(|p| {
                    p.into_iter()
                        .next()
                        .map(|p| p.to_string_lossy().into_owned())
                });
            emit(w, RepoUpdate::Picked(result));
        }
        RepoCmd::Relink { repo_id, path } => {
            let result = relink(&w.db_path, &repo_id, &path).await;
            emit(w, RepoUpdate::Relinked { repo_id, result });
        }
        RepoCmd::Initialize { parent, name } => {
            let result = initialize(&w.db_path, &parent, &name).await.map(Box::new);
            if let Ok(repo) = &result {
                super::workspace_env::warm_repo(w, repo);
            }
            emit(w, RepoUpdate::Added(result));
        }
        RepoCmd::Add { path } => {
            let result = add_repository(&w.db_path, &path).await.map(Box::new);
            let suggestions = if let Ok(repo) = &result {
                super::workspace_env::warm_repo(w, repo);
                let repo_id = repo.id.clone();
                let id = repo_id.clone();
                super::with_db(w, move |db| mcp::detect(db, &id))
                    .await
                    .ok()
                    .filter(|rows| !rows.is_empty())
                    .map(|servers| RepoUpdate::Suggested { repo_id, servers })
            } else {
                None
            };
            emit(w, RepoUpdate::Added(result));
            if let Some(servers) = suggestions {
                emit(w, servers);
            }
        }
        RepoCmd::SaveServers { repo_id, servers } => {
            let id = repo_id.clone();
            let result = super::with_db(w, move |db| mcp::save(db, &id, servers)).await;
            let result = match result {
                Ok(()) => mcp::invalidate(w, Some(&repo_id), None).await,
                Err(e) => Err(e),
            };
            emit(w, RepoUpdate::SavedServers { repo_id, result });
        }
        RepoCmd::Remove { repo_id } => {
            // Check factory/removability guard BEFORE stopping live agents so
            // a refused removal never kills an active factory's workers.
            let id_check = repo_id.clone();
            let guard = crate::backend::with_db(w, move |db| {
                claudette::factory::lead::check_repository_removable(db, &id_check)
                    .map_err(|e| e.to_string())
            })
            .await;
            let result = match guard {
                Err(e) => Err(e),
                Ok(()) => {
                    stop_repo_agents(w, &repo_id).await;
                    remove_repository(&w.db_path, &repo_id).await
                }
            };
            emit(w, RepoUpdate::Removed { repo_id, result });
        }
        RepoCmd::Discover { repo_id } => {
            let result = discover(&w.db_path, &repo_id).await;
            emit(w, RepoUpdate::Discovered { repo_id, result });
        }
        RepoCmd::Purge { repo_id, target } => {
            let result = claudette::ops::stray_worktree::purge(
                &w.db_path,
                &repo_id,
                &target.path,
                &target.branch_name,
                &target.head_sha,
            )
            .await
            .map_err(|e| e.to_string());
            emit(
                w,
                RepoUpdate::Purged {
                    repo_id,
                    path: target.path,
                    result,
                },
            );
        }
        RepoCmd::Import { repo_id, imports } => {
            let result = import(&w.db_path, &repo_id, &imports).await;
            emit(w, RepoUpdate::Imported { repo_id, result });
        }
        RepoCmd::SaveRequiredInputs { repo_id, schema } => {
            let path = w.db_path.clone();
            let id = repo_id.clone();
            let result =
                crate::backend::blocking(move || save_required_inputs(&path, &id, &schema))
                    .await
                    .unwrap_or_else(|e| Err(e.to_string()));
            emit(w, RepoUpdate::RequiredInputsSaved { repo_id, result });
        }
    }
}

#[cfg(test)]
#[path = "repo_ops_tests.rs"]
mod tests;
