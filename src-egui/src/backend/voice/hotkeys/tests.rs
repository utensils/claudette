//! End-to-end input frames through the real keymap and controller. Commands
//! stay in the test outbox. No microphone, speech framework or listener.
use super::*;
use crate::backend::voice::{VoiceUpdate, apply_update};
use egui::{Modifiers, RawInput};

fn chat() -> AppState {
    let mut s = AppState {
        view: View::Workspace,
        workspaces: vec![crate::state::tests_support::workspace("w")],
        selected_workspace: Some("w".into()),
        ..Default::default()
    };
    s.active_session.insert("w".into(), "a".into());
    s.settings
        .insert("keybinding:voice.hold".into(), "code:AltRight".into());
    s
}

fn frame(
    s: &mut AppState,
    events: Vec<Event>,
    changes: &[u32],
    allow: bool,
    focused: bool,
) -> Vec<Event> {
    s.os.refresh_keymap(&s.settings);
    let mut rest = Vec::new();
    let mut output = Context::default().run_ui(
        RawInput {
            events,
            focused,
            ..Default::default()
        },
        |ui| {
            route(
                ui.ctx(),
                s,
                allow,
                changes.iter().copied().filter_map(decode),
            );
            rest = ui.input(|i| i.events.clone());
        },
    );
    output.textures_delta.clear();
    rest
}

fn cmds(s: &AppState) -> Vec<VoiceCmd> {
    s.outbox
        .iter()
        .filter_map(|m| match m {
            Command::Voice(c) => Some(c.clone()),
            _ => None,
        })
        .collect()
}
fn toggle() -> Event {
    keymap::key_event(&keymap::parse("mod+shift+m").unwrap())
}
fn key(pressed: bool, repeat: bool, modifiers: Modifiers) -> Event {
    Event::Key {
        key: Key::A,
        physical_key: Some(Key::Q),
        pressed,
        repeat,
        modifiers,
    }
}

const OPTION: u32 = 1 << 19;
const RIGHT: u32 = 61 << 24 | OPTION | 0x40;
const LEFT: u32 = 58 << 24 | OPTION | 0x20;
const UP: u32 = 61 << 24;

#[test]
fn toggle_blocks_new_starts_over_modal_but_still_stops_and_cancels() {
    let mut s = chat();
    frame(&mut s, vec![toggle()], &[], false, true);
    assert!(cmds(&s).is_empty());
    assert!(frame(&mut s, vec![toggle()], &[], true, true).is_empty());
    assert!(matches!(
        cmds(&s)[..],
        [VoiceCmd::Start {
            generation: 1,
            source: crate::backend::voice::Source::Shortcut,
            provider: crate::backend::voice::Provider::System
        }]
    ));
    apply_update(&mut s, VoiceUpdate::Started { generation: 1 });
    frame(&mut s, vec![toggle()], &[], false, true);
    assert!(matches!(
        cmds(&s)[1],
        VoiceCmd::Stop {
            generation: 1,
            provider: crate::backend::voice::Provider::System
        }
    ));
    assert_eq!(s.voice.controller.phase(), &Phase::Transcribing);
    frame(&mut s, vec![toggle()], &[], false, true);
    assert_eq!(s.voice.controller.phase(), &Phase::Idle);
    apply_update(
        &mut s,
        VoiceUpdate::Final {
            generation: 1,
            text: "too late".into(),
        },
    );
    assert!(s.composer("a").text.is_empty());
    frame(&mut s, vec![toggle()], &[], true, true);
    frame(&mut s, vec![toggle()], &[], true, true);
    assert_eq!(s.voice.controller.phase(), &Phase::Idle);
    assert_eq!(cmds(&s).len(), 4);
}

#[test]
fn right_option_releases_in_the_original_chat_even_with_left_down() {
    let mut s = chat();
    frame(
        &mut s,
        vec![],
        &[LEFT, 58 << 24, RIGHT | 1 << 18, UP, RIGHT | 1 << 17, UP],
        true,
        true,
    );
    frame(&mut s, vec![], &[RIGHT, UP], false, true);
    assert!(
        cmds(&s).is_empty(),
        "left option, AltGr, shift and modals must not start"
    );
    frame(&mut s, vec![], &[RIGHT], true, true);
    apply_update(&mut s, VoiceUpdate::Started { generation: 1 });
    s.active_session.insert("w".into(), "b".into());
    frame(&mut s, vec![], &[UP | OPTION | 0x20], false, true);
    assert!(matches!(
        cmds(&s)[..],
        [
            VoiceCmd::Start {
                generation: 1,
                source: crate::backend::voice::Source::Shortcut,
                provider: crate::backend::voice::Provider::System
            },
            VoiceCmd::Stop {
                generation: 1,
                provider: crate::backend::voice::Provider::System
            }
        ]
    ));
    apply_update(
        &mut s,
        VoiceUpdate::Final {
            generation: 1,
            text: "first".into(),
        },
    );
    assert_eq!(s.composer("a").text, "first");
    assert!(s.composer("b").text.is_empty());
}

