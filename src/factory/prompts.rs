//! Classification and summary extraction for interactive prompts raised by
//! factory subagent sessions (Claude, Codex, ACP, and Claudette MCP).
//!
//! Pure and IO-free so the desktop app, IPC layer, and core tests share one
//! rule for mapping a pending tool control into a [`PendingRequestKind`] and
//! a compact [`AttentionPrompt`].

use serde_json::Value;

use crate::agent::{is_antigravity_acp_control_input, is_codex_approval_tool_name};
use crate::model::PendingRequestKind;

use super::orchestration::{AttentionPrompt, WAKE_SUMMARY_CHARS, one_line_cut};

/// Classify a pending interactive tool prompt into question, plan, or approval.
pub fn classify_prompt(tool_name: &str, input: &Value) -> PendingRequestKind {
    match tool_name {
        "AskUserQuestion" => PendingRequestKind::Question,
        "ExitPlanMode" => PendingRequestKind::Plan,
        _ if is_codex_approval_tool_name(tool_name) || is_antigravity_acp_control_input(input) => {
            PendingRequestKind::Approval
        }
        _ => PendingRequestKind::Approval,
    }
}

/// Extract a bounded single-line summary of a pending interactive prompt for
/// lead wake lines, event logs, and status summaries.
pub fn summarize_prompt(tool_name: &str, input: &Value) -> String {
    let raw = match classify_prompt(tool_name, input) {
        PendingRequestKind::Question => extract_question_summary(input),
        PendingRequestKind::Plan => extract_plan_summary(input),
        PendingRequestKind::Approval => extract_approval_summary(tool_name, input),
    };
    raw.and_then(|s| one_line_cut(&s, WAKE_SUMMARY_CHARS))
        .unwrap_or_else(|| match classify_prompt(tool_name, input) {
            PendingRequestKind::Question => "Question from agent".to_string(),
            PendingRequestKind::Plan => "Plan approval".to_string(),
            PendingRequestKind::Approval => format!("Approval requested ({tool_name})"),
        })
}

/// Build an [`AttentionPrompt`] from a pending control request.
pub fn build_attention_prompt(
    tool_use_id: &str,
    tool_name: &str,
    input: &Value,
) -> AttentionPrompt {
    let kind = classify_prompt(tool_name, input);
    AttentionPrompt {
        request_id: tool_use_id.to_string(),
        kind: kind.as_str().to_string(),
        tool_name: tool_name.to_string(),
        summary: summarize_prompt(tool_name, input),
    }
}

fn non_empty_str<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn extract_question_summary(input: &Value) -> Option<String> {
    if let Some(first) = input
        .get("questions")
        .and_then(Value::as_array)
        .and_then(|arr| arr.first())
        && let Some(q) = non_empty_str(first, "question").or_else(|| non_empty_str(first, "header"))
    {
        return Some(q.to_string());
    }
    non_empty_str(input, "question")
        .or_else(|| non_empty_str(input, "message"))
        .or_else(|| non_empty_str(input, "prompt"))
        .map(str::to_string)
}

fn extract_plan_summary(input: &Value) -> Option<String> {
    let text = non_empty_str(input, "summary")
        .or_else(|| non_empty_str(input, "codexPlanContent"))
        .or_else(|| non_empty_str(input, "plan"))?;
    let first_line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or(text);
    Some(first_line.to_string())
}

fn extract_approval_summary(tool_name: &str, input: &Value) -> Option<String> {
    if let Some(cmd) = input.get("command") {
        if let Some(s) = cmd.as_str().map(str::trim).filter(|s| !s.is_empty()) {
            return Some(format!("Command: {s}"));
        }
        if let Some(arr) = cmd.as_array() {
            let joined: Vec<&str> = arr
                .iter()
                .filter_map(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .collect();
            if !joined.is_empty() {
                return Some(format!("Command: {}", joined.join(" ")));
            }
        }
    }
    if let Some(reason) = non_empty_str(input, "reason")
        .or_else(|| non_empty_str(input, "title"))
        .or_else(|| non_empty_str(input, "description"))
        .or_else(|| non_empty_str(input, "filePath"))
        .or_else(|| non_empty_str(input, "path"))
    {
        return Some(reason.to_string());
    }
    if let Some(name) =
        non_empty_str(input, "toolName").or_else(|| non_empty_str(input, "tool_name"))
    {
        return Some(format!("Tool approval: {name}"));
    }
    Some(format!("Approval requested ({tool_name})"))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn classifies_questions_plans_and_approvals() {
        assert_eq!(
            classify_prompt("AskUserQuestion", &json!({})),
            PendingRequestKind::Question
        );
        assert_eq!(
            classify_prompt("ExitPlanMode", &json!({})),
            PendingRequestKind::Plan
        );
        assert_eq!(
            classify_prompt("CodexCommandApproval", &json!({"command": "cargo test"})),
            PendingRequestKind::Approval
        );
        assert_eq!(
            classify_prompt(
                "AntigravityPermission",
                &json!({"acpMethod": "session/request_permission", "title": "Run build"})
            ),
            PendingRequestKind::Approval
        );
    }

    #[test]
    fn summarizes_each_prompt_shape() {
        assert_eq!(
            summarize_prompt(
                "AskUserQuestion",
                &json!({"questions": [{"question": "Cursor or offset pagination?"}]})
            ),
            "Cursor or offset pagination?"
        );
        assert_eq!(
            summarize_prompt("AskUserQuestion", &json!({})),
            "Question from agent"
        );
        assert_eq!(
            summarize_prompt(
                "ExitPlanMode",
                &json!({"codexPlanContent": "Refactor auth middleware\n\nDetails..."})
            ),
            "Refactor auth middleware"
        );
        assert_eq!(
            summarize_prompt("ExitPlanMode", &json!({})),
            "Plan approval"
        );
        assert_eq!(
            summarize_prompt(
                "CodexCommandApproval",
                &json!({"command": ["git", "push", "origin", "feat"]})
            ),
            "Command: git push origin feat"
        );
        assert_eq!(
            summarize_prompt(
                "CodexFileChangeApproval",
                &json!({"reason": "Edit src/main.rs"})
            ),
            "Edit src/main.rs"
        );
    }

    #[test]
    fn build_attention_prompt_populates_all_fields() {
        let p = build_attention_prompt(
            "tu-42",
            "AskUserQuestion",
            &json!({"questions": [{"question": "Use SQLite or Postgres?"}]}),
        );
        assert_eq!(p.request_id, "tu-42");
        assert_eq!(p.kind, "question");
        assert_eq!(p.tool_name, "AskUserQuestion");
        assert_eq!(p.summary, "Use SQLite or Postgres?");
    }
}
