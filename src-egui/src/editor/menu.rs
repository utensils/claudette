//! The editor's `File  Edit  View  Go` menu bar: a 30px row of dropdowns.

use egui::{Button, Popup, Rect, Sense, Stroke, Ui, pos2, vec2};

use super::EditorPrefs;
use super::gutter::GutterBase;
use super::intel::Do;
use crate::i18n::t as tr;
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, sans};
use crate::ui::primitives::radius;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuCmd {
    Save,
    Revert,
    RevealInFiles,
    Close,
    Undo,
    Redo,
    Find,
    Replace,
    Format,
    CopyContents,
    CopyPath,
    CopyRelativePath,
    ToggleWordWrap,
    ToggleMinimap,
    ToggleLineNumbers,
    ToggleGutterBase,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    GoToFile,
    GoToLine,
    GoToSymbol,
    NextChange,
    PrevChange,
    /// Needs a language server.
    Code(Do),
    Back,
}

/// What the menus need to label and enable items.
pub struct MenuCtx {
    pub workspace_file: bool,
    pub dirty: bool,
    pub ready: bool,
    pub editable: bool,
    pub can_undo: bool,
    pub can_redo: bool,
    pub has_changes: bool,
    /// The live shortcuts of Close and Go to File; unbound shows the default.
    pub close_keys: Option<String>,
    pub file_keys: Option<String>,
    /// The live shortcut of Format Document.
    pub format_keys: Option<String>,
    /// And of Go to Symbol.
    pub symbol_keys: Option<String>,
    /// For each of [`Do::ALL`]: whether it can run now, and its shortcut.
    pub code: Vec<(bool, Option<String>)>,
    pub can_go_back: bool,
    pub back_keys: Option<String>,
    pub prefs: EditorPrefs,
}

enum Item<'a> {
    Cmd(&'static str, Option<&'a str>, bool, MenuCmd),
    Sep,
}

fn ns(mac: &'static str, other: &'static str) -> &'static str {
    if cfg!(target_os = "macos") {
        mac
    } else {
        other
    }
}

