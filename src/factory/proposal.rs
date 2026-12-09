//! Factory proposals: agents propose, people start.
//!
//! An agent in an ordinary chat calls `propose_factory`; that validates the
//! proposal with the same checks a setup uses ([`super::setup`]) and stores
//! it here, and the chat draws a card. Nothing else happens: this module
//! has no way to create, start or spend anything. It does not use
//! `factory::lead` or the app's `manage` commands, and a test pins that.
//!
//! The owner answers on the card:
//! - "Keep working here" is [`dismiss`]. The chat then refuses further
//!   proposals ([`refusal`]) until the owner asks again with `/factory`
//!   ([`clear_refusal`]).
//! - "Set up factory" opens the setup sheet. Creating the factory with
//!   `proposal_id` claims the proposal once ([`claim_for_create`]) and links
//!   the factory ([`link`]); a creation that fails gives it back
//!   ([`release`]).

use crate::db::Database;
use crate::db::ProposalMove;
use crate::model::factory_proposal::{FactoryProposal, ProposalPayload, ProposalStatus};

use super::setup::{MAX_INITIAL_TASKS, task_issues};
use super::state::{NewTask, check_max_workers, clean_factory_name};
use super::{FactoryError, Result};

/// The longest `reason` a proposal may carry (it is one or two sentences).
pub const MAX_REASON_CHARS: usize = 600;
/// Size caps on a proposal, so an agent cannot store (and broadcast in
/// `factory-proposal-created`) an unbounded payload.
pub const MAX_TITLE_CHARS: usize = 200;
/// The goal, and each task's spec and acceptance item, in bytes.
pub const MAX_TEXT_BYTES: usize = 8 * 1024;
pub const MAX_ACCEPTANCE_ITEMS: usize = 30;
pub const MAX_HOT_FILES: usize = 50;
pub const MAX_HOT_FILE_BYTES: usize = 512;
/// The whole payload as JSON, in bytes.
pub const MAX_PAYLOAD_BYTES: usize = 128 * 1024;

/// Why a chat may not propose a factory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    /// The session is, or was, a factory's lead, worker or reviewer, or
    /// sits in the workspace of an active or paused factory.
    FactoryMember,
    /// The owner dismissed a proposal in this chat and has not asked
    /// again since.
    Declined,
}

/// Whether `chat_session_id` is an ordinary chat: it never had a factory
/// run (lead, worker, reviewer or merge review, settled or not), and its
/// workspace is not the lead's or a worker's of an active or paused
/// factory (so a second tab in a lead's workspace is not ordinary). A
/// session that does not exist is not ordinary either.
pub fn is_ordinary_chat(db: &Database, chat_session_id: &str) -> Result<bool> {
    if !db
        .list_factory_runs_for_session(chat_session_id)?
        .is_empty()
    {
        return Ok(false);
    }
    let Some((workspace_id, _)) = db.chat_session_location(chat_session_id)? else {
        return Ok(false);
    };
    let membership = super::status::factory_for_workspace(db, &workspace_id)?;
    Ok(!membership.is_some_and(|m| {
        matches!(
            m.status,
            crate::model::FactoryStatus::Active | crate::model::FactoryStatus::Paused
        )
    }))
}

/// Why `chat_session_id` may not propose, or `None` when it may.
pub fn refusal(db: &Database, chat_session_id: &str) -> Result<Option<Refusal>> {
    if !is_ordinary_chat(db, chat_session_id)? {
        return Ok(Some(Refusal::FactoryMember));
    }
    if db.factory_proposals_refused(chat_session_id)? {
        return Ok(Some(Refusal::Declined));
    }
    Ok(None)
}

/// The proposal's tasks as setup tasks, with dependencies by position.
pub fn proposed_tasks(payload: &ProposalPayload) -> Vec<NewTask> {
    payload
        .tasks
        .iter()
        .map(|t| NewTask {
            title: t.title.clone(),
            spec: t.spec.clone(),
            acceptance: t.acceptance.clone(),
            risk: t.risk,
            hot_files: t.hot_files.clone(),
            depends_on_index: t.depends_on.clone(),
            ..NewTask::default()
        })
        .collect()
}

