//! Lifecycle cores against a throwaway git repository and SQLite database
//! (never `~/.claudette`: the worktree base is a tempdir set in the DB).

use std::path::Path;

use claudette::db::Database;
use claudette::model::{Repository, Workspace, WorkspaceStatus};
use claudette::ops::{NoopHooks, WorkspaceChangeKind, workspace as ops_workspace};

use super::*;

async fn git(dir: &Path, args: &[&str]) -> String {
    let out = claudette::process::command("git")
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(dir)
        .output()
        .await
        .unwrap();
    assert!(out.status.success(), "git {args:?} failed in {dir:?}");
    String::from_utf8_lossy(&out.stdout).into_owned()
}

struct Fixture {
    repo_dir: tempfile::TempDir,
    _db_dir: tempfile::TempDir,
    _wt_dir: tempfile::TempDir,
    db_path: std::path::PathBuf,
    repo_id: String,
}

impl Fixture {
    async fn new() -> Self {
        let repo_dir = tempfile::tempdir().unwrap();
        let p = repo_dir.path();
        git(p, &["init", "-b", "main"]).await;
        git(p, &["config", "user.email", "test@test.com"]).await;
        git(p, &["config", "user.name", "Test"]).await;
        std::fs::write(p.join("README.md"), "# test").unwrap();
        git(p, &["add", "-A"]).await;
        git(p, &["commit", "-m", "initial"]).await;

        let db_dir = tempfile::tempdir().unwrap();
        let wt_dir = tempfile::tempdir().unwrap();
        let db_path = db_dir.path().join("claudette.db");
        let db = Database::open(&db_path).unwrap();
        db.set_app_setting("worktree_base_dir", &wt_dir.path().to_string_lossy())
            .unwrap();
        let repo = Repository {
            id: "r1".into(),
            name: "test".into(),
            path: p.to_string_lossy().into_owned(),
            path_slug: "test".into(),
            icon: None,
            created_at: "2026-01-01T00:00:00Z".into(),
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
        Self {
            repo_dir,
            _db_dir: db_dir,
            _wt_dir: wt_dir,
            db_path,
            repo_id: repo.id,
        }
    }

    fn db(&self) -> Database {
        Database::open(&self.db_path).unwrap()
    }

    /// A real workspace: worktree + branch through `ops::workspace::create`.
    async fn workspace(&self, name: &str) -> Workspace {
        let mut db = self.db();
        let base = super::super::data::worktree_base(&db);
        ops_workspace::create(
            &mut db,
            &NoopHooks,
            &base,
            ops_workspace::CreateParams {
                repo_id: &self.repo_id,
                name,
                branch_prefix: "test/",
                input_values: None,
                base_branch_override: None,
                branch_name_override: None,
                code_trust: claudette::model::CodeTrust::Trusted,
            },
        )
        .await
        .unwrap()
        .workspace
    }

    fn row(&self, id: &str) -> Option<Workspace> {
        self.db()
            .list_workspaces()
            .unwrap()
            .into_iter()
            .find(|w| w.id == id)
    }

    async fn has_branch(&self, branch: &str) -> bool {
        !git(self.repo_dir.path(), &["branch", "--list", branch])
            .await
            .trim()
            .is_empty()
    }
}

#[tokio::test]
async fn lifecycle_sleep_and_wake_flip_the_flag_once() {
    let f = Fixture::new().await;
    let ws = f.workspace("sleepy").await;
    let hooks = EguiHooks::default();

    assert_eq!(set_sleeping(&f.db_path, &hooks, &ws.id, true), Ok(true));
    assert!(f.row(&ws.id).unwrap().sleeping);
    // Already asleep: a no-op, no second event.
    assert_eq!(set_sleeping(&f.db_path, &hooks, &ws.id, true), Ok(false));
    assert_eq!(set_sleeping(&f.db_path, &hooks, &ws.id, false), Ok(true));
    assert!(!f.row(&ws.id).unwrap().sleeping);
    // The worktree is untouched by sleep.
    assert!(Path::new(ws.worktree_path.as_deref().unwrap()).is_dir());
    assert_eq!(
        hooks.changes(),
        vec![
            (ws.id.clone(), WorkspaceChangeKind::SleepChanged),
            (ws.id.clone(), WorkspaceChangeKind::SleepChanged),
        ]
    );
    assert!(set_sleeping(&f.db_path, &hooks, "missing", true).is_err());
}

#[tokio::test]
async fn lifecycle_rename_validates_trims_and_persists() {
    let f = Fixture::new().await;
    let ws = f.workspace("first").await;
    let other = f.workspace("second").await;
    let hooks = EguiHooks::default();

    assert!(rename(&f.db_path, &hooks, &ws.id, "has spaces").is_err());
    assert!(rename(&f.db_path, &hooks, &ws.id, &"a".repeat(61)).is_err());
    assert_eq!(
        rename(&f.db_path, &hooks, &ws.id, "  renamed  "),
        Ok("renamed".to_string())
    );
    assert_eq!(f.row(&ws.id).unwrap().name, "renamed");
    assert_eq!(
        rename(&f.db_path, &hooks, &other.id, "renamed"),
        Err("A workspace with this name already exists in this repository".to_string())
    );
    assert_eq!(f.row(&other.id).unwrap().name, "second");
    assert_eq!(
        hooks.changes(),
        vec![(ws.id.clone(), WorkspaceChangeKind::Renamed)]
    );
}

#[tokio::test]
async fn lifecycle_archive_keeps_the_row_and_branch_but_removes_the_worktree() {
    let f = Fixture::new().await;
    let ws = f.workspace("to-archive").await;
    let wt = ws.worktree_path.clone().unwrap();
    let hooks = EguiHooks::default();

    let out = archive(&f.db_path, &hooks, &ws.id).await.unwrap();
    assert_eq!(
        out,
        ArchiveOutcome {
            deleted: false,
            script_failure: None
        }
    );
    let row = f.row(&ws.id).unwrap();
    assert_eq!(row.status, WorkspaceStatus::Archived);
    assert!(row.worktree_path.is_none());
    assert!(!Path::new(&wt).exists(), "clean worktree is removed");
    assert!(
        f.has_branch(&ws.branch_name).await,
        "branch kept for restore"
    );
    assert_eq!(
        hooks.changes(),
        vec![(ws.id.clone(), WorkspaceChangeKind::Archived)]
    );
}

#[tokio::test]
async fn lifecycle_archive_with_delete_branch_setting_removes_the_row() {
    let f = Fixture::new().await;
    let ws = f.workspace("gone").await;
    f.db()
        .set_app_setting("git_delete_branch_on_archive", "true")
        .unwrap();
    let hooks = EguiHooks::default();

    let out = archive(&f.db_path, &hooks, &ws.id).await.unwrap();
    assert!(out.deleted);
    assert!(f.row(&ws.id).is_none());
    assert!(!f.has_branch(&ws.branch_name).await);
    assert_eq!(
        hooks.changes(),
        vec![(ws.id.clone(), WorkspaceChangeKind::Deleted)]
    );
}

#[tokio::test]
async fn lifecycle_delete_commits_first_then_cleans_up_disk() {
    let f = Fixture::new().await;
    let ws = f.workspace("doomed").await;
    let keep = f.workspace("keeper").await;
    let wt = ws.worktree_path.clone().unwrap();
    let hooks = EguiHooks::default();

    let plan = commit_delete(&f.db_path, &hooks, &ws.id)
        .unwrap()
        .expect("row existed");
    // The row is gone before any disk work.
    assert!(f.row(&ws.id).is_none());
    assert!(Path::new(&wt).exists());
    assert_eq!(plan.branch_name, ws.branch_name);

    cleanup_delete(&f.db_path, plan).await;
    assert!(!Path::new(&wt).exists());
    assert!(!f.has_branch(&ws.branch_name).await);
    // The sibling is untouched.
    assert!(f.row(&keep.id).is_some());
    assert!(Path::new(keep.worktree_path.as_deref().unwrap()).is_dir());

    // Deleting again is idempotent and still announces the delete.
    assert!(commit_delete(&f.db_path, &hooks, &ws.id).unwrap().is_none());
    assert_eq!(
        hooks.changes(),
        vec![
            (ws.id.clone(), WorkspaceChangeKind::Deleted),
            (ws.id.clone(), WorkspaceChangeKind::Deleted),
        ]
    );
}

#[tokio::test]
async fn lifecycle_archived_workspace_can_be_deleted() {
    let f = Fixture::new().await;
    let ws = f.workspace("archived-then-deleted").await;
    archive(&f.db_path, &EguiHooks::default(), &ws.id)
        .await
        .unwrap();
    let plan = commit_delete(&f.db_path, &EguiHooks::default(), &ws.id)
        .unwrap()
        .unwrap();
    assert!(plan.worktree_path.is_none());
    cleanup_delete(&f.db_path, plan).await;
    assert!(f.row(&ws.id).is_none());
    assert!(!f.has_branch(&ws.branch_name).await);
}

#[cfg(unix)]
#[tokio::test]
async fn factory_scripts_keep_default_inputs_and_failed_teardown_keeps_the_branch() {
    use crate::backend::factory::live::egui_host;
    let f = Fixture::new().await;
    let db = f.db();
    let (emitter, _events) = Emitter::test_pair();
    let worker = Worker {
        db_path: f.db_path.clone(),
        emitter,
        running: Default::default(),
        runtime: Default::default(),
    };
    db.update_repository_required_inputs(
        &f.repo_id,
        Some(&[claudette::model::RepositoryInputField::String {
            key: "FACTORY_TICKET".into(),
            label: "Ticket".into(),
            default: Some("QA-49".into()),
            required: true,
            description: None,
            placeholder: None,
        }]),
    )
    .unwrap();
    db.update_repository_setup_script(
        &f.repo_id,
        Some(r#"printf '%s' "$FACTORY_TICKET" > setup-output"#),
    )
    .unwrap();
    db.update_repository_archive_script(
        &f.repo_id,
        Some(r#"echo "worker $FACTORY_TICKET"; exit 7"#),
    )
    .unwrap();
    db.update_repository_archive_script_auto_run(&f.repo_id, true)
        .unwrap();
    db.set_app_setting("git_delete_branch_on_archive", "true")
        .unwrap();

    let made = egui_host::create_ws(&worker, &f.repo_id, "script-test", None, None, true, None)
        .await
        .unwrap();
    assert!(!made.setup_failed);
    let ws = made.workspace;
    let wt = Path::new(ws.worktree_path.as_deref().unwrap());
    assert_eq!(
        std::fs::read_to_string(wt.join("setup-output")).unwrap(),
        "QA-49"
    );
    // Remove the test marker so this exercises clean worktree teardown.
    // Archive deliberately keeps a checkout that has uncommitted changes.
    std::fs::remove_file(wt.join("setup-output")).unwrap();
    assert!(git(wt, &["status", "--porcelain"]).await.is_empty());
    egui_host::archive_worker(&worker, &ws.id).await.unwrap();
    let messages = db.list_chat_messages(&ws.id).unwrap();
    assert!(
        messages
            .iter()
            .any(|m| m.content.trim() == "Archive script (settings) failed:\nworker QA-49")
    );
    assert!(!wt.exists());
    assert_eq!(f.row(&ws.id).unwrap().status, WorkspaceStatus::Archived);
    assert!(f.has_branch(&ws.branch_name).await);
}

#[cfg(unix)]
#[tokio::test]
async fn archive_runs_with_required_inputs_and_records_the_result_in_chat() {
    let f = Fixture::new().await;
    let ws = f.workspace("archive-input").await;
    let db = f.db();
    db.set_workspace_input_values(
        &ws.id,
        Some(&std::collections::HashMap::from([(
            "ARCHIVE_CASE_ID".into(),
            "QA-48".into(),
        )])),
    )
    .unwrap();
    db.update_repository_archive_script(
        &f.repo_id,
        Some(r#"echo "$CLAUDETTE_WORKSPACE_NAME / $ARCHIVE_CASE_ID"; test "$ARCHIVE_CASE_ID" = QA-48"#),
    ).unwrap();
    db.update_repository_archive_script_auto_run(&f.repo_id, true)
        .unwrap();
    let out = archive(&f.db_path, &EguiHooks::default(), &ws.id)
        .await
        .unwrap();
    assert_eq!(out.script_failure, None);
    let messages = db.list_chat_messages(&ws.id).unwrap();
    let message = messages
        .last()
        .expect("script result in the workspace's chat");
    assert_eq!(message.role, claudette::model::ChatRole::System);
    assert_eq!(
        message.content.trim(),
        "Archive script (settings) completed:\narchive-input / QA-48"
    );
    assert_eq!(
        db.default_session_id_for_workspace(&ws.id)
            .unwrap()
            .as_ref(),
        Some(&message.chat_session_id)
    );
}

#[tokio::test]
async fn lifecycle_archive_runs_or_skips_the_script_as_chosen() {
    let f = Fixture::new().await;
    let marks = tempfile::tempdir().unwrap();
    let marker = marks.path().join("ran");
    f.db()
        .update_repository_archive_script(
            &f.repo_id,
            Some(&format!("touch '{}'", marker.display())),
        )
        .unwrap();

    // Not auto-run: the CLI path leaves it alone, as does an explicit skip.
    let a = f.workspace("skip-a").await;
    archive(&f.db_path, &EguiHooks::default(), &a.id)
        .await
        .unwrap();
    let b = f.workspace("skip-b").await;
    archive_with(&f.db_path, &EguiHooks::default(), &b.id, ScriptChoice::Skip)
        .await
        .unwrap();
    assert!(!marker.exists(), "the script must not run without consent");

    // "Run & Archive" runs it even though the repository does not auto-run.
    let c = f.workspace("run-c").await;
    let out = archive_with(&f.db_path, &EguiHooks::default(), &c.id, ScriptChoice::Run)
        .await
        .unwrap();
    assert_eq!(out.script_failure, None);
    assert!(marker.exists(), "the consented script ran");
    assert_eq!(f.row(&c.id).unwrap().status, WorkspaceStatus::Archived);
}
