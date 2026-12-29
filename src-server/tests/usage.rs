//! Cost by model (`usage_by_model`, #1240) on the headless server: the
//! summary's `by_model` rows sum to its cost, only a whole-machine Owner
//! gets them, and nothing is served before authentication.
//!
//! Roles and scopes go through `authorize_session_call`, the gate the relay
//! acceptor applies to every call, so removing the summary's role or scope
//! protection fails here as well as in the core declaration tests.

use std::collections::BTreeSet;
use std::sync::Arc;

use claudette::db::Database;
use claudette::model::capabilities::{self, HostKind, usage::USAGE_BY_MODEL};
use claudette::model::{
    AgentStatus, ChatMessage, ChatRole, CostSource, Repository, TurnUsage, Workspace,
    WorkspaceStatus,
};
use claudette::remote_access::scope::Scope;
use claudette::remote_access::{CallerContext, Role};
use claudette::transport::Transport;
use claudette::transport::ws::WebSocketTransport;
use claudette_server::host::{StandaloneHost, authorize_session_call};
use claudette_server::ws::ServerState;
use claudette_server::{RpcHost, ServerOptions};
use serde_json::{Value, json};

struct Fixture {
    _dir: tempfile::TempDir,
    state: Arc<ServerState>,
}

/// One workspace with three costed turns today: two models and one with
/// no per-turn row.
fn setup() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("t.db");
    let db = Database::open(&db_path).unwrap();
    db.insert_repository(&Repository {
        id: "r".into(),
        path: "/tmp/r".into(),
        name: "r".into(),
        path_slug: "r".into(),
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
    })
    .unwrap();
    db.insert_workspace(&Workspace {
        id: "w".into(),
        repository_id: "r".into(),
        name: "w".into(),
        branch_name: "w".into(),
        worktree_path: None,
        status: WorkspaceStatus::Active,
        agent_status: AgentStatus::Idle,
        status_line: String::new(),
        created_at: String::new(),
        sort_order: 0,
        input_values: None,
        sleeping: false,
        code_trust: claudette::model::CodeTrust::Trusted,
    })
    .unwrap();
    let session = db.default_session_id_for_workspace("w").unwrap().unwrap();
    for (id, cost, model) in [
        ("m1", 2.5, Some("claude-opus-5-5")),
        ("m2", 0.5, Some("claude-sonnet-5-5")),
        ("m3", 0.25, None),
    ] {
        db.insert_chat_message(&ChatMessage {
            id: id.into(),
            workspace_id: "w".into(),
            chat_session_id: session.clone(),
            role: ChatRole::Assistant,
            content: String::new(),
            cost_usd: Some(cost),
            duration_ms: None,
            // The schema's default: now.
            created_at: String::new(),
            thinking: None,
            input_tokens: None,
            output_tokens: None,
            cache_read_tokens: None,
            cache_creation_tokens: None,
            scheduled_task_id: None,
            author: None,
        })
        .unwrap();
        if let Some(model) = model {
            db.upsert_turn_usage(&TurnUsage {
                message_id: id.into(),
                chat_session_id: session.clone(),
                workspace_id: "w".into(),
                repository_id: Some("r".into()),
                backend_id: None,
                backend_kind: Some("anthropic".into()),
                harness: Some("claude_code".into()),
                model: Some(model.into()),
                effort: None,
                input_tokens: Some(1),
                output_tokens: Some(1),
                cache_read_tokens: None,
                cache_creation_tokens: None,
                subagent_tokens: None,
                cost_usd: Some(cost),
                cost_source: Some(CostSource::Reported),
                duration_ms: None,
                // As both hosts do: a turn counts in the window its message is in.
                created_at: db.chat_message_created_at(id).unwrap().unwrap(),
            })
            .unwrap();
        }
    }
    let state = Arc::new(ServerState::new(db_path, dir.path().to_path_buf()));
    Fixture { _dir: dir, state }
}

fn caller(role: Role, scope: Scope) -> CallerContext {
    CallerContext::relay_session("s", "phone", role, Arc::new(scope), "dev", "acct")
}

/// `get_usage_summary` as `caller` gets it, through the relay's gate.
async fn summary_as(f: &Fixture, caller: &CallerContext) -> Result<Value, String> {
    let host = StandaloneHost {
        state: Arc::clone(&f.state),
    };
    let call = authorize_session_call(&host, caller, "get_usage_summary", json!({}), &|_| false)
        .await
        .map_err(|e| e.to_string())?;
    host.dispatch(call).await
}

/// Each window's rows sum to its cost; a turn with no model is the `null`
/// row. The server advertises the feature it serves.
#[tokio::test]
async fn a_whole_machine_owner_gets_cost_by_model_summing_to_the_total() {
    assert!(capabilities::host_features(HostKind::Server).contains(&USAGE_BY_MODEL));
    let f = setup();
    let got = summary_as(&f, &caller(Role::Owner, Scope::Machine))
        .await
        .unwrap();
    for range in ["today", "30d"] {
        let r = &got[range];
        let total = r["cost_usd"].as_f64().unwrap();
        let rows = r["by_model"].as_array().unwrap();
        let sum: f64 = rows.iter().map(|m| m["cost_usd"].as_f64().unwrap()).sum();
        assert!((total - 3.25).abs() < 1e-9, "{range}: {r}");
        assert!((sum - total).abs() < 1e-9, "{range}: {r}");
        assert_eq!(
            r["by_model"],
            json!([
                {"model": "claude-opus-5-5", "cost_usd": 2.5},
                {"model": "claude-sonnet-5-5", "cost_usd": 0.5},
                {"model": null, "cost_usd": 0.25},
            ]),
            "{range}"
        );
    }
}

/// Below Owner, or Owner with anything less than the whole machine: refused
/// before the host is asked, so no spend leaves it.
#[tokio::test]
async fn lower_roles_and_scoped_callers_get_no_spend() {
    let f = setup();
    for role in [
        Role::Viewer,
        Role::Collaborator,
        Role::Approver,
        Role::Operator,
    ] {
        let err = summary_as(&f, &caller(role, Scope::Machine))
            .await
            .unwrap_err();
        assert!(!err.contains("cost"), "{role:?}: {err}");
    }
    let granted = Scope::Granted {
        workspaces: BTreeSet::from(["w".to_string()]),
        repositories: BTreeSet::from(["r".to_string()]),
    };
    for scope in [granted, Scope::Nothing] {
        assert!(
            summary_as(&f, &caller(Role::Owner, scope)).await.is_err(),
            "a scoped Owner got the summary"
        );
    }
}

/// An unauthenticated connection gets an error and no numbers.
#[tokio::test]
async fn nothing_before_authentication() {
    let f = setup();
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
        Arc::new(StandaloneHost {
            state: Arc::clone(&f.state),
        }),
    )
    .await
    .unwrap();
    let anonymous = WebSocketTransport::connect("127.0.0.1", handle.port, None)
        .await
        .unwrap()
        .transport;
    let resp = anonymous
        .send(json!({"method": "get_usage_summary", "params": {}}))
        .await
        .unwrap();
    assert!(resp.get("result").is_none(), "{resp}");
    assert_eq!(resp["error"]["message"], "Must authenticate first");
    assert!(!resp.to_string().contains("by_model"), "{resp}");
}