/// Check a proposal with the setup's own rules, plus what a proposal
/// needs: a goal, a reason, and 1 to [`MAX_INITIAL_TASKS`] tasks. The
/// first problem is the error; the agent fixes it and calls again.
pub fn validate_payload(payload: &ProposalPayload) -> Result<()> {
    if payload.goal.trim().is_empty() {
        return Err(FactoryError::Invalid("goal is empty".into()));
    }
    let reason = payload.reason.trim();
    if reason.is_empty() {
        return Err(FactoryError::Invalid(
            "reason is empty: say in one or two sentences why this work splits well".into(),
        ));
    }
    if reason.chars().count() > MAX_REASON_CHARS {
        return Err(FactoryError::Invalid(format!(
            "reason is longer than {MAX_REASON_CHARS} characters; keep it to one or two sentences"
        )));
    }
    if let Some(name) = &payload.name {
        clean_factory_name(name)?;
    }
    if let Some(n) = payload.max_workers {
        check_max_workers(n)?;
    }
    if payload.tasks.is_empty() || payload.tasks.len() > MAX_INITIAL_TASKS {
        return Err(FactoryError::Invalid(format!(
            "propose 1 to {MAX_INITIAL_TASKS} tasks, got {}",
            payload.tasks.len()
        )));
    }
    check_sizes(payload)?;
    if let Some(issue) = task_issues(&proposed_tasks(payload)).into_iter().next() {
        return Err(FactoryError::Invalid(format!(
            "{}: {}",
            issue.field, issue.message
        )));
    }
    Ok(())
}

/// The size caps: titles, texts, hot files and the whole payload.
fn check_sizes(payload: &ProposalPayload) -> Result<()> {
    let too_long = |field: String, limit: String| {
        Err(FactoryError::Invalid(format!(
            "{field} is longer than {limit}"
        )))
    };
    if payload.goal.len() > MAX_TEXT_BYTES {
        return too_long("goal".into(), format!("{MAX_TEXT_BYTES} bytes"));
    }
    for (i, t) in payload.tasks.iter().enumerate() {
        if t.title.chars().count() > MAX_TITLE_CHARS {
            return too_long(
                format!("tasks[{i}].title"),
                format!("{MAX_TITLE_CHARS} characters"),
            );
        }
        if t.spec.len() > MAX_TEXT_BYTES {
            return too_long(
                format!("tasks[{i}].spec"),
                format!("{MAX_TEXT_BYTES} bytes"),
            );
        }
        if t.acceptance.len() > MAX_ACCEPTANCE_ITEMS {
            return Err(FactoryError::Invalid(format!(
                "tasks[{i}].acceptance has more than {MAX_ACCEPTANCE_ITEMS} items"
            )));
        }
        if let Some(j) = t.acceptance.iter().position(|a| a.len() > MAX_TEXT_BYTES) {
            return too_long(
                format!("tasks[{i}].acceptance[{j}]"),
                format!("{MAX_TEXT_BYTES} bytes"),
            );
        }
        if t.hot_files.len() > MAX_HOT_FILES {
            return Err(FactoryError::Invalid(format!(
                "tasks[{i}].hot_files has more than {MAX_HOT_FILES} entries"
            )));
        }
        if let Some(j) = t
            .hot_files
            .iter()
            .position(|h| h.len() > MAX_HOT_FILE_BYTES)
        {
            return too_long(
                format!("tasks[{i}].hot_files[{j}]"),
                format!("{MAX_HOT_FILE_BYTES} bytes"),
            );
        }
    }
    let total = serde_json::to_vec(payload)
        .map(|v| v.len())
        .unwrap_or(usize::MAX);
    if total > MAX_PAYLOAD_BYTES {
        return Err(FactoryError::Invalid(format!(
            "the proposal is {total} bytes; keep it under {MAX_PAYLOAD_BYTES}: shorter specs, fewer tasks"
        )));
    }
    Ok(())
}

