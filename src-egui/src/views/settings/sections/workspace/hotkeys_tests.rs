//! Tests for `hotkeys`.

use super::*;

#[test]
fn catalogue_ids_are_unique_and_complete() {
    let mut ids: Vec<&str> = ACTIONS.iter().map(|a| a.id).collect();
    assert_eq!(ids.len(), 62);
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), 62);
    assert!(!find("global.dismiss-or-stop").unwrap().rebindable);
    assert!(find("voice.hold").unwrap().hold_mode);
}

#[test]
fn effective_binding_prefers_override_and_platform_default() {
    let a = find("terminal.new-tab").unwrap();
    let mut o = Overrides::new();
    assert_eq!(effective(a, &o, Platform::Mac).as_deref(), Some("mod+t"));
    assert_eq!(
        effective(a, &o, Platform::Linux).as_deref(),
        Some("mod+shift+t")
    );
    o.insert(a.id.into(), None);
    assert_eq!(effective(a, &o, Platform::Mac), None);
    o.insert(a.id.into(), Some("mod+y".into()));
    assert_eq!(effective(a, &o, Platform::Mac).as_deref(), Some("mod+y"));
    let hold = find("voice.hold").unwrap();
    assert_eq!(effective(hold, &Overrides::new(), Platform::Linux), None);
}

#[test]
fn overrides_hydrate_disabled_and_legacy_voice_keys() {
    let mut s = HashMap::new();
    s.insert("keybinding:global.toggle-sidebar".into(), "disabled".into());
    s.insert("keybinding:global.open-settings".into(), "mod+;".into());
    s.insert("voice_hold_hotkey".into(), "AltLeft".into());
    s.insert("voice_toggle_hotkey".into(), "mod+j".into());
    s.insert("keybinding:voice.toggle".into(), "mod+u".into());
    let o = overrides_from_settings(&s);
    assert_eq!(o["global.toggle-sidebar"], None);
    assert_eq!(o["global.open-settings"].as_deref(), Some("mod+;"));
    assert_eq!(o["voice.hold"].as_deref(), Some("code:AltLeft"));
    assert_eq!(o["voice.toggle"].as_deref(), Some("mod+u"), "new key wins");
}

#[test]
fn rebind_clears_conflicts_in_the_same_scope_only() {
    let o = Overrides::new();
    let u = rebind_updates("global.toggle-sidebar", Some("mod+k"), &o, Platform::Mac);
    assert_eq!(
        u,
        vec![
            (
                "global.toggle-sidebar".to_string(),
                Some("mod+k".to_string())
            ),
            ("global.toggle-fuzzy-finder".to_string(), None),
        ]
    );
    // `terminal.new-tab` (terminal scope) keeps mod+t.
    let u = rebind_updates("global.toggle-sidebar", Some("mod+t"), &o, Platform::Mac);
    assert!(u.iter().any(|(id, _)| id == "global.new-tab"));
    assert!(!u.iter().any(|(id, _)| id == "terminal.new-tab"));
    // Disabling clears nothing else.
    assert_eq!(
        rebind_updates("global.new-tab", None, &o, Platform::Mac).len(),
        1
    );
}

#[test]
fn binding_parts_match_format_binding_parts() {
    assert_eq!(
        binding_parts(Some("mod+shift+code:BracketLeft"), true),
        ["⌘", "⇧", "["]
    );
    assert_eq!(
        binding_parts(Some("mod+shift+code:BracketLeft"), false),
        ["Ctrl", "Shift", "["]
    );
    assert_eq!(binding_parts(Some("mod+code:KeyF"), true), ["⌘", "F"]);
    assert_eq!(
        binding_parts(Some("alt+code:ArrowLeft"), false),
        ["Alt", "←"]
    );
    assert_eq!(binding_parts(Some("code:AltRight"), true), ["Right Alt"]);
    assert_eq!(binding_parts(Some("shift+tab"), true), ["⇧", "Tab"]);
    assert_eq!(binding_parts(Some("mod+enter"), false), ["Ctrl", "enter"]);
    assert_eq!(binding_parts(None, true), ["-"]);
}

#[test]
fn a_binding_label_separates_spelled_out_keys() {
    assert_eq!(binding_label(Some("mod+shift+n"), true), "⌘⇧N");
    assert_eq!(binding_label(Some("mod+shift+n"), false), "Ctrl+Shift+N");
}

#[test]
fn search_ands_tokens_over_description_category_and_binding() {
    let parts = binding_parts(Some("mod+b"), true);
    let label = search_label(&parts);
    assert!(matches_query(
        "Toggle left sidebar",
        "Navigation",
        &label,
        ""
    ));
    assert!(matches_query(
        "Toggle left sidebar",
        "Navigation",
        &label,
        "  SIDEBAR  toggle "
    ));
    assert!(matches_query(
        "Toggle left sidebar",
        "Navigation",
        &label,
        "⌘b"
    ));
    assert!(matches_query(
        "Toggle left sidebar",
        "Navigation",
        &label,
        "⌘+B"
    ));
    assert!(matches_query(
        "Toggle left sidebar",
        "Navigation",
        &label,
        "navigation"
    ));
    assert!(!matches_query(
        "Toggle left sidebar",
        "Navigation",
        &label,
        "terminal sidebar"
    ));
    let linux = search_label(&binding_parts(Some("mod+b"), false));
    assert!(matches_query(
        "Toggle left sidebar",
        "Navigation",
        &linux,
        "ctrl+b"
    ));
}

#[test]
fn capture_builds_key_or_code_bindings() {
    let cmd = egui::Modifiers::MAC_CMD | egui::Modifiers::COMMAND;
    let sidebar = find("global.toggle-sidebar").unwrap();
    assert_eq!(
        capture(sidebar, egui::Key::J, cmd, Platform::Mac).as_deref(),
        Some("mod+j")
    );
    let ctrl = egui::Modifiers::CTRL;
    assert_eq!(
        capture(sidebar, egui::Key::J, ctrl, Platform::Mac),
        None,
        "ctrl on mac"
    );
    assert_eq!(
        capture(sidebar, egui::Key::J, ctrl, Platform::Linux).as_deref(),
        Some("mod+j")
    );
    let search = find("global.open-chat-search").unwrap();
    let shift_cmd = cmd | egui::Modifiers::SHIFT;
    assert_eq!(
        capture(search, egui::Key::G, shift_cmd, Platform::Mac).as_deref(),
        Some("mod+shift+code:KeyG")
    );
    let hold = find("voice.hold").unwrap();
    assert_eq!(
        capture(hold, egui::Key::F5, egui::Modifiers::NONE, Platform::Mac).as_deref(),
        Some("code:F5")
    );
    assert_eq!(
        capture(sidebar, egui::Key::Comma, cmd, Platform::Mac).as_deref(),
        Some("mod+,")
    );
}
