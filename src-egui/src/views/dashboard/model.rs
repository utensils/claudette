//! Pure helpers behind the dashboard: status
//! buckets, search, status filters and grouping. No egui, no store.

use std::collections::{HashMap, HashSet};

use crate::ui::agent_status::AgentState;

/// Status filter chips, left to right. `Review` = done + plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum StatusFilter {
    #[default]
    All,
    Running,
    NeedsYou,
    Review,
    Failed,
    Idle,
    Sleeping,
}

pub const STATUS_FILTERS: [StatusFilter; 7] = [
    StatusFilter::All,
    StatusFilter::Running,
    StatusFilter::NeedsYou,
    StatusFilter::Review,
    StatusFilter::Failed,
    StatusFilter::Idle,
    StatusFilter::Sleeping,
];

impl StatusFilter {
    pub fn label(self) -> &'static str {
        crate::i18n::t(
            "dashboard",
            match self {
                Self::All => "filter_all",
                Self::Running => "filter_running",
                Self::NeedsYou => "filter_needs_you",
                Self::Review => "filter_review",
                Self::Failed => "filter_failed",
                Self::Idle => "filter_idle",
                Self::Sleeping => "filter_sleeping",
            },
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GroupBy {
    #[default]
    Project,
    Status,
    None,
}

impl GroupBy {
    fn key(self) -> &'static str {
        match self {
            Self::Project => "project",
            Self::Status => "status",
            Self::None => "none",
        }
    }
}

/// Card and group order: whoever needs you first, idle last.
pub const STATUS_ORDER: [AgentState; 7] = [
    AgentState::NeedsYou,
    AgentState::Running,
    AgentState::Plan,
    AgentState::Done,
    AgentState::Stopped,
    AgentState::Idle,
    AgentState::Sleeping,
];

fn status_rank(s: AgentState) -> usize {
    STATUS_ORDER
        .iter()
        .position(|x| *x == s)
        .unwrap_or(usize::MAX)
}

/// Which chip a card's glyph state counts under.
pub fn status_bucket(state: AgentState) -> StatusFilter {
    match state {
        AgentState::NeedsYou => StatusFilter::NeedsYou,
        AgentState::Plan | AgentState::Done => StatusFilter::Review,
        AgentState::Running => StatusFilter::Running,
        AgentState::Stopped => StatusFilter::Failed,
        AgentState::Idle => StatusFilter::Idle,
        AgentState::Sleeping => StatusFilter::Sleeping,
    }
}

/// The dashboard's UI-only state. Never persisted.
#[derive(Debug, Clone, Default)]
pub struct DashboardUi {
    pub(crate) analytics: super::analytics::Analytics,
    pub query: String,
    pub filter: StatusFilter,
    pub group_by: GroupBy,
    /// `"<groupBy>:<groupKey>"` keys the user toggled.
    pub toggled: HashSet<String>,
}

impl DashboardUi {
    pub fn group_key(&self, group: &str) -> String {
        format!("{}:{group}", self.group_by.key())
    }

    /// The Sleeping status group starts folded.
    pub fn is_open(&self, group: &str) -> bool {
        let toggled = self.toggled.contains(&self.group_key(group));
        let folded_by_default = self.group_by == GroupBy::Status && group == "sleeping";
        if folded_by_default { toggled } else { !toggled }
    }

    pub fn toggle(&mut self, group: &str) {
        let k = self.group_key(group);
        if !self.toggled.remove(&k) {
            self.toggled.insert(k);
        }
    }

