use super::{Entry, Kind};
use crate::backend::file_ops::Op;
use crate::explorer::Intent;
use crate::state::{Action, AppState};
use crate::theme::ThemeTokens;
use crate::ui::menu;
use crate::workspace_tabs::{CloseTabs, Tab};
use egui::Ui;

#[derive(Clone, Copy)]
enum Scope {
    One,
    Others,
    Right,
    All,
}

/// Mirrors closeScopeForTabContext. A deleted path is represented by its
/// diff, so file menus treat it as a file too. Shells are always isolated.
fn targets(list: &[Entry], i: usize, scope: Scope) -> Vec<Tab> {
    let terminal = matches!(list[i].kind, Kind::Terminal { .. });
    let file = matches!(list[i].kind, Kind::File { .. });
    list.iter()
        .enumerate()
        .filter(|(j, e)| {
            if terminal != matches!(e.kind, Kind::Terminal { .. }) {
                return false;
            }
            if matches!(scope, Scope::All) {
                return true;
            }
            if file && !matches!(e.kind, Kind::File { .. } | Kind::Diff { deleted: true, .. }) {
                return false;
            }
            match scope {
                Scope::One => *j == i,
                Scope::Others => *j != i,
                Scope::Right => *j > i,
                Scope::All => true,
            }
        })
        .map(|(_, e)| e.key())
        .collect()
}

pub(super) fn show(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    ws: &str,
    list: &[Entry],
    i: usize,
) -> bool {
    let mut rename = false;
    for (label, scope) in [
        ("tab_close", Scope::One),
        ("tab_close_others", Scope::Others),
        ("tab_close_to_right", Scope::Right),
        ("tab_close_all", Scope::All),
    ] {
        let tabs = targets(list, i, scope);
        if ui
            .add_enabled(
                !tabs.is_empty(),
                egui::Button::new(crate::i18n::t("chat", label)),
            )
            .clicked()
        {
            let mut close = CloseTabs::new(ws, tabs);
            if matches!(scope, Scope::Others | Scope::Right) {
                close.select_after = Some(list[i].key());
            }
            s.act(Action::CloseTabs(close));
            ui.close();
        }
    }
    // Listed last.
    if let Kind::Chat { id, .. } = &list[i].kind {
        menu::separator(ui);
        if ui.button("Rename…").clicked() {
            rename = true;
            ui.close();
        }
        if ui.button("Fork workspace from here").clicked() {
            s.act(Action::Fork {
                workspace_id: ws.into(),
                chat_session_id: Some(id.clone()),
            });
            ui.close();
        }
        if ui.button("New chat").clicked() {
            s.act(Action::NewSession(ws.into()));
            ui.close();
        }
    }
    if let Kind::File { path, git, .. } = &list[i].kind {
        let deleted = git
            .as_ref()
            .is_some_and(|g| matches!(g.status, claudette::model::diff::FileStatus::Deleted));
        for (at, (key, icon, action)) in path_actions(ws, path, deleted).into_iter().enumerate() {
            if matches!(at, 0 | 2 | 4) {
                menu::separator(ui);
            }
            let row = menu::Item {
                label: crate::i18n::t("modals", key),
                icon,
                danger: icon == "delete",
                disabled: action.is_none().then_some(""),
                ..Default::default()
            };
            if menu::item(ui, t, row) {
                match action {
                    Some(PathAction::Run(action)) => s.act(*action),
                    Some(PathAction::Rename) => rename = true,
                    None => {}
                }
                ui.close();
            }
        }
    }
    rename
}

enum PathAction {
    Run(Box<Action>),
    Rename,
}

/// Label, icon and what it does.
type PathItem = (&'static str, &'static str, Option<PathAction>);

/// The file path entries after the close entries. A deleted file keeps only
/// the action that needs no file.
fn path_actions(ws: &str, path: &str, deleted: bool) -> [PathItem; 6] {
    let run = |a| PathAction::Run(Box::new(a));
    let inspect = |op| run(Action::Explorer(Intent::Inspect { ws: ws.into(), op }));
    let there = |a: PathAction| (!deleted).then_some(a);
    [
        (
            "files_menu_open",
            "open-external",
            there(run(Action::OpenFile {
                workspace_id: ws.into(),
                path: path.into(),
            })),
        ),
        (
            "files_menu_reveal",
            "folder-open",
            there(inspect(Op::Reveal(path.into()))),
        ),
        (
            "files_menu_copy_path",
            "copy",
            there(inspect(Op::CopyPath(path.into()))),
        ),
        (
            "files_menu_copy_relative_path",
            "copy",
            Some(run(Action::Copy(path.into()))),
        ),
        ("files_menu_rename", "file-edit", there(PathAction::Rename)),
        (
            "files_menu_delete",
            "delete",
            there(run(Action::Explorer(Intent::Trash {
                ws: ws.into(),
                path: path.into(),
                dir: false,
            }))),
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace_tabs::DiffTab;

    fn entry(kind: Kind) -> Entry {
        Entry {
            kind,
            name: String::new(),
            active: false,
        }
    }
    fn shell(id: i64) -> Entry {
        entry(Kind::Terminal {
            id,
            running: false,
            status: None,
            osc_title: String::new(),
            stop_job: None,
        })
    }
    fn file(path: &str) -> Entry {
        entry(Kind::File {
            path: path.into(),
            dirty: false,
            external: false,
            git: None,
        })
    }
    fn diff(path: &str, deleted: bool) -> Entry {
        entry(Kind::Diff {
            tab: DiffTab {
                path: path.into(),
                layer: None,
            },
            deleted,
        })
    }
    #[test]
    fn a_deleted_file_tab_keeps_only_the_relative_path() {
        let enabled = |deleted| {
            path_actions("w", "a.rs", deleted)
                .into_iter()
                .filter(|(_, _, a)| a.is_some())
                .map(|(key, _, _)| key)
                .collect::<Vec<_>>()
        };
        assert_eq!(enabled(false).len(), 6);
        assert_eq!(enabled(true), ["files_menu_copy_relative_path"]);
    }

    #[test]
    fn close_follows_visible_order_and_keeps_shells_in_their_own_scope() {
        let list = [
            file("first"),
            shell(20),
            diff("current", false),
            file("last"),
            shell(15),
            diff("gone", true),
        ];
        assert_eq!(targets(&list, 1, Scope::Right), vec![list[4].key()]);
        assert_eq!(
            targets(&list, 0, Scope::Others),
            vec![list[3].key(), list[5].key()]
        );
        assert_eq!(
            targets(&list, 2, Scope::Right),
            vec![list[3].key(), list[5].key()]
        );
        assert_eq!(targets(&list, 3, Scope::All).len(), 4);
        assert_eq!(targets(&list, 1, Scope::All).len(), 2);
    }
}
