//! Bringing an archived worker workspace back for a run that needs the
//! worker's code (a fix round, a review): the same row, on its own branch
//! (D41). Never a fresh workspace from the base branch.
//!
//! Archiving removes the worktree without force, so one with untracked or
//! modified files stays on disk while its row is archived. `git worktree
//! add` then refuses the path. Such a survivor is adopted when git itself
//! says it is this repository's worktree on the workspace's branch.

use std::path::Path;

use crate::db::Database;
use crate::git;
use crate::model::WorkspaceStatus;
use crate::ops::workspace as ops_workspace;
use crate::ops::{OpsHooks, WorkspaceChangeKind};

/// A worker workspace that is active again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RestoredWorkspace {
    pub workspace_id: String,
    pub worktree_path: String,
    pub branch_name: String,
    /// The worktree had survived the archive and was taken as it is,
    /// uncommitted work included, instead of being re-created.
    pub adopted: bool,
}

/// Why an archived workspace was not restored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RestoreError {
    /// The workspace or its branch is gone: the earlier work cannot be
    /// continued from it.
    Lost(String),
    /// The restore did not go through; the workspace and its branch are
    /// still there, so it may be tried again.
    Failed(String),
}

/// Restore an archived workspace in place: claim the row out of `Archived`
/// (so a bulk delete or a second restore cannot take it meanwhile),
/// re-create the worktree on the workspace's own branch through
/// [`ops_workspace::restore`], or adopt the worktree that survived the
/// archive, and put the row back to `Archived` if neither works. The error
/// says what is missing. The repository's setup script is not run, as for
/// the owner's Restore.
///
/// A process that dies between the claim and the end of the restore leaves
/// the row active without a worktree (and possibly the worktree on disk),
/// as the owner's Restore does; nothing repairs that row on its own.
pub async fn restore_archived(
    db_path: &Path,
    hooks: &dyn OpsHooks,
    worktree_base: &Path,
    workspace_id: &str,
) -> Result<RestoredWorkspace, RestoreError> {
    let failed = |e: &dyn std::fmt::Display| RestoreError::Failed(e.to_string());
    let mut db = Database::open(db_path).map_err(|e| failed(&e))?;
    let (branch, repo_path, expected) = {
        let ws = db
            .list_workspaces()
            .map_err(|e| failed(&e))?
            .into_iter()
            .find(|w| w.id == workspace_id)
            .ok_or_else(|| RestoreError::Lost("its workspace was deleted".into()))?;
        let repo = db
            .get_repository(&ws.repository_id)
            .map_err(|e| failed(&e))?
            .ok_or_else(|| RestoreError::Lost("its repository was removed".into()))?;
        // Where `ops_workspace::restore` puts the worktree.
        let expected = worktree_base.join(&repo.path_slug).join(&ws.name);
        (ws.branch_name, repo.path, expected)
    };
    // Checked first so the refusal names the branch, not a git error. The
    // exact ref: a tag of the same name must not hide the branch.
    let branch_exists = git::local_branch_exists(&repo_path, &branch)
        .await
        .map_err(|e| RestoreError::Failed(format!("its repository could not be read: {e}")))?;
    if !branch_exists {
        return Err(RestoreError::Lost(format!(
            "its branch `{branch}` no longer exists"
        )));
    }
    if !db
        .try_claim_archived_for_restore(workspace_id)
        .map_err(|e| failed(&e))?
    {
        return Err(RestoreError::Failed(
            "its workspace is no longer archived (deleted, or being restored)".into(),
        ));
    }
    let restore_error = match ops_workspace::restore(
        &mut db,
        hooks,
        worktree_base,
        ops_workspace::RestoreParams { workspace_id },
    )
    .await
    {
        Ok(out) => {
            return Ok(RestoredWorkspace {
                workspace_id: out.workspace.id,
                worktree_path: out.worktree_path,
                branch_name: out.workspace.branch_name,
                adopted: false,
            });
        }
        Err(e) => e.to_string(),
    };
    let why = match surviving_worktree(&repo_path, &expected, &branch).await {
        Survivor::Ours(path) => {
            match db.update_workspace_status(workspace_id, &WorkspaceStatus::Active, Some(&path)) {
                Ok(()) => {
                    hooks.workspace_changed(workspace_id, WorkspaceChangeKind::Restored);
                    return Ok(RestoredWorkspace {
                        workspace_id: workspace_id.to_string(),
                        worktree_path: path,
                        branch_name: branch,
                        adopted: true,
                    });
                }
                Err(e) => e.to_string(),
            }
        }
        Survivor::None => restore_error,
        Survivor::NotOurs(why) => format!("{why} ({restore_error})"),
    };
    if let Err(rollback) =
        db.update_workspace_status(workspace_id, &WorkspaceStatus::Archived, None)
    {
        tracing::error!(
            target: "claudette::factory",
            workspace_id = %workspace_id,
            restore_error = %why,
            rollback_error = %rollback,
            "could not put a workspace back to archived after a failed restore; \
             the row is active with no worktree"
        );
    }
    Err(RestoreError::Failed(format!(
        "its worktree on `{branch}` could not be re-created: {why}"
    )))
}

