//! Bots: one configured agent each, set up once and called by handle.
//!
//! - [`model`] is the bot itself and what makes one valid.
//! - [`store`] keeps the owner's app bots in the settings table.
//! - [`entry`] reads stored bots one at a time, from the settings table or
//!   from the `bots` key of `.claudette.json`, so a bad one never hides the
//!   rest.
//! - [`builtin`] is the set the app ships.
//! - [`effective`] merges the three sources for a repository.
//! - [`instructions`] reads the skill or command file a repository bot names.
//! - [`approval`] records the owner's approval of a repository bot.
//! - [`run_check`] decides whether a bot may run in a workspace.
//! - [`role`] reads a factory recipe role as an unnamed bot.
//!
//! **Which bot a handle names.** Handles are compared ignoring case. When
//! two sources use the same one, the app bot wins, then the built-in, then
//! the repository's. A repository therefore can never take over a handle the
//! owner already knows; the owner can replace a built-in by creating an app
//! bot with its handle. The one exception is `implementer`, which came later:
//! there the repository's bot wins over the built-in, and still runs only once
//! the owner approved it. Until then neither runs, and while an approval is
//! stored the built-in does not run either, even when the bot is gone.

pub mod approval;
pub mod builtin;
pub mod effective;
pub mod entry;
pub mod instructions;
pub mod model;
pub mod role;
pub mod run_check;
pub mod store;
pub mod trust;

use std::fmt;

#[cfg(test)]
pub(crate) mod test_support;

pub use approval::ApprovalStatus;
pub use effective::{BotList, BotSource, ListedBot, Unavailable};
pub use entry::{BotEntry, RepoBots};
pub use instructions::InstructionFile;
pub use model::{AnswerFormat, Bot, BotIssue, BotPermission, BotPicture};
pub use run_check::{BotRefusal, RunnableBot, WorkspaceTrust};
pub(crate) use run_check::{check_run, refused_in_review};

/// Why a bot operation failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BotError {
    /// The bot cannot be saved or approved as it is.
    Invalid(Vec<BotIssue>),
    /// Another app bot already has this handle.
    HandleTaken(String),
    /// No bot of the kind the operation works on has this handle.
    NotFound(String),
    /// The built-in bot with this handle cannot be changed or deleted.
    BuiltinReadOnly(String),
    /// The repository bot is not the one the owner was shown.
    ContentChanged(String),
    RepositoryNotFound(String),
    /// The repository's bots could not be read.
    Config(String),
    /// The settings table could not be read or written.
    Settings(String),
}

impl BotError {
    /// A stable code for the UI to branch on.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Invalid(_) => "bot_invalid",
            Self::HandleTaken(_) => "bot_handle_taken",
            Self::NotFound(_) => "not_found",
            Self::BuiltinReadOnly(_) => "bot_builtin",
            Self::ContentChanged(_) => "bot_changed",
            Self::RepositoryNotFound(_) => "not_found",
            Self::Config(_) | Self::Settings(_) => "config_invalid",
        }
    }
}

impl fmt::Display for BotError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(issues) => write!(f, "bot is invalid: {}", model::list_issues(issues)),
            Self::HandleTaken(h) => write!(f, "a bot with handle {h:?} already exists"),
            Self::NotFound(h) => write!(f, "no bot with handle {h:?}"),
            Self::BuiltinReadOnly(h) => write!(
                f,
                "{h:?} is a built-in bot; create a bot with the same handle to replace it"
            ),
            Self::ContentChanged(h) => write!(
                f,
                "bot {h:?} changed since it was shown; review it again before approving"
            ),
            Self::RepositoryNotFound(id) => write!(f, "no repository {id:?}"),
            Self::Config(msg) => f.write_str(msg),
            Self::Settings(msg) => write!(f, "bots: {msg}"),
        }
    }
}

impl std::error::Error for BotError {}

fn settings_error(e: rusqlite::Error) -> BotError {
    BotError::Settings(e.to_string())
}

/// Refuse a generic settings write to a key that holds app bots or bot
/// approvals. The generic setters (the webview's and a paired client's) take
/// any key, so without this one could approve a repository bot, or plant an
/// app bot that needs no approval.
pub fn refuse_reserved_setting(key: &str) -> Result<(), String> {
    if key == store::APP_BOTS_SETTING_KEY || key.starts_with(approval::APPROVAL_KEY_PREFIX) {
        return Err(format!(
            "The setting {key:?} can only be changed through the bot commands"
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests;
