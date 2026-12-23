use serde::{Deserialize, Serialize};

/// Why an `agent_sessions` row was closed, stored as lowercase text in
/// `agent_sessions.end_reason`. Only [`EndReason::Completed`] counts as
/// `completed_ok`; every other reason is a failed end.
///
/// There is deliberately no "no reply" value: that is derived at query time
/// from the session's messages, never stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EndReason {
    /// The session ran to a clean end: the process exited 0, the workspace
    /// was archived, or it was put to sleep while idle.
    Completed,
    /// The agent failed: it never initialized, exited non-zero, or its
    /// credentials were rejected.
    Error,
    /// The user ended it: Stop, reset, or a switch to another runtime.
    Stopped,
    /// The conversation was rolled back to a checkpoint or cleared.
    RolledBack,
    /// The workspace was put to sleep while a turn was running.
    Interrupted,
    /// The turn failed on a usage, rate or context-window limit.
    Limit,
}

/// Lowercased substrings that mark a failed turn's message as a limit
/// rather than a generic error. The context-window entries mirror
/// `upstream_message_is_permanent_failure` (gateway) and the UI's
/// the chat's context-overflow detection; the rest cover usage and rate limits
/// (Codex reports "Rate limit reached: …").
const LIMIT_NEEDLES: &[&str] = &[
    "context length",
    "context window",
    "tokens to keep",
    "exceeds the maximum",
    "input is too long",
    "prompt is too long",
    "rate limit",
    "rate_limit",
    "usage limit",
    "limit reached",
    "hit your limit",
];

