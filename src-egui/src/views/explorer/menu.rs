use crate::backend::file_ops::Op;
use crate::explorer::{Intent, parent};
use crate::state::Action;
use crate::theme::ThemeTokens;
use crate::ui::menu;
use egui::{Response, Ui};

/// FilePathContextMenu. Preserve the final group
/// even when the target is missing, disabling operations needing a real path.
pub(super) fn show(
    resp: &Response,
    t: &ThemeTokens,
    ws: &str,
    path: &str,
    folder: bool,
    missing: bool,
    shortcut: Option<&str>,
) -> Option<Action> {
    let mut chosen = None;
    menu::context(resp, t, |ui| {
        chosen = items(ui, t, ws, path, folder, missing, shortcut);
    });
    chosen
}

fn items(
    ui: &mut Ui,
    t: &ThemeTokens,
    ws: &str,
    path: &str,
    folder: bool,
    missing: bool,
    shortcut: Option<&str>,
) -> Option<Action> {
    let new_file = if folder { path } else { parent(path) };
    let inspect = |op| Action::Explorer(Intent::Inspect { ws: ws.into(), op });
    for (i, (label, icon)) in [
        ("files_menu_new_file", "file-new"),
        (
            if folder {
                "files_menu_open_folder"
            } else {
                "files_menu_open"
            },
            "open-external",
        ),
        ("files_menu_reveal", "folder-open"),
        ("files_menu_copy_path", "copy"),
        ("files_menu_copy_relative_path", "copy"),
        ("files_menu_rename", "file-edit"),
        ("files_menu_delete", "delete"),
    ]
    .into_iter()
    .enumerate()
    {
        if matches!(i, 1 | 3 | 5) {
            menu::separator(ui);
        }
        let disabled = missing && !matches!(i, 0 | 4);
        let keys = shortcut.filter(|_| i == 0).map(|chord| {
            let mac = cfg!(target_os = "macos");
            crate::views::settings::sections::workspace::hotkeys::binding_label(Some(chord), mac)
        });
        let row = menu::Item {
            label: crate::i18n::t("modals", label),
            icon,
            shortcut: keys.as_deref(),
            danger: i == 6,
            disabled: disabled.then_some(""),
        };
        if menu::item(ui, t, row) {
            ui.close();
            return Some(match i {
                0 => Action::Explorer(Intent::Create {
                    ws: ws.into(),
                    parent: new_file.into(),
                }),
                1 if folder => inspect(Op::OpenFolder(path.into())),
                1 => Action::OpenFile {
                    workspace_id: ws.into(),
                    path: path.into(),
                },
                2 => inspect(Op::Reveal(path.into())),
                3 => inspect(Op::CopyPath(path.into())),
                4 => Action::Copy(path.into()),
                5 => Action::Explorer(Intent::Rename {
                    ws: ws.into(),
                    path: path.into(),
                }),
                _ => Action::Explorer(Intent::Trash {
                    ws: ws.into(),
                    path: path.into(),
                    dir: folder,
                }),
            });
        }
    }
    None
}
