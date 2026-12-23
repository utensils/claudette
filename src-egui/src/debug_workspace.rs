//! Workspace lifecycle and PR banner verbs for the opt-in debug driver
//! (`debug_server.rs`), kept out of the driver so it stays small:
//!
//! - `workspace_menu {workspace_id, action}`: run a sidebar menu action on a
//!   row. `action` is `menu` (reply with the row's items), `sleep`, `wake`,
//!   `rename` (with `name`), `archive`, `restore`, `mark_unread`, `delete`
//!   (opens the confirmation; `confirmed: true` skips it).
//! - `workspace_ops_state`: the rename field and in-flight rows, plus the
//!   selected workspace's PR banner (status, which tab-strip height).

use serde_json::{Value, json};

use crate::state::{Action, AppState};
use crate::views::sidebar_menu::{MenuEntry, menu_items, target_of};
use crate::workspace_ops::WsAction;

pub enum Out {
    Reply(Value),
    Frames,
}

fn menu_json(s: &AppState, id: &str) -> Result<Value, String> {
    let target = target_of(s, id).ok_or_else(|| format!("unknown workspace {id:?}"))?;
    Ok(Value::Array(
        menu_items(target)
            .into_iter()
            .map(|e| match e {
                MenuEntry::Separator => json!({"separator": true}),
                MenuEntry::Item {
                    op,
                    label,
                    danger,
                    disabled,
                    ..
                } => json!({
                    "op": format!("{op:?}"),
                    "label": label,
                    "danger": danger,
                    "disabled": disabled.is_some(),
                }),
            })
            .collect(),
    ))
}

pub fn state_json(s: &AppState) -> Value {
    let banner = s.selected_workspace.as_deref().and_then(|id| {
        let (pr, status) = crate::views::pr_banner::banner_pr(s, id)?;
        Some(json!({
            "number": pr.number,
            "status": format!("{status:?}"),
            "checks": pr.checks.len(),
        }))
    });
    // `header_geometry`: under the banner the strip is `--tab-bar-h`.
    let strip = if banner.is_some() {
        "tab-bar-h"
    } else {
        "workspace-header-h"
    };
    json!({
        "renaming": s.ws_ops.renaming.as_ref().map(|r| json!({
            "workspace_id": r.workspace_id, "draft": r.draft,
        })),
        "in_flight": s
            .workspaces
            .iter()
            .filter(|w| s.ws_ops.in_flight(&w.id))
            .map(|w| w.id.clone())
            .collect::<Vec<_>>(),
        "pr_banner": banner,
        "right_tab_strip": strip,
    })
}

pub fn dispatch(cmd: &str, p: &Value, s: &mut AppState) -> Option<Result<Out, String>> {
    Some(match cmd {
        "workspace_ops_state" => Ok(Out::Reply(state_json(s))),
        "workspace_menu" => run(p, s),
        _ => return crate::debug_remote::dispatch(cmd, p, s),
    })
}

fn run(p: &Value, s: &mut AppState) -> Result<Out, String> {
    let id = p
        .get("workspace_id")
        .and_then(Value::as_str)
        .ok_or("workspace_id is required")?
        .to_string();
    if s.workspace(&id).is_none() {
        return Err(format!("unknown workspace {id:?}"));
    }
    let action = p.get("action").and_then(Value::as_str).unwrap_or("menu");
    let ws = |a: WsAction| Action::Workspace(a);
    match action {
        "menu" => return menu_json(s, &id).map(Out::Reply),
        "sleep" => s.act(ws(WsAction::Sleep(id))),
        "wake" => s.act(ws(WsAction::Wake(id))),
        "archive" => s.act(ws(WsAction::Archive(id))),
        "restore" => s.act(ws(WsAction::Restore(id))),
        "mark_unread" => s.act(ws(WsAction::MarkUnread(id))),
        "delete" => {
            let confirmed = p.get("confirmed").and_then(Value::as_bool) == Some(true);
            s.act(ws(if confirmed {
                WsAction::Delete(id)
            } else {
                WsAction::AskDelete(id)
            }));
        }
        "rename" => {
            let name = p
                .get("name")
                .and_then(Value::as_str)
                .ok_or("rename needs a name")?;
            crate::workspace_ops::apply(s, WsAction::StartRename(id));
            if let Some(r) = s.ws_ops.renaming.as_mut() {
                r.draft = name.to_string();
            }
            s.act(ws(WsAction::SubmitRename));
        }
        other => return Err(format!("unknown workspace_menu action {other:?}")),
    }
    Ok(Out::Frames)
}
