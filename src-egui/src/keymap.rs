//! The live keybinding engine: the `keybinding:<id>` overrides the Keyboard
//! settings section writes (`hotkeys.rs`, the `HOTKEY_ACTIONS` port) are
//! resolved every frame into the chords the shell actually matches, so a
//! rebind in Settings changes the shortcut immediately.
//!
//! Bindings use the desktop app's syntax: `+`-joined
//! modifiers (`mod`, `shift`, `alt`, `ctrl`) and a key, either the logical
//! key (`b`, `,`, `` ` ``) or a physical code (`code:KeyD`,
//! `code:BracketLeft`). Matching is exact on modifiers, unlike egui's own
//! `consume_shortcut`, which ignores an extra Shift.
//!
//! A few egui-only chords that are not in the catalogue (⌘⇧B, ⌘J, ⌘⇧T,
//! ⌘⇧0 reset zoom) stay fixed [`ALIASES`]: they cannot be rebound and never
//! shadow a remapped catalogue chord, because catalogue chords are matched
//! first.

use egui::{Event, InputState, Key, Modifiers};

use crate::views::settings::sections::workspace::hotkeys::{
    self, ACTIONS, HotkeyAction, Overrides, Platform, Scope,
};

/// Modifier set of a chord.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Mods {
    /// `mod`: ⌘ on macOS, Ctrl elsewhere (egui's `command`).
    pub command: bool,
    pub shift: bool,
    pub alt: bool,
    /// A literal Ctrl (distinct from `mod` only on macOS).
    pub ctrl: bool,
}

/// One parsed binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Chord {
    pub mods: Mods,
    pub key: Key,
    /// `code:` binding: matched against the physical key when known.
    pub by_code: bool,
}

impl Chord {
    pub fn modifiers(&self) -> Modifiers {
        let mut m = Modifiers::NONE;
        if self.mods.command {
            m |= Modifiers::COMMAND;
        }
        if self.mods.shift {
            m |= Modifiers::SHIFT;
        }
        if self.mods.alt {
            m |= Modifiers::ALT;
        }
        if self.mods.ctrl {
            m |= Modifiers::CTRL;
        }
        m
    }

    /// Does a key event match this chord exactly?
    pub fn matches(&self, key: Key, physical: Option<Key>, m: Modifiers, mac: bool) -> bool {
        let pressed = if self.by_code {
            physical.unwrap_or(key)
        } else {
            key
        };
        if !same_key(self.key, pressed) {
            return false;
        }
        if m.command != self.mods.command || m.shift != self.mods.shift || m.alt != self.mods.alt {
            return false;
        }
        // Off macOS, `command` *is* Ctrl, so only a Mac distinguishes them.
        !mac || m.ctrl == self.mods.ctrl
    }
}

/// `=` and `+` share a key (Shift+= reports `Plus` on some layouts).
fn same_key(a: Key, b: Key) -> bool {
    let norm = |k: Key| if k == Key::Plus { Key::Equals } else { k };
    norm(a) == norm(b)
}

/// Parse one key token (`b`, `,`, `escape`, `code:KeyD`).
fn parse_key(token: &str) -> Option<(Key, bool)> {
    if let Some(code) = token.strip_prefix("code:") {
        return parse_code(code).map(|k| (k, true));
    }
    let lower = token.to_lowercase();
    let k = match lower.as_str() {
        "," => Key::Comma,
        "." => Key::Period,
        "/" => Key::Slash,
        "\\" => Key::Backslash,
        "`" => Key::Backtick,
        "-" => Key::Minus,
        "=" => Key::Equals,
        "plus" => Key::Plus,
        "[" => Key::OpenBracket,
        "]" => Key::CloseBracket,
        ";" => Key::Semicolon,
        "'" => Key::Quote,
        "?" => Key::Questionmark,
        "space" => Key::Space,
        "enter" => Key::Enter,
        "tab" => Key::Tab,
        "escape" | "esc" => Key::Escape,
        "backspace" => Key::Backspace,
        "delete" => Key::Delete,
        "arrowleft" => Key::ArrowLeft,
        "arrowright" => Key::ArrowRight,
        "arrowup" => Key::ArrowUp,
        "arrowdown" => Key::ArrowDown,
        "home" => Key::Home,
        "end" => Key::End,
        "pageup" => Key::PageUp,
        "pagedown" => Key::PageDown,
        _ => Key::from_name(&token.to_uppercase()).or_else(|| Key::from_name(token))?,
    };
    Some((k, false))
}

