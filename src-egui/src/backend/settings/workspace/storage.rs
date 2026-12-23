//! Storage › per-repo disk usage and the orphaned-worktree scanner.
//!
//! Covers (`compute_storage_stats`,
//! `scan_orphaned_worktrees`, `purge_orphaned_worktree`, and their pure
//! helpers), the path helpers (`canon_or_raw`,
//! `canon_with_parent_fallback`) and
//! `directory_size_bytes`: none of it is in the core crate yet.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use claudette::db::Database;
use claudette::model::WorkspaceStatus;

use super::{Update, emit};
use crate::backend::Worker;

#[derive(Debug, Clone, PartialEq)]
pub struct WorkspaceStorageEntry {
    pub id: String,
    pub name: String,
    pub status: WorkspaceStatus,
    pub worktree_path: Option<String>,
    /// The worktree dir's size, or (no worktree on disk) the checkpoint
    /// bytes a delete would reclaim. `None`: the size could not be read.
    pub size_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RepoStorageStats {
    pub repository_id: String,
    pub active_bytes: u64,
    pub archived_bytes: u64,
    pub total_bytes: u64,
    pub workspaces: Vec<WorkspaceStorageEntry>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OrphanedWorktree {
    pub path: String,
    pub size_bytes: u64,
    /// `<base>/<slug>/<wt>`'s `<slug>`.
    pub inferred_repo_slug: String,
    /// The registered repository with that slug, if any.
    pub inferred_repo_name: Option<String>,
}

/// `directory_size_bytes`: regular files under `root`, symlinks skipped.
pub fn directory_size_bytes(root: &Path) -> u64 {
    let mut total: u64 = 0;
    let mut stack: Vec<PathBuf> = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(meta) = entry.metadata() else { continue };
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

fn canon_or_raw(p: &str) -> String {
    std::fs::canonicalize(p)
        .map(|c| c.to_string_lossy().to_string())
        .unwrap_or_else(|_| p.to_string())
}

fn canon_with_parent_fallback(p: &str) -> String {
    if let Ok(c) = std::fs::canonicalize(p) {
        return c.to_string_lossy().to_string();
    }
    let path = Path::new(p);
    if let (Some(parent), Some(name)) = (path.parent(), path.file_name())
        && let Ok(parent_canon) = std::fs::canonicalize(parent)
    {
        return parent_canon.join(name).to_string_lossy().to_string();
    }
    p.to_string()
}

/// `compute_storage_stats`: per repository, in workspace order. Workspaces
/// of repositories that no longer exist are skipped (the orphan scan shows
/// their dirs).
pub fn compute_storage_stats(db: &Database) -> Result<Vec<RepoStorageStats>, String> {
    let workspaces = db.list_workspaces().map_err(|e| e.to_string())?;
    let known: HashSet<String> = db
        .list_repositories()
        .map_err(|e| e.to_string())?
        .into_iter()
        .map(|r| r.id)
        .collect();
    let mut by_repo: Vec<RepoStorageStats> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for ws in workspaces {
        if !known.contains(&ws.repository_id) {
            continue;
        }
        let size = match ws.worktree_path.as_deref() {
            Some(p) if Path::new(p).is_dir() => directory_size_bytes(Path::new(p)),
            _ => db.reclaimable_checkpoint_bytes(&ws.id).unwrap_or(0),
        };
        let slot = *index.entry(ws.repository_id.clone()).or_insert_with(|| {
            by_repo.push(RepoStorageStats {
                repository_id: ws.repository_id.clone(),
                active_bytes: 0,
                archived_bytes: 0,
                total_bytes: 0,
                workspaces: Vec::new(),
            });
            by_repo.len() - 1
        });
        let slot = &mut by_repo[slot];
        match ws.status {
            WorkspaceStatus::Active => slot.active_bytes = slot.active_bytes.saturating_add(size),
            WorkspaceStatus::Archived => {
                slot.archived_bytes = slot.archived_bytes.saturating_add(size)
            }
        }
        slot.total_bytes = slot.total_bytes.saturating_add(size);
        slot.workspaces.push(WorkspaceStorageEntry {
            id: ws.id,
            name: ws.name,
            status: ws.status,
            worktree_path: ws.worktree_path,
            size_bytes: Some(size),
        });
    }
    Ok(by_repo)
}

/// `detect_orphaned_dirs`: every `<base>/<slug>/<wt>/` not in `tracked`.
pub fn detect_orphaned_dirs(base: &Path, tracked: &HashSet<String>) -> Vec<(String, String)> {
    let mut found = Vec::new();
    let Ok(slugs) = std::fs::read_dir(base) else {
        return found;
    };
    for slug_entry in slugs.flatten() {
        if !slug_entry.metadata().is_ok_and(|m| m.is_dir()) {
            continue;
        }
        let slug_path = slug_entry.path();
        let Some(slug) = slug_path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
        else {
            continue;
        };
        if slug == claudette::git::WORKTREE_TRASH_DIR_NAME {
            continue;
        }
        let Ok(wts) = std::fs::read_dir(&slug_path) else {
            continue;
        };
        for wt in wts.flatten() {
            if !wt.metadata().is_ok_and(|m| m.is_dir()) {
                continue;
            }
            let raw = wt.path().to_string_lossy().to_string();
            let canon = canon_or_raw(&raw);
            if tracked.contains(&canon) || tracked.contains(&raw) {
                continue;
            }
            found.push((raw, slug.clone()));
        }
    }
    found
}

/// `validate_orphaned_purge_target`: `target` must sit strictly under
/// `base` and belong to no workspace.
pub fn validate_orphaned_purge_target(
    target: &str,
    base: &Path,
    workspace_paths: &[String],
) -> Result<(), String> {
    let base_canon = canon_or_raw(base.to_string_lossy().as_ref());
    let target_canon = match std::fs::canonicalize(target) {
        Ok(c) => c.to_string_lossy().to_string(),
        Err(_) if Path::new(target).is_absolute() => target.to_string(),
        Err(e) => return Err(format!("Could not resolve path '{target}': {e}")),
    };
    if target_canon == base_canon || !Path::new(&target_canon).starts_with(&base_canon) {
        return Err(format!(
            "Refusing to delete '{target}' — outside the workspace base directory"
        ));
    }
    let claimed = workspace_paths.iter().any(|p| {
        let p_canon = canon_or_raw(p);
        p_canon == target_canon || p_canon == target || p == &target_canon || p == target
    });
    if claimed {
        return Err(
            "Path is tracked as a Claudette workspace — use the workspace's archive flow instead"
                .into(),
        );
    }
    Ok(())
}

/// `scan_orphaned_worktrees`.
pub fn scan_orphaned_worktrees(db: &Database) -> Result<Vec<OrphanedWorktree>, String> {
    let workspaces = db.list_workspaces().map_err(|e| e.to_string())?;
    let repos = db.list_repositories().map_err(|e| e.to_string())?;
    let base = crate::backend::data::worktree_base(db);
    let tracked: HashSet<String> = workspaces
        .iter()
        .filter_map(|w| w.worktree_path.as_deref())
        .flat_map(|p| {
            [
                p.to_string(),
                canon_or_raw(p),
                canon_with_parent_fallback(p),
            ]
        })
        .collect();
    let names: HashMap<String, String> = repos
        .iter()
        .map(|r| (r.path_slug.clone(), r.name.clone()))
        .collect();
    Ok(detect_orphaned_dirs(&base, &tracked)
        .into_iter()
        .map(|(path, slug)| OrphanedWorktree {
            size_bytes: directory_size_bytes(Path::new(&path)),
            inferred_repo_name: names.get(&slug).cloned(),
            inferred_repo_slug: slug,
            path,
        })
        .collect())
}

/// `purge_orphaned_worktree`: validate, then remove the directory.
pub fn purge_orphaned_worktree(db: &Database, path: &str) -> Result<(), String> {
    let base = crate::backend::data::worktree_base(db);
    let claimed: Vec<String> = db
        .list_workspaces()
        .map_err(|e| e.to_string())?
        .into_iter()
        .filter_map(|w| w.worktree_path)
        .collect();
    validate_orphaned_purge_target(path, &base, &claimed)?;
    std::fs::remove_dir_all(path).map_err(|e| format!("fs cleanup failed: {e}"))
}

/// `useOrphanBulkPurge.start`: sequential, progress after each path,
/// cooperative cancel checked before each one.
pub async fn purge_orphans(w: &Worker, paths: Vec<String>, cancel: Arc<AtomicBool>) {
    let total = paths.len();
    let mut failures = Vec::new();
    let mut skipped = 0;
    emit(w, Update::PurgeProgress { done: 0, total });
    for (done, path) in paths.into_iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            skipped = total - done;
            break;
        }
        let p = path.clone();
        match crate::backend::with_db(w, move |db| purge_orphaned_worktree(db, &p)).await {
            Ok(()) => emit(w, Update::OrphanPurged(path)),
            Err(e) => failures.push((path, e)),
        }
        emit(
            w,
            Update::PurgeProgress {
                done: done + 1,
                total,
            },
        );
    }
    emit(
        w,
        Update::PurgeDone {
            failures,
            skipped,
            total,
        },
    );
    if let Ok(stats) = crate::backend::with_db(w, compute_storage_stats).await {
        emit(w, Update::StorageStats(stats));
    }
}
