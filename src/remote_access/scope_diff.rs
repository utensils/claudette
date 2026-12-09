//! Diff requests from a caller whose scope is narrower than the whole
//! machine (#1126).
//!
//! `load_file_diff` and `load_commit_file_diff` take a git revision from
//! the caller. Inside a granted worktree, a revision still reaches every
//! branch and commit of the repository, so a scoped caller does not get
//! to choose one:
//!
//! - `load_file_diff`: the merge base is worked out here, as
//!   `load_diff_files` does, and the caller's is replaced;
//! - `load_commit_file_diff`: the commit must be a full 40-hex id that is
//!   an ancestor of the worktree's `HEAD`.
//!
//! [`super::scope::check_call`] has already placed the worktree in scope
//! and refused pathspec magic and globs in `file_path`.

use std::path::Path;

use serde_json::Value;

use super::AccessDenied;
use super::scope::{Scope, scoped_worktree};
use crate::db::Database;

fn refused(detail: &str) -> AccessDenied {
    AccessDenied::NotGranted {
        detail: detail.to_string(),
    }
}

/// Rewrite or refuse the revision in a scoped caller's diff request.
/// Other methods, and the whole machine, pass unchanged.
pub(super) async fn confine(
    scope: &Scope,
    db_path: &Path,
    method: &str,
    params: &mut Value,
) -> Result<(), AccessDenied> {
    if scope.is_machine() || !matches!(method, "load_file_diff" | "load_commit_file_diff") {
        return Ok(());
    }
    let worktree_path = params
        .get("worktree_path")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    // The database is read before any await and dropped with this block.
    let (worktree, base) = {
        let db = Database::open(db_path).map_err(|_| refused("could not read this host"))?;
        let worktree = scoped_worktree(scope, &db, &worktree_path)?;
        let workspace = db
            .scope_workspaces()
            .map_err(|_| refused("could not read this host"))?
            .into_iter()
            .filter(|w| scope.allows_workspace_of(&w.id, &w.repository_id))
            .find(|w| {
                w.worktree_path
                    .as_deref()
                    .and_then(|p| std::fs::canonicalize(p).ok())
                    .is_some_and(|p| p == worktree)
            })
            .ok_or_else(|| refused("that workspace is not shared with you"))?;
        let repo = db
            .get_repository(&workspace.repository_id)
            .ok()
            .flatten()
            .ok_or_else(|| refused("that workspace is not shared with you"))?;
        (worktree, (repo.path, repo.base_branch, repo.default_remote))
    };
    let worktree = worktree.to_string_lossy().into_owned();
    if method == "load_file_diff" {
        // As `load_diff_files` works it out.
        let (repo_path, base_branch, default_remote) = base;
        let base_branch = match base_branch {
            Some(b) => b,
            None => crate::git::default_branch(&repo_path, default_remote.as_deref())
                .await
                .map_err(|_| refused("could not work out this workspace's diff base"))?,
        };
        let sha = crate::diff::merge_base(&worktree, "HEAD", &base_branch)
            .await
            .map_err(|_| refused("could not work out this workspace's diff base"))?;
        if let Some(obj) = params.as_object_mut() {
            obj.insert("merge_base".into(), Value::String(sha));
        }
        return Ok(());
    }
    let commit = params
        .get("commit_hash")
        .and_then(Value::as_str)
        .unwrap_or("");
    if commit.len() != 40 || !commit.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(refused("a commit must be named by its full id"));
    }
    if !crate::diff::is_ancestor_of_head(&worktree, commit).await {
        return Err(refused("that commit is not on this workspace's branch"));
    }
    Ok(())
}