/// What [`propose`] refused.
#[derive(Debug)]
pub enum ProposeError {
    Refused(Refusal),
    Factory(FactoryError),
}

impl From<FactoryError> for ProposeError {
    fn from(e: FactoryError) -> Self {
        Self::Factory(e)
    }
}

impl From<rusqlite::Error> for ProposeError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Factory(e.into())
    }
}

/// Store a proposal from `chat_session_id`, after [`refusal`] and
/// [`validate_payload`]. The only write is the proposal row.
pub fn propose(
    db: &Database,
    chat_session_id: &str,
    payload: ProposalPayload,
) -> std::result::Result<FactoryProposal, ProposeError> {
    if let Some(r) = refusal(db, chat_session_id)? {
        return Err(ProposeError::Refused(r));
    }
    validate_payload(&payload)?;
    let (workspace_id, repository_id) = db
        .chat_session_location(chat_session_id)?
        .ok_or_else(|| FactoryError::not_found("chat session", chat_session_id))?;
    let proposal = FactoryProposal {
        id: uuid::Uuid::new_v4().to_string(),
        chat_session_id: chat_session_id.to_string(),
        workspace_id,
        repository_id,
        payload,
        status: ProposalStatus::Open,
        factory_id: None,
        created_at: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, true),
        resolved_at: None,
    };
    db.insert_factory_proposal(&proposal)?;
    Ok(proposal)
}

pub fn get(db: &Database, id: &str) -> Result<FactoryProposal> {
    db.get_factory_proposal(id)?
        .ok_or_else(|| FactoryError::not_found("proposal", id))
}

/// A chat's proposals, oldest first.
pub fn list(db: &Database, chat_session_id: &str) -> Result<Vec<FactoryProposal>> {
    Ok(db.list_factory_proposals_for_session(chat_session_id)?)
}

fn not_open(p: &FactoryProposal) -> FactoryError {
    FactoryError::Invalid(format!(
        "proposal {} is already {}",
        p.id,
        p.status.as_str()
    ))
}

/// "Keep working here": `open` -> `dismissed`. From then on the chat
/// refuses further proposals until [`clear_refusal`].
pub fn dismiss(db: &Database, id: &str) -> Result<FactoryProposal> {
    match db.dismiss_factory_proposal(id)? {
        ProposalMove::Moved(p) => Ok(*p),
        ProposalMove::Unchanged(p) => Err(not_open(&p)),
        ProposalMove::NotFound => Err(FactoryError::not_found("proposal", id)),
    }
}

/// The owner asked for a factory in this chat (`/factory`): the agent may
/// propose again. Returns how many dismissals stopped refusing.
pub fn clear_refusal(db: &Database, chat_session_id: &str) -> Result<usize> {
    Ok(db.clear_factory_proposal_refusal(chat_session_id)?)
}

/// Claim proposal `id` for a factory being created in `repository_id`:
/// `open` -> `accepted`, once. A second claim, a dismissed proposal or one
/// of another repository is refused and nothing changes.
pub fn claim_for_create(db: &Database, id: &str, repository_id: &str) -> Result<FactoryProposal> {
    let current = get(db, id)?;
    if current.repository_id != repository_id {
        return Err(FactoryError::Invalid(format!(
            "proposal {id} belongs to another repository"
        )));
    }
    match db.claim_factory_proposal(id)? {
        ProposalMove::Moved(p) => Ok(*p),
        ProposalMove::Unchanged(p) => Err(not_open(&p)),
        ProposalMove::NotFound => Err(FactoryError::not_found("proposal", id)),
    }
}

/// Link the factory created from a claimed proposal.
pub fn link(db: &Database, id: &str, factory_id: &str) -> Result<()> {
    db.link_factory_proposal(id, factory_id)?;
    Ok(())
}

/// Give back a claim whose creation failed: the proposal is `open` again.
pub fn release(db: &Database, id: &str) -> Result<()> {
    db.reopen_factory_proposal(id)?;
    Ok(())
}

#[cfg(test)]
#[path = "proposal/tests.rs"]
mod tests;