impl EndReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Error => "error",
            Self::Stopped => "stopped",
            Self::RolledBack => "rolled_back",
            Self::Interrupted => "interrupted",
            Self::Limit => "limit",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        Some(match value {
            "completed" => Self::Completed,
            "error" => Self::Error,
            "stopped" => Self::Stopped,
            "rolled_back" => Self::RolledBack,
            "interrupted" => Self::Interrupted,
            "limit" => Self::Limit,
            _ => return None,
        })
    }

    /// The `agent_sessions.completed_ok` value this reason implies.
    pub fn completed_ok(self) -> bool {
        self == Self::Completed
    }

    /// Reason for an agent process that exited after initializing: a clean
    /// exit completed the session, anything else (including an unknown exit
    /// code, e.g. killed by a signal) is an error.
    pub fn from_process_exit(exit_code: Option<i32>) -> Self {
        if exit_code == Some(0) {
            Self::Completed
        } else {
            Self::Error
        }
    }

    /// Reason for putting a workspace to sleep: idle sessions ended cleanly,
    /// a running turn was interrupted.
    pub fn for_sleep(mid_turn: bool) -> Self {
        if mid_turn {
            Self::Interrupted
        } else {
            Self::Completed
        }
    }

    /// Whether a turn's `result` event reports a limit. Only a failed turn
    /// qualifies: `subtype != "success"` (Codex, ACP) or `is_error: true`
    /// (Claude Code, which reports usage- and context-limit failures as
    /// `subtype: "success"`). A successful answer that happens to mention
    /// "rate limit" must never end the session.
    pub fn for_turn_result(
        subtype: &str,
        is_error: Option<bool>,
        result: Option<&str>,
    ) -> Option<Self> {
        let failed = subtype != "success" || is_error == Some(true);
        if !failed {
            return None;
        }
        let lower = result?.to_ascii_lowercase();
        LIMIT_NEEDLES
            .iter()
            .any(|needle| lower.contains(needle))
            .then_some(Self::Limit)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [EndReason; 6] = [
        EndReason::Completed,
        EndReason::Error,
        EndReason::Stopped,
        EndReason::RolledBack,
        EndReason::Interrupted,
        EndReason::Limit,
    ];

    #[test]
    fn end_reason_round_trips_as_snake_case() {
        for reason in ALL {
            assert_eq!(EndReason::parse(reason.as_str()), Some(reason));
            assert_eq!(
                serde_json::to_value(reason).unwrap(),
                serde_json::json!(reason.as_str())
            );
        }
        let stored: Vec<&str> = ALL.iter().map(|r| r.as_str()).collect();
        assert_eq!(
            stored,
            [
                "completed",
                "error",
                "stopped",
                "rolled_back",
                "interrupted",
                "limit"
            ]
        );
        assert_eq!(EndReason::parse("no_reply"), None);
    }

    #[test]
    fn only_completed_is_completed_ok() {
        for reason in ALL {
            assert_eq!(reason.completed_ok(), reason == EndReason::Completed);
        }
    }

    #[test]
    fn process_exit_maps_zero_to_completed_and_rest_to_error() {
        assert_eq!(EndReason::from_process_exit(Some(0)), EndReason::Completed);
        assert_eq!(EndReason::from_process_exit(Some(1)), EndReason::Error);
        assert_eq!(EndReason::from_process_exit(Some(-9)), EndReason::Error);
        assert_eq!(EndReason::from_process_exit(None), EndReason::Error);
    }

    #[test]
    fn sleep_maps_mid_turn_to_interrupted() {
        assert_eq!(EndReason::for_sleep(true), EndReason::Interrupted);
        assert_eq!(EndReason::for_sleep(false), EndReason::Completed);
    }

    #[test]
    fn turn_result_detects_limits_only_on_failed_turns() {
        for text in [
            "Rate limit reached: primary. Try again after the next reset.",
            "Context window exceeded",
            "Input is too long for requested model",
            "This model's maximum context length is 8192 tokens",
            "Prompt is too long",
            "Usage limit reached",
        ] {
            assert_eq!(
                EndReason::for_turn_result("error", None, Some(text)),
                Some(EndReason::Limit),
                "{text}"
            );
        }
        // A generic failure is not a limit: it ends on the exit path instead.
        assert_eq!(
            EndReason::for_turn_result("error", None, Some("Codex refused the prompt.")),
            None
        );
        assert_eq!(EndReason::for_turn_result("error", None, None), None);
        // A successful answer mentioning limits never ends the session,
        // whether or not the harness sends `is_error`.
        for is_error in [None, Some(false)] {
            assert_eq!(
                EndReason::for_turn_result(
                    "success",
                    is_error,
                    Some("I added rate limit handling; the prompt is too long to inline.")
                ),
                None
            );
        }
    }

    /// Classify a raw Claude Code stream-json `result` line exactly as the
    /// stream loop does: parse it into `StreamEvent`, then hand its fields
    /// to `for_turn_result`.
    fn classify_claude_result(line: &str) -> Option<EndReason> {
        match serde_json::from_str::<crate::agent::StreamEvent>(line).unwrap() {
            crate::agent::StreamEvent::Result {
                subtype,
                is_error,
                result,
                ..
            } => EndReason::for_turn_result(&subtype, is_error, result.as_deref()),
            other => panic!("not a result event: {other:?}"),
        }
    }

    #[test]
    fn claude_limit_results_reported_as_success_with_is_error_are_limits() {
        for line in [
            r#"{"type":"result","subtype":"success","is_error":true,"result":"Prompt is too long","duration_ms":812,"total_cost_usd":0}"#,
            r#"{"type":"result","subtype":"success","is_error":true,"result":"Claude AI usage limit reached|1765213200"}"#,
            r#"{"type":"result","subtype":"success","is_error":true,"result":"You've hit your limit \u00b7 resets 3pm (Europe/London)"}"#,
            r#"{"type":"result","subtype":"success","is_error":true,"result":"API Error: 429 {\"type\":\"error\",\"error\":{\"type\":\"rate_limit_error\"}}"}"#,
        ] {
            assert_eq!(
                classify_claude_result(line),
                Some(EndReason::Limit),
                "{line}"
            );
        }
    }

    #[test]
    fn claude_successful_and_non_limit_error_results_are_not_limits() {
        // A real answer, flagged not-an-error, that mentions limits.
        assert_eq!(
            classify_claude_result(
                r#"{"type":"result","subtype":"success","is_error":false,"result":"Added a usage limit check; the context window is fine."}"#
            ),
            None
        );
        // Older CLIs omit is_error on success.
        assert_eq!(
            classify_claude_result(
                r#"{"type":"result","subtype":"success","result":"Hit your limit of three retries."}"#
            ),
            None
        );
        // A failed turn that is not a limit.
        assert_eq!(
            classify_claude_result(
                r#"{"type":"result","subtype":"error_during_execution","is_error":true,"result":"Tool crashed"}"#
            ),
            None
        );
    }

    #[test]
    fn result_is_error_round_trips_and_is_omitted_when_absent() {
        let parsed: crate::agent::StreamEvent = serde_json::from_str(
            r#"{"type":"result","subtype":"success","is_error":true,"result":"Prompt is too long"}"#,
        )
        .unwrap();
        assert_eq!(serde_json::to_value(&parsed).unwrap()["is_error"], true);
        let parsed: crate::agent::StreamEvent =
            serde_json::from_str(r#"{"type":"result","subtype":"success"}"#).unwrap();
        assert!(
            serde_json::to_value(&parsed)
                .unwrap()
                .get("is_error")
                .is_none()
        );
    }
}
