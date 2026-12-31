//! What a workflow's step allows its bots: its `access` is a ceiling.
//!
//! [`limited`] lowers the bot's own permission in the copy an agent's row
//! keeps. Everything that asks what the agent may do reads that copy (its send
//! level, the ceiling of its session, whether it takes the workspace's turn,
//! what its prompt says), so there is no second place that could forget the
//! step. Bots called from a chat have no such ceiling.

use serde_json::Value;

use super::super::format::{Access, Definition, Step};
use super::bot::BotCopy;
use crate::bots::BotPermission;

/// The permission a bot has in a step. Never more than its own: `Review` may
/// run git and read through the GitHub CLI, which `Standard` may not, so only a
/// bot with every access gets that one.
pub fn in_step(access: Access, own: BotPermission) -> BotPermission {
    match (access, own) {
        (Access::Read, BotPermission::Full) => BotPermission::Review,
        (Access::Read, BotPermission::Standard) => BotPermission::Readonly,
        (_, own) => own,
    }
}

/// The run's copy of a bot, for a step with this access. One that cannot be
/// read stays as it is, and has the lowest permission everywhere.
pub(in crate::workflow) fn limited(access: Access, copy: &Value) -> Value {
    let mut limited = copy.clone();
    if let Ok(BotCopy { bot, .. }) = BotCopy::read(copy) {
        let now = in_step(access, bot.permission);
        if now != bot.permission {
            limited["bot"]["permission"] = now.as_level().into();
        }
    }
    limited
}

/// A step that writes, and the bot it names that may not edit files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadOnlyWriter {
    pub step: String,
    pub bot: String,
}

/// Every step that could do nothing because its bot is read-only: a reason not
/// to start the workflow. `permission` gives a bot's own, or `None` for one it
/// does not know, which is another reason and not reported here. The bots a
/// plugin chooses are looked at when it does.
pub fn read_only_writers(
    definition: &Definition,
    permission: impl Fn(&str) -> Option<BotPermission>,
) -> Vec<ReadOnlyWriter> {
    let mut found = Vec::new();
    for (name, step) in &definition.steps {
        let Step::Agents(agents) = step else { continue };
        if agents.access != Access::Write {
            continue;
        }
        for bot in &agents.agents {
            if permission(bot).is_some_and(|own| !own.edits_files()) {
                found.push(ReadOnlyWriter {
                    step: name.clone(),
                    bot: bot.clone(),
                });
            }
        }
    }
    found
}
