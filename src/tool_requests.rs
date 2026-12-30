//! What to do with a Claude tool request (`can_use_tool`) that is not itself a
//! question or a plan: answer it, or ask the user.
//!
//! The desktop app and the WSS server both route such requests. They share
//! this decision, and the wording of a refusal, so they cannot drift apart.

use serde_json::{Value, json};

use crate::chat::build_permission_response;
use crate::db::Database;
use crate::permissions::is_standard_tools;

/// The outcome of [`decide`].
#[derive(Debug, Clone, PartialEq)]
pub enum ToolRequestDecision {
    /// Send this response now.
    Answer(Value),
    /// Hold the request until somebody approves or denies it.
    AskUser,
}

/// The state of the session that sent the request.
#[derive(Debug, Clone, Copy)]
pub struct ToolRequestContext<'a> {
    /// The tool list the process was spawned with, which identifies its level.
    pub allowed_tools: &'a [String],
    pub plan_mode: bool,
    /// The agent has presented its plan, so plan mode no longer applies.
    pub exited_plan: bool,
    /// Somebody may answer; see [`session_can_ask`].
    pub can_ask: bool,
}

/// Ask only in a `standard` session outside plan mode that somebody can
/// answer. Everything else is settled at once by [`build_permission_response`]:
/// `full` allows; `readonly`, `review`, an unknown tool list and active plan
/// mode deny.
pub fn decide(ctx: ToolRequestContext<'_>, tool_name: &str, input: &Value) -> ToolRequestDecision {
    let plan_active = ctx.plan_mode && !ctx.exited_plan;
    if ctx.can_ask
        && !plan_active
        && is_standard_tools(ctx.allowed_tools)
        && can_be_shown(tool_name, input)
    {
        return ToolRequestDecision::AskUser;
    }
    ToolRequestDecision::Answer(build_permission_response(
        ctx.allowed_tools,
        ctx.plan_mode,
        ctx.exited_plan,
        tool_name,
        input,
    ))
}

/// Nobody can judge a Bash request without its command.
fn can_be_shown(tool_name: &str, input: &Value) -> bool {
    tool_name != "Bash"
        || input
            .get("command")
            .and_then(Value::as_str)
            .is_some_and(|command| !command.trim().is_empty())
}

/// Whether somebody may be there to answer a tool request from this session.
///
/// False for a workflow bot, and while a routine's prompt is the latest one:
/// both run unattended and would wait forever. A person who then writes in
/// the routine's chat makes it a conversation again. True for a factory
/// worker, whose requests go to its lead.
pub fn session_can_ask(db: &Database, chat_session_id: &str) -> rusqlite::Result<bool> {
    if db.workflow_session_bot(chat_session_id)?.is_some() {
        return Ok(false);
    }
    Ok(!db.last_prompt_was_scheduled(chat_session_id)?)
}

/// [`session_can_ask`] for a request to `tool_name`, from the database at
/// `db_path`. Fails closed: if it cannot be read, the request is not held.
pub fn can_ask(db_path: &std::path::Path, chat_session_id: &str) -> bool {
    Database::open(db_path)
        .and_then(|db| session_can_ask(&db, chat_session_id))
        .unwrap_or_else(|error| {
            tracing::warn!(
                target: "claudette::chat",
                chat_session_id = %chat_session_id,
                %error,
                "cannot tell whether a tool request can be put to the user"
            );
            false
        })
}

/// Whether a held request is approved or denied, rather than answered like a
/// question. True for every tool but `AskUserQuestion`.
pub fn is_approval_request(tool_name: &str) -> bool {
    tool_name != "AskUserQuestion"
}

/// The reply for a held tool request that was not approved.
pub fn denied_response(tool_name: &str, reason: Option<&str>) -> Value {
    let message = match reason.map(str::trim).filter(|r| !r.is_empty()) {
        Some(reason) => format!("This {tool_name} request was not approved: {reason}"),
        None => format!(
            "The user declined this {tool_name} request. Don't retry it or look for another way \
             to do the same thing unless they ask."
        ),
    };
    json!({ "behavior": "deny", "message": message })
}

#[cfg(test)]
#[path = "tool_requests_tests.rs"]
mod tests;
