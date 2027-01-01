//! Who did what in a chat (issue #1127, relay phase 2).
//!
//! Every prompt, steer, answer and approval that a paired device or a
//! relayed session sends is recorded with its author in
//! `chat_attributions`, and so is a chat renamed by one that is not the
//! owner's, or by the agent of another chat. The local user (the GUI, the CLI, the scheduler)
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
//!
//! A client that got no reply sends its prompt again under the same
//! `message_id`. [`claim`] tells such a retry apart from someone taking
//! the id: see [`ClaimError`].

pub mod carry_over;
pub mod owners_words;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError};

use serde_json::Value;

use crate::db::{AttributionRow, ClaimMessageError, Database};
use crate::model::{Author, ChatMessage, ChatRole};
use crate::ops::photos::SEND_IN_PROGRESS;
use crate::remote_access::CallerContext;

/// Setting (`"true"` / absent) that lets the agent's prompt name who sent
/// it. Off by default. Under the `relay_` prefix, so no remote caller can
/// turn it on ([`crate::remote_access::PROTECTED_SETTING_PREFIXES`]).
pub const AGENT_CONTEXT_SETTING: &str = "relay_name_authors_for_agent";

/// Longest name the agent context carries.
const MAX_NAME_CHARS: usize = 48;

/// Longest device or account name stored for an author.
pub const MAX_STORED_NAME_CHARS: usize = 64;

/// What an attributed call did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Prompt,
    Steer,
    Answer,
    Approval,
    PlanApproval,
    Rename,
}

impl Action {
    pub fn as_str(self) -> &'static str {
        match self {
            Action::Prompt => "prompt",
            Action::Steer => "steer",
            Action::Answer => "answer",
            Action::Approval => "approval",
            Action::PlanApproval => "plan_approval",
            Action::Rename => "rename",
        }
    }

    /// The action a remote method performs, if it is attributed.
    pub fn of_method(method: &str) -> Option<Self> {
        match method {
            "send_chat_message" | "send_chat_photos" => Some(Action::Prompt),
            "steer_queued_chat_message" => Some(Action::Steer),
            "submit_agent_answer" => Some(Action::Answer),
            "submit_agent_approval" => Some(Action::Approval),
            "submit_plan_approval" => Some(Action::PlanApproval),
            "rename_chat_session" => Some(Action::Rename),
            _ => None,
        }
    }

    /// Prompts and steers create a chat message; the others do not.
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
                device_name: stored_name(&caller.client_name),
                display_name: caller
                    .display_name
                    .as_deref()
                    .map(stored_name)
                    .filter(|n| !n.is_empty()),
                own_account: caller.own_account,
            },
            _ => Author::PairedDevice {
                device_name: stored_name(&caller.client_name),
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
            Author::Other => "[Claudette: this message was sent from another device, not by \
                 the person at this computer.]"
                .to_string(),
        }
    }

    fn kind_str(&self) -> &'static str {
        match self {
            Author::PairedDevice { .. } => "paired_device",
            Author::Relay { .. } => "relay",
            // Never recorded: `from_caller` does not produce it, and the
            // database refuses kinds it does not know.
            Author::Other => "other",
        }
    }
}

/// Unicode format characters (bidi controls and isolates, zero-width
/// characters, the BOM, tag characters): invisible, and able to make a
/// name display as something else.
fn is_format_char(c: char) -> bool {
    matches!(
        c,
        '\u{00AD}'
            | '\u{061C}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{206F}'
            | '\u{FEFF}'
            | '\u{FFF9}'..='\u{FFFB}'
            | '\u{E0001}'
            | '\u{E0020}'..='\u{E007F}'
    )
}

/// A device or account name as stored for an author: control and format
/// characters dropped, whitespace collapsed, at most
/// [`MAX_STORED_NAME_CHARS`] characters.
pub fn stored_name(name: &str) -> String {
    let kept: String = name
        .chars()
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .filter(|c| !c.is_control() && !is_format_char(*c))
        .collect();
    kept.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(MAX_STORED_NAME_CHARS)
        .collect()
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
        .filter(|c| {
            !c.is_control() && !is_format_char(*c) && !matches!(c, '"' | '[' | ']' | '\\' | '`')
        })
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
    /// The same sender's message is already stored in this chat: a retry
    /// of a send that landed. Clients read this text as "already sent".
    AlreadyStored,
    /// The same sender's first send of this message is still running: the
    /// client keeps the id and tries again.
    InProgress,
    /// The message id is used by another chat or another sender. Says
    /// nothing about whose it is.
    MessageIdTaken,
    /// The host's database could not record the author.
    Unrecorded(String),
}

