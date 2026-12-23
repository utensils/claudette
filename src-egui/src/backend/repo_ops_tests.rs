//! Repository cores against throwaway git repositories and SQLite (never
//! `~/.claudette`).

use std::path::Path;

use claudette::db::Database;
use claudette::model::RepositoryInputField;

use super::*;

async fn git(dir: &Path, args: &[&str]) {
    let out = claudette::process::command("git")
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(dir)
        .output()
        .await
        .unwrap();
    assert!(out.status.success(), "git {args:?} failed in {dir:?}");
}

async fn repo_dir() -> tempfile::TempDir {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    git(p, &["init", "-b", "main"]).await;
    git(p, &["config", "user.email", "t@t.t"]).await;
    git(p, &["config", "user.name", "T"]).await;
    std::fs::write(p.join("README.md"), "# t").unwrap();
    git(p, &["add", "-A"]).await;
    git(p, &["commit", "-m", "init"]).await;
    d
}

fn db_path(dir: &tempfile::TempDir) -> std::path::PathBuf {
    let p = dir.path().join("claudette.db");
    Database::open(&p).unwrap();
    p
}

#[test]
fn default_remote_and_branch_resolution() {
    let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
    assert_eq!(resolve_default_remote(&[]), None);
    assert_eq!(
        resolve_default_remote(&s(&["upstream"])).as_deref(),
        Some("upstream")
    );
    assert_eq!(
        resolve_default_remote(&s(&["fork", "origin"])).as_deref(),
        Some("origin")
    );
    assert_eq!(
        resolve_default_remote(&s(&["b", "a"])).as_deref(),
        Some("b")
    );
    assert_eq!(resolve_default_branch(&[], None), None);
    assert_eq!(
        resolve_default_branch(&s(&["origin/dev", "origin/master", "origin/main"]), None)
            .as_deref(),
        Some("origin/main")
    );
    assert_eq!(
        resolve_default_branch(&s(&["up/dev", "up/master"]), Some("up")).as_deref(),
        Some("up/master")
    );
    assert_eq!(
        resolve_default_branch(&s(&["origin/dev", "origin/x"]), None).as_deref(),
        Some("origin/dev")
    );
}

#[test]
fn home_expansion_only_touches_a_leading_tilde() {
    let home = dirs::home_dir().unwrap();
    assert_eq!(expand_home("~"), home);
    assert_eq!(expand_home("~/code/x"), home.join("code/x"));
    assert_eq!(expand_home(" /tmp/x "), PathBuf::from("/tmp/x"));
    assert_eq!(expand_home("~other/x"), PathBuf::from("~other/x"));
}

#[tokio::test]
async fn add_validates_canonicalizes_and_rejects_duplicates() {
    let data = tempfile::tempdir().unwrap();
    let db = db_path(&data);
    let repo = repo_dir().await;

    let not_git = tempfile::tempdir().unwrap();
    assert!(
        add_repository(&db, &not_git.path().to_string_lossy())
            .await
            .is_err()
    );
    assert!(add_repository(&db, "").await.is_err());

    let added = add_repository(&db, &repo.path().to_string_lossy())
        .await
        .unwrap();
    let canon = std::fs::canonicalize(repo.path()).unwrap();
    assert_eq!(added.path, canon.to_string_lossy());
    assert_eq!(
        added.name,
        canon.file_name().unwrap().to_string_lossy().as_ref()
    );
    assert_eq!(added.path_slug, added.name);
    assert!(added.default_remote.is_none(), "no remotes configured");
    assert!(
        Database::open(&db)
            .unwrap()
            .get_repository(&added.id)
            .unwrap()
            .is_some()
    );

    let dup = add_repository(&db, &repo.path().to_string_lossy()).await;
    assert_eq!(dup.unwrap_err(), "This repository is already in Claudette.");
}

#[tokio::test]
async fn project_reopens_with_the_origin_branch_ahead_of_an_alphabetical_mirror() {
    let data = tempfile::tempdir().unwrap();
    let db = db_path(&data);
    let repo = repo_dir().await;
    for remote in ["mirror", "origin"] {
        git(repo.path(), &["remote", "add", remote, "."]).await;
        git(
            repo.path(),
            &["update-ref", &format!("refs/remotes/{remote}/main"), "HEAD"],
        )
        .await;
        git(repo.path(), &["remote", "set-head", remote, "main"]).await;
    }
    let added = add_repository(&db, &repo.path().to_string_lossy())
        .await
        .unwrap();
    let mut choices = claudette::git::list_remote_tracking_branches(&added.path)
        .await
        .unwrap();
    choices.sort();
    assert_eq!(choices, ["mirror/main", "origin/main"]);
    assert_eq!(added.default_remote.as_deref(), Some("origin"));
    assert_eq!(added.base_branch.as_deref(), Some("origin/main"));
    let saved = Database::open(&db)
        .unwrap()
        .get_repository(&added.id)
        .unwrap()
        .unwrap();
    assert_eq!(saved.default_remote, added.default_remote);
    assert_eq!(saved.base_branch, added.base_branch);
}

