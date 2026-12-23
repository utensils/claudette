//! A message sent from outside the composer (the factory's "Ask the lead"),
//! which leaves the session's draft alone.

use super::outgoing;
use crate::state::AppState;

impl AppState {
    /// Send `content` to the session, queued behind a running turn. Returns
    /// whether it was taken.
    pub fn send_to_session(&mut self, workspace_id: &str, session: &str, content: &str) -> bool {
        if self.is_archived(workspace_id) {
            return false;
        }
        let composer = self.composer(session);
        let chosen = composer.options.clone();
        let (options, cli) = outgoing(composer, chosen, content);
        let busy = self.session_running(session) || self.agents.prompts.contains_key(session);
        let composer = self.composer(session);
        if busy {
            composer
                .queue
                .push_with(content.to_owned(), options, Vec::new(), false, cli);
            return true;
        }
        composer.queue.paused = false;
        self.dispatch_with(
            workspace_id,
            session,
            content.to_owned(),
            options,
            Vec::new(),
            false,
            cli,
            None,
        )
    }
}

#[cfg(test)]
mod tests {
    use crate::state::AppState;

    #[test]
    fn a_message_is_sent_without_touching_the_draft() {
        let mut s = AppState::default();
        s.workspaces
            .push(crate::state::tests_support::workspace("ws"));
        s.composer("cs").text = "half typed".into();
        assert!(s.send_to_session("ws", "cs", "how is it going?"));
        assert!(s.live.contains_key("cs"));
        assert_eq!(s.composer("cs").text, "half typed");
        // A second one waits its turn.
        assert!(s.send_to_session("ws", "cs", "and?"));
        assert_eq!(s.composer("cs").queue.items.len(), 1);
    }
}
