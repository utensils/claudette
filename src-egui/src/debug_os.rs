//! OS-service verbs for the opt-in debug driver (`debug_server.rs`):
//!
//! - `os_state`: live keymap bindings, the menu-bar spec with accelerators,
//!   the tray model, IPC socket / discovery file, recent notifications, and
//!   whether the menu, tray and shortcuts modal are up.
//! - `open_shortcuts {search?}` / `close_shortcuts`: the Keyboard Shortcuts
//!   modal.
//! - `menu_command {id, from_key?}`: fire a menu-bar or tray item as if
//!   clicked (or, with `from_key`, as if its accelerator was pressed).
//! - `menu_probe` (macOS): the Edit menu's items and whether AppKit
//!   enables them for the key window (disabled means ⌘C reaches egui).
//! - `rebind {id, binding?}`: the Settings › Keyboard save path (conflict
//!   clearing included); no `binding` disables the action, `reset: true`
//!   restores every default.
//! - `notify {kind, workspace_id?, focused?}`: plan and record a
//!   notification without running it (`kind`: ask, plan, finished, error,
//!   session_start).

use serde_json::{Value, json};

use crate::os::notifications::Kind;
use crate::os::{OsAction, menu, tray};
use crate::state::{Action, AppState};

pub enum Out {
    Reply(Value),
    Frames,
}

fn tray_json(m: &tray::TrayModel) -> Value {
    json!({
        "tooltip": m.tooltip,
        "style": format!("{:?}", m.style),
        "attention": m.attention,
        "running": m.running,
        "items": m.items.iter().map(|i| match i {
            tray::TrayItem::Header { label } => json!({"header": label}),
            tray::TrayItem::Workspace { id, label, state } =>
                json!({"id": id, "label": label, "state": format!("{state:?}")}),
            tray::TrayItem::Action { id, label } => json!({"id": id, "label": label}),
            tray::TrayItem::Separator => json!({"separator": true}),
        }).collect::<Vec<_>>(),
    })
}

