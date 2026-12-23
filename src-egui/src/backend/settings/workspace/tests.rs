//! Workspace-settings backend against throwaway SQLite databases and
//! tempdir worktree trees. Nothing here touches `~/.claudette`, runs an env
//! provider, plays a sound or spawns a shell.

use std::collections::HashSet;
use std::path::Path;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

use claudette::db::Database;
use claudette::model::{AgentStatus, Repository, Workspace, WorkspaceStatus};

use super::storage::{self, compute_storage_stats, scan_orphaned_worktrees};
use super::{Cmd, Update, env, sounds};
use crate::backend::settings::SettingsUpdate;
use crate::backend::{Emitter, Event, Worker, agent_runtime};

fn repo(id: &str, path: &str, slug: &str) -> Repository {
    Repository {
        id: id.into(),
        path: path.into(),
        name: format!("Repo {id}"),
        path_slug: slug.into(),
        icon: None,
        created_at: String::new(),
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
    }
}

fn workspace(id: &str, repo_id: &str, path: Option<&Path>, status: WorkspaceStatus) -> Workspace {
    Workspace {
        id: id.into(),
        repository_id: repo_id.into(),
        name: id.into(),
        branch_name: format!("claudette/{id}"),
        worktree_path: path.map(|p| p.to_string_lossy().to_string()),
        status,
        agent_status: AgentStatus::Idle,
        status_line: String::new(),
        created_at: String::new(),
        sort_order: 0,
        input_values: None,
        sleeping: false,
        code_trust: claudette::model::CodeTrust::Trusted,
    }
}

struct Fixture {
    dir: tempfile::TempDir,
    db_path: std::path::PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("claudette.db");
        let db = Database::open(&db_path).unwrap();
        let base = dir.path().join("workspaces");
        std::fs::create_dir_all(&base).unwrap();
        db.set_app_setting("worktree_base_dir", &base.to_string_lossy())
            .unwrap();
        Self { dir, db_path }
    }
    fn db(&self) -> Database {
        Database::open(&self.db_path).unwrap()
    }
    fn base(&self) -> std::path::PathBuf {
        self.dir.path().join("workspaces")
    }
    /// `<base>/<slug>/<name>` with one file of `bytes` bytes.
    fn worktree(&self, slug: &str, name: &str, bytes: usize) -> std::path::PathBuf {
        let p = self.base().join(slug).join(name);
        std::fs::create_dir_all(p.join("src")).unwrap();
        std::fs::write(p.join("src/file.txt"), vec![b'x'; bytes]).unwrap();
        p
    }
}

fn worker(db_path: &Path) -> (Worker, std::sync::mpsc::Receiver<Event>) {
    let (tx, rx) = std::sync::mpsc::channel();
    let w = Worker {
        db_path: db_path.to_path_buf(),
        emitter: Emitter {
            tx,
            ctx: egui::Context::default(),
        },
        running: Arc::new(Mutex::new(Default::default())),
        runtime: Arc::new(agent_runtime::Runtime::default()),
    };
    (w, rx)
}

fn run(w: &Worker, cmd: Cmd) {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
        .block_on(super::dispatch(w, cmd));
}

fn updates(rx: &std::sync::mpsc::Receiver<Event>) -> Vec<Update> {
    rx.try_iter()
        .filter_map(|e| match e {
            Event::Settings(u) => match *u {
                SettingsUpdate::Workspace(u) => Some(u),
                _ => None,
            },
            _ => None,
        })
        .collect()
}

#[test]
fn directory_size_counts_files_and_skips_symlinks() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("a/b")).unwrap();
    std::fs::write(dir.path().join("a/one"), [0u8; 10]).unwrap();
    std::fs::write(dir.path().join("a/b/two"), [0u8; 5]).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(dir.path().join("a/one"), dir.path().join("link")).unwrap();
    assert_eq!(storage::directory_size_bytes(dir.path()), 15);
    assert_eq!(
        storage::directory_size_bytes(&dir.path().join("missing")),
        0
    );
}

