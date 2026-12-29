//! A bot's fields and the checks a usable one passes.

use std::fmt;

use serde::{Deserialize, Serialize};

use crate::factory::briefs::builtin_brief;
use crate::factory::command_prompts;
use crate::factory::recipe;
use crate::model::{PromptSource, RecipeAgent};

/// The format this version reads and writes. A bot with another version is
/// kept but not used.
pub const BOT_FORMAT_VERSION: u32 = 1;
/// Longest handle, in characters.
pub const MAX_HANDLE_CHARS: usize = 64;
/// Minutes a bot may run when it sets no `timeout_minutes`.
pub const DEFAULT_TIMEOUT_MINUTES: u32 = recipe::DEFAULT_REVIEW_TIMEOUT_MINUTES;

/// What a bot may do. Declared from least to most access, so `min` never
/// raises it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotPermission {
    Readonly,
    /// Read-only review: `Readonly` plus reads through the GitHub CLI. Also
    /// what an empty value means, as in a recipe.
    #[default]
    #[serde(alias = "")]
    Review,
    Standard,
    Full,
}

impl BotPermission {
    pub const ALL: [Self; 4] = [Self::Readonly, Self::Review, Self::Standard, Self::Full];

    /// The level's name in `crate::permissions`.
    pub fn as_level(self) -> &'static str {
        match self {
            Self::Review => "review",
            Self::Readonly => "readonly",
            Self::Standard => "standard",
            Self::Full => "full",
        }
    }

    pub fn from_level(level: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.as_level() == level)
    }

    pub fn edits_files(self) -> bool {
        matches!(self, Self::Standard | Self::Full)
    }

    /// Whether this access includes reading the repository with git. The other
    /// levels have no shell command that runs without a question, and a bot's
    /// question for one is refused.
    pub fn reads_git(self) -> bool {
        matches!(self, Self::Review | Self::Full)
    }

    /// The level a send into a session of a bot with this access runs at: the
    /// requested one, but never more than the bot's, which is also what no
    /// request means. A level nobody knows is the lowest.
    pub fn cap(self, requested: Option<&str>) -> &'static str {
        let level = match requested.map(str::trim).filter(|r| !r.is_empty()) {
            None => self,
            Some(name) => Self::from_level(name).unwrap_or(Self::Readonly).min(self),
        };
        level.as_level()
    }
}

/// The shape of a bot's answer. The names match a workflow step's `report`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AnswerFormat {
    Findings,
    Worker,
    Plan,
    #[default]
    Text,
}

/// `{"icon": "shield"}` or `{"emoji": "🔒"}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BotPicture {
    Icon(String),
    Emoji(String),
}

/// One configured agent. Every field but `handle` and `instructions` may be
/// left out.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Bot {
    pub format_version: u32,
    /// What the bot is called by, such as `security-reviewer`. Empty only
    /// for a bot read from a recipe role.
    pub handle: String,
    pub name: String,
    pub picture: Option<BotPicture>,
    pub purpose: String,
    pub instructions: PromptSource,
    pub agent: RecipeAgent,
    /// Agents to try in order when `agent` is unavailable.
    #[serde(alias = "fallbacks")]
    pub fallback: Vec<RecipeAgent>,
    /// For a repository bot this is only what it asks for; the owner's
    /// approval decides what it gets (see `super::run_check`).
    pub permission: BotPermission,
    pub answer_format: AnswerFormat,
    /// `None` means [`DEFAULT_TIMEOUT_MINUTES`].
    pub timeout_minutes: Option<u32>,
}

impl Default for Bot {
    fn default() -> Self {
        Self {
            format_version: BOT_FORMAT_VERSION,
            handle: String::new(),
            name: String::new(),
            picture: None,
            purpose: String::new(),
            instructions: PromptSource::default(),
            agent: RecipeAgent::default(),
            fallback: Vec::new(),
            permission: BotPermission::default(),
            answer_format: AnswerFormat::default(),
            timeout_minutes: None,
        }
    }
}

/// The form handles are compared in.
pub fn handle_key(handle: &str) -> String {
    handle.to_ascii_lowercase()
}

