//! Composers share a selection across the workspace's chats. Late reads
//! must not replace a new selection after a repository edit or a switch.
use super::kit::send;
use crate::backend::{
    ToastKind,
    settings::agents::{Cmd, accounts::Selection},
};
use crate::i18n::t;
use crate::state::AppState;
use claudette::model::WorkspaceClaudeAccountChoice as Choice;
use std::collections::HashMap;

#[derive(Debug, Default)]
pub struct Cache {
    next: u64,
    entries: HashMap<String, Entry>,
}
#[derive(Debug)]
struct Entry {
    request: u64,
    switching: bool,
    value: Option<Result<Box<Selection>, String>>,
}

impl Cache {
    pub fn get(&self, ws: &str) -> Option<&Selection> {
        self.entries
            .get(ws)?
            .value
            .as_ref()?
            .as_ref()
            .ok()
            .map(Box::as_ref)
    }

    pub fn switching(&self, ws: &str) -> bool {
        self.entries.get(ws).is_some_and(|e| e.switching)
    }

    pub fn invalidate(&mut self) {
        self.entries.retain(|_, e| e.switching);
    }

    pub fn retry(&mut self, ws: &str) {
        if self
            .entries
            .get(ws)
            .is_some_and(|e| e.value.as_ref().is_some_and(Result::is_err))
        {
            self.entries.remove(ws);
        }
    }
}

pub fn request(s: &mut AppState, ws: &str, choice: Option<Choice>) {
    let cache = &mut s.settings_ui.agents.accounts;
    if choice.is_none() && cache.entries.contains_key(ws) || cache.switching(ws) {
        return;
    }
    cache.next = cache.next.wrapping_add(1);
    let request = cache.next;
    let previous = cache.entries.remove(ws).and_then(|e| e.value);
    cache.entries.insert(
        ws.into(),
        Entry {
            request,
            switching: choice.is_some(),
            value: previous,
        },
    );
    send(
        s,
        Cmd::WorkspaceAccount {
            workspace: ws.into(),
            request,
            choice,
        },
    );
}

pub fn received(
    s: &mut AppState,
    ws: String,
    request: u64,
    result: Result<Box<Selection>, String>,
) {
    let cache = &mut s.settings_ui.agents.accounts;
    let Some(entry) = cache.entries.get_mut(&ws).filter(|e| e.request == request) else {
        return;
    };
    if entry.switching && result.is_err() {
        cache.entries.remove(&ws);
        s.toasts
            .push(ToastKind::Error, t("chat", "claude_account_switch_failed"));
        return;
    }
    entry.switching = false;
    entry.value = Some(result);
}

#[cfg(test)]
pub(super) fn loaded(s: &mut AppState, ws: &str, id: Option<&str>) {
    request(s, ws, None);
    let n = s.settings_ui.agents.accounts.entries[ws].request;
    received(
        s,
        ws.into(),
        n,
        Ok(Box::new(Selection {
            enabled: Vec::new(),
            default_id: id.map(str::to_owned),
            choice: Choice::Inherit,
            effective_id: id.map(str::to_owned),
        })),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stale_account_read_cannot_override_a_new_request_or_a_switch() {
        let mut s = AppState::default();
        request(&mut s, "w", None);
        request(&mut s, "w", None);
        assert_eq!(s.outbox.len(), 1);
        s.settings_ui.agents.accounts.invalidate();
        loaded(&mut s, "w", Some("orion"));
        received(&mut s, "w".into(), 1, Err("late".into()));
        let c = &s.settings_ui.agents.accounts;
        assert_eq!(c.get("w").unwrap().effective_id.as_deref(), Some("orion"));
        assert!(c.get("other").is_none());
        request(&mut s, "w", Some(Choice::SystemLogin));
        assert!(s.settings_ui.agents.accounts.switching("w"));
        request(&mut s, "w", Some(Choice::Account("other".into())));
        assert_eq!(s.outbox.len(), 3);
        received(&mut s, "w".into(), 3, Err("disabled".into()));
        assert!(!s.settings_ui.agents.accounts.switching("w"));
        assert!(s.settings_ui.agents.accounts.get("w").is_none());
    }
}
