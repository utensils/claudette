//! All chat launch points converge here. A restored session loads its real
//! transcript. Only a create response may seed a new draft or send a pin.
#[cfg(test)]
use crate::backend::voice::VoiceCmd;
use crate::backend::{Command, ToastKind, sessions::Launch};
use crate::state::{AppState, Pane, View};
use crate::views::chat::{model_picker, set_model};
use claudette::model::{ChatSession, PinnedPrompt};

pub fn open(s: &mut AppState, workspace_id: String, chat_session_id: String) {
    if s.opening_session
        .as_ref()
        .is_some_and(|(w, c)| w == &workspace_id && c == &chat_session_id)
    {
        return;
    }
    // Select before queuing the lookup so a cold workspace lists all its
    // other chats too. On failure it remains usable at its previous tab.
    if s.selected_workspace.as_ref() != Some(&workspace_id) || s.view != View::Workspace {
        s.select_workspace(&workspace_id);
    }
    s.opening_session = Some((workspace_id.clone(), chat_session_id.clone()));
    s.send(Command::OpenSession {
        workspace_id,
        chat_session_id,
    });
}

pub fn opened(s: &mut AppState, ws: String, cs: String, result: Result<ChatSession, String>) {
    let requested = s
        .opening_session
        .as_ref()
        .is_some_and(|(w, c)| w == &ws && c == &cs);
    if requested {
        s.opening_session = None;
    }
    let row = match result {
        Ok(row) => row,
        Err(e) => {
            s.toasts
                .push(ToastKind::Error, format!("Could not open this chat: {e}"));
            return;
        }
    };
    // The workspace may have been evicted while the worker ran.
    let Some(list) = s.sessions.get_mut(&ws) else {
        return;
    };
    if let Some(existing) = list.iter_mut().find(|r| r.id == cs) {
        *existing = row;
    } else {
        list.push(row);
        list.sort_by_key(|s| s.sort_order);
    }
    s.recent_sessions.remove(&ws);
    if requested && s.view == View::Workspace && s.selected_workspace.as_ref() == Some(&ws) {
        s.active_session.insert(ws.clone(), cs.clone());
        s.panes.insert(ws, Pane::Chat);
        s.ensure_transcript(&cs);
    } else {
        // Leave the current view alone. A workspace with no selection
        // must still be able to load the restored chat on the next visit.
        s.active_session.entry(ws).or_insert(cs);
    }
}

pub fn start(s: &mut AppState, ws: &str, launch: Launch) {
    s.send(Command::CreateSession {
        workspace_id: ws.into(),
        launch: Some(Box::new(launch)),
    });
}

/// Resolve the exact pair. A disabled provider must never route a prompt
/// to another backend with a colliding model id.
pub fn qualified<'a>(
    models: &'a [model_picker::PickerModel],
    id: &str,
    provider: Option<&str>,
) -> Option<&'a model_picker::PickerModel> {
    let wanted = provider.filter(|v| !v.is_empty()).unwrap_or("anthropic");
    models
        .iter()
        .find(|m| m.id == id && m.backend_id.as_deref().unwrap_or("anthropic") == wanted)
}

pub fn pin(s: &mut AppState, ws: &str, cs: &str, pin: PinnedPrompt) {
    if (pin.new_session || pin.auto_send)
        && let Some(generation) = s.voice.controller.cancel(cs)
    {
        s.send(Command::Voice(s.voice.stop(generation)));
    }
    if pin.new_session {
        start(s, ws, Launch::Pin(pin));
    } else {
        apply_pin(s, ws, cs, pin);
    }
}

pub fn configure(s: &mut AppState, cs: &str, launch: Launch) {
    let Some(ws) = s.workspace_of_session(cs).map(|w| w.id.clone()) else {
        return;
    };
    match launch {
        Launch::Model { id, provider } => select(s, cs, &id, Some(&provider)),
        Launch::Pin(pin) => apply_pin(s, &ws, cs, pin),
    }
}

fn select(s: &mut AppState, cs: &str, id: &str, provider: Option<&str>) {
    let models = s.agents.models();
    if let Some(model) = qualified(&models, id, provider) {
        set_model(s, cs, model);
    }
}

