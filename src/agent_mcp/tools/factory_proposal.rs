//! `propose_factory`: the one factory tool an ordinary chat gets. It draws
//! a proposal card in the chat and nothing else; agents propose, people
//! start. Budget and permissions are not arguments: they are the owner's.
//!
//! Like `tools::factory`, this is an authorization boundary: the caller is
//! the chat session the MCP bridge belongs to, never an argument. The tool
//! is listed only to ordinary chats ([`listing`]), and a call from any
//! other session, or from a chat whose owner declined a proposal, is
//! refused with a `{code, message}` error ([`propose`]). It is not one of
//! `tools::factory`'s tools (`is_factory_tool` is false for it), so no
//! factory member ever sees it, and its only write is the proposal row
//! (`factory::proposal`); it has no path to creating a factory.

use serde::Deserialize;
use serde_json::{Value, json};

use crate::db::Database;
use crate::factory::proposal::{self, ProposeError, Refusal};
use crate::model::TaskRisk;
use crate::model::factory_proposal::{FactoryProposal, ProposalPayload, ProposedTask};

use super::factory::ToolError;
use super::serde_helpers::{
    has_null_array_element, null_array_element_hint, null_as_default, vec_or_json_string,
};

pub const NAME: &str = "propose_factory";

/// The tools this module adds for an ordinary chat.
pub const PROPOSAL_TOOLS: &[&str] = &[NAME];

/// What the agent is told after a proposal is stored.
pub const SHOWN_MESSAGE: &str = "Shown to the owner. Nothing has started; the owner decides.";

/// Codes this module returns besides `FactoryError` codes.
pub mod codes {
    /// The calling session is, or was, part of a factory.
    pub const NOT_AN_ORDINARY_CHAT: &str = "not_an_ordinary_chat";
    /// The owner dismissed a proposal in this chat.
    pub const PROPOSAL_DECLINED: &str = "proposal_declined";
    pub const ALL: &[&str] = &[NOT_AN_ORDINARY_CHAT, PROPOSAL_DECLINED];
}

/// The `tools/list` entry.
pub fn definition() -> Value {
    json!({
        "name": NAME,
        "description": "Propose running this work as a Claudette factory: a lead agent that \
            works a backlog through parallel worker agents, each in its own workspace, with \
            reviews and the owner's approval. Call it when the work splits into several \
            independent tasks (separate files or areas) that would take long one after \
            another in this chat. It only draws a proposal card in this chat; nothing starts \
            and nothing is spent. The owner decides, and sets the budget and permissions \
            themselves. If the owner chooses to keep working here, do not propose again in \
            this chat unless they ask.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "goal": { "type": "string", "description": "What the factory should achieve, in a few sentences." },
                "name": { "type": "string", "description": "Optional short name for the factory." },
                "tasks": {
                    "type": "array",
                    "description": "The draft plan, 1 to 50 tasks, in order.",
                    "minItems": 1,
                    "maxItems": 50,
                    "items": {
                        "type": "object",
                        "properties": {
                            "title": { "type": "string" },
                            "spec": { "type": "string", "description": "What to do, in markdown." },
                            "acceptance": { "type": "array", "items": { "type": "string" } },
                            "risk": { "type": "string", "enum": ["routine", "risky"] },
                            "depends_on": {
                                "type": "array",
                                "description": "Positions (0-based) of other tasks in this list that must finish first.",
                                "items": { "type": "integer", "minimum": 0 }
                            },
                            "hot_files": {
                                "type": "array",
                                "description": "Repo-relative paths the task is likely to change.",
                                "items": { "type": "string" }
                            }
                        },
                        "required": ["title"]
                    }
                },
                "reason": { "type": "string", "description": "One or two sentences on why this work splits well." },
                "max_workers": { "type": "integer", "minimum": 1, "description": "A suggested number of parallel workers; the owner decides." }
            },
            "required": ["goal", "tasks", "reason"]
        }
    })
}

/// `tools/list` for `chat_session_id`: [`definition`] for an ordinary
/// chat, nothing for anyone else. A dismissal does not unlist it (a harness
/// lists tools once per process); calling it is then refused.
pub fn listing(db: &Database, chat_session_id: &str) -> Result<Vec<Value>, ToolError> {
    if proposal::is_ordinary_chat(db, chat_session_id)? {
        Ok(vec![definition()])
    } else {
        Ok(Vec::new())
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct TaskArgs {
    title: String,
    #[serde(default, deserialize_with = "null_as_default")]
    spec: String,
    #[serde(default, deserialize_with = "null_as_default")]
    acceptance: Vec<String>,
    #[serde(default)]
    risk: Option<TaskRisk>,
    #[serde(default, deserialize_with = "null_as_default")]
    depends_on: Vec<usize>,
    #[serde(default, deserialize_with = "null_as_default")]
    hot_files: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    goal: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(deserialize_with = "vec_or_json_string")]
    tasks: Vec<TaskArgs>,
    reason: String,
    #[serde(default)]
    max_workers: Option<i64>,
}

fn refused(r: Refusal) -> ToolError {
    match r {
        Refusal::FactoryMember => ToolError::new(
            codes::NOT_AN_ORDINARY_CHAT,
            "propose_factory is for ordinary chats; this session is part of a factory",
        ),
        Refusal::Declined => ToolError::new(
            codes::PROPOSAL_DECLINED,
            "the owner declined a factory in this chat and chose to keep working here; \
             do not propose one again unless the owner asks",
        ),
    }
}

/// Parse the arguments. Unknown fields (a budget, permissions) are refused.
fn parse(args: Value) -> Result<ProposalPayload, ToolError> {
    let args = if args.is_null() { json!({}) } else { args };
    let null_task_elements = has_null_array_element(&args, "tasks");
    let a: Args = serde_json::from_value(args).map_err(|e| {
        let hint = if null_task_elements {
            null_array_element_hint("tasks")
        } else {
            String::new()
        };
        ToolError::new("invalid", format!("{NAME}: invalid arguments: {e}{hint}"))
    })?;
    Ok(ProposalPayload {
        goal: a.goal,
        name: a.name,
        tasks: a
            .tasks
            .into_iter()
            .map(|t| ProposedTask {
                title: t.title,
                spec: t.spec,
                acceptance: t.acceptance,
                risk: t.risk,
                depends_on: t.depends_on,
                hot_files: t.hot_files,
            })
            .collect(),
        reason: a.reason,
        max_workers: a.max_workers,
    })
}

/// A `propose_factory` call from `chat_session_id`. Order: the caller (a
/// refused caller learns nothing about argument shapes), then the
/// arguments, then the setup checks. Writes only the proposal row.
pub fn propose(
    db: &Database,
    chat_session_id: &str,
    args: Value,
) -> Result<FactoryProposal, ToolError> {
    if let Some(r) = proposal::refusal(db, chat_session_id)? {
        return Err(refused(r));
    }
    let payload = parse(args)?;
    proposal::propose(db, chat_session_id, payload).map_err(|e| match e {
        ProposeError::Refused(r) => refused(r),
        ProposeError::Factory(e) => e.into(),
    })
}

/// What the agent gets back.
pub fn result(p: &FactoryProposal) -> Value {
    json!({ "message": SHOWN_MESSAGE, "proposal_id": p.id })
}

#[cfg(test)]
#[path = "factory_proposal/tests.rs"]
mod tests;
