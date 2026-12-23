//! Run now and the firing loop's UI updates.

use super::*;
use crate::backend::Command;
use crate::state::tests_support::{session, workspace};

fn sched_cmds(s: &mut AppState) -> Vec<SchedCmd> {
    std::mem::take(&mut s.outbox)
        .into_iter()
        .filter_map(|c| match c {
            Command::Scheduler(c) => Some(c),
            _ => None,
        })
        .collect()
}

#[test]
fn run_now_dispatches_the_task_and_marks_it_busy() {
    let mut s = AppState::default();
    s.scheduler.error = Some("old".into());
    apply(&mut s, SchedAction::RunNow("t1".into()));
    assert_eq!(s.scheduler.busy.as_deref(), Some("t1"));
    assert_eq!(s.scheduler.error, None);
    let cmds = sched_cmds(&mut s);
    assert!(matches!(cmds.as_slice(), [SchedCmd::RunNow { id }] if id == "t1"));
    // The outcome clears busy, keeps the error and re-reads the page.
    apply_update(
        &mut s,
        SchedUpdate::Changed {
            id: Some("t1".into()),
            error: Some("boom".into()),
        },
    );
    assert_eq!(s.scheduler.busy, None);
    assert_eq!(s.scheduler.error.as_deref(), Some("boom"));
    assert!(matches!(
        sched_cmds(&mut s).as_slice(),
        [SchedCmd::Load { .. }]
    ));
}

#[test]
fn a_fire_refreshes_only_a_loaded_page() {
    let mut s = AppState::default();
    apply_update(&mut s, SchedUpdate::Fired);
    assert!(sched_cmds(&mut s).is_empty());
    s.scheduler.snapshot = Some(Default::default());
    apply_update(&mut s, SchedUpdate::Fired);
    assert!(matches!(
        sched_cmds(&mut s).as_slice(),
        [SchedCmd::Load { .. }]
    ));
}

#[test]
fn a_scheduled_workspace_is_listed_without_being_selected() {
    let mut s = AppState::default();
    s.workspaces.push(workspace("mine"));
    s.selected_workspace = Some("mine".into());
    let add = || SchedUpdate::WorkspaceAdded {
        workspace: Box::new(workspace("auto")),
        default_session_id: "auto-s".into(),
    };
    apply_update(&mut s, add());
    apply_update(&mut s, add());
    assert_eq!(s.workspaces.iter().filter(|w| w.id == "auto").count(), 1);
    assert_eq!(s.selected_workspace.as_deref(), Some("mine"));
    assert_eq!(
        s.active_session.get("auto").map(String::as_str),
        Some("auto-s")
    );
}

#[test]
fn a_scheduled_session_joins_a_loaded_tab_list_only() {
    let mut s = AppState::default();
    // Not loaded yet: the list is read on open.
    apply_update(
        &mut s,
        SchedUpdate::SessionAdded(Box::new(session("s2", "w1"))),
    );
    assert!(!s.sessions.contains_key("w1"));
    s.sessions.insert("w1".into(), vec![session("s1", "w1")]);
    s.active_session.insert("w1".into(), "s1".into());
    for _ in 0..2 {
        apply_update(
            &mut s,
            SchedUpdate::SessionAdded(Box::new(session("s2", "w1"))),
        );
    }
    let ids: Vec<&str> = s.sessions["w1"].iter().map(|x| x.id.as_str()).collect();
    assert_eq!(ids, ["s1", "s2"]);
    assert_eq!(s.active_session["w1"], "s1", "the open tab stays put");
}
