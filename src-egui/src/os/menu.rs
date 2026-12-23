//! The native macOS menu bar with File / View entries for the shell's commands:
//!
//! - **Claudette**: About, Settings…, Services, Hide / Hide Others / Show
//!   All, Quit Claudette.
//! - **File**: New Workspace, New Tab, New Terminal, Close Tab.
//! - **Edit**: Undo, Redo, Cut, Copy, Paste, Select All (native items).
//! - **View**: Command Palette, Fuzzy File Finder, Toggle Left / Right
//!   Sidebar, Zoom In / Out, Reset Zoom.
//! - **Window**: Minimize, Zoom, Close Window (⌘⇧W, so ⌘W stays with the
//!   panes), Enter Full Screen.
//! - **Help**: Keyboard Shortcuts…, What's New, Documentation, Report an
//!   Issue…, Open Dev Tools, Open Logs Folder.
//!
//! Accelerators are the live keymap's bindings, so a rebind in Settings
//! relabels the menu. A menu accelerator swallows the key before the window
//! sees it, so when a menu item fires *from the keyboard* the app re-injects
//! that chord into egui instead of running the item: focus scoping (a
//! focused terminal keeps ⌘W / ⌘D / ⌘K, the editor keeps ⌘= / ⌘0) works
//! exactly as without a menu. Mouse clicks run the item.
//!
//! [`spec`] is pure (unit-tested). Windows and Linux get no menu bar,
//! the menu is macOS only.

use crate::keymap::{Keymap, ShellCmd};

pub const ID_PREFIX: &str = "menu:";

/// What a custom item does when clicked.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuCmd {
    Settings,
    Quit,
    NewWorkspace,
    NewChat,
    NewTerminal,
    CloseTab,
    WorkspaceFinder,
    CommandPalette,
    FileFinder,
    ToggleLeft,
    ToggleRight,
    ZoomIn,
    ZoomOut,
    ResetZoom,
    CloseWindow,
    Shortcuts,
    WhatsNew,
    Docs,
    ReportIssue,
    DevTools,
    OpenLogs,
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    SelectAll,
}

impl MenuCmd {
    pub const ALL: [MenuCmd; 27] = [
        MenuCmd::Settings,
        MenuCmd::Quit,
        MenuCmd::NewWorkspace,
        MenuCmd::NewChat,
        MenuCmd::NewTerminal,
        MenuCmd::CloseTab,
        MenuCmd::WorkspaceFinder,
        MenuCmd::CommandPalette,
        MenuCmd::FileFinder,
        MenuCmd::ToggleLeft,
        MenuCmd::ToggleRight,
        MenuCmd::ZoomIn,
        MenuCmd::ZoomOut,
        MenuCmd::ResetZoom,
        MenuCmd::CloseWindow,
        MenuCmd::Shortcuts,
        MenuCmd::WhatsNew,
        MenuCmd::Docs,
        MenuCmd::ReportIssue,
        MenuCmd::DevTools,
        MenuCmd::OpenLogs,
        MenuCmd::Undo,
        MenuCmd::Redo,
        MenuCmd::Cut,
        MenuCmd::Copy,
        MenuCmd::Paste,
        MenuCmd::SelectAll,
    ];

    pub fn id(self) -> &'static str {
        match self {
            MenuCmd::Settings => "menu:open-settings",
            MenuCmd::Quit => "menu:quit-app",
            MenuCmd::NewWorkspace => "menu:new-workspace",
            MenuCmd::NewChat => "menu:new-chat",
            MenuCmd::NewTerminal => "menu:new-terminal",
            MenuCmd::CloseTab => "menu:close-tab",
            MenuCmd::WorkspaceFinder => "menu:workspace-finder",
            MenuCmd::CommandPalette => "menu:command-palette",
            MenuCmd::FileFinder => "menu:file-finder",
            MenuCmd::ToggleLeft => "menu:toggle-left-sidebar",
            MenuCmd::ToggleRight => "menu:toggle-right-sidebar",
            MenuCmd::ZoomIn => "menu:zoom-in",
            MenuCmd::ZoomOut => "menu:zoom-out",
            MenuCmd::ResetZoom => "menu:reset-zoom",
            MenuCmd::CloseWindow => "menu:close-window",
            MenuCmd::Shortcuts => "menu:help-keyboard-shortcuts",
            MenuCmd::WhatsNew => "menu:help-changelog",
            MenuCmd::Docs => "menu:help-open-docs",
            MenuCmd::ReportIssue => "menu:help-report-issue",
            MenuCmd::DevTools => "menu:help-devtools",
            MenuCmd::OpenLogs => "menu:help-open-logs",
            MenuCmd::Undo => "menu:undo",
            MenuCmd::Redo => "menu:redo",
            MenuCmd::Cut => "menu:cut",
            MenuCmd::Copy => "menu:copy",
            MenuCmd::Paste => "menu:paste",
            MenuCmd::SelectAll => "menu:select-all",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.id() == id)
    }
}

