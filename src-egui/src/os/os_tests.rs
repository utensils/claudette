use claudette::ops::{OpsHooks, WorkspaceChangeKind};

use super::*;
use crate::backend::lifecycle::{EguiHooks, LifecycleUpdate};
use crate::backend::{Emitter, PromptInfo};
use crate::os::fixtures::{repository, workspace};
use crate::state::LiveTurn;

fn state() -> AppState {
    AppState {
        hydrated: true,
        repos: vec![repository("r1", "alpha", 0)],
        workspaces: vec![workspace("w1", "r1", "one"), workspace("w2", "r1", "two")],
        ..Default::default()
    }
}

fn prompt(id: &str, kind: PromptKind) -> PromptInfo {
    PromptInfo {
        tool_use_id: id.into(),
        tool_name: "AskUserQuestion".into(),
        input: serde_json::json!({}),
        kind,
        via_mcp: false,
    }
}

fn prompt_event(cs: &str, id: &str, kind: PromptKind) -> Event {
    Event::Prompt {
        workspace_id: "w1".into(),
        chat_session_id: cs.into(),
        prompt: prompt(id, kind),
    }
}

fn finished(cs: &str, error: Option<&str>) -> Event {
    Event::Turn {
        chat_session_id: cs.into(),
        update: TurnUpdate::Finished {
            turn_id: None,
            cost_usd: None,
            duration_ms: None,
            input_tokens: None,
            output_tokens: None,
            context_tokens: None,
            error: error.map(str::to_string),
        },
    }
}

#[test]
fn prompts_notify_once_by_kind() {
    let mut s = state();
    let ev = prompt_event("cs", "t1", PromptKind::Question);
    assert_eq!(
        notification_for(&ev, &s),
        Some((Kind::Ask, Some("w1".into())))
    );
    s.apply_event(ev);
    // The same prompt re-announced (e.g. on resubscribe) stays quiet.
    let again = prompt_event("cs", "t1", PromptKind::Question);
    assert_eq!(notification_for(&again, &s), None);
    let plan = prompt_event("cs", "t2", PromptKind::Plan);
    assert_eq!(
        notification_for(&plan, &s),
        Some((Kind::Plan, Some("w1".into())))
    );
    let perm = prompt_event("cs", "t3", PromptKind::Permission);
    assert_eq!(notification_for(&perm, &s).map(|n| n.0), Some(Kind::Ask));
}

#[test]
fn finished_turns_notify_unless_stopped_or_waiting() {
    let mut s = state();
    assert_eq!(
        notification_for(&finished("cs", None), &s),
        None,
        "no live turn"
    );
    s.live.insert("cs".into(), LiveTurn::new("w2".into()));
    assert_eq!(
        notification_for(&finished("cs", None), &s),
        Some((Kind::Finished, Some("w2".into())))
    );
    assert_eq!(
        notification_for(&finished("cs", Some("boom")), &s).map(|n| n.0),
        Some(Kind::Error)
    );
    s.live.get_mut("cs").unwrap().stopping = true;
    assert_eq!(
        notification_for(&finished("cs", None), &s),
        None,
        "user stopped it"
    );
    s.live.get_mut("cs").unwrap().stopping = false;
    s.agents
        .add_prompt("w2".into(), "cs".into(), prompt("t", PromptKind::Plan));
    assert_eq!(
        notification_for(&finished("cs", None), &s),
        None,
        "attention already sent"
    );
}

#[test]
fn fire_records_banner_only_when_unfocused() {
    let mut s = state();
    fire(&mut s, Kind::Ask, Some("w1"), false);
    fire(&mut s, Kind::Finished, Some("w1"), true);
    let n: Vec<&Notice> = s.os.notices.iter().collect();
    assert_eq!(n.len(), 2);
    assert!(n[0].banner && n[0].sound == "Default");
    assert!(!n[1].banner);
    s.settings.insert("cesp_muted".into(), "true".into());
    assert!(
        record(&mut s, Kind::SessionStart, None, true).is_none(),
        "nothing to run"
    );
}