/// Whether `handle` is letters, digits and hyphens (ASCII), starts with a
/// letter or digit, and is at most [`MAX_HANDLE_CHARS`] long.
pub fn is_valid_handle(handle: &str) -> bool {
    handle.len() <= MAX_HANDLE_CHARS
        && handle.starts_with(|c: char| c.is_ascii_alphanumeric())
        && handle
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// One problem with a bot. Tagged like `RecipeIssue`, so the UI can word
/// each kind itself.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "issue", rename_all = "snake_case")]
pub enum BotIssue {
    /// The stored value is not a bot at all.
    Malformed {
        message: String,
    },
    UnsupportedFormatVersion {
        version: u32,
    },
    InvalidHandle {
        handle: String,
    },
    /// An earlier bot from the same source has this handle.
    DuplicateHandle {
        handle: String,
    },
    /// `instructions` names no inline text, skill, command or built-in.
    NoInstructions,
    UnknownBuiltin {
        name: String,
    },
    /// A repository bot names a skill or command the repository does not have.
    InstructionsMissing {
        name: String,
    },
    /// The repository's skill or command file cannot be used.
    InstructionsUnreadable {
        name: String,
        message: String,
    },
    /// `timeout_minutes` is 0.
    ZeroTimeout,
    /// `agent` or a fallback has its own prompt; a bot has only
    /// `instructions`.
    PromptOnAgent,
    /// Warning: the instructions are a slash command, and this agent's
    /// backend cannot run one. `fallback` is the 0-based fallback, or `None`
    /// for the bot's main agent.
    CommandPromptNotNative {
        #[serde(skip_serializing_if = "Option::is_none")]
        fallback: Option<usize>,
        name: String,
    },
}

impl BotIssue {
    /// Whether the bot is still usable.
    pub fn is_warning(&self) -> bool {
        matches!(self, Self::CommandPromptNotNative { .. })
    }
}

impl fmt::Display for BotIssue {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Malformed { message } => write!(f, "it is not valid: {message}"),
            Self::UnsupportedFormatVersion { version } => write!(
                f,
                "format version {version} is not supported (this version reads \
                 {BOT_FORMAT_VERSION})"
            ),
            Self::InvalidHandle { handle } => write!(
                f,
                "handle {handle:?} must be 1 to {MAX_HANDLE_CHARS} letters, digits and hyphens, \
                 starting with a letter or digit"
            ),
            Self::DuplicateHandle { handle } => {
                write!(f, "more than one bot has handle {handle:?}")
            }
            Self::NoInstructions => write!(f, "it has no instructions"),
            Self::UnknownBuiltin { name } => {
                write!(f, "it names unknown built-in brief {name:?}")
            }
            Self::InstructionsMissing { name } => {
                write!(f, "the repository has no skill or command {name:?}")
            }
            Self::InstructionsUnreadable { name, message } => {
                write!(f, "the file of {name:?} cannot be used: {message}")
            }
            Self::ZeroTimeout => write!(f, "its time limit is 0 minutes"),
            Self::PromptOnAgent => write!(
                f,
                "an agent has its own prompt; put it in the bot's instructions"
            ),
            Self::CommandPromptNotNative { fallback, name } => {
                match fallback {
                    Some(n) => write!(f, "fallback agent {}", n + 1)?,
                    None => write!(f, "its agent")?,
                }
                write!(
                    f,
                    " cannot run slash commands, and the instructions are /{name}"
                )
            }
        }
    }
}

pub(super) fn list_issues(issues: &[BotIssue]) -> String {
    issues
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("; ")
}

/// Everything that makes `bot` unusable. Empty means it can be saved.
pub fn validate(bot: &Bot) -> Vec<BotIssue> {
    let mut issues = Vec::new();
    if bot.format_version != BOT_FORMAT_VERSION {
        issues.push(BotIssue::UnsupportedFormatVersion {
            version: bot.format_version,
        });
    }
    if !is_valid_handle(&bot.handle) {
        issues.push(BotIssue::InvalidHandle {
            handle: bot.handle.clone(),
        });
    }
    if !recipe::has_main_source(&bot.instructions) {
        issues.push(BotIssue::NoInstructions);
    }
    for name in recipe::builtin_names(&bot.instructions) {
        if builtin_brief(name).is_none() {
            issues.push(BotIssue::UnknownBuiltin {
                name: name.to_string(),
            });
        }
    }
    if bot.timeout_minutes == Some(0) {
        issues.push(BotIssue::ZeroTimeout);
    }
    if agents(bot).any(|(_, agent)| agent.prompt.is_some()) {
        issues.push(BotIssue::PromptOnAgent);
    }
    issues
}

/// The bot's agent (`None`), then its fallbacks by index.
fn agents(bot: &Bot) -> impl Iterator<Item = (Option<usize>, &RecipeAgent)> {
    std::iter::once((None, &bot.agent))
        .chain(bot.fallback.iter().enumerate().map(|(i, a)| (Some(i), a)))
}

/// A warning for each of the bot's agents whose backend cannot run the slash
/// command the bot's instructions are. `lacks_commands` resolves an agent as
/// for `command_prompts::check_command_prompts_native`.
pub fn check_command_native(
    bot: &Bot,
    lacks_commands: &dyn Fn(&RecipeAgent) -> bool,
) -> Vec<BotIssue> {
    let prompt = &bot.instructions;
    // Inline text and a skill are used before a command.
    if recipe::non_empty(&prompt.inline).is_some() || recipe::non_empty(&prompt.skill).is_some() {
        return Vec::new();
    }
    let Some(name) = command_prompts::command_name(prompt) else {
        return Vec::new();
    };
    agents(bot)
        .filter(|(_, agent)| lacks_commands(agent))
        .map(|(fallback, _)| BotIssue::CommandPromptNotNative {
            fallback,
            name: name.clone(),
        })
        .collect()
}