fn apply_pin(s: &mut AppState, ws: &str, cs: &str, pin: PinnedPrompt) {
    let mut persist = Vec::new();
    let c = s.composer(cs);
    for (key, value, option) in [
        ("plan_mode", pin.plan_mode, &mut c.options.plan_mode),
        (
            "thinking_enabled",
            pin.thinking_enabled,
            &mut c.options.thinking,
        ),
        ("fast_mode", pin.fast_mode, &mut c.options.fast),
        ("chrome_enabled", pin.chrome_enabled, &mut c.options.chrome),
    ] {
        if let Some(value) = value {
            *option = value;
            c.dirty_options = true;
            // In-place overrides last for this run. Plan always persists.
            if pin.new_session || key == "plan_mode" {
                persist.push((key, value));
            }
        }
    }
    for (key, value) in persist {
        s.set_setting(&format!("{key}:{cs}"), value.to_string());
    }
    if let Some(id) = &pin.model {
        select(s, cs, id, pin.model_provider.as_deref());
    }
    let c = s.composer(cs);
    c.slash = Default::default();
    if pin.auto_send {
        c.text = pin.prompt;
        c.pasted.clear();
        s.start_turn(ws, cs);
    } else if c.text.is_empty() {
        c.text = pin.prompt;
    } else {
        c.text.insert(0, ' ');
        c.text.insert_str(0, &pin.prompt);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::Event;
    use crate::state::tests_support::{session, workspace};

    fn setup() -> AppState {
        let mut s = AppState::default();
        s.workspaces.push(workspace("w"));
        s.sessions.insert("w".into(), vec![session("a", "w")]);
        s.active_session.insert("w".into(), "a".into());
        s.composer("a").text = "keep this".into();
        s
    }

    fn prompt() -> PinnedPrompt {
        PinnedPrompt {
            id: 2,
            repo_id: None,
            display_name: "Review".into(),
            prompt: "Test".into(),
            auto_send: false,
            plan_mode: Some(true),
            fast_mode: None,
            thinking_enabled: Some(false),
            chrome_enabled: Some(true),
            new_session: false,
            model: Some("haiku".into()),
            model_provider: Some("anthropic".into()),
            sort_order: 0,
            created_at: String::new(),
        }
    }

    #[test]
    fn disabled_provider_never_picks_a_matching_claude_id_and_text_is_prepended() {
        let mut s = setup();
        s.composer("a").options.fast = true;
        pin(
            &mut s,
            "w",
            "a",
            PinnedPrompt {
                model_provider: Some("disabled".into()),
                ..prompt()
            },
        );
        let c = s.composer("a");
        assert_eq!(c.text, "Test keep this");
        assert!(c.options.fast && c.options.plan_mode && c.options.chrome && c.dirty_options);
        assert_eq!(c.options.model.as_deref(), Some("opus"));
        assert_eq!(s.settings["plan_mode:a"], "true");
        assert!(!s.settings.contains_key("chrome_enabled:a"));
    }

    #[test]
    fn pin_targets_only_its_own_create_response_and_rehydrates_with_the_same_options() {
        let mut s = setup();
        let command = s.voice.controller.toggle("a", "keep this", None);
        pin(
            &mut s,
            "w",
            "a",
            PinnedPrompt {
                new_session: true,
                ..prompt()
            },
        );
        assert!(matches!(
            command,
            crate::backend::voice::controller::Directive::Start { .. }
        ));
        assert!(matches!(
            s.outbox.first(),
            Some(Command::Voice(VoiceCmd::Stop { .. }))
        ));
        let Some(Command::CreateSession {
            launch: Some(launch),
            ..
        }) = s.outbox.pop()
        else {
            panic!()
        };
        s.apply_event(Event::SessionCreated(session("b", "w")));
        s.apply_event(Event::SessionCreated(session("c", "w")));
        s.apply_event(Event::ConfigureSession {
            chat_session_id: "b".into(),
            launch,
        });
        assert_eq!(s.composer("a").text, "keep this");
        assert_eq!(s.composer("b").text, "Test");
        assert_eq!(s.composer("c").text, "");
        assert!(s.live.is_empty());
        s.composers.remove("b");
        let o = &s.composer("b").options;
        assert_eq!(o.model.as_deref(), Some("haiku"));
        assert!(o.plan_mode && o.chrome && !o.thinking);
    }

    #[test]
    fn opening_archived_chat_loads_history_once_and_never_opens_a_blank_transcript() {
        let mut s = setup();
        open(&mut s, "w".into(), "b".into());
        open(&mut s, "w".into(), "b".into());
        assert_eq!(
            s.outbox
                .iter()
                .filter(|c| matches!(c, Command::OpenSession { .. }))
                .count(),
            1
        );
        assert_eq!(s.active_session_id("w"), Some("a"));
        opened(&mut s, "w".into(), "b".into(), Ok(session("b", "w")));
        assert!(s.transcripts["b"].loading && !s.transcripts["b"].loaded);
        assert_eq!(s.active_session_id("w"), Some("b"));
        open(&mut s, "w".into(), "a".into());
        s.view = View::Settings;
        opened(&mut s, "w".into(), "a".into(), Ok(session("a", "w")));
        assert_eq!(s.view, View::Settings);
        assert_eq!(s.active_session_id("w"), Some("b"));
        assert_eq!(s.sessions["w"].len(), 2);
    }
}
