//! The sidebar workspace row's lifecycle affordances: the right-click
//! menu, the inline rename field (double-click the name, or "Rename
//! workspace…"), and the hover archive button (`.wsActions`).
//!
//! The menu is a pure model ([`menu_items`], same items and order as
//! `buildWorkspaceContextMenuItems` for a local workspace) drawn on
//! the shared [`menu`].

use egui::{Id, Rect, Response, Sense, Stroke, Ui, Vec2, pos2, vec2};

use claudette::model::{SessionStatus, WorkspaceStatus};

use crate::backend::ToastKind;
use crate::i18n::t as tr;
use crate::state::{Action, AppState};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, sans};
use crate::ui::primitives::radius;
use crate::ui::{icons, menu};
use crate::workspace_ops::WsAction;

use super::Cx;

/// What a menu item does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuOp {
    Rename,
    MarkUnread,
    Sleep,
    Wake,
    OpenInFileManager,
    OpenInTerminal,
    CopyWorkingDirectory,
    CopyClaudeSessionId,
    Archive,
    Restore,
    Delete,
}

#[derive(Debug, Clone, PartialEq)]
pub enum MenuEntry {
    Item {
        op: MenuOp,
        label: &'static str,
        icon: &'static str,
        danger: bool,
        /// `Some(reason)` greys the item out (reason may be empty).
        disabled: Option<&'static str>,
    },
    Separator,
}

/// The row the menu was opened on (`WorkspaceContextMenuTarget`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MenuTarget {
    pub active: bool,
    pub has_worktree: bool,
    pub sleeping: bool,
    /// "Delete branch on archive" is on.
    pub archive_deletes_branch: bool,
    /// A factory lead shows the factory name: nothing to rename.
    pub factory_lead: bool,
}

fn item(op: MenuOp, key: &'static str, icon: &'static str) -> MenuEntry {
    MenuEntry::Item {
        op,
        label: tr("sidebar", key),
        icon,
        danger: false,
        disabled: None,
    }
}

fn with(mut e: MenuEntry, danger: bool, disabled: Option<&'static str>) -> MenuEntry {
    if let MenuEntry::Item {
        danger: d,
        disabled: x,
        ..
    } = &mut e
    {
        *d = danger;
        *x = disabled;
    }
    e
}

/// `buildWorkspaceContextMenuItems` for a local workspace.
pub fn menu_items(t: MenuTarget) -> Vec<MenuEntry> {
    let no_tree = (!t.has_worktree).then_some("");
    let mut out = vec![
        with(
            item(MenuOp::Rename, "context_rename_workspace", "edit"),
            false,
            t.factory_lead
                .then(|| tr("sidebar", "context_rename_factory_lead_disabled")),
        ),
        item(MenuOp::MarkUnread, "context_mark_as_unread", "mail"),
    ];
    if t.active && t.has_worktree {
        out.push(if t.sleeping {
            item(MenuOp::Wake, "context_wake_workspace", "wake")
        } else {
            item(MenuOp::Sleep, "context_sleep_workspace", "sleep")
        });
    }
    out.push(MenuEntry::Separator);
    out.push(with(
        item(
            MenuOp::OpenInFileManager,
            "context_open_in_file_manager",
            "folder-open",
        ),
        false,
        no_tree,
    ));
    out.push(with(
        item(
            MenuOp::OpenInTerminal,
            "context_open_in_terminal",
            "terminal",
        ),
        false,
        no_tree,
    ));
    out.push(with(
        item(
            MenuOp::CopyWorkingDirectory,
            "context_copy_working_directory",
            "copy",
        ),
        false,
        no_tree,
    ));
    out.push(item(
        MenuOp::CopyClaudeSessionId,
        "context_copy_claude_session_id",
        "copy",
    ));
    out.push(MenuEntry::Separator);
    if t.active {
        // Archive can be undone (Restore), so it stays neutral, unless it
        // also force-deletes the branch.
        let key = if t.archive_deletes_branch {
            "context_archive_and_delete_branch"
        } else {
            "archive_workspace"
        };
        out.push(with(
            item(MenuOp::Archive, key, "archive"),
            t.archive_deletes_branch,
            None,
        ));
        out.push(MenuEntry::Separator);
        out.push(with(
            item(MenuOp::Delete, "context_delete_workspace", "delete"),
            true,
            None,
        ));
    } else {
        out.push(item(MenuOp::Restore, "restore_workspace", "reset"));
        out.push(with(
            item(MenuOp::Delete, "delete_workspace", "delete"),
            true,
            None,
        ));
    }
    out
}

