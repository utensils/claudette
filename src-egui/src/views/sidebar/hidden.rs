//! Show what a filter hid and provide a way back to those rows.
use super::{model, prefs};
use crate::{
    i18n::{t as tr, tf},
    state::{Action, AppState},
    theme::{
        ThemeTokens,
        fonts::{Weight, sans},
    },
    ui::{icons, primitives::truncated},
};
use claudette::model::WorkspaceStatus;
use egui::{CursorIcon, Rect, Sense, Stroke, Ui, Vec2, pos2, vec2};

fn sleeping(s: &AppState, project: Option<&str>) -> usize {
    if !s.sidebar.prefs.hide_sleeping {
        return 0;
    }
    s.workspaces
        .iter()
        .filter(|w| {
            w.sleeping
                && project.is_none_or(|id| id == w.repository_id)
                && s.sidebar.prefs.includes(&w.repository_id)
                && s.repo(&w.repository_id).is_some_and(|r| {
                    model::matches_filters(s, w, model::base(s, r), s.filter.trim())
                })
        })
        .count()
}

pub(super) fn line(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, project: Option<&str>) {
    let count = sleeping(s, project);
    if count == 0 {
        return;
    }
    let label = tf("sidebar", "sleeping_hidden_count", &[("count", &count)]);
    let show = tr("sidebar", "filter_show_sleeping");
    let width = ui.available_width();
    let action = truncated(
        ui,
        show,
        sans(12., Weight::Medium),
        t.c.text_primary,
        width - 32.,
    );
    let stack = width - action.size().x < 160.;
    ui.add_space(4.);
    let (r, resp) =
        ui.allocate_exact_size(vec2(width, if stack { 52. } else { 30. }), Sense::click());
    let p = ui.painter();
    p.hline(
        r.shrink(16.).x_range(),
        r.top(),
        Stroke::new(1., t.c.divider),
    );
    let pad = if stack { 16. } else { 24. };
    let y = r.top() + 17.;
    icons::paint(
        p,
        Rect::from_center_size(pos2(r.left() + pad + 7., y), Vec2::splat(14.)),
        "sleep",
        t.c.text_dim,
    );
    let remaining = width - pad * 2. - 22. - if stack { 0. } else { action.size().x + 8. };
    let g = truncated(
        ui,
        &label,
        sans(12., Weight::Regular),
        t.c.text_muted,
        remaining,
    );
    p.galley(
        pos2(r.left() + pad + 22., y - g.size().y * 0.5),
        g,
        t.c.text_muted,
    );
    let x = if stack {
        r.left() + 16.
    } else {
        r.right() - pad - action.size().x
    };
    let y = if stack { y + 20. } else { y };
    let button = Rect::from_min_size(pos2(x, y - action.size().y * 0.5), action.size());
    p.hline(
        button.x_range(),
        button.bottom() + 1.,
        Stroke::new(
            1.,
            if resp.hovered() {
                t.c.text_primary
            } else {
                t.c.text_faint
            },
        ),
    );
    p.galley(button.min, action, t.c.text_primary);
    if resp
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(label)
        .clicked()
    {
        s.sidebar.prefs.hide_sleeping = false;
        prefs::save(s);
    }
}

pub(super) fn empty(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens) {
    let prefs = &s.sidebar.prefs;
    let scoped = !prefs.projects.is_empty();
    let included = || {
        s.workspaces
            .iter()
            .filter(|w| prefs.includes(&w.repository_id))
    };
    let archived = !prefs.archived && included().any(|w| w.status == WorkspaceStatus::Archived);
    let hidden = prefs.hide_sleeping && included().any(|w| w.sleeping);
    let base = prefs.hide_base
        && included().any(|w| {
            s.repo(&w.repository_id)
                .is_some_and(|r| model::base_matches(&w.branch_name, model::base(s, r)))
        });
    let key = if archived && scoped {
        "no_workspaces_archived_for_repo"
    } else if archived {
        "no_workspaces_all_archived"
    } else if s.repos.is_empty() {
        "no_repos"
    } else if s.workspaces.is_empty() {
        "no_workspaces"
    } else if scoped {
        "no_workspaces_repo_filter"
    } else {
        "nothing_to_show"
    };
    let target = s
        .repos
        .iter()
        .find(|r| r.path_valid && prefs.includes(&r.id))
        .map(|r| r.id.clone());
    let mut changed = false;
    egui::Frame::NONE.inner_margin(12.).show(ui, |ui| {
        ui.vertical_centered(|ui| {
            ui.spacing_mut().item_spacing.y = 6.;
            ui.add(
                egui::Label::new(
                    egui::RichText::new(tr("sidebar", key))
                        .font(sans(12., Weight::Regular))
                        .color(t.c.text_muted),
                )
                .wrap(),
            );
            let mut button = |label| {
                ui.add(egui::Link::new(
                    egui::RichText::new(tr("sidebar", label))
                        .font(sans(12., Weight::Medium))
                        .color(t.c.accent_text),
                ))
                .clicked()
            };
            if archived && button("filter_show_archived") {
                s.sidebar.prefs.archived = true;
                changed = true;
            }
            if hidden && button("filter_show_sleeping") {
                s.sidebar.prefs.hide_sleeping = false;
                changed = true;
            }
            if base && button("filter_show_base_branch") {
                s.sidebar.prefs.hide_base = false;
                changed = true;
            }
            if scoped && button("clear_repo_filter") {
                s.sidebar.prefs.projects.clear();
                changed = true;
            }
            if s.workspaces.is_empty() && target.is_some() && button("new_workspace") {
                s.act(Action::ShowNewWorkspace(target));
            }
        });
    });
    if changed {
        prefs::save(s);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::tests_support::{repository, workspace};
    #[test]
    fn hidden_count_honors_other_filters_and_includes_only_the_current_project() {
        let mut s = AppState {
            repos: vec![repository("r"), repository("other")],
            workspaces: vec![workspace("one"), workspace("two"), workspace("three")],
            ..Default::default()
        };
        s.repos[0].base_branch = Some("origin/main".into());
        for w in &mut s.workspaces {
            w.sleeping = true;
        }
        s.workspaces[1].repository_id = "other".into();
        s.workspaces[2].status = WorkspaceStatus::Archived;
        assert_eq!(sleeping(&s, None), 0);
        s.sidebar.prefs.hide_sleeping = true;
        assert_eq!(sleeping(&s, None), 2);
        assert_eq!(sleeping(&s, Some("r")), 1);
        s.sidebar.prefs.projects.insert("r".into());
        s.sidebar.prefs.archived = true;
        assert_eq!(sleeping(&s, None), 2);
        s.sidebar.prefs.hide_base = true;
        assert_eq!(sleeping(&s, None), 0);
    }
}
