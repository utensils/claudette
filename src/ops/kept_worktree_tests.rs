use std::sync::Mutex;

use super::*;
use crate::model::CodeTrust;
use crate::ops::workspace::{
    ArchiveOutput, ArchiveParams, CreateParams, RestoreOutput, RestoreParams, archive, create,
    restore,
};
use crate::ops::{NoopHooks, OpsHooks};

#[derive(Default)]
struct KeptHooks(Mutex<Vec<(String, String, LeftWorktree)>>);

impl OpsHooks for KeptHooks {
    fn worktree_left(&self, id: &str, name: &str, left: &LeftWorktree) {
        let told = (id.to_string(), name.to_string(), left.clone());
        self.0.lock().unwrap().push(told);
    }
}

struct Fx {
    repo_dir: tempfile::TempDir,
    base: tempfile::TempDir,
    db: Database,
    /// The workspace's id and its worktree.
    ws: String,
    dir: PathBuf,
}

async fn git_in(dir: &Path, args: &[&str]) -> String {
    let command = crate::process::command("git")
        .args(args)
        .current_dir(dir)
        .output();
    let out = command.await.unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

impl Fx {
    /// A workspace `feature` on `test/feature` with an edited and an
    /// untracked file.
    async fn dirty() -> Self {
        let repo_dir = tempfile::tempdir().unwrap();
        git_in(repo_dir.path(), &["init", "-b", "main"]).await;
        git_in(repo_dir.path(), &["config", "user.email", "t@example.com"]).await;
        git_in(repo_dir.path(), &["config", "user.name", "Test"]).await;
        git_in(repo_dir.path(), &["config", "commit.gpgsign", "false"]).await;
        std::fs::write(repo_dir.path().join("README.md"), "first\n").unwrap();
        git_in(repo_dir.path(), &["add", "-A"]).await;
        git_in(repo_dir.path(), &["commit", "-m", "initial"]).await;

        let mut db = Database::open_in_memory().unwrap();
        let repo = Repository {
            id: "r1".into(),
            name: "repo".into(),
            path: repo_dir.path().to_string_lossy().into_owned(),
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
        let base = tempfile::tempdir().unwrap();
        let params = CreateParams {
            repo_id: "r1",
            name: "feature",
            branch_prefix: "test/",
            input_values: None,
            base_branch_override: None,
            branch_name_override: None,
            code_trust: CodeTrust::Trusted,
        };
        let created = create(&mut db, &NoopHooks, base.path(), params)
            .await
            .unwrap();
        let dir = PathBuf::from(created.worktree_path);
        std::fs::write(dir.join("README.md"), "edited\n").unwrap();
        std::fs::write(dir.join("notes.txt"), "untracked\n").unwrap();
        Self {
            repo_dir,
            base,
            db,
            ws: created.workspace.id,
            dir,
        }
    }

    async fn archive(&mut self, delete_branch: bool) -> ArchiveOutput {
        self.archive_telling(&NoopHooks, delete_branch).await
    }

    async fn archive_telling(
        &mut self,
        hooks: &dyn OpsHooks,
        delete_branch: bool,
    ) -> ArchiveOutput {
        let params = ArchiveParams {
            workspace_id: &self.ws,
            delete_branch,
        };
        archive(&mut self.db, hooks, params).await.unwrap()
    }

    /// As a build without the record left the row.
    fn forget_record(&self) {
        self.db.set_kept_worktree(&self.ws, None).unwrap();
    }

    async fn try_archive(&mut self, delete_branch: bool) -> Result<ArchiveOutput, OpsError> {
        let params = ArchiveParams {
            workspace_id: &self.ws,
            delete_branch,
        };
        archive(&mut self.db, &NoopHooks, params).await
    }

    /// Commit the changes, so that nothing keeps the worktree.
    async fn commit(&self) {
        git_in(&self.dir, &["add", "-A"]).await;
        git_in(&self.dir, &["commit", "-m", "work"]).await;
    }

    async fn restore(&mut self) -> Result<RestoreOutput, OpsError> {
        let params = RestoreParams {
            workspace_id: &self.ws,
        };
        restore(&mut self.db, &NoopHooks, self.base.path(), params).await
    }

    fn record(&self) -> Option<String> {
        self.db.kept_worktree_records().unwrap().remove(&self.ws)
    }

    fn row(&self) -> Workspace {
        let rows = self.db.list_workspaces().unwrap();
        rows.into_iter().find(|w| w.id == self.ws).unwrap()
    }

    fn assert_changes_intact(&self, dir: &Path) {
        let read = |name| std::fs::read_to_string(dir.join(name)).unwrap();
        assert_eq!(read("README.md"), "edited\n");
        assert_eq!(read("notes.txt"), "untracked\n");
    }

    async fn assert_restores_in(&mut self, dir: &Path) {
        let restored = self.restore().await.unwrap();
        assert_eq!(Path::new(&restored.worktree_path), dir);
        assert_eq!(self.row().status, WorkspaceStatus::Active);
        self.assert_changes_intact(dir);
    }

    async fn paths(&self) -> HashSet<String> {
        let lookups = KeptLookups::load(&self.db, self.base.path()).unwrap();
        lookups.paths().await
    }

    fn dir_string(&self) -> String {
        self.dir.to_string_lossy().into_owned()
    }
}

#[tokio::test]
async fn archive_reports_and_records_the_worktree_it_kept() {
    let mut fx = Fx::dirty().await;
    let hooks = KeptHooks::default();

    let out = fx.archive_telling(&hooks, false).await;

    assert_eq!(out.kept_worktree_path, Some(fx.dir_string()));
    assert_eq!(fx.record(), Some(fx.dir_string()));
    let left = LeftWorktree {
        path: fx.dir_string(),
        why: LeftWhy::UncommittedFiles,
        detail: None,
        restorable: true,
    };
    assert_eq!(out.worktree_left, Some(left.clone()));
    let told = (fx.ws.clone(), "feature".to_string(), left);
    assert_eq!(*hooks.0.lock().unwrap(), [told]);
}

#[tokio::test]
async fn archive_of_a_clean_worktree_keeps_nothing_and_says_nothing() {
    let mut fx = Fx::dirty().await;
    git_in(&fx.dir, &["add", "-A"]).await;
    git_in(&fx.dir, &["commit", "-m", "work"]).await;
    let hooks = KeptHooks::default();

    let out = fx.archive_telling(&hooks, false).await;

    assert_eq!(out.kept_worktree_path, None);
    assert_eq!(fx.record(), None);
    assert!(hooks.0.lock().unwrap().is_empty());
    assert!(!fx.dir.exists());
}

/// The first prompt renames most workspaces; the directory keeps its name.
#[tokio::test]
async fn a_renamed_workspace_is_restored_in_its_first_directory() {
    let mut fx = Fx::dirty().await;
    git_in(&fx.dir, &["branch", "-m", "test/better"]).await;
    fx.db
        .rename_workspace(&fx.ws, "better", "test/better")
        .unwrap();
    fx.archive(false).await;

    let dir = fx.dir.clone();
    fx.assert_restores_in(&dir).await;
    assert_eq!(
        fx.record(),
        None,
        "a restored workspace has no kept worktree"
    );
}

#[tokio::test]
async fn a_worktree_outside_claudettes_directory_is_restored_where_it_is() {
    let mut fx = Fx::dirty().await;
    let elsewhere = tempfile::tempdir().unwrap();
    let moved = elsewhere.path().canonicalize().unwrap().join("mine");
    let (from, to) = (fx.dir_string(), moved.to_string_lossy().into_owned());
    git_in(fx.repo_dir.path(), &["worktree", "move", &from, &to]).await;
    fx.db
        .update_workspace_status(&fx.ws, &WorkspaceStatus::Active, Some(&to))
        .unwrap();
    fx.archive(false).await;

    fx.assert_restores_in(&moved).await;
}

#[tokio::test]
async fn rows_archived_by_an_older_build_are_restored() {
    for renamed in [false, true] {
        let mut fx = Fx::dirty().await;
        if renamed {
            fx.db.update_workspace_name(&fx.ws, "better").unwrap();
        }
        fx.archive(false).await;
        fx.forget_record();

        let dir = fx.dir.clone();
        fx.assert_restores_in(&dir).await;
    }
}

/// Without a record, a worktree the user made for the branch somewhere else
/// is not taken over.
#[tokio::test]
async fn an_older_row_does_not_adopt_a_worktree_the_user_made() {
    let mut fx = Fx::dirty().await;
    let elsewhere = tempfile::tempdir().unwrap();
    let moved = elsewhere.path().canonicalize().unwrap().join("mine");
    let (from, to) = (fx.dir_string(), moved.to_string_lossy().into_owned());
    git_in(fx.repo_dir.path(), &["worktree", "move", &from, &to]).await;
    fx.db
        .update_workspace_status(&fx.ws, &WorkspaceStatus::Archived, None)
        .unwrap();

    let error = fx.restore().await.unwrap_err().to_string();

    assert!(error.contains(&to), "{error}");
    fx.assert_changes_intact(&moved);
    assert!(!fx.dir.exists());
}

#[tokio::test]
async fn a_kept_worktree_on_another_branch_fails_with_the_cause_and_stays() {
    let mut fx = Fx::dirty().await;
    fx.archive(false).await;
    git_in(&fx.dir, &["checkout", "-b", "mine"]).await;

    let error = fx.restore().await.unwrap_err().to_string();

    assert!(
        error.contains("is on `mine`, not `test/feature`"),
        "{error}"
    );
    assert!(error.contains(&fx.dir_string()), "{error}");
    fx.assert_changes_intact(&fx.dir);
    assert_eq!(fx.row().status, WorkspaceStatus::Archived);
    assert_eq!(fx.record(), Some(fx.dir_string()));

    // Put right by hand, it can be restored.
    git_in(&fx.dir, &["checkout", "test/feature"]).await;
    let dir = fx.dir.clone();
    fx.assert_restores_in(&dir).await;
}

#[tokio::test]
async fn a_kept_worktree_another_workspace_uses_now_is_not_adopted() {
    let mut fx = Fx::dirty().await;
    fx.archive(false).await;
    let mut other = fx.row();
    other.id = "w2".into();
    other.name = "imported".into();
    other.status = WorkspaceStatus::Active;
    other.worktree_path = Some(fx.dir_string());
    fx.db.insert_workspace(&other).unwrap();

    let error = fx.restore().await.unwrap_err().to_string();
    assert!(
        error.contains("belongs to the workspace `imported`"),
        "{error}"
    );
}

#[tokio::test]
async fn a_kept_worktree_the_user_deleted_is_made_anew() {
    let mut fx = Fx::dirty().await;
    fx.archive(false).await;
    std::fs::remove_dir_all(&fx.dir).unwrap();

    let restored = fx.restore().await.unwrap();

    let readme = Path::new(&restored.worktree_path).join("README.md");
    assert_eq!(std::fs::read_to_string(readme).unwrap(), "first\n");
}

/// Deleting the row would leave nothing that leads back to the files. The
/// detached case matters: git would let the branch go there.
#[tokio::test]
async fn delete_branch_only_archives_a_workspace_whose_files_were_kept() {
    for detached in [false, true] {
        let mut fx = Fx::dirty().await;
        if detached {
            git_in(&fx.dir, &["checkout", "--detach"]).await;
        }

        let out = fx.archive(true).await;

        assert!(!out.workspace_deleted);
        assert!(!out.branch_deleted);
        assert_eq!(fx.row().status, WorkspaceStatus::Archived);
        let branches = git_in(fx.repo_dir.path(), &["branch", "--list", "test/feature"]).await;
        assert!(branches.contains("test/feature"));
        fx.assert_changes_intact(&fx.dir);
    }
}

/// What the scans for unowned worktrees skip.
#[tokio::test]
async fn kept_worktrees_are_claimed_by_their_archived_workspace() {
    let mut fx = Fx::dirty().await;
    fx.db.update_workspace_name(&fx.ws, "better").unwrap();
    fx.archive(false).await;
    assert!(fx.paths().await.contains(&fx.dir_string()));

    fx.forget_record();
    assert!(fx.paths().await.contains(&fx.dir_string()), "older row");
    let lookups = KeptLookups::load(&fx.db, fx.base.path()).unwrap();
    let found = lookups.find(&fx.ws).await;
    assert_eq!(found.claimed_path(), Some(fx.dir_string()));

    // One that can't be reopened still belongs to the workspace.
    fx.db
        .set_kept_worktree(&fx.ws, Some(&fx.dir_string()))
        .unwrap();
    git_in(&fx.dir, &["checkout", "-b", "mine"]).await;
    assert!(fx.paths().await.contains(&fx.dir_string()), "other branch");

    fx.db.delete_workspace(&fx.ws).unwrap();
    assert!(fx.paths().await.is_empty());
}

/// A retry, or a client with an old list. It would find no worktree and take
/// that for a clean one.
#[tokio::test]
async fn an_archived_workspace_is_not_archived_again() {
    for delete_branch in [false, true] {
        let mut fx = Fx::dirty().await;
        git_in(&fx.dir, &["checkout", "--detach"]).await;
        fx.archive(false).await;

        let error = fx.try_archive(delete_branch).await.unwrap_err().to_string();

        assert!(error.contains("already archived"), "{error}");
        assert_eq!(fx.record(), Some(fx.dir_string()));
        assert_eq!(fx.row().status, WorkspaceStatus::Archived);
        let branches = git_in(fx.repo_dir.path(), &["branch", "--list", "test/feature"]).await;
        assert!(branches.contains("test/feature"));
    }
}

/// A restore that never finished leaves the row active, with no path but
/// with the record.
#[tokio::test]
async fn archiving_after_an_interrupted_restore_keeps_the_files_and_the_record() {
    let mut fx = Fx::dirty().await;
    fx.archive(false).await;
    assert!(fx.db.try_claim_archived_for_restore(&fx.ws).unwrap());
    assert!(fx.paths().await.contains(&fx.dir_string()), "meanwhile");

    let out = fx.archive(true).await;

    assert_eq!(out.kept_worktree_path, Some(fx.dir_string()));
    assert!(!out.workspace_deleted);
    assert_eq!(fx.record(), Some(fx.dir_string()));
    let dir = fx.dir.clone();
    fx.assert_restores_in(&dir).await;
}

/// Nor does it touch a directory another workspace has by now.
#[tokio::test]
async fn archiving_without_a_path_leaves_another_workspaces_worktree() {
    let mut fx = Fx::dirty().await;
    fx.archive(false).await;
    let mut other = fx.row();
    other.id = "w2".into();
    other.name = "imported".into();
    other.status = WorkspaceStatus::Active;
    other.worktree_path = Some(fx.dir_string());
    fx.db.insert_workspace(&other).unwrap();
    fx.commit().await;
    assert!(fx.db.try_claim_archived_for_restore(&fx.ws).unwrap());

    let out = fx.archive(false).await;

    assert_eq!(out.worktree_left, None);
    assert!(fx.dir.join("notes.txt").exists());
}

/// Restore is promised only where it will work.
#[tokio::test]
async fn archive_says_when_the_branch_has_to_be_checked_out_first() {
    let mut fx = Fx::dirty().await;
    git_in(&fx.dir, &["checkout", "--detach"]).await;

    let left = fx.archive(false).await.worktree_left.unwrap();

    assert!(!left.restorable);
    let text = left.describe();
    assert!(text.contains("Check out the workspace's branch"), "{text}");
    assert!(text.contains(".env"), "{text}");
    let error = fx.restore().await.unwrap_err().to_string();
    assert!(error.contains("Check out `test/feature` in it"), "{error}");
}

/// Deleting the workspace must not take the branch a kept worktree needs,
/// though git would let it go while the worktree's HEAD is detached.
#[tokio::test]
async fn a_kept_worktree_needs_its_branch_wherever_its_head_is() {
    let mut fx = Fx::dirty().await;
    git_in(&fx.dir, &["checkout", "--detach"]).await;
    fx.archive(false).await;
    let lookups = KeptLookups::load(&fx.db, fx.base.path()).unwrap();
    assert!(lookups.find(&fx.ws).await.needs_branch());

    std::fs::remove_dir_all(&fx.dir).unwrap();
    assert!(!lookups.find(&fx.ws).await.needs_branch(), "nothing kept");
}

/// What archive itself unregistered but could not delete holds no work,
/// belongs to nobody, and does not stop "delete branch on archive".
#[cfg(unix)]
#[tokio::test]
async fn the_rest_of_a_partial_removal_is_reported_but_not_claimed() {
    use std::os::unix::fs::PermissionsExt;
    for delete_branch in [false, true] {
        let mut fx = Fx::dirty().await;
        let stuck = fx.dir.join("stuck");
        std::fs::create_dir(&stuck).unwrap();
        std::fs::write(stuck.join("busy.dll"), "x").unwrap();
        fx.commit().await;
        let mode = |m| std::fs::set_permissions(&stuck, std::fs::Permissions::from_mode(m));
        mode(0o555).unwrap();
        let hooks = KeptHooks::default();

        let out = fx.archive_telling(&hooks, delete_branch).await;
        if mode(0o755).is_err() {
            return; // root ignores the permissions
        }

        let left = out.worktree_left.unwrap();
        assert_eq!(left.why, LeftWhy::Leftover);
        assert!(!left.restorable);
        assert!(!left.describe().contains("Uncommitted"));
        assert_eq!(hooks.0.lock().unwrap().len(), 1, "the user is told");
        assert_eq!(out.kept_worktree_path, None);
        assert_eq!(out.workspace_deleted, delete_branch);
        assert!(fx.paths().await.is_empty(), "Storage lists it");
        if !delete_branch {
            assert_eq!(fx.record(), None);
            let error = fx.restore().await.unwrap_err().to_string();
            assert!(error.contains("Move or delete it"), "{error}");
        }
    }
}

/// Pruned while its disk was away, say. Git can't tell what is in it, so it
/// stays the workspace's: not offered for deletion, row and branch kept.
#[tokio::test]
async fn a_directory_that_was_unregistered_before_the_archive_is_kept() {
    let mut fx = Fx::dirty().await;
    let away = fx.base.path().join("away");
    std::fs::rename(&fx.dir, &away).unwrap();
    git_in(fx.repo_dir.path(), &["worktree", "prune"]).await;
    std::fs::rename(&away, &fx.dir).unwrap();
    let before = std::fs::read_dir(&fx.dir).unwrap().count();
    assert!(before > 0);

    let out = fx.archive(true).await;

    let left = out.worktree_left.unwrap();
    assert_eq!(left.why, LeftWhy::NotAWorktree);
    assert!(left.describe().contains("may hold work"));
    assert_eq!(out.kept_worktree_path, Some(fx.dir_string()));
    assert!(!out.workspace_deleted);
    assert!(!out.branch_deleted);
    assert_eq!(std::fs::read_dir(&fx.dir).unwrap().count(), before);
    assert!(fx.paths().await.contains(&fx.dir_string()));
    let error = fx.restore().await.unwrap_err().to_string();
    assert!(
        error.contains("not a worktree of this repository"),
        "{error}"
    );
}

/// Without git's list a kept worktree can't be told from an orphan, so none
/// is offered as one.
#[tokio::test]
async fn unreadable_worktrees_are_all_taken_as_kept() {
    let mut fx = Fx::dirty().await;
    fx.db.update_workspace_name(&fx.ws, "better").unwrap();
    fx.archive(false).await;
    fx.forget_record();
    let head = fx.repo_dir.path().join(".git/HEAD");
    std::fs::rename(&head, fx.repo_dir.path().join("HEAD")).unwrap();

    assert!(fx.paths().await.contains(&fx.dir_string()));
    let lookups = KeptLookups::load(&fx.db, fx.base.path()).unwrap();
    assert!(lookups.find(&fx.ws).await.needs_branch());
}

/// The app sends it, the CLI reads it back.
#[test]
fn what_was_left_survives_the_wire() {
    for why in [
        LeftWhy::UncommittedFiles,
        LeftWhy::UnsavedCommits,
        LeftWhy::NestedWorktree,
        LeftWhy::NotRemoved,
        LeftWhy::NotAWorktree,
        LeftWhy::Leftover,
    ] {
        let left = LeftWorktree {
            path: "/wt/a".into(),
            why,
            detail: Some("because".into()),
            restorable: true,
        };
        let sent = serde_json::to_value(&left).unwrap();
        assert_eq!(serde_json::from_value::<LeftWorktree>(sent).unwrap(), left);
        let text = left.describe();
        assert!(text.contains("/wt/a"), "{text}");
        let deletes = !matches!(
            why,
            LeftWhy::NotRemoved | LeftWhy::NotAWorktree | LeftWhy::Leftover
        );
        assert_eq!(text.contains(".env"), deletes, "{text}");
        let reopens = left.is_kept() && why != LeftWhy::NotAWorktree;
        assert_eq!(text.contains("Restore the workspace"), reopens, "{text}");
    }
}