pub fn target_of(s: &AppState, workspace_id: &str) -> Option<MenuTarget> {
    let ws = s.workspace(workspace_id)?;
    Some(MenuTarget {
        active: ws.status == WorkspaceStatus::Active,
        has_worktree: ws.worktree_path.is_some(),
        sleeping: ws.sleeping,
        archive_deletes_branch: s
            .settings
            .get("git_delete_branch_on_archive")
            .is_some_and(|v| v == "true"),
        factory_lead: s
            .factory
            .member(workspace_id)
            .is_some_and(|m| m.lead_workspace_id == workspace_id),
    })
}

/// `pickClaudeSessionId`: the open session's CLI id, else any active one's.
pub fn claude_session_id(s: &AppState, workspace_id: &str) -> Option<String> {
    let sessions = s.sessions.get(workspace_id)?;
    let selected = s.active_session.get(workspace_id);
    let usable = |c: &&claudette::model::ChatSession| {
        c.status == SessionStatus::Active && c.session_id.as_deref().is_some_and(|x| !x.is_empty())
    };
    sessions
        .iter()
        .filter(usable)
        .find(|c| Some(&c.id) == selected)
        .or_else(|| sessions.iter().find(usable))
        .and_then(|c| c.session_id.clone())
}

/// Run a menu op.
pub fn run(ui: &Ui, s: &mut AppState, workspace_id: &str, op: MenuOp) {
    let id = workspace_id.to_string();
    let worktree = s
        .workspace(workspace_id)
        .and_then(|w| w.worktree_path.clone());
    let ws = |a: WsAction| Action::Workspace(a);
    match op {
        MenuOp::Rename => s.act(ws(WsAction::StartRename(id))),
        MenuOp::MarkUnread => s.act(ws(WsAction::MarkUnread(id))),
        MenuOp::Sleep => s.act(ws(WsAction::Sleep(id))),
        MenuOp::Wake => s.act(ws(WsAction::Wake(id))),
        MenuOp::Archive => s.act(ws(WsAction::Archive(id))),
        MenuOp::Restore => s.act(ws(WsAction::Restore(id))),
        MenuOp::Delete => s.act(ws(WsAction::AskDelete(id))),
        MenuOp::OpenInFileManager => {
            if let Some(p) = worktree {
                s.act(Action::OpenPath(p));
            }
        }
        MenuOp::OpenInTerminal => {
            if let Some(worktree) = worktree {
                s.send(crate::backend::Command::OpenInTerminal { worktree });
            }
        }
        MenuOp::CopyWorkingDirectory => {
            if let Some(p) = worktree {
                ui.ctx().copy_text(p);
                s.toasts.push(
                    ToastKind::Info,
                    tr("sidebar", "context_copied_working_directory"),
                );
            }
        }
        MenuOp::CopyClaudeSessionId => match claude_session_id(s, workspace_id) {
            Some(sid) => {
                ui.ctx().copy_text(sid);
                s.toasts.push(
                    ToastKind::Info,
                    tr("sidebar", "context_copied_claude_session_id"),
                );
            }
            None => s.toasts.push(
                ToastKind::Info,
                tr("sidebar", "context_no_claude_session_id"),
            ),
        },
    }
}

/// Draw the menu for `workspace_id`.
pub fn show_menu(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, workspace_id: &str) {
    let Some(target) = target_of(s, workspace_id) else {
        ui.close();
        return;
    };
    let items = menu_items(target);
    for e in items {
        match e {
            MenuEntry::Separator => menu::separator(ui),
            MenuEntry::Item {
                op,
                label,
                icon,
                danger,
                disabled,
            } => {
                let row = menu::Item {
                    label,
                    icon,
                    danger,
                    disabled,
                    ..Default::default()
                };
                if menu::item(ui, t, row) {
                    run(ui, s, workspace_id, op);
                    ui.close();
                }
            }
        }
    }
}

