//! The visible groups, order and jump targets are built together.
use super::prefs::{GroupBy, SortBy};
use crate::{state::AppState, ui::agent_status::AgentState};
use claudette::model::{MembershipRole, Workspace, WorkspaceStatus};
use std::{
    cmp::Reverse,
    collections::{HashMap, HashSet},
};

#[derive(Default, Debug)]
pub struct Sidebar {
    pub prefs: super::prefs::Preferences,
    pub expanded: HashSet<String>,
    pub commands: HashSet<String>,
    pub project: Option<String>,
    pub active_folded: bool,
    pub menu: Option<super::menu::Section>,
    pub nav: Option<usize>,
    pub reveal: Option<String>,
    pub(super) dragging: Option<Target>,
}

#[derive(Debug, PartialEq, Eq, Clone)]
pub enum Target {
    Project(String),
    Workspace(String),
}

pub struct Group {
    pub key: String,
    pub title: String,
    pub project: bool,
    pub collapsed: bool,
    pub rows: Vec<usize>,
    /// Lead index → workers in filtered display order, including collapsed children.
    pub workers: HashMap<usize, Vec<usize>>,
    pub jump: Option<Target>,
}

impl Group {
    fn new(s: &AppState, key: String, title: String, project: bool) -> Self {
        let collapsed = s.filter.trim().is_empty()
            && if project {
                s.collapsed_repos.contains(&key)
            } else {
                s.sidebar.prefs.collapsed.contains(&key)
            };
        Self {
            key,
            title,
            project,
            collapsed,
            rows: Vec::new(),
            workers: HashMap::new(),
            jump: None,
        }
    }
}

/// Group key, then the namespace and key of its label (`SidebarGroupLabel`).
const AGENT: [(&str, &str, &str); 6] = [
    ("needs-you", "dashboard", "filter_needs_you"),
    ("running", "dashboard", "filter_running"),
    ("review", "dashboard", "filter_review"),
    ("failed", "dashboard", "filter_failed"),
    ("idle", "dashboard", "filter_idle"),
    ("archived", "sidebar", "status_archived"),
];
const PR: [(&str, &str, &str); 6] = [
    ("merged", "sidebar", "status_merged"),
    ("in-review", "sidebar", "status_in_review"),
    ("draft", "sidebar", "status_draft"),
    ("in-progress", "sidebar", "status_in_progress"),
    ("closed", "sidebar", "status_closed"),
    ("archived", "sidebar", "status_archived"),
];

fn agent(ws: &Workspace, state: AgentState) -> usize {
    if ws.status == WorkspaceStatus::Archived {
        return 5;
    }
    match state {
        AgentState::NeedsYou => 0,
        AgentState::Running => 1,
        AgentState::Plan | AgentState::Done => 2,
        AgentState::Stopped => 3,
        AgentState::Sleeping | AgentState::Idle => 4,
    }
}

fn pr(s: &AppState, w: &Workspace) -> usize {
    if w.status == WorkspaceStatus::Archived {
        return 5;
    }
    let Some(pr) = s.pr.get(&w.id) else { return 3 };
    match pr.state.as_deref() {
        Some("merged") => 0,
        Some("closed") => 4,
        Some("draft") => 2,
        Some(_) if pr.draft => 2,
        Some(_) => 1,
        None => 3,
    }
}

/// SCM auto-order until the user drags a row in that project.
fn priority(s: &AppState, w: &Workspace) -> u8 {
    let Some(pr) = s.pr.get(&w.id) else { return 5 };
    match pr.state.as_deref() {
        Some("open") if !pr.draft => match pr.ci_status.as_deref() {
            Some("success") => 0,
            Some("pending") => 1,
            Some("failure") => 2,
            _ => 3,
        },
        Some("draft" | "open") => 4,
        Some("merged") => 6,
        Some("closed") => 7,
        _ => 5,
    }
}

fn urgency(status: AgentState) -> u8 {
    match status {
        AgentState::Plan | AgentState::NeedsYou => 0,
        AgentState::Running => 1,
        AgentState::Stopped => 3,
        _ => 2,
    }
}

pub(super) fn base_matches(branch: &str, base: &str) -> bool {
    let reference = base
        .strip_prefix("refs/remotes/")
        .or_else(|| base.strip_prefix("refs/heads/"))
        .unwrap_or(base);
    !base.is_empty()
        && (branch == reference
            || reference
                .split_once('/')
                .is_some_and(|(remote, name)| !remote.is_empty() && branch == name))
}

