//! Grok Build's ACP handshake. The CLI owns credentials and interactive login.
//! https://docs.grok.com/build/cli/headless-scripting#acp

use serde_json::{Value, json};

use super::{AcpPermissionLevel, AcpRpcId, AcpRpcRequest};

// Grok's "default" is the editing Agent mode. Do not fall back to it for
// read-only or plan sessions, even if a CLI version omits its mode catalog.
pub(super) fn mode(level: AcpPermissionLevel, plan: bool) -> &'static str {
    match (level, plan) {
        (_, true) => "plan",
        (AcpPermissionLevel::Readonly, false) => "ask",
        (AcpPermissionLevel::Standard | AcpPermissionLevel::Full, false) => "default",
    }
}

pub(super) const AUTH_REQUIRED: &str =
    "Grok Build needs a CLI login. Run `grok login` in a terminal, then try again.";

pub(super) fn authenticate(id: i64, init: &Value, has_key: bool) -> Result<AcpRpcRequest, String> {
    let offered = |method: &str| {
        init["authMethods"]
            .as_array()
            .is_some_and(|methods| methods.iter().any(|m| m["id"].as_str() == Some(method)))
    };
    // Unified builds can advertise a configured key even when it came from
    // the CLI's config. Never select an interactive method (e.g. grok.com).
    let method = match init
        .pointer("/_meta/defaultAuthMethodId")
        .and_then(Value::as_str)
    {
        Some(m @ ("xai.api_key" | "cached_token")) if offered(m) => m,
        _ if has_key && offered("xai.api_key") => "xai.api_key",
        _ if offered("cached_token") => "cached_token",
        _ if offered("xai.api_key") => "xai.api_key",
        _ => return Err(AUTH_REQUIRED.to_string()),
    };
    Ok(AcpRpcRequest {
        id: AcpRpcId::Integer(id),
        method: "authenticate".into(),
        params: Some(json!({"methodId": method, "_meta": {"headless": true}})),
    })
}

