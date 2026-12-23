//! The active-workspace strip and the tab badges.

use crate::ui::agent_status::AgentState;
use crate::views::dashboard::model::Entry;

/// Cards the strip shows before "Show all", unless more than this need you or
/// are running.
pub const STRIP_CAP: usize = 4;

/// The strip's own order. A plan waiting for approval needs the user here (as
/// in the needs-you queue), so it sits with "needs you", ahead of running. The
/// dashboard's order is left alone.
fn strip_rank(status: AgentState) -> u8 {
    match status {
        AgentState::NeedsYou | AgentState::Plan => 0,
        AgentState::Running => 1,
        _ => 2,
    }
}

/// How many workspaces the strip's summary reports as needing the user.
pub fn needs_you_count(entries: &[Entry]) -> usize {
    entries.iter().filter(|e| strip_rank(e.status) == 0).count()
}

/// The strip's cards: those needing you, then running, then the rest, each in
/// the order given. Collapsed, everyone who needs you or is running is shown,
/// topped up with others to the cap.
pub fn strip_entries(entries: &[Entry], expanded: bool) -> Vec<&Entry> {
    // Stable, so the incoming order holds within each rank.
    let mut ordered: Vec<&Entry> = entries.iter().collect();
    ordered.sort_by_key(|e| strip_rank(e.status));
    if !expanded {
        let urgent = ordered.iter().filter(|e| strip_rank(e.status) < 2).count();
        ordered.truncate(urgent.max(STRIP_CAP));
    }
    ordered
}

/// The tab badge for open pull requests. When the list hit the fetch limit the
/// count is a floor, not a total.
pub fn pull_request_count_label(
    rows: usize,
    unsupported: bool,
    failed: bool,
    hit_limit: bool,
) -> Option<String> {
    if unsupported || (failed && rows == 0) {
        return None;
    }
    Some(if hit_limit {
        format!("{rows}+")
    } else {
        rows.to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entries(statuses: &[AgentState]) -> Vec<Entry> {
        statuses
            .iter()
            .enumerate()
            .map(|(i, status)| Entry {
                id: format!("w{i}"),
                name: format!("ws-{i}"),
                branch: format!("b-{i}"),
                repo_id: "r1".into(),
                repo_name: "alpha".into(),
                status: *status,
                last_used: "2026-01-01T00:00:00Z".into(),
            })
            .collect()
    }

    fn statuses(list: &[&Entry]) -> Vec<AgentState> {
        list.iter().map(|e| e.status).collect()
    }

    use AgentState::{Done, Idle, NeedsYou, Plan, Running, Sleeping};

    #[test]
    fn tops_up_with_others_to_the_cap() {
        let list = entries(&[NeedsYou, Running, Done, Idle, Idle, Sleeping]);
        assert_eq!(
            statuses(&strip_entries(&list, false)),
            [NeedsYou, Running, Done, Idle]
        );
    }

    #[test]
    fn puts_plans_with_needs_you_and_cuts_none_of_the_urgent() {
        let list = entries(&[NeedsYou, NeedsYou, Running, Running, Plan, Plan, Done]);
        let shown = strip_entries(&list, false);
        assert_eq!(
            statuses(&shown),
            [NeedsYou, NeedsYou, Plan, Plan, Running, Running]
        );
        let ids: Vec<&str> = shown.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, ["w0", "w1", "w4", "w5", "w2", "w3"]);
        assert_eq!(needs_you_count(&list), 4);
        assert_eq!(statuses(&strip_entries(&list, true)).last(), Some(&Done));
    }

    #[test]
    fn shows_everything_when_expanded() {
        let list = entries(&[Idle; 5]);
        assert_eq!(strip_entries(&list, false).len(), 4);
        assert_eq!(strip_entries(&list, true).len(), 5);
    }

    #[test]
    fn counts_are_a_floor_at_the_limit_and_unknown_without_data() {
        assert_eq!(pull_request_count_label(0, true, false, false), None);
        assert_eq!(pull_request_count_label(0, false, true, false), None);
        assert_eq!(
            pull_request_count_label(49, false, false, true).as_deref(),
            Some("49+")
        );
        assert_eq!(
            pull_request_count_label(3, false, true, false).as_deref(),
            Some("3")
        );
        assert_eq!(
            pull_request_count_label(0, false, false, false).as_deref(),
            Some("0")
        );
    }
}
