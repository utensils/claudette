//! What a plan answer does after the agent has it. Codex and ACP end their turn before the plan
//! is answered ("synthetic" plan), so the answer itself has to start the next
//! one; any rejected plan also leaves plan mode.

use serde_json::Value;

use crate::backend::agent_runtime::{PromptKind, Reply};
use crate::state::AppState;

/// The prompt has no control request behind it: nothing to send the agent.
pub fn is_synthetic(tool_name: &str, input: &Value) -> bool {
    tool_name == "ExitPlanMode"
        && input.get("codexSyntheticPlan").and_then(Value::as_bool) == Some(true)
}

/// A plan answer waiting to be accepted by the agent.
#[derive(Debug, Clone)]
pub struct Answer {
    chat_session_id: String,
    approved: bool,
    feedback: String,
    synthetic: bool,
}

/// The owner answered a prompt: remember it if it was a plan.
pub fn answering(s: &mut AppState, chat_session_id: &str, tool_use_id: &str, reply: &Reply) {
    let Reply::Plan {
        approved, feedback, ..
    } = reply
    else {
        return;
    };
    let Some(prompt) = s
        .agents
        .prompts
        .get(chat_session_id)
        .and_then(|list| list.iter().find(|p| p.info.tool_use_id == tool_use_id))
        .filter(|p| p.info.kind == PromptKind::Plan)
    else {
        return;
    };
    let answer = Answer {
        chat_session_id: chat_session_id.to_owned(),
        approved: *approved,
        feedback: feedback.as_deref().unwrap_or_default().trim().to_owned(),
        synthetic: is_synthetic(&prompt.info.tool_name, &prompt.info.input),
    };
    s.agents.plan_answers.insert(tool_use_id.to_owned(), answer);
}

/// A synthetic plan was answered via CLI or a paired remote (where
/// [`answering`] never ran on the UI thread). Record it if not already tracked
/// so the immediately following [`resolved`] dispatches the follow-up turn.
pub fn answered_remotely(
    s: &mut AppState,
    chat_session_id: &str,
    tool_use_id: &str,
    approved: bool,
    feedback: String,
) {
    s.agents
        .plan_answers
        .entry(tool_use_id.to_owned())
        .or_insert(Answer {
            chat_session_id: chat_session_id.to_owned(),
            approved,
            feedback,
            synthetic: true,
        });
}

/// The reply did not reach the agent: nothing follows.
pub fn failed(s: &mut AppState, tool_use_id: &str) {
    s.agents.plan_answers.remove(tool_use_id);
}

/// The prompt is gone. Approval of a live plan is `Event::PlanApproved`'s job.
pub fn resolved(s: &mut AppState, tool_use_id: &str) {
    let Some(a) = s.agents.plan_answers.remove(tool_use_id) else {
        return;
    };
    let cs = a.chat_session_id.as_str();
    if !a.synthetic {
        if !a.approved {
            crate::views::chat::set_plan_mode(s, cs, false);
        }
        return;
    }
    let text = if a.approved {
        crate::views::chat::set_plan_mode(s, cs, false);
        "Implement the plan.".to_owned()
    } else if a.feedback.is_empty() {
        return;
    } else {
        crate::views::chat::set_plan_mode(s, cs, true);
        format!(
            "{}\n\nRevise the plan to address this feedback. Do not begin implementation.",
            a.feedback
        )
    };
    let Some(ws) = s
        .sessions
        .iter()
        .find(|(_, list)| list.iter().any(|c| c.id == cs))
        .map(|(ws, _)| ws.clone())
    else {
        return;
    };
    let options = s.composer(cs).options.clone();
    s.dispatch(&ws, cs, text, options, Vec::new());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::{Command, Event, PromptInfo};

    fn state(synthetic: bool) -> AppState {
        let mut s = AppState::default();
        s.sessions.insert(
            "w".into(),
            vec![crate::state::tests_support::session("c", "w")],
        );
        s.apply_event(Event::Prompt {
            workspace_id: "w".into(),
            chat_session_id: "c".into(),
            prompt: PromptInfo {
                tool_use_id: "t".into(),
                tool_name: "ExitPlanMode".into(),
                input: serde_json::json!({ "codexSyntheticPlan": synthetic }),
                kind: PromptKind::Plan,
                via_mcp: false,
            },
        });
        crate::views::chat::set_plan_mode(&mut s, "c", true);
        s
    }

    fn answer(s: &mut AppState, approved: bool, feedback: &str) -> Vec<(String, bool)> {
        let reply = Reply::Plan {
            approved,
            accept_edits: false,
            feedback: Some(feedback.to_owned()),
        };
        answering(s, "c", "t", &reply);
        s.apply_event(Event::PromptResolved {
            chat_session_id: "c".into(),
            tool_use_id: "t".into(),
        });
        s.outbox
            .iter()
            .filter_map(|c| match c {
                Command::SendMessage {
                    prompt, options, ..
                } => Some((prompt.clone(), options.plan_mode)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_synthetic_plan_answer_starts_the_next_turn() {
        let mut s = state(true);
        assert_eq!(
            answer(&mut s, true, ""),
            [("Implement the plan.".to_owned(), false)]
        );
        let mut s = state(true);
        let sent = answer(&mut s, false, " shorter ");
        assert!(sent[0].0.starts_with("shorter\n\nRevise the plan"));
        assert!(sent[0].1, "stays in plan mode");
    }

    #[test]
    fn a_remote_synthetic_plan_answer_starts_the_next_turn() {
        let mut s = state(true);
        s.apply_event(Event::SyntheticPlanAnswered {
            chat_session_id: "c".into(),
            tool_use_id: "t".into(),
            approved: true,
            feedback: String::new(),
        });
        s.apply_event(Event::PromptResolved {
            chat_session_id: "c".into(),
            tool_use_id: "t".into(),
        });
        let sent: Vec<_> = s
            .outbox
            .iter()
            .filter_map(|c| match c {
                Command::SendMessage {
                    prompt, options, ..
                } => Some((prompt.clone(), options.plan_mode)),
                _ => None,
            })
            .collect();
        assert_eq!(sent, [("Implement the plan.".to_owned(), false)]);
    }

    #[test]
    fn a_rejected_live_plan_leaves_plan_mode_and_sends_nothing() {
        let mut s = state(false);
        assert!(answer(&mut s, false, "no").is_empty());
        assert!(!s.composer("c").options.plan_mode);
    }

    #[test]
    fn a_failed_reply_has_no_follow_up() {
        let mut s = state(true);
        let reply = Reply::Plan {
            approved: true,
            accept_edits: false,
            feedback: None,
        };
        answering(&mut s, "c", "t", &reply);
        failed(&mut s, "t");
        resolved(&mut s, "t");
        assert!(s.composer("c").options.plan_mode);
        assert!(
            s.outbox
                .iter()
                .all(|c| !matches!(c, Command::SendMessage { .. }))
        );
    }
}
