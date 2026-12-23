//! Removing an unclaimed linked checkout from the discovery dialog.
//! A scan is only a snapshot. Recheck Git and all Claudette projects
//! immediately before acting on the user's confirmation.

use super::OpsError;
use crate::{db::Database, git};
use std::path::{Path, PathBuf};

/// Checks path components rather than a string prefix. Include descendants
/// so removing a worktree cannot take a nested Claudette project with it.
fn claims(target: &Path, stored: &str) -> bool {
    let path = Path::new(stored);
    path.starts_with(target) || path.canonicalize().is_ok_and(|p| p.starts_with(target))
}

fn canonical(path: &str) -> Result<PathBuf, OpsError> {
    Path::new(path)
        .canonicalize()
        .map_err(|e| OpsError::Validation(format!("Invalid worktree path: {e}")))
}

/// Remove the specific linked checkout the user confirmed, keeping its
/// branch. A locked checkout or any Git refusal leaves the directory alone.
pub async fn purge(
    db_path: &Path,
    repo_id: &str,
    path: &str,
    branch: &str,
    head: &str,
) -> Result<(), OpsError> {
    let repo = Database::open(db_path)?
        .get_repository(repo_id)?
        .ok_or_else(|| OpsError::NotFound("Repository not found".into()))?;
    let target = canonical(path)?;
    if target == canonical(&repo.path)? || !target.join(".git").is_file() {
        return Err(OpsError::Validation(
            "Choose a linked worktree outside the main checkout.".into(),
        ));
    }
    let entries = git::list_worktrees(&repo.path).await?;
    let current = entries
        .iter()
        .find(|wt| {
            !wt.is_bare
                && wt.path == path
                && wt.branch.as_deref() == Some(branch)
                && wt.head == head
                && canonical(&wt.path).is_ok_and(|p| p == target)
        })
        .ok_or_else(|| {
            OpsError::Validation(
                "This worktree changed since discovery. Scan for worktrees again.".into(),
            )
        })?;
    {
        let db = Database::open(db_path)?;
        if db
            .list_repositories()?
            .iter()
            .any(|r| claims(&target, &r.path))
            || db.list_workspaces()?.iter().any(|w| {
                w.worktree_path
                    .as_deref()
                    .is_some_and(|p| claims(&target, p))
            })
        {
            return Err(OpsError::Validation(
                "This path belongs to a Claudette project or workspace.".into(),
            ));
        }
    }
    git::remove_worktree(&repo.path, &current.path, true).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_project_nested_below_the_worktree_is_protected() {
        let root = tempfile::tempdir().unwrap();
        let root = root.path();
        let target = root.join("checkout");
        assert!(claims(&target, target.to_str().unwrap()));
        assert!(claims(&target, target.join("subdir").to_str().unwrap()));
        assert!(!claims(
            &target,
            root.join("checkout-two").to_str().unwrap()
        ));
    }
}
