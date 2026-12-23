//! A transport failure reads as something to do
//! about it rather than as the HTTP client's message.

use claudette::agent_backend::{AgentBackendConfig, AgentBackendKind as Kind};

use crate::i18n::tf;

fn base_url(b: &AgentBackendConfig) -> Option<&str> {
    if matches!(
        b.kind,
        Kind::CodexSubscription | Kind::CodexNative | Kind::Antigravity
    ) {
        return None;
    }
    let set = b
        .base_url
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty());
    set.or(match b.kind {
        Kind::Ollama => Some("http://localhost:11434"),
        Kind::OpenAiApi => Some("https://api.openai.com"),
        _ => None,
    })
}

pub fn format(error: &str, b: &AgentBackendConfig) -> String {
    let message = error.strip_prefix("Error:").unwrap_or(error).trim();
    let lower = message.to_lowercase();
    let unreachable = [
        "error sending request for url",
        "connection refused",
        "failed to query ollama",
    ];
    let label: &[(&str, &dyn std::fmt::Display)] = &[("label", &b.label)];
    if unreachable.iter().any(|m| lower.contains(m)) {
        return match base_url(b) {
            Some(url) => tf(
                "settings",
                "backend_error_unreachable_at",
                &[("label", &b.label), ("url", &url)],
            ),
            None => tf("settings", "backend_error_unreachable", label),
        };
    }
    if message.is_empty() {
        return tf("settings", "backend_error_request_failed", label);
    }
    message.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn backend(kind: Kind, label: &str) -> AgentBackendConfig {
        let mut b = AgentBackendConfig::builtin_ollama();
        b.kind = kind;
        b.label = label.into();
        b.base_url = None;
        b
    }

    // Transport failure wording.
    #[test]
    fn transport_failures_become_actionable() {
        let raw = "Failed to query Ollama: error sending request for url (http://x/api/tags)";
        assert_eq!(
            format(raw, &backend(Kind::Ollama, "Ollama")),
            "Ollama is not reachable at http://localhost:11434. Start the service or update the Base URL."
        );
        let auth = "OpenAI API backend requires an API key in Settings -> Models";
        assert_eq!(format(auth, &backend(Kind::OpenAiApi, "OpenAI API")), auth);
        assert_eq!(
            format(
                "error sending request for url",
                &backend(Kind::CodexNative, "Codex")
            ),
            "Codex is not reachable. Check the provider and try again."
        );
    }
}
