//! Tests that drive the server through its public `dispatch` /
//! `handle_request` entrypoints, the same path a WSS client takes.

use std::path::Path;
use std::sync::Arc;

use claudette::db::Database;
use claudette::model::Repository;
use claudette::plugin_runtime::PluginRegistry;
use claudette_server::handler::{dispatch, handle_request};
use claudette_server::ws::ServerState;
use serde_json::json;

struct Fixture {
    _repo_dir: tempfile::TempDir,
    _state_dir: tempfile::TempDir,
    state: Arc<ServerState>,
    repo: Repository,
}

async fn setup() -> Fixture {
    let repo_dir = tempfile::tempdir().unwrap();
    let repo_path = repo_dir.path();
    run_git(repo_path, &["init", "-b", "main"]).await;
    run_git(repo_path, &["config", "user.email", "test@test.com"]).await;
    run_git(repo_path, &["config", "user.name", "Test"]).await;
    run_git(repo_path, &["config", "commit.gpgsign", "false"]).await;
    std::fs::write(repo_path.join("README.md"), "# test").unwrap();
    run_git(repo_path, &["add", "-A"]).await;
    run_git(repo_path, &["commit", "-m", "initial"]).await;

    let state_dir = tempfile::tempdir().unwrap();
    let db_path = state_dir.path().join("test.db");
    let worktree_base = state_dir.path().join("workspaces");
    std::fs::create_dir_all(&worktree_base).unwrap();

    let db = Database::open(&db_path).unwrap();
    let repo = Repository {
        id: uuid::Uuid::new_v4().to_string(),
        name: "test".to_string(),
        path: repo_path.to_string_lossy().to_string(),
        path_slug: "test".to_string(),
        icon: None,
        created_at: "0".to_string(),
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
    drop(db);

    let plugins = PluginRegistry::discover(state_dir.path());
    let state = Arc::new(ServerState::new_with_plugins(
        db_path,
        worktree_base,
        plugins,
    ));
    Fixture {
        _repo_dir: repo_dir,
        _state_dir: state_dir,
        state,
        repo,
    }
}

async fn run_git(cwd: &Path, args: &[&str]) {
    let status = claudette::process::command("git")
        .args(args)
        .current_dir(cwd)
        .status()
        .await
        .unwrap();
    assert!(status.success(), "git {args:?} failed in {cwd:?}");
}

#[tokio::test]
async fn unknown_method_is_a_json_rpc_error() {
    let f = setup().await;
    let resp = handle_request(&f.state, &json!({"id": 7, "method": "nope", "params": {}})).await;
    assert_eq!(resp["id"], 7);
    assert_eq!(resp["error"]["message"], "Unknown method: nope");
    assert!(resp.get("result").is_none());
}

#[tokio::test]
async fn session_crud_round_trips_through_dispatch() {
    let f = setup().await;
    let created = dispatch(
        &f.state,
        "create_workspace",
        json!({"repository_id": f.repo.id, "name": "remote-ws"}),
    )
    .await
    .unwrap();
    let workspace_id = created["workspace"]["id"].as_str().unwrap().to_string();
    let default_session_id = created["default_session_id"].as_str().unwrap().to_string();

    let sessions = dispatch(
        &f.state,
        "list_chat_sessions",
        json!({"workspace_id": workspace_id}),
    )
    .await
    .unwrap();
    let ids: Vec<&str> = sessions
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec![default_session_id.as_str()]);

    let second = dispatch(
        &f.state,
        "create_chat_session",
        json!({"workspace_id": workspace_id}),
    )
    .await
    .unwrap();
    let second_id = second["id"].as_str().unwrap().to_string();

    dispatch(
        &f.state,
        "rename_chat_session",
        json!({"chat_session_id": second_id, "name": "Renamed"}),
    )
    .await
    .unwrap();
    let fetched = dispatch(
        &f.state,
        "get_chat_session",
        json!({"chat_session_id": second_id}),
    )
    .await
    .unwrap();
    assert_eq!(fetched["name"], "Renamed");

    dispatch(
        &f.state,
        "archive_chat_session",
        json!({"chat_session_id": second_id}),
    )
    .await
    .unwrap();
    let active = dispatch(
        &f.state,
        "list_chat_sessions",
        json!({"workspace_id": workspace_id}),
    )
    .await
    .unwrap();
    assert_eq!(active.as_array().unwrap().len(), 1);

    // Closing the last tab without replacement leaves no sessions.
    let replacement = dispatch(
        &f.state,
        "archive_chat_session",
        json!({"chat_session_id": default_session_id, "autoReplace": false}),
    )
    .await
    .unwrap();
    assert!(replacement.is_null(), "{replacement}");
    let active = dispatch(
        &f.state,
        "list_chat_sessions",
        json!({"workspace_id": workspace_id}),
    )
    .await
    .unwrap();
    assert!(active.as_array().unwrap().is_empty(), "{active}");
}