#[tokio::test]
async fn discover_then_import_existing_worktrees() {
    let data = tempfile::tempdir().unwrap();
    let db = db_path(&data);
    let repo = repo_dir().await;
    let added = add_repository(&db, &repo.path().to_string_lossy())
        .await
        .unwrap();
    let wts = tempfile::tempdir().unwrap();
    let good = wts.path().join("feature-x");
    let bad = wts.path().join("Bad_Name");
    for (dir, branch) in [(&good, "feature-x"), (&bad, "bad-branch")] {
        git(
            repo.path(),
            &["worktree", "add", "-b", branch, &dir.to_string_lossy()],
        )
        .await;
    }
    std::fs::write(good.join("big.bin"), vec![0u8; 4096]).unwrap();

    let found = discover(&db, &added.id).await.unwrap();
    assert_eq!(found.len(), 2, "the main checkout is never offered");
    let x = found.iter().find(|f| f.branch_name == "feature-x").unwrap();
    assert_eq!(x.suggested_name, "feature-x");
    assert!(x.name_valid);
    assert!(x.size_bytes.unwrap() >= 4096);
    assert!(!x.head_sha.is_empty());
    let b = found
        .iter()
        .find(|f| f.branch_name == "bad-branch")
        .unwrap();
    assert!(!b.name_valid);

    // A bad name aborts the whole batch (nothing is inserted).
    let rows = vec![
        WorktreeImport {
            path: x.path.clone(),
            branch_name: x.branch_name.clone(),
            name: x.suggested_name.clone(),
        },
        WorktreeImport {
            path: b.path.clone(),
            branch_name: b.branch_name.clone(),
            name: b.suggested_name.clone(),
        },
    ];
    assert!(import(&db, &added.id, &rows).await.is_err());
    assert_eq!(discover(&db, &added.id).await.unwrap().len(), 2);

    // A path that is not a linked worktree is refused.
    let stray = tempfile::tempdir().unwrap();
    let not_linked = vec![WorktreeImport {
        path: stray.path().to_string_lossy().into_owned(),
        branch_name: "x".into(),
        name: "stray".into(),
    }];
    assert!(import(&db, &added.id, &not_linked).await.is_err());

    let created = import(&db, &added.id, &rows[..1]).await.unwrap();
    assert_eq!(created.len(), 1);
    assert_eq!(created[0].branch_name, "feature-x");
    assert_eq!(created[0].status, WorkspaceStatus::Active);
    // Tracked now: only the other worktree is still offered.
    let again = discover(&db, &added.id).await.unwrap();
    assert_eq!(again.len(), 1);
    assert_eq!(again[0].branch_name, "bad-branch");
}

#[tokio::test]
async fn remove_unregisters_rows_and_worktrees_but_keeps_the_repo_on_disk() {
    let data = tempfile::tempdir().unwrap();
    let db = db_path(&data);
    let repo = repo_dir().await;
    let added = add_repository(&db, &repo.path().to_string_lossy())
        .await
        .unwrap();
    let wts = tempfile::tempdir().unwrap();
    let wt = wts.path().join("ws-one");
    git(
        repo.path(),
        &["worktree", "add", "-b", "ws-one", &wt.to_string_lossy()],
    )
    .await;
    let found = discover(&db, &added.id).await.unwrap();
    let ws = import(
        &db,
        &added.id,
        &[WorktreeImport {
            path: found[0].path.clone(),
            branch_name: "ws-one".into(),
            name: "ws-one".into(),
        }],
    )
    .await
    .unwrap();

    let removed = remove_repository(&db, &added.id).await.unwrap();
    assert_eq!(removed, vec![ws[0].id.clone()]);
    let d = Database::open(&db).unwrap();
    assert!(d.get_repository(&added.id).unwrap().is_none());
    assert!(d.list_workspaces().unwrap().is_empty());
    assert!(!wt.exists(), "the workspace worktree is removed");
    assert!(repo.path().join("README.md").exists(), "the repo stays");
    assert!(remove_repository(&db, &added.id).await.is_err());
}

