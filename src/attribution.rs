//! Who did what in a chat (issue #1127, relay phase 2).
//!
//! Every prompt, steer, answer and approval that a paired device or a
//! relayed session sends is recorded with its author in
//! `chat_attributions`. The local user (the GUI, the CLI, the scheduler)
//! records nothing: an action without a row is theirs, which is also how
//! everything from before this table reads.
//!
//! The author always comes from the authenticated caller
//! ([`CallerContext`]), never from request params, so a guest cannot
//! claim to be someone else. For relay authors the identity is the
//! verified account fingerprint; the relay-supplied account name is kept
//! only as an unverified label.
//!
//! The transports call [`normalize_params`] before the role check, then
//! [`claim`] once the call is authorized and [`Pending::finish`] after the
//! host ran it.

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::db::{AttributionRow, ClaimMessageError, Database};
use crate::model::{Author, ChatMessage};
use crate::remote_access::CallerContext;

/// Setting (`"true"` / absent) that lets the agent's prompt name who sent
/// it. Off by default. Under the `relay_` prefix, so no remote caller can
/// turn it on ([`crate::remote_access::PROTECTED_SETTING_PREFIXES`]).
pub const AGENT_CONTEXT_SETTING: &str = "relay_name_authors_for_agent";

/// Longest name the agent context carries.
const MAX_NAME_CHARS: usize = 48;

/// What an attributed call did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Prompt,
    Steer,
    Answer,
    Approval,
    PlanApproval,
}

impl Action {
    pub fn as_str(self) -> &'static str {
        match self {
            Action::Prompt => "prompt",
            Action::Steer => "steer",
            Action::Answer => "answer",
            Action::Approval => "approval",
            Action::PlanApproval => "plan_approval",
        }
    }

    /// The action a remote method performs, if it is attributed.
    pub fn of_method(method: &str) -> Option<Self> {
        match method {
            "send_chat_message" => Some(Action::Prompt),
            "steer_queued_chat_message" => Some(Action::Steer),
            "submit_agent_answer" => Some(Action::Answer),
            "submit_agent_approval" => Some(Action::Approval),
            "submit_plan_approval" => Some(Action::PlanApproval),
            _ => None,
        }
    }

    /// Prompts and steers create a chat message; the others resolve a
    /// tool call.
    fn creates_message(self) -> bool {
        matches!(self, Action::Prompt | Action::Steer)
    }
}

impl Author {
    /// The author of a remote caller's actions.
    pub fn from_caller(caller: &CallerContext) -> Self {
        match (&caller.account_id, &caller.device_id) {
            (Some(account_id), Some(device_id)) => Author::Relay {
                account_id: account_id.clone(),
                account_fingerprint: caller.account_fingerprint.clone().unwrap_or_default(),
                device_id: device_id.clone(),
                device_name: caller.client_name.clone(),
                display_name: caller.display_name.clone(),
                own_account: caller.own_account,
            },
            _ => Author::PairedDevice {
                device_name: caller.client_name.clone(),
            },
        }
    }

    /// One line for the agent's prompt naming this author. Every name in
    /// it is reduced to plain printable text first: the relay-supplied
    /// name in particular is untrusted input.
    pub fn agent_context_line(&self) -> String {
        match self {
            Author::PairedDevice { device_name } => format!(
                "[Claudette: this message was sent from the paired device \"{}\", not by the \
                 person at this computer.]",
                clean_name(device_name)
            ),
            Author::Relay {
                account_fingerprint,
                device_name,
                display_name,
                own_account,
                ..
            } => {
                let fingerprint = clean_name(&short_fingerprint(account_fingerprint));
                let device = clean_name(device_name);
                if *own_account {
                    format!(
                        "[Claudette: this message was sent from \"{device}\", another device \
                         of this computer's own account, not by the person at this computer.]"
                    )
                } else {
                    let who = match display_name.as_deref().map(clean_name) {
                        Some(name) if !name.is_empty() => format!(
                            "\"{name}\" (a name supplied by the relay and not verified; account \
                             fingerprint {fingerprint})"
                        ),
                        _ => format!("the account with fingerprint {fingerprint}"),
                    };
                    format!(
                        "[Claudette: this message was sent by {who} from their device \
                         \"{device}\", not by the person at this computer.]"
                    )
                }
            }
        }
    }

    fn kind_str(&self) -> &'static str {
        match self {
            Author::PairedDevice { .. } => "paired_device",
            Author::Relay { .. } => "relay",
        }
    }
}