pub fn state_json(s: &AppState) -> Value {
    let spec = menu::spec(&s.os.keymap);
    json!({
        "keymap": s.os.keymap.bound.iter().map(|b| json!({
            "id": b.id, "binding": b.binding, "cmd": format!("{:?}", b.cmd),
            "scope": format!("{:?}", b.scope),
        })).collect::<Vec<_>>(),
        "menu": spec.iter().map(|m| json!({
            "title": m.title,
            "items": m.entries.iter().map(|e| match e {
                menu::Entry::Item { cmd, label, binding } =>
                    json!({"id": cmd.id(), "label": label, "accelerator": binding}),
                menu::Entry::Native(p) => json!({"native": format!("{p:?}")}),
                menu::Entry::Separator => json!({"separator": true}),
            }).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "menu_installed": s.os.menu_installed,
        "tray_installed": s.os.tray_installed,
        "tray": s.os.tray.as_ref().map(tray_json),
        "ipc": s.os.ipc.as_ref().map(|i| json!({
            "socket": i.socket,
            "discovery": i.discovery.to_string_lossy(),
            "isolated": i.isolated,
        })),
        "notices": s.os.notices.iter().map(|n| json!({
            "kind": format!("{:?}", n.kind),
            "workspace_id": n.workspace_id,
            "banner": n.banner,
            "sound": n.sound,
            "command": n.command,
        })).collect::<Vec<_>>(),
        "reinjected": s.os.reinjected,
        "shortcuts_open": s.os.shortcuts.is_some(),
        "shortcuts_search": s.os.shortcuts.as_ref().map(|m| m.search.clone()),
        "view": format!("{:?}", s.view),
        "left_open": s.left_open,
        "right_open": s.right_open,
        "ui_font_size": s.settings.get("ui_font_size"),
        "palette_open": s.palette.is_some(),
        "finder_open": s.finder.is_some(),
        "confirm": s.confirm.as_ref().map(|c| c.title.clone()),
    })
}

fn kind(name: &str) -> Result<Kind, String> {
    Ok(match name {
        "ask" => Kind::Ask,
        "plan" => Kind::Plan,
        "finished" => Kind::Finished,
        "error" => Kind::Error,
        "session_start" => Kind::SessionStart,
        other => return Err(format!("unknown kind {other:?}")),
    })
}

pub fn dispatch(verb: &str, p: &Value, s: &mut AppState) -> Option<Result<Out, String>> {
    let str_p = |k: &str| p.get(k).and_then(Value::as_str).map(str::to_string);
    Some(match verb {
        "os_state" => Ok(Out::Reply(state_json(s))),
        "open_shortcuts" => {
            s.os.shortcuts = Some(crate::os::ShortcutsModal {
                search: str_p("search").unwrap_or_default(),
                focus: true,
            });
            Ok(Out::Frames)
        }
        // The dialogs otherwise only reachable through clicks.
        "toast" => {
            let kind = match str_p("kind").as_deref() {
                Some("success") => crate::backend::ToastKind::Success,
                Some("error") => crate::backend::ToastKind::Error,
                _ => crate::backend::ToastKind::Info,
            };
            s.toasts.push(kind, str_p("message").unwrap_or_default());
            Ok(Out::Frames)
        }
        "open_modal" => {
            use crate::repo_ops::RepoAction;
            let repo = str_p("repo_id").unwrap_or_default();
            let action = match str_p("name").as_deref() {
                Some("add_repo") => RepoAction::ShowAdd,
                Some("remove_repo") => RepoAction::AskRemove(repo),
                Some("import_worktrees") => RepoAction::Discover(repo),
                Some("missing_cli") => {
                    let tool = str_p("tool").unwrap_or_else(|| "claude".to_string());
                    crate::views::missing_cli::open(s, &tool);
                    return Some(Ok(Out::Frames));
                }
                Some(name) if crate::debug_dialogs::open(name, p, s) => {
                    return Some(Ok(Out::Frames));
                }
                other => return Some(Err(format!("unknown modal {other:?}"))),
            };
            s.act(Action::Repo(action));
            Ok(Out::Frames)
        }
        "close_shortcuts" => {
            s.act(Action::Os(OsAction::CloseShortcuts));
            Ok(Out::Frames)
        }
        "menu_command" => match str_p("id") {
            Some(id) => {
                let from_key = p.get("from_key").and_then(Value::as_bool).unwrap_or(false);
                s.os.inbox.push((id, from_key));
                Ok(Out::Frames)
            }
            None => Err("missing id".into()),
        },
        "rebind" => {
            use crate::views::settings::sections::workspace::keyboard;
            if p.get("reset").and_then(Value::as_bool) == Some(true) {
                keyboard::reset_all(s);
            } else {
                let Some(id) = str_p("id") else {
                    return Some(Err("missing id".into()));
                };
                keyboard::save_binding(s, &id, str_p("binding").as_deref());
            }
            Ok(Out::Frames)
        }
        "menu_probe" => {
            #[cfg(target_os = "macos")]
            let items = menu::edit_items_enabled();
            #[cfg(not(target_os = "macos"))]
            let items: Vec<(String, bool)> = Vec::new();
            Ok(Out::Reply(json!({
                "edit": items.iter().map(|(t, e)| json!({"title": t, "enabled": e})).collect::<Vec<_>>(),
            })))
        }
        "notify" => {
            let k = match str_p("kind").as_deref().map(kind) {
                Some(Ok(k)) => k,
                Some(Err(e)) => return Some(Err(e)),
                None => return Some(Err("missing kind".into())),
            };
            let focused = p.get("focused").and_then(Value::as_bool).unwrap_or(false);
            let ws = str_p("workspace_id");
            let ws = ws.or_else(|| s.selected_workspace.clone());
            // Record only: the debug driver never spawns helpers.
            let before = s.os.notices.len();
            crate::os::record(s, k, ws.as_deref(), focused);
            Ok(Out::Reply(json!({
                "recorded": s.os.notices.len() != before || before == 32,
                "notice": s.os.notices.back().map(|n| json!({
                    "kind": format!("{:?}", n.kind),
                    "banner": n.banner,
                    "sound": n.sound,
                    "command": n.command,
                })),
            })))
        }
        _ => return None,
    })
}