fn menus(c: &MenuCtx) -> [(&'static str, Vec<Item<'_>>); 4] {
    use Item::{Cmd, Sep};
    use MenuCmd as M;
    let p = &c.prefs;
    let code = |what: Do| {
        let i = Do::ALL.iter().position(|d| *d == what).unwrap_or(0);
        let (on, keys) = c
            .code
            .get(i)
            .map_or((false, None), |c| (c.0, c.1.as_deref()));
        Cmd(tr("chat", what.label()), keys, on, M::Code(what))
    };
    [
        (
            tr("chat", "editor_menu_file"),
            vec![
                Cmd(
                    tr("chat", "editor_menu_file_save"),
                    Some(ns("⌘S", "Ctrl+S")),
                    c.editable && c.dirty,
                    M::Save,
                ),
                Cmd(
                    tr("chat", "editor_menu_file_revert"),
                    None,
                    c.dirty,
                    M::Revert,
                ),
                Sep,
                Cmd(
                    tr("chat", "editor_menu_file_reveal_in_files"),
                    None,
                    c.workspace_file,
                    M::RevealInFiles,
                ),
                Sep,
                Cmd(
                    tr("chat", "editor_menu_file_close"),
                    Some(c.close_keys.as_deref().unwrap_or(ns("⌘W", "Ctrl+W"))),
                    true,
                    M::Close,
                ),
            ],
        ),
        (
            tr("chat", "editor_menu_edit"),
            vec![
                Cmd(
                    tr("chat", "editor_menu_edit_undo"),
                    Some(ns("⌘Z", "Ctrl+Z")),
                    c.can_undo,
                    M::Undo,
                ),
                Cmd(
                    tr("chat", "editor_menu_edit_redo"),
                    Some(ns("⇧⌘Z", "Ctrl+Shift+Z")),
                    c.can_redo,
                    M::Redo,
                ),
                Sep,
                Cmd(
                    tr("chat", "editor_menu_edit_find"),
                    Some(ns("⌘F", "Ctrl+F")),
                    c.ready,
                    M::Find,
                ),
                Cmd(
                    tr("chat", "editor_menu_edit_replace"),
                    Some(ns("⌥⌘F", "Ctrl+H")),
                    c.editable,
                    M::Replace,
                ),
                Sep,
                Cmd(
                    tr("chat", "editor_menu_edit_format"),
                    c.format_keys.as_deref(),
                    c.editable,
                    M::Format,
                ),
                code(Do::Rename),
                code(Do::Actions),
                Sep,
                Cmd(
                    tr("chat", "editor_menu_edit_copy_contents"),
                    None,
                    c.ready,
                    M::CopyContents,
                ),
                Cmd(
                    tr("chat", "editor_menu_edit_copy_path"),
                    None,
                    true,
                    M::CopyPath,
                ),
                Cmd(
                    tr("chat", "editor_menu_edit_copy_relative_path"),
                    None,
                    c.workspace_file,
                    M::CopyRelativePath,
                ),
            ],
        ),
        (
            tr("chat", "editor_menu_view"),
            vec![
                Cmd(
                    if p.word_wrap {
                        tr("chat", "editor_menu_view_word_wrap_off")
                    } else {
                        tr("chat", "editor_menu_view_word_wrap_on")
                    },
                    None,
                    true,
                    M::ToggleWordWrap,
                ),
                Cmd(
                    if p.minimap {
                        tr("chat", "editor_menu_view_minimap_off")
                    } else {
                        tr("chat", "editor_menu_view_minimap_on")
                    },
                    None,
                    true,
                    M::ToggleMinimap,
                ),
                Cmd(
                    if p.line_numbers {
                        tr("chat", "editor_menu_view_line_numbers_off")
                    } else {
                        tr("chat", "editor_menu_view_line_numbers_on")
                    },
                    None,
                    true,
                    M::ToggleLineNumbers,
                ),
                Cmd(
                    match p.gutter_base {
                        GutterBase::Head => "Git Gutter: Compare to Merge Base",
                        GutterBase::MergeBase => "Git Gutter: Compare to HEAD",
                    },
                    None,
                    true,
                    M::ToggleGutterBase,
                ),
                Sep,
                Cmd(
                    tr("chat", "editor_menu_view_zoom_in"),
                    Some(ns("⌘=", "Ctrl+=")),
                    true,
                    M::ZoomIn,
                ),
                Cmd(
                    tr("chat", "editor_menu_view_zoom_out"),
                    Some(ns("⌘-", "Ctrl+-")),
                    true,
                    M::ZoomOut,
                ),
                Cmd(
                    tr("chat", "editor_menu_view_zoom_reset"),
                    Some(ns("⌘0", "Ctrl+0")),
                    true,
                    M::ZoomReset,
                ),
            ],
        ),
        (
            tr("chat", "editor_menu_go"),
            vec![
                Cmd(
                    tr("chat", "editor_menu_go_to_file"),
                    Some(c.file_keys.as_deref().unwrap_or(ns("⌘P", "Ctrl+P"))),
                    true,
                    M::GoToFile,
                ),
                Cmd(
                    tr("chat", "editor_menu_go_to_line"),
                    Some("⌃G"),
                    c.ready,
                    M::GoToLine,
                ),
                Cmd(
                    tr("chat", "editor_menu_go_to_symbol"),
                    c.symbol_keys.as_deref(),
                    c.ready,
                    M::GoToSymbol,
                ),
                code(Do::Definition),
                code(Do::References),
                Cmd(
                    tr("chat", "editor_menu_go_back"),
                    c.back_keys.as_deref(),
                    c.can_go_back,
                    M::Back,
                ),
                Sep,
                code(Do::NextProblem),
                code(Do::PrevProblem),
                Sep,
                Cmd("Next Change", Some("⌥F3"), c.has_changes, M::NextChange),
                Cmd(
                    "Previous Change",
                    Some("⇧⌥F3"),
                    c.has_changes,
                    M::PrevChange,
                ),
            ],
        ),
    ]
}

