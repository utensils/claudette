//! Reading a factory recipe role as an unnamed bot.

use std::fmt;

use super::model::{AnswerFormat, Bot, BotPermission};
use crate::factory::recipe::{self, RecipeError};
use crate::model::{Recipe, RecipeAgent, RoleKind};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RoleBotError {
    Role(RecipeError),
    /// The role has no agent at this index.
    NoMember(usize),
    UnknownPermission(String),
}

impl fmt::Display for RoleBotError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Role(e) => write!(f, "{e}"),
            Self::NoMember(i) => write!(f, "the role has no agent {}", i + 1),
            Self::UnknownPermission(p) => write!(f, "unknown permission {p:?}"),
        }
    }
}

impl std::error::Error for RoleBotError {}

/// Agent `member` of a recipe role as a bot with no handle, so it can be run
/// but not saved. The role kind's defaults apply as they do for a factory
/// run: an implement role that sets no permission has full access, not a
/// bot's read-only default. A review role with several agents is one bot per
/// member, each with that member's own prompt.
pub fn role_as_bot(recipe: &Recipe, role_id: &str, member: usize) -> Result<Bot, RoleBotError> {
    let role = recipe::resolve_role(recipe, role_id).map_err(RoleBotError::Role)?;
    let agent = role
        .agents
        .get(member)
        .ok_or(RoleBotError::NoMember(member))?;
    let permission = BotPermission::from_level(&role.permission)
        .ok_or_else(|| RoleBotError::UnknownPermission(role.permission.clone()))?;
    Ok(Bot {
        name: role.label.clone(),
        purpose: role.use_when.clone(),
        instructions: recipe::member_prompt(&role, member),
        agent: RecipeAgent {
            prompt: None,
            ..agent.clone()
        },
        fallback: role.fallback.clone(),
        permission,
        answer_format: match role.kind {
            RoleKind::Review | RoleKind::MergeReview => AnswerFormat::Findings,
            RoleKind::Implement | RoleKind::Fix => AnswerFormat::Worker,
            RoleKind::Lead => AnswerFormat::Text,
        },
        timeout_minutes: role.timeout_minutes,
        ..Bot::default()
    })
}