    pub fn is_filtered(&self) -> bool {
        !self.query.trim().is_empty() || self.filter != StatusFilter::All
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub branch: String,
    pub repo_id: String,
    pub repo_name: String,
    pub status: AgentState,
    /// Last activity timestamp, for ordering inside a group.
    pub last_used: String,
}

pub fn matches_query(e: &Entry, query: &str) -> bool {
    let q = query.trim().to_lowercase();
    q.is_empty()
        || e.name.to_lowercase().contains(&q)
        || e.branch.to_lowercase().contains(&q)
        || e.repo_name.to_lowercase().contains(&q)
}

/// Chip counts over the search results (before the status filter).
pub fn filter_counts(entries: &[Entry], query: &str) -> HashMap<StatusFilter, usize> {
    let mut counts: HashMap<StatusFilter, usize> = STATUS_FILTERS.iter().map(|f| (*f, 0)).collect();
    for e in entries.iter().filter(|e| matches_query(e, query)) {
        *counts.entry(StatusFilter::All).or_default() += 1;
        *counts.entry(status_bucket(e.status)).or_default() += 1;
    }
    counts
}

pub fn filter_entries(entries: &[Entry], query: &str, filter: StatusFilter) -> Vec<Entry> {
    entries
        .iter()
        .filter(|e| {
            matches_query(e, query)
                && (filter == StatusFilter::All || status_bucket(e.status) == filter)
        })
        .cloned()
        .collect()
}

/// Attention first, then running, then the rest; newest first within.
pub fn sort_entries(entries: &mut [Entry]) {
    entries.sort_by(|a, b| {
        status_rank(a.status)
            .cmp(&status_rank(b.status))
            .then_with(|| b.last_used.cmp(&a.last_used))
    });
}

#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    /// Repo id, status key, or "all".
    pub key: String,
    /// Repo name, status key, or "" for the untitled group.
    pub title: String,
    pub entries: Vec<Entry>,
    /// Per-status counts in STATUS_ORDER, zeros dropped.
    pub summary: Vec<(AgentState, usize)>,
}

pub fn status_key(s: AgentState) -> &'static str {
    match s {
        AgentState::NeedsYou => "needs-you",
        AgentState::Running => "running",
        AgentState::Plan => "plan",
        AgentState::Done => "done",
        AgentState::Stopped => "stopped",
        AgentState::Idle => "idle",
        AgentState::Sleeping => "sleeping",
    }
}

fn summarize(entries: &[Entry]) -> Vec<(AgentState, usize)> {
    STATUS_ORDER
        .iter()
        .map(|s| (*s, entries.iter().filter(|e| e.status == *s).count()))
        .filter(|(_, n)| *n > 0)
        .collect()
}

/// Project groups follow the sidebar's repo order, status groups follow
/// STATUS_ORDER, `None` is one untitled group.
pub fn group_entries(entries: &[Entry], group_by: GroupBy, repo_order: &[String]) -> Vec<Group> {
    if group_by == GroupBy::None {
        if entries.is_empty() {
            return Vec::new();
        }
        let mut sorted = entries.to_vec();
        sort_entries(&mut sorted);
        let summary = summarize(&sorted);
        return vec![Group {
            key: "all".into(),
            title: String::new(),
            entries: sorted,
            summary,
        }];
    }
    let mut buckets: Vec<(String, Vec<Entry>)> = Vec::new();
    for e in entries {
        let key = match group_by {
            GroupBy::Project => e.repo_id.clone(),
            _ => status_key(e.status).to_string(),
        };
        match buckets.iter_mut().find(|(k, _)| *k == key) {
            Some((_, list)) => list.push(e.clone()),
            None => buckets.push((key, vec![e.clone()])),
        }
    }
    let rank = |key: &str| -> usize {
        match group_by {
            GroupBy::Project => repo_order.iter().position(|r| r == key),
            _ => STATUS_ORDER.iter().position(|s| status_key(*s) == key),
        }
        .unwrap_or(usize::MAX)
    };
    buckets.sort_by(|(a, _), (b, _)| rank(a).cmp(&rank(b)).then_with(|| a.cmp(b)));
    buckets
        .into_iter()
        .map(|(key, mut list)| {
            sort_entries(&mut list);
            let title = match group_by {
                GroupBy::Project => list[0].repo_name.clone(),
                _ => key.clone(),
            };
            let summary = summarize(&list);
            Group {
                key,
                title,
                entries: list,
                summary,
            }
        })
        .collect()
}

/// Whole days since the least recently used entry.
pub fn oldest_age_days(entries: &[Entry], now: chrono::DateTime<chrono::Utc>) -> Option<i64> {
    entries
        .iter()
        .filter_map(|e| crate::format::parse_timestamp(&e.last_used))
        .min()
        .map(|oldest| (now - oldest).num_days().max(0))
}

/// The header's live counts, from the same buckets as the chips.
pub fn live_counts(entries: &[Entry]) -> (usize, usize) {
    let c = filter_counts(entries, "");
    (c[&StatusFilter::Running], c[&StatusFilter::NeedsYou])
}

