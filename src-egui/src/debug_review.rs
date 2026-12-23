//! Diff, Changes and checkpoint verbs for the opt-in debug driver
//! (`debug_server.rs`), kept out of the driver so it stays small:
//!
//! - `open_diff {path, layer?}`, `diff_mode {mode: split|unified}`
//! - `git_op {path, op: stage|unstage|discard, untracked?}` (asks first)
//! - `load_checkpoints`, `open_checkpoint {turn}`
//! - `open_checkpoint_diff {path}`, `restore_checkpoint {with_chat?}`
//!   (opens the confirmation; `with_chat: true` is "Restore files & chat")

use serde_json::{Value, json};

use crate::backend::{GitOp, Layer};
use crate::state::{Action, AppState, Pane};

pub const VERBS: &[&str] = &[
    "open_diff",
    "diff_mode",
    "git_op",
    "open_checkpoint_diff",
    "restore_checkpoint",
    "load_checkpoints",
    "open_checkpoint",
];

pub fn dispatch(v: &str, p: &Value, s: &mut AppState) -> Result<(), String> {
    let ws_param = |key: &str| p.get(key).and_then(Value::as_str).map(str::to_string);
    let selected = || {
        s.selected_workspace
            .clone()
            .ok_or("no workspace selected".to_string())
    };
    match v {
        "open_diff" => {
            let path = ws_param("path").ok_or("missing path")?;
            let ws = selected()?;
            let layer = match p.get("layer").and_then(Value::as_str) {
                None => None,
                Some(name) => Some(parse_layer(name)?),
            };
            let file = crate::workspace_tabs::DiffTab {
                path: path.clone(),
                layer,
            }
            .file(s, &ws)
            .cloned()
            .ok_or_else(|| format!("{path} is not in the workspace's changes"))?;
            s.act(Action::OpenDiff {
                workspace_id: ws,
                file,
                layer,
            });
            Ok(())
        }
        "diff_mode" => {
            s.diff_mode = match p.get("mode").and_then(Value::as_str) {
                Some("split") => crate::views::diff_model::Mode::Split,
                Some("unified") => crate::views::diff_model::Mode::Unified,
                other => return Err(format!("mode must be split|unified, got {other:?}")),
            };
            Ok(())
        }
        "git_op" => {
            let path = ws_param("path").ok_or("missing path")?;
            let ws = selected()?;
            let op = match p.get("op").and_then(Value::as_str) {
                Some("stage") => GitOp::Stage,
                Some("unstage") => GitOp::Unstage,
                Some("discard") => GitOp::Discard {
                    untracked: p.get("untracked").and_then(Value::as_bool).unwrap_or(false),
                },
                other => {
                    return Err(format!("op must be stage|unstage|discard, got {other:?}"));
                }
            };
            s.act(Action::GitFileOp {
                workspace_id: ws,
                path,
                op,
                confirmed: false,
            });
            Ok(())
        }
        "open_checkpoint_diff" | "restore_checkpoint" => {
            let ws = selected()?;
            let Some(Pane::Checkpoint(c)) = s.panes.get(&ws) else {
                return Err("no checkpoint pane open".into());
            };
            let (id, turn) = (c.id.clone(), c.turn);
            if v == "restore_checkpoint" {
                // `with_chat=true`: "Restore files & chat".
                let with_chat = p
                    .get("with_chat")
                    .is_some_and(|v| v.as_bool() == Some(true) || v.as_str() == Some("true"));
                let chat_session_id = with_chat
                    .then(|| crate::views::review::rollback_session(s, &ws, c))
                    .flatten();
                s.act(Action::RestoreCheckpoint {
                    workspace_id: ws,
                    checkpoint_id: id,
                    turn,
                    chat_session_id,
                    confirmed: false,
                });
            } else {
                let path = ws_param("path").ok_or("missing path")?;
                let file = c
                    .summary
                    .as_ref()
                    .and_then(|r| r.as_ref().ok())
                    .and_then(|v| v.iter().find(|f| f.path == path).cloned())
                    .ok_or_else(|| format!("{path} is not in the checkpoint summary"))?;
                s.act(Action::OpenCheckpointDiff {
                    workspace_id: ws,
                    checkpoint_id: id,
                    turn,
                    file,
                });
            }
            Ok(())
        }
        "load_checkpoints" => {
            let ws = selected()?;
            s.act(Action::LoadCheckpoints(ws));
            Ok(())
        }
        "open_checkpoint" => {
            let ws = selected()?;
            let turn = p
                .get("turn")
                .and_then(Value::as_i64)
                .ok_or("missing turn")?;
            let checkpoint = s
                .changes
                .get(&ws)
                .and_then(|c| c.checkpoints.as_ref())
                .and_then(|r| r.as_ref().ok())
                .and_then(|list| list.iter().find(|c| i64::from(c.turn_index) == turn))
                .cloned()
                .ok_or_else(|| format!("no checkpoint for turn {turn}; load_checkpoints first"))?;
            s.act(Action::OpenCheckpoint {
                workspace_id: ws,
                checkpoint,
            });
            Ok(())
        }
        other => Err(format!("unknown command {other:?}")),
    }
}

fn parse_layer(name: &str) -> Result<Layer, String> {
    Ok(match name {
        "committed" => Layer::Committed,
        "staged" => Layer::Staged,
        "unstaged" => Layer::Unstaged,
        "untracked" => Layer::Untracked,
        other => return Err(format!("unknown layer {other}")),
    })
}

/// The selected workspace's diff or checkpoint pane, for UAT scripts.
pub fn diff_json(s: &AppState) -> Value {
    let Some(w) = s.selected_workspace.as_deref() else {
        return Value::Null;
    };
    match s.pane(w) {
        Pane::Diff(d) => {
            let rows = d.rows.as_ref().map(|(_, r)| r.as_slice());
            json!({
                "path": d.path,
                "source": format!("{:?}", d.source),
                "mode": format!("{:?}", s.diff_mode),
                "loaded": matches!(d.diff, Some(Ok(_))),
                "error": d.diff.as_ref().and_then(|r| r.as_ref().err()),
                "rows": rows.map(<[_]>::len),
                "hunks": rows.map(|r| r.iter().filter(|r| matches!(r, crate::views::diff_model::Row::Hunk(_))).count()),
                "gaps": rows.map(|r| r.iter().filter(|r| matches!(r, crate::views::diff_model::Row::Gap { .. })).count()),
                "expanded": d.expanded.len(),
                "top_row": d.top_row,
            })
        }
        Pane::Checkpoint(c) => json!({
            "checkpoint_turn": c.turn,
            "files": c.summary.as_ref().map(|r| r.as_ref().map(Vec::len).map_err(Clone::clone)),
        }),
        _ => Value::Null,
    }
}