/// What is at the path a restore wanted.
enum Survivor {
    /// Nothing: the restore failed for another reason.
    None,
    /// This repository's worktree on the workspace's branch (its canonical
    /// path).
    Ours(String),
    /// Something that must not be taken over, and why.
    NotOurs(String),
}

/// Whether `expected` holds a worktree that survived the archive. The path
/// alone proves nothing: the repository must list it as one of its
/// worktrees on `branch`, and git run inside it must agree (the same main
/// worktree, the same branch).
async fn surviving_worktree(repo_path: &str, expected: &Path, branch: &str) -> Survivor {
    if !expected.exists() {
        return Survivor::None;
    }
    let shown = expected.display();
    let Ok(canonical) = expected.canonicalize() else {
        return Survivor::NotOurs(format!("{shown} is in the way and cannot be read"));
    };
    // `restore` has just pruned, so every entry listed has a live checkout.
    let listed = match git::list_worktrees(repo_path).await {
        Ok(list) => list,
        Err(e) => {
            return Survivor::NotOurs(format!("the repository's worktrees are unreadable: {e}"));
        }
    };
    let Some(entry) = listed.iter().find(|w| {
        Path::new(&w.path)
            .canonicalize()
            .is_ok_and(|p| p == canonical)
    }) else {
        return Survivor::NotOurs(format!(
            "{shown} is in the way and is not a worktree of this repository"
        ));
    };
    if entry.branch.as_deref() != Some(branch) {
        return Survivor::NotOurs(format!(
            "the worktree left at {shown} is on {}, not `{branch}`",
            entry
                .branch
                .as_deref()
                .map_or("a detached HEAD".to_string(), |b| format!("`{b}`"))
        ));
    }
    let same = |a: &str, b: &Path| Path::new(a).canonicalize().is_ok_and(|p| p == b);
    let path = crate::path::strip_verbatim_prefix(&canonical.to_string_lossy()).to_string();
    // Asked from inside the directory. The full ref from the worktree list,
    // not an abbreviated name: a tag named like the branch changes those.
    let inside = match git::list_worktrees(&path).await {
        Ok(list) => list,
        Err(e) => {
            return Survivor::NotOurs(format!("the worktree left at {shown} is unreadable: {e}"));
        }
    };
    let same_repository = match (listed.first(), inside.first()) {
        (Some(ours), Some(theirs)) => Path::new(&ours.path)
            .canonicalize()
            .is_ok_and(|main| same(&theirs.path, &main)),
        _ => false,
    };
    let on_branch = inside
        .iter()
        .any(|w| same(&w.path, &canonical) && w.branch.as_deref() == Some(branch));
    if same_repository && on_branch {
        Survivor::Ours(path)
    } else {
        Survivor::NotOurs(format!(
            "git inside {shown} does not report this repository's worktree on `{branch}`"
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Repository, Workspace};
    use crate::ops::NoopHooks;

    async fn git_in(dir: &Path, args: &[&str]) -> String {
        let out = crate::process::command("git")
            .args(args)
            .current_dir(dir)
            .output()
            .await
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    struct Fx {
        repo_dir: tempfile::TempDir,
        db_dir: tempfile::TempDir,
        base: tempfile::TempDir,
        ws: Workspace,
    }

    impl Fx {
        fn db_path(&self) -> std::path::PathBuf {
            self.db_dir.path().join("test.db")
        }

        fn db(&self) -> Database {
            Database::open(&self.db_path()).unwrap()
        }

        fn row(&self) -> Workspace {
            self.db()
                .list_workspaces()
                .unwrap()
                .into_iter()
                .find(|w| w.id == self.ws.id)
                .unwrap()
        }

        fn worktree(&self) -> std::path::PathBuf {
            self.ws.worktree_path.clone().unwrap().into()
        }

        /// Archive the way the app does: the worktree is removed without
        /// force, so a dirty one stays on disk.
        async fn archive(&self) {
            ops_workspace::archive(
                &mut self.db(),
                &NoopHooks,
                ops_workspace::ArchiveParams {
                    workspace_id: &self.ws.id,
                    delete_branch: false,
                },
            )
            .await
            .unwrap();
            let row = self.row();
            assert_eq!(
                (row.status, row.worktree_path),
                (WorkspaceStatus::Archived, None)
            );
        }

        /// Remove the worktree whatever is in it, then archive.
        async fn archive_forced(&self) {
            git::remove_worktree(
                &self.repo_dir.path().to_string_lossy(),
                &self.worktree().to_string_lossy(),
                true,
            )
            .await
            .unwrap();
            self.archive().await;
        }

        async fn restore(&self) -> Result<RestoredWorkspace, RestoreError> {
            restore_archived(&self.db_path(), &NoopHooks, self.base.path(), &self.ws.id).await
        }
    }

    /// A real repository and a workspace whose branch has one commit that
    /// `main` lacks (`work.txt` reads "from the worker").
    async fn fx() -> Fx {
        let repo_dir = tempfile::tempdir().unwrap();
        let repo_path = repo_dir.path();
        git_in(repo_path, &["init", "-b", "main"]).await;
        git_in(repo_path, &["config", "user.email", "test@test.com"]).await;
        git_in(repo_path, &["config", "user.name", "Test"]).await;
        git_in(repo_path, &["config", "commit.gpgsign", "false"]).await;
        std::fs::write(repo_path.join("work.txt"), "from main\n").unwrap();
        std::fs::write(repo_path.join(".gitignore"), "node_modules/\n").unwrap();
        git_in(repo_path, &["add", "-A"]).await;
        git_in(repo_path, &["commit", "-m", "initial"]).await;

        let db_dir = tempfile::tempdir().unwrap();
        let mut db = Database::open(&db_dir.path().join("test.db")).unwrap();
        let repo = Repository {
            id: "r1".into(),
            name: "test".into(),
            path: repo_path.to_string_lossy().to_string(),
            path_slug: "test".into(),
            icon: None,
            created_at: String::new(),
            setup_script: None,
            custom_instructions: None,
            sort_order: 0,
            branch_rename_preferences: None,
            setup_script_auto_run: false,
            archive_script: None,
            archive_script_auto_run: false,
            base_branch: Some("main".into()),
            default_remote: None,
            required_inputs: None,
            path_valid: true,
        };
        db.insert_repository(&repo).unwrap();
        let base = tempfile::tempdir().unwrap();
        let created = ops_workspace::create(
            &mut db,
            &NoopHooks,
            base.path(),
            ops_workspace::CreateParams {
                repo_id: &repo.id,
                name: "worker",
                branch_prefix: "factory/",
                input_values: None,
                base_branch_override: None,
                branch_name_override: None,
            },
        )
        .await
        .unwrap();
        let worktree = std::path::PathBuf::from(&created.worktree_path);
        std::fs::write(worktree.join("work.txt"), "from the worker\n").unwrap();
        git_in(&worktree, &["commit", "-am", "worker change"]).await;
        Fx {
            repo_dir,
            db_dir,
            base,
            ws: created.workspace,
        }
    }

    #[tokio::test]
    async fn a_clean_archive_is_restored_on_its_branch_with_its_commits() {
        let f = fx().await;
        // Ignored files alone do not keep a worktree: git removes it.
        std::fs::create_dir_all(f.worktree().join("node_modules")).unwrap();
        std::fs::write(f.worktree().join("node_modules/dep.js"), "x").unwrap();
        f.archive().await;
        assert!(!f.worktree().exists());

        let back = f.restore().await.unwrap();
        assert!(!back.adopted);
        assert_eq!(back.branch_name, f.ws.branch_name);
        let worktree = Path::new(&back.worktree_path);
        assert_eq!(
            std::fs::read_to_string(worktree.join("work.txt")).unwrap(),
            "from the worker\n"
        );
        assert!(!worktree.join("node_modules").exists());
        let row = f.row();
        assert_eq!(row.status, WorkspaceStatus::Active);
        assert_eq!(
            row.worktree_path.as_deref(),
            Some(back.worktree_path.as_str())
        );
    }

    #[tokio::test]
    async fn a_worktree_that_survived_the_archive_is_adopted_with_its_uncommitted_work() {
        let f = fx().await;
        std::fs::write(f.worktree().join("scratch.txt"), "not committed").unwrap();
        f.archive().await;
        assert!(
            f.worktree().exists(),
            "an untracked file keeps the worktree"
        );

        let back = f.restore().await.unwrap();
        assert!(back.adopted);
        assert_eq!(back.branch_name, f.ws.branch_name);
        assert_eq!(
            Path::new(&back.worktree_path).canonicalize().unwrap(),
            f.worktree().canonicalize().unwrap()
        );
        let worktree = Path::new(&back.worktree_path);
        assert_eq!(
            std::fs::read_to_string(worktree.join("work.txt")).unwrap(),
            "from the worker\n"
        );
        assert_eq!(
            std::fs::read_to_string(worktree.join("scratch.txt")).unwrap(),
            "not committed"
        );
        let row = f.row();
        assert_eq!(row.status, WorkspaceStatus::Active);
        assert_eq!(
            row.worktree_path.as_deref(),
            Some(back.worktree_path.as_str())
        );
    }

    #[tokio::test]
    async fn a_surviving_worktree_on_another_branch_is_not_adopted() {
        let f = fx().await;
        std::fs::write(f.worktree().join("scratch.txt"), "not committed").unwrap();
        f.archive().await;
        git_in(&f.worktree(), &["checkout", "-b", "something-else"]).await;

        let err = f.restore().await.unwrap_err();
        let RestoreError::Failed(why) = &err else {
            panic!("{err:?}");
        };
        assert!(
            why.contains("is on `something-else`, not `factory/worker`"),
            "{why}"
        );
        let row = f.row();
        assert_eq!(
            (row.status, row.worktree_path),
            (WorkspaceStatus::Archived, None)
        );
    }

    #[tokio::test]
    async fn a_directory_that_is_not_this_repositorys_worktree_is_not_adopted() {
        let f = fx().await;
        f.archive().await;
        // Another repository's checkout of a branch with the same name,
        // where the worktree would go.
        let foreign = f.worktree();
        std::fs::create_dir_all(&foreign).unwrap();
        git_in(&foreign, &["init", "-b", "factory/worker"]).await;
        git_in(&foreign, &["config", "user.email", "test@test.com"]).await;
        git_in(&foreign, &["config", "user.name", "Test"]).await;
        git_in(&foreign, &["config", "commit.gpgsign", "false"]).await;
        std::fs::write(foreign.join("other.txt"), "x").unwrap();
        git_in(&foreign, &["add", "-A"]).await;
        git_in(&foreign, &["commit", "-m", "foreign"]).await;

        let err = f.restore().await.unwrap_err();
        let RestoreError::Failed(why) = &err else {
            panic!("{err:?}");
        };
        assert!(
            why.contains("is not a worktree of this repository"),
            "{why}"
        );
        assert_eq!(f.row().status, WorkspaceStatus::Archived);
    }

    #[tokio::test]
    async fn a_stale_registration_over_another_repository_is_not_adopted() {
        let f = fx().await;
        std::fs::write(f.worktree().join("scratch.txt"), "not committed").unwrap();
        f.archive().await;
        // Our repository still lists the path on the branch, but what is
        // there now is another repository with a branch of the same name.
        let dir = f.worktree();
        std::fs::remove_file(dir.join(".git")).unwrap();
        git_in(&dir, &["init", "-b", "factory/worker"]).await;
        git_in(&dir, &["config", "user.email", "test@test.com"]).await;
        git_in(&dir, &["config", "user.name", "Test"]).await;
        git_in(&dir, &["config", "commit.gpgsign", "false"]).await;
        git_in(&dir, &["add", "-A"]).await;
        git_in(&dir, &["commit", "-m", "foreign"]).await;
        let listed = git::list_worktrees(&f.repo_dir.path().to_string_lossy())
            .await
            .unwrap();
        assert!(
            listed
                .iter()
                .any(|w| w.branch.as_deref() == Some("factory/worker")),
            "the stale entry is still listed: {listed:?}"
        );

        let err = f.restore().await.unwrap_err();
        let RestoreError::Failed(why) = &err else {
            panic!("{err:?}");
        };
        assert!(
            why.contains("does not report this repository's worktree"),
            "{why}"
        );
        assert_eq!(f.row().status, WorkspaceStatus::Archived);
    }

    #[tokio::test]
    async fn a_tag_named_like_the_branch_does_not_hide_it() {
        let f = fx().await;
        // With this tag `git branch --format=%(refname:short)` prints
        // `heads/factory/worker`, and `rev-parse --abbrev-ref HEAD` too.
        git_in(f.repo_dir.path(), &["tag", "factory/worker", "main"]).await;
        f.archive().await;
        let back = f.restore().await.unwrap();
        assert!(!back.adopted);
        assert_eq!(
            std::fs::read_to_string(Path::new(&back.worktree_path).join("work.txt")).unwrap(),
            "from the worker\n",
            "the branch, not the tag (which points at main)"
        );
        // And a survivor is still recognised as being on the branch.
        std::fs::write(f.worktree().join("scratch.txt"), "not committed").unwrap();
        f.archive().await;
        assert!(f.worktree().exists());
        let back = f.restore().await.unwrap();
        assert!(back.adopted);
        // A branch that only shares the prefix is not the branch.
        f.archive_forced().await;
        git_in(
            f.repo_dir.path(),
            &["branch", "-m", "factory/worker", "factory/worker/x"],
        )
        .await;
        assert_eq!(
            f.restore().await.unwrap_err(),
            RestoreError::Lost("its branch `factory/worker` no longer exists".into())
        );
    }

    #[tokio::test]
    async fn a_deleted_branch_is_lost_and_the_row_stays_archived() {
        let f = fx().await;
        f.archive().await;
        git_in(f.repo_dir.path(), &["branch", "-D", "factory/worker"]).await;
        let err = f.restore().await.unwrap_err();
        assert_eq!(
            err,
            RestoreError::Lost("its branch `factory/worker` no longer exists".into())
        );
        assert_eq!(f.row().status, WorkspaceStatus::Archived);
        assert!(!f.worktree().exists());
    }
}
