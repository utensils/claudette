//! The owner's approval of a repository bot.
//!
//! An approval belongs to one repository, handle and content: it stores the
//! fingerprint of the bot the owner was shown, so any edit needs a new one.
//! When its instructions are a skill or command, that file's text counts too.
//! It also stores the access the owner grants, which is what the bot gets;
//! the level in `.claudette.json` is only a request.
//!
//! Only the owner approves, in the app. No agent tool, IPC method or paired
//! client may call [`approve`]; a test checks who does. Approvals are one
//! settings row each, so writing one is atomic. Rows for a deleted repository
//! stay behind and match nothing, because repository ids are never reused.

use std::path::Path;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::instructions::{self, InstructionFile};
use super::model::{Bot, BotPermission, handle_key};
use super::{BotError, settings_error};
use crate::db::Database;

/// Every approval's settings key starts with this.
pub const APPROVAL_KEY_PREFIX: &str = "bot_approval:";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Approval {
    fingerprint: String,
    /// Required: an approval that does not say what it grants is no
    /// approval.
    access: BotPermission,
}

/// Whether a bot may run as far as approval goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalStatus {
    /// An app or built-in bot.
    NotNeeded,
    /// The owner has not approved this repository bot.
    Needed,
    /// The bot changed after the owner approved it.
    Outdated,
    Approved,
}

fn setting_key(repository_id: &str, handle: &str) -> String {
    format!(
        "{APPROVAL_KEY_PREFIX}{repository_id}:{}",
        handle_key(handle)
    )
}

/// A digest of every field of the bot, and of the skill or command file its
/// instructions name.
pub fn fingerprint(bot: &Bot, file: Option<&InstructionFile>) -> String {
    let json = match file {
        None => serde_json::to_vec(bot),
        Some(file) => serde_json::to_vec(&(bot, &file.raw)),
    }
    .expect("a bot serializes");
    format!("{:x}", Sha256::digest(&json))
}

/// The bot's approval, and the access it runs with once approved: what the
/// owner granted, capped at what the bot asks for. A stored approval that
/// cannot be read counts as none.
pub(super) fn status(
    db: &Database,
    repository_id: &str,
    bot: &Bot,
    fingerprint: &str,
) -> Result<(ApprovalStatus, Option<BotPermission>), BotError> {
    let stored = db
        .get_app_setting(&setting_key(repository_id, &bot.handle))
        .map_err(settings_error)?
        .and_then(|text| serde_json::from_str::<Approval>(&text).ok());
    Ok(match stored {
        None => (ApprovalStatus::Needed, None),
        Some(a) if a.fingerprint != fingerprint => (ApprovalStatus::Outdated, None),
        Some(a) => (ApprovalStatus::Approved, Some(a.access.min(bot.permission))),
    })
}

/// Whether the owner's approval of a bot with this handle is stored, readable
/// or not, and whether or not the repository still has the bot.
pub(super) fn is_stored(
    db: &Database,
    repository_id: &str,
    handle: &str,
) -> Result<bool, BotError> {
    let stored = db.get_app_setting(&setting_key(repository_id, handle));
    Ok(stored.map_err(settings_error)?.is_some())
}

/// Approve the repository bot named `handle`, as shown to the owner:
/// `shown_fingerprint` is the one listed with it, and an edit since then is
/// refused. `access` is what the owner grants.
pub fn approve(
    db: &Database,
    repository_id: &str,
    handle: &str,
    shown_fingerprint: &str,
    access: BotPermission,
) -> Result<(), BotError> {
    let repo = db
        .get_repository(repository_id)
        .map_err(settings_error)?
        .ok_or_else(|| BotError::RepositoryNotFound(repository_id.to_string()))?;
    let bots = crate::config::load_config(Path::new(&repo.path))
        .map_err(BotError::Config)?
        .unwrap_or_default()
        .bots;
    if let Some(problem) = bots.problem {
        return Err(BotError::Config(problem));
    }
    let wanted = handle_key(handle);
    let entry = bots
        .entries
        .iter()
        .find(|e| handle_key(&e.handle) == wanted)
        .ok_or_else(|| BotError::NotFound(handle.to_string()))?;
    let bot = entry
        .usable()
        .ok_or_else(|| BotError::Invalid(entry.issues.clone()))?;
    let file = instructions::read(Path::new(&repo.path), &bot.instructions)
        .map_err(|issue| BotError::Invalid(vec![issue]))?;
    if fingerprint(bot, file.as_ref()) != shown_fingerprint {
        return Err(BotError::ContentChanged(handle.to_string()));
    }
    let approval = Approval {
        fingerprint: shown_fingerprint.to_string(),
        access,
    };
    let json = serde_json::to_string(&approval).map_err(|e| BotError::Settings(e.to_string()))?;
    db.set_app_setting(&setting_key(repository_id, handle), &json)
        .map_err(settings_error)
}

/// Withdraw an approval. Does nothing when there is none.
pub fn revoke(db: &Database, repository_id: &str, handle: &str) -> Result<(), BotError> {
    db.delete_app_setting(&setting_key(repository_id, handle))
        .map_err(settings_error)
}