#[tokio::test]
async fn required_inputs_validate_store_and_clear() {
    let data = tempfile::tempdir().unwrap();
    let db = db_path(&data);
    let repo = repo_dir().await;
    let added = add_repository(&db, &repo.path().to_string_lossy())
        .await
        .unwrap();
    let field = |key: &str| RepositoryInputField::String {
        key: key.into(),
        label: key.into(),
        description: None,
        default: None,
        placeholder: None,
        required: true,
    };
    assert!(save_required_inputs(&db, &added.id, &[field("1BAD")]).is_err());
    assert!(save_required_inputs(&db, &added.id, &[field("A"), field("A")]).is_err());
    let stored = save_required_inputs(&db, &added.id, &[field("API_KEY")]).unwrap();
    assert_eq!(stored, Some(vec![field("API_KEY")]));
    let row = Database::open(&db)
        .unwrap()
        .get_repository(&added.id)
        .unwrap()
        .unwrap();
    assert_eq!(row.required_inputs, Some(vec![field("API_KEY")]));
    assert_eq!(save_required_inputs(&db, &added.id, &[]).unwrap(), None);
    let row = Database::open(&db)
        .unwrap()
        .get_repository(&added.id)
        .unwrap()
        .unwrap();
    assert!(row.required_inputs.is_none());
}

#[test]
fn directory_size_counts_files_but_not_symlinks() {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir(d.path().join("sub")).unwrap();
    std::fs::write(d.path().join("a"), [0u8; 10]).unwrap();
    std::fs::write(d.path().join("sub/b"), [0u8; 5]).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(d.path().join("a"), d.path().join("link")).unwrap();
    assert_eq!(directory_size_bytes(d.path()), 15);
}

#[tokio::test]
async fn relink_keeps_the_original_project_and_rejects_bad_or_duplicate_paths() {
    let dir = tempfile::tempdir().unwrap();
    let dbp = db_path(&dir);
    let original = repo_dir().await;
    let second = repo_dir().await;
    let second_path = second.path().to_str().unwrap();
    let first = add_repository(&dbp, original.path().to_str().unwrap())
        .await
        .unwrap();
    let other = add_repository(&dbp, second_path).await.unwrap();
    let moved = dir.path().join("new location");
    std::fs::rename(original.path(), &moved).unwrap();
    let db = Database::open(&dbp).unwrap();
    db.update_repository_name(&first.id, "My first project")
        .unwrap();
    assert!(
        relink(&dbp, &first.id, dir.path().to_str().unwrap())
            .await
            .is_err()
    );
    assert!(relink(&dbp, &first.id, second_path).await.is_err());
    assert_eq!(
        db.get_repository(&first.id).unwrap().unwrap().path,
        first.path
    );
    let path = relink(&dbp, &first.id, moved.to_str().unwrap())
        .await
        .unwrap();
    assert_eq!(path, moved.canonicalize().unwrap().to_string_lossy());
    let saved = db.get_repository(&first.id).unwrap().unwrap();
    assert_eq!(saved.name, "My first project");
    assert_eq!(saved.path_slug, first.path_slug);
    assert_eq!(saved.path, path);
    assert_eq!(
        db.get_repository(&other.id).unwrap().unwrap().path,
        other.path
    );
    assert_eq!(db.list_repositories().unwrap().len(), 2);
}

#[tokio::test]
async fn purge_rechecks_the_snapshot_and_protects_every_claimed_worktree() {
    use claudette::ops::stray_worktree::purge;
    let data = tempfile::tempdir().unwrap();
    let db = db_path(&data);
    let repo = repo_dir().await;
    let project = add_repository(&db, repo.path().to_str().unwrap())
        .await
        .unwrap();
    let id = &project.id;
    let wts = tempfile::tempdir().unwrap();
    for name in ["keep", "discard"] {
        git(
            repo.path(),
            &[
                "worktree",
                "add",
                "-b",
                name,
                wts.path().join(name).to_str().unwrap(),
            ],
        )
        .await;
    }
    let items = discover(&db, id).await.unwrap();
    let keep = items.iter().find(|f| f.branch_name == "keep").unwrap();
    let drop = items.iter().find(|f| f.branch_name == "discard").unwrap();
    let ws = import(
        &db,
        id,
        &[WorktreeImport {
            path: keep.path.clone(),
            branch_name: "keep".into(),
            name: "keep".into(),
        }],
    )
    .await
    .unwrap();
    assert!(
        purge(&db, id, &project.path, "main", &keep.head_sha)
            .await
            .is_err()
    );
    assert!(
        purge(&db, id, &keep.path, "keep", &keep.head_sha)
            .await
            .is_err()
    );
    Database::open(&db)
        .unwrap()
        .update_workspace_status(&ws[0].id, &WorkspaceStatus::Archived, Some(&keep.path))
        .unwrap();
    assert!(
        purge(&db, id, &keep.path, "keep", &keep.head_sha)
            .await
            .is_err()
    );
    assert!(
        purge(&db, id, &drop.path, "discard", "stale")
            .await
            .is_err()
    );
    assert!(
        purge(&db, id, &drop.path, "switched", &drop.head_sha)
            .await
            .is_err()
    );
    git(repo.path(), &["worktree", "lock", &drop.path]).await;
    assert!(
        purge(&db, id, &drop.path, "discard", &drop.head_sha)
            .await
            .is_err()
    );
    let dir = Path::new(&drop.path);
    assert!(dir.join("README.md").is_file());
    git(repo.path(), &["worktree", "unlock", &drop.path]).await;
    std::fs::write(dir.join("untracked"), "uncommitted fixture").unwrap();
    purge(&db, id, &drop.path, "discard", &drop.head_sha)
        .await
        .unwrap();
    assert!(!dir.exists());
    assert!(repo.path().join("README.md").is_file());
    assert!(Path::new(&keep.path).join("README.md").is_file());
    git(repo.path(), &["show-ref", "--verify", "refs/heads/discard"]).await;
}

