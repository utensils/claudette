//! Sidebar fields of the persisted view state. Always merge into
//! the live v1 object so layout changes made by other panes survive.
use crate::state::AppState;
use serde_json::{Value, json};
use std::collections::BTreeSet;

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum GroupBy {
    None,
    Agent,
    Pr,
    #[default]
    Project,
}

impl GroupBy {
    pub const CHOICES: [(Self, &'static str); 4] = [
        (Self::None, "view_group_none"),
        (Self::Agent, "view_group_agent"),
        (Self::Pr, "view_group_pr"),
        (Self::Project, "view_group_project"),
    ];
    fn key(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Agent => "agent",
            Self::Pr => "pr",
            Self::Project => "project",
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum SortBy {
    Activity,
    Recent,
    Name,
    #[default]
    Manual,
}

impl SortBy {
    pub const CHOICES: [Self; 4] = [Self::Activity, Self::Recent, Self::Name, Self::Manual];
    fn key(self) -> &'static str {
        match self {
            Self::Activity => "activity",
            Self::Recent => "recent",
            Self::Name => "name",
            Self::Manual => "manual",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Activity => crate::i18n::t("sidebar", "view_sort_activity"),
            Self::Recent => crate::i18n::t("sidebar", "view_sort_recent"),
            Self::Name => crate::i18n::t("sidebar", "view_sort_name"),
            Self::Manual => crate::i18n::t("sidebar", "view_sort_manual"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preferences {
    pub group: GroupBy,
    pub sort: SortBy,
    /// An empty set is the "all" sentinel.
    pub projects: BTreeSet<String>,
    pub archived: bool,
    pub hide_sleeping: bool,
    pub hide_base: bool,
    pub branch: bool,
    pub pr: bool,
    pub turns: bool,
    pub collapsed: BTreeSet<String>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            group: GroupBy::Project,
            sort: SortBy::Manual,
            projects: BTreeSet::new(),
            archived: false,
            hide_sleeping: false,
            hide_base: false,
            branch: true,
            pr: true,
            turns: false,
            collapsed: BTreeSet::new(),
        }
    }
}

impl Preferences {
    pub fn includes(&self, repo: &str) -> bool {
        self.projects.is_empty() || self.projects.contains(repo)
    }
    pub fn toggle(&mut self, id: &str, all: &[claudette::model::Repository]) {
        if !self.projects.remove(id) {
            self.projects.insert(id.to_string());
        }
        if all.iter().all(|r| self.projects.contains(&r.id)) {
            self.projects.clear();
        }
    }
    pub fn count(&self) -> usize {
        [
            !self.projects.is_empty(),
            self.archived,
            self.hide_sleeping,
            self.hide_base,
        ]
        .into_iter()
        .filter(|f| *f)
        .count()
    }

    pub fn restore(s: &AppState) -> Self {
        let legacy = || s.settings.get("view:sidebar_group_by").map(String::as_str);
        let layout = crate::view_state::layout(s).unwrap_or(Value::Null);
        let group = layout["sidebarGroupBy"].as_str().or_else(legacy);
        let sort = layout["sidebarSortBy"].as_str();
        let mut projects = BTreeSet::new();
        // Pre-0.30 installs may still have one project id.
        match &layout["sidebarRepoFilter"] {
            Value::String(id) if !id.is_empty() && id != "all" => {
                projects.insert(id.clone());
            }
            Value::Array(ids) => projects.extend(
                ids.iter()
                    .filter_map(Value::as_str)
                    .filter(|id| !id.is_empty())
                    .map(str::to_owned),
            ),
            _ => {}
        }
        projects.retain(|id| s.repos.iter().any(|repo| &repo.id == id));
        let collapsed = layout["statusGroupCollapsed"]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(_, v)| v.as_bool() == Some(true))
            .map(|(k, _)| k.clone())
            .collect();
        Self {
            group: GroupBy::CHOICES
                .into_iter()
                .map(|(g, _)| g)
                .find(|g| Some(g.key()) == group)
                .unwrap_or_default(),
            sort: SortBy::CHOICES
                .into_iter()
                .find(|v| Some(v.key()) == sort)
                .unwrap_or_default(),
            projects,
            archived: layout["sidebarShowArchived"].as_bool().unwrap_or_else(|| {
                s.settings
                    .get("view:sidebar_show_archived")
                    .is_some_and(|v| v == "true")
            }),
            hide_sleeping: layout["sidebarHideSleeping"].as_bool().unwrap_or(false),
            hide_base: layout["sidebarHideBaseBranch"].as_bool().unwrap_or(false),
            branch: layout["sidebarShowBranch"].as_bool().unwrap_or(true),
            pr: layout["sidebarShowPrTag"].as_bool().unwrap_or(true),
            turns: layout["sidebarShowTurnCount"].as_bool().unwrap_or(false),
            collapsed,
        }
    }
}

fn flags<'a>(ids: impl Iterator<Item = &'a String>) -> Value {
    Value::Object(ids.map(|key| (key.clone(), Value::Bool(true))).collect())
}

pub fn save(s: &mut AppState) {
    let Some(mut v) = crate::view_state::layout(s) else {
        return;
    };
    let prefs = &s.sidebar.prefs;
    v["sidebarGroupBy"] = json!(prefs.group.key());
    v["sidebarSortBy"] = json!(prefs.sort.key());
    v["sidebarRepoFilter"] = if prefs.projects.is_empty() {
        json!("all")
    } else {
        json!(prefs.projects)
    };
    v["sidebarShowArchived"] = json!(prefs.archived);
    v["sidebarHideSleeping"] = json!(prefs.hide_sleeping);
    v["sidebarHideBaseBranch"] = json!(prefs.hide_base);
    v["sidebarShowBranch"] = json!(prefs.branch);
    v["sidebarShowPrTag"] = json!(prefs.pr);
    v["sidebarShowTurnCount"] = json!(prefs.turns);
    v["statusGroupCollapsed"] = flags(prefs.collapsed.iter());
    v["repoCollapsed"] = flags(s.collapsed_repos.iter());
    let raw = v.to_string();
    if s.settings.get("view:state") != Some(&raw) {
        s.set_setting("view:state", raw);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::tests_support::repository;

    #[test]
    fn removed_projects_cannot_leave_the_sidebar_empty_on_restore() {
        let mut s = AppState {
            repos: vec![repository("current")],
            ..Default::default()
        };
        s.settings.insert(
            "view:state".into(),
            json!({"version":1,"sidebarRepoFilter":["gone"]}).to_string(),
        );
        let p = Preferences::restore(&s);
        assert_eq!(p.count(), 0);
        assert!(p.includes("current"));
    }

    #[test]
    fn project_filter_toggles_and_merges_with_other_layout_state() {
        let mut s = AppState {
            repos: vec![repository("alpha"), repository("beta")],
            ..Default::default()
        };
        s.settings.insert("view:state".into(),json!({"version":1,"sidebarRepoFilter":"alpha","other":{"sub":[1]},"sidebarGroupBy":"agent","sidebarShowPrTag":false,"sidebarSortBy":"recent"}).to_string());
        s.apply_view_state();
        let p = &mut s.sidebar.prefs;
        assert_eq!(
            (p.group, p.sort, p.pr),
            (GroupBy::Agent, SortBy::Recent, false)
        );
        assert!(p.includes("alpha") && !p.includes("beta"));
        p.toggle("beta", &s.repos);
        assert!(p.projects.is_empty());
        p.toggle("beta", &s.repos);
        p.hide_base = true;
        p.collapsed.insert("agent:idle".into());
        assert_eq!(p.count(), 2);
        s.collapsed_repos.insert("beta".into());
        save(&mut s);
        let v = crate::view_state::layout(&s).unwrap();
        assert_eq!(v["sidebarRepoFilter"], json!(["beta"]));
        assert_eq!(v["other"]["sub"], json!([1]));
        assert_eq!(v["repoCollapsed"]["beta"], true);
        assert_eq!(Preferences::restore(&s), s.sidebar.prefs);
        s.settings
            .insert("view:state".into(), r#"{"version":7}"#.into());
        save(&mut s);
        assert_eq!(s.settings["view:state"], r#"{"version":7}"#);
    }
}
