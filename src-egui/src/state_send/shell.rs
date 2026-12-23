//! The composer's shell mode: Enter runs the draft in the workspace's
//! terminal instead of sending it.
use crate::backend::ToastKind;
use crate::chat_state::input::take_command;
use crate::state::AppState;

/// `None`: the draft is a message. Otherwise whether a command was run.
pub(super) fn submit(s: &mut AppState, ws: &str, cs: &str) -> Option<bool> {
    let c = s.composers.get(cs)?;
    if !c.input.shell && !c.text.starts_with('!') || s.is_archived(ws) {
        return None;
    }
    if crate::backend::remote::ids::is_remote(ws) {
        let why = crate::i18n::t("chat", "shell_remote_unsupported");
        s.toasts.push(ToastKind::Info, why);
        return Some(false);
    }
    let command = take_command(s, cs)?;
    if command.is_empty() {
        return Some(false);
    }
    s.documents.hold(cs);
    crate::terminal::run::run(s, ws, command);
    Some(true)
}

#[cfg(test)]
mod tests {
    use crate::backend::Command;
    use crate::state::AppState;

    #[test]
    fn a_command_runs_in_a_terminal_and_never_reaches_the_agent() {
        let mut s = AppState::default();
        s.workspaces
            .push(crate::state::tests_support::workspace("w"));
        s.workspaces[0].worktree_path = Some("/tmp".into());
        s.composer("cs").text = "!ls".into();
        assert!(s.submit("w", "cs", false));
        assert!(matches!(&s.outbox[..], [Command::CreateTerminalTab { .. }]));
        assert!(s.live.is_empty() && s.composer("cs").text.is_empty());

        s.composer("cs").input.shell = true;
        assert!(!s.submit("w", "cs", false), "nothing to run");
        assert_eq!(s.outbox.len(), 1);
    }
}
