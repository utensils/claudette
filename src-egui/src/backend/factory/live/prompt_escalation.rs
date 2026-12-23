//! The supervisor's pass over member prompts the lead left unanswered
//! (`claudette::factory::prompt_escalation`): each due prompt still pending
//! on its session is claimed (one `prompt_escalated` note per
//! `(run_id, request_id)`), then the owner is notified once.
//!
//! Claim, then notify: if the app dies between the two, the note is
//! written and the banner is lost (at most once); the Overview still lists
//! the prompt. Never holds a DB connection across an await.

use chrono::{DateTime, Utc};

use claudette::factory::prompt_escalation as pe;
use claudette::model::FactoryStatus;

use super::host::Host;
use super::orchestrator::{OrchResult, db_ok, open};

/// Escalate every due prompt of the active and paused factories.
pub(crate) async fn watch(host: &Host, now: DateTime<Utc>) -> OrchResult<()> {
    let due = {
        let db = open(host)?;
        let Some(threshold) = pe::escalation_threshold(&db)? else {
            return Ok(());
        };
        let mut out = Vec::new();
        for factory in db_ok(db.list_factories())? {
            if matches!(
                factory.status,
                FactoryStatus::Active | FactoryStatus::Paused
            ) {
                out.extend(pe::due(&db, &factory.id, now, Some(threshold))?);
            }
        }
        out
    };
    for item in due {
        // Escalate only what the session still holds: an answer the log
        // does not record (the owner's, in the run's chat) closes it too.
        let Some(session) = item.run.chat_session_id.as_deref() else {
            continue;
        };
        let pending = host.pending_requests(session).await;
        let still_open = match item.prompt.request_id.as_deref() {
            Some(id) => pending.iter().any(|p| p.request_id == id),
            None => !pending.is_empty(),
        };
        if !still_open {
            continue;
        }
        match open(host).and_then(|db| Ok(pe::claim(&db, &item, now)?)) {
            Ok(true) => {
                host.emit_factory_updated(&item.run.factory_id);
                if let Some(ws) = item.run.workspace_id.as_deref() {
                    host.notify_prompt_escalated(ws, &item.prompt.kind);
                }
                tracing::info!(
                    target: "claudette::factory",
                    run_id = %item.run.id,
                    key = %item.prompt.key,
                    "member prompt escalated to the owner"
                );
            }
            Ok(false) => {}
            // One prompt's failure must not skip the rest.
            Err(e) => tracing::warn!(
                target: "claudette::factory",
                run_id = %item.run.id,
                error = %e,
                "could not escalate a member prompt"
            ),
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "prompt_escalation_tests.rs"]
mod tests;