/// The start of a fingerprint, enough to tell accounts apart at a glance:
/// its first three groups, or 16 characters if it has none.
fn short_fingerprint(fingerprint: &str) -> String {
    let groups: Vec<&str> = fingerprint.split_whitespace().collect();
    if groups.len() > 1 {
        groups.iter().take(3).copied().collect::<Vec<_>>().join(" ")
    } else {
        fingerprint.chars().take(16).collect()
    }
}

/// `name` as plain text safe to put in a prompt: control characters
/// (newlines included), quotes, brackets and backslashes dropped, runs of
/// whitespace collapsed, at most [`MAX_NAME_CHARS`] characters.
pub fn clean_name(name: &str) -> String {
    let kept: String = name
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|c| !c.is_control() && !matches!(c, '"' | '[' | ']' | '\\' | '`'))
        .collect();
    kept.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(MAX_NAME_CHARS)
        .collect()
}

fn str_of<'a>(params: &'a Value, key: &str) -> Option<&'a str> {
    params
        .get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
}

/// Give an attributed prompt or steer a message id before it is checked,
/// so its author can be recorded against the message it creates. Hosts
/// read `message_id` (the desktop also `messageId`); the id a client sent
/// is kept, a fresh one is set when it sent none, and only `message_id`
/// is left so every host reads the same one.
pub fn normalize_params(method: &str, params: &mut Value) {
    if !Action::of_method(method).is_some_and(Action::creates_message) {
        return;
    }
    if !params.is_object() {
        return;
    }
    let id = str_of(params, "message_id")
        .or_else(|| str_of(params, "messageId"))
        .map(String::from)
        .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
    if let Some(obj) = params.as_object_mut() {
        obj.remove("messageId");
        obj.insert("message_id".into(), Value::String(id));
    }
}

/// Why an attributed call was refused before it ran.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClaimError {
    /// The message id is already used by another message.
    MessageIdTaken,
    /// The host's database could not record the author.
    Unrecorded(String),
}

impl std::fmt::Display for ClaimError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ClaimError::MessageIdTaken => f.write_str("That message id is already in use"),
            ClaimError::Unrecorded(e) => write!(f, "Could not record who sent this: {e}"),
        }
    }
}

/// An attributed call between [`claim`] and [`Pending::finish`].
#[derive(Debug)]
pub struct Pending {
    db_path: PathBuf,
    row: AttributionRow,
}

fn row_for(author: &Author, chat: &str, action: Action) -> AttributionRow {
    let mut row = AttributionRow {
        chat_session_id: chat.to_string(),
        action: action.as_str().to_string(),
        message_id: None,
        tool_use_id: None,
        author_kind: author.kind_str().to_string(),
        session_id: None,
        device_name: String::new(),
        account_id: None,
        account_fingerprint: None,
        device_id: None,
        display_name: None,
        own_account: false,
    };
    match author {
        Author::PairedDevice { device_name } => row.device_name = device_name.clone(),
        Author::Relay {
            account_id,
            account_fingerprint,
            device_id,
            device_name,
            display_name,
            own_account,
        } => {
            row.device_name = device_name.clone();
            row.account_id = Some(account_id.clone());
            row.account_fingerprint = Some(account_fingerprint.clone());
            row.device_id = Some(device_id.clone());
            row.display_name = display_name.clone();
            row.own_account = *own_account;
        }
    }
    row
}

/// The author a stored row names.
pub fn author_of_row(row: &AttributionRow) -> Author {
    match row.author_kind.as_str() {
        "relay" => Author::Relay {
            account_id: row.account_id.clone().unwrap_or_default(),
            account_fingerprint: row.account_fingerprint.clone().unwrap_or_default(),
            device_id: row.device_id.clone().unwrap_or_default(),
            device_name: row.device_name.clone(),
            display_name: row.display_name.clone(),
            own_account: row.own_account,
        },
        _ => Author::PairedDevice {
            device_name: row.device_name.clone(),
        },
    }
}

