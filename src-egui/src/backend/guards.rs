//! Read-only checks that run before a destructive workspace action, so the
//! confirmation can say what is at stake:
//!
//! - **Delete preflight**:
//!   commits on the branch that are not on its base, and files with staged,
//!   unstaged or untracked changes.
//! - **Archive script**: the script that
//!   would run before the worktree goes (`.claudette.json` first, then the
//!   repository's settings), and whether the repository opted into running
//!   it without asking.

use std::collections::HashSet;
use std::path::Path;

use claudette::db::Database;

use super::{Event, Worker};

#[derive(Debug, Clone)]
pub enum GuardCmd {
    DeleteLoss { workspace_id: String },
    ArchiveScript { workspace_id: String },
}

#[derive(Debug, Clone)]
pub enum GuardUpdate {
    /// `Err`: could not tell (the generic warning still applies).
    DeleteLoss {
        workspace_id: String,
        result: Result<DeletionLoss, String>,
    },
    ArchiveScript {
        workspace_id: String,
        result: Result<Option<ArchiveScript>, String>,
    },
}

/// What deleting a workspace would throw away (`DeletionLoss`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DeletionLoss {
    /// Commits on the branch that aren't on its base branch.
    pub commits: usize,
    /// Files with staged, unstaged or untracked changes.
    pub uncommitted_files: usize,
}

/// Where an archive script comes from (`source` in the React modal).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScriptSource {
    /// `.claudette.json` in the repository.
    RepoConfig,
    /// Settings → Repositories.
    Settings,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ArchiveScript {
    pub repo_id: String,
    pub script: String,
    pub source: ScriptSource,
    /// `archive_script_auto_run`: run without asking.
    pub auto_run: bool,
}

/// `deletionLoss`: distinct paths across the staged / unstaged / untracked
/// groups, and the commit count.
pub fn deletion_loss(
    staged: Option<&claudette::model::diff::StagedDiffFiles>,
    commits: usize,
) -> DeletionLoss {
    let uncommitted: HashSet<&str> = staged
        .into_iter()
        .flat_map(|s| s.staged.iter().chain(&s.unstaged).chain(&s.untracked))
        .map(|f| f.path.as_str())
        .collect();
    DeletionLoss {
        commits,
        uncommitted_files: uncommitted.len(),
    }
}

/// The preflight for an active workspace, against its merge base.
pub async fn delete_loss(db_path: &Path, workspace_id: &str) -> Result<DeletionLoss, String> {
    let (worktree, repo) = {
        let db = Database::open(db_path).map_err(|e| e.to_string())?;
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
        (worktree, repo)
    };
    let base = match repo.base_branch {
        Some(b) => b,
        None => claudette::git::default_branch(&repo.path, repo.default_remote.as_deref())
            .await
            .map_err(|e| e.to_string())?,
    };
    let merge_base = claudette::diff::merge_base(&worktree, "HEAD", &base)
        .await
        .map_err(|e| e.to_string())?;
    let (staged, commits) = tokio::join!(
        claudette::diff::staged_changed_files(&worktree, &merge_base),
        claudette::diff::commits_in_range(&worktree, &merge_base),
    );
    let staged = staged.map_err(|e| e.to_string())?;
    let commits = commits.map_err(|e| e.to_string())?;
    Ok(deletion_loss(Some(&staged), commits.len()))
}

/// The archive script that would run for the workspace, if any:
/// `.claudette.json`'s `scripts.archive`, else the repository setting.
pub fn archive_script(db_path: &Path, workspace_id: &str) -> Result<Option<ArchiveScript>, String> {
    let db = Database::open(db_path).map_err(|e| e.to_string())?;
    let Some(ws) = db
        .list_workspaces()
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|w| w.id == workspace_id)
    else {
        return Ok(None);
    };
    // Untrusted code: the backend skips the script, so don't ask about it.
    if let Some(wt) = &ws.worktree_path
        && claudette::code_trust::effective(ws.code_trust, Path::new(wt)).is_untrusted()
    {
        return Ok(None);
    }
    let Some(repo) = db
        .get_repository(&ws.repository_id)
        .map_err(|e| e.to_string())?
    else {
        return Ok(None);
    };
    let from_config = claudette::config::load_config(Path::new(&repo.path))
        .ok()
        .flatten()
        .and_then(|c| c.scripts)
        .and_then(|s| s.archive)
        .filter(|s| !s.trim().is_empty());
    let (script, source) = match from_config {
        Some(s) => (s, ScriptSource::RepoConfig),
        None => match repo.archive_script.filter(|s| !s.trim().is_empty()) {
            Some(s) => (s, ScriptSource::Settings),
            None => return Ok(None),
        },
    };
    Ok(Some(ArchiveScript {
        repo_id: repo.id,
        script,
        source,
        auto_run: repo.archive_script_auto_run,
    }))
}