fn last_used<'a>(s: &'a AppState, w: &'a Workspace) -> &'a str {
    s.last_messages
        .get(&w.id)
        .map(|m| m.created_at.as_str())
        .unwrap_or(&w.created_at)
}

pub(super) fn base<'a>(s: &'a AppState, r: &'a claudette::model::Repository) -> &'a str {
    s.base_branches
        .get(&r.id)
        .filter(|b| !b.is_empty())
        .or(r.base_branch.as_ref())
        .map_or("", String::as_str)
}

pub(super) fn matches_filters(s: &AppState, ws: &Workspace, base: &str, filter: &str) -> bool {
    let prefs = &s.sidebar.prefs;
    (prefs.archived || ws.status == WorkspaceStatus::Active)
        && !(prefs.hide_base && base_matches(&ws.branch_name, base))
        && (filter.is_empty()
            || crate::fuzzy::score(filter, &ws.name).is_some()
            || crate::fuzzy::score(filter, &ws.branch_name).is_some())
}

fn sort_rows(s: &AppState, rows: &mut [usize]) {
    let w = |i: &usize| &s.workspaces[*i];
    match s.sidebar.prefs.sort {
        SortBy::Manual => {}
        SortBy::Activity => rows.sort_by_cached_key(|i| {
            (
                agent(w(i), s.workspace_state(w(i))),
                Reverse(last_used(s, w(i))),
            )
        }),
        SortBy::Name => {
            rows.sort_by(|a, b| crate::ui::blocks::table_data::natural_cmp(&w(a).name, &w(b).name))
        }
        SortBy::Recent => rows.sort_by_key(|i| Reverse(last_used(s, w(i)))),
    }
}

fn group_factories(s: &AppState, group: &mut Group) {
    let rows = &mut group.rows;
    if s.factory.members.is_empty() {
        return;
    }
    let ids: Vec<_> = rows.iter().map(|&i| s.workspaces[i].id.clone()).collect();
    let order = crate::views::factory::sidebar::group_order(&ids, &s.factory);
    rows.sort_by_key(|&i| {
        order
            .get(&s.workspaces[i].id)
            .copied()
            .unwrap_or(usize::MAX)
    });
    for &i in rows.iter() {
        if let Some(m) = s.factory.member(&s.workspaces[i].id)
            && m.role == MembershipRole::Worker
            && let Some(&lead) = order.get(&m.lead_workspace_id)
        {
            group.workers.entry(rows[lead]).or_default().push(i);
        }
    }
    rows.retain(|&i| {
        let id = &s.workspaces[i].id;
        !s.factory.member(id).is_some_and(|m| {
            m.role == MembershipRole::Worker
                && order.contains_key(&m.lead_workspace_id)
                && !s.sidebar.expanded.contains(&m.factory_id)
        })
    });
}

/// Assign a factory to its most urgent visible member. A filtered-out
/// lead leaves ordinary worker rows in their own buckets.
fn buckets(s: &AppState, mut rows: Vec<usize>, by_pr: bool) -> Vec<Group> {
    let (prefix, labels) = if by_pr {
        ("status", PR)
    } else {
        ("agent", AGENT)
    };
    let mut groups: Vec<_> = labels
        .iter()
        .map(|&(key, ns, label)| {
            let title = crate::i18n::t(ns, label).to_string();
            Group::new(s, format!("{prefix}:{key}"), title, false)
        })
        .collect();
    if by_pr {
        rows.sort_unstable();
    }
    let mut ranks = HashMap::new();
    let mut leads = HashSet::new();
    let mut own = Vec::with_capacity(rows.len());
    for &i in &rows {
        let w = &s.workspaces[i];
        let state = s.workspace_state(w);
        let rank = if by_pr {
            (urgency(state), pr(s, w))
        } else {
            (0, agent(w, state))
        };
        own.push(rank.1);
        if let Some(m) = s.factory.member(&w.id) {
            if m.role == MembershipRole::Lead {
                leads.insert(&m.factory_id);
            }
            let best = ranks.entry(&m.factory_id).or_insert(rank);
            *best = (*best).min(rank);
        }
    }
    for (i, own) in rows.into_iter().zip(own) {
        let target = s
            .factory
            .member(&s.workspaces[i].id)
            .filter(|m| leads.contains(&m.factory_id))
            .map_or(own, |m| ranks[&m.factory_id].1);
        groups[target].rows.push(i);
    }
    groups.retain(|g| !g.rows.is_empty());
    groups
}

