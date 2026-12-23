//! The intent belongs to one chat, even when its popup is closed. A stale
//! process or a delayed command reply cannot revive a cancelled request.
use std::sync::atomic::{AtomicU64, Ordering};

use claudette::agent_backend::AgentBackendRuntimeHarness as Harness;

pub(crate) use crate::backend::turn::remote_control::{Mode, Status};
use crate::backend::{Command, ToastKind, TurnOptions};
use crate::i18n::t;
use crate::state::AppState;

pub(crate) fn supported(s: &AppState, opts: &TurnOptions) -> bool {
    match opts.backend_id.as_deref() {
        None | Some("anthropic") => opts
            .model
            .as_deref()
            .is_none_or(crate::backend::agent_runtime::is_claude_model),
        Some(id) => s
            .agents
            .backends
            .iter()
            .any(|b| b.id == id && b.effective_harness() == Harness::ClaudeCode),
    }
}

fn busy(s: &AppState, cs: &str) -> bool {
    s.session_running(cs) || s.agents.prompts.contains_key(cs)
}

/// The React composer discards a pending enable when unmounted. Already
/// connected chats, and chats armed for their first message, are independent.
pub(crate) fn on_navigation(s: &mut AppState) {
    if s.agents.remote_controls.is_empty() {
        return;
    }
    let active = s
        .selected_workspace
        .as_deref()
        .filter(|ws| {
            s.view == crate::state::View::Workspace
                && matches!(s.pane(ws), crate::state::Pane::Chat)
        })
        .and_then(|ws| s.active_session.get(ws));
    s.agents
        .remote_controls
        .retain(|id, status| status.mode != Mode::Pending || active == Some(id));
}

pub(crate) fn model_changed(s: &mut AppState, cs: &str) {
    if let Some(status) = s.agents.remote_controls.get(cs)
        && !status.connected_process
        && !matches!(status.mode, Mode::Starting | Mode::Stopping)
        && let Some(c) = s.composers.get(cs)
        && !supported(s, &c.options)
    {
        s.agents.remote_controls.remove(cs);
    }
}

pub(crate) fn toggle(s: &mut AppState, cs: &str) {
    if let Some(status) = s.agents.remote_controls.get(cs) {
        match status.mode {
            Mode::Starting | Mode::Stopping => return,
            Mode::Armed | Mode::Pending => {
                if status.mode == Mode::Pending {
                    s.toasts.push(
                        ToastKind::Info,
                        t("chat", "overflow_remote_cancelled_toast"),
                    );
                }
                s.agents.remote_controls.remove(cs);
                return;
            }
            _ if status.connected_process => return request(s, cs, false),
            _ => {}
        }
    }
    if busy(s, cs) {
        s.agents
            .remote_controls
            .insert(cs.into(), Status::new(0, Mode::Pending));
        s.toasts
            .push(ToastKind::Info, t("chat", "overflow_remote_pending_toast"));
        return;
    }
    request(s, cs, true);
}

fn request(s: &mut AppState, cs: &str, enabled: bool) {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let request = NEXT.fetch_add(1, Ordering::Relaxed);
    let enable = if enabled {
        let opts = s.composer(cs).options.clone();
        if !supported(s, &opts) {
            s.agents.remote_controls.remove(cs);
            return;
        }
        Some(Box::new(opts))
    } else {
        None
    };
    let status = Status::new(
        request,
        if enabled {
            Mode::Starting
        } else {
            Mode::Stopping
        },
    );
    s.agents.remote_controls.insert(cs.into(), status);
    s.send(Command::ClaudeRemote {
        chat: cs.to_owned(),
        request,
        enable,
    });
}

pub(crate) fn after_turn(s: &mut AppState, cs: &str, success: bool) {
    let Some(status) = s.agents.remote_controls.get(cs) else {
        return;
    };
    if !matches!(status.mode, Mode::Pending | Mode::Armed) {
        return;
    }
    // An explicitly queued request also fires after Stop. An armed first
    // launch needs a successful send before there is a session to link.
    if !busy(s, cs) && (success || status.mode == Mode::Pending) {
        request(s, cs, true);
    }
}

