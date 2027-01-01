//! Error text for the SCM operations that change something on the provider.

use crate::plugin_runtime::{PluginError, says_nobody_is_signed_in};

/// `error` as shown to the caller of `operation`. When creating or merging a
/// pull request runs out of time the provider may still have done it, so the
/// text says to check before trying again. Other errors are unchanged.
pub fn describe(operation: &str, error: &PluginError) -> String {
    let text = error.to_string();
    // The time limit of the CLI call inside the operation is the same, and can
    // be reported first.
    let timed_out = matches!(error, PluginError::Timeout)
        || matches!(error, PluginError::ScriptError(m) if m.contains("' timed out after "));
    if !timed_out {
        return text;
    }
    match operation {
        "create_pull_request" => format!(
            "{text}. The pull request may have been created: look for it before trying again."
        ),
        "merge_pull_request" => {
            format!("{text}. The pull request may have been merged: check it before trying again.")
        }
        _ => text,
    }
}

/// Whether `error` is a clear no to a `create_pull_request`, so that nothing
/// was opened. Anything else may hide one that was: an answer that got lost, a
/// time limit, or text nobody knows.
pub fn refused_to_create(error: &PluginError) -> bool {
    /// What GitHub and GitLab answer when they do not open one, and what their
    /// tools say when they never asked.
    const NO: [&str; 15] = [
        "no commits between",
        "head sha can't be blank",
        "base sha can't be blank",
        "base ref must be a branch",
        "head ref must be a branch",
        "must be a collaborator",
        "resource not accessible by",
        "does not have the correct permissions",
        "http 400",
        "http 403",
        "http 404",
        "http 422",
        "merge_requests: 400",
        "merge_requests: 403",
        "merge_requests: 404",
    ];
    match error {
        PluginError::CliNotFound(_)
        | PluginError::NoProvider
        | PluginError::OperationNotSupported(_)
        | PluginError::PluginNotFound(_)
        | PluginError::PluginDisabled(_)
        | PluginError::CodeUntrusted(_)
        | PluginError::NeedsReconsent { .. } => true,
        PluginError::Timeout | PluginError::ParseError(_) => false,
        PluginError::ScriptError(said)
        | PluginError::CliAuthError { said, .. }
        | PluginError::CliError { stderr: said, .. } => {
            let text = said.to_lowercase();
            !text.contains("timed out")
                && !text.contains("already exists")
                && (says_nobody_is_signed_in(said) || NO.iter().any(|no| text.contains(no)))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_clear_no_says_that_nothing_was_opened() {
        let script = |said: &str| PluginError::ScriptError(said.into());
        for no in [
            PluginError::OperationNotSupported("create_pull_request".into()),
            script(
                "gh failed: pull request create failed: GraphQL: No commits between main and \
                 feat/x (createPullRequest)",
            ),
            PluginError::CliAuthError {
                cli: "gh".into(),
                said: "gh failed: GraphQL: No commits between main and feat/auth".into(),
            },
            script("gh failed: HTTP 403: Resource not accessible by integration"),
            script("glab failed: POST https://h/api/v4/projects/1/merge_requests: 403 {}"),
            PluginError::CliAuthError {
                cli: "gh".into(),
                said: "To get started with GitHub CLI, please run:  gh auth login".into(),
            },
        ] {
            assert!(refused_to_create(&no), "{no:?}");
        }
        for unclear in [
            PluginError::Timeout,
            PluginError::ParseError("x".into()),
            script("gh failed: no commits between x: Command 'gh' timed out after 120s"),
            script("gh failed: HTTP 502: Bad gateway"),
            // One that is open is found by looking.
            script("gh failed: a pull request for branch \"b\" already exists"),
            script("gh failed: HTTP 422: a pull request already exists for o:b"),
            PluginError::CliAuthError {
                cli: "glab".into(),
                said: "glab failed: read tcp gitlab.auth.corp:443: connection reset".into(),
            },
        ] {
            assert!(!refused_to_create(&unclear), "{unclear:?}");
        }
    }

    #[test]
    fn a_write_that_timed_out_may_have_happened() {
        let inner = "Command 'gh' timed out after 120s";
        for error in [PluginError::Timeout, PluginError::ScriptError(inner.into())] {
            let text = describe("create_pull_request", &error);
            assert!(text.starts_with(&error.to_string()));
            assert!(text.contains("may have been created"), "{text}");
            assert!(describe("merge_pull_request", &error).contains("may have been merged"));
            assert_eq!(describe("list_pull_requests", &error), error.to_string());
        }
        let refused = PluginError::ScriptError("gh failed: already exists".into());
        assert_eq!(
            describe("create_pull_request", &refused),
            refused.to_string()
        );
    }
}
