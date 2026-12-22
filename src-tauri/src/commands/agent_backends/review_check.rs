//! Whether a review could run on a chosen model, found the way a run finds
//! its backend ([`super::resolve_backend_runtime`]) but without starting one.

use claudette::agent_backend::AgentBackendKind;
use claudette::db::Database;
use claudette::pr_review::model::{ReviewModelIssue, backend_issue};

use super::codex_gate::{alternative_backends_enabled, is_always_on_alt_backend};
use super::runtime_dispatch::{resolve_backend_request_defaults, select_runtime_backend};

/// What stops a review on this choice; `None` for both means the app's
/// default model.
pub fn review_model_issue(
    db: &Database,
    backend_id: Option<&str>,
    model: Option<&str>,
) -> Option<ReviewModelIssue> {
    let unavailable =
        |message| ReviewModelIssue::unavailable(backend_id.unwrap_or("default"), message);
    let selected = resolve_backend_request_defaults(db, backend_id, model)
        .and_then(|(b, m)| select_runtime_backend(db, b.as_deref(), m.as_deref()));
    let backend = match selected {
        Ok(backend) => backend,
        Err(e) => return Some(unavailable(e)),
    };
    // With providers switched off a run ignores the backend and hands its
    // model to Claude Code, which can't run it.
    match alternative_backends_enabled(db) {
        Err(e) => return Some(unavailable(e)),
        Ok(false)
            if backend.kind != AgentBackendKind::Anthropic
                && !is_always_on_alt_backend(backend.kind) =>
        {
            return Some(ReviewModelIssue::unavailable(
                &backend.label,
                "Agent providers are switched off in Settings".to_string(),
            ));
        }
        Ok(_) => {}
    }
    backend_issue(&backend)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::agent_backends::config::save_backend_configs;
    use claudette::agent_backend::AgentBackendConfig;
    use claudette::pr_review::model::ReviewModelIssueCode as Code;

    fn db() -> Database {
        let db = Database::open_in_memory().unwrap();
        // Runs the one-time gate promotion, so tests can switch gates after.
        alternative_backends_enabled(&db).unwrap();
        let acp = AgentBackendConfig {
            id: "goose".into(),
            label: "Goose".into(),
            kind: AgentBackendKind::CustomAcp,
            enabled: true,
            default_model: Some("goose-1".into()),
            command: Some("goose".into()),
            ..AgentBackendConfig::builtin_ollama()
        };
        let ollama = AgentBackendConfig {
            enabled: false,
            ..AgentBackendConfig::builtin_ollama()
        };
        save_backend_configs(&db, &[acp, ollama]).unwrap();
        db
    }

    fn code(db: &Database, backend: Option<&str>, model: Option<&str>) -> Option<Code> {
        review_model_issue(db, backend, model).map(|i| i.code)
    }

    #[test]
    fn claude_and_the_app_default_are_fine() {
        let db = db();
        assert_eq!(code(&db, None, None), None);
        assert_eq!(code(&db, None, Some("opus")), None);
        assert_eq!(code(&db, Some("anthropic"), Some("sonnet")), None);
    }

    #[test]
    fn a_removed_backend_is_named() {
        let issue = review_model_issue(&db(), Some("gone"), Some("m")).unwrap();
        assert_eq!(issue.code, Code::BackendUnavailable);
        assert_eq!(issue.backend, "gone");
    }

    /// Chosen by name, through its model, or as the app's default.
    #[test]
    fn an_acp_backend_is_refused_however_it_is_reached() {
        let db = db();
        assert_eq!(
            review_model_issue(&db, Some("goose"), Some("goose-1"))
                .unwrap()
                .backend,
            "Goose"
        );
        for (backend, model) in [(Some("goose"), Some("goose-1")), (None, Some("goose-1"))] {
            assert_eq!(code(&db, backend, model), Some(Code::BackendNotAllowed));
        }
        db.set_app_setting("default_agent_backend", "goose")
            .unwrap();
        assert_eq!(code(&db, None, None), Some(Code::BackendNotAllowed));
    }

    #[test]
    fn a_backend_that_is_off_is_reported() {
        let db = db();
        assert_eq!(
            code(&db, Some("ollama"), Some("m")),
            Some(Code::BackendDisabled)
        );
        db.set_app_setting("alternative_backends_enabled", "false")
            .unwrap();
        assert_eq!(
            code(&db, Some("ollama"), Some("m")),
            Some(Code::BackendUnavailable)
        );
        assert_eq!(code(&db, Some("anthropic"), Some("opus")), None);
    }
}
