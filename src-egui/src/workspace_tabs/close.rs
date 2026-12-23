//! One close route for the strip, its context menu and the window shortcut.
use super::{Tab, close_diff};
use crate::backend::Command;
use crate::i18n::{t, tf};
use crate::state::{Action, AppState, Pane};
use crate::terminal::TermAction;
use crate::ui::modal::Confirm;

#[derive(Debug, Clone)]
pub struct CloseTabs {
    workspace_id: String,
    tabs: Vec<Tab>,
    confirmed: bool,
    pub select_after: Option<Tab>,
}

impl CloseTabs {
    pub fn new(ws: &str, tabs: Vec<Tab>) -> Self {
        Self {
            workspace_id: ws.into(),
            tabs,
            confirmed: false,
            select_after: None,
        }
    }

    fn warning(&self, s: &AppState) -> Option<String> {
        let ws = &self.workspace_id;
        let sessions = s.sessions.get(ws).map(Vec::as_slice).unwrap_or_default();
        let mut dirty = Vec::new();
        let mut closing = Vec::new();
        let mut running = Vec::new();
        let mut draft = None;
        for tab in &self.tabs {
            match tab {
                Tab::Session { session_id } => {
                    let Some(session) = sessions.iter().find(|c| c.id == *session_id) else {
                        continue;
                    };
                    if s.session_running(session_id) {
                        running.push(session);
                    }
                    if s.composers.get(session_id).is_some_and(|c| {
                        !c.text.trim().is_empty()
                            || !c.attachments.is_empty()
                            || !c.pasted.is_empty()
                            || !c.queue.is_empty()
                    }) {
                        draft = Some(session);
                    }
                    closing.push(session);
                }
                Tab::File { path }
                    if s.docs
                        .get(&crate::editor::key(ws, path))
                        .is_some_and(|d| d.is_dirty()) =>
                {
                    dirty.push(path.as_str())
                }
                _ => {}
            }
        }
        let mut parts = Vec::new();
        if running.len() > 1 {
            parts.push(tf(
                "chat",
                "session_running_confirm_close_multi",
                &[("count", &running.len())],
            ));
        } else if let Some(session) = running.first() {
            parts.push(tf(
                "chat",
                "session_running_confirm_close",
                &[("name", &session.name)],
            ));
        } else if let Some(session) = draft {
            parts.push(format!("Close “{}” with unsent work?", session.name));
        } else if let Some(session) = closing
            .iter()
            .find(|c| s.active_session_id(ws) == Some(c.id.as_str()) && c.turn_count > 0)
        {
            parts.push(tf(
                "chat",
                "session_active_confirm_close",
                &[("name", &session.name)],
            ));
        } else if closing.len() == sessions.len()
            && let Some(session) = closing.iter().find(|c| c.turn_count > 0)
        {
            parts.push(tf(
                "chat",
                "session_last_confirm_close",
                &[("name", &session.name)],
            ));
        }
        if !dirty.is_empty() {
            parts.push(format!(
                "Discard unsaved changes in {}? This cannot be undone.",
                dirty.join(", ")
            ));
        }
        (!parts.is_empty()).then(|| parts.join("\n\n"))
    }

    pub fn apply(mut self, s: &mut AppState) {
        if !self.confirmed
            && let Some(body) = self.warning(s)
        {
            self.confirmed = true;
            s.confirm = Some(Confirm {
                title: if self.tabs.len() == 1 && matches!(self.tabs[0], Tab::Session { .. }) {
                    t("chat", "session_close").into()
                } else {
                    "Close tabs?".into()
                },
                body,
                confirm: t("chat", "tab_close").into(),
                danger: true,
                action: Action::CloseTabs(self),
            });
            return;
        }
        let ws = &self.workspace_id;
        let auto_replace = s.sessions.get(ws).is_some_and(|list| list.len() > 1)
            || s.file_tabs.get(ws).is_some_and(|list| !list.is_empty())
            || s.tabs.get(ws).is_some_and(|t| !t.diffs.is_empty());
        // Remove an active file last. Its neighbour then cannot itself be in
        // the batch and get reopened by a deferred OpenFile action.
        self.tabs.sort_by_key(|tab|matches!((tab,s.pane(ws)),(Tab::File{path},Pane::File{path:active}) if active==path));
        for tab in self.tabs {
            match tab {
                Tab::Session { session_id } => {
                    if s.sessions
                        .get(ws)
                        .is_some_and(|list| list.iter().any(|c| c.id == session_id))
                    {
                        s.send(Command::ArchiveSession {
                            workspace_id: ws.clone(),
                            chat_session_id: session_id,
                            auto_replace,
                        });
                    }
                }
                Tab::Terminal { terminal_tab_id } => {
                    s.act(Action::Terminal(TermAction::CloseTab {
                        workspace_id: ws.clone(),
                        tab_id: terminal_tab_id,
                    }))
                }
                Tab::Diff(diff) => close_diff(s, ws, &diff),
                Tab::File { path } => {
                    if self.confirmed {
                        s.docs.remove(&crate::editor::key(ws, &path));
                    }
                    s.close_file_tab(ws, &path);
                }
            }
        }
        if let Some(tab) = self.select_after {
            tab.select(s, ws);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::tests_support::session;

    fn one() -> (AppState, CloseTabs) {
        let mut s = AppState::default();
        s.sessions.insert("w".into(), vec![session("c", "w")]);
        s.active_session.insert("w".into(), "c".into());
        (
            s,
            CloseTabs::new(
                "w",
                vec![Tab::Session {
                    session_id: "c".into(),
                }],
            ),
        )
    }

    #[test]
    fn only_untouched_placeholder_can_disappear_without_a_prompt() {
        let (mut s, close) = one();
        s.sessions.get_mut("w").unwrap()[0].turn_count = 0;
        s.composer("c").text = "unfinished".into();
        close.clone().apply(&mut s);
        assert!(s.confirm.take().is_some());
        assert!(s.outbox.is_empty());
        s.composer("c").text.clear();
        close.apply(&mut s);
        assert!(matches!(
            s.outbox.as_slice(),
            [Command::ArchiveSession {
                auto_replace: false,
                ..
            }]
        ));
    }

    #[test]
    fn active_history_requires_confirmation_and_file_tab_keeps_a_chat() {
        let (mut s, close) = one();
        s.sessions.get_mut("w").unwrap()[0].turn_count = 2;
        s.file_tabs.insert("w".into(), vec!["f".into()]);
        close.apply(&mut s);
        assert!(s.outbox.is_empty());
        let Action::CloseTabs(yes) = s.confirm.take().unwrap().action else {
            panic!()
        };
        yes.apply(&mut s);
        assert!(matches!(
            s.outbox.as_slice(),
            [Command::ArchiveSession {
                auto_replace: true,
                ..
            }]
        ));
    }
}
