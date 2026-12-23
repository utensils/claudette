//! Approval of the one write a project-page reviewer may ask for: a comment or
//! review on its workspace's own pull request.
//!
//! The rule itself is core's (`permissions::is_review_post_command`, and
//! `review_gate::project_review_refusal` at approval time). This is its place
//! in Claude's `can_use_tool` route and where a prompt is answered. Codex posts
//! are picked out by core's review gate and arrive as ordinary Codex approvals.

use claudette::agent::review_gate::project_review_refusal;
use claudette::factory::orchestration::session_info;
use claudette::permissions::{
    is_review_post_command, is_review_tools, looks_like_review_post, post_form_hint,
};
use serde_json::{Value, json};

use crate::backend::agent_runtime::{Pending, PermissionChoice, Reply, ReplyTo};
use crate::backend::{Worker, with_db};

/// The URL of the pull request the session may ask the user to post on. Read only for a
/// Bash request. A failed read grants nothing: the post is refused.
pub(crate) async fn post_url(w: &Worker, chat_session_id: &str, tool_name: &str) -> Option<String> {
    if tool_name != "Bash" {
        return None;
    }
    let session = chat_session_id.to_string();
    with_db(w, move |db| {
        let info = session_info(db, &session).map_err(|e| e.to_string())?;
        Ok(info.post_url().map(str::to_string))
    })
    .await
    .ok()
    .flatten()
}

/// What a Bash call is to a project-page reviewer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Post {
    /// One post on the reviewed pull request: ask the user.
    Ask,
    /// Meant as a post, in a form that is refused: say which form works.
    Malformed,
    /// Anything else, and every call of any other session.
    No,
}

pub(crate) fn judge(session_tools: &[String], post_url: Option<&str>, input: &Value) -> Post {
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

pub(crate) fn malformed_response(url: &str) -> Value {
    deny(&format!("This post was refused. {}", post_form_hint(url)))
}

/// The reply for a post the user did not approve.
fn denied_response(reason: Option<String>) -> Value {
    let reason = reason.filter(|r| !r.trim().is_empty());
    deny(&match reason {
        Some(reason) => format!("Not posted: {reason}"),
        None => "Not posted: the user declined. Don't try again unless they ask.".to_string(),
    })
}

/// What a project-page review adds to the answer of a prompt.
#[derive(Debug, PartialEq)]
pub(crate) enum Answer {
    /// Any other session, or a prompt this has nothing to say about.
    Usual,
    /// Allow it this once, whatever button was pressed.
    Once,
    /// Send this instead: a declined post.
    Instead(Value),
    /// Never grant it. The prompt stays.
    Refused(String),
}

/// Judge an answer to `pending` before it is sent. Only a plan, or one post on
/// the workspace's own pull request, can be approved. A failed read refuses
/// the approval.
pub(crate) async fn check_answer(w: &Worker, pending: &Pending, reply: &Reply) -> Answer {
    // A `request_review` verdict grants nothing.
    if matches!(pending.reply_to, ReplyTo::Mcp(_)) {
        return Answer::Usual;
    }
    let (approved, reason) = match reply {
        Reply::Permission(PermissionChoice::Deny) => (false, None),
        Reply::DenyWithReason(reason) => (false, Some(reason.clone())),
        Reply::Plan {
            approved: false, ..
        }
        | Reply::Answers(_) => return Answer::Usual,
        Reply::Permission(_) | Reply::Plan { .. } => (true, None),
    };
    let session = pending.chat_session_id.clone();
    let info = with_db(w, move |db| {
        session_info(db, &session).map_err(|e| e.to_string())
    });
    match info.await {
        Err(e) if approved => Answer::Refused(format!("Failed to check the review ceiling: {e}")),
        Err(_) => Answer::Usual,
        Ok(info) if info.project_review.is_none() => Answer::Usual,
        Ok(info) if approved => {
            match project_review_refusal(info.post_url(), &pending.tool_name, &pending.input) {
                Some(refusal) => Answer::Refused(refusal.to_string()),
                None => Answer::Once,
            }
        }
        Ok(_) if pending.tool_name == "Bash" => Answer::Instead(denied_response(reason)),
        Ok(_) => Answer::Usual,
    }
}

#[cfg(test)]
#[path = "posts_tests.rs"]
mod tests;