impl std::fmt::Display for ClaimError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            // The database's own text for a repeated id, which is what a
            // host answered before messages had authors. Phones already
            // released match on it (`messageId.ts`), so it is wire format.
            ClaimError::AlreadyStored => f.write_str("UNIQUE constraint failed: chat_messages.id"),
            // Phones match this one too.
            ClaimError::InProgress => f.write_str(SEND_IN_PROGRESS),
            ClaimError::MessageIdTaken => f.write_str("That message id is already in use"),
            ClaimError::Unrecorded(e) => write!(f, "Could not record who sent this: {e}"),
        }
    }
}

/// A prompt or steer this process is running now.
struct RunningSend {
    row: AttributionRow,
    /// A send that fails removes the message it stored, so a stored
    /// message says nothing until the send ends.
    unstores_on_failure: bool,
}

type RunningKey = (PathBuf, String);

/// The running sends by (database, message id). In memory on purpose: a
/// claim left in the database by a host that quit is not running, so a
/// retry may take it over.
static RUNNING: LazyLock<Mutex<HashMap<RunningKey, RunningSend>>> = LazyLock::new(Mutex::default);

fn running() -> MutexGuard<'static, HashMap<RunningKey, RunningSend>> {
    RUNNING.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Keeps a send listed in [`RUNNING`] until dropped, also when the call
/// is cancelled.
#[derive(Debug)]
struct RunningGuard(RunningKey);

impl Drop for RunningGuard {
    fn drop(&mut self) {
        running().remove(&self.0);
    }
}

/// Whether `a` and `b` are the same sender's in the same chat. A paired
/// device is known by its pairing, a relayed one by its account and
/// device; names prove nothing.
fn same_sender(a: &AttributionRow, b: &AttributionRow) -> bool {
    a.chat_session_id == b.chat_session_id
        && a.author_kind == b.author_kind
        && match a.author_kind.as_str() {
            "paired_device" => a.session_id.is_some() && a.session_id == b.session_id,
            "relay" => {
                a.device_id.is_some()
                    && a.device_id == b.device_id
                    && a.account_id == b.account_id
                    && a.account_fingerprint == b.account_fingerprint
            }
            _ => false,
        }
}

/// Claim `row`'s message id for a send that starts now. `Ok(None)`: the
/// chat does not exist.
fn claim_message(
    db_path: &Path,
    row: &AttributionRow,
    message_id: &str,
    unstores_on_failure: bool,
) -> Result<Option<RunningGuard>, ClaimError> {
    let db = Database::open(db_path).map_err(|e| ClaimError::Unrecorded(e.to_string()))?;
    let key = (db_path.to_path_buf(), message_id.to_string());
    // Held over the database claim, so two copies cannot both decide that
    // nothing is running.
    let mut running = running();
    let first = running.get(&key);
    if let Some(first) = first {
        if !same_sender(&first.row, row) {
            return Err(ClaimError::MessageIdTaken);
        }
        if first.unstores_on_failure {
            return Err(ClaimError::InProgress);
        }
    }
    let is_running = first.is_some();
    // A claim nothing runs and no message was written under is what a
    // failed send or a host that quit left: the sender's retry sends. Not
    // for a steer: the host may still hold it queued.
    let left_over = |held: &AttributionRow| {
        let prompt = Action::Prompt.as_str();
        !is_running && held.action == prompt && row.action == prompt && same_sender(held, row)
    };
    match db.claim_message_attribution_replacing(row, left_over) {
        Ok(()) => {}
        Err(ClaimMessageError::Stored {
            attribution: Some(held),
            chat_session_id,
        }) if chat_session_id == row.chat_session_id && same_sender(&held, row) => {
            return Err(ClaimError::AlreadyStored);
        }
        Err(ClaimMessageError::Claimed(_)) if is_running => return Err(ClaimError::InProgress),
        Err(ClaimMessageError::Stored { .. } | ClaimMessageError::Claimed(_)) => {
            return Err(ClaimError::MessageIdTaken);
        }
        Err(ClaimMessageError::Db(e)) if is_missing_chat(&e) => return Ok(None),
        Err(ClaimMessageError::Db(e)) => return Err(ClaimError::Unrecorded(e.to_string())),
    }
    running.insert(
        key.clone(),
        RunningSend {
            row: row.clone(),
            unstores_on_failure,
        },
    );
    Ok(Some(RunningGuard(key)))
}