/// `KeyboardEvent.code` → egui key (`KeyD`, `Digit1`, `BracketLeft`, `F5`).
fn parse_code(code: &str) -> Option<Key> {
    // Bare modifier keys (`code:AltRight`, the voice hold key) are not
    // chords egui reports as a key press.
    if ["Alt", "Control", "Meta", "Shift"]
        .iter()
        .any(|m| code.starts_with(m))
    {
        return None;
    }
    if let Some(letter) = code.strip_prefix("Key") {
        return Key::from_name(letter);
    }
    if let Some(digit) = code.strip_prefix("Digit") {
        return Key::from_name(digit);
    }
    Some(match code {
        "BracketLeft" => Key::OpenBracket,
        "BracketRight" => Key::CloseBracket,
        "Backquote" => Key::Backtick,
        "Comma" => Key::Comma,
        "Period" => Key::Period,
        "Slash" => Key::Slash,
        "Backslash" => Key::Backslash,
        "Semicolon" => Key::Semicolon,
        "Quote" => Key::Quote,
        "Equal" => Key::Equals,
        "Minus" => Key::Minus,
        "Space" => Key::Space,
        "Enter" => Key::Enter,
        "Tab" => Key::Tab,
        "Escape" => Key::Escape,
        "Backspace" => Key::Backspace,
        "ArrowLeft" => Key::ArrowLeft,
        "ArrowRight" => Key::ArrowRight,
        "ArrowUp" => Key::ArrowUp,
        "ArrowDown" => Key::ArrowDown,
        _ => return Key::from_name(code),
    })
}

/// Parse a binding string. `None` for a disabled, empty or modifier-only
/// binding (`code:AltRight`).
pub fn parse(binding: &str) -> Option<Chord> {
    let binding = binding.trim();
    if binding.is_empty() || binding == "disabled" {
        return None;
    }
    let mut mods = Mods::default();
    let mut key = None;
    for part in binding.split('+') {
        match part.to_lowercase().as_str() {
            "mod" | "cmd" | "meta" => mods.command = true,
            "shift" => mods.shift = true,
            "alt" | "option" => mods.alt = true,
            "ctrl" | "control" => {
                if Platform::current() == Platform::Mac {
                    mods.ctrl = true;
                } else {
                    mods.command = true;
                }
            }
            "" => return None,
            _ => key = Some(parse_key(part)?),
        }
    }
    let (key, by_code) = key?;
    Some(Chord { mods, key, by_code })
}

/// What a shortcut does in this shell.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShellCmd {
    ToggleLeft,
    ToggleRight,
    /// Standalone workspace search (⌘K).
    OpenWorkspaceFinder,
    /// `global.toggle-command-palette` (⌘⇧P).
    OpenCommandPalette,
    OpenFinder,
    FindChat,
    Jump(usize),
    TogglePlan,
    ToggleTerminal,
    /// `global.focus-toggle`: from the chat, show the terminal.
    FocusToggle,
    OpenSettings,
    /// `global.new-tab`: a file in a file pane, a chat elsewhere.
    NewTab,
    CloseTab,
    CycleTab(bool),
    NewWorkspace,
    ZoomIn,
    ZoomOut,
    ResetZoom,
    TerminalZoomIn,
    TerminalZoomOut,
    ShowShortcuts,
    /// Terminal scope (`terminal.new-tab`, ⌘⇧T alias).
    NewTerminalTab,
    /// Terminal scope (`terminal.focus-chat`).
    TerminalFocusChat,
}

/// Catalogue action id → what it does here. Actions without an entry are
/// listed (Settings, the shortcuts modal) but owned elsewhere: by a focused
/// widget (terminal panes, the editor, the composer) or not ported yet.
pub fn shell_cmd(action_id: &str) -> Option<ShellCmd> {
    use ShellCmd as C;
    Some(match action_id {
        id if id.starts_with("global.jump-to-project-") => {
            let n = id
                .strip_prefix("global.jump-to-project-")?
                .parse::<usize>()
                .ok()?;
            if !(1..=9).contains(&n) {
                return None;
            }
            C::Jump(n - 1)
        }
        "global.open-chat-search" => C::FindChat,
        "global.toggle-plan-mode" => C::TogglePlan,
        "global.toggle-sidebar" => C::ToggleLeft,
        "global.toggle-right-sidebar" => C::ToggleRight,
        "global.toggle-fuzzy-finder" => C::OpenWorkspaceFinder,
        "global.toggle-command-palette" => C::OpenCommandPalette,
        "global.open-command-palette-file-mode" | "global.open-command-palette-file-mode-alt" => {
            C::OpenFinder
        }
        "global.toggle-terminal-panel" => C::ToggleTerminal,
        "global.focus-toggle" => C::FocusToggle,
        "global.open-settings" => C::OpenSettings,
        "global.new-tab" => C::NewTab,
        "global.close-tab" => C::CloseTab,
        "global.cycle-tab-prev" => C::CycleTab(false),
        "global.cycle-tab-next" => C::CycleTab(true),
        "global.new-workspace" => C::NewWorkspace,
        "global.increase-ui-font" => C::ZoomIn,
        "global.decrease-ui-font" => C::ZoomOut,
        "global.increase-terminal-font" => C::TerminalZoomIn,
        "global.decrease-terminal-font" => C::TerminalZoomOut,
        "global.show-keyboard-shortcuts" => C::ShowShortcuts,
        "terminal.new-tab" => C::NewTerminalTab,
        "terminal.cycle-tab-prev" => C::CycleTab(false),
        "terminal.cycle-tab-next" => C::CycleTab(true),
        "terminal.focus-chat" => C::TerminalFocusChat,
        "terminal.toggle-panel" => C::ToggleTerminal,
        // Labelled "Increase / decrease UI font" in the catalogue.
        "terminal.zoom-in" => C::ZoomIn,
        "terminal.zoom-out" => C::ZoomOut,
        _ => return None,
    })
}