pub(super) fn key_present(cmd: &tokio::process::Command) -> bool {
    ["XAI_API_KEY", "CURSOR_API_KEY"].iter().any(|name| {
        cmd.as_std()
            .get_envs()
            .find(|(key, _)| *key == std::ffi::OsStr::new(name))
            .map_or_else(
                || std::env::var_os(name).is_some_and(|v| !v.is_empty()),
                |(_, value)| value.is_some_and(|v| !v.is_empty()),
            )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn headless_auth_respects_advertised_methods_and_cli_preference() {
        let mut init =
            json!({"authMethods":[{"id":"cached_token"},{"id":"xai.api_key"},{"id":"grok.com"}]});
        for (key, expected) in [(true, "xai.api_key"), (false, "cached_token")] {
            let req = authenticate(2, &init, key).unwrap();
            assert_eq!(req.id, AcpRpcId::Integer(2));
            assert_eq!(req.method, "authenticate");
            assert_eq!(
                req.params,
                Some(json!({"methodId":expected,"_meta":{"headless":true}}))
            );
        }
        init["_meta"] = json!({"defaultAuthMethodId":"xai.api_key"});
        assert_eq!(
            authenticate(2, &init, false).unwrap().params.unwrap()["methodId"],
            "xai.api_key"
        );
        init["authMethods"] = json!([{"id":"cached_token"}]);
        assert_eq!(
            authenticate(2, &init, true).unwrap().params.unwrap()["methodId"],
            "cached_token"
        );
        init["authMethods"] = json!([{"id":"grok.com"}]);
        assert_eq!(authenticate(2, &init, true).unwrap_err(), AUTH_REQUIRED);
    }

    // Re-enter the test binary as a stdio peer. This runs without a shell,
    // a Grok install, a network connection or an account on all platforms.
    #[test]
    fn grok_stdio_peer() {
        if !std::path::Path::new("grok-test-peer").exists() {
            return;
        }
        use std::io::BufRead;
        // libtest can print the test name without a trailing newline.
        println!();
        let mut input = std::io::stdin().lock().lines();
        let mut exchange = |method: &str, result: Value| {
            let req: Value = serde_json::from_str(&input.next().unwrap().unwrap()).unwrap();
            assert_eq!(req["method"], method);
            if method == "session/prompt" {
                assert_eq!(req["params"]["sessionId"], "chat");
                assert_eq!(req["params"]["prompt"][0]["text"], "hello");
                println!(
                    "{}",
                    json!({"jsonrpc":"2.0","method":"session/update","params":{
                    "sessionId":"chat","update":{"sessionUpdate":"agent_message_chunk",
                    "content":{"type":"text","text":"hello back"}}}})
                );
            }
            println!(
                "{}",
                json!({"jsonrpc":"2.0","id":req["id"],"result":result})
            );
            req["params"].clone()
        };
        exchange(
            "initialize",
            json!({
                "protocolVersion":1, "authMethods":[{"id":"cached_token"}],
                "agentCapabilities":{"sessionCapabilities":{"close":{}}},
                "_meta":{"availableCommands":[{"name":"compact"}]}
            }),
        );
        assert_eq!(
            exchange("authenticate", json!({})),
            json!({"methodId":"cached_token","_meta":{"headless":true}})
        );
        let model = json!({"id":"model","category":"model","type":"select",
            "options":[{"value":"default","name":"Auto"}]});
        exchange(
            "session/new",
            json!({"sessionId":"probe","configOptions":[model]}),
        );
        assert_eq!(exchange("session/close", json!({}))["sessionId"], "probe");
        let new = exchange(
            "session/new",
            json!({"sessionId":"chat","configOptions":[model],
                "modes":{"availableModes":[{"id":"plan"},{"id":"default"},{"id":"ask"}]}}),
        );
        assert_eq!(new["mcpServers"][0]["name"], "claudette");
        assert_eq!(
            exchange(
                "session/set_config_option",
                json!({"configOptions":[model]})
            )["value"],
            "default"
        );
        assert_eq!(exchange("session/set_mode", json!({}))["modeId"], "plan");
        exchange("session/prompt", json!({"stopReason":"end_turn"}));
        assert_eq!(exchange("session/set_mode", json!({}))["modeId"], "ask");
        assert_eq!(exchange("session/set_mode", json!({}))["modeId"], "default");
        let req: Value = serde_json::from_str(&input.next().unwrap().unwrap()).unwrap();
        assert_eq!(req["method"], "session/set_model");
        println!(
            "{}",
            json!({"jsonrpc":"2.0","id":req["id"],"error":{"code":-32602,"message":"model unavailable"}})
        );
        let req: Value = serde_json::from_str(&input.next().unwrap().unwrap()).unwrap();
        assert_eq!(req["method"], "session/close");
        println!("{}", json!({"jsonrpc":"2.0","id":req["id"],"result":{}}));
    }

    #[tokio::test]
    async fn grok_authenticates_before_discovery_and_streams_a_turn() {
        use crate::agent::{
            AcpDialect, AcpSession, AcpSessionOptions, AgentEvent, Delta, InnerStreamEvent,
            StreamEvent,
        };
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("grok-test-peer"), "").unwrap();
        let options = AcpSessionOptions {
            program: Some(std::env::current_exe().unwrap()),
            args: vec![
                "--exact".into(),
                "agent::acp::grok::tests::grok_stdio_peer".into(),
                "--nocapture".into(),
            ],
            dialect: AcpDialect::Grok,
            model: Some("default".into()),
            plan_mode: true,
            mcp_config: Some(
                json!({"mcpServers":{"claudette":{"command":"test-server"}}}).to_string(),
            ),
            ..Default::default()
        };
        let session = AcpSession::start_with_options(dir.path(), "test", options)
            .await
            .unwrap();
        assert_eq!(session.available_commands().await[0].name, "compact");
        let models = session.discover_models(200_000).await.unwrap();
        assert_eq!(models[0].id, "default");
        let mut turn = session.send_turn("hello", &[]).await.unwrap();
        let mut text = String::new();
        loop {
            match tokio::time::timeout(std::time::Duration::from_secs(5), turn.event_rx.recv())
                .await
                .unwrap()
                .unwrap()
            {
                AgentEvent::Stream(StreamEvent::Stream {
                    event:
                        InnerStreamEvent::ContentBlockDelta {
                            delta: Delta::Text { text: chunk },
                            ..
                        },
                }) => text.push_str(&chunk),
                AgentEvent::Stream(StreamEvent::Result { subtype, .. }) => {
                    assert_eq!(subtype, "success");
                    break;
                }
                _ => {}
            }
        }
        assert_eq!(text, "hello back");
        session
            .update_session_config(None, None, AcpPermissionLevel::Readonly, false)
            .await
            .unwrap();
        let level = crate::agent::AcpPermissionLevel::Standard;
        session
            .update_session_config(None, None, level, false)
            .await
            .unwrap();
        let err = session
            .update_session_config(Some("removed"), None, level, false)
            .await
            .unwrap_err();
        assert!(err.contains("model unavailable"));
        session.close_session().await.unwrap();
    }
}
