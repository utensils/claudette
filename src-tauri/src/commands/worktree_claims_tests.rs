use std::path::PathBuf;

use claudette::model::{CodeTrust, WorkspaceStatus};
use claudette::ops::NoopHooks;
use claudette::ops::workspace::{ArchiveParams, CreateParams, archive, create};

use super::*;

/// A repository with an archived workspace whose worktree was kept. The base
/// directory is known by another name than its canonical one.
pub(crate) struct Fx {
    _dir: tempfile::TempDir,
    pub(crate) db_path: PathBuf,
    pub(crate) base: PathBuf,
    repo: Repository,
    pub(crate) kept: String,
}

async fn git_in(dir: &Path, args: &[&str]) {
    let command = claudette::process::command("git")
        .args(["-c", "user.name=T", "-c", "user.email=t@example.com"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(dir)
        .output();
    let out = command.await.unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
}

impl Fx {
    pub(crate) async fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let repo_dir = dir.path().join("repo");
        std::fs::create_dir(&repo_dir).unwrap();
        git_in(&repo_dir, &["init", "-b", "main"]).await;
        git_in(&repo_dir, &["commit", "--allow-empty", "-m", "initial"]).await;

        let real_base = dir.path().join("real");
        std::fs::create_dir(&real_base).unwrap();
        #[cfg(unix)]
        let base = {
            let link = dir.path().join("link");
            std::os::unix::fs::symlink(&real_base, &link).unwrap();
            link
        };
        #[cfg(not(unix))]
        let base = real_base;

        let db_path = dir.path().join("claudette.db");
        let mut db = Database::open(&db_path).unwrap();
        let repo = Repository {
            id: "r1".into(),
            name: "repo".into(),
            path: repo_dir.to_string_lossy().into_owned(),
            path_slug: "repo".into(),
            icon: None,
            created_at: "0".into(),
            setup_script: None,
            custom_instructions: None,
            sort_order: 0,
            branch_rename_preferences: None,
            setup_script_auto_run: false,
            archive_script: None,
            archive_script_auto_run: false,
            base_branch: None,
            default_remote: None,
            required_inputs: None,
            path_valid: true,
        };
        db.insert_repository(&repo).unwrap();
        let params = CreateParams {
            repo_id: "r1",
            name: "feature",
            branch_prefix: "test/",
            input_values: None,
            base_branch_override: None,
            branch_name_override: None,
            code_trust: CodeTrust::Trusted,
        };
        let made = create(&mut db, &NoopHooks, &base, params).await.unwrap();
        std::fs::write(Path::new(&made.worktree_path).join("notes.txt"), "work").unwrap();
        let params = ArchiveParams {
            workspace_id: &made.workspace.id,
            delete_branch: false,
        };
        let out = archive(&mut db, &NoopHooks, params).await.unwrap();
        // On another branch, so that only the path says whose it is.
        let kept = out.kept_worktree_path.unwrap();
        git_in(Path::new(&kept), &["checkout", "-b", "mine"]).await;
        Self {
            _dir: dir,
            db_path,
            base,
            repo,
            kept,
        }
    }

    fn forget_workspace(&self) {
        let db = Database::open(&self.db_path).unwrap();
        for ws in db.list_workspaces().unwrap() {
            assert_eq!(ws.status, WorkspaceStatus::Archived);
            db.delete_workspace(&ws.id).unwrap();
        }
    }

    /// What each command that offers, imports or deletes a worktree says
    /// about the kept one: whether it would take it.
    async fn taken_by(&self) -> [(&'static str, bool); 5] {
        let (db, base, repo) = (&self.db_path, &self.base, &self.repo);
        let import = ImportCheck::load(db, base, repo).await.unwrap();
        // As the scan spells it: through the base directory.
        let listed = base.join("repo/feature").to_string_lossy().into_owned();
        [
            ("scan", !orphans(db, base).await.unwrap().is_empty()),
            ("orphan", check_orphan(db, base, &listed).await.is_ok()),
            (
                "stray",
                check_stray(db, base, repo, &self.kept).await.is_ok(),
            ),
            (
                "discover",
                !unclaimed(db, base, repo).await.unwrap().is_empty(),
            ),
            ("import", import.path(&listed).is_ok()),
        ]
    }
}

#[tokio::test]
async fn a_kept_worktree_is_offered_imported_and_deleted_by_nothing() {
    let fx = Fx::new().await;
    for (what, taken) in fx.taken_by().await {
        assert!(!taken, "{what}");
    }
    // The same calls do take it once no workspace has it.
    fx.forget_workspace();
    for (what, taken) in fx.taken_by().await {
        assert!(taken, "{what}");
    }
}

/// Git can't list the worktrees of a broken repository. Its directories are
/// then not offered as orphans.
#[tokio::test]
async fn nothing_is_an_orphan_while_git_cannot_list_the_worktrees() {
    let fx = Fx::new().await;
    let db = Database::open(&fx.db_path).unwrap();
    let ws = db.list_workspaces().unwrap().remove(0);
    // As an older build left it, after a rename: no path leads there.
    db.set_kept_worktree(&ws.id, None).unwrap();
    db.update_workspace_name(&ws.id, "better").unwrap();
    std::fs::remove_file(Path::new(&fx.repo.path).join(".git/HEAD")).unwrap();

    assert!(orphans(&fx.db_path, &fx.base).await.unwrap().is_empty());
}
