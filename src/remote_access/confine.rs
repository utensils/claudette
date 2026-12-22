//! Keep caller-supplied paths and revisions inside what this machine
//! shares.
//!
//! Some remote methods take a worktree path, file path, or git revision
//! straight from the caller. Hosts check them here before using them: the
//! worktree must be one of this machine's workspaces, the file must stay
//! inside it, and a revision must not be read as a git option.

use std::path::{Component, Path, PathBuf};

use super::AccessDenied;
use crate::db::Database;

fn deny(detail: impl Into<String>) -> AccessDenied {
    AccessDenied::OutsideSharedWorkspace {
        detail: detail.into(),
    }
}

/// The canonical worktree of the workspace at `worktree_path`, or a
/// refusal when no workspace on this machine has that worktree.
pub fn shared_worktree(db: &Database, worktree_path: &str) -> Result<PathBuf, AccessDenied> {
    let not_shared = || {
        deny(format!(
            "{worktree_path} is not a workspace on this machine"
        ))
    };
    let wanted = std::fs::canonicalize(worktree_path).map_err(|_| not_shared())?;
    let workspaces = db
        .list_workspaces()
        .map_err(|e| deny(format!("could not check the workspace: {e}")))?;
    workspaces
        .iter()
        .filter_map(|w| w.worktree_path.as_deref())
        .filter_map(|p| std::fs::canonicalize(p).ok())
        .find(|p| *p == wanted)
        .ok_or_else(not_shared)
}

/// Refuse a `file_path` that is absolute, climbs out with `..`, or (when
/// it exists) resolves outside `worktree` through a symlink.
pub fn file_in_worktree(worktree: &Path, file_path: &str) -> Result<(), AccessDenied> {
    let escapes = || deny(format!("{file_path} is outside the workspace"));
    let first = file_path.as_bytes().first().copied();
    if file_path.is_empty()
        || file_path.contains('\0')
        || first == Some(b'/')
        || first == Some(b'\\')
        || Path::new(file_path).is_absolute()
        || file_path.split(['/', '\\']).any(|c| c == "..")
        || Path::new(file_path)
            .components()
            .any(|c| !matches!(c, Component::Normal(_) | Component::CurDir))
    {
        return Err(escapes());
    }
    if let Ok(resolved) = std::fs::canonicalize(worktree.join(file_path))
        && !resolved.starts_with(worktree)
    {
        return Err(escapes());
    }
    Ok(())
}

/// Refuse a revision git would parse as an option (`--output=…`).
pub fn revision(rev: &str) -> Result<(), AccessDenied> {
    if rev.starts_with('-') || rev.contains('\0') {
        return Err(deny(format!("{rev:?} is not a revision")));
    }
    Ok(())
}

/// Everything [`shared_worktree`], [`file_in_worktree`] and [`revision`]
/// check, for a diff request.
pub fn diff_request(
    db: &Database,
    worktree_path: &str,
    file_path: &str,
    rev: &str,
) -> Result<(), AccessDenied> {
    revision(rev)?;
    let worktree = shared_worktree(db, worktree_path)?;
    file_in_worktree(&worktree, file_path)
}
