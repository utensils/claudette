//! Whether a review could run on a chosen model, found the way a run finds
//! its backend but without starting one.

use claudette::agent_backend::{AgentBackendConfig, AgentBackendKind};
use claudette::db::Database;
use claudette::pr_review::model::{ReviewModelIssue, backend_issue, may_be_claude_model};
use serde_json::Value;

use crate::backend::agent_runtime::{BackendGates, backend_lists_model, select_backend};
use crate::backend::chat_ops::read_backends;
use crate::backend::scheduler_runner::{always_on_alt, request_defaults};
use crate::backend::settings::agents::backends as config;

/// The backend and model a run on this choice would use.
pub(super) struct Agent {
    pub backend: AgentBackendConfig,
    /// What to send the run with: `None` leaves it to the app's default.
    pub backend_id: Option<String>,
    pub model: Option<String>,
    pub gates: BackendGates,
}

/// `None` for both means the app's default model.
pub(super) fn resolve(
    db: &Database,
    backend_id: Option<&str>,
    model: Option<&str>,
) -> Result<Agent, String> {
    if let Some(id) = backend_id.map(str::trim) {
        config::ensure_id_allowed(db, id)?;
    }
    let (backends, gates) = read_backends(db);
    let get = |key: &str| db.get_app_setting(key).map_err(|e| e.to_string());
    let default = get("default_agent_backend")?;
    let (backend_id, model) = request_defaults(
        &backends,
        gates,
        default.as_deref(),
        get("default_model")?.as_deref(),
        backend_id,
        model,
    )?;
    let backend = select_backend(
        &backends,
        backend_id.as_deref(),
        model.as_deref(),
        default.as_deref(),
    )?;
    Ok(Agent {
        backend,
        backend_id,
        model,
        gates,
    })
}

/// What stops a review on this choice.
pub(super) fn review_model_issue(
    db: &Database,
    backend_id: Option<&str>,
    model: Option<&str>,
) -> Option<ReviewModelIssue> {
    let unavailable =
        |message| ReviewModelIssue::unavailable(backend_id.unwrap_or("default"), message);
    let Agent {
        backend,
        model,
        gates,
        ..
    } = match resolve(db, backend_id, model) {
        Ok(agent) => agent,
        Err(e) => return Some(unavailable(e)),
    };
    if !gates.alternative
        && backend.kind != AgentBackendKind::Anthropic
        && !always_on_alt(backend.kind)
    {
        return Some(ReviewModelIssue::unavailable(
            &backend.label,
            "Agent providers are switched off in Settings".to_string(),
        ));
    }
    match model {
        Some(model) if backend.kind == AgentBackendKind::Anthropic => {
            claude_code_issue(db, &model).unwrap_or_else(|e| Some(unavailable(e)))
        }
        _ => backend_issue(&backend),
    }
}

/// What stops Claude Code from running `model`. A model whose own backend is
/// off or hidden ends up here, because a run only infers backends that are on.
fn claude_code_issue(db: &Database, model: &str) -> Result<Option<ReviewModelIssue>, String> {
    if may_be_claude_model(model) {
        return Ok(None);
    }
    let owner = known_backends(db)?
        .into_iter()
        .find(|b| b.kind != AgentBackendKind::Anthropic && backend_lists_model(b, model));
    let Some(owner) = owner else {
        return Ok(Some(ReviewModelIssue::model_not_found(model)));
    };
    Ok(Some(match config::ensure_allowed(db, &owner) {
        Err(e) => ReviewModelIssue::unavailable(&owner.label, e),
        Ok(()) => backend_issue(&owner).unwrap_or_else(|| ReviewModelIssue::model_not_found(model)),
    }))
}