fn rename_id(workspace_id: &str) -> Id {
    Id::unique(("sidebar-rename", workspace_id))
}

/// Everything the lifecycle adds to a drawn row: context menu, double-click
/// rename, the inline rename field, and (when `hover_actions`) the hover
/// archive button. Call right after the row is painted.
pub fn row_extras(
    ui: &mut Ui,
    s: &mut AppState,
    cx: &Cx,
    workspace_id: &str,
    resp: &Response,
    hover_actions: bool,
) {
    let t = cx.t;
    let rect = resp.rect;
    let renaming = s
        .ws_ops
        .renaming
        .as_ref()
        .is_some_and(|r| r.workspace_id == workspace_id);

    menu::context(resp, t, |ui| show_menu(ui, s, t, workspace_id));
    if resp.double_clicked()
        && !renaming
        && !s
            .factory
            .member(workspace_id)
            .is_some_and(|m| m.role == claudette::model::MembershipRole::Lead)
    {
        s.act(Action::Workspace(WsAction::StartRename(
            workspace_id.to_string(),
        )));
    }

    if renaming {
        rename_field(ui, s, t, workspace_id, rect);
        return;
    }

    if hover_actions && ui.rect_contains_pointer(rect) {
        // WorkspaceRow .wsActions, laid out from the trailing edge inwards.
        let actions: &[_] = if s.is_archived(workspace_id) {
            &[
                (MenuOp::Delete, "delete", "delete_workspace", 22.),
                (MenuOp::Restore, "reset", "restore_workspace", 18.),
            ]
        } else {
            &[(MenuOp::Archive, "archive", "archive_workspace", 22.)]
        };
        let mut right = rect.right() - 8.;
        for &(op, icon, key, width) in actions {
            let btn =
                Rect::from_center_size(pos2(right - width / 2., rect.center().y), vec2(width, 18.));
            right -= width + 2.;
            let action = ui.interact(btn, resp.id.with(key), Sense::click());
            let color = if action.hovered() {
                ui.painter()
                    .rect_filled(btn, radius(t.radii.sm), t.c.hover_bg);
                if op == MenuOp::Delete {
                    t.c.status_stopped
                } else {
                    t.c.text_primary
                }
            } else {
                t.c.text_muted
            };
            icons::paint(
                ui.painter(),
                Rect::from_center_size(btn.center(), Vec2::splat(14.)),
                icon,
                color,
            );
            if action
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(tr("sidebar", key))
                .clicked()
            {
                run(ui, s, workspace_id, op);
            }
        }
    }
}

