//! Whether a bot may run in a workspace.

use std::fmt;

use serde::Serialize;

use super::approval::ApprovalStatus;
use super::effective::{self, BotSource, Unavailable};
use super::instructions::InstructionFile;
use super::model::{self, Bot, BotIssue, BotPermission, DEFAULT_TIMEOUT_MINUTES};
use crate::db::Database;
use crate::model::Workspace;

/// Whether the owner lets the workspace's files run code, as
/// [`super::trust::of_workspace`] reads it. [`Unknown`](Self::Unknown) counts
/// as untrusted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceTrust {
    Trusted,
    Untrusted,
    Unknown,
}

/// Why a bot may not run.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "reason", rename_all = "snake_case")]
pub enum BotRefusal {
    UnknownBot {
        handle: String,
    },
    /// The bot the handle names has problems.
    Invalid {
        handle: String,
        issues: Vec<BotIssue>,
    },
    /// A repository bot, in a workspace not known to be trusted.
    WorkspaceNotTrusted {
        handle: String,
        trust: WorkspaceTrust,
    },
    /// A repository bot the owner has not approved.
    NeedsApproval {
        handle: String,
    },
    /// A repository bot that changed after the owner approved it.
    ApprovalOutdated {
        handle: String,
    },
    /// The owner approved the repository's bot with this handle, and it is not
    /// there now. The built-in does not take its place.
    ApprovedBotGone {
        handle: String,
    },
    /// The bots could not be read, so nothing is known about this one.
    Unreadable {
        message: String,
    },
}

impl fmt::Display for BotRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownBot { handle } => write!(f, "no bot is called {handle:?}"),
            Self::Invalid { handle, issues } => {
                write!(
                    f,
                    "bot {handle:?} is invalid: {}",
                    model::list_issues(issues)
                )
            }
            Self::WorkspaceNotTrusted { handle, trust } => {
                let why = match trust {
                    WorkspaceTrust::Unknown => "is not known to be trusted",
                    _ => "is not trusted",
                };
                write!(
                    f,
                    "bot {handle:?} comes from the repository, and this workspace {why}"
                )
            }
            Self::NeedsApproval { handle } => write!(
                f,
                "bot {handle:?} comes from the repository and needs your approval first"
            ),
            Self::ApprovalOutdated { handle } => write!(
                f,
                "bot {handle:?} changed since you approved it and needs your approval again"
            ),
            Self::ApprovedBotGone { handle } => write!(
                f,
                "you approved the repository's bot {handle:?}, which cannot be found now; \
                 withdraw that approval in Settings to use the built-in one"
            ),
            Self::Unreadable { message } => write!(f, "bots could not be read: {message}"),
        }
    }
}

impl std::error::Error for BotRefusal {}

/// A bot that passed [`check_run`], which is the only way to get one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunnableBot {
    bot: Bot,
    source: BotSource,
    instruction_file: Option<InstructionFile>,
}

impl RunnableBot {
    /// The bot. Its `permission` is the access it runs with, not what a
    /// repository file asked for.
    pub fn bot(&self) -> &Bot {
        &self.bot
    }

    pub fn source(&self) -> BotSource {
        self.source
    }

    /// The text of the repository's skill or command the bot's instructions
    /// name, as the owner approved it. Send this, never the name: the agent
    /// would look the name up again, in the workspace's own files.
    pub fn instruction_text(&self) -> Option<String> {
        self.instruction_file.as_ref().map(InstructionFile::text)
    }

    pub fn permission(&self) -> BotPermission {
        self.bot.permission
    }

    pub fn timeout_minutes(&self) -> u32 {
        self.bot.timeout_minutes.unwrap_or(DEFAULT_TIMEOUT_MINUTES)
    }
}

/// Whether a bot with this access is refused in `workspace_id` because that
/// was made for a pull request review, where no bot edits files. Asked when a
/// workspace's bots are listed and again when one is called.
pub(crate) fn refused_in_review(
    db: &Database,
    workspace_id: &str,
    access: BotPermission,
) -> rusqlite::Result<bool> {
    Ok(access.edits_files() && db.review_link_row(workspace_id)?.is_some())
}

/// Whether the bot `handle` names may run in `workspace`, and with what
/// access. Only repository bots depend on `trust` and on approval. `trust` comes
/// from [`super::trust::of_workspace`]; only this crate can ask, so the app
/// cannot claim it.
pub(crate) fn check_run(
    db: &Database,
    workspace: &Workspace,
    handle: &str,
    trust: WorkspaceTrust,
) -> Result<RunnableBot, BotRefusal> {
    let list = effective::list(db, Some(&workspace.repository_id)).map_err(|e| {
        BotRefusal::Unreadable {
            message: e.to_string(),
        }
    })?;
    let Some(listed) = list.find(handle) else {
        return Err(match list.repository_problem {
            Some(message) => BotRefusal::Unreadable { message },
            None => BotRefusal::UnknownBot {
                handle: handle.to_string(),
            },
        });
    };
    let handle = listed.entry.handle.clone();
    match listed.unavailable {
        None => {}
        Some(Unavailable::RepositoryUnreadable) => {
            let message = list.repository_problem.unwrap_or_default();
            return Err(BotRefusal::Unreadable { message });
        }
        Some(Unavailable::ApprovalLeft) => return Err(BotRefusal::ApprovedBotGone { handle }),
    }
    if listed.source == BotSource::Repository && trust != WorkspaceTrust::Trusted {
        return Err(BotRefusal::WorkspaceNotTrusted { handle, trust });
    }
    let Some(bot) = listed.entry.usable() else {
        return Err(BotRefusal::Invalid {
            handle,
            issues: listed.entry.issues.clone(),
        });
    };
    match listed.approval {
        ApprovalStatus::NotNeeded | ApprovalStatus::Approved => {}
        ApprovalStatus::Needed => return Err(BotRefusal::NeedsApproval { handle }),
        ApprovalStatus::Outdated => return Err(BotRefusal::ApprovalOutdated { handle }),
    }
    let Some(access) = listed.access else {
        return Err(BotRefusal::NeedsApproval { handle });
    };
    Ok(RunnableBot {
        bot: Bot {
            permission: access,
            ..bot.clone()
        },
        source: listed.source,
        instruction_file: listed.instruction_file.clone(),
    })
}
