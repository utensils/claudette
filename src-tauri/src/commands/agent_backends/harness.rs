//! Which harness an agent request runs on, without starting it: the same
//! backend choice `resolve_backend_runtime` makes (the request's backend,
//! else the default backend, else one inferred from the model; the Claude
//! CLI when alternative backends are off), read from the database only.

use claudette::agent_backend::AgentBackendRuntimeHarness;
use claudette::db::Database;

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
}
