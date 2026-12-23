use std::collections::HashMap;

use super::*;

fn keymap(pairs: &[(&str, &str)]) -> Keymap {
    let s: HashMap<String, String> = pairs
        .iter()
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    Keymap::from_settings(&s)
}

fn binding(spec: &[Submenu], cmd: MenuCmd) -> Option<String> {
    accelerators(spec)
        .into_iter()
        .find(|(c, _)| *c == cmd)
        .map(|(_, b)| b)
}

#[test]
fn top_level_menus_in_order() {
    let titles: Vec<String> = spec(&keymap(&[])).into_iter().map(|m| m.title).collect();
    assert_eq!(
        titles,
        ["Claudette", "File", "Edit", "View", "Window", "Help"]
    );
}

#[test]
fn default_accelerators_follow_the_catalogue() {
    let s = spec(&keymap(&[]));
    assert_eq!(binding(&s, MenuCmd::Settings).as_deref(), Some("mod+,"));
    assert_eq!(binding(&s, MenuCmd::Quit).as_deref(), Some("mod+q"));
    assert_eq!(
        binding(&s, MenuCmd::NewWorkspace).as_deref(),
        Some("mod+shift+n")
    );
    assert_eq!(binding(&s, MenuCmd::NewChat).as_deref(), Some("mod+t"));
    assert_eq!(
        binding(&s, MenuCmd::NewTerminal).as_deref(),
        Some("mod+shift+t")
    );
    assert_eq!(binding(&s, MenuCmd::CloseTab).as_deref(), Some("mod+w"));
    assert_eq!(
        binding(&s, MenuCmd::WorkspaceFinder).as_deref(),
        Some("mod+k")
    );
    assert_eq!(
        binding(&s, MenuCmd::CommandPalette).as_deref(),
        Some("mod+shift+p")
    );
    assert_eq!(binding(&s, MenuCmd::FileFinder).as_deref(), Some("mod+p"));
    assert_eq!(binding(&s, MenuCmd::ToggleLeft).as_deref(), Some("mod+b"));
    assert_eq!(binding(&s, MenuCmd::ToggleRight).as_deref(), Some("mod+d"));
    assert_eq!(
        binding(&s, MenuCmd::ZoomIn).as_deref(),
        Some("mod+code:Equal")
    );
    assert_eq!(
        binding(&s, MenuCmd::ZoomOut).as_deref(),
        Some("mod+code:Minus")
    );
    assert_eq!(
        binding(&s, MenuCmd::ResetZoom).as_deref(),
        Some("mod+shift+0")
    );
    // ⌘⇧W, not ⌘W: the panes keep ⌘W (`MACOS_CLOSE_WINDOW_ACCELERATOR`).
    assert_eq!(
        binding(&s, MenuCmd::CloseWindow).as_deref(),
        Some("mod+shift+w")
    );
    assert_eq!(binding(&s, MenuCmd::Shortcuts).as_deref(), Some("mod+/"));
    assert_eq!(binding(&s, MenuCmd::Docs), None);
}

#[test]
fn rebinds_relabel_and_disabled_bindings_drop_the_accelerator() {
    let s = spec(&keymap(&[
        ("keybinding:global.toggle-sidebar", "mod+shift+l"),
        ("keybinding:global.open-settings", "disabled"),
    ]));
    assert_eq!(
        binding(&s, MenuCmd::ToggleLeft).as_deref(),
        Some("mod+shift+l")
    );
    assert_eq!(binding(&s, MenuCmd::Settings), None);
}

#[test]
fn edit_chords_and_keyless_bindings_are_never_accelerators() {
    let s = spec(&keymap(&[
        ("keybinding:global.toggle-sidebar", "mod+c"),
        ("keybinding:global.open-settings", "shift+tab"),
    ]));
    assert_eq!(binding(&s, MenuCmd::ToggleLeft), None);
    assert_eq!(binding(&s, MenuCmd::Settings), None);
}

#[test]
fn ids_round_trip_and_app_items_always_run() {
    for c in MenuCmd::ALL {
        assert_eq!(MenuCmd::from_id(c.id()), Some(c));
        assert!(c.id().starts_with(ID_PREFIX));
    }
    assert!(!reinjects(MenuCmd::Quit));
    assert!(!reinjects(MenuCmd::CloseWindow));
    assert!(reinjects(MenuCmd::CloseTab));
}

#[test]
fn release_tags() {
    assert_eq!(release_tag_for("0.30.0"), "v0.30.0");
    assert_eq!(release_tag_for("0.31.0-dev.12.gabc"), "nightly");
}

#[test]
fn whats_new_label_carries_the_version() {
    let s = spec(&keymap(&[]));
    let help = s.iter().find(|m| m.title == "Help").unwrap();
    assert!(help.entries.iter().any(|e| matches!(
        e,
        Entry::Item { cmd: MenuCmd::WhatsNew, label, .. } if label.contains(crate::app::VERSION)
    )));
}

#[cfg(target_os = "macos")]
#[test]
fn every_default_accelerator_maps_to_a_native_one() {
    for (_, b) in accelerators(&spec(&keymap(&[]))) {
        assert!(native::accelerator(&b).is_some(), "{b}");
    }
}

#[test]
fn edit_items_are_custom_and_feed_egui_input() {
    let s = spec(&keymap(&[]));
    assert_eq!(binding(&s, MenuCmd::Copy).as_deref(), Some("mod+c"));
    assert_eq!(binding(&s, MenuCmd::Paste).as_deref(), Some("mod+v"));
    assert_eq!(binding(&s, MenuCmd::Redo).as_deref(), Some("mod+shift+z"));
    let edit = s.iter().find(|m| m.title == "Edit").unwrap();
    assert!(!edit.entries.iter().any(|e| matches!(e, Entry::Native(_))));
    assert_eq!(MenuCmd::Copy.edit_input(), Some(EditInput::Copy));
    assert_eq!(
        MenuCmd::SelectAll.edit_input(),
        Some(EditInput::Key("mod+a"))
    );
    assert_eq!(MenuCmd::Quit.edit_input(), None);
}