pub fn groups(s: &AppState) -> Vec<Group> {
    let prefs = &s.sidebar.prefs;
    let filter = s.filter.trim();
    let mut projects: Vec<_> = s.repos.iter().filter(|r| prefs.includes(&r.id)).collect();
    projects.sort_by_key(|r| r.sort_order);
    let mut all = Vec::new();
    let mut groups = Vec::new();
    for r in projects {
        let base = base(s, r);
        let mut rows: Vec<_> = s
            .workspaces
            .iter()
            .enumerate()
            .filter(|(_, w)| {
                w.repository_id == r.id
                    && !(prefs.hide_sleeping && w.sleeping)
                    && matches_filters(s, w, base, filter)
            })
            .map(|(i, _)| i)
            .collect();
        if rows.is_empty() && !filter.is_empty() {
            continue;
        }
        let manual = s
            .settings
            .get(&crate::backend::repo_ops::order_key(&r.id))
            .is_some_and(|v| v == "manual");
        let rank = |w: &Workspace| {
            if manual {
                w.sort_order
            } else {
                priority(s, w) as i32
            }
        };
        rows.sort_by_key(|&i| {
            let w = &s.workspaces[i];
            (rank(w), &w.created_at, &w.id)
        });
        if prefs.group == GroupBy::Project {
            let mut group = Group::new(s, r.id.clone(), r.name.clone(), true);
            group.rows = rows;
            groups.push(group);
        } else {
            all.extend(rows);
        }
    }
    match prefs.group {
        GroupBy::Agent | GroupBy::Pr => groups = buckets(s, all, prefs.group == GroupBy::Pr),
        GroupBy::None if !all.is_empty() => {
            let mut g = Group::new(s, "all".into(), String::new(), false);
            g.rows = all;
            groups.push(g);
        }
        _ => {}
    }
    for group in &mut groups {
        sort_rows(s, &mut group.rows);
        group_factories(s, group);
        if group.project {
            // The shortcut prefers the first active workspace in store
            // order, even when the project itself is collapsed.
            let target = group
                .rows
                .iter()
                .filter(|&&i| s.workspaces[i].status == WorkspaceStatus::Active)
                .min();
            group.jump = Some(target.map_or_else(
                || Target::Project(group.key.clone()),
                |&i| Target::Workspace(s.workspaces[i].id.clone()),
            ));
        }
    }
    groups
}