#[test]
fn storage_stats_group_by_repo_and_split_active_archived() {
    let f = Fixture::new();
    let db = f.db();
    db.insert_repository(&repo("r1", "/tmp/r1", "one")).unwrap();
    let a = f.worktree("one", "alpha", 100);
    let b = f.worktree("one", "beta", 40);
    db.insert_workspace(&workspace("w1", "r1", Some(&a), WorkspaceStatus::Active))
        .unwrap();
    db.insert_workspace(&workspace("w2", "r1", Some(&b), WorkspaceStatus::Archived))
        .unwrap();
    // A workspace whose repository is gone is skipped.
    db.insert_repository(&repo("gone", "/tmp/gone", "gone"))
        .unwrap();
    db.insert_workspace(&workspace("w3", "gone", None, WorkspaceStatus::Active))
        .unwrap();
    db.delete_repository("gone").unwrap();

    let stats = compute_storage_stats(&db).unwrap();
    assert_eq!(stats.len(), 1);
    let s = &stats[0];
    assert_eq!(s.repository_id, "r1");
    assert_eq!(
        (s.active_bytes, s.archived_bytes, s.total_bytes),
        (100, 40, 140)
    );
    assert_eq!(
        s.workspaces
            .iter()
            .map(|w| w.id.as_str())
            .collect::<Vec<_>>(),
        ["w1", "w2"]
    );
}

#[test]
fn orphan_scan_finds_untracked_dirs_and_infers_repos() {
    let f = Fixture::new();
    let db = f.db();
    db.insert_repository(&repo("r1", "/tmp/r1", "one")).unwrap();
    let tracked = f.worktree("one", "tracked", 1);
    db.insert_workspace(&workspace(
        "w1",
        "r1",
        Some(&tracked),
        WorkspaceStatus::Active,
    ))
    .unwrap();
    let orphan = f.worktree("one", "orphan", 7);
    f.worktree("dead-slug", "lost", 3);
    f.worktree(claudette::git::WORKTREE_TRASH_DIR_NAME, "in-flight", 3);
    std::fs::write(f.base().join("loose-file"), "x").unwrap();

    let mut found = scan_orphaned_worktrees(&db).unwrap();
    found.sort_by(|a, b| a.inferred_repo_slug.cmp(&b.inferred_repo_slug));
    assert_eq!(found.len(), 2, "{found:?}");
    assert_eq!(found[0].inferred_repo_slug, "dead-slug");
    assert_eq!(found[0].inferred_repo_name, None);
    assert_eq!(found[0].size_bytes, 3);
    assert_eq!(found[1].inferred_repo_name.as_deref(), Some("Repo r1"));
    assert_eq!(found[1].path, orphan.to_string_lossy());
}

#[test]
fn detect_orphans_is_empty_for_a_missing_base() {
    let dir = tempfile::tempdir().unwrap();
    assert!(storage::detect_orphaned_dirs(&dir.path().join("nope"), &HashSet::new()).is_empty());
}

#[test]
fn purge_validation_refuses_outside_base_base_itself_and_claimed_paths() {
    let f = Fixture::new();
    let wt = f.worktree("one", "wt", 1);
    let wt_s = wt.to_string_lossy().to_string();
    let other = tempfile::tempdir().unwrap();
    let outside = other.path().to_string_lossy().to_string();
    let base = f.base();
    let err = storage::validate_orphaned_purge_target(&outside, &base, &[]).unwrap_err();
    assert!(err.contains("outside the workspace base"), "{err}");
    assert!(storage::validate_orphaned_purge_target(&base.to_string_lossy(), &base, &[]).is_err());
    let err = storage::validate_orphaned_purge_target(&wt_s, &base, std::slice::from_ref(&wt_s))
        .unwrap_err();
    assert!(err.contains("tracked as a Claudette workspace"), "{err}");
    let err = storage::validate_orphaned_purge_target("./nope", &base, &[]).unwrap_err();
    assert!(err.contains("Could not resolve path"), "{err}");
    assert!(storage::validate_orphaned_purge_target(&wt_s, &base, &[]).is_ok());
}

