//! The shortcut catalogue and binding helpers the Keyboard section reads
//! and writes: the action list (`HOTKEY_ACTIONS`),
//! (effective bindings, rebind conflict clearing, keycap labels) and
//! the AND-token search filter. Overrides are the same
//! `keybinding:<id>` app settings the desktop app stores (`"disabled"` for a
//! cleared binding), with the legacy `voice_*_hotkey` keys as fallbacks.

use std::collections::HashMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    Global,
    Terminal,
    FileViewer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Mac,
    Linux,
    Windows,
}

impl Platform {
    pub fn current() -> Self {
        if cfg!(target_os = "macos") {
            Self::Mac
        } else if cfg!(windows) {
            Self::Windows
        } else {
            Self::Linux
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct HotkeyAction {
    pub id: &'static str,
    pub scope: Scope,
    pub category: &'static str,
    pub description: &'static str,
    /// `[mac, linux, windows]`.
    pub default: [Option<&'static str>; 3],
    /// Bindings are captured by physical key (`code:KeyD`).
    pub by_code: bool,
    pub rebindable: bool,
    pub hold_mode: bool,
}

const fn all(b: &'static str) -> [Option<&'static str>; 3] {
    [Some(b), Some(b), Some(b)]
}

const fn act(
    id: &'static str,
    scope: Scope,
    category: &'static str,
    description: &'static str,
    default: [Option<&'static str>; 3],
    by_code: bool,
) -> HotkeyAction {
    HotkeyAction {
        id,
        scope,
        category,
        description,
        default,
        by_code,
        rebindable: true,
        hold_mode: false,
    }
}

const NAV: &str = "keyboard_category_navigation";
const TERM: &str = "keyboard_category_terminal";
use Scope::{FileViewer, Global, Terminal};

/// `HOTKEY_ACTIONS`, in the same order.
pub const ACTIONS: &[HotkeyAction] = &[
    HotkeyAction {
        rebindable: false,
        ..act(
            "global.dismiss-or-stop",
            Global,
            NAV,
            "keyboard_action_dismiss_or_stop",
            all("escape"),
            false,
        )
    },
    act(
        "global.toggle-sidebar",
        Global,
        NAV,
        "keyboard_action_toggle_sidebar",
        all("mod+b"),
        false,
    ),
    act(
        "global.toggle-right-sidebar",
        Global,
        NAV,
        "keyboard_action_toggle_right_sidebar",
        all("mod+d"),
        false,
    ),
    act(
        "global.toggle-fuzzy-finder",
        Global,
        NAV,
        "keyboard_action_toggle_fuzzy_finder",
        all("mod+k"),
        false,
    ),
    act(
        "global.toggle-command-palette",
        Global,
        NAV,
        "keyboard_action_toggle_command_palette",
        all("mod+shift+p"),
        false,
    ),
    act(
        "global.open-command-palette-file-mode",
        Global,
        NAV,
        "keyboard_action_open_command_palette_file_mode",
        all("mod+p"),
        false,
    ),
    act(
        "global.open-command-palette-file-mode-alt",
        Global,
        NAV,
        "keyboard_action_open_command_palette_file_mode_alt",
        all("mod+o"),
        false,
    ),
    act(
        "global.toggle-terminal-panel",
        Global,
        NAV,
        "keyboard_action_toggle_terminal_panel",
        all("mod+`"),
        false,
    ),
    act(
        "global.focus-toggle",
        Global,
        NAV,
        "keyboard_action_focus_toggle",
        all("mod+0"),
        false,
    ),
    act(
        "global.open-settings",
        Global,
        NAV,
        "keyboard_action_open_settings",
        all("mod+,"),
        false,
    ),
    act(
        "global.open-chat-search",
        Global,
        NAV,
        "keyboard_action_open_chat_search",
        all("mod+code:KeyF"),
        true,
    ),
    act(
        "global.cycle-tab-prev",
        Global,
        NAV,
        "keyboard_action_cycle_tab_prev",
        all("mod+shift+code:BracketLeft"),
        true,
    ),
    act(
        "global.cycle-tab-next",
        Global,
        NAV,
        "keyboard_action_cycle_tab_next",
        all("mod+shift+code:BracketRight"),
        true,
    ),
    act(
        "global.jump-to-project-1",
        Global,
        NAV,
        "keyboard_action_jump_to_project_1",
        all("mod+1"),
        false,
    ),
    act(
        "global.jump-to-project-2",
        Global,
        NAV,
        "keyboard_action_jump_to_project_2",
        all("mod+2"),
        false,
    ),
    act(
        "global.jump-to-project-3",
        Global,
        NAV,
        "keyboard_action_jump_to_project_3",
        all("mod+3"),
        false,
    ),
    act(
        "global.jump-to-project-4",
        Global,
        NAV,
        "keyboard_action_jump_to_project_4",
        all("mod+4"),
        false,
    ),
    act(
        "global.jump-to-project-5",
        Global,
        NAV,
        "keyboard_action_jump_to_project_5",
        all("mod+5"),
        false,
    ),
    act(
        "global.jump-to-project-6",
        Global,
        NAV,
        "keyboard_action_jump_to_project_6",
        all("mod+6"),
        false,
    ),
    act(
        "global.jump-to-project-7",
        Global,
        NAV,
        "keyboard_action_jump_to_project_7",
        all("mod+7"),
        false,
    ),
    act(
        "global.jump-to-project-8",
        Global,
        NAV,
        "keyboard_action_jump_to_project_8",
        all("mod+8"),
        false,
    ),
    act(
        "global.jump-to-project-9",
        Global,
        NAV,
        "keyboard_action_jump_to_project_9",
        all("mod+9"),
        false,
    ),
    act(
        "global.increase-ui-font",
        Global,
        NAV,
        "keyboard_action_increase_ui_font",
        all("mod+code:Equal"),
        true,
    ),
    act(
        "global.decrease-ui-font",
        Global,
        NAV,
        "keyboard_action_decrease_ui_font",
        all("mod+code:Minus"),
        true,
    ),
    act(
        "global.increase-terminal-font",
        Global,
        TERM,
        "keyboard_action_increase_terminal_font",
        all("mod+shift+code:Equal"),
        true,
    ),
    act(
        "global.decrease-terminal-font",
        Global,
        TERM,
        "keyboard_action_decrease_terminal_font",
        all("mod+shift+code:Minus"),
        true,
    ),
    act(
        "global.new-tab",
        Global,
        NAV,
        "keyboard_action_new_tab",
        all("mod+t"),
        false,
    ),
    act(
        "global.toggle-plan-mode",
        Global,
        NAV,
        "keyboard_action_toggle_plan_mode",
        all("shift+tab"),
        false,
    ),
    act(
        "global.new-workspace",
        Global,
        "keyboard_category_workspace",
        "keyboard_action_new_workspace",
        all("mod+shift+n"),
        false,
    ),
    act(
        "terminal.new-tab",
        Terminal,
        TERM,
        "keyboard_action_terminal_new_tab",
        [Some("mod+t"), Some("mod+shift+t"), Some("mod+shift+t")],
        false,
    ),
    act(
        "terminal.cycle-tab-prev",
        Terminal,
        TERM,
        "keyboard_action_terminal_cycle_tab_prev",
        all("mod+shift+code:BracketLeft"),
        true,
    ),
    act(
        "terminal.cycle-tab-next",
        Terminal,
        TERM,
        "keyboard_action_terminal_cycle_tab_next",
        all("mod+shift+code:BracketRight"),
        true,
    ),
    act(
        "terminal.toggle-panel",
        Terminal,
        TERM,
        "keyboard_action_toggle_terminal_panel",
        all("mod+`"),
        false,
    ),
    act(
        "terminal.focus-chat",
        Terminal,
        TERM,
        "keyboard_action_terminal_focus_chat",
        all("mod+0"),
        false,
    ),
    act(
        "terminal.zoom-in",
        Terminal,
        TERM,
        "keyboard_action_increase_ui_font",
        all("mod+code:Equal"),
        true,
    ),
    act(
        "terminal.zoom-out",
        Terminal,
        TERM,
        "keyboard_action_decrease_ui_font",
        all("mod+code:Minus"),
        true,
    ),
    act(
        "terminal.split-pane-horizontal",
        Terminal,
        TERM,
        "keyboard_action_terminal_split_horizontal",
        [
            Some("mod+code:KeyD"),
            Some("mod+shift+code:KeyD"),
            Some("mod+shift+code:KeyD"),
        ],
        true,
    ),
    act(
        "terminal.split-pane-vertical",
        Terminal,
        TERM,
        "keyboard_action_terminal_split_vertical",
        [
            Some("mod+shift+code:KeyD"),
            Some("mod+shift+alt+code:KeyD"),
            Some("mod+shift+alt+code:KeyD"),
        ],
        true,
    ),
    act(
        "terminal.close-pane",
        Terminal,
        TERM,
        "keyboard_action_terminal_close_pane",
        [Some("mod+w"), Some("mod+shift+w"), Some("mod+shift+w")],
        false,
    ),
    act(
        "terminal.focus-pane-left",
        Terminal,
        TERM,
        "keyboard_action_terminal_focus_pane_left",
        all("alt+code:ArrowLeft"),
        true,
    ),
    act(
        "terminal.focus-pane-right",
        Terminal,
        TERM,
        "keyboard_action_terminal_focus_pane_right",
        all("alt+code:ArrowRight"),
        true,
    ),
    act(
        "terminal.focus-pane-up",
        Terminal,
        TERM,
        "keyboard_action_terminal_focus_pane_up",
        all("alt+code:ArrowUp"),
        true,
    ),
    act(
        "terminal.focus-pane-down",
        Terminal,
        TERM,
        "keyboard_action_terminal_focus_pane_down",
        all("alt+code:ArrowDown"),
        true,
    ),
    act(
        "terminal.copy-selection",
        Terminal,
        TERM,
        "keyboard_action_terminal_copy_selection",
        [
            Some("mod+code:KeyC"),
            Some("mod+shift+code:KeyC"),
            Some("mod+shift+code:KeyC"),
        ],
        true,
    ),
    act(
        "terminal.paste",
        Terminal,
        TERM,
        "keyboard_action_terminal_paste",
        [
            Some("mod+code:KeyV"),
            Some("mod+shift+code:KeyV"),
            Some("mod+shift+code:KeyV"),
        ],
        true,
    ),
    act(
        "terminal.open-search",
        Terminal,
        TERM,
        "keyboard_action_terminal_open_search",
        all("mod+code:KeyF"),
        true,
    ),
    act(
        "global.close-tab",
        Global,
        NAV,
        "keyboard_action_close_tab",
        all("mod+w"),
        false,
    ),
    act(
        "file-viewer.undo-file-operation",
        FileViewer,
        "keyboard_category_editor",
        "keyboard_action_file_undo_operation",
        all("mod+z"),
        false,
    ),
    act(
        "file-viewer.toggle-markdown-preview",
        FileViewer,
        "keyboard_category_editor",
        "keyboard_action_file_toggle_markdown_preview",
        all("mod+shift+v"),
        false,
    ),
    act(
        "file-viewer.go-to-symbol",
        FileViewer,
        "keyboard_category_editor",
        "keyboard_action_file_go_to_symbol",
        all("mod+shift+o"),
        false,
    ),
    act(
        "file-viewer.go-to-definition",
        FileViewer,
        "keyboard_category_editor",
        "keyboard_action_file_go_to_definition",
        all("f12"),
        false,
    ),
    act(
        "file-viewer.find-references",
        FileViewer,
        "keyboard_category_editor",
        "keyboard_action_file_find_references",
        all("shift+f12"),
        false,
    ),
    act(
        "file-viewer.go-back",
        FileViewer,
        "keyboard_category_editor",
        "keyboard_action_file_go_back",
        [Some("ctrl+-"), Some("alt+arrowleft"), Some("alt+arrowleft")],
        false,
    ),
    act(
        "file-viewer.rename-symbol",
        FileViewer,
        "keyboard_category_editor",
        "keyboard_action_file_rename_symbol",
        all("f2"),
        false,
    ),
    act(
        "file-viewer.quick-fix",
        FileViewer,
        "keyboard_category_editor",
        "keyboard_action_file_quick_fix",
        all("mod+."),
        false,
    ),
    act(
        "file-viewer.next-problem",
        FileViewer,
        "keyboard_category_editor",
        "keyboard_action_file_next_problem",
        all("f8"),
        false,
    ),
    act(
        "file-viewer.previous-problem",
        FileViewer,
        "keyboard_category_editor",
        "keyboard_action_file_previous_problem",
        all("shift+f8"),
        false,
    ),
    // By physical key: ⌥ makes another character of it on a Mac.
    act(
        "file-viewer.format-document",
        FileViewer,
        "keyboard_category_editor",
        "keyboard_action_file_format_document",
        [
            Some("shift+alt+code:KeyF"),
            Some("mod+shift+code:KeyI"),
            Some("shift+alt+code:KeyF"),
        ],
        true,
    ),
    act(
        "chat.steer-immediate",
        Global,
        "keyboard_category_chat",
        "keyboard_action_chat_steer_immediate",
        all("mod+enter"),
        false,
    ),
    act(
        "voice.toggle",
        Global,
        "keyboard_category_voice",
        "keyboard_action_voice_toggle",
        all("mod+shift+m"),
        false,
    ),
    HotkeyAction {
        hold_mode: true,
        ..act(
            "voice.hold",
            Global,
            "keyboard_category_voice",
            "keyboard_action_voice_hold",
            [Some("code:AltRight"), None, None],
            true,
        )
    },
    act(
        "global.show-keyboard-shortcuts",
        Global,
        "keyboard_category_help",
        "keyboard_action_show_shortcuts",
        all("mod+/"),
        false,
    ),
];

pub const SETTING_PREFIX: &str = "keybinding:";
/// Pre-registry voice hotkey keys, cleared by "Reset all defaults".
pub const LEGACY_VOICE_KEYS: [&str; 2] = ["voice_toggle_hotkey", "voice_hold_hotkey"];

/// `id → Some(binding) | None (disabled)`; absent = default.
pub type Overrides = HashMap<String, Option<String>>;

pub fn find(id: &str) -> Option<&'static HotkeyAction> {
    ACTIONS.iter().find(|a| a.id == id)
}

pub fn setting_key(id: &str) -> String {
    format!("{SETTING_PREFIX}{id}")
}

/// Keybinding hydration from the app settings.
pub fn overrides_from_settings(settings: &HashMap<String, String>) -> Overrides {
    let unwrap = |v: &str| (v != "disabled").then(|| v.to_string());
    let mut out: Overrides = settings
        .iter()
        .filter_map(|(k, v)| Some((k.strip_prefix(SETTING_PREFIX)?.to_string(), unwrap(v))))
        .collect();
    if let Some(v) = settings
        .get("voice_toggle_hotkey")
        .filter(|v| !v.is_empty())
    {
        out.entry("voice.toggle".into())
            .or_insert_with(|| unwrap(v));
    }
    if let Some(v) = settings.get("voice_hold_hotkey").filter(|v| !v.is_empty()) {
        out.entry("voice.hold".into())
            .or_insert_with(|| unwrap(v).map(|c| format!("code:{c}")));
    }
    out
}

pub fn default_binding(a: &HotkeyAction, p: Platform) -> Option<&'static str> {
    a.default[p as usize]
}

/// `getEffectiveBinding`.
pub fn effective(a: &HotkeyAction, o: &Overrides, p: Platform) -> Option<String> {
    match o.get(a.id) {
        Some(v) => v.clone(),
        None => default_binding(a, p).map(str::to_string),
    }
}

/// `buildRebindUpdates`: the target's new binding, plus `None` for every
/// other rebindable action in the same scope that already uses it.
pub fn rebind_updates(
    target: &str,
    binding: Option<&str>,
    o: &Overrides,
    p: Platform,
) -> Vec<(String, Option<String>)> {
    let mut updates = vec![(target.to_string(), binding.map(str::to_string))];
    let (Some(binding), Some(t)) = (binding, find(target)) else {
        return updates;
    };
    let mut merged = o.clone();
    merged.insert(target.to_string(), Some(binding.to_string()));
    for a in ACTIONS {
        if a.id == target || !a.rebindable || a.scope != t.scope {
            continue;
        }
        if effective(a, &merged, p).as_deref() == Some(binding) {
            merged.insert(a.id.to_string(), None);
            updates.push((a.id.to_string(), None));
        }
    }
    updates
}

/// `formatBindingParts`.
pub fn binding_parts(binding: Option<&str>, mac: bool) -> Vec<String> {
    let Some(b) = binding else {
        return vec!["-".into()];
    };
    b.split('+')
        .map(|part| {
            let lower = part.to_lowercase();
            match lower.as_str() {
                "mod" => if mac { "⌘" } else { "Ctrl" }.into(),
                "shift" => if mac { "⇧" } else { "Shift" }.into(),
                "alt" => if mac { "⌥" } else { "Alt" }.into(),
                "plus" => "+".into(),
                "space" => "Space".into(),
                "escape" => "Esc".into(),
                "tab" => "Tab".into(),
                _ if lower.starts_with("code:") => code_label(&part["code:".len()..]),
                _ if part.chars().count() == 1 => part.to_uppercase(),
                _ => part.to_string(),
            }
        })
        .collect()
}

/// A binding as one label: `⌘⇧N` on macOS, `Ctrl+Shift+N` elsewhere.
pub fn binding_label(binding: Option<&str>, mac: bool) -> String {
    binding_parts(binding, mac).join(if mac { "" } else { "+" })
}

fn code_label(code: &str) -> String {
    let label = match code.to_lowercase().as_str() {
        "bracketleft" => "[",
        "bracketright" => "]",
        "backquote" => "`",
        "comma" => ",",
        "period" => ".",
        "slash" => "/",
        "semicolon" => ";",
        "quote" => "'",
        "equal" => "=",
        "minus" => "-",
        "space" => "Space",
        "altleft" => "Left Alt",
        "altright" => "Right Alt",
        "controlleft" => "Left Ctrl",
        "controlright" => "Right Ctrl",
        "metaleft" => "Left ⌘",
        "metaright" => "Right ⌘",
        "arrowleft" => "←",
        "arrowright" => "→",
        "arrowup" => "↑",
        "arrowdown" => "↓",
        _ => {
            let stripped = code
                .strip_prefix("Key")
                .or_else(|| code.strip_prefix("Digit"))
                .unwrap_or(code);
            return stripped.to_string();
        }
    };
    label.to_string()
}

/// Whether a shortcut matches the search query.
pub fn matches_query(description: &str, category: &str, binding_label: &str, query: &str) -> bool {
    let tokens: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if tokens.is_empty() {
        return true;
    }
    let hay = format!("{description} {category} {binding_label}").to_lowercase();
    tokens.iter().all(|t| hay.contains(t.as_str()))
}

/// The three spellings React searches (`⌘ B`, `⌘B`, `⌘+B`).
pub fn search_label(parts: &[String]) -> String {
    format!("{} {} {}", parts.join(" "), parts.concat(), parts.join("+"))
}

/// A browser `KeyboardEvent.key` / `.code` pair for an egui key.
pub fn browser_key(k: egui::Key) -> Option<(String, String)> {
    use egui::Key as K;
    let name = k.name();
    let pair = |key: &str, code: &str| Some((key.to_string(), code.to_string()));
    match k {
        K::Comma => pair(",", "Comma"),
        K::Period => pair(".", "Period"),
        K::Slash => pair("/", "Slash"),
        K::Backslash => pair("\\", "Backslash"),
        K::Backtick => pair("`", "Backquote"),
        K::Minus => pair("-", "Minus"),
        K::Equals => pair("=", "Equal"),
        K::Plus => pair("plus", "Equal"),
        K::OpenBracket => pair("[", "BracketLeft"),
        K::CloseBracket => pair("]", "BracketRight"),
        K::Semicolon => pair(";", "Semicolon"),
        K::Quote => pair("'", "Quote"),
        K::Space => pair("space", "Space"),
        K::Enter => pair("enter", "Enter"),
        K::Tab => pair("tab", "Tab"),
        K::Escape => pair("escape", "Escape"),
        K::Backspace => pair("backspace", "Backspace"),
        K::Delete => pair("delete", "Delete"),
        K::ArrowLeft | K::ArrowRight | K::ArrowUp | K::ArrowDown => {
            pair(&name.to_lowercase(), name)
        }
        _ if name.len() == 1 && name.as_bytes()[0].is_ascii_alphabetic() => {
            pair(&name.to_lowercase(), &format!("Key{name}"))
        }
        _ if name.len() == 1 && name.as_bytes()[0].is_ascii_digit() => {
            pair(name, &format!("Digit{name}"))
        }
        _ if name.starts_with('F') && name[1..].parse::<u8>().is_ok() => {
            pair(&name.to_lowercase(), name)
        }
        _ => None,
    }
}

/// `captureBinding` / `eventToBinding` for an egui key press.
pub fn capture(
    a: &HotkeyAction,
    key: egui::Key,
    m: egui::Modifiers,
    p: Platform,
) -> Option<String> {
    let (k, code) = browser_key(key)?;
    if a.hold_mode {
        return Some(format!("code:{code}"));
    }
    let (platform_mod, wrong_mod) = match p {
        Platform::Mac => (m.mac_cmd && !m.ctrl, m.ctrl),
        _ => (m.ctrl, false),
    };
    if wrong_mod {
        return None;
    }
    let mut parts = Vec::new();
    if platform_mod {
        parts.push("mod".to_string());
    }
    if m.shift {
        parts.push("shift".into());
    }
    if m.alt {
        parts.push("alt".into());
    }
    parts.push(if a.by_code { format!("code:{code}") } else { k });
    Some(parts.join("+"))
}

#[cfg(test)]
#[path = "hotkeys_tests.rs"]
mod tests;
