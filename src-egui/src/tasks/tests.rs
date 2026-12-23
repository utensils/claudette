use super::*;
use crate::state::{LiveTurn, tests_support};
use serde_json::json;

pub(crate) use crate::chat_state::tasks::tests::{call, row};

pub(crate) fn state() -> AppState {
    let mut s = AppState::default();
    for id in ["w", "x"] {
        s.workspaces.push(tests_support::workspace(id));
        s.active_session.insert(id.into(), format!("cs-{id}"));
    }
    s.selected_workspace = Some("w".into());
    s
}

#[test]
fn each_workspace_keeps_its_tab_and_live_tasks_open_agents_once() {
    let mut s = state();
    sync_tab(&mut s);
    assert_eq!(s.right_tab, RightTab::Files);
    s.right_tab = RightTab::Changes;
    sync_tab(&mut s);
    let mut turn = LiveTurn::new("x".into());
    let c = call("1", "TaskCreate", json!({"subject": "a"}), "task 1");
    turn.segments.push(LiveSegment::Tool(c));
    s.live.insert("cs-x".into(), turn);
    s.selected_workspace = Some("x".into());
    sync_tab(&mut s);
    assert_eq!(s.right_tab, RightTab::Agents);
    s.right_tab = RightTab::Files;
    sync_tab(&mut s);
    assert_eq!(s.right_tab, RightTab::Files, "the choice stands");
    s.selected_workspace = Some("w".into());
    sync_tab(&mut s);
    assert_eq!(s.right_tab, RightTab::Changes);
}

#[test]
fn the_badge_counts_tasks_agents_and_loaded_history() {
    let mut s = state();
    let mut turn = LiveTurn::new("w".into());
    for (i, id) in ["1", "2"].iter().enumerate() {
        let c = call(
            id,
            "TaskCreate",
            json!({ "subject": id }),
            &format!("task {i}"),
        );
        turn.segments.push(LiveSegment::Tool(c));
    }
    s.live.insert("cs-w".into(), turn);
    assert_eq!(badge(&mut s, "w"), 2);
    s.agents
        .subagents
        .insert("cs-w".into(), vec![row("r", None, "running")]);
    assert_eq!(badge(&mut s, "w"), 3);
    assert!(
        s.outbox.is_empty(),
        "history loads only while the tab shows"
    );
    s.right_tab = RightTab::Agents;
    badge(&mut s, "w");
    badge(&mut s, "w");
    assert_eq!(s.outbox.len(), 1);
}
