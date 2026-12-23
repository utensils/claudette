//! Reads a workspace's chat while the pointer is on its row, so the click
//! that follows shows it at once.
//!
//! The answers are kept aside, for one workspace at a time, and take effect
//! only when it opens: until then nothing shows, nothing is saved and
//! nothing counts as opened.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use claudette::model::ChatSession;
use egui::{Response, Ui};

use crate::backend::{Command, Event};
use crate::state::AppState;

/// Older answers are read again.
const FRESH: Duration = Duration::from_millis(1500);
/// A pointer slower than this, in points per second, may stop on the row.
const SLOW: f32 = 500.;

#[derive(Default)]
pub struct Prefetch {
    now: Option<Held>,
    /// Workspaces and chats asked for here and not answered yet.
    asked: HashSet<String>,
    /// Those of them that changed after they were asked for.
    stale: HashSet<String>,
}

struct Held {
    workspace: String,
    at: Instant,
    /// The chat that will show.
    chat: Option<String>,
    sessions: Option<Event>,
    messages: Option<Event>,
}

/// Call for the row of a workspace that a click would open.
pub fn row(ui: &Ui, s: &mut AppState, workspace: &str, resp: &Response) {
    if !resp.hovered() || s.sessions.contains_key(workspace) {
        return;
    }
    let (speed, pressed) = ui.input(|i| {
        (
            i.pointer.velocity().length(),
            i.pointer.primary_pressed() && resp.contains_pointer(),
        )
    });
    let held = s.prefetch.now.as_ref();
    let held = held.filter(|h| h.workspace == workspace);
    let again = held.is_none_or(|h| pressed && h.at.elapsed() > FRESH);
    if again && (pressed || speed < SLOW) {
        want(s, workspace);
    }
}

fn want(s: &mut AppState, workspace: &str) {
    if crate::backend::remote::ids::is_remote(workspace)
        || s.is_archived(workspace)
        || s.live.values().any(|l| l.workspace_id == workspace)
    {
        return;
    }
    s.prefetch.now = Some(Held {
        workspace: workspace.to_owned(),
        at: Instant::now(),
        chat: None,
        sessions: None,
        messages: None,
    });
    if s.prefetch.asked.insert(workspace.to_owned()) {
        s.send(Command::LoadSessions {
            workspace_id: workspace.to_owned(),
        });
    }
}

/// The chat a workspace shows: the one it showed last, else the first.
pub fn shown(s: &AppState, workspace: &str, sessions: &[ChatSession]) -> Option<String> {
    s.active_session
        .get(workspace)
        .filter(|id| sessions.iter().any(|c| &c.id == *id))
        .cloned()
        .or_else(|| sessions.first().map(|c| c.id.clone()))
}

/// The chat and the workspace whose stored chats an event tells a change of.
/// An open chat takes the change in; what is read ahead has to be read again.
fn changed(event: &Event) -> (Option<&str>, Option<&str>) {
    match event {
        Event::SystemMessage(msg) | Event::UserMessagePersisted { msg, .. } => {
            (Some(&msg.chat_session_id), None)
        }
        Event::AgentConclusion(card) => (Some(&card.chat_session_id), None),
        Event::SessionReset(chat) => (Some(chat), None),
        Event::AgentAttachment {
            chat_session_id, ..
        }
        | Event::Turn {
            chat_session_id, ..
        }
        | Event::SessionRenamed {
            chat_session_id, ..
        }
        | Event::SessionAdvanced {
            chat_session_id, ..
        } => (Some(chat_session_id), None),
        Event::TurnStarted {
            workspace_id,
            chat_session_id,
            ..
        }
        | Event::SessionArchived {
            workspace_id,
            chat_session_id,
            ..
        }
        | Event::SessionOpened {
            workspace_id,
            chat_session_id,
            ..
        }
        | Event::SessionInvocation {
            workspace_id,
            chat_session_id,
            ..
        } => (Some(chat_session_id), Some(workspace_id)),
        Event::SessionCreated(chat) => (None, Some(&chat.workspace_id)),
        Event::CheckpointRestored {
            workspace_id,
            chat_session_id,
            ..
        } => (chat_session_id.as_deref(), Some(workspace_id)),
        Event::TurnRolledBack { req, .. } => (Some(&req.session_id), Some(&req.workspace_id)),
        _ => (None, None),
    }
}