/// Every backend this build could run, whatever is switched off: the saved
/// ones, then the built-in ones, whose model lists a saved copy may lack.
fn known_backends(db: &Database) -> Result<Vec<AgentBackendConfig>, String> {
    let saved = db
        .get_app_setting(config::SETTINGS_KEY)
        .map_err(|e| e.to_string())?
        .and_then(|raw| serde_json::from_str::<Vec<Value>>(&raw).ok())
        .unwrap_or_default();
    let mut known: Vec<_> = saved
        .into_iter()
        .filter_map(|entry| serde_json::from_value(entry).ok())
        .map(config::normalize_backend)
        // `true`: only the ones no switch brings back.
        .filter(|b| !config::hidden_by_gate(true, &b.id))
        .collect();
    for mut builtin in config::defaults(true) {
        if let Some(saved) = known.iter().find(|b| b.id == builtin.id) {
            builtin.enabled = saved.enabled;
        }
        known.push(builtin);
    }
    Ok(known)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::settings::agents::backends::save_all as save_backend_configs;
    use claudette::pr_review::model::ReviewModelIssueCode as Code;

    fn db() -> Database {
        let db = Database::open_in_memory().unwrap();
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

    /// Named, not taken for an unknown one or for one that can't review.
    #[test]
    fn a_backend_that_is_switched_off_says_so() {
        for (id, switch, name) in [
            ("codex", "codex_enabled", "Codex is disabled"),
            (
                "antigravity",
                "antigravity_enabled",
                "Antigravity is disabled",
            ),
        ] {
            for model in [None, Some("m")] {
                let db = db();
                db.set_app_setting(switch, "false").unwrap();
                let issue = review_model_issue(&db, Some(id), model).unwrap();
                assert_eq!(issue.code, Code::BackendUnavailable, "{id}");
                assert!(issue.message.contains(name), "{}", issue.message);
            }
        }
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

    /// Without a backend, or with the `anthropic` older sessions carry, a run
    /// would hand these models to Claude Code.
    #[test]
    fn a_model_whose_backend_can_not_run_is_reported() {
        let none_or_claude = [None, Some("anthropic")];
        let builtin = AgentBackendConfig::builtin_codex_native();
        let gpt = builtin.default_model.clone().unwrap();
        // As saved before its models were looked up.
        let codex = |enabled| AgentBackendConfig {
            enabled,
            default_model: None,
            manual_models: Vec::new(),
            ..builtin.clone()
        };
        for backend in none_or_claude {
            // On: a run finds Codex by the model.
            let db = db();
            assert_eq!(code(&db, backend, Some(&gpt)), None);
            // Off.
            save_backend_configs(&db, &[codex(false)]).unwrap();
            let issue = review_model_issue(&db, backend, Some(&gpt)).unwrap();
            assert_eq!(
                (issue.code, issue.backend.as_str()),
                (Code::BackendDisabled, "Codex")
            );
            // Hidden by its switch, saved or not.
            for saved in [vec![], vec![codex(true)]] {
                save_backend_configs(&db, &saved).unwrap();
                db.set_app_setting("codex_enabled", "false").unwrap();
                let issue = review_model_issue(&db, backend, Some(&gpt)).unwrap();
                assert_eq!(issue.code, Code::BackendUnavailable);
                assert!(issue.message.contains("Codex is disabled"));
            }
        }
    }

    #[test]
    fn a_model_whose_backend_was_removed_is_reported() {
        let db = db();
        assert_eq!(
            code(&db, None, Some("goose-1")),
            Some(Code::BackendNotAllowed)
        );
        save_backend_configs(&db, &[]).unwrap();
        for backend in [None, Some("anthropic")] {
            let issue = review_model_issue(&db, backend, Some("goose-1")).unwrap();
            assert_eq!(issue.code, Code::ModelNotFound);
            assert!(issue.message.contains("`goose-1`"));
        }
        // The same for the app's default model.
        db.set_app_setting("default_model", "goose-1").unwrap();
        assert_eq!(code(&db, None, None), Some(Code::ModelNotFound));
    }

    #[test]
    fn a_claude_model_newer_than_this_build_is_fine() {
        for backend in [None, Some("anthropic")] {
            assert_eq!(code(&db(), backend, Some("claude-opus-9-1")), None);
        }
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