/// `live_line` / `live_line_running_only`.
pub fn live_line(running: usize, need_you: usize) -> String {
    use crate::i18n::{t, tf};
    let running = if running == 0 {
        t("dashboard", "live_none_running").to_owned()
    } else {
        tf("dashboard", "live_running", &[("count", &running)])
    };
    if need_you == 0 {
        tf(
            "dashboard",
            "live_line_running_only",
            &[("running", &running)],
        )
    } else {
        let need = tf("dashboard", "live_need_you", &[("count", &need_you)]);
        tf(
            "dashboard",
            "live_line",
            &[("running", &running), ("needYou", &need)],
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(id: &str, repo: &str, status: AgentState, last: &str) -> Entry {
        Entry {
            id: id.into(),
            name: format!("ws-{id}"),
            branch: format!("br/{id}"),
            repo_id: repo.into(),
            repo_name: format!("Repo {repo}"),
            status,
            last_used: last.into(),
        }
    }

    #[test]
    fn default_range_is_thirty_days() {
        assert_eq!(
            crate::state::AppState::default().metrics_range,
            claudette::metrics::MetricsRange::ThirtyDays
        );
    }

    #[test]
    fn chip_counts_follow_buckets_and_search() {
        let list = vec![
            e("a", "r1", AgentState::Running, "1"),
            e("b", "r1", AgentState::Done, "2"),
            e("c", "r2", AgentState::Plan, "3"),
            e("d", "r2", AgentState::Stopped, "4"),
            e("f", "r2", AgentState::Idle, "5"),
            e("g", "r2", AgentState::Sleeping, "6"),
        ];
        let c = filter_counts(&list, "");
        assert_eq!(c[&StatusFilter::All], 6);
        assert_eq!(c[&StatusFilter::Running], 1);
        assert_eq!(c[&StatusFilter::Review], 2);
        assert_eq!(c[&StatusFilter::Failed], 1);
        assert_eq!(c[&StatusFilter::Idle], 1);
        assert_eq!(c[&StatusFilter::Sleeping], 1);
        assert_eq!(c[&StatusFilter::NeedsYou], 0);
        // Search narrows every chip; it matches name, branch or project.
        let c = filter_counts(&list, "  REPO R1 ");
        assert_eq!(c[&StatusFilter::All], 2);
        assert_eq!(c[&StatusFilter::Review], 1);
        assert_eq!(filter_entries(&list, "br/c", StatusFilter::All).len(), 1);
        assert_eq!(filter_entries(&list, "", StatusFilter::Review).len(), 2);
    }

    #[test]
    fn groups_by_project_in_repo_order_and_sorts_cards() {
        let list = vec![
            e("a", "r1", AgentState::Idle, "2024-01-02"),
            e("b", "r2", AgentState::Idle, "2024-01-01"),
            e("c", "r1", AgentState::Running, "2024-01-01"),
            e("d", "r1", AgentState::Idle, "2024-01-03"),
        ];
        let order = vec!["r2".to_string(), "r1".to_string()];
        let g = group_entries(&list, GroupBy::Project, &order);
        assert_eq!(g.len(), 2);
        assert_eq!(g[0].key, "r2");
        assert_eq!(g[1].title, "Repo r1");
        let ids: Vec<_> = g[1].entries.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, ["c", "d", "a"]);
        assert_eq!(
            g[1].summary,
            vec![(AgentState::Running, 1), (AgentState::Idle, 2)]
        );
        let s = group_entries(&list, GroupBy::Status, &order);
        assert_eq!(s[0].key, "running");
        assert_eq!(group_entries(&list, GroupBy::None, &order).len(), 1);
        assert!(group_entries(&[], GroupBy::None, &order).is_empty());
    }

    #[test]
    fn sleeping_status_group_starts_folded() {
        let mut ui = DashboardUi {
            group_by: GroupBy::Status,
            ..Default::default()
        };
        assert!(!ui.is_open("sleeping"));
        assert!(ui.is_open("idle"));
        ui.toggle("sleeping");
        ui.toggle("idle");
        assert!(ui.is_open("sleeping"));
        assert!(!ui.is_open("idle"));
        ui.group_by = GroupBy::Project;
        assert!(ui.is_open("sleeping"));
    }

    #[test]
    fn oldest_age_ignores_unreadable_stamps() {
        let list = [
            e("a", "r", AgentState::Sleeping, "2026-01-01T00:00:00Z"),
            e("b", "r", AgentState::Sleeping, "2026-01-04T12:00:00Z"),
            e("c", "r", AgentState::Sleeping, "soon"),
        ];
        let now = crate::format::parse_timestamp("2026-01-05T00:00:00Z").unwrap();
        assert_eq!(oldest_age_days(&list, now), Some(4));
        assert_eq!(oldest_age_days(&list[2..], now), None);
    }

    #[test]
    fn live_line_matches_its_copy() {
        assert_eq!(live_line(0, 0), "No agents running.");
        assert_eq!(live_line(1, 0), "1 agent running.");
        assert_eq!(live_line(3, 1), "3 agents running, 1 needs you.");
        assert_eq!(live_line(0, 2), "No agents running, 2 need you.");
    }
}