/// egui-only fixed chords (not in the catalogue, never rebound).
pub const ALIASES: &[(&str, ShellCmd)] = &[
    ("mod+shift+b", ShellCmd::ToggleRight),
    ("mod+j", ShellCmd::ToggleTerminal),
    ("mod+shift+t", ShellCmd::NewTerminalTab),
    ("mod+shift+0", ShellCmd::ResetZoom),
];

/// One live binding.
#[derive(Debug, Clone, PartialEq)]
pub struct Bound {
    /// Catalogue id, or `alias:<binding>` for an [`ALIASES`] entry.
    pub id: String,
    pub scope: Scope,
    pub cmd: ShellCmd,
    pub chord: Chord,
    /// The binding text (for keycaps and the native menu).
    pub binding: String,
}

/// Every live binding, resolved from the current overrides.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Keymap {
    pub bound: Vec<Bound>,
    /// Widget actions and shell routing must agree on the same live chords.
    pub terminal_reserved: Vec<(&'static str, Chord)>,
    /// Every catalogue action's effective binding (`None` = disabled), in
    /// catalogue order, including the ones a widget owns.
    pub effective: Vec<(&'static str, Option<String>)>,
}

/// The terminal pane's own chord that is not in the catalogue.
const TERMINAL_CLEAR: &str = "mod+k";

impl Keymap {
    pub fn resolve(o: &Overrides, p: Platform) -> Self {
        let mut bound = Vec::new();
        for a in ACTIONS {
            let Some(cmd) = shell_cmd(a.id) else { continue };
            let Some(binding) = hotkeys::effective(a, o, p) else {
                continue;
            };
            let Some(chord) = parse(&binding) else {
                continue;
            };
            bound.push(Bound {
                id: a.id.to_string(),
                scope: a.scope,
                cmd,
                chord,
                binding,
            });
        }
        for (binding, cmd) in ALIASES {
            if let Some(chord) = parse(binding) {
                bound.push(Bound {
                    id: format!("alias:{binding}"),
                    scope: Scope::Global,
                    cmd: *cmd,
                    chord,
                    binding: (*binding).to_string(),
                });
            }
        }
        let mut terminal_reserved: Vec<_> = ACTIONS
            .iter()
            .filter(|a| a.scope == Scope::Terminal)
            .filter_map(|a| {
                let chord = parse(&hotkeys::effective(a, o, p)?)?;
                Some((a.id, chord))
            })
            .collect();
        if p == Platform::Mac
            && let Some(chord) = parse(TERMINAL_CLEAR)
        {
            terminal_reserved.push(("terminal.clear", chord));
        }
        let effective = ACTIONS
            .iter()
            .map(|a| (a.id, hotkeys::effective(a, o, p)))
            .collect();
        Self {
            bound,
            terminal_reserved,
            effective,
        }
    }

    pub fn terminal_action(
        &self,
        key: Key,
        physical: Option<Key>,
        mods: Modifiers,
        mac: bool,
    ) -> Option<&'static str> {
        self.terminal_reserved
            .iter()
            .find(|(_, c)| c.matches(key, physical, mods, mac))
            .map(|(id, _)| *id)
    }

    pub fn from_settings(settings: &std::collections::HashMap<String, String>) -> Self {
        Self::resolve(
            &hotkeys::overrides_from_settings(settings),
            Platform::current(),
        )
    }

    /// Any catalogue action's effective binding.
    pub fn effective_of(&self, action_id: &str) -> Option<&str> {
        self.effective
            .iter()
            .find(|(id, _)| *id == action_id)
            .and_then(|(_, b)| b.as_deref())
    }

    /// The live binding for a command, preferring the catalogue entry over
    /// an alias (what the menu and palette show).
    pub fn binding_for(&self, cmd: ShellCmd) -> Option<&str> {
        self.bound
            .iter()
            .filter(|b| b.cmd == cmd && b.scope == Scope::Global)
            .min_by_key(|b| b.id.starts_with("alias:"))
            .map(|b| b.binding.as_str())
    }
}

