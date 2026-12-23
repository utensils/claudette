//! Backend Test / Refresh against a local fake upstream, the Claude auth
//! parsers and the repository MCP merge, on throwaway databases. Neither
//! the keychain nor a real CLI is touched.

use claudette::agent_backend::{
    AgentBackendApiProtocol, AgentBackendConfig, AgentBackendKind, AgentBackendModel,
};
use claudette::db::{Database, RepositoryMcpServer};
use claudette::mcp::{McpServer, McpSource};
use claudette::model::Repository;
use serde_json::json;

use super::auth::{self, AuthState};
use super::backends;
use super::discovery::{self, apply_discovered_models};
use super::mcp;
use super::net;
use crate::backend::settings::fake_http::{self, serve};

fn no_secret(_: &str) -> bool {
    false
}

fn model(id: &str) -> AgentBackendModel {
    AgentBackendModel {
        id: id.into(),
        label: id.into(),
        context_window_tokens: 1000,
        discovered: false,
    }
}

fn tempdb() -> (tempfile::TempDir, std::path::PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("claudette.db");
    Database::open(&path).unwrap();
    (dir, path)
}

fn ollama_at(base: &str) -> AgentBackendConfig {
    let mut b = AgentBackendConfig::builtin_ollama();
    b.base_url = Some(base.to_string());
    b.manual_models = vec![model("seed")];
    b
}

fn openai_at(base: &str) -> AgentBackendConfig {
    let mut b = AgentBackendConfig::builtin_openai_api();
    b.base_url = Some(base.to_string());
    b
}

// ---------------------------------------------------------------- discovery

#[tokio::test]
async fn ollama_discovery_reads_api_tags() {
    let srv = serve(vec![(
        "GET /api/tags",
        fake_http::json(
            200,
            r#"{"models":[{"model":"llama3:8b"},{"name":"qwen2.5"},{"size":1}]}"#,
        ),
    )])
    .await;
    let b = ollama_at(&srv.base);
    let models = discovery::discover_models(&b, None).await.unwrap();
    let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, ["llama3:8b", "qwen2.5"]);
    assert!(
        models
            .iter()
            .all(|m| m.discovered && m.context_window_tokens == 64_000)
    );
}

#[tokio::test]
async fn openai_compatible_discovery_sends_bearer_and_keeps_reported_context() {
    let srv = serve(vec![(
        "GET /v1/models",
        fake_http::json(
            200,
            r#"{"data":[{"id":"z-chat","context_length":32000},{"id":"text-embed-3"},{"id":"a-chat"},{"id":"a-chat"}]}"#,
        ),
    )])
    .await;
    let b = openai_at(&srv.base);
    let models = discovery::discover_models(&b, Some("sk-test"))
        .await
        .unwrap();
    // Compatible endpoint: embeddings dropped, duplicates collapsed, sorted.
    let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, ["a-chat", "z-chat"]);
    assert_eq!(models[1].context_window_tokens, 32_000);
    assert_eq!(models[0].context_window_tokens, 400_000);
    let seen = srv.seen.lock().unwrap();
    assert_eq!(
        seen[0].header("authorization").as_deref(),
        Some("bearer sk-test")
    );
}