impl Prefetch {
    /// Something changed: what was read of it before is of no use.
    fn change(&mut self, chat: Option<&str>, workspace: Option<&str>) {
        for id in [chat, workspace].into_iter().flatten() {
            if self.asked.contains(id) {
                self.stale.insert(id.to_owned());
            }
        }
        let has = |h: &Held| {
            let lists = |chat: &str| match &h.sessions {
                Some(Event::Sessions { sessions, .. }) => sessions.iter().any(|c| c.id == chat),
                _ => false,
            };
            workspace == Some(h.workspace.as_str())
                || chat.is_some_and(|c| h.chat.as_deref() == Some(c) || lists(c))
        };
        if self.now.as_ref().is_some_and(has) {
            self.now = None;
        }
    }

    /// Whether an answer was asked for here, and is it too old to use.
    fn answered(&mut self, id: &str) -> Option<bool> {
        let stale = self.stale.remove(id);
        self.asked.remove(id).then_some(stale)
    }
}

/// Keep an answer aside if it was asked for here and its workspace is still
/// closed. Gives back an event that is not.
pub fn intercept(s: &mut AppState, event: Event) -> Option<Event> {
    let (chat, workspace) = changed(&event);
    s.prefetch.change(chat, workspace);
    // These change a list of chats without saying whose. One on its way may
    // be from before.
    if let Event::SessionRenamed { .. } | Event::SessionReset(_) | Event::SessionAdvanced { .. } =
        &event
        && let Some(held) = s.prefetch.now.as_ref().filter(|h| h.sessions.is_none())
    {
        let workspace = held.workspace.clone();
        s.prefetch.change(None, Some(&workspace));
    }
    match &event {
        Event::Sessions {
            workspace_id,
            sessions,
            ..
        } => {
            let Some(stale) = s.prefetch.answered(workspace_id) else {
                return Some(event);
            };
            let open = s.sessions.contains_key(workspace_id);
            if stale {
                if open {
                    s.send(Command::LoadSessions {
                        workspace_id: workspace_id.clone(),
                    });
                } else if s
                    .prefetch
                    .now
                    .as_ref()
                    .is_some_and(|h| h.workspace == *workspace_id)
                {
                    // Wanted once more meanwhile: the row asks again.
                    s.prefetch.now = None;
                }
                return None;
            }
            if open {
                return Some(event);
            }
            let chat = shown(s, workspace_id, sessions);
            let held = s.prefetch.now.as_mut();
            if let Some(held) = held.filter(|h| h.workspace == *workspace_id) {
                held.sessions = Some(event);
                held.chat.clone_from(&chat);
                if let Some(chat_session_id) = chat
                    && !s.transcripts.contains_key(&chat_session_id)
                    && s.prefetch.asked.insert(chat_session_id.clone())
                {
                    s.send(Command::LoadMessages {
                        chat_session_id,
                        before_message_id: None,
                    });
                }
            }
            None
        }
        Event::Messages {
            chat_session_id,
            prepended: false,
            ..
        } => {
            let Some(stale) = s.prefetch.answered(chat_session_id) else {
                return Some(event);
            };
            let open = s.transcripts.contains_key(chat_session_id);
            if stale {
                if open {
                    s.send(Command::LoadMessages {
                        chat_session_id: chat_session_id.clone(),
                        before_message_id: None,
                    });
                }
                return None;
            }
            if open {
                return Some(event);
            }
            let held = s.prefetch.now.as_mut();
            if let Some(held) = held.filter(|h| h.chat.as_ref() == Some(chat_session_id)) {
                held.messages = Some(event);
            }
            None
        }
        Event::SessionListFailed(ws) => {
            s.prefetch.answered(ws);
            Some(event)
        }
        Event::MessagesFailed {
            chat_session_id, ..
        } => {
            if s.prefetch.answered(chat_session_id).is_none() {
                return Some(event);
            }
            // Nobody asked to see it yet. If it is open by now, it is read
            // as any other chat, and that may fail with a message.
            if s.transcripts.contains_key(chat_session_id) {
                s.send(Command::LoadMessages {
                    chat_session_id: chat_session_id.clone(),
                    before_message_id: None,
                });
            }
            None
        }
        _ => Some(event),
    }
}

