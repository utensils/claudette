//! Whether the chosen review model can host a review, so the UI can say so
//! next to the setting instead of failing when Review is clicked.

use serde::Serialize;

use crate::agent_backend::{AgentBackendConfig, AgentBackendKind, AgentBackendRuntimeHarness};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewModelIssueCode {
    /// The backend is gone, or its provider is switched off for the app.
    BackendUnavailable,
    /// The backend exists but is turned off.
    BackendDisabled,
    /// The backend runs an ACP agent, which can't be held to read-only.
    BackendNotAllowed,
}

/// Why a review can't run on the chosen model. The choice itself is kept and
/// never swapped for another.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReviewModelIssue {
    pub code: ReviewModelIssueCode,
    /// The backend's label, or its id when it no longer exists.
    pub backend: String,
    /// English detail, for logs and command output. The UI translates `code`.
    pub message: String,
}

impl ReviewModelIssue {
    pub fn unavailable(backend_id: &str, message: String) -> Self {
        Self {
            code: ReviewModelIssueCode::BackendUnavailable,
            backend: backend_id.to_string(),
            message,
        }
    }
}

/// Whether reviews may run on `harness`.
// TODO(#1351): share this with the review workspace op's harness check.
pub fn harness_allowed(harness: AgentBackendRuntimeHarness) -> bool {
    match harness {
        AgentBackendRuntimeHarness::ClaudeCode | AgentBackendRuntimeHarness::CodexAppServer => true,
        AgentBackendRuntimeHarness::AntigravityAcp | AgentBackendRuntimeHarness::Acp => false,
    }
}

/// What stops a review on `backend`, the one a run would use.
pub fn backend_issue(backend: &AgentBackendConfig) -> Option<ReviewModelIssue> {
    // Claude Code itself: always there, and never read as disabled.
    if backend.kind == AgentBackendKind::Anthropic {
        return None;
    }
    let label = &backend.label;
    // First, because turning the backend on would not help.
    let (code, message) = if !harness_allowed(backend.effective_harness()) {
        (
            ReviewModelIssueCode::BackendNotAllowed,
            format!(
                "Pull request reviews can't run on {label}: it is an ACP agent, which can't be \
                 held to read-only"
            ),
        )
    } else if !backend.enabled {
        (
            ReviewModelIssueCode::BackendDisabled,
            format!("{label} is turned off in Settings"),
        )
    } else {
        return None;
    };
    Some(ReviewModelIssue {
        code,
        backend: label.clone(),
        message,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code(mut backend: AgentBackendConfig, enabled: bool) -> Option<ReviewModelIssueCode> {
        backend.enabled = enabled;
        backend_issue(&backend).map(|i| i.code)
    }

    #[test]
    fn claude_and_codex_can_review() {
        for backend in [
            AgentBackendConfig::builtin_anthropic(),
            AgentBackendConfig::builtin_codex_native(),
            AgentBackendConfig::builtin_ollama(),
        ] {
            assert_eq!(code(backend, true), None);
        }
        assert_eq!(code(AgentBackendConfig::builtin_anthropic(), false), None);
    }

    #[test]
    fn acp_agents_are_refused_whether_on_or_off() {
        let custom = AgentBackendConfig {
            id: "goose".into(),
            kind: AgentBackendKind::CustomAcp,
            ..AgentBackendConfig::builtin_ollama()
        };
        for backend in [AgentBackendConfig::builtin_antigravity(), custom] {
            for enabled in [true, false] {
                assert_eq!(
                    code(backend.clone(), enabled),
                    Some(ReviewModelIssueCode::BackendNotAllowed)
                );
            }
        }
    }

    #[test]
    fn a_backend_that_is_off_is_reported() {
        assert_eq!(
            code(AgentBackendConfig::builtin_codex_native(), false),
            Some(ReviewModelIssueCode::BackendDisabled)
        );
    }
}
