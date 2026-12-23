//! A chat's factory proposals with what their cards show beside them: the
//! setup estimate while open, the factory it made once accepted.

use claudette::db::Database;
use claudette::factory::estimate::{self, Estimate};
use claudette::factory::proposal;
use claudette::model::FactoryStatus;
use claudette::model::TaskRisk;
use claudette::model::factory_proposal::{FactoryProposal, ProposalStatus};

/// Workers a proposal that names none is estimated with.
const DEFAULT_WORKERS: i64 = 3;

#[derive(Debug, Clone)]
pub struct Accepted {
    pub factory_id: String,
    pub lead_workspace_id: String,
    pub name: String,
    /// Saved but never started.
    pub draft: bool,
    pub tasks: usize,
    pub workers: i64,
    pub budget_usd: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct ChatProposal {
    pub proposal: FactoryProposal,
    pub estimate: Option<Estimate>,
    pub accepted: Option<Accepted>,
}

fn accepted(db: &Database, id: &str) -> Option<Accepted> {
    let f = db.get_factory(id).ok()??;
    let status = claudette::factory::status::factory_status(db, id).ok();
    Some(Accepted {
        draft: f.status == FactoryStatus::Paused && status.is_some_and(|s| s.never_started),
        tasks: db.list_factory_tasks(id).map_or(0, |t| t.len()),
        factory_id: f.id,
        lead_workspace_id: f.lead_workspace_id,
        name: f.name,
        workers: f.max_workers,
        budget_usd: f.budget_usd,
    })
}

pub fn load(db: &Database, chat_session_id: &str) -> Result<Vec<ChatProposal>, String> {
    let list = proposal::list(db, chat_session_id).map_err(|e| e.to_string())?;
    Ok(list
        .into_iter()
        .map(|p| {
            let tasks = &p.payload.tasks;
            let risky = tasks
                .iter()
                .filter(|t| t.risk == Some(TaskRisk::Risky))
                .count();
            let estimate = (p.status == ProposalStatus::Open)
                .then(|| {
                    estimate::factory_setup_estimate(
                        db,
                        &p.repository_id,
                        tasks.len(),
                        risky,
                        p.payload.max_workers.unwrap_or(DEFAULT_WORKERS),
                    )
                })
                .and_then(|r| r.ok().flatten());
            let accepted = p
                .factory_id
                .as_deref()
                .filter(|_| p.status == ProposalStatus::Accepted)
                .and_then(|id| accepted(db, id));
            ChatProposal {
                proposal: p,
                estimate,
                accepted,
            }
        })
        .collect())
}