#[test]
fn bulk_purge_deletes_reports_failures_and_refreshes_stats() {
    let f = Fixture::new();
    let db = f.db();
    db.insert_repository(&repo("r1", "/tmp/r1", "one")).unwrap();
    let tracked = f.worktree("one", "tracked", 1);
    db.insert_workspace(&workspace(
        "w1",
        "r1",
        Some(&tracked),
        WorkspaceStatus::Active,
    ))
    .unwrap();
    let orphan = f.worktree("one", "orphan", 5);
    let (w, rx) = worker(&f.db_path);
    let paths = vec![
        orphan.to_string_lossy().to_string(),
        tracked.to_string_lossy().to_string(),
    ];
    run(
        &w,
        Cmd::PurgeOrphans {
            paths,
            cancel: Arc::new(AtomicBool::new(false)),
        },
    );
    assert!(!orphan.exists());
    assert!(tracked.exists(), "a tracked worktree is never deleted");
    let u = updates(&rx);
    assert!(
        u.iter()
            .any(|u| matches!(u, Update::OrphanPurged(p) if p.ends_with("orphan")))
    );
    let done = u
        .iter()
        .find_map(|u| match u {
            Update::PurgeDone {
                failures,
                skipped,
                total,
            } => Some((failures.clone(), *skipped, *total)),
            _ => None,
        })
        .unwrap();
    assert_eq!(done.0.len(), 1);
    assert_eq!((done.1, done.2), (0, 2));
    assert!(u.iter().any(|u| matches!(u, Update::StorageStats(_))));
}

#[test]
fn cancelled_purge_skips_every_remaining_path() {
    let f = Fixture::new();
    let a = f.worktree("one", "a", 1);
    let (w, rx) = worker(&f.db_path);
    run(
        &w,
        Cmd::PurgeOrphans {
            paths: vec![a.to_string_lossy().to_string()],
            cancel: Arc::new(AtomicBool::new(true)),
        },
    );
    assert!(a.exists());
    assert!(updates(&rx).iter().any(|u| matches!(
        u,
        Update::PurgeDone {
            skipped: 1,
            total: 1,
            ..
        }
    )));
}

#[test]
fn env_provider_toggle_stores_only_the_disabled_case() {
    let f = Fixture::new();
    let db = f.db();
    db.insert_repository(&repo("r1", "/tmp/r1", "one")).unwrap();
    env::set_provider_enabled(&db, "r1", "env-mise", false).unwrap();
    assert_eq!(
        db.get_app_setting("repo:r1:env_provider:env-mise:enabled")
            .unwrap()
            .as_deref(),
        Some("false")
    );
    assert!(env::disabled_set(&db, "r1").contains("env-mise"));
    env::set_provider_enabled(&db, "r1", "env-mise", true).unwrap();
    assert_eq!(
        db.get_app_setting("repo:r1:env_provider:env-mise:enabled")
            .unwrap(),
        None
    );
    assert!(env::disabled_set(&db, "r1").is_empty());
}

#[test]
fn env_repo_overrides_round_trip_as_json_and_clear() {
    let f = Fixture::new();
    let db = f.db();
    env::set_repo_override(&db, "r1", "env-dotenv", "file", Some(".env.local".into())).unwrap();
    env::set_repo_override(&db, "r1", "env-dotenv", "depth", Some(3.into())).unwrap();
    env::set_repo_override(&db, "r2", "env-dotenv", "file", Some("other".into())).unwrap();
    let o = env::repo_overrides(&db, "r1", "env-dotenv");
    assert_eq!(o.len(), 2);
    assert_eq!(o["file"], serde_json::json!(".env.local"));
    assert_eq!(o["depth"], serde_json::json!(3));
    env::set_repo_override(&db, "r1", "env-dotenv", "file", None).unwrap();
    env::set_repo_override(
        &db,
        "r1",
        "env-dotenv",
        "depth",
        Some(serde_json::Value::Null),
    )
    .unwrap();
    assert!(env::repo_overrides(&db, "r1", "env-dotenv").is_empty());
}

