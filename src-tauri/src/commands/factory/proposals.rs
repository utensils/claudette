//! Factory proposals as the app runs them: the `propose_factory` tool call
//! from a chat's MCP bridge, its `tools/list` entry, the owner's answers
//! (Tauri commands and IPC methods), and accepting one through
//! `create_factory` with `proposal_id`.
//!
//! Policy lives in `claudette::factory::proposal` and
//! `claudette::agent_mcp::tools::factory_proposal`. Nothing here creates a
//! factory: accepting is `create_factory`, which the owner's sheet or CLI
//! calls.

use std::path::Path;

use serde_json::{Value, json};
use tauri::{AppHandle, Emitter, State};

use claudette::agent_mcp::protocol::BridgeResponse;
use claudette::agent_mcp::tools::factory::ToolError;
use claudette::agent_mcp::tools::factory_proposal as tool;
use claudette::db::Database;
use claudette::factory::FactoryError;
use claudette::factory::proposal;
use claudette::model::factory_proposal::{FactoryProposal, ProposalStatus};

use super::manage::{CmdResult, CommandError, FactoryHost, open_db};
use crate::state::AppState;

/// Emitted with the new [`FactoryProposal`] when an agent proposes a
/// factory, so the chat draws its card.
pub const FACTORY_PROPOSAL_CREATED_EVENT: &str = "factory-proposal-created";
/// Emitted with the [`FactoryProposal`] after the owner dismisses or
/// accepts one, so an open card updates.
pub const FACTORY_PROPOSAL_UPDATED_EVENT: &str = "factory-proposal-updated";

// ----- the agent's side -----

/// `tools/list`: `listed` (the factory tools `chat_session_id` may use),
/// plus `propose_factory` for an ordinary chat.
pub(crate) fn add_proposal_tool(
    listed: BridgeResponse,
    db_path: &Path,
    chat_session_id: &str,
) -> BridgeResponse {
    with_proposal_tool(
        listed,
        &super::host::app_runtime().membership,
        db_path,
        chat_session_id,
    )
}

/// `tools/list`: add `propose_factory` to `listed` (the factory tools'
/// reply) when `chat_session_id` is an ordinary chat. While no factory run
/// was ever written every chat is ordinary, and no database is opened. A
/// failure adds nothing and keeps `listed`.
pub(crate) fn with_proposal_tool(
    mut listed: BridgeResponse,
    membership: &claudette::factory::membership::Membership,
    db_path: &Path,
    chat_session_id: &str,
) -> BridgeResponse {
    let Some(Value::Array(tools)) = listed.data.as_mut() else {
        return listed;
    };
    let extra = if !membership.may_have_any_run() {
        Ok(vec![tool::definition()])
    } else {
        Database::open(db_path)
            .map_err(ToolError::from)
            .and_then(|db| tool::listing(&db, chat_session_id))
    };
    match extra {
        Ok(extra) => tools.extend(extra),
        Err(e) => tracing::warn!(
            target: "claudette::agent_mcp",
            chat_session_id,
            error = %e,
            "could not list propose_factory"
        ),
    }
    listed
}

/// The `propose_factory` call itself, without the app: store the proposal.
pub(crate) fn propose_in(
    db_path: &Path,
    chat_session_id: &str,
    arguments: Value,
) -> Result<FactoryProposal, ToolError> {
    let db = Database::open(db_path)?;
    tool::propose(&db, chat_session_id, arguments)
}

/// A `propose_factory` call from `chat_session_id`'s bridge: store the
/// proposal and emit [`FACTORY_PROPOSAL_CREATED_EVENT`]. Nothing starts.
pub(crate) fn propose(
    app: &AppHandle,
    db_path: &Path,
    chat_session_id: &str,
    arguments: Value,
) -> BridgeResponse {
    match propose_in(db_path, chat_session_id, arguments) {
        Ok(p) => {
            tracing::info!(
                target: "claudette::agent_mcp",
                mcp_tool = tool::NAME,
                chat_session_id,
                proposal_id = %p.id,
                "factory proposal recorded"
            );
            let _ = app.emit(FACTORY_PROPOSAL_CREATED_EVENT, &p);
            BridgeResponse::data(tool::SHOWN_MESSAGE, tool::result(&p))
        }
        Err(e) => {
            tracing::info!(
                target: "claudette::agent_mcp",
                mcp_tool = tool::NAME,
                chat_session_id,
                code = %e.code,
                "factory proposal refused"
            );
            BridgeResponse::err(e.to_json_string())
        }
    }
}

// ----- accepting through create_factory -----

/// Refuse a `proposal_id` that cannot be accepted by a setup in
/// `repository_id`: missing, not open, or of another repository. Read
/// only; the claim happens in [`ClaimedProposal::claim`].
pub(crate) fn check_acceptable(db: &Database, id: &str, repository_id: &str) -> CmdResult<()> {
    let p = proposal::get(db, id)?;
    if p.repository_id != repository_id {
        return Err(
            FactoryError::Invalid(format!("proposal {id} belongs to another repository")).into(),
        );
    }
    if p.status != ProposalStatus::Open {
        return Err(FactoryError::Invalid(format!(
            "proposal {id} is already {}",
            p.status.as_str()
        ))
        .into());
    }
    Ok(())
}

/// A proposal a creation has claimed (`open` -> `accepted`). Dropped
/// without [`Self::link`], it is given back (`open` again), so a creation
/// that fails at any step leaves the proposal acceptable.
pub(crate) struct ClaimedProposal<'a, H: FactoryHost> {
    host: &'a H,
    id: Option<String>,
}