pub(crate) fn apply(s: &mut AppState, chat: String, status: Status) {
    let Some(previous) = s.agents.remote_controls.get(&chat) else {
        return;
    };
    if previous.request != status.request {
        return;
    }
    let was_starting = previous.mode == Mode::Starting;
    if status.mode == Mode::Disabled {
        s.agents.remote_controls.remove(&chat);
    } else {
        s.agents.remote_controls.insert(chat.clone(), status);
        model_changed(s, &chat);
    }
    if was_starting {
        s.dispatch_queued(&chat);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::Event;

    #[test]
    fn remote_control_waits_for_one_chat_and_pending_enable_is_cancellable() {
        let mut s = AppState::default();
        s.apply_event(Event::TurnStarted {
            chat_session_id: "c".into(),
            workspace_id: "w".into(),
            pid: 17,
            turn_id: 1,
        });
        toggle(&mut s, "c");
        assert_eq!(s.agents.remote_controls["c"].mode, Mode::Pending);
        after_turn(&mut s, "other", true);
        after_turn(&mut s, "c", true);
        assert_eq!(s.agents.remote_controls["c"].mode, Mode::Pending);
        toggle(&mut s, "c");
        s.live.remove("c");
        after_turn(&mut s, "c", true);
        assert!(
            !s.outbox
                .iter()
                .any(|cmd| matches!(cmd, Command::ClaudeRemote { .. }))
        );
        s.agents
            .remote_controls
            .insert("c".into(), Status::new(0, Mode::Pending));
        after_turn(&mut s, "c", true);
        assert!(
            matches!(s.outbox.last(),Some(Command::ClaudeRemote{enable:Some(_),chat,..}) if chat=="c")
        );
    }

    #[test]
    fn remote_control_armed_does_not_survive_reset_or_a_provider_change() {
        let mut s = AppState::default();
        toggle(&mut s, "c");
        let id = s.agents.remote_controls["c"].request;
        apply(&mut s, "c".into(), Status::new(id, Mode::Armed));
        after_turn(&mut s, "c", false);
        assert_eq!(s.agents.remote_controls["c"].mode, Mode::Armed);
        s.composer("c").options.backend_id = Some("codex".into());
        model_changed(&mut s, "c");
        assert!(!s.agents.remote_controls.contains_key("c"));
        s.composer("c").options.backend_id = None;
        toggle(&mut s, "c");
        s.apply_event(Event::SessionReset("c".into()));
        apply(&mut s, "c".into(), Status::new(id, Mode::Ready));
        assert!(!s.agents.remote_controls.contains_key("c"));
    }

    #[test]
    fn remote_control_navigation_only_cancels_unsubmitted_intent() {
        let mut s = AppState::default();
        s.select_workspace("w");
        s.active_session.insert("w".into(), "c".into());
        s.agents
            .remote_controls
            .insert("c".into(), Status::new(0, Mode::Pending));
        s.agents
            .remote_controls
            .insert("other".into(), Status::new(1, Mode::Armed));
        on_navigation(&mut s);
        assert_eq!(s.agents.remote_controls.len(), 2);
        s.active_session.insert("w".into(), "other".into());
        on_navigation(&mut s);
        assert!(!s.agents.remote_controls.contains_key("c"));
        assert!(s.agents.remote_controls.contains_key("other"));
        s.agents
            .remote_controls
            .insert("other".into(), Status::new(0, Mode::Pending));
        after_turn(&mut s, "other", false);
        assert!(
            matches!(s.outbox.last(), Some(Command::ClaudeRemote{chat,enable:Some(_),..}) if chat=="other")
        );
    }

    #[test]
    fn remote_control_can_stop_while_running_and_ignores_old_events() {
        let mut s = AppState::default();
        toggle(&mut s, "c");
        let old = s.agents.remote_controls["c"].request;
        let live = Status {
            connected_process: true,
            ..Status::new(old, Mode::Live)
        };
        apply(&mut s, "c".into(), live.clone());
        s.apply_event(Event::TurnStarted {
            chat_session_id: "c".into(),
            workspace_id: "w".into(),
            pid: 17,
            turn_id: 1,
        });
        toggle(&mut s, "c");
        let request = s.agents.remote_controls["c"].request;
        assert_ne!(old, request);
        apply(&mut s, "c".into(), live.clone());
        assert_eq!(s.agents.remote_controls["c"].mode, Mode::Stopping);
        assert!(matches!(
            s.outbox.last(),
            Some(Command::ClaudeRemote { enable: None, .. })
        ));
        apply(&mut s, "c".into(), Status::new(request, Mode::Disabled));
        apply(&mut s, "c".into(), live);
        assert!(!s.agents.remote_controls.contains_key("c"));
    }
}
