//! Run a command from the composer's shell mode in one of the workspace's
//! terminals.
use claudette::model::TerminalTabKind;

use super::actions::{TermAction, apply};
use crate::state::AppState;

/// Type `command` into the shell on screen, else the first one, else a new one.
pub fn run(s: &mut AppState, ws: &str, command: String) {
    let shells: Vec<i64> = s
        .terminals
        .workspace_tabs(ws)
        .iter()
        .filter(|t| t.tab.kind == TerminalTabKind::Pty)
        .map(|t| t.tab.id)
        .collect();
    let active = s.terminals.active_tab_id(ws);
    let shell = active
        .filter(|id| shells.contains(id))
        .or_else(|| shells.first().copied());
    let queue = s.terminals.commands.entry(ws.to_owned()).or_default();
    queue.push(command);
    match shell {
        Some(tab_id) => {
            let workspace_id = ws.to_owned();
            apply(
                s,
                TermAction::Select {
                    workspace_id,
                    tab_id,
                },
            );
            flush(s, ws);
        }
        // Its arrival flushes the queue.
        None => apply(s, TermAction::New(ws.to_owned())),
    }
}

/// Send what waits to the workspace's active shell, or drop it: a command
/// must not run in a terminal opened later for something else.
pub fn flush(s: &mut AppState, ws: &str) {
    let commands = s.terminals.commands.remove(ws).unwrap_or_default();
    let pane = s.terminals.active_pane_id(ws);
    if let Some(pane) = pane.and_then(|p| s.terminals.panes.get_mut(&p)) {
        for command in commands {
            pane.write(&encode(&command));
        }
    }
}

/// Line breaks become Return, with one at the end.
fn encode(command: &str) -> Vec<u8> {
    let mut out = command.replace("\r\n", "\r").replace('\n', "\r");
    if !out.ends_with('\r') {
        out.push('\r');
    }
    out.into_bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::Command;

    #[test]
    fn a_command_opens_a_terminal_when_there_is_none_and_ends_in_return() {
        assert_eq!(encode("a\nb"), b"a\rb\r");
        assert_eq!(encode("a\r\n"), b"a\r");
        let mut s = AppState::default();
        s.workspaces
            .push(crate::state::tests_support::workspace("w"));
        s.workspaces[0].worktree_path = Some("/tmp".into());
        run(&mut s, "w", "ls".into());
        assert!(matches!(&s.outbox[..],
            [Command::CreateTerminalTab { workspace_id }] if workspace_id == "w"));
        assert_eq!(s.terminals.commands["w"], ["ls"]);
        super::super::actions::on_tab_created(&mut s, "w".into(), Err("no".into()));
        assert!(s.terminals.commands.is_empty(), "nothing runs later");
    }
}
