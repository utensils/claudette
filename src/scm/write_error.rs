//! Error text for the SCM operations that change something on the provider.

use crate::plugin_runtime::PluginError;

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

#[cfg(test)]
mod tests {
    use super::*;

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
