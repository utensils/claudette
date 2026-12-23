//! Pure models behind the project page and its pull request reviews: no egui
//! and no app state, so the rules are pinned by tests.

pub mod page;
pub mod pulls;
pub mod review;
pub mod time;

use claudette::model::{CodeTrust, Workspace};

/// Whether the workspace was made to review a pull request: every session in
/// it is held to the `review` permission level.
pub fn reviews_pull_request(s: &crate::state::AppState, workspace_id: &str) -> bool {
    s.scm
        .links
        .values()
        .flatten()
        .any(|l| l.workspace_id == workspace_id && l.purpose == "review")
}

/// The level a session's turns run at, as the backend will decide it, by the
/// name shown for it. A review session is held to `review`, whatever level was
/// picked or saved for it.
pub fn session_permission_level<'a>(
    s: &crate::state::AppState,
    chat_session_id: &str,
    picked: &'a str,
) -> &'a str {
    let review = s
        .workspace_of_session(chat_session_id)
        .is_some_and(|w| reviews_pull_request(s, &w.id));
    if review { "review" } else { picked }
}

pub fn permission_level_name(level: &str) -> &str {
    if level == "review" {
        crate::i18n::t("chat", "permission_level_review")
    } else {
        level
    }
}

/// Whether the workspace holds a stranger's code the user has not allowed, so
/// its scripts, env providers and agent config are off. The backend enforces
/// this; the views only explain it and skip prompts for scripts that won't run.
pub fn is_code_untrusted(ws: &Workspace) -> bool {
    ws.code_trust != CodeTrust::Trusted
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::AppState;
    use crate::state::tests_support::{repository, session, workspace};

    #[test]
    fn a_review_session_is_held_to_review_whatever_was_picked() {
        let mut s = AppState::default();
        s.repos.push(repository("r"));
        s.workspaces.push(workspace("w"));
        s.sessions.insert("w".into(), vec![session("c", "w")]);
        assert_eq!(session_permission_level(&s, "c", "full"), "full");

        let link = serde_json::from_value(serde_json::json!({
            "workspace_id": "w", "repo_id": "r", "kind": "pr", "number": 7,
            "url": "", "title": "", "purpose": "review", "reviewed_sha": null,
            "reviewed_at": null, "review_head_sha": null, "created_at": "",
            "review_run": null,
        }))
        .expect("link");
        s.scm.links.insert("r".into(), vec![link]);
        assert_eq!(session_permission_level(&s, "c", "full"), "review");
        assert_eq!(session_permission_level(&s, "other", "full"), "full");
    }

    #[test]
    fn only_a_trusted_workspace_runs_its_code() {
        let mut ws = workspace("w");
        ws.code_trust = CodeTrust::Trusted;
        assert!(!is_code_untrusted(&ws));
        ws.code_trust = CodeTrust::Untrusted;
        assert!(is_code_untrusted(&ws));
    }
}