#[tokio::test]
async fn initialize_registers_a_main_branch_with_a_real_root_commit() {
    let data = tempfile::tempdir().unwrap();
    let db = db_path(&data);
    let root = tempfile::tempdir().unwrap();
    let parent = root.path().to_str().unwrap();
    let project = initialize(&db, parent, "  Fresh Project ").await.unwrap();
    assert_eq!(project.name, "Fresh Project");
    assert_eq!(project.path_slug, "Fresh Project");
    assert_eq!(project.base_branch.as_deref(), Some("main"));
    let saved = Database::open(&db)
        .unwrap()
        .get_repository(&project.id)
        .unwrap()
        .unwrap();
    assert_eq!(
        saved.base_branch, project.base_branch,
        "new project base persists after restart"
    );
    assert!(saved.default_remote.is_none());
    assert_eq!(
        claudette::git::current_branch(&project.path).await.unwrap(),
        "main"
    );
    assert!(
        !claudette::git::head_commit(&project.path)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(initialize(&db, parent, "Fresh Project").await.is_err());
    assert_eq!(
        Database::open(&db)
            .unwrap()
            .list_repositories()
            .unwrap()
            .len(),
        1
    );
    assert!(initialize(data.path(), parent, "Failed").await.is_err());
    assert!(!root.path().join("Failed").exists());
}

#[tokio::test]
async fn legacy_repositories_get_their_remote_and_base_branch() {
    let data = tempfile::tempdir().unwrap();
    let db = db_path(&data);
    let dir = repo_dir().await;
    git(dir.path(), &["remote", "add", "origin", "."]).await;
    git(
        dir.path(),
        &["update-ref", "refs/remotes/origin/main", "HEAD"],
    )
    .await;
    let mut repo = crate::state::tests_support::repository("legacy");
    repo.path = dir.path().to_string_lossy().into_owned();
    repo.path_valid = true;
    repo.default_remote = None;
    repo.base_branch = None;
    let handle = Database::open(&db).unwrap();
    handle.insert_repository(&repo).unwrap();
    let found = backfill_remotes(&db, vec![repo.clone()]).await;
    let mut state = crate::state::AppState {
        repos: vec![repo],
        ..Default::default()
    };
    state.apply_event(Event::RepoDefaults(found));
    let shown = &state.repos[0];
    assert_eq!(shown.default_remote.as_deref(), Some("origin"));
    assert_eq!(shown.base_branch.as_deref(), Some("origin/main"));
    let again = backfill_remotes(&db, state.repos.clone()).await;
    assert!(again.is_empty(), "nothing left to find");
    let saved = handle.get_repository("legacy").unwrap().unwrap();
    assert_eq!(saved.default_remote.as_deref(), Some("origin"));
    assert_eq!(saved.base_branch.as_deref(), Some("origin/main"));
}

/// The probes start from the repositories as they were read at launch.
#[tokio::test]
async fn a_base_branch_chosen_meanwhile_stays() {
    let data = tempfile::tempdir().unwrap();
    let db = db_path(&data);
    let dir = repo_dir().await;
    git(dir.path(), &["remote", "add", "origin", "."]).await;
    let mut repo = crate::state::tests_support::repository("legacy");
    repo.path = dir.path().to_string_lossy().into_owned();
    repo.path_valid = true;
    repo.default_remote = None;
    repo.base_branch = Some("origin/old".into());
    let handle = Database::open(&db).unwrap();
    handle.insert_repository(&repo).unwrap();
    handle
        .update_repository_base_branch("legacy", Some("origin/new"))
        .unwrap();
    let found = backfill_remotes(&db, vec![repo]).await;
    let saved = handle.get_repository("legacy").unwrap().unwrap();
    assert_eq!(saved.base_branch.as_deref(), Some("origin/new"));
    assert_eq!(saved.default_remote.as_deref(), Some("origin"));
    assert_eq!(found[0].branch, saved.base_branch, "what is stored is told");
}