pub async fn dispatch(w: &Worker, cmd: GuardCmd) {
    let update = match cmd {
        GuardCmd::DeleteLoss { workspace_id } => GuardUpdate::DeleteLoss {
            result: delete_loss(&w.db_path, &workspace_id).await,
            workspace_id,
        },
        GuardCmd::ArchiveScript { workspace_id } => {
            let path = w.db_path.clone();
            let id = workspace_id.clone();
            GuardUpdate::ArchiveScript {
                result: crate::backend::blocking(move || archive_script(&path, &id))
                    .await
                    .unwrap_or_else(|e| Err(e.to_string())),
                workspace_id,
            }
        }
    };
    w.emitter.emit(Event::Guard(Box::new(update)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use claudette::model::diff::{DiffFile, FileStatus, StagedDiffFiles};

    fn f(p: &str) -> DiffFile {
        DiffFile {
            path: p.into(),
            status: FileStatus::Modified,
            additions: None,
            deletions: None,
        }
    }

    #[test]
    fn loss_counts_distinct_uncommitted_paths_and_ignores_committed_ones() {
        let staged = StagedDiffFiles {
            committed: vec![f("done.rs")],
            staged: vec![f("a.rs"), f("b.rs")],
            unstaged: vec![f("a.rs")],
            untracked: vec![f("new.txt")],
        };
        assert_eq!(
            deletion_loss(Some(&staged), 2),
            DeletionLoss {
                commits: 2,
                uncommitted_files: 3
            }
        );
        assert_eq!(deletion_loss(None, 0), DeletionLoss::default());
    }

    async fn git(dir: &Path, args: &[&str]) {
        let out = claudette::process::command("git")
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(dir)
            .output()
            .await
            .unwrap();
        assert!(out.status.success(), "git {args:?}");
    }

    #[tokio::test]
    async fn preflights_read_a_real_workspace() {
        let repo = tempfile::tempdir().unwrap();
        let p = repo.path();
        git(p, &["init", "-b", "main"]).await;
        git(p, &["config", "user.email", "t@t.t"]).await;
        git(p, &["config", "user.name", "T"]).await;
        std::fs::write(p.join("a.txt"), "a").unwrap();
        git(p, &["add", "-A"]).await;
        git(p, &["commit", "-m", "init"]).await;
        let data = tempfile::tempdir().unwrap();
        let db_path = data.path().join("c.db");
        let added = super::super::repo_ops::add_repository(&db_path, &p.to_string_lossy())
            .await
            .unwrap();
        let db = Database::open(&db_path).unwrap();
        db.update_repository_base_branch(&added.id, Some("main"))
            .unwrap();
        let wts = tempfile::tempdir().unwrap();
        let wt = wts.path().join("feat");
        git(p, &["worktree", "add", "-b", "feat", &wt.to_string_lossy()]).await;
        std::fs::write(wt.join("b.txt"), "b").unwrap();
        git(&wt, &["add", "-A"]).await;
        git(&wt, &["commit", "-m", "b"]).await;
        std::fs::write(wt.join("a.txt"), "changed").unwrap();
        std::fs::write(wt.join("untracked.txt"), "u").unwrap();
        let found = super::super::repo_ops::discover(&db_path, &added.id)
            .await
            .unwrap();
        let ws = super::super::repo_ops::import(
            &db_path,
            &added.id,
            &[super::super::repo_ops::WorktreeImport {
                path: found[0].path.clone(),
                branch_name: "feat".into(),
                name: "feat".into(),
            }],
        )
        .await
        .unwrap();
        let id = &ws[0].id;

        assert_eq!(
            delete_loss(&db_path, id).await.unwrap(),
            DeletionLoss {
                commits: 1,
                uncommitted_files: 2
            }
        );

        // No script yet; then the settings script; then `.claudette.json` wins.
        assert_eq!(archive_script(&db_path, id).unwrap(), None);
        db.update_repository_archive_script(&added.id, Some("echo settings"))
            .unwrap();
        let s = archive_script(&db_path, id).unwrap().unwrap();
        assert_eq!(
            (s.script.as_str(), s.source, s.auto_run),
            ("echo settings", ScriptSource::Settings, false)
        );
        std::fs::write(
            p.join(".claudette.json"),
            r#"{"scripts":{"archive":"echo config"}}"#,
        )
        .unwrap();
        db.update_repository_archive_script_auto_run(&added.id, true)
            .unwrap();
        let s = archive_script(&db_path, id).unwrap().unwrap();
        assert_eq!(
            (s.script.as_str(), s.source, s.auto_run),
            ("echo config", ScriptSource::RepoConfig, true)
        );
        assert_eq!(archive_script(&db_path, "missing").unwrap(), None);
    }
}
