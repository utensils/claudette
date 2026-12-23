use std::collections::HashMap;

use egui::{Key, Modifiers};

use super::*;

fn cmd() -> Modifiers {
    Modifiers::COMMAND
}

fn cmd_shift() -> Modifiers {
    Modifiers::COMMAND | Modifiers::SHIFT
}

fn map(settings: &[(&str, &str)]) -> Keymap {
    let s: HashMap<String, String> = settings
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    Keymap::resolve(&hotkeys::overrides_from_settings(&s), Platform::Mac)
}

fn go(m: &Keymap, key: Key, mods: Modifiers, focus: Focus) -> Option<ShellCmd> {
    route(m, key, None, mods, focus, true)
}

#[test]
fn parses_logical_code_and_named_keys() {
    let c = parse("mod+shift+b").unwrap();
    assert!(c.mods.command && c.mods.shift && !c.mods.alt);
    assert_eq!(c.key, Key::B);
    assert!(!c.by_code);
    let c = parse("mod+shift+code:BracketLeft").unwrap();
    assert_eq!(c.key, Key::OpenBracket);
    assert!(c.by_code);
    assert_eq!(parse("mod+code:KeyD").unwrap().key, Key::D);
    assert_eq!(parse("mod+code:Digit1").unwrap().key, Key::Num1);
    assert_eq!(parse("mod+,").unwrap().key, Key::Comma);
    assert_eq!(parse("mod+`").unwrap().key, Key::Backtick);
    assert_eq!(parse("mod+/").unwrap().key, Key::Slash);
    assert_eq!(parse("shift+tab").unwrap().key, Key::Tab);
    assert_eq!(parse("escape").unwrap().key, Key::Escape);
    assert_eq!(parse("mod+code:Equal").unwrap().key, Key::Equals);
}

#[test]
fn rejects_disabled_empty_and_modifier_only() {
    assert!(parse("").is_none());
    assert!(parse("disabled").is_none());
    assert!(parse("code:AltRight").is_none());
    assert!(parse("mod+").is_none());
    assert!(parse("mod+shift").is_none());
}

#[test]
fn matching_is_exact_on_modifiers() {
    let c = parse("mod+b").unwrap();
    assert!(c.matches(Key::B, None, cmd(), true));
    assert!(!c.matches(Key::B, None, cmd_shift(), true));
    assert!(!c.matches(Key::B, None, Modifiers::NONE, true));
    // Ctrl is distinct from ⌘ on macOS only.
    assert!(!c.matches(Key::B, None, cmd() | Modifiers::CTRL, true));
    // `=` and `+` are one key.
    let z = parse("mod+code:Equal").unwrap();
    assert!(z.matches(Key::Plus, None, cmd(), true));
    // A physical-code binding follows the physical key.
    let d = parse("mod+code:KeyD").unwrap();
    assert!(d.matches(Key::S, Some(Key::D), cmd(), true));
    assert!(!d.matches(Key::D, Some(Key::S), cmd(), true));
}

#[test]
fn defaults_route_like_the_previous_hardcoded_shortcuts() {
    let m = map(&[]);
    let none = Focus::default();
    assert_eq!(go(&m, Key::Num1, cmd(), none), Some(ShellCmd::Jump(0)));
    assert_eq!(go(&m, Key::Num9, cmd(), none), Some(ShellCmd::Jump(8)));
    assert_eq!(shell_cmd("global.jump-to-project-0"), None);
    assert_eq!(go(&m, Key::B, cmd(), none), Some(ShellCmd::ToggleLeft));
    assert_eq!(
        go(&m, Key::B, cmd_shift(), none),
        Some(ShellCmd::ToggleRight)
    );
    assert_eq!(go(&m, Key::D, cmd(), none), Some(ShellCmd::ToggleRight));
    assert_eq!(go(&m, Key::F, cmd(), none), Some(ShellCmd::FindChat));
    assert_eq!(
        go(&m, Key::Tab, Modifiers::SHIFT, none),
        Some(ShellCmd::TogglePlan)
    );
    assert_eq!(
        go(
            &m,
            Key::F,
            cmd(),
            Focus {
                editor: true,
                ..none
            }
        ),
        None
    );
    assert_eq!(
        go(&m, Key::K, cmd(), none),
        Some(ShellCmd::OpenWorkspaceFinder)
    );
    assert_eq!(go(&m, Key::P, cmd(), none), Some(ShellCmd::OpenFinder));
    assert_eq!(
        go(&m, Key::Comma, cmd(), none),
        Some(ShellCmd::OpenSettings)
    );
    assert_eq!(go(&m, Key::T, cmd(), none), Some(ShellCmd::NewTab));
    assert_eq!(
        go(&m, Key::T, cmd_shift(), none),
        Some(ShellCmd::NewTerminalTab)
    );
    assert_eq!(go(&m, Key::J, cmd(), none), Some(ShellCmd::ToggleTerminal));
    assert_eq!(
        go(&m, Key::Backtick, cmd(), none),
        Some(ShellCmd::ToggleTerminal)
    );
    assert_eq!(go(&m, Key::Equals, cmd(), none), Some(ShellCmd::ZoomIn));
    assert_eq!(go(&m, Key::Minus, cmd(), none), Some(ShellCmd::ZoomOut));
    assert_eq!(go(&m, Key::Num0, cmd(), none), Some(ShellCmd::FocusToggle));
    assert_eq!(
        go(&m, Key::Num0, cmd_shift(), none),
        Some(ShellCmd::ResetZoom)
    );
    assert_eq!(
        go(&m, Key::Slash, cmd(), none),
        Some(ShellCmd::ShowShortcuts)
    );
    assert_eq!(
        go(&m, Key::P, cmd_shift(), none),
        Some(ShellCmd::OpenCommandPalette)
    );
    assert_eq!(
        go(&m, Key::N, cmd_shift(), none),
        Some(ShellCmd::NewWorkspace)
    );
    assert_eq!(go(&m, Key::Q, cmd(), none), None);
}

