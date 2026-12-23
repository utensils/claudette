//! Shells on a paired machine, in the ordinary terminal views. They live as
//! long as the connection. Their tabs have negative ids and no
//! `terminal_tabs` row, so nothing here reaches the local tab database.
use claudette::model::{TerminalTab, TerminalTabKind};

use super::pane_tree::{PaneId, SplitDirection};
use crate::backend::remote::{RemoteCmd, ids, pty};
use crate::backend::{Command, ToastKind};
use crate::state::{AppState, Pane};

/// Whether the tab has a `terminal_tabs` row to delete.
pub fn stored(tab_id: i64) -> bool {
    tab_id > 0
}

/// Start a shell in `tab_id` on the machine that owns `ws`.
fn start(s: &mut AppState, ws: &str, tab_id: impl FnOnce(PaneId) -> i64) -> Option<(PaneId, i64)> {
    let (conn, raw) = ids::split(ws)?;
    let worktree = s
        .workspace(ws)
        .and_then(|w| w.worktree_path.as_deref())
        .and_then(ids::split)
        .map(|(_, path)| path.to_owned());
    let Some(cwd) = worktree else {
        s.toasts.push(
            ToastKind::Info,
            "Restore this workspace to open a terminal.",
        );
        return None;
    };
    let pane = s.terminals.next_id();
    let tab = tab_id(pane);
    let (pty, open) = pty::channel();
    if let Err(e) = s.terminals.open_remote(pane, ws, tab, pty) {
        s.toasts.push(ToastKind::Error, e);
        return None;
    }
    s.send(Command::Remote(RemoteCmd::Terminal {
        id: conn.to_owned(),
        ws: raw.to_owned(),
        cwd,
        open,
    }));
    Some((pane, tab))
}

pub fn open(s: &mut AppState, ws: &str) {
    let Some((pane, id)) = start(s, ws, |pane| -(pane as i64)) else {
        return;
    };
    let n = s
        .terminals
        .workspace_tabs(ws)
        .iter()
        .map(|t| t.tab.sort_order)
        .max()
        .unwrap_or(0)
        + 1;
    s.terminals.reveal(
        TerminalTab {
            id,
            workspace_id: ws.to_owned(),
            title: format!("Terminal {n}"),
            kind: TerminalTabKind::Pty,
            is_script_output: false,
            sort_order: n,
            created_at: String::new(),
            agent_chat_session_id: None,
            agent_tool_use_id: None,
            agent_task_id: None,
            output_path: None,
            task_status: None,
            task_summary: None,
        },
        pane,
    );
    s.terminals.focus_request = Some(pane);
    s.panes.insert(ws.to_owned(), Pane::Terminal);
}

pub fn split(s: &mut AppState, ws: &str, tab_id: i64, active: PaneId, dir: SplitDirection) {
    let Some((pane, _)) = start(s, ws, |_| tab_id) else {
        return;
    };
    let split_id = s.terminals.next_id();
    if let Some(tab) = s.terminals.tab_mut(ws, tab_id)
        && tab.tree.split(active, dir, pane, split_id)
    {
        tab.active_pane = pane;
        s.terminals.focus_request = Some(pane);
    } else {
        s.terminals.panes.remove(&pane);
    }
}
