//! The page behind a project in the sidebar: header, active workspaces, and
//! the Pull requests / Archived tabs.

mod header;
mod pulls;
mod slot;
mod strip;
mod table;
mod tabs;
#[cfg(test)]
mod tests;
mod view;

use std::collections::HashMap;
use std::time::Instant;

use claudette::model::Repository;
use egui::{Frame, Margin, ScrollArea, Ui, vec2};

use crate::project::pulls::{Filter, Query};
use crate::state::AppState;
use crate::views::Cx;
use crate::views::dashboard::model::{self, Entry};

pub(crate) use slot::{inputs_answered, inputs_over};
pub(crate) use slot::{
    issue_text, model_label, model_value, provider_of, review_models, stored_model,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Tab {
    #[default]
    Pulls,
    Archived,
}

/// UI-only state of the project page. Never persisted.
#[derive(Debug, Default)]
pub struct ProjectUi {
    repo: String,
    tab: Tab,
    strip_expanded: bool,
    filter: Filter,
    query: Query,
    show_all: bool,
    /// Horizontal scroll of the table's columns left of the pinned one.
    scroll_x: f32,
    /// Heights of table cells as last drawn, by pull request.
    heights: HashMap<u64, [f32; 5]>,
    last_frame: Option<u64>,
    /// When the pull request lists were last asked for.
    polled: Option<Instant>,
    /// What the new-commit counts were last asked about.
    changes_key: String,
    /// The arrow to hand the focus back to, on the next frame.
    refocus: Option<egui::Id>,
    /// What the lists derive to, until an input changes.
    view: Option<std::sync::Arc<view::View>>,
    /// The options panel of one row's "Review" button.
    options: Option<slot::Options>,
    /// What was last asked for, to try it again as it was.
    requests: HashMap<(String, u64), crate::backend::review::ReviewRequest>,
}

impl ProjectUi {
    #[cfg(test)]
    pub(crate) fn show_archived(&mut self, repo: &str) {
        self.open(repo);
        self.tab = Tab::Archived;
    }

    /// The Pull requests tab is off screen: its filters, search and timer
    /// go with it, and coming back fetches.
    fn leave_pulls(&mut self) {
        self.filter = Filter::default();
        self.query = Query::default();
        self.show_all = false;
        self.scroll_x = 0.0;
        self.polled = None;
        self.options = None;
    }

    /// Another project: nothing of the last one carries over.
    fn open(&mut self, repo: &str) {
        if self.repo == repo {
            return;
        }
        let requests = std::mem::take(&mut self.requests);
        *self = ProjectUi {
            repo: repo.to_owned(),
            requests,
            ..Default::default()
        };
    }
}

/// What the page needs each frame, shown or not.
pub fn tick(s: &mut AppState) {
    // Going elsewhere drops what was chosen on the page. Settings only covers
    // it: the sidebar's project stays.
    let page = &mut s.project_page;
    if !page.repo.is_empty() && s.sidebar.project.as_deref() != Some(page.repo.as_str()) {
        let requests = std::mem::take(&mut page.requests);
        *page = ProjectUi {
            requests,
            ..Default::default()
        };
    }
    slot::ask_inputs(s);
}

/// Active workspaces of one project, in dashboard order.
fn entries(s: &AppState, repo: &Repository) -> Vec<Entry> {
    let mut list = crate::views::dashboard::entries(s);
    list.retain(|e| e.repo_id == repo.id);
    model::sort_entries(&mut list);
    list
}

pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx, repo: &Repository, mounted: bool) {
    let t = cx.t;
    crate::views::dashboard::page_header(ui, s, cx, "project");
    s.project_page.open(&repo.id);
    let frame = ui.ctx().cumulative_frame_nr();
    let appeared = s.project_page.last_frame.is_none_or(|f| frame > f + 1);
    s.project_page.last_frame = Some(frame);
    if appeared {
        // Leaving the page resets what the old page forgot on unmount.
        s.project_page.polled = None;
        s.project_page.options = None;
    }
    // Only this machine's repositories can be looked up.
    let remote = !s.repos.iter().any(|r| r.id == repo.id);
    if s.project_page.tab != Tab::Pulls {
        s.project_page.leave_pulls();
    } else if !remote {
        pulls::poll(ui.ctx(), s, &repo.id);
    }
    let entries = entries(s, repo);
    crate::views::dashboard::analytics::refresh(ui, s, &entries, mounted);
    ScrollArea::vertical()
        .id_salt(("project", &repo.id))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            Frame::NONE
                .inner_margin(Margin {
                    left: 24,
                    right: 24,
                    top: 20,
                    bottom: 32,
                })
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                    header::show(ui, s, t, repo, remote, !entries.is_empty());
                    ui.add_space(24.0);
                    if entries.is_empty() {
                        crate::views::dashboard::welcome::card(ui, s, t, Some(repo), 0, &[]);
                    } else {
                        strip::show(ui, s, t, &entries);
                    }
                    if !remote {
                        crate::views::scm_view::project_lists(ui, s, t, &repo.id);
                    }
                    ui.add_space(24.0);
                    tabs::show(ui, s, cx, repo, remote);
                });
        });
    slot::options_panel(ui.ctx(), s, t);
}
