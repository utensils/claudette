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
/// `contextOverflowDetection.ts`; the rest cover usage and rate limits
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
    /// (`subtype != "success"`) qualifies: a successful answer that happens
    /// to mention "rate limit" must never end the session.
    pub fn for_turn_result(subtype: &str, result: Option<&str>) -> Option<Self> {
        if subtype == "success" {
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
                EndReason::for_turn_result("error", Some(text)),
                Some(EndReason::Limit),
                "{text}"
            );
        }
        // A generic failure is not a limit: it ends on the exit path instead.
        assert_eq!(
            EndReason::for_turn_result("error", Some("Codex refused the prompt.")),
            None
        );
        assert_eq!(EndReason::for_turn_result("error", None), None);
        // A successful answer mentioning limits never ends the session.
        assert_eq!(
            EndReason::for_turn_result("success", Some("I added rate limit handling.")),
            None
        );
    }
}