impl<'a, H: FactoryHost> ClaimedProposal<'a, H> {
    /// Claim `id` (when set), once. A second claim is refused.
    pub(crate) fn claim(
        host: &'a H,
        db: &Database,
        id: Option<&str>,
        repository_id: &str,
    ) -> CmdResult<Self> {
        if let Some(id) = id {
            proposal::claim_for_create(db, id, repository_id)?;
        }
        Ok(Self {
            host,
            id: id.map(str::to_string),
        })
    }

    /// The factory exists: link it. Best effort (the proposal stays
    /// `accepted` either way).
    pub(crate) fn link(&mut self, factory_id: &str) {
        let Some(id) = self.id.take() else {
            return;
        };
        super::manage::best_effort(factory_id, "link the accepted proposal", || {
            proposal::link(&open_db(self.host.db_path())?, &id, factory_id)?;
            Ok(())
        });
    }
}

impl<H: FactoryHost> Drop for ClaimedProposal<'_, H> {
    fn drop(&mut self) {
        let Some(id) = self.id.take() else {
            return;
        };
        let released = open_db(self.host.db_path()).and_then(|db| Ok(proposal::release(&db, &id)?));
        if let Err(e) = released {
            tracing::error!(
                target: "claudette::factory",
                proposal_id = %id,
                error = %e,
                "could not reopen the proposal of a failed creation"
            );
        }
    }
}

// ----- the owner's answers -----

pub(crate) fn get_factory_proposal_in(db: &Database, id: &str) -> CmdResult<FactoryProposal> {
    Ok(proposal::get(db, id)?)
}

pub(crate) fn list_factory_proposals_in(
    db: &Database,
    chat_session_id: &str,
) -> CmdResult<Vec<FactoryProposal>> {
    Ok(proposal::list(db, chat_session_id)?)
}

/// "Keep working here".
pub(crate) fn dismiss_factory_proposal_in(db: &Database, id: &str) -> CmdResult<FactoryProposal> {
    Ok(proposal::dismiss(db, id)?)
}

/// The owner's `/factory` in this chat: the agent may propose again.
pub(crate) fn clear_factory_proposal_refusal_in(
    db: &Database,
    chat_session_id: &str,
) -> CmdResult<usize> {
    Ok(proposal::clear_refusal(db, chat_session_id)?)
}

fn open_state(state: &AppState) -> CmdResult<Database> {
    open_db(&state.db_path)
}

#[tauri::command]
pub async fn get_factory_proposal(
    id: String,
    state: State<'_, AppState>,
) -> CmdResult<FactoryProposal> {
    get_factory_proposal_in(&open_state(&state)?, &id)
}

#[tauri::command]
pub async fn list_factory_proposals(
    chat_session_id: String,
    state: State<'_, AppState>,
) -> CmdResult<Vec<FactoryProposal>> {
    list_factory_proposals_in(&open_state(&state)?, &chat_session_id)
}

#[tauri::command]
pub async fn dismiss_factory_proposal(
    id: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<FactoryProposal> {
    let p = dismiss_factory_proposal_in(&open_state(&state)?, &id)?;
    let _ = app.emit(FACTORY_PROPOSAL_UPDATED_EVENT, &p);
    Ok(p)
}

#[tauri::command]
pub async fn clear_factory_proposal_refusal(
    chat_session_id: String,
    state: State<'_, AppState>,
) -> CmdResult<usize> {
    clear_factory_proposal_refusal_in(&open_state(&state)?, &chat_session_id)
}

// ----- IPC (the CLI and paired remote clients) -----

/// The IPC methods of this module, advertised in `capabilities`.
pub(crate) const IPC_METHODS: &[&str] = &[
    "factory_proposal_get",
    "factory_proposal_list",
    "factory_proposal_dismiss",
    "factory_proposal_clear_refusal",
];

/// Run one of [`IPC_METHODS`]. `None` for any other method. Dismissing
/// and clearing a refusal are the owner's: an agent caller
/// (`caller_session_id`) is refused, so an agent cannot clear its own
/// refusal.
/// `on_dismissed` is told about a dismissed proposal (the app emits
/// [`FACTORY_PROPOSAL_UPDATED_EVENT`]).
pub(crate) fn ipc(
    db_path: &Path,
    method: &str,
    p: &Value,
    on_dismissed: &dyn Fn(&FactoryProposal),
) -> Option<CmdResult<Value>> {
    if !IPC_METHODS.contains(&method) {
        return None;
    }
    let from_agent = super::ipc::from_an_agent(p);
    let s = |key: &str| -> CmdResult<String> {
        p.get(key)
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| FactoryError::Invalid(format!("missing `{key}`")).into())
    };
    let run = || -> CmdResult<Value> {
        if from_agent
            && matches!(
                method,
                "factory_proposal_dismiss" | "factory_proposal_clear_refusal"
            )
        {
            return Err(CommandError::new(
                super::ipc::OWNER_ONLY,
                super::ipc::OWNER_ONLY_MESSAGE,
            ));
        }
        let db = open_db(db_path)?;
        let v = match method {
            "factory_proposal_get" => json!(get_factory_proposal_in(&db, &s("id")?)?),
            "factory_proposal_list" => {
                json!(list_factory_proposals_in(&db, &s("chat_session_id")?)?)
            }
            "factory_proposal_dismiss" => {
                let dismissed = dismiss_factory_proposal_in(&db, &s("id")?)?;
                on_dismissed(&dismissed);
                json!(dismissed)
            }
            "factory_proposal_clear_refusal" => json!({
                "cleared": clear_factory_proposal_refusal_in(&db, &s("chat_session_id")?)?
            }),
            _ => unreachable!("checked against IPC_METHODS"),
        };
        Ok(v)
    };
    Some(run())
}

#[cfg(test)]
#[path = "proposals/tests.rs"]
mod tests;
