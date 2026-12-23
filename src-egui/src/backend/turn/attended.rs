//! Whether someone is there to answer a tool approval. At the Standard level
//! this window asks before a tool the level leaves out; a turn started by a
//! factory, a schedule, the CLI, an agent or a paired device would wait on a
//! card nobody sees, so it is refused at once.

use std::collections::HashSet;
use std::sync::Mutex;

use crate::backend::agent_runtime::{PromptKind, Route, is_approval_tool};

/// The chats whose latest turn nobody watches.
#[derive(Default)]
pub struct Unattended(Mutex<HashSet<String>>);

impl Unattended {
    fn set(&self) -> std::sync::MutexGuard<'_, HashSet<String>> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// `watched`: the send came from this window's composer.
    pub(in crate::backend) fn turn_started(&self, chat_session_id: &str, watched: bool) {
        if watched {
            self.set().remove(chat_session_id);
        } else {
            self.set().insert(chat_session_id.to_owned());
        }
    }

    pub(super) fn contains(&self, chat_session_id: &str) -> bool {
        self.set().contains(chat_session_id)
    }
}

/// `route` for a turn nobody watches: `refusal` in place of a card for a
/// Claude tool. Questions, plans and a provider's own approvals still show.
pub(super) fn unwatched(route: Route, tool: &str, refusal: impl FnOnce() -> Route) -> Route {
    match route {
        Route::Prompt(PromptKind::Permission) if !is_approval_tool(tool) => refusal(),
        route => route,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chat_follows_its_latest_turn() {
        let chats = Unattended::default();
        assert!(!chats.contains("c"));
        chats.turn_started("c", false);
        assert!(chats.contains("c") && !chats.contains("other"));
        chats.turn_started("c", true);
        assert!(!chats.contains("c"));
    }

    #[test]
    fn an_unwatched_turn_is_refused_a_claude_tool_but_can_still_ask() {
        let deny = || Route::Respond(serde_json::json!({ "behavior": "deny" }));
        let route = |kind, tool| unwatched(Route::Prompt(kind), tool, deny);
        assert_eq!(route(PromptKind::Permission, "Bash"), deny());
        for (kind, tool) in [
            (PromptKind::Question, "AskUserQuestion"),
            (PromptKind::Plan, "ExitPlanMode"),
            (PromptKind::Permission, "CodexCommandApproval"),
        ] {
            assert!(matches!(route(kind, tool), Route::Prompt(_)), "{tool}");
        }
    }
}
