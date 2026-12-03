//! Which wire protocol the OpenAI API card speaks to its endpoint.
//!
//! The card accepts any base URL, and "OpenAI-compatible" endpoints differ
//! in what they actually implement. Claudette's gateway translates Claude
//! Code's requests to OpenAI's Responses API (`/v1/responses`), which many
//! compatible endpoints do not offer. A good number of them do expose
//! Anthropic's Messages API (`/v1/messages`) for every model they serve —
//! the protocol Claude Code speaks natively, so no gateway and no
//! translation are needed at all.
//!
//! This module detects that, and builds the direct runtime for it.

use std::time::Duration;

use claudette::agent_backend::{
    AgentBackendApiProtocol, AgentBackendConfig, AgentBackendKind, AgentBackendRuntime,
};
use claudette::plugin::load_secure_secret;
use serde_json::Value;

use super::config::SECRET_BUCKET;
use super::discovery::is_official_openai_base;
use super::runtime_dispatch::build_claude_code_direct_runtime;

const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// True when this backend's endpoint can be probed for its protocol: the
/// OpenAI API card pointed somewhere other than OpenAI itself. OpenAI's own
/// API is known to speak Responses, so it is never probed.
pub(super) fn detects_api_protocol(backend: &AgentBackendConfig) -> bool {
    backend.kind == AgentBackendKind::OpenAiApi
        && !is_official_openai_base(backend.base_url.as_deref())
}

/// True when Claude Code should talk to this backend's endpoint directly
/// over Anthropic Messages instead of through the OpenAI gateway.
pub(super) fn uses_anthropic_messages(backend: &AgentBackendConfig) -> bool {
    detects_api_protocol(backend)
        && backend.effective_api_protocol() == AgentBackendApiProtocol::AnthropicMessages
}

/// The value for `ANTHROPIC_BASE_URL`. Claude Code appends `/v1/messages`
/// itself, while the card's Base URL is conventionally entered the OpenAI
/// way, ending in `/v1` — so a trailing `/v1` is dropped.
pub(super) fn anthropic_base_root(base_url: &str) -> String {
    let base = base_url.trim().trim_end_matches('/');
    base.strip_suffix("/v1").unwrap_or(base).to_string()
}

/// Whether a reply to the probe came from an Anthropic Messages route.
///
/// The probe posts an empty JSON object, which a Messages route rejects
/// with Anthropic's error envelope (`{"type":"error",...}`) — a 400 with a
/// valid key, a 401 without. A server that lacks the route answers 404/405,
/// and anything else that is not that envelope (an HTML catch-all page, an
/// OpenAI-shaped error) is not treated as support: the envelope is what
/// Claude Code will have to parse.
pub(super) fn is_anthropic_messages_reply(status: u16, body: &str) -> bool {
    if matches!(status, 404 | 405) {
        return false;
    }
    serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|value| value.get("type").and_then(Value::as_str).map(str::to_owned))
        .is_some_and(|kind| kind == "error" || kind == "message")
}