#[tokio::test]
async fn emitted_events_reach_every_subscriber() {
    let f = setup().await;
    let mut a = f.state.events.subscribe();
    let mut b = f.state.events.subscribe();
    f.state
        .emit(json!({"event": "pty-exit", "payload": {"pty_id": 1}}));
    assert_eq!(a.recv().await.unwrap()["event"], "pty-exit");
    assert_eq!(b.recv().await.unwrap()["payload"]["pty_id"], 1);
}

#[tokio::test]
async fn child_runs_are_listed_and_stopped_redacted_and_scoped_to_their_chat() {
    use claudette::db::NewChildRun;

    let f = setup().await;
    let created = dispatch(
        &f.state,
        "create_workspace",
        json!({"repository_id": f.repo.id, "name": "runs-ws"}),
    )
    .await
    .unwrap();
    let workspace_id = created["workspace"]["id"].as_str().unwrap().to_string();
    let session = created["default_session_id"].as_str().unwrap().to_string();
    let other = dispatch(
        &f.state,
        "create_chat_session",
        json!({"workspace_id": workspace_id}),
    )
    .await
    .unwrap()["id"]
        .as_str()
        .unwrap()
        .to_string();
    Database::open(&f.state.db_path)
        .unwrap()
        .insert_child_run(&NewChildRun {
            id: "r1",
            session_id: &session,
            observer_id: "desktop",
            name: Some("review"),
            command: "/usr/local/bin/claude -p --api-key=s3cret",
            harness: Some("claude"),
            pid: 4242,
            log_path: "/Users/me/data/child-runs/r1.log",
        })
        .unwrap();

    let runs = dispatch(
        &f.state,
        "list_child_runs",
        json!({"chat_session_id": session}),
    )
    .await
    .unwrap();
    assert_eq!(runs[0]["id"], "r1");
    assert_eq!(runs[0]["command"], "claude");
    assert_eq!(runs[0]["name"], "review");
    assert!(runs[0].get("log_path").is_none());
    assert!(!runs.to_string().contains("s3cret"));
    let none = dispatch(
        &f.state,
        "list_child_runs",
        json!({"chat_session_id": other}),
    )
    .await
    .unwrap();
    assert_eq!(none, json!([]));

    let mut events = f.state.events.subscribe();
    // A client controlling another chat can't stop this chat's run.
    let foreign = dispatch(
        &f.state,
        "request_child_run_stop",
        json!({"chat_session_id": other, "id": "r1"}),
    )
    .await;
    assert!(foreign.is_err());
    assert!(events.try_recv().is_err());

    dispatch(
        &f.state,
        "request_child_run_stop",
        json!({"chat_session_id": session, "id": "r1"}),
    )
    .await
    .unwrap();
    let event = events.try_recv().unwrap();
    assert_eq!(event["event"], "child-run-updated");
    assert_eq!(event["payload"]["stop_requested"], true);
    assert_eq!(event["payload"]["command"], "claude");
    assert!(event["payload"].get("log_path").is_none());
    assert!(!event.to_string().contains("s3cret"));
}

#[tokio::test]
async fn subagent_model_and_background_stop_route_through_dispatch() {
    let f = setup().await;
    let created = dispatch(
        &f.state,
        "create_workspace",
        json!({"repository_id": f.repo.id, "name": "remote-agents"}),
    )
    .await
    .unwrap();
    let session = created["default_session_id"].as_str().unwrap().to_string();
    let worktree = created["workspace"]["worktree_path"].as_str().unwrap();
    let agents_dir = Path::new(worktree).join(".claude").join("agents");
    std::fs::create_dir_all(&agents_dir).unwrap();
    std::fs::write(
        agents_dir.join("scout.md"),
        "---\nname: scout\nmodel: haiku\n---\n",
    )
    .unwrap();

    let resolved = dispatch(
        &f.state,
        "resolve_subagent_model",
        json!({
            "chat_session_id": session,
            "subagent_type": "scout",
            "input_model": null,
            "parent_model": "opus",
        }),
    )
    .await
    .unwrap();
    assert_eq!(resolved, json!({"model": "haiku", "source": "definition"}));

    // Stopping a task when no CLI process is active returns a clear error.
    let err = dispatch(
        &f.state,
        "stop_agent_background_task",
        json!({"chat_session_id": session, "task_id": "t1"}),
    )
    .await
    .unwrap_err();
    assert!(err.contains("not running"), "unexpected error: {err}");
}

/// A paired client can set any other app setting, but it cannot approve a
/// repository's bot or add one of the owner's.
#[tokio::test]
async fn a_client_cannot_write_bots_or_their_approvals() {
    let f = setup().await;
    let set = async |key: &str| {
        dispatch(
            &f.state,
            "set_app_setting",
            json!({"key": key, "value": "[]"}),
        )
        .await
    };
    for key in [
        "app_bots".to_string(),
        format!("bot_approval:{}:x", f.repo.id),
    ] {
        assert!(set(&key).await.is_err(), "{key}");
        let stored = dispatch(&f.state, "get_app_setting", json!({"key": key}))
            .await
            .unwrap();
        assert_eq!(stored, json!(null), "{key}");
    }
    set("some_other_setting").await.unwrap();
}
