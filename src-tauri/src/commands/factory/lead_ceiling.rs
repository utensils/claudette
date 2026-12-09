//! The lead's approval ceiling for implement and fix runs, at the
//! `run_respond` boundary. Policy is `claudette::factory::lead_ceiling`;
//! this reads the run's scope, records a refusal and escalates the prompt
//! to the owner at once (`prompt_escalation`'s note and notification).

use chrono::Utc;

use claudette::agent_mcp::tools::factory::{ToolError, codes};
use claudette::db::Database;
use claudette::factory::lead_ceiling as lc;
use claudette::factory::prompts::build_attention_prompt;
use claudette::model::FactoryRun;

use super::host::Host;
use super::subagent_prompts::SessionPendingPrompt;

/// `Ok` when the lead may approve `pending` on `run` (a non-review member
/// run). Otherwise nothing is sent to the member: the refusal is noted, the
/// prompt stays pending and escalates to the owner, and the lead gets an
/// `owner_only_approval` error. Denying is never checked here.
pub(crate) fn check_lead_approval(
    host: &Host,
    run: &FactoryRun,
    pending: &SessionPendingPrompt,
) -> Result<(), ToolError> {
    let (refusal, escalated) = {
        let db = Database::open(host.db_path())?;
        let scope = lc::scope_for_run(&db, run)?;
        let Err(refusal) = lc::lead_may_approve(&pending.tool_name, &pending.input, &scope) else {
            return Ok(());
        };
        let attention =
            build_attention_prompt(&pending.request_id, &pending.tool_name, &pending.input);
        let escalated = lc::record_refusal(&db, run, &attention, &refusal.reason, Utc::now())?;
        (refusal, escalated)
    };
    host.emit_factory_updated(&run.factory_id);
    if escalated && let Some(ws) = run.workspace_id.as_deref() {
        host.notify_prompt_escalated(ws, "approval");
    }
    tracing::info!(
        target: "claudette::factory",
        run_id = %run.id,
        request_id = %pending.request_id,
        reason = %refusal.reason,
        "lead approval refused: owner only"
    );
    Err(ToolError::new(
        codes::OWNER_ONLY_APPROVAL,
        format!(
            "only the owner may approve this request: {}. It stays pending and has been \
             escalated to the owner. Do not retry the approval: deny it with guidance \
             (approved: false) or leave it for the owner.",
            refusal.reason
        ),
    ))
}

#[cfg(test)]
#[path = "lead_ceiling_tests.rs"]
mod tests;