/// Focus context for one frame.
#[derive(Debug, Clone, Copy, Default)]
pub struct Focus {
    /// A terminal pane had keyboard focus: terminal-scope chords run and
    /// terminal-owned global chords (⌘K clear, ⌘D split) are left alone.
    pub terminal: bool,
    /// The code editor has focus: it keeps ⌘= / ⌘- / ⌘0 for its own zoom.
    pub editor: bool,
}

fn editor_owns(cmd: ShellCmd) -> bool {
    matches!(
        cmd,
        ShellCmd::ZoomIn
            | ShellCmd::ZoomOut
            | ShellCmd::FocusToggle
            | ShellCmd::FindChat
            | ShellCmd::TogglePlan
    )
}

/// Pick the command for one key event, in priority order: terminal scope
/// (when a terminal is focused), catalogue globals, then aliases. Pure, so
/// the dispatch order is unit-tested.
pub fn route(
    map: &Keymap,
    key: Key,
    physical: Option<Key>,
    m: Modifiers,
    focus: Focus,
    mac: bool,
) -> Option<ShellCmd> {
    let hit = |b: &&Bound| b.chord.matches(key, physical, m, mac);
    if focus.terminal
        && let Some(b) = map
            .bound
            .iter()
            .filter(|b| b.scope == Scope::Terminal)
            .find(hit)
    {
        return Some(b.cmd);
    }
    if focus.terminal && map.terminal_action(key, physical, m, mac).is_some() {
        return None;
    }
    if focus.editor && crate::editor::input::owns(key, m) {
        return None;
    }
    let usable = |b: &&Bound| b.scope == Scope::Global && !(focus.editor && editor_owns(b.cmd));
    let globals = map.bound.iter().filter(usable);
    // A remapped catalogue chord wins over any fixed alias.
    globals
        .clone()
        .filter(|b| !b.id.starts_with("alias:"))
        .find(hit)
        .or_else(|| globals.filter(|b| b.id.starts_with("alias:")).find(hit))
        .map(|b| b.cmd)
}

/// Consume every key press this frame that routes to a command.
#[cfg(test)]
pub fn take_commands(i: &mut InputState, map: &Keymap, focus: Focus) -> Vec<ShellCmd> {
    take_enabled(i, map, focus, |_| true)
}

/// Leave pane-specific chords in the event stream when their target
/// isn't visible. This also preserves Shift+Tab for focus navigation.
pub fn take_enabled(
    i: &mut InputState,
    map: &Keymap,
    focus: Focus,
    enabled: impl Fn(ShellCmd) -> bool,
) -> Vec<ShellCmd> {
    let mac = cfg!(target_os = "macos");
    let mut out = Vec::new();
    i.events.retain(|e| {
        if let Event::Key {
            key,
            physical_key,
            pressed: true,
            modifiers,
            ..
        } = e
            && let Some(cmd) = route(map, *key, *physical_key, *modifiers, focus, mac)
            && enabled(cmd)
        {
            out.push(cmd);
            return false;
        }
        true
    });
    out
}

/// A key event for `chord`, as winit would have reported it (the native
/// menu re-injects the chord it swallowed so focus scoping still applies).
pub fn key_event(chord: &Chord) -> Event {
    Event::Key {
        key: chord.key,
        physical_key: chord.by_code.then_some(chord.key),
        pressed: true,
        repeat: false,
        modifiers: chord.modifiers(),
    }
}

/// Keep background workspace shortcuts out of overlays and Settings, including while
/// typing in a text field. Mirrors the overlay gate in useKeyboardShortcuts.
pub fn allowed_over_overlay(cmd: ShellCmd, palette_open: bool) -> bool {
    use ShellCmd::*;
    matches!(
        cmd,
        OpenSettings | OpenWorkspaceFinder | OpenCommandPalette | ShowShortcuts
    ) || (cmd == OpenFinder && palette_open)
}

/// The catalogue entries grouped by category, in catalogue order (the
/// shortcuts modal and Settings share this grouping).
pub fn grouped(
    filter: impl Fn(&HotkeyAction) -> bool,
) -> Vec<(&'static str, Vec<&'static HotkeyAction>)> {
    let mut groups: Vec<(&'static str, Vec<&'static HotkeyAction>)> = Vec::new();
    for a in ACTIONS.iter().filter(|a| filter(a)) {
        match groups.iter_mut().find(|(c, _)| *c == a.category) {
            Some((_, list)) => list.push(a),
            None => groups.push((a.category, vec![a])),
        }
    }
    groups
}

#[cfg(test)]
#[path = "keymap_tests.rs"]
mod tests;
