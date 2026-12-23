//! A run session's identity through the host: the agent part of its name,
//! and the model selection the chat UI reads
//! (`claudette::factory::session_identity`).

use claudette::db::Database;
use claudette::factory::session_identity;
use claudette::model::RecipeAgent;

use super::host::{Host, SendSpec};

/// How `agent` appears in a session name: `Codex`, `Claude (/audit)`.
pub(super) fn agent_name(host: &Host, agent: &RecipeAgent) -> String {
    let identity = host.agent_identity(agent.backend_id.as_deref(), agent.model.as_deref());
    session_identity::agent_name(agent, identity.as_ref())
}

/// Record the backend and model `spec` runs on as the session's selection,
/// so its tab, composer chip and the owner's own messages use that agent.
/// Best-effort: a failure leaves the session on the app's defaults, as it
/// was before, and never stops the run.
pub(super) fn bind_selection(host: &Host, chat_session_id: &str, spec: &SendSpec) {
    let Some(identity) = host.agent_identity(spec.backend_id.as_deref(), spec.model.as_deref())
    else {
        return;
    };
    let written = Database::open(host.db_path())
        .map_err(|e| e.to_string())
        .and_then(|db| {
            session_identity::write_selection(&db, chat_session_id, &identity)
                .map_err(|e| e.to_string())
        });
    if let Err(error) = written {
        tracing::warn!(target: "claudette::factory", %error, chat_session_id, "could not record a run session's model selection");
    }
}