/// `RenameInput`: replaces the name line; Enter or blur submits, Escape
/// cancels.
fn rename_field(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, workspace_id: &str, row: Rect) {
    let Some(r) = s.ws_ops.renaming.as_mut() else {
        return;
    };
    let x = row.left() + 24.0 + 14.0 + 10.0;
    // `.wsNameInput`: the browser's default input width, 18px tall.
    let width = 156.0_f32.min(row.right() - 8.0 - x);
    let field = Rect::from_min_size(pos2(x, row.top() + 5.0), vec2(width, 18.0));
    ui.painter().rect(
        field,
        radius(t.radii.sm),
        t.c.chat_input_bg,
        Stroke::new(1.0, t.c.focus_ring),
        egui::StrokeKind::Inside,
    );
    let id = rename_id(workspace_id);
    let mut draft = r.draft.clone();
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(field.shrink2(vec2(5.0, 1.0)))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    // The default 30pt would push the line below the 18px box.
    child.spacing_mut().interact_size.y = 16.0;
    let edit = child.add(
        egui::TextEdit::singleline(&mut draft)
            .id(id)
            .frame(egui::Frame::NONE)
            .margin(egui::Margin::ZERO)
            .desired_width(field.width() - 10.0)
            .font(sans(13.0, Weight::Regular))
            .text_color(t.c.text_primary),
    );
    let value = draft.clone();
    edit.widget_info(|| {
        let mut info = egui::WidgetInfo::text_edit(true, &value, &value, "");
        info.label = Some(tr("sidebar", "rename_workspace_aria").to_owned());
        info
    });
    if !r.focused {
        edit.request_focus();
        r.focused = true;
    }
    if draft != r.draft {
        r.draft = draft;
    }
    let (enter, escape) = ui.input(|i| {
        (
            i.key_pressed(egui::Key::Enter),
            i.key_pressed(egui::Key::Escape),
        )
    });
    if escape {
        s.act(Action::Workspace(WsAction::CancelRename));
    } else if edit.lost_focus() || (enter && edit.has_focus()) {
        s.act(Action::Workspace(WsAction::SubmitRename));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ops(t: MenuTarget) -> Vec<Option<MenuOp>> {
        menu_items(t)
            .into_iter()
            .map(|e| match e {
                MenuEntry::Item { op, .. } => Some(op),
                MenuEntry::Separator => None,
            })
            .collect()
    }

    const ACTIVE: MenuTarget = MenuTarget {
        active: true,
        has_worktree: true,
        sleeping: false,
        archive_deletes_branch: false,
        factory_lead: false,
    };

    #[test]
    fn active_menu_matches_react_order() {
        use MenuOp::*;
        assert_eq!(
            ops(ACTIVE),
            vec![
                Some(Rename),
                Some(MarkUnread),
                Some(Sleep),
                None,
                Some(OpenInFileManager),
                Some(OpenInTerminal),
                Some(CopyWorkingDirectory),
                Some(CopyClaudeSessionId),
                None,
                Some(Archive),
                None,
                Some(Delete),
            ]
        );
        let items = menu_items(ACTIVE);
        let label = |op: MenuOp| {
            items.iter().find_map(|e| match e {
                MenuEntry::Item {
                    op: o,
                    label,
                    danger,
                    ..
                } if *o == op => Some((*label, *danger)),
                _ => None,
            })
        };
        assert_eq!(label(Archive), Some(("Archive", false)));
        assert_eq!(label(Delete), Some(("Delete…", true)));
        assert_eq!(label(Rename), Some(("Rename workspace…", false)));
    }

    #[test]
    fn sleeping_archived_and_lead_variants() {
        use MenuOp::*;
        let sleeping = ops(MenuTarget {
            sleeping: true,
            ..ACTIVE
        });
        assert!(sleeping.contains(&Some(Wake)) && !sleeping.contains(&Some(Sleep)));

        let archived = MenuTarget {
            active: false,
            has_worktree: false,
            ..ACTIVE
        };
        let a = ops(archived);
        assert!(!a.contains(&Some(Sleep)) && !a.contains(&Some(Archive)));
        assert_eq!(&a[a.len() - 2..], &[Some(Restore), Some(Delete)]);
        let disabled: Vec<MenuOp> = menu_items(archived)
            .into_iter()
            .filter_map(|e| match e {
                MenuEntry::Item {
                    op,
                    disabled: Some(_),
                    ..
                } => Some(op),
                _ => None,
            })
            .collect();
        assert_eq!(
            disabled,
            vec![OpenInFileManager, OpenInTerminal, CopyWorkingDirectory]
        );

        let items = menu_items(MenuTarget {
            archive_deletes_branch: true,
            factory_lead: true,
            ..ACTIVE
        });
        assert!(items.iter().any(|e| matches!(
            e,
            MenuEntry::Item {
                op: Archive,
                label: "Archive and delete branch",
                danger: true,
                ..
            }
        )));
        assert!(items.iter().any(|e| matches!(
            e,
            MenuEntry::Item { op: Rename, disabled: Some(r), .. } if !r.is_empty()
        )));
    }

    #[test]
    fn claude_session_id_prefers_the_open_session() {
        use crate::state::tests_support::session;
        let mut s = AppState::default();
        let mut a = session("a", "ws");
        a.session_id = Some("sid-a".into());
        let mut b = session("b", "ws");
        b.session_id = Some("sid-b".into());
        let none = session("c", "ws");
        s.sessions.insert("ws".into(), vec![none, a, b]);
        assert_eq!(claude_session_id(&s, "ws").as_deref(), Some("sid-a"));
        s.active_session.insert("ws".into(), "b".into());
        assert_eq!(claude_session_id(&s, "ws").as_deref(), Some("sid-b"));
        assert_eq!(claude_session_id(&s, "missing"), None);
    }
}