#[test]
fn quick_press_focus_loss_and_old_keyup_do_not_leave_or_stop_another_capture() {
    let mut s = chat();
    frame(&mut s, vec![], &[RIGHT, UP], true, true);
    assert_eq!(cmds(&s).len(), 2);
    apply_update(
        &mut s,
        VoiceUpdate::Final {
            generation: 1,
            text: String::new(),
        },
    );
    frame(&mut s, vec![], &[RIGHT], true, true);
    frame(&mut s, vec![], &[], false, false);
    frame(&mut s, vec![], &[], false, false);
    assert_eq!(cmds(&s).len(), 4);
    apply_update(
        &mut s,
        VoiceUpdate::Final {
            generation: 2,
            text: String::new(),
        },
    );
    frame(&mut s, vec![], &[RIGHT], true, true);
    frame(&mut s, vec![toggle()], &[], true, true);
    frame(&mut s, vec![toggle()], &[], true, true);
    frame(&mut s, vec![], &[UP], true, true);
    assert!(matches!(
        s.voice.controller.phase(),
        Phase::Listening { .. }
    ));
    assert_eq!(cmds(&s).len(), 7);
}

#[test]
fn hold_uses_physical_key_and_swallows_printable_repeats() {
    let mut s = chat();
    s.settings
        .insert("keybinding:voice.hold".into(), "code:KeyQ".into());
    let press = vec![
        key(true, false, Modifiers::NONE),
        Event::Text("a".into()),
        key(true, true, Modifiers::NONE),
        Event::Text("a".into()),
    ];
    let rest = frame(&mut s, press, &[], true, true);
    assert!(rest.is_empty(), "{rest:?}");
    assert_eq!(cmds(&s).len(), 1);
    frame(
        &mut s,
        vec![key(false, false, Modifiers::SHIFT)],
        &[],
        false,
        true,
    );
    assert_eq!(cmds(&s).len(), 2);
}

#[test]
fn disabled_and_rebound_hotkeys_and_shortcut_capture_are_respected() {
    let mut s = chat();
    s.settings
        .insert("keybinding:voice.toggle".into(), "disabled".into());
    s.settings
        .insert("keybinding:voice.hold".into(), "disabled".into());
    frame(&mut s, vec![toggle()], &[RIGHT, UP], true, true);
    assert!(cmds(&s).is_empty());
    s.settings.remove("keybinding:voice.hold");
    s.settings
        .insert("voice_hold_hotkey".into(), "AltLeft".into());
    s.settings_ui.workspace.keyboard.rebinding = Some("voice.hold".into());
    frame(&mut s, vec![], &[LEFT], true, true);
    assert_eq!(s.voice.captured_modifier, Some("AltLeft"));
    assert!(cmds(&s).is_empty());
    s.settings_ui.workspace.keyboard.rebinding = None;
    frame(&mut s, vec![], &[LEFT, 58 << 24], true, true);
    assert_eq!(cmds(&s).len(), 2);
}

#[test]
fn focus_lost_and_regained_within_one_frame_still_ends_a_hold() {
    let mut s = chat();
    frame(&mut s, vec![], &[RIGHT], true, true);
    frame(
        &mut s,
        vec![Event::WindowFocused(false), Event::WindowFocused(true)],
        &[],
        true,
        true,
    );
    assert!(matches!(
        cmds(&s)[1],
        VoiceCmd::Stop {
            generation: 1,
            provider: crate::backend::voice::Provider::System
        }
    ));
}

#[test]
fn terminal_archive_and_settings_never_start_a_recording() {
    let mut s = chat();
    s.panes.insert("w".into(), Pane::Terminal);
    frame(&mut s, vec![toggle()], &[RIGHT], true, true);
    s.panes.clear();
    s.view = View::Settings;
    frame(&mut s, vec![toggle()], &[RIGHT], true, true);
    s.view = View::Workspace;
    s.workspaces[0].worktree_path = None;
    frame(&mut s, vec![toggle()], &[RIGHT], true, true);
    assert!(cmds(&s).is_empty());
}