#[test]
fn focused_terminal_keeps_its_chords() {
    let m = map(&[]);
    let term = Focus {
        terminal: true,
        editor: false,
    };
    // ⌘K clears, ⌘D splits, ⌘W closes the pane: none reach the shell.
    assert_eq!(go(&m, Key::F, cmd(), term), None);
    assert_eq!(go(&m, Key::K, cmd(), term), None);
    assert_eq!(go(&m, Key::D, cmd(), term), None);
    assert_eq!(go(&m, Key::W, cmd(), term), None);
    // Terminal-scope chords the shell runs.
    assert_eq!(go(&m, Key::T, cmd(), term), Some(ShellCmd::NewTerminalTab));
    assert_eq!(
        go(&m, Key::OpenBracket, cmd_shift(), term),
        Some(ShellCmd::CycleTab(false))
    );
    assert_eq!(
        go(&m, Key::CloseBracket, cmd_shift(), term),
        Some(ShellCmd::CycleTab(true))
    );
    assert_eq!(
        go(&m, Key::Num0, cmd(), term),
        Some(ShellCmd::TerminalFocusChat)
    );
    assert_eq!(
        go(&m, Key::Backtick, cmd(), term),
        Some(ShellCmd::ToggleTerminal)
    );
    assert_eq!(
        go(&m, Key::Equals, cmd_shift(), term),
        Some(ShellCmd::TerminalZoomIn)
    );
    // Globals still work.
    assert_eq!(go(&m, Key::B, cmd(), term), Some(ShellCmd::ToggleLeft));
    assert_eq!(
        go(&m, Key::B, cmd_shift(), term),
        Some(ShellCmd::ToggleRight)
    );
    assert_eq!(go(&m, Key::P, cmd(), term), Some(ShellCmd::OpenFinder));
}

#[test]
fn terminal_pane_actions_follow_the_effective_keymap() {
    let m = map(&[
        (
            "keybinding:terminal.split-pane-horizontal",
            "mod+shift+code:KeyH",
        ),
        ("keybinding:terminal.open-search", "disabled"),
    ]);
    let term = Focus {
        terminal: true,
        editor: false,
    };
    assert_eq!(
        m.terminal_action(Key::H, None, cmd_shift(), true),
        Some("terminal.split-pane-horizontal")
    );
    assert_eq!(m.terminal_action(Key::D, None, cmd(), true), None);
    assert_eq!(go(&m, Key::D, cmd(), term), Some(ShellCmd::ToggleRight));
    assert_eq!(m.terminal_action(Key::F, None, cmd(), true), None);
    assert_eq!(
        m.terminal_action(Key::ArrowRight, None, Modifiers::ALT, true),
        Some("terminal.focus-pane-right")
    );
    assert_eq!(m.terminal_action(Key::W, None, cmd_shift(), true), None);
}

#[test]
fn focused_editor_keeps_zoom() {
    let m = map(&[]);
    let ed = Focus {
        terminal: false,
        editor: true,
    };
    assert_eq!(go(&m, Key::Equals, cmd(), ed), None);
    assert_eq!(go(&m, Key::Minus, cmd(), ed), None);
    assert_eq!(go(&m, Key::Num0, cmd(), ed), None);
    assert_eq!(go(&m, Key::B, cmd(), ed), Some(ShellCmd::ToggleLeft));
}

