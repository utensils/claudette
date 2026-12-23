//! `useMcpStatus`: selecting a workspace of another repository detects its
//! MCP servers again and validates them (`ensure_and_validate_mcps`).

use crate::backend::settings::SettingsCmd;
use crate::backend::settings::agents::net::NetCmd;
use crate::backend::{Command, settings::agents::Cmd};
use crate::state::AppState;

/// Runs every pass; asks only when the selected repository changes.
pub fn sync(s: &mut AppState) {
    // A paired machine detects its own.
    let Some(repo) = s.selected_local().map(|w| w.repository_id.as_str()) else {
        return;
    };
    if s.settings_ui.agents.followed_mcps.as_deref() == Some(repo) || s.repo(repo).is_none() {
        return;
    }
    let repo = repo.to_owned();
    s.settings_ui.agents.followed_mcps = Some(repo.clone());
    let cmd = Cmd::Net(NetCmd::FollowMcps(repo));
    s.send(Command::Settings(SettingsCmd::Agents(cmd)));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::os::fixtures::{repository, workspace};

    #[test]
    fn detects_once_per_repository_change() {
        let mut s = AppState {
            repos: vec![repository("r1", "a", 0), repository("r2", "b", 1)],
            workspaces: vec![
                workspace("w1", "r1", "one"),
                workspace("w2", "r1", "two"),
                workspace("w3", "r2", "three"),
            ],
            ..Default::default()
        };
        let mut asked = |ws: Option<&str>| {
            s.selected_workspace = ws.map(str::to_string);
            sync(&mut s);
            std::mem::take(&mut s.outbox).len()
        };
        assert_eq!(asked(Some("w1")), 1);
        assert_eq!(asked(Some("w1")), 0);
        assert_eq!(asked(Some("w2")), 0);
        assert_eq!(asked(None), 0);
        assert_eq!(asked(Some("w2")), 0);
        assert_eq!(asked(Some("w3")), 1);
        assert_eq!(asked(Some("w1")), 1);
    }
}
