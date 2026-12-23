//! Branch refresh. Only schedule probes in the foreground. A
//! single worker round covers all awake worktrees and may outlive a selection.
use super::*;
use std::time::{Duration, Instant};

#[derive(Debug, Default)]
pub(super) struct Poll {
    active: bool,
    due: Option<Instant>,
    empty: u8,
    // Branches as last displayed when this poll started. A selection or
    // an agent rename that finishes during the poll takes precedence.
    snapshot: Option<HashMap<String, String>>,
}

pub fn sync(ctx: &egui::Context, s: &mut AppState) {
    if !s.hydrated || !crate::os::background::enabled() {
        return;
    }
    let active = ctx.input(|i| i.focused && !i.viewport().minimized.unwrap_or(false));
    if let Some(wait) = tick(s, active, Instant::now()) {
        ctx.request_repaint_after(wait);
    }
}

fn tick(s: &mut AppState, active: bool, now: Instant) -> Option<Duration> {
    let poll = &mut s.scm.branches;
    if active != poll.active {
        poll.active = active;
        poll.empty = 0;
        poll.due = active.then_some(now);
    }
    if !active || poll.snapshot.is_some() {
        return None;
    }
    if let Some(due) = poll.due
        && due > now
    {
        return Some(due - now);
    }
    poll.due = None;
    poll.snapshot = Some(
        s.workspaces
            .iter()
            .filter(|w| {
                w.status == WorkspaceStatus::Active && !w.sleeping && w.worktree_path.is_some()
            })
            .map(|w| (w.id.clone(), w.branch_name.clone()))
            .collect(),
    );
    send(s, ScmCmd::PollBranches);
    None
}

pub(super) fn finish(
    s: &mut AppState,
    result: Result<Vec<(String, String)>, String>,
    now: Instant,
) {
    let Some(mut snapshot) = s.scm.branches.snapshot.take() else {
        return;
    };
    let mut changes = Vec::new();
    match result {
        Ok(rows) => {
            let mut updates: HashMap<_, _> = rows
                .into_iter()
                .filter(|(id, branch)| snapshot.get(id).is_some_and(|prior| prior != branch))
                .collect();
            if !updates.is_empty() {
                for ws in &mut s.workspaces {
                    if !ws.sleeping
                        && ws.status == WorkspaceStatus::Active
                        && let Some(branch) = updates.remove(&ws.id)
                        && snapshot.remove(&ws.id).as_ref() == Some(&ws.branch_name)
                    {
                        ws.branch_name = branch;
                        changes.push(ws.id.clone());
                    }
                }
            }
        }
        Err(e) => tracing::warn!(target:"claudette::scm", error=%e, "branch refresh failed"),
    }
    let poll = &mut s.scm.branches;
    if poll.active && poll.due.is_none() {
        poll.empty = if changes.is_empty() {
            (poll.empty + 1).min(3)
        } else {
            0
        };
        poll.due = Some(now + Duration::from_secs((5 << poll.empty).min(30)));
    }
    for id in changes {
        if s.selected_workspace.as_deref() == Some(&id) && s.view == View::Workspace {
            // A foreground branch change needs detail for the new PR.
            s.scm.last_focus = None;
        }
        invalidate(s, &id);
    }
}

pub fn resolved(s: &mut AppState, id: String, branch: String) {
    if let Some(ws) = s.workspaces.iter_mut().find(|w| w.id == id)
        && ws.status == WorkspaceStatus::Active
    {
        if let Some(snapshot) = &mut s.scm.branches.snapshot {
            snapshot.remove(&id);
        }
        if ws.branch_name != branch {
            ws.branch_name = branch;
            invalidate(s, &id);
        }
    }
}

fn invalidate(s: &mut AppState, id: &str) {
    s.pr.remove(id);
    s.scm.errors.remove(id);
    s.scm.refreshing.remove(id);
    if s.selected_workspace.as_deref() == Some(id) && s.view == View::Workspace {
        s.refresh_changes(id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::tests_support::workspace;

    fn setup() -> AppState {
        AppState {
            workspaces: vec![workspace("w")],
            ..Default::default()
        }
    }

    #[test]
    fn focused_polls_back_off_on_no_changes_and_reset_after_drift_and_resume() {
        let mut s = setup();
        let mut now = Instant::now();
        tick(&mut s, false, now);
        assert!(s.outbox.is_empty());
        for seconds in [10, 20, 30, 30, 5] {
            assert_eq!(tick(&mut s, true, now), None);
            tick(&mut s, true, now);
            assert!(matches!(
                s.outbox.as_slice(),
                [Command::Scm(ScmCmd::PollBranches)]
            ));
            s.outbox.clear();
            let name = if seconds == 5 { "qa/two" } else { "main" };
            finish(&mut s, Ok(vec![("w".into(), name.into())]), now);
            let wait = Duration::from_secs(seconds);
            assert_eq!(tick(&mut s, true, now), Some(wait));
            now += wait;
        }
        assert_eq!(s.workspaces[0].branch_name, "qa/two");
        tick(&mut s, false, now);
        tick(&mut s, true, now);
        tick(&mut s, false, now);
        tick(&mut s, true, now);
        assert_eq!(s.outbox.len(), 1);
        finish(&mut s, Err("temporary failure".into()), now);
        tick(&mut s, true, now);
        assert_eq!(s.outbox.len(), 2);
        finish(&mut s, Ok(Vec::new()), now);
        assert_eq!(tick(&mut s, true, now), Some(Duration::from_secs(10)));
    }

    #[test]
    fn in_flight_round_cannot_overwrite_newer_selection_sleep_or_rename() {
        let mut s = setup();
        s.workspaces
            .extend([workspace("sleep"), workspace("renamed"), workspace("other")]);
        let now = Instant::now();
        tick(&mut s, true, now);
        resolved(&mut s, "w".into(), "qa/latest".into());
        s.workspaces[1].sleeping = true;
        s.workspaces[2].branch_name = "auto".into();
        let delayed = ["w", "sleep", "renamed", "other", "removed"]
            .into_iter()
            .map(|id| (id.into(), "qa/batch".into()))
            .collect();
        finish(&mut s, Ok(delayed), now);
        assert_eq!(
            s.workspaces
                .iter()
                .map(|w| w.branch_name.as_str())
                .collect::<Vec<_>>(),
            ["qa/latest", "main", "auto", "qa/batch"]
        );
    }
}