#[test]
fn ops_hooks_emit_changes_and_notifications() {
    let (emitter, rx) = Emitter::test_pair();
    let hooks = EguiHooks::emitting(emitter);
    hooks.workspace_changed("w1", WorkspaceChangeKind::Archived);
    hooks.notification(Kind::SessionStart);
    assert_eq!(
        hooks.changes(),
        vec![("w1".into(), WorkspaceChangeKind::Archived)]
    );
    assert_eq!(hooks.notifications(), vec![Kind::SessionStart]);
    let events: Vec<Event> = rx.try_iter().collect();
    assert!(matches!(
        &events[0],
        Event::Lifecycle(u) if matches!(**u, LifecycleUpdate::Changed { kind: WorkspaceChangeKind::Archived, .. })
    ));
    assert!(matches!(events[1], Event::Notify(Kind::SessionStart)));
    // The UI side: the hook's notification becomes a sound-only notice and
    // the archive reconciles the sidebar (and so the tray model).
    let mut s = state();
    s.selected_workspace = Some("w1".into());
    s.view = View::Workspace;
    let note = notification_for(&events[1], &s);
    assert_eq!(note, Some((Kind::SessionStart, None)));
    for e in events {
        s.apply_event(e);
    }
    assert_eq!(s.selected_workspace, None);
    let names: Vec<String> = tray::model(&s)
        .items
        .iter()
        .filter_map(|i| match i {
            tray::TrayItem::Workspace { label, .. } => Some(label.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(names, ["  two  ○ Idle"]);
}

#[test]
fn ipc_ui_calls_update_state() {
    let mut s = state();
    assert!(
        run_ipc(
            &mut s,
            ipc::UiCall::SelectWorkspace {
                workspace_id: "nope".into()
            }
        )
        .is_err()
    );
    run_ipc(
        &mut s,
        ipc::UiCall::SelectWorkspace {
            workspace_id: "w2".into(),
        },
    )
    .unwrap();
    assert_eq!(s.selected_workspace.as_deref(), Some("w2"));
    assert_eq!(s.view, View::Workspace);

    let send = |content: &str| ipc::UiCall::SendMessage {
        workspace_id: "w2".into(),
        from_agent: false,
        send: Box::new(crate::os::ipc_send::SendParams {
            chat_session_id: "cs".into(),
            content: content.into(),
            model: Some("sonnet".into()),
            effort: Some("high".into()),
            plan_mode: Some(true),
            thinking: Some(true),
            permission_level: Some("readonly".into()),
            ..Default::default()
        }),
        send_ack_id: Some(7),
    };
    let r = run_ipc(&mut s, send("hello")).unwrap();
    assert_eq!(r["queued"], false);
    assert!(s.live.contains_key("cs"));
    assert!(s.outbox.iter().any(|c| matches!(
        c,
        Command::SendMessage { prompt, options, cli, .. }
            if prompt == "hello"
                && options.plan_mode
                && options.model.as_deref() == Some("sonnet")
                && options.permission_level == "readonly"
                && options.effort.as_deref() == Some("high")
                && options.thinking
                && cli.unattended
                && cli.send_ack_id == Some(7)
    )));
    // While the turn runs, a second message queues like the composer does,
    // dropping the immediate ack id while preserving `unattended`.
    let r = run_ipc(&mut s, send("next")).unwrap();
    assert_eq!(r["queued"], true);
    assert_eq!(s.composer("cs").queue.items.len(), 1);
    assert!(s.composer("cs").queue.items[0].cli.unattended);
    assert_eq!(s.composer("cs").queue.items[0].cli.send_ack_id, None);
    assert!(run_ipc(&mut s, send("  ")).is_err());

    run_ipc(
        &mut s,
        ipc::UiCall::StopAgent {
            chat_session_id: "cs".into(),
            from_agent: false,
        },
    )
    .unwrap();
    assert!(s.live["cs"].stopping);
    run_ipc(
        &mut s,
        ipc::UiCall::OpenSettings {
            section: Some("keyboard".into()),
        },
    )
    .unwrap();
    assert_eq!(s.view, View::Settings);
    assert_eq!(s.settings_ui.section, "keyboard");
}

#[test]
fn tray_clicks_select_and_route() {
    let mut s = state();
    assert!(run_tray(&mut s, tray::TrayClick::Workspace("w1".into())));
    assert_eq!(s.selected_workspace.as_deref(), Some("w1"));
    s.agents
        .add_prompt("w2".into(), "cs2".into(), prompt("t", PromptKind::Question));
    run_tray(&mut s, tray::TrayClick::Show);
    assert!(s.actions.iter().any(|a| matches!(
        a,
        Action::JumpToPrompt { workspace_id, chat_session_id }
            if workspace_id == "w2" && chat_session_id == "cs2"
    )));
    run_tray(&mut s, tray::TrayClick::Quit);
    assert!(matches!(s.actions.last(), Some(Action::Os(OsAction::Quit))));
}

#[test]
fn quit_asks_while_agents_run() {
    let ctx = egui::Context::default();
    let mut s = state();
    s.live.insert("cs".into(), LiveTurn::new("w1".into()));
    apply(&ctx, &mut s, OsAction::Quit);
    let c = s.confirm.as_ref().expect("confirm");
    assert!(matches!(c.action, Action::Os(OsAction::QuitConfirmed)));
    apply(&ctx, &mut s, OsAction::ShowShortcuts);
    assert!(s.os.shortcuts.is_some());
    apply(&ctx, &mut s, OsAction::CloseShortcuts);
    assert!(s.os.shortcuts.is_none());
}

#[test]
fn shell_commands_map_to_actions() {
    let mut s = state();
    s.selected_workspace = Some("w1".into());
    s.view = View::Workspace;
    run_shell(&mut s, ShellCmd::ToggleLeft, 13.0);
    run_shell(&mut s, ShellCmd::NewWorkspace, 13.0);
    run_shell(&mut s, ShellCmd::ZoomIn, 13.0);
    run_shell(&mut s, ShellCmd::NewTab, 13.0);
    run_shell(&mut s, ShellCmd::ShowShortcuts, 13.0);
    let a = &s.actions;
    assert!(matches!(a[0], Action::ToggleLeft));
    assert!(matches!(&a[1], Action::ShowNewWorkspace(Some(r)) if r == "r1"));
    assert!(matches!(a[2], Action::SetUiFontSize(v) if v == 14.0));
    assert!(matches!(&a[3], Action::NewSession(w) if w == "w1"));
    assert!(matches!(a[4], Action::Os(OsAction::ShowShortcuts)));
}

#[test]
fn keymap_refreshes_only_when_bindings_change() {
    let mut ui = OsUi::default();
    let mut settings = std::collections::HashMap::new();
    ui.refresh_keymap(&settings);
    let g = ui.keymap_gen;
    settings.insert("theme".to_string(), "dark".to_string());
    ui.refresh_keymap(&settings);
    assert_eq!(ui.keymap_gen, g, "unrelated settings keep the keymap");
    settings.insert(
        "keybinding:global.toggle-sidebar".into(),
        "mod+shift+l".into(),
    );
    ui.refresh_keymap(&settings);
    assert_eq!(ui.keymap_gen, g + 1);
    assert_eq!(
        ui.keymap.binding_for(ShellCmd::ToggleLeft),
        Some("mod+shift+l")
    );
}

#[test]
fn edit_menu_events_match_egui_winit() {
    assert!(matches!(
        edit_events(menu::EditInput::Copy, || None)[..],
        [egui::Event::Copy]
    ));
    assert!(matches!(
        &edit_events(menu::EditInput::Paste, || Some("hi".into()))[..],
        [egui::Event::Paste(t)] if t == "hi"
    ));
    assert!(edit_events(menu::EditInput::Paste, || Some(String::new())).is_empty());
    assert!(matches!(
        edit_events(menu::EditInput::Key("mod+z"), || None)[..],
        [egui::Event::Key {
            key: egui::Key::Z,
            pressed: true,
            ..
        }]
    ));
}

#[test]
fn invoking_a_palette_shortcut_again_closes_it_instead_of_reopening() {
    let mut s = state();
    s.selected_workspace = Some("w1".into());
    s.palette = Some(Default::default());
    run_shell(&mut s, ShellCmd::OpenCommandPalette, 15.);
    assert!(s.palette.is_none() && s.actions.is_empty());
    s.finder = Some(Default::default());
    run_shell(&mut s, ShellCmd::OpenFinder, 15.);
    assert!(s.finder.is_none() && s.actions.is_empty());
}

#[test]
fn focus_toggle_and_actual_size_have_distinct_shortcuts() {
    let m = crate::keymap::Keymap::resolve(
        &Default::default(),
        crate::views::settings::sections::workspace::hotkeys::Platform::Mac,
    );
    assert_eq!(m.binding_for(ShellCmd::FocusToggle), Some("mod+0"));
    assert_eq!(m.binding_for(ShellCmd::ResetZoom), Some("mod+shift+0"));
}
