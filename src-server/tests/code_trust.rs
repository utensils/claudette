//! The untrusted-code gate (#1352) as a paired client meets it: allowing a
//! workspace, and a terminal opened in one that is not allowed yet.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use claudette::code_trust::for_workspace_at;
use claudette::db::Database;
use claudette::model::{CodeTrust, Repository};
use claudette::ops::NoopHooks;
use claudette::ops::workspace::{CreateParams, create};
use claudette_server::handler::dispatch;
use claudette_server::ws::ServerState;
use serde_json::json;

async fn run_git(cwd: &Path, args: &[&str]) {
    let status = claudette::process::command("git")
        .args(args)
        .current_dir(cwd)
        .status()
        .await
        .unwrap();
    assert!(status.success(), "git {args:?} failed in {cwd:?}");
}

/// A server holding one untrusted workspace: its state, id and worktree.
async fn server_with_untrusted_workspace(
    root: &tempfile::TempDir,
) -> (Arc<ServerState>, String, PathBuf) {
    let repo_path = root.path().join("repo");
    std::fs::create_dir(&repo_path).unwrap();
    run_git(&repo_path, &["init", "-b", "main"]).await;
    run_git(&repo_path, &["config", "user.email", "test@test.com"]).await;
    run_git(&repo_path, &["config", "user.name", "Test"]).await;
    std::fs::write(repo_path.join("README.md"), "# test").unwrap();
    run_git(&repo_path, &["add", "-A"]).await;
    run_git(&repo_path, &["commit", "-m", "initial"]).await;

    let db_path = root.path().join("test.db");
    let worktree_base = root.path().join("workspaces");
    let mut db = Database::open(&db_path).unwrap();
    db.insert_repository(&Repository {
        id: "r1".into(),
        name: "test".into(),
        path: repo_path.to_string_lossy().into_owned(),
        path_slug: "test".into(),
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
    })
    .unwrap();
    let created = create(
        &mut db,
        &NoopHooks,
        &worktree_base,
        CreateParams {
            repo_id: "r1",
            name: "review",
            branch_prefix: "",
            input_values: None,
            base_branch_override: None,
            branch_name_override: None,
            code_trust: CodeTrust::Untrusted,
        },
    )
    .await
    .unwrap();
    let state = Arc::new(ServerState::new(db_path, worktree_base));
    let worktree = PathBuf::from(created.worktree_path);
    (state, created.workspace.id, worktree)
}

#[tokio::test]
async fn a_paired_client_can_allow_a_workspace() {
    let root = tempfile::tempdir().unwrap();
    let (state, id, _worktree) = server_with_untrusted_workspace(&root).await;
    let mut events = state.events.subscribe();

    let listed = dispatch(&state, "list_workspaces", json!({}))
        .await
        .unwrap();
    assert_eq!(listed[0]["code_trust"], "untrusted");

    let params = json!({ "workspace_id": id });
    let head = dispatch(&state, "workspace_code_head", params.clone())
        .await
        .unwrap();
    let refused = dispatch(&state, "allow_workspace_code", params).await;
    assert!(refused.is_err(), "no commit named");
    assert!(for_workspace_at(&state.db_path, &id).is_untrusted());
    let params = json!({ "workspace_id": id, "head_sha": head["head_sha"] });
    let result = dispatch(&state, "allow_workspace_code", params).await;
    assert_eq!(result.unwrap(), json!({ "changed": true }));
    assert!(for_workspace_at(&state.db_path, &id).is_trusted());

    let event = events.try_recv().unwrap();
    assert_eq!(event["event"], "workspaces-changed");
    assert_eq!(event["payload"]["kind"], "code_trust_changed");
    assert_eq!(event["payload"]["workspace"]["code_trust"], "trusted");

    let missing = json!({ "workspace_id": "nope" });
    let result = dispatch(&state, "allow_workspace_code", missing).await;
    assert!(result.is_err());
}

#[cfg(unix)]
#[tokio::test]
async fn a_server_terminal_in_untrusted_code_gets_the_git_guard() {
    use std::os::unix::fs::PermissionsExt;

    let root = tempfile::tempdir().unwrap();
    let (state, id, worktree) = server_with_untrusted_workspace(&root).await;
    let out = root.path().join("shell-env");
    let shell = root.path().join("shell");
    let script = format!(
        "#!/bin/sh\nenv > '{0}.tmp'\nmv '{0}.tmp' '{0}'\nexec sleep 60\n",
        out.display()
    );
    std::fs::write(&shell, script).unwrap();
    std::fs::set_permissions(&shell, std::fs::Permissions::from_mode(0o755)).unwrap();
    // SAFETY: the other test in this binary does not read SHELL.
    unsafe { std::env::set_var("SHELL", &shell) };

    let params = json!({ "workspace_id": id, "cwd": worktree });
    let pty = dispatch(&state, "spawn_pty", params).await.unwrap();
    for _ in 0..200 {
        if out.exists() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    let env = std::fs::read_to_string(&out).unwrap();
    assert!(env.contains("CLAUDETTE_CODE_UNTRUSTED=1"), "{env}");
    assert!(env.contains("=core.hooksPath"), "{env}");

    // The desktop app can't stop this shell, so it must not replace the files
    // under it.
    let locks = std::fs::read_dir(root.path().join("worktree-locks")).unwrap();
    let lock = locks.map(|e| e.unwrap().path()).next().unwrap();
    let lock = std::fs::File::open(lock).unwrap();
    assert!(lock.try_lock().is_err());
    let params = json!({ "pty_id": pty["pty_id"] });
    dispatch(&state, "close_pty", params).await.unwrap();
    let mut free = false;
    for _ in 0..400 {
        free = lock.try_lock().is_ok();
        if free {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(free, "the closed shell still holds the files");
    lock.unlock().unwrap();

    // The same when the client names another workspace with the directory.
    let mut db = Database::open(&state.db_path).unwrap();
    let base = root.path().join("workspaces");
    let trusted = CreateParams {
        repo_id: "r1",
        name: "other",
        branch_prefix: "",
        input_values: None,
        base_branch_override: None,
        branch_name_override: None,
        code_trust: CodeTrust::Trusted,
    };
    let other = create(&mut db, &NoopHooks, &base, trusted).await.unwrap();
    std::fs::remove_file(&out).unwrap();
    let params = json!({ "workspace_id": other.workspace.id, "cwd": worktree });
    let pty = dispatch(&state, "spawn_pty", params).await.unwrap();
    for _ in 0..200 {
        if out.exists() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    let env = std::fs::read_to_string(&out).unwrap();
    assert!(env.contains("CLAUDETTE_CODE_UNTRUSTED=1"), "{env}");
    assert!(lock.try_lock().is_err());
    let params = json!({ "pty_id": pty["pty_id"] });
    dispatch(&state, "close_pty", params).await.unwrap();
}