/// The workspace opens: show what was read. False if there is nothing, and
/// the caller has to ask.
pub fn open(s: &mut AppState, workspace: &str) -> bool {
    let Some(held) = s.prefetch.now.take() else {
        return false;
    };
    let live = s.live.values().any(|l| l.workspace_id == workspace);
    if held.workspace != workspace || held.at.elapsed() > FRESH || live {
        return false;
    }
    let Some(sessions) = held.sessions else {
        // On its way, unless the read failed.
        return s.prefetch.asked.contains(workspace);
    };
    if held.messages.is_some()
        && let Some(chat) = held.chat
    {
        // So that applying the list does not ask for it.
        s.prefetch.asked.insert(chat);
    }
    s.apply_event(sessions);
    if let Some(messages) = held.messages {
        s.apply_event(messages);
    }
    true
}

/// Whether the messages of a chat that opens are read already.
pub fn reads(s: &AppState, chat: &str) -> bool {
    s.prefetch.asked.contains(chat)
}

/// Something outside changed the workspace's chats.
pub fn forget(s: &mut AppState, workspace: &str) {
    let chat = s.prefetch.now.as_ref();
    let chat = chat.filter(|h| h.workspace == workspace);
    let chat = chat.and_then(|h| h.chat.clone());
    s.prefetch.change(chat.as_deref(), Some(workspace));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::tests_support::{session, workspace};

    fn state() -> AppState {
        AppState {
            workspaces: vec![workspace("a"), workspace("b")],
            ..AppState::default()
        }
    }

    fn sessions(ws: &str) -> Event {
        Event::Sessions {
            workspace_id: ws.into(),
            sessions: vec![session(&format!("{ws}-chat"), ws)],
            recent: Vec::new(),
        }
    }

    fn messages(ws: &str) -> Event {
        Event::Messages {
            chat_session_id: format!("{ws}-chat"),
            messages: Vec::new(),
            conclusions: Vec::new(),
            attachments: Vec::new(),
            turns: Vec::new(),
            checkpoints: None,
            prepended: false,
            has_more: false,
        }
    }

    /// Chat reads asked for since the last call: (lists, messages).
    fn asked(s: &mut AppState) -> (usize, usize) {
        let sent = std::mem::take(&mut s.outbox);
        let lists = |c: &&Command| matches!(c, Command::LoadSessions { .. });
        let pages = |c: &&Command| matches!(c, Command::LoadMessages { .. });
        (
            sent.iter().filter(lists).count(),
            sent.iter().filter(pages).count(),
        )
    }

    #[test]
    fn a_prefetched_chat_shows_as_it_opens_and_not_before() {
        let mut s = state();
        s.unseen_done.insert("a".into());
        want(&mut s, "a");
        assert_eq!(asked(&mut s), (1, 0));
        s.apply_event(sessions("a"));
        assert_eq!(asked(&mut s), (0, 1));
        s.apply_event(messages("a"));
        assert!(s.unseen_done.contains("a"), "still unread");
        assert!(s.sessions.is_empty() && s.transcripts.is_empty() && s.active_session.is_empty());

        s.select_workspace("a");
        assert!(s.transcripts["a-chat"].loaded);
        assert!(!s.unseen_done.contains("a"));
        assert_eq!(s.active_session["a"], "a-chat");
        assert_eq!(asked(&mut s), (0, 0), "nothing is read twice");
    }

    #[test]
    fn answers_after_the_click_show_too() {
        let mut s = state();
        want(&mut s, "a");
        s.select_workspace("a");
        assert_eq!(asked(&mut s), (1, 0));
        s.apply_event(sessions("a"));
        assert_eq!(asked(&mut s), (0, 1));
        s.apply_event(messages("a"));
        assert!(s.transcripts["a-chat"].loaded);

        want(&mut s, "b");
        s.apply_event(sessions("b"));
        s.select_workspace("b");
        assert_eq!(asked(&mut s), (1, 1), "the page on its way is enough");
        assert!(!s.transcripts["b-chat"].loaded);
        s.apply_event(messages("b"));
        assert!(s.transcripts["b-chat"].loaded);
    }

    #[test]
    fn a_row_passed_over_leaves_nothing() {
        let mut s = state();
        want(&mut s, "a");
        want(&mut s, "b");
        s.apply_event(sessions("a"));
        s.apply_event(sessions("b"));
        s.apply_event(messages("b"));
        assert!(s.sessions.is_empty() && s.transcripts.is_empty());
        asked(&mut s);
        s.select_workspace("a");
        assert_eq!(asked(&mut s).0, 1, "read again");
    }

    #[test]
    fn a_change_outside_is_read_again() {
        let mut s = state();
        want(&mut s, "a");
        s.apply_event(sessions("a"));
        s.apply_event(messages("a"));
        asked(&mut s);
        crate::remote_state::chats_changed(&mut s, "a".into());
        s.select_workspace("a");
        assert_eq!(asked(&mut s).0, 1);
    }

    fn system(ws: &str) -> Event {
        let msg = serde_json::json!({
            "id": "m", "workspace_id": ws, "chat_session_id": format!("{ws}-chat"),
            "role": "System", "content": "A routine was saved.", "created_at": "",
        });
        Event::SystemMessage(serde_json::from_value(msg).unwrap())
    }

    #[test]
    fn a_read_that_failed_is_tried_again_when_the_chat_opens() {
        let failed = || Event::MessagesFailed {
            chat_session_id: "a-chat".into(),
            error: "disk".into(),
        };
        // Before the click.
        let mut s = state();
        want(&mut s, "a");
        s.apply_event(sessions("a"));
        s.apply_event(failed());
        asked(&mut s);
        s.select_workspace("a");
        assert_eq!(asked(&mut s).1, 1);
        s.apply_event(messages("a"));
        assert!(s.transcripts["a-chat"].loaded);

        // After it.
        let mut s = state();
        want(&mut s, "a");
        s.apply_event(sessions("a"));
        s.select_workspace("a");
        asked(&mut s);
        s.apply_event(failed());
        assert_eq!(asked(&mut s).1, 1);
        // The second failure is the user's to see, and to try again.
        s.apply_event(failed());
        assert_eq!(asked(&mut s).1, 0);
        assert!(!s.transcripts["a-chat"].loading);
        s.ensure_transcript("a-chat");
        assert_eq!(asked(&mut s).1, 1);
    }

    #[test]
    fn a_message_after_the_read_is_not_missed() {
        // The page is here.
        let mut s = state();
        want(&mut s, "a");
        s.apply_event(sessions("a"));
        s.apply_event(messages("a"));
        asked(&mut s);
        s.apply_event(system("a"));
        s.select_workspace("a");
        assert_eq!(asked(&mut s).0, 1, "read again");

        // The list is on its way, and the pointer stays on the row.
        let mut s = state();
        want(&mut s, "a");
        s.apply_event(Event::SessionReset("a-chat".into()));
        want(&mut s, "a");
        s.apply_event(sessions("a"));
        assert!(s.prefetch.now.is_none(), "free to ask again");

        // It is on its way, and the chat opens before it comes.
        let mut s = state();
        want(&mut s, "a");
        s.apply_event(sessions("a"));
        s.apply_event(system("a"));
        s.select_workspace("a");
        s.apply_event(sessions("a"));
        asked(&mut s);
        s.apply_event(messages("a"));
        assert!(!s.transcripts["a-chat"].loaded, "too old");
        assert_eq!(asked(&mut s).1, 1, "read again");
        s.apply_event(messages("a"));
        assert!(s.transcripts["a-chat"].loaded);
    }
}
