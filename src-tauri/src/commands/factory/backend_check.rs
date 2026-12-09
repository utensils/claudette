//! Sorting a backend check into "usable", "definitely unavailable" (a
//! fallback may stand in, D36) or "failed for some other reason" (the
//! member fails and its model is never switched).
//!
//! The backend resolution path (`commands::agent_backends`) returns plain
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
    use crate::commands::agent_backends::resolve_backend_request_defaults;
    use claudette::db::Database;

    fn fragment(f: &str) -> &'static str {
        DEFINITE_BACKEND_ERRORS
            .iter()
            .find(|(frag, _)| *frag == f)
            .map(|(frag, _)| *frag)
            .unwrap_or_else(|| panic!("{f} is in the table"))
    }

    fn assert_definite(message: &str, f: &str) {
        assert!(message.contains(fragment(f)), "{message:?} carries {f:?}");
        assert!(
            matches!(
                classify_backend_error(message),
                BackendCheck::Unavailable(_)
            ),
            "{message}"
        );
    }

    /// The producer's source still writes `needle` (for producers a test
    /// cannot run without the keychain or the network).
    fn assert_produced(source: &str, needle: &str) {
        assert!(source.contains(needle), "producer still writes {needle:?}");
    }

    #[test]
    fn an_unknown_backend_is_definite() {
        let db = Database::open_in_memory().unwrap();
        let err = resolve_backend_request_defaults(&db, Some("no-such-backend"), None).unwrap_err();
        assert_definite(&err, "Unknown backend");
    }

    #[test]
    fn a_disabled_backend_is_definite() {
        let db = Database::open_in_memory().unwrap();
        // After the one-time promotion that turns Codex on, the owner
        // turned it off.
        db.set_app_setting("agent_backends_first_class_promoted", "true")
            .unwrap();
        db.set_app_setting("codex_enabled", "false").unwrap();
        let err = resolve_backend_request_defaults(&db, Some("codex"), None).unwrap_err();
        assert_definite(&err, "is disabled");
        assert_produced(
            include_str!("../agent_backends/runtime_dispatch.rs"),
            "Err(format!(\"Backend `{}` is disabled\", backend.label))",
        );
    }

    #[test]
    fn a_missing_api_key_is_definite() {
        let src = include_str!("../agent_backends/runtime_dispatch.rs");
        let msg = "OpenAI API backend requires an API key in Settings → Models";
        assert_produced(src, msg);
        assert_definite(msg, "requires an API key");
    }

    #[test]
    fn an_unknown_model_is_definite() {
        let src = include_str!("../agent_backends/runtime_dispatch.rs");
        assert_produced(
            src,
            "\"Selected model `{model}` was not reported by the {} backend.",
        );
        assert_definite(
            "Selected model `m` was not reported by the X backend. Refresh models.",
            "was not reported by the",
        );
    }

    /// The app's check runs every resolved runtime through
    /// [`check_resolved`] with the kind of the backend the agent named.
    #[test]
    fn the_apps_check_judges_the_resolved_runtime() {
        let host = include_str!("host.rs");
        let check = &host[host
            .find("async fn check_backend(&self, agent: &claudette::model::RecipeAgent) -> BackendCheck {")
            .unwrap()..];
        let check = &check[..check.find("\n    }\n").unwrap()];
        assert!(check.contains("backend_kind_for_id(&db, id)"));
        assert!(check.contains("Ok(runtime) => {"));
        assert!(check.contains(
            "backend_check::check_resolved(agent.backend_id.as_deref(), named_kind, &runtime)"
        ));
        assert!(!check.contains("Ok(_) =>"));
    }

    #[test]
    fn anything_else_is_not_definite() {
        for other in ["database is locked", "model discovery failed: timeout", ""] {
            assert!(
                matches!(classify_backend_error(other), BackendCheck::Error(_)),
                "{other}"
            );
        }
    }

    #[test]
    fn the_default_runtime_is_unavailable_for_an_agent_that_named_another_backend() {
        let default = AgentBackendRuntime::default();
        assert!(matches!(
            check_resolved(
                Some("openai-api"),
                Some(AgentBackendKind::OpenAiApi),
                &default
            ),
            BackendCheck::Unavailable(_)
        ));
        // Anthropic, or no backend named, is what the default runtime is.
        assert_eq!(
            check_resolved(
                Some("anthropic"),
                Some(AgentBackendKind::Anthropic),
                &default
            ),
            BackendCheck::Usable
        );
        assert_eq!(check_resolved(None, None, &default), BackendCheck::Usable);
        assert_eq!(
            check_resolved(Some(""), None, &default),
            BackendCheck::Usable
        );
        assert_eq!(
            check_resolved(Some("  "), None, &default),
            BackendCheck::Usable
        );
        // A runtime for the named backend is usable.
        let own = AgentBackendRuntime {
            backend_id: Some("openai-api".into()),
            ..Default::default()
        };
        assert_eq!(
            check_resolved(Some("openai-api"), Some(AgentBackendKind::OpenAiApi), &own),
            BackendCheck::Usable
        );
    }
}