#[tokio::test]
async fn openai_discovery_without_a_key_is_an_error_not_a_request() {
    let srv = serve(vec![]).await;
    let b = openai_at(&srv.base);
    let err = discovery::discover_models(&b, None).await.unwrap_err();
    assert!(err.contains("requires an API key"), "{err}");
    assert!(srv.seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn custom_anthropic_discovery_injects_api_key_headers() {
    let srv = serve(vec![(
        "GET /v1/models",
        fake_http::json(200, r#"{"data":[{"id":"claude-gw"}]}"#),
    )])
    .await;
    let mut b = AgentBackendConfig::builtin_openai_api();
    b.kind = AgentBackendKind::CustomAnthropic;
    b.base_url = Some(format!("{}/", srv.base));
    let models = discovery::discover_models(&b, Some("gw-key"))
        .await
        .unwrap();
    assert_eq!(models[0].id, "claude-gw");
    let seen = srv.seen.lock().unwrap();
    assert_eq!(seen[0].line, "GET /v1/models");
    assert_eq!(seen[0].header("x-api-key").as_deref(), Some("gw-key"));
    assert_eq!(
        seen[0].header("anthropic-version").as_deref(),
        Some("2023-06-01")
    );
}

#[tokio::test]
async fn http_errors_surface_with_the_provider_name() {
    let srv = serve(vec![("GET /api/tags", fake_http::json(500, "{}"))]).await;
    let err = discovery::discover_models(&ollama_at(&srv.base), None)
        .await
        .unwrap_err();
    assert!(err.starts_with("Ollama model discovery failed"), "{err}");
}

#[tokio::test]
async fn openai_test_reports_the_model_count() {
    let srv = serve(vec![(
        "GET /v1/models",
        fake_http::json(200, r#"{"data":[{"id":"m1"},{"id":"m2"}]}"#),
    )])
    .await;
    let st = discovery::test_connectivity(&openai_at(&srv.base), Some("k"))
        .await
        .unwrap();
    assert!(st.ok);
    assert_eq!(st.message, "API key works. Found 2 model(s).");
    let anthropic = AgentBackendConfig::builtin_anthropic();
    let st = discovery::test_connectivity(&anthropic, None)
        .await
        .unwrap();
    assert_eq!(st.message, "Using Claude Code's default authentication");
}

#[tokio::test]
async fn protocol_probe_detects_messages_and_rejected_keys() {
    let srv = serve(vec![(
        "POST /v1/messages",
        fake_http::json(
            401,
            r#"{"type":"error","error":{"type":"authentication_error","message":"bad key"}}"#,
        ),
    )])
    .await;
    // The card's Base URL ends in /v1; the probe drops it.
    let mut b = openai_at(&format!("{}/v1", srv.base));
    let rejected = discovery::refresh_detected_api_protocol(&mut b, Some("k")).await;
    assert!(rejected);
    assert_eq!(
        b.detected_api_protocol,
        Some(AgentBackendApiProtocol::AnthropicMessages)
    );
    let seen = srv.seen.lock().unwrap();
    assert_eq!(seen[0].body, "{}");
    assert_eq!(seen[0].header("x-api-key").as_deref(), Some("k"));
}

#[tokio::test]
async fn protocol_probe_falls_back_to_responses_and_skips_openai_itself() {
    let srv = serve(vec![]).await; // 404 for /v1/messages
    let mut b = openai_at(&srv.base);
    assert!(!discovery::refresh_detected_api_protocol(&mut b, Some("k")).await);
    assert_eq!(
        b.detected_api_protocol,
        Some(AgentBackendApiProtocol::OpenAiResponses)
    );
    let mut official = AgentBackendConfig::builtin_openai_api();
    official.detected_api_protocol = Some(AgentBackendApiProtocol::AnthropicMessages);
    assert!(!discovery::refresh_detected_api_protocol(&mut official, Some("k")).await);
    assert_eq!(official.detected_api_protocol, None);
}

#[test]
fn protocol_reply_classifiers() {
    assert!(discovery::is_anthropic_messages_reply(
        400,
        r#"{"type":"error"}"#
    ));
    assert!(!discovery::is_anthropic_messages_reply(
        404,
        r#"{"type":"error"}"#
    ));
    assert!(!discovery::is_anthropic_messages_reply(
        400,
        r#"{"error":{}}"#
    ));
    assert!(discovery::probe_rejected_key(
        403,
        r#"{"type":"error","error":{"type":"permission_error"}}"#
    ));
    assert!(!discovery::probe_rejected_key(
        400,
        r#"{"type":"error","error":{"type":"authentication_error"}}"#
    ));
    assert_eq!(
        discovery::anthropic_base_root("https://x.io/v1/ "),
        "https://x.io"
    );
    assert_eq!(
        discovery::openai_api_url("https://x.io/v1", "models"),
        "https://x.io/v1/models"
    );
    assert_eq!(
        discovery::openai_api_url("https://x.io/", "/models"),
        "https://x.io/v1/models"
    );
}

#[test]
fn official_openai_keeps_text_families_only() {
    let models = [
        "gpt-5",
        "o3-mini",
        "whisper-1",
        "dall-e-3",
        "gpt-4o-realtime",
        "codex-mini",
        "llama",
    ]
    .map(model)
    .to_vec();
    let kept = discovery::filter_openai_models(models, true);
    let ids: Vec<&str> = kept.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, ["codex-mini", "gpt-5", "o3-mini"]);
}

#[test]
fn applying_discovered_models_matches_the_desktop_rules() {
    // Ollama: discovery replaces the seeded manual list; the default
    // moves to the first model not hidden.
    let mut b = AgentBackendConfig::builtin_ollama();
    b.manual_models = vec![model("seed")];
    b.default_model = Some("gone".into());
    b.hidden_models = vec!["a".into()];
    apply_discovered_models(&mut b, vec![model("a"), model("b")]);
    assert!(b.manual_models.is_empty());
    assert_eq!(b.default_model.as_deref(), Some("b"));
    // OpenAI: custom ids survive unless the endpoint now reports them.
    let mut o = AgentBackendConfig::builtin_openai_api();
    o.manual_models = vec![model("custom"), model("m1")];
    o.default_model = Some("custom".into());
    apply_discovered_models(&mut o, vec![model("m1")]);
    let manual: Vec<&str> = o.manual_models.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(manual, ["custom"]);
    assert_eq!(o.default_model.as_deref(), Some("custom"));
    // An empty result keeps everything.
    let mut e = AgentBackendConfig::builtin_ollama();
    e.manual_models = vec![model("seed")];
    apply_discovered_models(&mut e, Vec::new());
    assert_eq!(e.manual_models.len(), 1);
}

#[test]
fn codex_debug_catalog_lists_visible_models() {
    let v = json!({"models":[
        {"slug":"gpt-5-codex","display_name":"GPT-5 Codex","visibility":"list","context_window":400000},
        {"slug":"hidden","visibility":"hide"},
        {"slug":"plain","visibility":"list"}
    ]});
    let m = discovery::codex_models_from_debug_catalog(&v).unwrap();
    assert_eq!(m.len(), 2);
    assert_eq!(m[0].label, "GPT-5 Codex");
    assert_eq!(m[1].context_window_tokens, 272_000);
    assert!(discovery::codex_models_from_debug_catalog(&json!({})).is_err());
}

// ------------------------------------------------- Refresh / Test end to end

#[tokio::test]
async fn refresh_persists_discovered_models() {
    let (_d, path) = tempdb();
    let srv = serve(vec![(
        "GET /api/tags",
        fake_http::json(200, r#"{"models":[{"model":"m-a"},{"model":"m-b"}]}"#),
    )])
    .await;
    {
        let db = Database::open(&path).unwrap();
        backends::save(&db, ollama_at(&srv.base), &no_secret).unwrap();
    }
    let list = net::refresh(&path, "ollama", None, no_secret)
        .await
        .unwrap();
    let o = list.iter().find(|b| b.id == "ollama").unwrap();
    let ids: Vec<&str> = o.discovered_models.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, ["m-a", "m-b"]);
    assert!(o.manual_models.is_empty());
    // Persisted: a fresh load sees the same list.
    let db = Database::open(&path).unwrap();
    let again = backends::load(&db, &no_secret).unwrap().backends;
    let o2 = again.iter().find(|b| b.id == "ollama").unwrap();
    assert_eq!(o2.discovered_models.len(), 2);
    assert_eq!(o2.default_model.as_deref(), Some("m-a"));
}

#[tokio::test]
async fn test_flags_a_refused_key_even_when_models_list() {
    let (_d, path) = tempdb();
    let srv = serve(vec![
        (
            "GET /v1/models",
            fake_http::json(200, r#"{"data":[{"id":"chat-1"}]}"#),
        ),
        (
            "POST /v1/messages",
            fake_http::json(
                401,
                r#"{"type":"error","error":{"type":"authentication_error"}}"#,
            ),
        ),
    ])
    .await;
    {
        let db = Database::open(&path).unwrap();
        backends::save(&db, openai_at(&srv.base), &no_secret).unwrap();
    }
    let (status, list) = net::test(&path, "openai-api", Some("wrong"), no_secret)
        .await
        .unwrap();
    assert!(!status.ok);
    assert!(
        status.message.contains("rejected the API key"),
        "{}",
        status.message
    );
    let b = list
        .unwrap()
        .into_iter()
        .find(|b| b.id == "openai-api")
        .unwrap();
    assert_eq!(b.discovered_models[0].id, "chat-1");
    assert_eq!(
        b.detected_api_protocol,
        Some(AgentBackendApiProtocol::AnthropicMessages)
    );
}

#[tokio::test]
async fn test_and_refresh_reject_unknown_and_gated_backends() {
    let (_d, path) = tempdb();
    let err = net::refresh(&path, "nope", None, no_secret)
        .await
        .unwrap_err();
    assert!(err.contains("Unknown backend"));
    {
        let db = Database::open(&path).unwrap();
        db.set_app_setting("antigravity_enabled", "false").unwrap();
    }
    let err = net::test(&path, "antigravity", None, no_secret).await;
    // Gated off: either filtered from the list or refused by the gate.
    assert!(err.is_err());
}

// ------------------------------------------------------------- Claude auth

#[test]
fn auth_status_json_and_failure_text() {
    let s =
        auth::parse_auth_status(r#"{"loggedIn":true,"authMethod":"oauth","email":"a@b"}"#).unwrap();
    assert_eq!(s.state, AuthState::SignedIn);
    assert_eq!(s.auth_method.as_deref(), Some("oauth"));
    assert_eq!(s.email.as_deref(), Some("a@b"));
    let out = auth::status_from_failed_output("", "Not logged in. Run claude auth login");
    assert_eq!(out.state, AuthState::SignedOut);
    let odd = auth::status_from_failed_output("", "segfault");
    assert_eq!(odd.state, AuthState::Unknown);
    assert_eq!(odd.message.as_deref(), Some("segfault"));
    // A failed exit that still printed JSON trusts the JSON.
    let j = auth::status_from_failed_output(r#"{"loggedIn":false}"#, "x");
    assert_eq!(j.state, AuthState::SignedOut);
    assert!(j.message.is_none());
}

#[test]
fn auth_validation_and_url_helpers() {
    assert!(auth::looks_like_auth_failure("API Error: 401 nope"));
    assert!(auth::looks_like_auth_failure("Token refresh failed"));
    assert!(!auth::looks_like_auth_failure("rate limited"));
    assert!(auth::validation_reached_model(
        br#"{"subtype":"error_max_budget_usd"}"#
    ));
    assert!(!auth::validation_reached_model(b"{}"));
    assert_eq!(
        auth::find_auth_url("Open https://claude.ai/oauth?x=1 to continue").as_deref(),
        Some("https://claude.ai/oauth?x=1")
    );
    assert_eq!(auth::find_auth_url("no link"), None);
    assert_eq!(
        auth::clean_error("Error: Invalid token · Please run /login"),
        "Invalid token"
    );
    assert_eq!(auth::clean_error("ENV_AUTH: boom"), "boom");
    // Multi-byte text right after a prefix must not split a character.
    assert_eq!(auth::clean_error("Error: Exp · please run /login"), "Exp");
    assert_eq!(auth::clean_error("Ünïcode · fine"), "Ünïcode · fine");
}

#[tokio::test]
async fn auth_code_without_a_flow_is_refused() {
    assert!(auth::submit_code("  ").await.is_err());
    let err = auth::submit_code("abc").await.unwrap_err();
    assert!(err.contains("No Claude Code sign-in flow"), "{err}");
    auth::cancel(); // a no-op without a flow
}

// --------------------------------------------------------------------- MCP

fn row(name: &str, enabled: bool, source: &str) -> RepositoryMcpServer {
    RepositoryMcpServer {
        id: format!("id-{name}"),
        repository_id: "r1".into(),
        name: name.into(),
        config_json: r#"{"command":"npx","args":["-y","srv"]}"#.into(),
        source: source.into(),
        created_at: String::new(),
        enabled,
    }
}

fn server(name: &str) -> McpServer {
    McpServer {
        name: name.into(),
        config: json!({"url": "http://localhost:9/sse"}),
        source: McpSource::ProjectMcpJson,
    }
}

#[test]
fn mcp_candidates_keep_saved_servers_no_longer_detected() {
    let c = mcp::candidates(
        vec![server("a")],
        &[
            row("a", true, "project_mcp_json"),
            row("old", false, "user_project_config"),
        ],
    );
    let names: Vec<&str> = c.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["a", "old"]);
    assert_eq!(c[1].source, McpSource::UserProjectConfig);
    assert_eq!(c[1].config["command"], "npx");
}

#[test]
fn mcp_merge_preserves_ids_and_toggles() {
    let rows = mcp::merge_detected(
        "r1",
        vec![server("kept"), server("new-off"), server("new-on")],
        &[
            row("kept", false, "project_mcp_json"),
            row("dropped", true, "x"),
        ],
        &["new-off".to_string()],
    );
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].id, "id-kept");
    assert!(!rows[0].enabled);
    assert!(!rows[1].enabled);
    assert!(rows[2].enabled);
    assert_eq!(rows[2].source, "project_mcp_json");
}

#[test]
fn mcp_save_replaces_the_selection() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("c.db")).unwrap();
    db.insert_repository(&Repository {
        id: "r1".into(),
        name: "repo".into(),
        path: dir.path().to_string_lossy().into_owned(),
        path_slug: "repo".into(),
        icon: None,
        created_at: "2026-12-19T00:00:00Z".into(),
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
    mcp::save(&db, "r1", vec![server("one"), server("two")]).unwrap();
    let saved = db.list_repository_mcp_servers("r1").unwrap();
    assert_eq!(saved.len(), 2);
    assert!(
        saved
            .iter()
            .all(|s| s.enabled && s.source == "project_mcp_json")
    );
    mcp::save(&db, "r1", vec![server("two")]).unwrap();
    assert_eq!(db.list_repository_mcp_servers("r1").unwrap().len(), 1);
    assert!(mcp::detect(&db, "missing").is_err());
}

#[tokio::test]
async fn mcp_validate_marks_reachable_and_missing_servers() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let mut up = row("up", true, "project_mcp_json");
    up.config_json = format!(r#"{{"url":"http://127.0.0.1:{port}/mcp"}}"#);
    let mut missing = row("missing", true, "project_mcp_json");
    missing.config_json = r#"{"command":"definitely-not-a-real-mcp-binary-xyz"}"#.into();
    let off = row("off", false, "project_mcp_json");
    let snap = mcp::validate("repo-validate", &[up, missing, off]).await;
    let state = |n: &str| snap.servers.iter().find(|s| s.name == n).unwrap().state;
    use claudette::mcp_supervisor::McpConnectionState as S;
    assert_eq!(state("up"), S::Connected);
    assert_eq!(state("missing"), S::Failed);
    assert_eq!(state("off"), S::Disabled);
    drop(listener);
}

#[test]
fn mcp_transport_and_summary() {
    assert_eq!(mcp::transport(&json!({"url":"http://h/sse"})), "sse");
    assert_eq!(mcp::transport(&json!({"url":"http://h/mcp"})), "http");
    assert_eq!(mcp::transport(&json!({"command":"x"})), "stdio");
    assert_eq!(mcp::transport(&json!({})), "unknown");
    assert_eq!(
        mcp::summary(&json!({"command":"npx","args":["-y","s"]})),
        "npx -y s"
    );
    assert_eq!(mcp::summary(&json!({"url":"http://h"})), "http://h");
}
#[test]
fn mcp_explicit_removal_survives_reload_and_preserves_other_server_ids() {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("test.db")).unwrap();
    let mut repo = crate::state::tests_support::repository("mcp-remove");
    repo.path = dir.path().to_string_lossy().into();
    db.insert_repository(&repo).unwrap();
    std::fs::write(
        dir.path().join(".mcp.json"),
        r#"{"mcpServers":{"kept":{"command":"not-launched"},"removed":{"command":"not-launched"}}}"#).unwrap();
    let id = &repo.id;
    mcp::save(&db, id, vec![server("kept"), server("removed")]).unwrap();
    let (rows, imported) = mcp::initial_rows(&db, id).unwrap();
    assert!(!imported);
    assert_eq!(rows.len(), 2);
    db.set_mcp_server_enabled(&rows[0].id, false).unwrap();
    mcp::save(&db, id, vec![server("kept")]).unwrap();
    assert!(mcp::toggle(&db, id, &rows[1].id, "removed", true).is_err());
    assert!(mcp::toggle(&db, id, &rows[0].id, "different", true).is_err());
    let (selected, imported) = mcp::initial_rows(&db, id).unwrap();
    assert!(!imported);
    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0].id, rows[0].id);
    assert!(!selected[0].enabled);
    assert!(claudette::mcp::cli_config_from_rows(&selected).is_none());
    mcp::save(&db, id, vec![]).unwrap();
    let (empty, imported) = mcp::initial_rows(&db, id).unwrap();
    assert!(!imported && empty.is_empty());
    assert!(dir.path().join(".mcp.json").is_file());
}

#[tokio::test]
async fn mcp_reconnect_recovers_then_disable_blocks_connection_until_enabled() {
    use claudette::mcp_supervisor::McpConnectionState as State;
    let id = "mcp-reconnect";
    let up = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut item = row("server", true, "project_mcp_json");
    item.config_json = json!({"url":format!("http://{}/mcp",up.local_addr().unwrap())}).to_string();
    let initial = mcp::validate(id, &[item]).await;
    assert_eq!(initial.servers[0].state, State::Connected);
    mcp::set_enabled(id, "server", false).await;
    assert_eq!(
        mcp::snapshot(id).await.unwrap().servers[0].state,
        State::Disabled
    );
    assert!(mcp::reconnect(id, "server").await.is_err());
    mcp::set_enabled(id, "server", true).await;
    assert_eq!(
        mcp::snapshot(id).await.unwrap().servers[0].state,
        State::Pending
    );
    assert_eq!(
        mcp::reconnect(id, "server").await.unwrap().state,
        State::Connected
    );
    drop(up);
    assert_eq!(
        mcp::reconnect(id, "server").await.unwrap().state,
        State::Failed
    );
    assert!(
        mcp::snapshot(id).await.unwrap().servers[0]
            .last_error
            .is_some()
    );
}