/// An attributed call between [`claim`] and [`Pending::finish`].
#[derive(Debug)]
pub struct Pending {
    db_path: PathBuf,
    row: AttributionRow,
    /// Prompts and steers. Dropped last in [`Pending::finish`], once a
    /// failed send's claim is gone.
    _running: Option<RunningGuard>,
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
        owner_acting: false,
    };
    match author {
        Author::PairedDevice { device_name } => row.device_name = device_name.clone(),
        Author::Other => {}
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

/// Whether what `row` records is the machine owner's own doing, to be
/// quoted as their word: one of their own relay devices, or a paired device
/// that was acting as the owner at the time.
///
/// Never another relay account, even one that was an Owner of the whole
/// machine (D101). That role lets it act as the owner while it has it; what
/// it wrote stays after it is removed, and would be read as the owner's by
/// a factory started later. An author kind this release does not know is
/// never the owner either.
pub fn is_the_owners(row: &AttributionRow) -> bool {
    match author_of_row(row) {
        Author::Relay { own_account, .. } => own_account,
        Author::PairedDevice { .. } => row.owner_acting,
        Author::Other => false,
    }
}

/// Whether what `caller` does now is the machine owner's own doing, by the
/// rule of [`is_the_owners`].
pub fn acts_as_the_owner(caller: &CallerContext) -> bool {
    let mut row = row_for(&Author::from_caller(caller), "", Action::Answer);
    row.owner_acting = caller.is_owner_acting();
    is_the_owners(&row)
}

/// The author a stored row names. A kind this release does not know is
/// [`Author::Other`], never mistaken for a known one.
pub fn author_of_row(row: &AttributionRow) -> Author {
    match row.author_kind.as_str() {
        "paired_device" => Author::PairedDevice {
            device_name: row.device_name.clone(),
        },
        "relay" => Author::Relay {
            account_id: row.account_id.clone().unwrap_or_default(),
            account_fingerprint: row.account_fingerprint.clone().unwrap_or_default(),
            device_id: row.device_id.clone().unwrap_or_default(),
            device_name: row.device_name.clone(),
            display_name: row.display_name.clone(),
            own_account: row.own_account,
        },
        _ => Author::Other,
    }
}

/// Whether recording failed because the chat does not exist (its foreign
/// key): the host refuses the call too, so let it give its own error. Any
/// other constraint failure is an error.
fn is_missing_chat(e: &rusqlite::Error) -> bool {
    e.sqlite_error()
        .is_some_and(|e| e.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_FOREIGNKEY)
}

/// Start attributing an authorized remote call. `chat` is the chat the
/// host acts on, read as that host reads it. Prompts and steers record
/// their author now, before the message exists, so the message is never
/// seen without it; answers and approvals are recorded by
/// [`Pending::finish`] once they succeeded. A rename by anyone but the
/// owner ([`is_the_owners`]) is recorded now too, and refused when it
/// can't be: the title would pass for the owner's. `Ok(None)`: nothing
/// left to record (or no chat named, which the host refuses anyway).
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
    row.owner_acting = caller.is_owner_acting();
    if action == Action::Rename {
        if !is_the_owners(&row) {
            // Not a tool call, but the table wants a key: one row for each
            // session that renamed the chat. It stays if the rename then
            // fails; an earlier one may have worked.
            row.tool_use_id = Some(format!("rename:{}", caller.session_id));
            let recorded = Database::open(db_path).and_then(|db| db.record_tool_attribution(&row));
            match recorded {
                Ok(()) => {}
                Err(e) if is_missing_chat(&e) => {}
                Err(e) => return Err(ClaimError::Unrecorded(e.to_string())),
            }
        }
        return Ok(None);
    }
    let mut running = None;
    if action.creates_message() {
        let Some(message_id) = str_of(params, "message_id") else {
            // `normalize_params` always sets one; fail closed.
            return Err(ClaimError::Unrecorded("no message id".into()));
        };
        row.message_id = Some(message_id.to_string());
        // Photo sends (`ops::photos::send_once`) and the desktop's steers
        // remove their message when they fail.
        let unstores_on_failure = action == Action::Steer || method == "send_chat_photos";
        running = claim_message(db_path, &row, message_id, unstores_on_failure)?;
        if running.is_none() {
            // The host refuses a call into a chat that does not exist too,
            // so let it give its own error.
            return Ok(None);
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
        _running: running,
    }))
}

/// As [`claim`], for a prompt the host itself writes because `caller` asked
/// for it, such as the one that starts a review. It must be sent under
/// `message_id`, a fresh one.
pub fn claim_sent_for(
    db_path: &Path,
    caller: &CallerContext,
    chat: &str,
    message_id: &str,
) -> Result<Option<Pending>, ClaimError> {
    let params = serde_json::json!({ "message_id": message_id });
    claim(db_path, caller, "send_chat_message", &params, Some(chat))
}