/// Whether a reply to the probe says the API key itself was refused:
/// Anthropic's envelope carrying an authentication or permission error.
/// Worth knowing because model listing is often public, so a wrong key
/// otherwise passes Test and only fails on the first chat turn.
pub(super) fn probe_rejected_key(status: u16, body: &str) -> bool {
    if !matches!(status, 401 | 403) {
        return false;
    }
    serde_json::from_str::<Value>(body)
        .ok()
        .filter(|value| value.get("type").and_then(Value::as_str) == Some("error"))
        .and_then(|value| {
            value
                .pointer("/error/type")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
        .is_some_and(|kind| kind == "authentication_error" || kind == "permission_error")
}

/// What one probe of an endpoint learned.
struct ProtocolProbe {
    protocol: AgentBackendApiProtocol,
    key_rejected: bool,
}

/// Ask the endpoint which protocol it speaks. `None` means the probe could
/// not be completed (network error, timeout), so nothing was learned and a
/// previous answer should stand.
///
/// The request carries no model and no messages, so it cannot start a
/// generation or be billed.
async fn probe_api_protocol(base_url: &str, secret: &str) -> Option<ProtocolProbe> {
    let client = reqwest::Client::builder()
        .timeout(PROBE_TIMEOUT)
        .build()
        .ok()?;
    let response = client
        .post(format!("{}/v1/messages", anthropic_base_root(base_url)))
        .header("x-api-key", secret)
        .bearer_auth(secret)
        .header("anthropic-version", "2023-06-01")
        .json(&serde_json::json!({}))
        .send()
        .await
        .ok()?;
    let status = response.status().as_u16();
    let body = response.text().await.ok()?;
    Some(ProtocolProbe {
        protocol: if is_anthropic_messages_reply(status, &body) {
            AgentBackendApiProtocol::AnthropicMessages
        } else {
            AgentBackendApiProtocol::OpenAiResponses
        },
        key_rejected: probe_rejected_key(status, &body),
    })
}

/// Re-detect the endpoint's protocol and record it on `backend`. Runs on
/// Test and Refresh models. A backend that cannot be probed has any stale
/// answer cleared; a probe that fails to complete leaves the old answer.
///
/// Returns true when the endpoint refused the API key.
pub(super) async fn refresh_detected_api_protocol(backend: &mut AgentBackendConfig) -> bool {
    if !detects_api_protocol(backend) {
        backend.detected_api_protocol = None;
        return false;
    }
    let Some(base_url) = backend.base_url.clone() else {
        return false;
    };
    let Ok(Some(secret)) = load_secure_secret(SECRET_BUCKET, &backend.id) else {
        return false;
    };
    match probe_api_protocol(&base_url, &secret).await {
        Some(probe) => {
            backend.detected_api_protocol = Some(probe.protocol);
            probe.key_rejected
        }
        None => false,
    }
}

/// Detect once, at send time, for a backend that has never been probed and
/// has no user choice — so a card configured before detection existed
/// starts working without a trip to Settings. Returns whether the answer
/// is new and should be persisted.
pub(super) async fn detect_api_protocol_if_unknown(
    backend: &mut AgentBackendConfig,
    secret: &str,
) -> bool {
    if !detects_api_protocol(backend)
        || backend.api_protocol.is_some()
        || backend.detected_api_protocol.is_some()
    {
        return false;
    }
    let Some(base_url) = backend.base_url.clone() else {
        return false;
    };
    match probe_api_protocol(&base_url, secret).await {
        Some(probe) => {
            backend.detected_api_protocol = Some(probe.protocol);
            true
        }
        None => false,
    }
}

/// Detection results belong to the backend, not the Settings form. When a
/// card is saved, keep the stored answer for an unchanged base URL and drop
/// it otherwise: it described a different endpoint.
pub(super) fn carry_detected_api_protocol(
    existing: Option<&AgentBackendConfig>,
    incoming: &mut AgentBackendConfig,
) {
    incoming.detected_api_protocol = existing
        .filter(|stored| stored.base_url == incoming.base_url)
        .filter(|_| detects_api_protocol(incoming))
        .and_then(|stored| stored.detected_api_protocol);
}

/// Runtime for an endpoint spoken to over Anthropic Messages: Claude Code
/// is pointed straight at it, exactly as for any Anthropic-compatible
/// backend, with the base URL reduced to the root Claude Code expects.
pub(super) fn build_anthropic_messages_runtime(
    backend: &AgentBackendConfig,
    model: Option<&str>,
    secret: Option<String>,
) -> Result<AgentBackendRuntime, String> {
    if secret.is_none() {
        return Err("OpenAI API backend requires an API key in Settings → Models".to_string());
    }
    let mut direct = backend.clone();
    direct.base_url = backend.base_url.as_deref().map(anthropic_base_root);
    Ok(build_claude_code_direct_runtime(&direct, model, secret))
}

#[cfg(test)]
mod tests {
    use super::super::config::runtime_hash;
    use super::*;
    use claudette::agent_backend::AgentBackendRuntimeHarness;

    fn endpoint(base_url: &str) -> AgentBackendConfig {
        let mut backend = AgentBackendConfig::builtin_openai_api();
        backend.base_url = Some(base_url.to_string());
        backend
    }

    fn env<'a>(runtime: &'a AgentBackendRuntime, key: &str) -> Option<&'a str> {
        runtime
            .env
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.as_str())
    }

    #[test]
    fn base_root_drops_the_openai_style_v1_suffix() {
        assert_eq!(
            anthropic_base_root("https://example.com/v1"),
            "https://example.com"
        );
        assert_eq!(
            anthropic_base_root("https://example.com/v1/"),
            "https://example.com"
        );
        assert_eq!(
            anthropic_base_root(" https://example.com/ "),
            "https://example.com"
        );
        assert_eq!(
            anthropic_base_root("https://openrouter.ai/api/v1"),
            "https://openrouter.ai/api"
        );
        // Only a trailing path segment, not any "v1" that happens to end the URL.
        assert_eq!(
            anthropic_base_root("https://example.com/api-v1"),
            "https://example.com/api-v1"
        );
    }

    #[test]
    fn probe_reply_is_classified_by_anthropics_error_envelope() {
        // A Messages route rejecting the empty probe: with and without a valid key.
        let invalid = r#"{"type":"error","error":{"type":"invalid_request_error","message":"Send a non-empty \"messages\" array."}}"#;
        let unauthorized =
            r#"{"type":"error","error":{"type":"authentication_error","message":"Missing key"}}"#;
        assert!(is_anthropic_messages_reply(400, invalid));
        assert!(is_anthropic_messages_reply(401, unauthorized));
        assert!(is_anthropic_messages_reply(
            200,
            r#"{"type":"message","content":[]}"#
        ));

        // No such route.
        assert!(!is_anthropic_messages_reply(
            404,
            r#"{"error":{"code":"not_found","message":"No such endpoint."}}"#
        ));
        assert!(!is_anthropic_messages_reply(404, ""));
        assert!(!is_anthropic_messages_reply(
            405,
            r#"{"type":"error","error":{}}"#
        ));
        // Answers that are not Anthropic's envelope are not support, whatever the status.
        assert!(!is_anthropic_messages_reply(
            401,
            r#"{"error":{"message":"Incorrect API key","type":"invalid_request_error"}}"#
        ));
        assert!(!is_anthropic_messages_reply(
            200,
            "<!doctype html><html></html>"
        ));
        assert!(!is_anthropic_messages_reply(400, r#"{"type":42}"#));
    }

    #[test]
    fn a_refused_key_is_recognised_from_the_probe_reply() {
        let unauthorized = r#"{"type":"error","error":{"type":"authentication_error","message":"Missing or invalid API key."}}"#;
        assert!(probe_rejected_key(401, unauthorized));
        assert!(probe_rejected_key(
            403,
            r#"{"type":"error","error":{"type":"permission_error","message":"no access"}}"#
        ));
        // The reply a *valid* key gets for the empty probe is not a refusal.
        assert!(!probe_rejected_key(
            400,
            r#"{"type":"error","error":{"type":"invalid_request_error","message":"Send a non-empty \"messages\" array."}}"#
        ));
        // Nor is a 401 that is not Anthropic's envelope: that says nothing
        // reliable about a route this endpoint may not even have.
        assert!(!probe_rejected_key(
            401,
            r#"{"error":{"message":"Incorrect API key"}}"#
        ));
        assert!(!probe_rejected_key(401, "Unauthorized"));
        assert!(!probe_rejected_key(404, unauthorized));
    }

    #[test]
    fn openai_itself_and_other_kinds_are_never_probed() {
        assert!(detects_api_protocol(&endpoint("https://example.com/v1")));
        assert!(!detects_api_protocol(&endpoint("https://api.openai.com")));
        assert!(!detects_api_protocol(&endpoint(
            "https://api.openai.com/v1"
        )));
        assert!(!detects_api_protocol(
            &AgentBackendConfig::builtin_openai_api()
        ));
        assert!(!detects_api_protocol(&AgentBackendConfig::builtin_ollama()));
    }

    #[test]
    fn anthropic_messages_is_used_only_when_chosen_or_detected() {
        let mut backend = endpoint("https://example.com/v1");
        assert!(
            !uses_anthropic_messages(&backend),
            "an endpoint never probed keeps the gateway"
        );

        backend.detected_api_protocol = Some(AgentBackendApiProtocol::AnthropicMessages);
        assert!(uses_anthropic_messages(&backend));

        // The user's override wins over detection.
        backend.api_protocol = Some(AgentBackendApiProtocol::OpenAiResponses);
        assert!(!uses_anthropic_messages(&backend));
        backend.detected_api_protocol = Some(AgentBackendApiProtocol::OpenAiResponses);
        backend.api_protocol = Some(AgentBackendApiProtocol::AnthropicMessages);
        assert!(uses_anthropic_messages(&backend));

        // A stale flag can never move OpenAI's own API off Responses.
        let mut official = endpoint("https://api.openai.com/v1");
        official.api_protocol = Some(AgentBackendApiProtocol::AnthropicMessages);
        assert!(!uses_anthropic_messages(&official));
    }

    #[test]
    fn anthropic_messages_runtime_points_claude_code_straight_at_the_endpoint() {
        let mut backend = endpoint("https://example.com/v1");
        backend.detected_api_protocol = Some(AgentBackendApiProtocol::AnthropicMessages);
        let runtime = build_anthropic_messages_runtime(
            &backend,
            Some("glm-5.3"),
            Some("secret-key".to_string()),
        )
        .expect("a key is present");

        assert_eq!(runtime.harness, AgentBackendRuntimeHarness::ClaudeCode);
        assert_eq!(runtime.backend_id.as_deref(), Some("openai-api"));
        // The endpoint itself, without `/v1` and without a local gateway.
        assert_eq!(
            env(&runtime, "ANTHROPIC_BASE_URL"),
            Some("https://example.com")
        );
        assert_eq!(env(&runtime, "ANTHROPIC_AUTH_TOKEN"), Some("secret-key"));
        assert_eq!(env(&runtime, "ANTHROPIC_API_KEY"), Some("secret-key"));
        assert_eq!(
            env(&runtime, "ANTHROPIC_CUSTOM_MODEL_OPTION"),
            Some("glm-5.3")
        );
        assert_eq!(env(&runtime, "CLAUDE_CODE_SUBAGENT_MODEL"), Some("glm-5.3"));
    }

    #[test]
    fn anthropic_messages_runtime_requires_a_key() {
        let backend = endpoint("https://example.com/v1");
        assert!(build_anthropic_messages_runtime(&backend, Some("glm-5.3"), None).is_err());
    }

    #[test]
    fn switching_protocol_changes_the_runtime_hash_but_the_default_does_not() {
        let backend = endpoint("https://example.com/v1");
        let untouched = runtime_hash(&backend, Some("key"), Some("glm-5.3"));

        // Detecting or choosing Responses is the default: no respawn.
        let mut responses = backend.clone();
        responses.detected_api_protocol = Some(AgentBackendApiProtocol::OpenAiResponses);
        assert_eq!(
            runtime_hash(&responses, Some("key"), Some("glm-5.3")),
            untouched
        );

        let mut anthropic = backend.clone();
        anthropic.detected_api_protocol = Some(AgentBackendApiProtocol::AnthropicMessages);
        assert_ne!(
            runtime_hash(&anthropic, Some("key"), Some("glm-5.3")),
            untouched
        );
    }

    #[test]
    fn saved_cards_keep_detection_only_for_the_same_endpoint() {
        let mut stored = endpoint("https://example.com/v1");
        stored.detected_api_protocol = Some(AgentBackendApiProtocol::AnthropicMessages);

        // The form's own copy of the field is ignored: same URL keeps the stored answer.
        let mut same = endpoint("https://example.com/v1");
        same.detected_api_protocol = None;
        carry_detected_api_protocol(Some(&stored), &mut same);
        assert_eq!(
            same.detected_api_protocol,
            Some(AgentBackendApiProtocol::AnthropicMessages)
        );

        // A different endpoint has not been probed yet.
        let mut moved = endpoint("https://other.example.com/v1");
        moved.detected_api_protocol = Some(AgentBackendApiProtocol::AnthropicMessages);
        carry_detected_api_protocol(Some(&stored), &mut moved);
        assert_eq!(moved.detected_api_protocol, None);

        // Nor can the frontend invent one for a card that was never stored.
        let mut fresh = endpoint("https://example.com/v1");
        fresh.detected_api_protocol = Some(AgentBackendApiProtocol::AnthropicMessages);
        carry_detected_api_protocol(None, &mut fresh);
        assert_eq!(fresh.detected_api_protocol, None);

        // The user's own choice is theirs and is never touched here.
        let mut chosen = endpoint("https://other.example.com/v1");
        chosen.api_protocol = Some(AgentBackendApiProtocol::AnthropicMessages);
        carry_detected_api_protocol(Some(&stored), &mut chosen);
        assert_eq!(
            chosen.api_protocol,
            Some(AgentBackendApiProtocol::AnthropicMessages)
        );
    }
}