/// Start attributing an authorized remote call. `chat` is the chat the
/// host acts on, read as that host reads it. Prompts and steers record
/// their author now, before the message exists, so the message is never
/// seen without it; answers and approvals are recorded by
/// [`Pending::finish`] once they succeeded. `Ok(None)`: not an attributed
/// call (or no chat named, which the host refuses anyway).
pub fn claim(
    db_path: &Path,
    caller: &CallerContext,
    method: &str,
    params: &Value,
    chat: Option<&str>,
) -> Result<Option<Pending>, ClaimError> {
    let Some(action) = Action::of_method(method) else {
        return Ok(None);
    };
    let Some(chat) = chat.filter(|c| !c.is_empty()) else {
        return Ok(None);
    };
    let author = Author::from_caller(caller);
    let mut row = row_for(&author, chat, action);
    row.session_id = Some(caller.session_id.clone());
    if action.creates_message() {
        let Some(message_id) = str_of(params, "message_id") else {
            // `normalize_params` always sets one; fail closed.
            return Err(ClaimError::Unrecorded("no message id".into()));
        };
        row.message_id = Some(message_id.to_string());
        let db = Database::open(db_path).map_err(|e| ClaimError::Unrecorded(e.to_string()))?;
        match db.claim_message_attribution(&row) {
            Ok(()) => {}
            Err(ClaimMessageError::Taken) => return Err(ClaimError::MessageIdTaken),
            // A chat that does not exist fails its foreign key: the host
            // refuses the call too, so let it give its own error.
            Err(ClaimMessageError::Db(rusqlite::Error::SqliteFailure(e, _)))
                if e.code == rusqlite::ErrorCode::ConstraintViolation =>
            {
                return Ok(None);
            }
            Err(ClaimMessageError::Db(e)) => return Err(ClaimError::Unrecorded(e.to_string())),
        }
    } else {
        let Some(tool_use_id) =
            str_of(params, "tool_use_id").or_else(|| str_of(params, "toolUseId"))
        else {
            return Ok(None);
        };
        row.tool_use_id = Some(tool_use_id.to_string());
    }
    Ok(Some(Pending {
        db_path: db_path.to_path_buf(),
        row,
    }))
}

impl Pending {
    /// Finish after the host ran the call: record an answer or approval
    /// that succeeded, or drop the claim of a prompt that failed before
    /// its message was written. A prompt or steer that succeeded keeps its
    /// claim even if its message is not written yet: a host may queue a
    /// steer and write it when the current turn ends. Failures are logged,
    /// not returned: the action already happened (or did not), whatever
    /// the record says.
    pub fn finish(self, succeeded: bool) {
        let db = match Database::open(&self.db_path) {
            Ok(db) => db,
            Err(e) => {
                tracing::warn!(target: "claudette::attribution", error = %e, "could not open the database to record an author");
                return;
            }
        };
        let result = match (&self.row.message_id, succeeded) {
            (Some(_), true) => Ok(()),
            (Some(message_id), false) => db.release_unused_message_attribution(message_id),
            (None, true) => db.record_tool_attribution(&self.row),
            (None, false) => Ok(()),
        };
        if let Err(e) = result {
            tracing::warn!(target: "claudette::attribution", error = %e, action = %self.row.action, "could not record an author");
        }
    }
}

/// Fill in [`ChatMessage::author`] for `messages` from the database. Ones
/// without an attribution stay `None` (the local user).
pub fn attach_authors(db: &Database, messages: &mut [ChatMessage]) {
    let ids: Vec<&str> = messages.iter().map(|m| m.id.as_str()).collect();
    let rows = match db.message_attributions(&ids) {
        Ok(rows) => rows,
        Err(e) => {
            tracing::warn!(target: "claudette::attribution", error = %e, "could not read message authors");
            return;
        }
    };
    for message in messages.iter_mut() {
        if let Some(row) = rows.get(&message.id) {
            message.author = Some(author_of_row(row));
        }
    }
}

/// Whether the agent's prompt should name who sent it.
pub fn agent_context_enabled(db: &Database) -> bool {
    db.get_app_setting(AGENT_CONTEXT_SETTING)
        .ok()
        .flatten()
        .is_some_and(|v| v == "true")
}

/// `prompt` with a line naming its author in front, when the message
/// `message_id` came from another device and the user turned
/// [`AGENT_CONTEXT_SETTING`] on. Unchanged otherwise. Only the agent sees
/// the line; the stored message stays as sent.
pub fn with_agent_context(db: &Database, message_id: &str, prompt: String) -> String {
    if !agent_context_enabled(db) {
        return prompt;
    }
    match db.message_attributions(&[message_id]) {
        Ok(rows) => match rows.get(message_id) {
            Some(row) => format!("{}\n\n{prompt}", author_of_row(row).agent_context_line()),
            None => prompt,
        },
        Err(e) => {
            tracing::warn!(target: "claudette::attribution", error = %e, "could not read a message's author");
            prompt
        }
    }
}

#[cfg(test)]
mod tests;