pub fn jump(s: &AppState, index: usize) -> Option<Target> {
    let tree = groups(s);
    if s.sidebar.prefs.group == GroupBy::Project {
        return tree.get(index)?.jump.clone();
    }
    tree.iter()
        .filter(|g| !g.collapsed)
        .flat_map(|g| g.rows.iter())
        .nth(index)
        .map(|&i| Target::Workspace(s.workspaces[i].id.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::{PrSummary, factory::Member};
    use crate::state::tests_support::{repository, workspace};

    fn sample() -> AppState {
        AppState {
            repos: vec![repository("r"), repository("empty")],
            workspaces: vec![workspace("w10"), workspace("w2"), workspace("w3")],
            ..Default::default()
        }
    }
    fn visible_ids(s: &AppState) -> Vec<&str> {
        groups(s)
            .into_iter()
            .filter(|g| !g.collapsed)
            .flat_map(|g| g.rows)
            .map(|i| s.workspaces[i].id.as_str())
            .collect()
    }
    fn pull_request(status: &str, ci: &str) -> PrSummary {
        PrSummary {
            state: Some(status.into()),
            ci_status: Some(ci.into()),
            number: Some(34),
            ..Default::default()
        }
    }
    #[test]
    fn jumps_follow_grouping_filters_and_hidden_rows() {
        let mut s = sample();
        assert_eq!(jump(&s, 0), Some(Target::Workspace("w10".into())));
        assert_eq!(jump(&s, 1), Some(Target::Project("empty".into())));
        s.sidebar.prefs.sort = SortBy::Name;
        s.sidebar.prefs.group = GroupBy::None;
        assert_eq!(visible_ids(&s), ["w2", "w3", "w10"]);
        assert_eq!(jump(&s, 1), Some(Target::Workspace("w3".into())));
        s.workspaces[2].sleeping = true;
        s.sidebar.prefs.hide_sleeping = true;
        s.workspaces[0].status = WorkspaceStatus::Archived;
        assert_eq!(visible_ids(&s), ["w2"]);
        s.sidebar.prefs.archived = true;
        s.sidebar.prefs.group = GroupBy::Agent;
        s.sidebar.prefs.collapsed.insert("agent:idle".into());
        assert_eq!(jump(&s, 0), Some(Target::Workspace("w10".into())));
        assert!(jump(&s, 1).is_none());
        s.sidebar.prefs.group = GroupBy::Project;
        s.repos[0].base_branch = Some("refs/remotes/origin/main".into());
        s.sidebar.prefs.hide_base = true;
        assert_eq!(jump(&s, 0), Some(Target::Project("r".into())));
        assert!(visible_ids(&s).is_empty());
        s.workspaces[1].branch_name = "feature/main".into();
        assert_eq!(visible_ids(&s), ["w2"]);
        s.sidebar.prefs.projects.insert("empty".into());
        assert_eq!(jump(&s, 0), Some(Target::Project("empty".into())));
    }

    #[test]
    fn manual_overrides_scm_and_changed_sort_is_reversible() {
        let mut s = sample();
        s.pr.insert("w2".into(), pull_request("open", "success"));
        s.pr.insert("w10".into(), pull_request("open", "failure"));
        s.pr.insert("w3".into(), pull_request("merged", "success"));
        assert_eq!(visible_ids(&s), ["w2", "w10", "w3"]);
        s.settings
            .insert("workspace_order_mode:r".into(), "manual".into());
        s.workspaces[2].sort_order = -1;
        assert_eq!(visible_ids(&s), ["w3", "w10", "w2"]);
        s.workspaces[1].created_at = "2026-01-01".into();
        s.workspaces[0].created_at = "2026-01-02".into();
        s.sidebar.prefs.sort = SortBy::Recent;
        assert_eq!(visible_ids(&s), ["w10", "w2", "w3"]);
        s.unseen_done.insert("w3".into());
        s.sidebar.prefs.sort = SortBy::Activity;
        assert_eq!(visible_ids(&s), ["w3", "w10", "w2"]);
        s.sidebar.prefs.group = GroupBy::Pr;
        let tree = groups(&s);
        assert_eq!(tree[0].key, "status:merged");
        assert_eq!(tree[1].key, "status:in-review");
        s.sidebar.prefs.collapsed.insert(tree[0].key.clone());
        assert_eq!(jump(&s, 0), Some(Target::Workspace("w10".into())));
    }

    #[test]
    fn workers_stay_with_the_lead_and_only_take_visible_shortcuts() {
        let mut s = sample();
        for (id, role) in [
            ("w10", MembershipRole::Worker),
            ("w2", MembershipRole::Lead),
        ] {
            s.factory.members.insert(
                id.into(),
                Member {
                    factory_id: "f".into(),
                    factory_name: "Test".into(),
                    status: claudette::model::FactoryStatus::Active,
                    role,
                    lead_workspace_id: "w2".into(),
                    task_id: None,
                    task_title: None,
                    order: None,
                    stage: None,
                    running: 0,
                    awaiting: 0,
                },
            );
        }
        assert_eq!(jump(&s, 0), Some(Target::Workspace("w2".into())));
        s.sidebar.prefs.group = GroupBy::Agent;
        s.unseen_done.insert("w10".into());
        assert_eq!(groups(&s)[0].key, "agent:review");
        assert_eq!(visible_ids(&s), ["w2", "w3"]);
        s.sidebar.expanded.insert("f".into());
        assert_eq!(visible_ids(&s), ["w2", "w10", "w3"]);
        assert_eq!(jump(&s, 1), Some(Target::Workspace("w10".into())));
        s.sidebar.prefs.group = GroupBy::Pr;
        s.pr.insert("w10".into(), pull_request("draft", "pending"));
        assert_eq!(groups(&s)[0].key, "status:draft");
        assert_eq!(visible_ids(&s), ["w2", "w10", "w3"]);
    }
}
