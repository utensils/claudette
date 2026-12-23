//! Escape that nothing else claimed (`global.dismiss-or-stop`): close the chat search, else stop the turn
//! running in the chat on screen.

use egui::{Key, Modifiers};

use crate::state::{Action, AppState, Pane, View};

/// The focused code editor has its own use for Escape (suggestion
/// list, extra cursors, find and go-to widgets, and selection).
pub fn editor_holds(s: &AppState) -> bool {
    let Some(ws) = s.selected_workspace.as_deref() else {
        return false;
    };
    let Pane::File { path } = s.pane(ws) else {
        return false;
    };
    s.docs
        .get(&crate::editor::key(ws, path))
        .is_some_and(|d| d.wants_escape())
}

/// `claimed`: an overlay is up, or a widget, terminal or editor held the
/// keyboard last frame and owns this Escape.
pub fn handle(ctx: &egui::Context, s: &mut AppState, claimed: bool) {
    // A drag in progress is cancelled by the same key.
    if claimed || s.foreground_view() != View::Workspace || ctx.dragged_id().is_some() {
        return;
    }
    let Some(ws) = s.selected_workspace.clone() else {
        return;
    };
    // Diff and checkpoint tabs close on Escape themselves. A file tab does
    // too, but a running turn is stopped first.
    let file = matches!(s.pane(&ws), Pane::File { .. });
    if !file && !matches!(s.pane(&ws), Pane::Chat) {
        return;
    }
    let Some(cs) = s.active_session_id(&ws).map(str::to_owned) else {
        return;
    };
    let searching = !file && s.agents.find.get(&ws).is_some_and(|f| f.open);
    if !searching && !s.session_running(&cs) {
        return;
    }
    if !ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
        return;
    }
    if searching {
        if let Some(find) = s.agents.find.get_mut(&ws) {
            find.open = false;
        }
        ctx.memory_mut(|m| m.request_focus(crate::views::chat::editor_id(&cs)));
    } else {
        s.act(Action::Stop(cs));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(s: &mut AppState, claimed: bool) {
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            events: vec![egui::Event::Key {
                key: Key::Escape,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Modifiers::NONE,
            }],
            ..Default::default()
        };
        let mut out = ctx.run_ui(input, |ui| handle(ui.ctx(), s, claimed));
        out.textures_delta.clear();
    }

    #[test]
    fn escape_in_a_file_view_stops_the_turn_and_keeps_the_file() {
        let mut s = AppState {
            view: View::Workspace,
            selected_workspace: Some("w".into()),
            ..Default::default()
        };
        s.active_session.insert("w".into(), "c".into());
        s.live
            .insert("c".into(), crate::state::LiveTurn::new("w".into()));
        s.panes.insert("w".into(), Pane::File { path: "a".into() });
        press(&mut s, false);
        assert!(matches!(s.actions.as_slice(), [Action::Stop(cs)] if cs == "c"));
    }

    #[test]
    fn escape_closes_search_before_stopping_the_turn() {
        let mut s = AppState {
            view: View::Workspace,
            selected_workspace: Some("w".into()),
            ..Default::default()
        };
        s.active_session.insert("w".into(), "c".into());
        s.live
            .insert("c".into(), crate::state::LiveTurn::new("w".into()));
        press(&mut s, true);
        assert!(s.actions.is_empty(), "someone else owns the key");

        s.agents.find.entry("w".into()).or_default().open();
        press(&mut s, false);
        assert!(!s.agents.find["w"].open && s.actions.is_empty());
        press(&mut s, false);
        assert!(matches!(s.actions.as_slice(), [Action::Stop(cs)] if cs == "c"));
    }

    #[test]
    fn escape_in_a_file_tab_stops_the_turn_unless_the_editor_wants_it() {
        let mut s = AppState {
            view: View::Workspace,
            selected_workspace: Some("w".into()),
            ..Default::default()
        };
        s.active_session.insert("w".into(), "c".into());
        s.live
            .insert("c".into(), crate::state::LiveTurn::new("w".into()));
        s.panes.insert(
            "w".into(),
            Pane::File {
                path: "a.rs".into(),
            },
        );
        let mut doc = crate::editor::Doc::new("w", "a.rs");
        doc.goto = Some(String::new());
        s.docs.insert(crate::editor::key("w", "a.rs"), doc);
        assert!(editor_holds(&s));
        s.docs
            .get_mut(&crate::editor::key("w", "a.rs"))
            .unwrap()
            .goto = None;
        assert!(!editor_holds(&s));
        press(&mut s, false);
        assert!(matches!(s.actions.as_slice(), [Action::Stop(cs)] if cs == "c"));
    }
}