#[test]
fn reload_env_needs_a_known_repository() {
    let f = Fixture::new();
    let db = f.db();
    assert!(env::reload_env(&db, "missing").is_err());
    db.insert_repository(&repo("r1", "/tmp/r1", "one")).unwrap();
    assert!(env::reload_env(&db, "r1").is_ok());
}

#[test]
fn shell_env_snapshot_reads_denylist_and_disabled_flag() {
    let f = Fixture::new();
    let db = f.db();
    db.set_app_setting("shell_env:denylist", "AWS_*\n\nSTRIPE_*")
        .unwrap();
    db.set_app_setting("shell_env:disabled", "true").unwrap();
    let s = env::shell_env_snapshot(&db);
    assert_eq!(s.denied_user, ["AWS_*", "STRIPE_*"]);
    assert!(s.disabled);
    assert!(!s.denied_built_in.is_empty());
}

#[test]
fn recipe_templates_save_list_and_delete() {
    let f = Fixture::new();
    let (w, rx) = worker(&f.db_path);
    run(&w, Cmd::DefaultRecipe);
    let recipe = updates(&rx)
        .into_iter()
        .find_map(|u| match u {
            Update::DefaultRecipe(r) => Some(r),
            _ => None,
        })
        .unwrap();
    run(
        &w,
        Cmd::SaveTemplate {
            name: "  Mine ".into(),
            recipe: recipe.clone(),
        },
    );
    run(&w, Cmd::ListTemplates);
    let u = updates(&rx);
    assert!(u.iter().any(|u| matches!(
        u,
        Update::TemplatesChanged { saved: true, result: Ok(list) } if list[0].name == "Mine"
    )));
    assert!(
        u.iter()
            .any(|u| matches!(u, Update::Templates(Ok(list)) if list.len() == 1))
    );
    run(
        &w,
        Cmd::SaveTemplate {
            name: " ".into(),
            recipe,
        },
    );
    run(&w, Cmd::DeleteTemplate("mine".into()));
    run(&w, Cmd::DeleteTemplate("mine".into()));
    let u = updates(&rx);
    let results: Vec<bool> = u
        .iter()
        .filter_map(|u| match u {
            Update::TemplatesChanged { result, .. } => Some(result.is_ok()),
            _ => None,
        })
        .collect();
    assert_eq!(results, [false, true, false], "empty name, delete, missing");
}

#[test]
fn sound_names_and_notification_commands_are_guarded() {
    assert!(sounds::is_safe_sound_name("Glass"));
    assert!(!sounds::is_safe_sound_name("../etc/passwd"));
    assert!(!sounds::is_safe_sound_name("C:evil"));
    assert!(!sounds::is_safe_sound_name("a\\b"));
    assert!(!sounds::is_safe_sound_name(""));
    let list = sounds::list_notification_sounds();
    assert_eq!(&list[..2], ["Default", "None"]);
    let ws = claudette::env::WorkspaceEnv {
        workspace_name: "n".into(),
        workspace_id: "i".into(),
        workspace_path: String::new(),
        root_path: String::new(),
        default_branch: "main".into(),
        branch_name: "b".into(),
        session_vars: Vec::new(),
    };
    assert!(sounds::build_notification_command("   ", &ws).is_none());
    #[cfg(not(windows))]
    assert!(sounds::build_notification_command("done", &ws).is_none());
    assert!(sounds::build_notification_command("say \"done\"", &ws).is_some());
}

#[test]
fn shell_switch_persists_and_changes_the_provider_set() {
    let f = Fixture::new();
    let (w, rx) = worker(&f.db_path);
    for disabled in [true, false] {
        run(&w, Cmd::SetShellEnvDisabled(disabled));
        assert!(matches!(updates(&rx).as_slice(),[Update::ShellEnv(s)] if s.disabled==disabled));
        assert_eq!(
            env::disabled_set(&f.db(), "r").contains("shell-env"),
            disabled
        );
    }
}

#[test]
fn shell_variable_debug_omits_the_value() {
    let var = super::ShellVar {
        name: "EXAMPLE".into(),
        value: "hidden-marker".into(),
    };
    let debug = format!("{var:?}");
    assert!(debug.contains("EXAMPLE"));
    assert!(!debug.contains("hidden-marker"));
}