/// Drop the claims of messages a host had queued and will not send, so that
/// their sender can send them again under the same id. A message that was
/// stored keeps its author, and so does one whose repeat is running now.
/// Failures are logged: at worst a repeat is refused.
///
/// The host must hold whatever keeps a repeat from being queued meanwhile, or
/// a message could lose its author and pass for the owner's.
pub fn release_given_up(db_path: &Path, message_ids: &[&str]) {
    if message_ids.is_empty() {
        return;
    }
    let running = running();
    let released = Database::open(db_path).and_then(|db| {
        message_ids
            .iter()
            .filter(|id| !running.contains_key(&(db_path.to_path_buf(), id.to_string())))
            .try_for_each(|id| db.release_unused_message_attribution(id))
    });
    if let Err(e) = released {
        tracing::warn!(target: "claudette::attribution", error = %e, "could not release the author of a message that was not sent");
    }
}

/// Record that the agent of the chat `agent` renames `chat`, before it does:
/// who asked it to is not known, so the title is never taken as the owner's.
/// Nothing for its own chat, where what was said decides that already. An
/// error means the rename must not run, as in [`claim`].
pub fn record_agent_rename(db: &Database, chat: &str, agent: &str) -> Result<(), ClaimError> {
    if chat == agent {
        return Ok(());
    }
    let mut row = row_for(&Author::Other, chat, Action::Rename);
    row.author_kind = "agent".into();
    row.session_id = Some(agent.to_string());
    row.tool_use_id = Some(format!("rename:agent:{agent}"));
    match db.record_tool_attribution(&row) {
        Err(e) if !is_missing_chat(&e) => Err(ClaimError::Unrecorded(e.to_string())),
        _ => Ok(()),
    }
}

/// Give `chat` a title that `agent` chose: recorded as that agent's, or not
/// given at all.
pub fn rename_by_agent(db: &Database, chat: &str, agent: &str, name: &str) -> Result<(), String> {
    let name = crate::model::validate_session_name(name)?;
    record_agent_rename(db, chat, agent).map_err(|e| e.to_string())?;
    db.rename_chat_session(chat, &name)
        .map_err(|e| e.to_string())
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

/// Put a line naming its author in front of each message that has one, as
/// the agent's prompt had it ([`with_agent_context`]), for an agent that is
/// given the chat as text. Unchanged unless the user turned that on.
pub fn name_authors_for_agent(db: &Database, messages: &mut [ChatMessage]) {
    if !agent_context_enabled(db) {
        return;
    }
    for message in messages.iter_mut().filter(|m| m.role == ChatRole::User) {
        let text = std::mem::take(&mut message.content);
        message.content = with_agent_context(db, &message.id, text);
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
            Some(row) => format!(
                "{}\n\n{}",
                author_of_row(row).agent_context_line(),
                neutralize_context_lines(&prompt)
            ),
            None => prompt,
        },
        Err(e) => {
            tracing::warn!(target: "claudette::attribution", error = %e, "could not read a message's author");
            prompt
        }
    }
}

/// The marker every line [`Author::agent_context_line`] writes starts with.
const CONTEXT_MARKER: &str = "[claudette:";

/// `prompt` with every line that starts like an author line defused, so
/// a remote sender cannot write a second, fake one. Such a line gets a
/// visible prefix; everything else is unchanged.
fn neutralize_context_lines(prompt: &str) -> String {
    prompt
        .split('\n')
        .map(|line| {
            if looks_like_context_line(line) {
                format!("(quoted by the sender) {line}")
            } else {
                line.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Whether `line` reads as an author line once what a reader would not
/// see or tell apart is ignored: leading whitespace, format characters
/// (zero-width, bidi) anywhere in the marker, and full-width forms such as
/// `［` and `：`.
fn looks_like_context_line(line: &str) -> bool {
    let head: String = line
        .chars()
        .filter(|c| !is_format_char(*c))
        .skip_while(|c| c.is_whitespace())
        .map(fold_full_width)
        .take(CONTEXT_MARKER.chars().count())
        .collect();
    head.eq_ignore_ascii_case(CONTEXT_MARKER)
}

/// A full-width ASCII form (U+FF01..U+FF5E) as its ASCII character.
fn fold_full_width(c: char) -> char {
    match c {
        '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
        _ => c,
    }
}

#[cfg(test)]
pub(crate) mod tests;
