//! Which harness an agent request runs on, without starting it: the same
//! backend choice `resolve_backend_runtime` makes (the request's backend,
//! else the default backend, else one inferred from the model; the Claude
//! CLI when alternative backends are off), read from the database only.

use claudette::agent_backend::{AgentBackendKind, AgentBackendRuntimeHarness};
use claudette::db::Database;
use claudette::factory::session_identity::AgentIdentity;

use super::codex_gate::{alternative_backends_enabled, is_always_on_alt_backend};
use super::runtime_dispatch::{resolve_backend_request_defaults, select_runtime_backend};

/// The harness a run with `backend_id` and `model` (either unset for the
/// app's default) would use.
pub(crate) fn agent_harness(
    db: &Database,
    backend_id: Option<&str>,
    model: Option<&str>,
) -> Result<AgentBackendRuntimeHarness, String> {
    let (backend_id, model) = resolve_backend_request_defaults(db, backend_id, model)?;
    let backend = select_runtime_backend(db, backend_id.as_deref(), model.as_deref())?;
    if !alternative_backends_enabled(db)? && !is_always_on_alt_backend(backend.kind) {
        return Ok(AgentBackendRuntimeHarness::ClaudeCode);
    }
    Ok(backend.effective_harness())
}

/// Whether an agent with `backend_id` and `model` runs on a harness that
/// cannot run slash commands. An agent whose backend does not resolve
/// counts as one that can: its send fails on its own.
pub(crate) fn lacks_slash_commands(
    db: &Database,
    backend_id: Option<&str>,
    model: Option<&str>,
) -> bool {
    agent_harness(db, backend_id, model).is_ok_and(|h| h != AgentBackendRuntimeHarness::ClaudeCode)
}

/// The backend and model a request with `backend_id` and `model` (either
/// unset for the app's default) runs on, named as the model picker names
/// them: the backend id it stores, the backend's label (`Claude` for Claude
/// Code), and a concrete model id. An unset model is the backend's default
/// model; for Claude Code with none configured (the run then uses the CLI's
/// own default), the app's default model when the default backend is Claude
/// Code, else `opus` (what a new chat opens on).
pub(crate) fn agent_identity(
    db: &Database,
    backend_id: Option<&str>,
    model: Option<&str>,
) -> Result<AgentIdentity, String> {
    let (backend_id, model) = resolve_backend_request_defaults(db, backend_id, model)?;
    let backend = select_runtime_backend(db, backend_id.as_deref(), model.as_deref())?;
    let gated_to_claude =
        !alternative_backends_enabled(db)? && !is_always_on_alt_backend(backend.kind);
    let is_claude = backend.kind == AgentBackendKind::Anthropic;
    if gated_to_claude || is_claude {
        // A gated-off backend's model is not a Claude model; Claude Code's
        // own is kept whether the switch is on or off.
        let model = match model.filter(|_| is_claude) {
            Some(model) => model,
            None => match backend.default_model.filter(|_| is_claude) {
                Some(model) => model,
                None => claude_default_model(db)?,
            },
        };
        let backend_id = if gated_to_claude {
            "anthropic".to_string()
        } else {
            backend.id
        };
        return Ok(AgentIdentity {
            backend_id,
            label: "Claude".to_string(),
            model,
        });
    }
    let model = model
        .or_else(|| backend.default_model.clone())
        .or_else(|| {
            backend
                .discovered_models
                .first()
                .or_else(|| backend.manual_models.first())
                .map(|m| m.id.clone())
        })
        .ok_or_else(|| format!("Backend `{}` has no model", backend.label))?;
    Ok(AgentIdentity {
        backend_id: backend.id,
        label: backend.label,
        model,
    })
}

/// The model a Claude Code session with no model of its own shows: the
/// app's default model when the default backend is Claude Code, else `opus`.
fn claude_default_model(db: &Database) -> Result<String, String> {
    let default_backend = db
        .get_app_setting("default_agent_backend")
        .map_err(|e| e.to_string())?
        .filter(|b| !b.trim().is_empty());
    let default_model = db
        .get_app_setting("default_model")
        .map_err(|e| e.to_string())?
        .filter(|m| !m.trim().is_empty());
    Ok(match (default_backend.as_deref(), default_model) {
        (None | Some("anthropic"), Some(model)) => model,
        _ => "opus".to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_backends_resolve_to_their_harness_and_unset_to_the_default() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("c.db")).unwrap();
        assert!(
            !lacks_slash_commands(&db, None, None),
            "Claude Code by default"
        );
        assert!(!lacks_slash_commands(&db, Some("anthropic"), None));
        db.set_app_setting("alternative_backends_enabled", "true")
            .unwrap();
        db.set_app_setting("default_agent_backend", "codex")
            .unwrap();
        assert!(
            lacks_slash_commands(&db, None, None),
            "an unset agent on a Codex default"
        );
        assert!(!lacks_slash_commands(&db, Some("no-such-backend"), None));
    }

    #[test]
    fn an_agent_identity_names_the_backend_and_a_concrete_model() {
        let dir = tempfile::tempdir().unwrap();
        let db = Database::open(&dir.path().join("c.db")).unwrap();
        db.set_app_setting("alternative_backends_enabled", "true")
            .unwrap();
        db.set_app_setting("codex_enabled", "true").unwrap();
        db.set_app_setting("antigravity_enabled", "true").unwrap();
        // A non-Claude backend with no model: that backend's default.
        let codex = agent_identity(&db, Some("codex"), None).unwrap();
        assert_eq!(codex.backend_id, "codex");
        assert_eq!(codex.label, "Codex");
        assert!(!codex.model.is_empty());
        assert_ne!(codex.model, "opus");
        let agy = agent_identity(&db, Some("antigravity"), None).unwrap();
        assert_eq!(agy.backend_id, "antigravity");
        assert_eq!(agy.label, "Antigravity");
        assert!(!agy.model.is_empty());
        // An explicit model is kept.
        let pinned = agent_identity(&db, Some("codex"), Some("gpt-6-luna")).unwrap();
        assert_eq!(
            (pinned.backend_id.as_str(), pinned.model.as_str()),
            ("codex", "gpt-6-luna")
        );
        // Claude Code with no model: its backend's default model.
        let claude = agent_identity(&db, Some("anthropic"), None).unwrap();
        assert_eq!(
            (
                claude.backend_id.as_str(),
                claude.label.as_str(),
                claude.model.as_str()
            ),
            ("anthropic", "Claude", "opus")
        );
        db.set_app_setting("default_model", "sonnet").unwrap();
        assert_eq!(
            agent_identity(&db, Some("anthropic"), None).unwrap().model,
            "opus",
            "the backend's default, not the app's"
        );
        // An explicit Claude model is kept with the alternative backends
        // switch on or off; a gated-off backend shows as Claude.
        for on in ["true", "false"] {
            db.set_app_setting("alternative_backends_enabled", on)
                .unwrap();
            for backend in [Some("anthropic"), None] {
                let id = agent_identity(&db, backend, Some("sonnet")).unwrap();
                assert_eq!(
                    (id.backend_id.as_str(), id.model.as_str()),
                    ("anthropic", "sonnet"),
                    "switch {on}, backend {backend:?}"
                );
            }
        }
        let gated = agent_identity(&db, Some("ollama"), None).unwrap();
        assert_eq!(
            (gated.backend_id.as_str(), gated.label.as_str()),
            ("anthropic", "Claude")
        );
    }
}