/// The 30px menu row. Returns the picked command, if any.
pub fn bar(ui: &mut Ui, t: &ThemeTokens, c: &MenuCtx) -> Option<MenuCmd> {
    // 4px padding + 22px triggers + 4px + the 1px border.
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 31.0), Sense::hover());
    // Labels sit on the content box's centre (the border is below it).
    let mid = row.center().y - 0.5;
    let mut picked = None;
    // 16px row padding, 22px triggers with 8px
    // side padding and a 2px gap, 12px labels.
    let mut x = row.left() + 24.0;
    let font = sans(12.0, Weight::Regular);
    for (label, items) in menus(c) {
        let g = ui
            .painter()
            .layout_no_wrap(label.into(), font.clone(), t.c.text_primary);
        let w = g.size().x;
        let hit = Rect::from_min_max(pos2(x - 8.0, mid - 11.0), pos2(x + w + 8.0, mid + 11.0));
        let resp = ui
            .interact(
                hit,
                ui.scope_id().with(("editor-menu", label)),
                Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let open = Popup::is_id_open(ui.ctx(), Popup::default_response_id(&resp));
        if resp.hovered() || open {
            ui.painter().rect_filled(hit, radius(4.0), t.c.hover_bg);
        }
        ui.painter()
            .galley(pos2(x, mid - g.size().y / 2.0), g, t.c.text_primary);
        crate::ui::menu::show(Popup::menu(&resp), t, |ui| {
            for item in &items {
                match item {
                    Item::Sep => {
                        crate::ui::menu::separator(ui);
                    }
                    Item::Cmd(label, shortcut, enabled, cmd) => {
                        let mut b = Button::new(*label);
                        if let Some(s) = shortcut {
                            b = b.shortcut_text(*s);
                        }
                        if ui.add_enabled(*enabled, b).clicked() {
                            picked = Some(*cmd);
                        }
                    }
                }
            }
        });
        x += w + 18.0;
    }
    ui.painter().hline(
        row.x_range(),
        row.bottom() - 0.5,
        Stroke::new(1.0, t.c.divider),
    );
    picked
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(dirty: bool) -> MenuCtx {
        MenuCtx {
            workspace_file: true,
            dirty,
            ready: true,
            editable: true,
            can_undo: dirty,
            can_redo: false,
            has_changes: false,
            close_keys: None,
            file_keys: None,
            format_keys: None,
            symbol_keys: None,
            code: Vec::new(),
            can_go_back: false,
            back_keys: None,
            prefs: EditorPrefs::default(),
        }
    }

    fn enabled(c: &MenuCtx, cmd: MenuCmd) -> bool {
        menus(c)
            .iter()
            .flat_map(|(_, items)| items.iter())
            .any(|i| matches!(i, Item::Cmd(_, _, true, m) if *m == cmd))
    }

    #[test]
    fn save_and_revert_need_unsaved_edits() {
        assert!(!enabled(&ctx(false), MenuCmd::Save));
        assert!(!enabled(&ctx(false), MenuCmd::Revert));
        assert!(enabled(&ctx(true), MenuCmd::Save));
        assert!(enabled(&ctx(true), MenuCmd::Undo));
        assert!(!enabled(&ctx(true), MenuCmd::NextChange));
    }

    #[test]
    fn read_only_editor_still_has_navigation_and_copy() {
        let mut c = ctx(false);
        c.editable = false;
        for cmd in [
            MenuCmd::GoToLine,
            MenuCmd::GoToSymbol,
            MenuCmd::Find,
            MenuCmd::CopyContents,
        ] {
            assert!(enabled(&c, cmd));
        }
        for cmd in [
            MenuCmd::Replace,
            MenuCmd::Save,
            MenuCmd::Undo,
            MenuCmd::Format,
        ] {
            assert!(!enabled(&c, cmd));
        }
    }

    #[test]
    fn labels_follow_the_interface_language() {
        crate::i18n::set_language("de");
        let title = menus(&ctx(false))[0].0;
        crate::i18n::set_language("en");
        assert_ne!(title, "File");
        assert_eq!(menus(&ctx(false))[0].0, "File");
    }

    #[test]
    fn close_and_go_to_file_show_the_live_bindings() {
        let mut c = ctx(false);
        c.close_keys = Some("close".into());
        c.file_keys = Some("files".into());
        let hint = |cmd| {
            menus(&c)
                .iter()
                .flat_map(|(_, items)| items.iter())
                .find_map(|i| match i {
                    Item::Cmd(_, keys, _, m) if *m == cmd => *keys,
                    _ => None,
                })
                .map(str::to_owned)
        };
        assert_eq!(hint(MenuCmd::Close).as_deref(), Some("close"));
        assert_eq!(hint(MenuCmd::GoToFile).as_deref(), Some("files"));
    }

    #[test]
    fn view_labels_flip_with_prefs() {
        let c = ctx(false);
        let labels: Vec<&str> = menus(&c)[2]
            .1
            .iter()
            .filter_map(|i| match i {
                Item::Cmd(l, ..) => Some(*l),
                Item::Sep => None,
            })
            .collect();
        assert!(labels.contains(&"Turn Word Wrap Off"));
        assert!(labels.contains(&"Show Minimap"));
        assert!(labels.contains(&"Hide Line Numbers"));
    }
}