#[test]
fn remap_moves_the_live_shortcut() {
    let m = map(&[("keybinding:global.toggle-sidebar", "mod+shift+l")]);
    let none = Focus::default();
    assert_eq!(go(&m, Key::B, cmd(), none), None);
    assert_eq!(
        go(&m, Key::L, cmd_shift(), none),
        Some(ShellCmd::ToggleLeft)
    );
    assert_eq!(m.binding_for(ShellCmd::ToggleLeft), Some("mod+shift+l"));
}

#[test]
fn disabled_binding_unbinds() {
    let m = map(&[("keybinding:global.open-settings", "disabled")]);
    assert_eq!(go(&m, Key::Comma, cmd(), Focus::default()), None);
    assert_eq!(m.binding_for(ShellCmd::OpenSettings), None);
    assert_eq!(m.effective_of("global.open-settings"), None);
}

#[test]
fn remapped_catalogue_chord_wins_over_an_alias() {
    // Rebinding settings onto ⌘J (the terminal alias) routes to settings.
    let m = map(&[("keybinding:global.open-settings", "mod+j")]);
    assert_eq!(
        go(&m, Key::J, cmd(), Focus::default()),
        Some(ShellCmd::OpenSettings)
    );
}

#[test]
fn binding_for_prefers_catalogue_over_alias() {
    let m = map(&[]);
    assert_eq!(m.binding_for(ShellCmd::ToggleRight), Some("mod+d"));
    assert_eq!(m.binding_for(ShellCmd::ToggleTerminal), Some("mod+`"));
    assert_eq!(m.binding_for(ShellCmd::ResetZoom), Some("mod+shift+0"));
}

#[test]
fn take_commands_consumes_only_matched_presses() {
    let m = map(&[]);
    let mut i = egui::InputState::default();
    i.events.extend([
        egui::Event::Key {
            key: Key::B,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: cmd(),
        },
        egui::Event::Key {
            key: Key::X,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        },
        egui::Event::Text("x".into()),
    ]);
    let got = take_commands(&mut i, &m, Focus::default());
    assert_eq!(got, vec![ShellCmd::ToggleLeft]);
    assert_eq!(i.events.len(), 2);
}

#[test]
fn key_event_round_trips_through_route() {
    let m = map(&[]);
    let chord = parse("mod+shift+b").unwrap();
    let egui::Event::Key { key, modifiers, .. } = key_event(&chord) else {
        panic!("not a key event");
    };
    assert_eq!(
        route(&m, key, None, modifiers, Focus::default(), true),
        Some(ShellCmd::ToggleRight)
    );
}

#[test]
fn grouped_keeps_catalogue_order() {
    let groups = grouped(|_| true);
    assert_eq!(groups[0].0, "keyboard_category_navigation");
    let total: usize = groups.iter().map(|(_, l)| l.len()).sum();
    assert_eq!(total, ACTIONS.len());
}

#[test]
fn workspace_tab_shortcuts_route_when_the_terminal_does_not_own_them() {
    let m = map(&[]);
    let term = Focus {
        terminal: true,
        editor: false,
    };
    // Cmd+W belongs to the terminal pane (closes the focused pane) when focused.
    assert!(go(&m, Key::W, cmd(), Focus::default()).is_some());
    assert_eq!(go(&m, Key::W, cmd(), term), None);
    // Bracket tab cycling always routes to the unified workspace tab strip so
    // users can cycle out of a terminal tab back to chat, diffs, or files.
    for (key, expected) in [
        (Key::OpenBracket, ShellCmd::CycleTab(false)),
        (Key::CloseBracket, ShellCmd::CycleTab(true)),
    ] {
        assert_eq!(go(&m, key, cmd_shift(), Focus::default()), Some(expected));
        assert_eq!(go(&m, key, cmd_shift(), term), Some(expected));
    }
}

#[test]
fn settings_keeps_background_tab_actions_out_of_text_inputs() {
    use crate::keymap::ShellCmd::*;
    for cmd in [
        CloseTab,
        NewTab,
        Jump(1),
        ToggleTerminal,
        FocusToggle,
        ToggleRight,
        ToggleLeft,
        NewWorkspace,
    ] {
        assert!(!allowed_over_overlay(cmd, false));
    }
    for cmd in [
        OpenSettings,
        OpenCommandPalette,
        OpenWorkspaceFinder,
        ShowShortcuts,
    ] {
        assert!(allowed_over_overlay(cmd, false));
    }
    assert!(allowed_over_overlay(OpenFinder, true));
    assert!(!allowed_over_overlay(OpenFinder, false));
}
