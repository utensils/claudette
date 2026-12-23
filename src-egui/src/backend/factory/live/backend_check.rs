//! Sorting a backend check into "usable", "definitely unavailable" (a
//! fallback may stand in, D36) or "failed for some other reason" (the
//! member fails and its model is never switched).
//!
//! The backend resolution path (`backend::agent_runtime`) returns plain
//! `String` errors, with no type to match on, so a definite cause is
//! recognised by a fragment of the message its producer writes. Every
//! fragment is in [`DEFINITE_BACKEND_ERRORS`] with its producers, and each
//! has a test that runs or reads that producer, so rewording one fails a
//! test instead of silently turning a definite cause into a transient one.

use claudette::agent_backend::{AgentBackendKind, AgentBackendRuntime};

use super::BackendCheck;

/// Message fragments of definite causes, with where each is produced (all
/// under `commands/agent_backends/`).
pub(crate) const DEFINITE_BACKEND_ERRORS: &[(&str, &str)] = &[
    (
        "Unknown backend",
        "config.rs select_backend_for_request; runtime_dispatch.rs resolve_backend_request_defaults",
    ),
    (
        "is disabled",
        "runtime_dispatch.rs resolve_backend_runtime (\"Backend `x` is disabled\"); \
         codex_gate.rs ensure_native_codex_enabled (\"Codex is disabled\")",
    ),
    (
        "requires an API key",
        "runtime_dispatch.rs build_claude_code_gateway_runtime; discovery.rs; gateway_translate.rs",
    ),
    (
        "is switched off in Settings",
        "egui agent_runtime.rs runtime_for (a provider switch is off)",
    ),
    (
        "was not reported by the",
        "runtime_dispatch.rs hydrate_gateway_models_for_runtime (unknown model)",
    ),
];

/// Sort a backend-resolution error into a definite cause or another one.
pub(crate) fn classify_backend_error(message: &str) -> BackendCheck {
    if DEFINITE_BACKEND_ERRORS
        .iter()
        .any(|(fragment, _)| message.contains(fragment))
    {
        BackendCheck::Unavailable(message.to_string())
    } else {
        BackendCheck::Error(message.to_string())
    }
}

/// A runtime that resolved. With alternative backends off,
/// `resolve_backend_runtime` returns the default runtime (no backend id, the
/// Claude CLI with its own sign-in) for any backend that is not always on,
/// so an agent that named another backend would silently run on the
/// default Claude backend: that backend is unavailable. Naming Anthropic,
/// or nothing, is what the default runtime is.
pub(crate) fn check_resolved(
    named: Option<&str>,
    named_kind: Option<AgentBackendKind>,
    runtime: &AgentBackendRuntime,
) -> BackendCheck {
    // A blank id is no backend named.
    match named.map(str::trim).filter(|id| !id.is_empty()) {
        Some(id)
            if runtime.backend_id.is_none() && named_kind != Some(AgentBackendKind::Anthropic) =>
        {
            BackendCheck::Unavailable(format!(
                "backend `{id}` is not available: alternative backends are off, so it would \
                 run on the default Claude backend"
            ))
        }
        _ => BackendCheck::Usable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn definite_causes_are_unavailable_and_the_rest_errors() {
        for (fragment, _) in DEFINITE_BACKEND_ERRORS {
            let msg = format!("x {fragment} y");
            assert_eq!(classify_backend_error(&msg), BackendCheck::Unavailable(msg));
        }
        assert_eq!(
            classify_backend_error("database is locked"),
            BackendCheck::Error("database is locked".into())
        );
    }

    #[test]
    fn a_named_backend_on_the_default_runtime_is_unavailable() {
        let default = AgentBackendRuntime::default();
        assert!(matches!(
            check_resolved(Some("ollama"), Some(AgentBackendKind::Ollama), &default),
            BackendCheck::Unavailable(_)
        ));
        assert_eq!(check_resolved(None, None, &default), BackendCheck::Usable);
        assert_eq!(
            check_resolved(
                Some("anthropic"),
                Some(AgentBackendKind::Anthropic),
                &default
            ),
            BackendCheck::Usable
        );
    }
}
