//! Which worktrees belong to a workspace, asked before one is offered,
//! imported or deleted.
//!
//! An active workspace's row has its path. An archived one's has none, though
//! archive may have kept its worktree, so those are looked up as well. Every
//! path here is in the form `path_util` gives; compare with nothing else.

use std::collections::HashSet;
use std::path::Path;

use claudette::db::Database;
use claudette::git;
use claudette::model::Repository;
use claudette::ops::kept_worktree::KeptLookups;

use super::path_util::{canon_or_raw, canon_with_parent_fallback};

/// The worktrees archive kept for workspaces that have no path of their own.
pub(crate) async fn kept_paths(db_path: &Path, base: &Path) -> Result<HashSet<String>, String> {
    let db = Database::open(db_path).map_err(|e| e.to_string())?;
    let kept = KeptLookups::load(&db, base).map_err(|e| e.to_string())?;
    drop(db);
    Ok(kept.paths().await)
}

/// Every path a workspace claims.
pub(crate) async fn claimed_paths(db_path: &Path, base: &Path) -> Result<HashSet<String>, String> {
    let mut claimed = kept_paths(db_path, base).await?;
    let db = Database::open(db_path).map_err(|e| e.to_string())?;
    let workspaces = db.list_workspaces().map_err(|e| e.to_string())?;
    let own = workspaces.iter().filter_map(|w| w.worktree_path.as_deref());
    claimed.extend(own.map(canon_with_parent_fallback));
    Ok(claimed)
}

/// The directories under `base` no workspace claims, each with the name of
/// the directory it is in.
pub(crate) async fn orphans(db_path: &Path, base: &Path) -> Result<Vec<(String, String)>, String> {
    let claimed = claimed_paths(db_path, base).await?;
    let base = base.to_path_buf();
    tokio::task::spawn_blocking(move || super::storage::detect_orphaned_dirs(&base, &claimed))
        .await
        .map_err(|e| format!("orphaned scan join error: {e}"))
}

/// Whether `path` may be deleted as an orphan.
pub(crate) async fn check_orphan(db_path: &Path, base: &Path, path: &str) -> Result<(), String> {
    let claimed: Vec<String> = claimed_paths(db_path, base).await?.into_iter().collect();
    super::storage::validate_orphaned_purge_target(path, base, &claimed)
}

/// Whether `path` may be deleted as a worktree of `repo` nobody uses.
pub(crate) async fn check_stray(
    db_path: &Path,
    base: &Path,
    repo: &Repository,
    path: &str,
) -> Result<(), String> {
    let worktrees = git::list_worktrees(&repo.path)
        .await
        .map_err(|e| e.to_string())?;
    let claimed: Vec<String> = claimed_paths(db_path, base).await?.into_iter().collect();
    super::workspace::validate_purge_target(path, &repo.path, &worktrees, &claimed)
}

/// A worktree of a repository that could become a workspace.
pub(crate) struct Unclaimed {
    pub path: String,
    pub branch: String,
    pub head: String,
}

/// The worktrees of `repo` that no workspace has yet.
pub(crate) async fn unclaimed(
    db_path: &Path,
    base: &Path,
    repo: &Repository,
) -> Result<Vec<Unclaimed>, String> {
    let worktrees = git::list_worktrees(&repo.path)
        .await
        .map_err(|e| e.to_string())?;
    let claimed = claimed_paths(db_path, base).await?;
    let db = Database::open(db_path).map_err(|e| e.to_string())?;
    let workspaces = db.list_workspaces().map_err(|e| e.to_string())?;
    let tracked_branches: HashSet<&str> = workspaces
        .iter()
        .filter(|w| w.repository_id == repo.id)
        .map(|w| w.branch_name.as_str())
        .collect();
    let main = canon_or_raw(&repo.path);
    let mut found = Vec::new();
    for worktree in worktrees {
        let path = canon_or_raw(&worktree.path);
        // The main checkout and bare clones can't be imported.
        if path == main || worktree.is_bare {
            continue;
        }
        // Neither can a detached HEAD: a workspace needs a branch.
        let Some(branch) = worktree.branch else {
            continue;
        };
        // Git lists worktrees that are gone from disk until a prune.
        if !Path::new(&worktree.path).is_dir() {
            continue;
        }
        // By path or by branch, so that a second checkout made by hand is
        // left out too.
        if claimed.contains(&path) || tracked_branches.contains(branch.as_str()) {
            continue;
        }
        found.push(Unclaimed {
            path: worktree.path,
            branch,
            head: worktree.head,
        });
    }
    Ok(found)
}

/// Checks the paths of an import against git and the kept worktrees.
pub(crate) struct ImportCheck {
    valid: HashSet<String>,
    kept: HashSet<String>,
}

impl ImportCheck {
    pub async fn load(db_path: &Path, base: &Path, repo: &Repository) -> Result<Self, String> {
        let worktrees = git::list_worktrees(&repo.path)
            .await
            .map_err(|e| e.to_string())?;
        Ok(Self {
            valid: worktrees
                .iter()
                .filter(|wt| wt.branch.is_some() && !wt.is_bare)
                .map(|wt| canon_or_raw(&wt.path))
                .collect(),
            kept: kept_paths(db_path, base).await?,
        })
    }

    /// The path to store for the new workspace.
    pub fn path(&self, path: &str) -> Result<String, String> {
        std::fs::metadata(path).map_err(|e| format!("Invalid path '{path}': {e}"))?;
        let canon = canon_or_raw(path);
        if !self.valid.contains(&canon) {
            return Err(format!(
                "'{path}' is not a linked worktree of this repository"
            ));
        }
        if self.kept.contains(&canon) {
            return Err(format!(
                "'{path}' holds the uncommitted files of an archived workspace; restore that \
                 instead"
            ));
        }
        Ok(canon)
    }
}

#[cfg(test)]
#[path = "worktree_claims_tests.rs"]
pub(crate) mod tests;