/// The egui input an Edit item stands for (`egui-winit` turns ⌘C / ⌘X /
/// ⌘V into `Copy` / `Cut` / `Paste` events, and ⌘Z / ⌘⇧Z / ⌘A into key
/// presses).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditInput {
    Copy,
    Cut,
    Paste,
    Key(&'static str),
}

impl MenuCmd {
    /// An Edit-menu item: it always feeds egui its input (click or key).
    pub fn edit_input(self) -> Option<EditInput> {
        Some(match self {
            MenuCmd::Undo => EditInput::Key("mod+z"),
            MenuCmd::Redo => EditInput::Key("mod+shift+z"),
            MenuCmd::SelectAll => EditInput::Key("mod+a"),
            MenuCmd::Cut => EditInput::Cut,
            MenuCmd::Copy => EditInput::Copy,
            MenuCmd::Paste => EditInput::Paste,
            _ => return None,
        })
    }
}

/// Native items AppKit implements itself. The Edit items are *not* native:
/// AppKit enables the standard `copy:` / `paste:` items for the key window
/// and swallows ⌘C / ⌘V before winit sees them, so they are custom items
/// that hand egui the same input `egui-winit` would have produced.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Predef {
    About,
    Services,
    Hide,
    HideOthers,
    ShowAll,
    Minimize,
    Maximize,
    Fullscreen,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Entry {
    Item {
        cmd: MenuCmd,
        label: String,
        /// The accelerator, in binding syntax (`mod+shift+b`).
        binding: Option<String>,
    },
    Native(Predef),
    Separator,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Submenu {
    pub title: String,
    pub entries: Vec<Entry>,
}

// The same links as Settings › Help.
pub const HELP_DOCS_URL: &str = "https://utensils.io/claudette/getting-started/installation/";
pub const HELP_RELEASE_URL_BASE: &str = "https://github.com/utensils/claudette/releases/tag/";
pub const HELP_ISSUES_URL: &str =
    "https://github.com/utensils/claudette/issues/new?template=bug_report.md";

/// `release_tag_for`: nightly builds resolve to the rolling `nightly` tag.
pub fn release_tag_for(version: &str) -> String {
    if version.contains("-dev.") {
        "nightly".to_string()
    } else {
        format!("v{version}")
    }
}

/// Chords the Edit menu owns, and keyless chords that would eat typing:
/// never used as custom-item accelerators.
fn usable_accelerator(binding: &str) -> bool {
    let Some(c) = crate::keymap::parse(binding) else {
        return false;
    };
    if !(c.mods.command || c.mods.ctrl) {
        return false;
    }
    let edit = ["mod+z", "mod+shift+z", "mod+x", "mod+c", "mod+v", "mod+a"];
    !edit
        .iter()
        .filter_map(|b| crate::keymap::parse(b))
        .any(|e| e.mods == c.mods && e.key == c.key)
}

fn edit(cmd: MenuCmd, label: &str, binding: &str) -> Entry {
    Entry::Item {
        cmd,
        label: label.to_string(),
        binding: Some(binding.to_string()),
    }
}

fn item(cmd: MenuCmd, label: &str, binding: Option<&str>) -> Entry {
    Entry::Item {
        cmd,
        label: label.to_string(),
        binding: binding
            .filter(|b| usable_accelerator(b))
            .map(str::to_string),
    }
}

/// The whole menu bar for the current keymap.
pub fn spec(map: &Keymap) -> Vec<Submenu> {
    use Entry::{Native, Separator};
    use MenuCmd as M;
    let b = |c: ShellCmd| map.binding_for(c);
    let whats_new = format!("What's New (v{})", crate::app::VERSION);
    vec![
        Submenu {
            title: "Claudette".into(),
            entries: vec![
                Native(Predef::About),
                Separator,
                item(M::Settings, "Settings…", b(ShellCmd::OpenSettings)),
                Separator,
                Native(Predef::Services),
                Separator,
                Native(Predef::Hide),
                Native(Predef::HideOthers),
                Native(Predef::ShowAll),
                Separator,
                item(M::Quit, "Quit Claudette", Some("mod+q")),
            ],
        },
        Submenu {
            title: "File".into(),
            entries: vec![
                item(M::NewWorkspace, "New Workspace", b(ShellCmd::NewWorkspace)),
                item(M::NewChat, "New Tab", b(ShellCmd::NewTab)),
                item(M::NewTerminal, "New Terminal", b(ShellCmd::NewTerminalTab)),
                Separator,
                item(
                    M::CloseTab,
                    "Close Tab",
                    map.effective_of("global.close-tab"),
                ),
            ],
        },
        Submenu {
            title: "Edit".into(),
            entries: vec![
                edit(M::Undo, "Undo", "mod+z"),
                edit(M::Redo, "Redo", "mod+shift+z"),
                Separator,
                edit(M::Cut, "Cut", "mod+x"),
                edit(M::Copy, "Copy", "mod+c"),
                edit(M::Paste, "Paste", "mod+v"),
                edit(M::SelectAll, "Select All", "mod+a"),
            ],
        },
        Submenu {
            title: "View".into(),
            entries: vec![
                item(
                    M::WorkspaceFinder,
                    "Search Workspaces",
                    b(ShellCmd::OpenWorkspaceFinder),
                ),
                item(
                    M::CommandPalette,
                    "Command Palette",
                    b(ShellCmd::OpenCommandPalette),
                ),
                item(M::FileFinder, "Fuzzy File Finder", b(ShellCmd::OpenFinder)),
                Separator,
                item(
                    M::ToggleLeft,
                    "Toggle Left Sidebar",
                    b(ShellCmd::ToggleLeft),
                ),
                item(
                    M::ToggleRight,
                    "Toggle Right Sidebar",
                    b(ShellCmd::ToggleRight),
                ),
                Separator,
                item(M::ZoomIn, "Zoom In", b(ShellCmd::ZoomIn)),
                item(M::ZoomOut, "Zoom Out", b(ShellCmd::ZoomOut)),
                item(M::ResetZoom, "Actual Size", b(ShellCmd::ResetZoom)),
            ],
        },
        Submenu {
            title: "Window".into(),
            entries: vec![
                Native(Predef::Minimize),
                Native(Predef::Maximize),
                item(M::CloseWindow, "Close Window", Some("mod+shift+w")),
                Separator,
                Native(Predef::Fullscreen),
            ],
        },
        Submenu {
            title: "Help".into(),
            entries: vec![
                item(
                    M::Shortcuts,
                    "Keyboard Shortcuts…",
                    b(ShellCmd::ShowShortcuts),
                ),
                item(M::WhatsNew, &whats_new, None),
                Separator,
                item(M::Docs, "Claudette Documentation", None),
                item(M::ReportIssue, "Report an Issue…", None),
                item(M::DevTools, "Open Dev Tools", None),
                item(M::OpenLogs, "Open Logs Folder", None),
            ],
        },
    ]
}

/// Every accelerator in a spec, by item (the re-injection table).
pub fn accelerators(spec: &[Submenu]) -> Vec<(MenuCmd, String)> {
    spec.iter()
        .flat_map(|m| m.entries.iter())
        .filter_map(|e| match e {
            Entry::Item {
                cmd,
                binding: Some(b),
                ..
            } => Some((*cmd, b.clone())),
            _ => None,
        })
        .collect()
}

/// Items whose accelerator is re-injected as a key press when fired from
/// the keyboard. Quit and Close Window are app-level: they always run.
pub fn reinjects(cmd: MenuCmd) -> bool {
    !matches!(cmd, MenuCmd::Quit | MenuCmd::CloseWindow)
}

#[cfg(target_os = "macos")]
pub use native::NativeMenu;

#[cfg(target_os = "macos")]
mod native {
    use tray_icon::menu::accelerator::{Accelerator, Code, Modifiers};
    use tray_icon::menu::{
        AboutMetadata, Menu, MenuItem, PredefinedMenuItem, Submenu as NativeSubmenu,
    };

    use super::{Entry, MenuCmd, Predef, Submenu};

    /// The installed menu bar; kept alive for the app's lifetime.
    pub struct NativeMenu {
        _menu: Menu,
        items: Vec<(MenuCmd, MenuItem)>,
        shown: Vec<Submenu>,
    }

    fn code(k: egui::Key) -> Option<Code> {
        use egui::Key as K;
        let letters = [
            (K::A, Code::KeyA),
            (K::B, Code::KeyB),
            (K::C, Code::KeyC),
            (K::D, Code::KeyD),
            (K::E, Code::KeyE),
            (K::F, Code::KeyF),
            (K::G, Code::KeyG),
            (K::H, Code::KeyH),
            (K::I, Code::KeyI),
            (K::J, Code::KeyJ),
            (K::K, Code::KeyK),
            (K::L, Code::KeyL),
            (K::M, Code::KeyM),
            (K::N, Code::KeyN),
            (K::O, Code::KeyO),
            (K::P, Code::KeyP),
            (K::Q, Code::KeyQ),
            (K::R, Code::KeyR),
            (K::S, Code::KeyS),
            (K::T, Code::KeyT),
            (K::U, Code::KeyU),
            (K::V, Code::KeyV),
            (K::W, Code::KeyW),
            (K::X, Code::KeyX),
            (K::Y, Code::KeyY),
            (K::Z, Code::KeyZ),
            (K::Num0, Code::Digit0),
            (K::Num1, Code::Digit1),
            (K::Num2, Code::Digit2),
            (K::Num3, Code::Digit3),
            (K::Num4, Code::Digit4),
            (K::Num5, Code::Digit5),
            (K::Num6, Code::Digit6),
            (K::Num7, Code::Digit7),
            (K::Num8, Code::Digit8),
            (K::Num9, Code::Digit9),
            (K::Comma, Code::Comma),
            (K::Period, Code::Period),
            (K::Slash, Code::Slash),
            (K::Backslash, Code::Backslash),
            (K::Backtick, Code::Backquote),
            (K::Minus, Code::Minus),
            (K::Equals, Code::Equal),
            (K::Plus, Code::Equal),
            (K::OpenBracket, Code::BracketLeft),
            (K::CloseBracket, Code::BracketRight),
            (K::Semicolon, Code::Semicolon),
            (K::Quote, Code::Quote),
            (K::Enter, Code::Enter),
            (K::Tab, Code::Tab),
            (K::Space, Code::Space),
            (K::Escape, Code::Escape),
            (K::Backspace, Code::Backspace),
            (K::Delete, Code::Delete),
            (K::ArrowLeft, Code::ArrowLeft),
            (K::ArrowRight, Code::ArrowRight),
            (K::ArrowUp, Code::ArrowUp),
            (K::ArrowDown, Code::ArrowDown),
        ];
        letters.iter().find(|(e, _)| *e == k).map(|(_, c)| *c)
    }

    pub fn accelerator(binding: &str) -> Option<Accelerator> {
        let c = crate::keymap::parse(binding)?;
        let mut m = Modifiers::empty();
        if c.mods.command {
            m |= Modifiers::SUPER;
        }
        if c.mods.ctrl {
            m |= Modifiers::CONTROL;
        }
        if c.mods.shift {
            m |= Modifiers::SHIFT;
        }
        if c.mods.alt {
            m |= Modifiers::ALT;
        }
        Some(Accelerator::new(Some(m), code(c.key)?))
    }

    fn predefined(p: Predef) -> PredefinedMenuItem {
        match p {
            Predef::About => PredefinedMenuItem::about(
                Some("About Claudette"),
                Some(AboutMetadata {
                    name: Some("Claudette".into()),
                    version: Some(crate::app::VERSION.into()),
                    ..Default::default()
                }),
            ),
            Predef::Services => PredefinedMenuItem::services(None),
            Predef::Hide => PredefinedMenuItem::hide(Some("Hide Claudette")),
            Predef::HideOthers => PredefinedMenuItem::hide_others(None),
            Predef::ShowAll => PredefinedMenuItem::show_all(None),
            Predef::Minimize => PredefinedMenuItem::minimize(None),
            Predef::Maximize => PredefinedMenuItem::maximize(Some("Zoom")),
            Predef::Fullscreen => PredefinedMenuItem::fullscreen(None),
        }
    }

    impl NativeMenu {
        /// Build and install the menu bar on `NSApp`.
        pub fn install(spec: &[Submenu]) -> Result<Self, String> {
            let menu = Menu::new();
            let mut items = Vec::new();
            for sub in spec {
                let native = NativeSubmenu::new(&sub.title, true);
                for e in &sub.entries {
                    let r = match e {
                        Entry::Item {
                            cmd,
                            label,
                            binding,
                        } => {
                            let it = MenuItem::with_id(
                                cmd.id(),
                                label,
                                true,
                                binding.as_deref().and_then(accelerator),
                            );
                            let r = native.append(&it);
                            items.push((*cmd, it));
                            r
                        }
                        Entry::Native(p) => native.append(&predefined(*p)),
                        Entry::Separator => native.append(&PredefinedMenuItem::separator()),
                    };
                    r.map_err(|e| e.to_string())?;
                }
                if sub.title == "Window" {
                    native.set_as_windows_menu_for_nsapp();
                }
                menu.append(&native).map_err(|e| e.to_string())?;
            }
            menu.init_for_nsapp();
            Ok(Self {
                _menu: menu,
                items,
                shown: spec.to_vec(),
            })
        }

        /// Relabel accelerators after a rebind.
        pub fn update(&mut self, spec: &[Submenu]) {
            if self.shown == spec {
                return;
            }
            for (cmd, binding) in spec
                .iter()
                .flat_map(|m| m.entries.iter())
                .filter_map(|e| match e {
                    Entry::Item { cmd, binding, .. } => Some((*cmd, binding.clone())),
                    _ => None,
                })
            {
                if let Some((_, it)) = self.items.iter().find(|(c, _)| *c == cmd) {
                    let _ = it.set_accelerator(binding.as_deref().and_then(accelerator));
                }
            }
            self.shown = spec.to_vec();
        }
    }

    /// The general pasteboard's string, for Edit › Paste.
    pub fn clipboard_text() -> Option<String> {
        use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString};
        // SAFETY: a framework-provided constant string.
        let ty = unsafe { NSPasteboardTypeString };
        let s = NSPasteboard::generalPasteboard().stringForType(ty)?;
        Some(s.to_string().replace("\r\n", "\n"))
    }

    /// The menu action is running because of a key equivalent (not a
    /// click): AppKit's current event is the key-down that matched.
    pub fn fired_from_key() -> bool {
        use objc2_app_kit::{NSApplication, NSEventType};
        let Some(mtm) = objc2_foundation::MainThreadMarker::new() else {
            return false;
        };
        NSApplication::sharedApplication(mtm)
            .currentEvent()
            .is_some_and(|e| e.r#type() == NSEventType::KeyDown)
    }

    /// The Edit menu's visible items as AppKit holds them (title, enabled),
    /// for the debug driver. AppKit appends AutoFill / Dictation / Emoji
    /// (plus hidden alternates) to any Edit menu, as in every Mac app.
    pub fn edit_items_enabled() -> Vec<(String, bool)> {
        use objc2_app_kit::NSApplication;
        let Some(mtm) = objc2_foundation::MainThreadMarker::new() else {
            return Vec::new();
        };
        let app = NSApplication::sharedApplication(mtm);
        let Some(main) = app.mainMenu() else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for i in 0..main.numberOfItems() {
            let Some(top) = main.itemAtIndex(i) else {
                continue;
            };
            if top.title().to_string() != "Edit" {
                continue;
            }
            let Some(sub) = top.submenu() else { continue };
            sub.update();
            for j in 0..sub.numberOfItems() {
                if let Some(it) = sub.itemAtIndex(j)
                    && !it.isSeparatorItem()
                    && !it.isHidden()
                    && !it.isAlternate()
                {
                    out.push((it.title().to_string(), it.isEnabled()));
                }
            }
        }
        out
    }
}

#[cfg(target_os = "macos")]
pub use native::{clipboard_text, edit_items_enabled, fired_from_key};

/// Clipboard text for Edit › Paste (`egui-winit` reads it the same way on
/// ⌘V, normalizing line endings).
#[cfg(not(target_os = "macos"))]
pub fn clipboard_text() -> Option<String> {
    None
}

#[cfg(not(target_os = "macos"))]
#[allow(dead_code)]
pub fn fired_from_key() -> bool {
    false
}

#[cfg(test)]
#[path = "menu_tests.rs"]
mod tests;
