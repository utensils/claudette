//! Approval of the one write a project-page reviewer may ask for: a comment or
//! review on its workspace's own pull request.
//!
//! The rule itself is core's (`permissions::is_review_post_command`, and
//! `review_gate::project_review_refusal` at approval time). This is its place
//! in Claude's `can_use_tool` route and in the approval commands. Codex posts
//! are picked out by core's review gate and arrive as ordinary Codex approvals.

use std::path::Path;

use claudette::agent::review_gate::project_review_refusal;
use claudette::db::Database;
use claudette::factory::orchestration::{SessionFactoryInfo, session_info};
use claudette::permissions::{
    is_review_post_command, is_review_tools, looks_like_review_post, post_form_hint,
};
use serde_json::{Value, json};

use crate::state::PendingPermission;

/// The URL of the pull request the session may ask the user to post on. Read only for a
/// Bash request. A failed read grants nothing: the post is refused.
pub(super) fn post_url(db_path: &Path, chat_session_id: &str, tool_name: &str) -> Option<String> {
    if tool_name != "Bash" {
        return None;
    }
    let db = Database::open(db_path).ok()?;
    let info = session_info(&db, chat_session_id).ok()?;
    info.post_url().map(str::to_string)
}

/// What a Bash call is to a project-page reviewer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Post {
    /// One post on the reviewed pull request: ask the user.
    Ask,
    /// Meant as a post, in a form that is refused: say which form works.
    Malformed,
    /// Anything else, and every call of any other session.
    No,
}

pub(super) fn judge(session_tools: &[String], post_url: Option<&str>, input: &Value) -> Post {
    let command = input.get("command").and_then(Value::as_str);
    let (Some(url), Some(command), true) = (post_url, command, is_review_tools(session_tools))
    else {
        return Post::No;
    };
    if is_review_post_command(command, url) {
        Post::Ask
    } else if looks_like_review_post(command) {
        Post::Malformed
    } else {
        Post::No
    }
}

fn deny(message: &str) -> Value {
    json!({ "behavior": "deny", "message": message })
}

pub(super) fn malformed_response(url: &str) -> Value {
    deny(&format!("This post was refused. {}", post_form_hint(url)))
}

/// Whether the request is to post on a pull request. Picks the wording of a
/// denial only.
pub(super) fn is_post(pending: &PendingPermission) -> bool {
    pending.tool_name == "Bash"
        && pending
            .original_input
            .get("command")
            .and_then(Value::as_str)
            .is_some_and(looks_like_review_post)
}

/// The reply for a post the user did not approve.
pub(super) fn denied_response(reason: Option<String>) -> Value {
    let reason = reason.filter(|r| !r.trim().is_empty());
    deny(&match reason {
        Some(reason) => format!("Not posted: {reason}"),
        None => "Not posted: the user declined. Don't try again unless they ask.".to_string(),
    })
}

/// A session in a workspace made to review a pull request.
pub(super) struct ProjectReview(SessionFactoryInfo);

impl ProjectReview {
    /// `None` for any other session. A failed read refuses the approval.
    pub(super) fn of(db_path: &Path, chat_session_id: &str) -> Result<Option<Self>, String> {
        let info = Database::open(db_path)
            .map_err(|e| e.to_string())
            .and_then(|db| session_info(&db, chat_session_id).map_err(|e| e.to_string()))
            .map_err(|e| format!("Failed to check the review ceiling: {e}"))?;
        Ok(info.project_review.is_some().then_some(Self(info)))
    }

    /// Refuse approving anything but a plan or a post on the own pull request.
    pub(super) fn check_approval(&self, pending: &PendingPermission) -> Result<(), String> {
        match project_review_refusal(
            self.0.post_url(),
            &pending.tool_name,
            &pending.original_input,
        ) {
            Some(refusal) => Err(refusal.to_string()),
            None => Ok(()),
        }
    }
}
