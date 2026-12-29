//! The Changes area (#1185) over a real TLS + WebSocket server, driven by
//! the client transport the phone uses: commits and churn are served, the
//! pull request methods are not (the server has no SCM plugin host), and
//! nothing is served before authentication.

use std::path::Path;
use std::sync::Arc;

use claudette::db::Database;
use claudette::model::Repository;
use claudette::model::capabilities::{self, HostKind, changes};
use claudette::ops::NoopHooks;
use claudette::ops::workspace::{self as ops_workspace, CreateParams};
use claudette::plugin_runtime::PluginRegistry;
use claudette::transport::Transport;
use claudette::transport::ws::WebSocketTransport;
use claudette_server::ws::ServerState;
use claudette_server::{ServerHandle, ServerOptions, StandaloneHost};
use serde_json::{Value, json};

struct Fixture {
    _dirs: Vec<tempfile::TempDir>,
    handle: ServerHandle,
    pairing_token: String,
    workspace_id: String,
}

async fn git(cwd: &Path, args: &[&str]) {
    let status = claudette::process::command("git")
        .args(["-c", "user.name=Test", "-c", "user.email=t@example.test"])
        .args(["-c", "commit.gpgsign=false"])
        .args(args)
        .current_dir(cwd)
        .status()
        .await
        .unwrap();
    assert!(status.success(), "git {args:?} failed in {cwd:?}");
}

/// A repository on `main`, a workspace made the way every host makes one,
/// and one commit on the workspace's branch.
async fn setup() -> Fixture {
    let repo_dir = tempfile::tempdir().unwrap();
    git(repo_dir.path(), &["init", "-q", "-b", "main"]).await;
    std::fs::write(repo_dir.path().join("README.md"), "# test\n").unwrap();
    git(repo_dir.path(), &["add", "-A"]).await;
    git(repo_dir.path(), &["commit", "-q", "-m", "initial"]).await;

    let state_dir = tempfile::tempdir().unwrap();
    let db_path = state_dir.path().join("test.db");
    let worktree_base = state_dir.path().join("workspaces");
    std::fs::create_dir_all(&worktree_base).unwrap();
    let mut db = Database::open(&db_path).unwrap();
    let repo = Repository {
        id: "repo-1".into(),
        name: "test".into(),
        path: repo_dir.path().to_string_lossy().into_owned(),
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
        base_branch: Some("main".into()),
        default_remote: None,
        required_inputs: None,
        path_valid: true,
    };
    db.insert_repository(&repo).unwrap();
    let created = ops_workspace::create(
        &mut db,
        &NoopHooks,
        &worktree_base,
        CreateParams {
            repo_id: &repo.id,
            name: "feature",
            branch_prefix: "test/",
            input_values: None,
            base_branch_override: None,
            branch_name_override: None,
            code_trust: claudette::model::CodeTrust::Trusted,
        },
    )
    .await
    .unwrap();
    drop(db);
    let worktree = Path::new(&created.worktree_path);
    std::fs::write(worktree.join("new.txt"), "a\nb\n").unwrap();
    git(worktree, &["add", "-A"]).await;
    git(worktree, &["commit", "-q", "-m", "add new.txt"]).await;

    let state = Arc::new(ServerState::new_with_plugins(
        db_path,
        worktree_base,
        PluginRegistry::discover(state_dir.path()),
    ));
    let config_dir = tempfile::tempdir().unwrap();
    let handle = claudette_server::start(
        ServerOptions {
            port: 0,
            bind: "127.0.0.1".into(),
            name: Some("test-server".into()),
            no_mdns: true,
            config_path: Some(config_dir.path().join("server.toml")),
            tls_dir: Some(config_dir.path().to_path_buf()),
        },
        Arc::new(StandaloneHost { state }),
    )
    .await
    .unwrap();
    let pairing_token = handle
        .connection_string()
        .rsplit('/')
        .next()
        .unwrap()
        .to_string();
    Fixture {
        _dirs: vec![repo_dir, state_dir, config_dir],
        handle,
        pairing_token,
        workspace_id: created.workspace.id,
    }
}

async fn connect(f: &Fixture) -> WebSocketTransport {
    WebSocketTransport::connect("127.0.0.1", f.handle.port, None)
        .await
        .unwrap()
        .transport
}

async fn call(t: &WebSocketTransport, method: &str, params: Value) -> Value {
    t.send(json!({"method": method, "params": params}))
        .await
        .unwrap()
}

#[tokio::test]
async fn commits_and_churn_are_served_once_authenticated() {
    let f = setup().await;
    let ws = json!({"workspace_id": f.workspace_id});

    let anonymous = connect(&f).await;
    for method in ["list_workspace_commits", "get_workspace_churn"] {
        let resp = call(&anonymous, method, ws.clone()).await;
        assert!(resp.get("result").is_none(), "{method}: {resp}");
        assert_eq!(resp["error"]["message"], "Must authenticate first");
    }

    let phone = connect(&f).await;
    phone
        .authenticate_pairing(&f.pairing_token, "phone")
        .await
        .unwrap();

    let resp = call(&phone, "list_workspace_commits", ws.clone()).await;
    let commits = &resp["result"]["commits"];
    assert_eq!(commits.as_array().map(Vec::len), Some(1), "{resp}");
    assert_eq!(commits[0]["subject"], "add new.txt");
    assert_eq!(commits[0]["additions"], 2);
    assert_eq!(commits[0]["files_changed"], 1);
    assert_eq!(resp["result"]["truncated"], false);

    let resp = call(
        &phone,
        "get_workspace_churn",
        json!({"workspace_ids": [f.workspace_id]}),
    )
    .await;
    assert_eq!(
        resp["result"],
        json!([{"workspace_id": f.workspace_id, "additions": 0, "deletions": 0, "commits": 0}]),
        "{resp}"
    );
}

/// The server leaves the pull request methods and features out, so a
/// phone hides them rather than calling a stub.
#[tokio::test]
async fn pull_requests_are_neither_advertised_nor_served() {
    let f = setup().await;
    let phone = connect(&f).await;
    phone
        .authenticate_pairing(&f.pairing_token, "phone")
        .await
        .unwrap();

    let features = capabilities::host_features(HostKind::Server);
    assert!(features.contains(&changes::COMMIT_LIST));
    assert!(features.contains(&changes::WORKSPACE_CHURN));
    assert!(!features.contains(&changes::PR_STATUS));
    assert!(!features.contains(&changes::CREATE_PR));
    let desktop = capabilities::host_features(HostKind::Desktop);
    for f in [
        changes::COMMIT_LIST,
        changes::WORKSPACE_CHURN,
        changes::PR_STATUS,
        changes::CREATE_PR,
    ] {
        assert!(desktop.contains(&f), "desktop lacks {f}");
    }

    let params = json!({
        "workspace_id": f.workspace_id,
        "title": "t", "body": "", "base": "main", "draft": false,
    });
    for method in ["get_pr_status", "create_pull_request"] {
        let resp = call(&phone, method, params.clone()).await;
        assert_eq!(
            resp["error"]["message"],
            format!("Unknown method: {method}"),
            "{resp}"
        );
    }
}
