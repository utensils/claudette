//! The skill or command file a repository bot's instructions name.
//!
//! The file is read from the repository's main checkout, like the bot itself,
//! so a branch cannot change it. It has to be in the repository: a skill or
//! command from anywhere else is not part of what the owner reviews. The
//! approval's fingerprint covers what is read here, and the same text is what
//! the agent gets, so the file is read once per check and never again.

use std::io::Read;
use std::path::{Path, PathBuf};

use super::model::BotIssue;
use crate::factory::command_prompts::strip_front_matter;
use crate::factory::recipe::non_empty;
use crate::model::PromptSource;

/// The longest file read, in bytes. A longer one is refused, never cut.
pub const MAX_INSTRUCTION_BYTES: u64 = 64 * 1024;

/// A skill or command file as it was when the bot was checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstructionFile {
    /// All of it, front matter included. This is what approval covers.
    pub(super) raw: String,
}

impl InstructionFile {
    /// What the agent is sent: the body, with `$ARGUMENTS` left empty.
    pub fn text(&self) -> String {
        let body = strip_front_matter(&self.raw).replace("$ARGUMENTS", "");
        body.trim().to_string()
    }
}

/// The file `prompt` names, or `None` when it names none: inline text and a
/// built-in brief are part of the bot.
pub(super) fn read(
    repo: &Path,
    prompt: &PromptSource,
) -> Result<Option<InstructionFile>, BotIssue> {
    // The order `recipe::render` picks a source in.
    let (name, skill) = if let Some(text) = non_empty(&prompt.inline) {
        // A slash command is replaced by a file this check never saw, and which
        // the branch can change.
        if text.trim_start().starts_with('/') {
            return Err(BotIssue::InstructionsUnreadable {
                name: text.split_whitespace().next().unwrap_or(text).into(),
                message: "inline text cannot start with a slash; name a command with `command`"
                    .into(),
            });
        }
        return Ok(None);
    } else if let Some(name) = non_empty(&prompt.skill) {
        (name, true)
    } else if let Some(name) = non_empty(&prompt.command) {
        (name, false)
    } else {
        return Ok(None);
    };
    let name = name.trim_start_matches('/');
    let missing = || BotIssue::InstructionsMissing { name: name.into() };
    let unreadable = |message: String| BotIssue::InstructionsUnreadable {
        name: name.into(),
        message,
    };
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    if name.is_empty() || !name.chars().all(plain) {
        return Err(missing());
    }
    let mut paths = [
        repo.join(".claude/skills").join(name).join("SKILL.md"),
        repo.join(".claude/commands").join(format!("{name}.md")),
    ];
    if !skill {
        paths.reverse();
    }
    // A broken link is there, and unreadable; it must not fall through.
    let Some(path) = paths.iter().find(|p| p.symlink_metadata().is_ok()) else {
        return Err(missing());
    };
    let raw = read_inside(repo, path).map_err(unreadable)?;
    let file = InstructionFile { raw };
    if file.text().is_empty() {
        return Err(unreadable("it has no text".into()));
    }
    Ok(Some(file))
}

/// Read `path` if it is a regular file of `repo`. A link that leads out of
/// the repository would send some other file of the owner's to a model.
fn read_inside(repo: &Path, path: &Path) -> Result<String, String> {
    let io = |e: std::io::Error| e.to_string();
    let repo: PathBuf = repo.canonicalize().map_err(io)?;
    let path = path.canonicalize().map_err(io)?;
    if !path.starts_with(&repo) {
        return Err("it is a link to a file outside the repository".into());
    }
    if !path.metadata().map_err(io)?.is_file() {
        return Err("it is not a file".into());
    }
    let file = std::fs::File::open(&path).map_err(io)?;
    let mut raw = String::new();
    file.take(MAX_INSTRUCTION_BYTES + 1)
        .read_to_string(&mut raw)
        .map_err(io)?;
    if raw.len() as u64 > MAX_INSTRUCTION_BYTES {
        return Err(format!("it is longer than {MAX_INSTRUCTION_BYTES} bytes"));
    }
    Ok(raw)
}
