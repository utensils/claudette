//! A repository's Issues and Pull Requests as a center view reached from the
//! repository's sidebar menu or the palette, plus the Create pull request
//! dialog the PR banner opens. State and reducers live in `scm_state`.

mod project;
mod row;
use egui::{Align, Context, Id, Key, Layout, ScrollArea, Sense, Stroke, Ui, vec2};
pub(super) use project::project_lists;
pub(super) use row::pr_menu;

use claudette::scm::types::{Issue, IssueScope, PullRequest, PullRequestScope};

use crate::backend::scm::{ItemKind, ListKind, ListPayload, PROJECT_VIEW_KEY, StartItem};
use crate::i18n::{t as tr, tf};
use crate::scm_state::{ScmAction, Tab, issue_matches, linked_workspace, pr_matches, time_ago};
use crate::state::{Action, AppState};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::panel_header::panel_header;
use crate::ui::primitives::{
    Button, Level, label, radius, segmented, surface_frame, text, text_font, truncated,
};
use crate::views::settings::sections::agents::kit::checkbox;

use super::{Cx, text_input};

const COLUMN_W: f32 = 760.0;
const MAX_LABELS: usize = 2;
const VISIBLE: usize = 10;

fn act(s: &mut AppState, a: ScmAction) {
    s.act(Action::Scm(a));
}

pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx) {
    let t = cx.t;
    let Some(repo_id) = s.scm.repo.clone() else {
        super::empty_state(ui, t, "No repository selected");
        return;
    };
    let repo_name = s.repo(&repo_id).map(|r| r.name.clone()).unwrap_or_default();
    let kind = s.scm.kind();
    let loading = s.scm.loading.contains(&(repo_id.clone(), kind));
    panel_header(
        ui,
        t,
        cx.chrome,
        "scm-lists",
        |ui| {
            label(
                ui,
                text_font(
                    format!(
                        "{repo_name} · {} & {}",
                        tr("common", "repo_issues_title"),
                        tr("common", "repo_prs_title")
                    ),
                    sans(Type::Title.size(), Weight::SemiBold),
                    t.c.text_primary,
                ),
            );
        },
        |ui| {
            if Button::new(tr("common", "repo_refresh"))
                .icon("refresh")
                .small()
                .enabled(!loading)
                .show(ui, t)
                .clicked()
            {
                act(s, ScmAction::Reload { force: true });
            }
        },
    );
    ScrollArea::vertical()
        .id_salt("scm-lists-scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            let avail = ui.available_width();
            let col = COLUMN_W.min(avail - 40.0).max(1.0);
            let side = ((avail - col) / 2.0).max(20.0);
            ui.add_space(20.0);
            ui.horizontal_top(|ui| {
                ui.add_space(side);
                ui.vertical(|ui| {
                    ui.set_width(col);
                    ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                    body(ui, s, t, &repo_id, col);
                });
            });
            ui.add_space(40.0);
        });
}

fn body(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, repo_id: &str, w: f32) {
    if s.settings.get(PROJECT_VIEW_KEY).map(String::as_str) != Some("true") {
        disabled_card(ui, s, t);
        return;
    }
    toolbar(ui, s, t, w);
    ui.add_space(14.0);
    let kind = s.scm.kind();
    let payload = s.scm.lists.get(&(repo_id.to_string(), kind)).cloned();
    let Some(p) = payload else {
        muted(ui, t, "Loading…");
        return;
    };
    if p.disabled {
        disabled_card(ui, s, t);
        return;
    }
    match s.scm.tab {
        Tab::Issues => issues(ui, s, t, repo_id, &p, w, kind),
        Tab::Prs => prs(ui, s, t, repo_id, &p, w, kind),
    }
}

fn muted(ui: &mut Ui, t: &ThemeTokens, msg: &str) {
    ui.add(egui::Label::new(text(msg, Type::Body, t.c.text_dim)).wrap());
}

fn disabled_card(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens) {
    surface_frame(t, Level::Raised, 16.0)
        .corner_radius(radius(t.radii.lg))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 8.0;
            label(
                ui,
                text(
                    tr("settings", "git_project_view_issues_prs"),
                    Type::BodyStrong,
                    t.c.text_primary,
                ),
            );
            ui.add(
                egui::Label::new(text(
                    tr("settings", "git_project_view_issues_prs_desc"),
                    Type::Caption,
                    t.c.text_muted,
                ))
                .wrap(),
            );
            if Button::primary("Turn on").small().show(ui, t).clicked() {
                s.act(Action::SetSetting {
                    key: PROJECT_VIEW_KEY.into(),
                    value: "true".into(),
                });
                act(s, ScmAction::Reload { force: false });
            }
        });
}

/// The issue scopes' tooltips, in the order both filters list them.
fn issue_scope_hints() -> [&'static str; 3] {
    [
        "repo_issues_scope_open_title",
        "repo_issues_scope_mine_title",
        "repo_issues_scope_assigned_title",
    ]
    .map(|key| tr("common", key))
}

fn filter_controls<T: Copy + PartialEq>(
    ui: &mut Ui,
    t: &ThemeTokens,
    id: &str,
    value: &mut T,
    choices: &[(T, &str)],
    hints: &[&str],
) -> bool {
    let font = sans(Type::Caption.size(), Weight::Medium);
    let required = choices
        .iter()
        .map(|(_, label)| {
            ui.painter()
                .layout_no_wrap(label.to_string(), font.clone(), t.c.text_muted)
                .size()
                .x
                + 26.
        })
        .sum::<f32>()
        + 4.;
    if required <= ui.available_width() {
        let group = segmented(ui, t, value, choices);
        for (i, hint) in hints.iter().enumerate() {
            if let Some(segment) = ui.ctx().read_response(group.id.with(i)) {
                segment.on_hover_text(*hint);
            }
        }
        return group.changed();
    }
    let old = *value;
    let name = choices
        .iter()
        .find(|(v, _)| *v == old)
        .map_or("", |(_, s)| *s);
    egui::ComboBox::from_id_salt(id)
        .width(ui.available_width().min(180.))
        .selected_text(name)
        .truncate()
        .show_ui(ui, |ui| {
            for (i, (v, name)) in choices.iter().enumerate() {
                let item = ui.selectable_value(value, *v, *name);
                if let Some(hint) = hints.get(i) {
                    item.on_hover_text(*hint);
                }
            }
        });
    old != *value
}

fn toolbar(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, w: f32) {
    let tabs = |ui: &mut Ui, s: &mut AppState| {
        let mut tab = s.scm.tab;
        if filter_controls(
            ui,
            t,
            "scm-tabs",
            &mut tab,
            &[
                (Tab::Issues, tr("common", "repo_issues_title")),
                (Tab::Prs, tr("common", "repo_prs_title")),
            ],
            &[],
        ) {
            act(s, ScmAction::SetTab(tab));
        }
    };
    let scopes = |ui: &mut Ui, s: &mut AppState| match s.scm.tab {
        Tab::Issues => {
            let mut scope = s.scm.issue_scope;
            if filter_controls(
                ui,
                t,
                "issue-scope",
                &mut scope,
                &[
                    (IssueScope::Open, tr("common", "repo_scope_open")),
                    (IssueScope::Mine, tr("common", "repo_scope_mine")),
                    (IssueScope::Assigned, tr("common", "repo_scope_assigned")),
                ],
                &issue_scope_hints(),
            ) {
                act(s, ScmAction::SetIssueScope(scope));
            }
        }
        Tab::Prs => {
            let mut scope = s.scm.pr_scope;
            if filter_controls(
                ui,
                t,
                "pr-scope",
                &mut scope,
                &[
                    (PullRequestScope::Open, tr("common", "repo_scope_open")),
                    (PullRequestScope::Mine, tr("common", "repo_scope_mine")),
                    (
                        PullRequestScope::ReviewRequested,
                        tr("common", "repo_scope_review"),
                    ),
                ],
                &[],
            ) {
                act(s, ScmAction::SetPrScope(scope));
            }
        }
    };
    let search = |ui: &mut Ui, s: &mut AppState, width: f32| {
        text_input(
            ui,
            t,
            &mut s.scm.query,
            "Filter by title, #number, author, label",
            Id::unique("scm-lists-filter"),
            width,
        );
    };
    let mut scope_below = false;
    let mut search_below = true;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 10.;
        tabs(ui, s);
        scope_below = ui.available_width() < 176.;
        if !scope_below {
            scopes(ui, s);
            if ui.available_width() >= 180. {
                search_below = false;
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    search(ui, s, ui.available_width().min(260.))
                });
            }
        }
    });
    if scope_below {
        ui.add_space(8.);
        ui.horizontal(|ui| scopes(ui, s));
    }
    if search_below {
        ui.add_space(8.);
        search(ui, s, w);
    }
}

/// Loading / unsupported / error / empty states shared by both lists.
/// Returns `true` when rows should be drawn.
fn states(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    p: &ListPayload,
    total: usize,
    repo: &str,
    kind: ListKind,
) -> bool {
    let issues = matches!(kind, ListKind::Issues(_));
    let k = |issue_key: &'static str, pr_key: &'static str| {
        tr("common", if issues { issue_key } else { pr_key })
    };
    if p.unsupported {
        muted(ui, t, k("repo_issues_unsupported", "repo_prs_unsupported"));
        return false;
    }
    if p.provider.is_none() && p.error.is_none() && total == 0 && !p.stale {
        muted(
            ui,
            t,
            "No SCM provider matches this repository's remote (install `gh` or `glab`).",
        );
        return false;
    }
    if p.error.is_some() {
        let msg = if total == 0 {
            k("repo_issues_load_failed", "repo_prs_load_failed")
        } else {
            k("repo_issues_refresh_failed", "repo_prs_refresh_failed")
        };
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            ui.add(egui::Label::new(text(msg, Type::Caption, t.c.accent_error)).wrap());
            if Button::ghost(tr("common", "repo_retry"))
                .small()
                .show(ui, t)
                .clicked()
            {
                crate::scm_state::load_list(s, repo, kind, true);
            }
        });
        if let Some(e) = &p.error {
            ui.collapsing("Details", |ui| {
                ui.add(egui::Label::new(text(e, Type::Micro, t.c.text_dim)).wrap());
            });
        }
        ui.add_space(8.0);
        if total == 0 {
            return false;
        }
    }
    if total == 0 {
        let msg = if issues {
            match kind {
                ListKind::Issues(IssueScope::Mine) => tr("common", "repo_issues_none_mine"),
                ListKind::Issues(IssueScope::Assigned) => tr("common", "repo_issues_none_assigned"),
                _ => tr("common", "repo_issues_none_open"),
            }
        } else {
            tr("common", "repo_prs_none_open")
        };
        muted(ui, t, msg);
        return false;
    }
    true
}

/// One row's data, shared by issues and PRs.
struct Row<'a> {
    kind: ItemKind,
    number: u64,
    title: &'a str,
    url: &'a str,
    branch: Option<&'a str>,
    meta: String,
    labels: &'a [claudette::scm::types::IssueLabel],
    comments: u32,
    pr: Option<&'a PullRequest>,
}

fn group(ui: &mut Ui, t: &ThemeTokens, name: &str, count: usize, accent: bool) -> bool {
    let id = ui.scope_id().with(("scm-group", accent));
    let mut folded = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    ui.add_space(if accent { 4. } else { 8. });
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 20.), Sense::click());
    if resp.clicked() {
        folded = !folded;
        ui.data_mut(|d| d.insert_temp(id, folded));
    }
    let color = if accent {
        t.c.accent_primary
    } else if resp.hovered() {
        t.c.text_muted
    } else {
        t.c.text_faint
    };
    let fg = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    crate::ui::icons::paint(
        ui.painter(),
        egui::Rect::from_center_size(r.left_center() + vec2(10., 0.), egui::Vec2::splat(12.)),
        if folded {
            "chevron-right"
        } else {
            "chevron-down"
        },
        color,
    );
    ui.painter().text(
        r.left_center() + vec2(21., 0.),
        egui::Align2::LEFT_CENTER,
        format!("{}  {count}", name.to_uppercase()),
        sans(10.5, Weight::SemiBold),
        color,
    );
    if fg.has_focus() {
        crate::ui::primitives::paint_focus_ring(ui.painter(), r, 4., t);
    }
    ui.add_space(4.);
    !folded
}

fn rows<'a>(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    repo_id: &str,
    w: f32,
    all: Vec<Row<'a>>,
    kind: ListKind,
) {
    let (in_progress, rest): (Vec<Row>, Vec<Row>) = all
        .into_iter()
        .partition(|r| linked_workspace(s, repo_id, r.kind, r.number).is_some());
    let show_all_id =
        ui.scope_id()
            .with(("scm-show-all", repo_id, matches!(kind, ListKind::Issues(_))));
    let show_all = ui.data(|d| d.get_temp::<ListKind>(show_all_id)) == Some(kind);
    if !show_all {
        ui.data_mut(|d| d.remove::<ListKind>(show_all_id));
    }
    let cap = if show_all { 50 } else { VISIBLE };
    let rest_total = rest.len();
    ui.push_id((repo_id, kind), |ui| {
        ui.set_width(w);
        if !in_progress.is_empty() {
            if group(
                ui,
                t,
                tr("common", "repo_group_in_progress"),
                in_progress.len(),
                true,
            ) {
                for r in &in_progress {
                    row::show(ui, s, t, repo_id, w, r);
                }
            }
            if rest_total == 0 || !group(ui, t, tr("common", "repo_group_open"), rest_total, false)
            {
                return;
            }
        }
        for r in rest.iter().take(cap) {
            row::show(ui, s, t, repo_id, w, r);
        }
        if rest_total > cap
            && !show_all
            && Button::ghost(&tf("common", "repo_show_all", &[("count", &rest_total)]))
                .small()
                .show(ui, t)
                .clicked()
        {
            ui.data_mut(|d| d.insert_temp(show_all_id, kind));
        }
    });
}

fn issues(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    repo_id: &str,
    p: &ListPayload,
    w: f32,
    kind: ListKind,
) {
    let query = if s.view == crate::state::View::ScmLists {
        s.scm.query.clone()
    } else {
        String::new()
    };
    let list: Vec<&Issue> = p
        .issues
        .iter()
        .filter(|i| issue_matches(i, &query))
        .collect();
    if !states(ui, s, t, p, list.len(), repo_id, kind) {
        return;
    }
    let now = chrono::Utc::now();
    let all = list
        .into_iter()
        .map(|i| Row {
            kind: ItemKind::Issue,
            number: i.number,
            title: &i.title,
            url: &i.url,
            branch: None,
            meta: time_ago(&i.updated_at, now),
            comments: i.comment_count,
            labels: &i.labels,
            pr: None,
        })
        .collect();
    rows(ui, s, t, repo_id, w, all, kind);
}

fn prs(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    repo_id: &str,
    p: &ListPayload,
    w: f32,
    kind: ListKind,
) {
    let query = if s.view == crate::state::View::ScmLists {
        s.scm.query.clone()
    } else {
        String::new()
    };
    let list: Vec<&PullRequest> = p
        .pull_requests
        .iter()
        .filter(|pr| pr_matches(pr, &query))
        .collect();
    if !states(ui, s, t, p, list.len(), repo_id, kind) {
        return;
    }
    let all = list
        .into_iter()
        .map(|pr| Row {
            kind: ItemKind::Pr,
            number: pr.number,
            title: &pr.title,
            url: &pr.url,
            branch: Some(pr.branch.as_str()),
            meta: pr.author.clone(),
            labels: &[],
            comments: 0,
            pr: Some(pr),
        })
        .collect();
    rows(ui, s, t, repo_id, w, all, kind);
}

// ------------------------------------------------------ Create PR dialog

/// The Create pull request dialog (`scm_create_pr`), when open.
pub fn create_dialog(ctx: &Context, t: &ThemeTokens, s: &mut AppState) {
    let Some(f) = s.scm.create.as_mut() else {
        return;
    };
    let mut acts = Vec::new();
    let busy = f.submitting;
    let m = crate::ui::modal::new(Id::unique("scm-create-pr"))
        .backdrop_color(t.c.overlay_bg)
        .frame(
            surface_frame(t, Level::Overlay, 20.0)
                .corner_radius(radius(t.radii.xl))
                .shadow(t.shadow_lg.to_egui()),
        )
        .show(ctx, |ui| {
            let screen = ctx.content_rect().size();
            let width = (screen.x - 74.).clamp(218., 480.);
            let height = (screen.y - 162.).max(64.);
            ui.set_width(width);
            ui.spacing_mut().item_spacing = vec2(0.0, 6.0);
            label(
                ui,
                text("Create pull request", Type::Title, t.c.text_primary),
            );
            ui.add_space(8.0);
            egui::ScrollArea::vertical()
                .id_salt(("create-pr", &f.workspace_id))
                .max_height(height)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.set_width(width);
                    label(ui, text("Title", Type::Caption, t.c.text_muted));
                    let title_id = Id::unique("scm-create-title");
                    let r = text_input(ui, t, &mut f.title, "Title", title_id, width);
                    if !f.focused {
                        f.focused = true;
                        r.request_focus();
                    }
                    label(ui, text("Description", Type::Caption, t.c.text_muted));
                    egui::Frame::NONE
                        .fill(t.c.chat_input_bg)
                        .stroke(Stroke::new(1.0, t.c.border_subtle))
                        .corner_radius(radius(t.radii.sm))
                        .inner_margin(egui::Margin::symmetric(8, 6))
                        .show(ui, |ui| {
                            ui.add(
                                egui::TextEdit::multiline(&mut f.body)
                                    .frame(egui::Frame::NONE)
                                    .desired_rows(if screen.y < 480. { 3 } else { 6 })
                                    .desired_width(width - 18.)
                                    .font(sans(Type::Body.size(), Weight::Regular))
                                    .text_color(t.c.text_primary),
                            );
                        });
                    label(ui, text("Base branch", Type::Caption, t.c.text_muted));
                    text_input(
                        ui,
                        t,
                        &mut f.base,
                        "main",
                        Id::unique("scm-create-base"),
                        width,
                    );
                    ui.add_space(4.0);
                    if checkbox(ui, t, f.draft, "Create as draft", !busy) {
                        f.draft = !f.draft;
                    }
                    if let Some(e) = &f.error {
                        ui.add(egui::Label::new(text(e, Type::Caption, t.c.accent_error)).wrap());
                    }
                });
            ui.add_space(10.0);
            // with_layout alone consumes the previous modal height when
            // the window shrinks and can leave the title above the screen.
            ui.allocate_ui_with_layout(
                vec2(width, 34.),
                Layout::right_to_left(Align::Center),
                |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let ok = !busy && !f.title.trim().is_empty() && !f.base.trim().is_empty();
                    let confirm = if busy {
                        "Creating…"
                    } else {
                        "Create pull request"
                    };
                    if Button::primary(confirm).enabled(ok).show(ui, t).clicked() {
                        acts.push(ScmAction::SubmitCreate);
                    }
                    if Button::new(tr("common", "cancel"))
                        .enabled(!busy)
                        .show(ui, t)
                        .clicked()
                    {
                        acts.push(ScmAction::CloseCreate);
                    }
                },
            );
            if ui.input(|i| i.key_pressed(Key::Enter) && i.modifiers.command) {
                acts.push(ScmAction::SubmitCreate);
            }
        });
    if m.should_close() {
        acts.push(ScmAction::CloseCreate);
    }
    for a in acts {
        act(s, a);
    }
}

#[cfg(test)]
mod dialog_tests {
    use super::*;
    use crate::scm_state::CreateForm;

    #[test]
    fn pull_request_title_and_actions_stay_visible_with_small_windows_and_errors() {
        let ctx = Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        let theme = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_LIGHT);
        ctx.global_style_mut(|st| crate::theme::visuals::apply(st, &theme));
        let mut state = AppState::default();
        state.scm.create = Some(CreateForm {
            workspace_id: "ws".into(),
            title: "Fix the pane".into(),
            base: "main".into(),
            error: Some("Cannot create pull request. ".repeat(24)),
            ..Default::default()
        });
        for size in [vec2(468., 312.), vec2(1280., 800.), vec2(380., 256.)] {
            for frame in 0..3 {
                let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, size);
                let mut out = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    },
                    |ui| create_dialog(ui.ctx(), &theme, &mut state),
                );
                out.textures_delta.clear();
                if frame < 2 {
                    continue;
                }
                for (name, count) in [("Create pull request", 2), (tr("common", "cancel"), 1)] {
                    let visible = out
                        .shapes
                        .iter()
                        .filter(|s| {
                            let egui::Shape::Text(q) = &s.shape else {
                                return false;
                            };
                            let r = q.galley.rect.translate(q.pos.to_vec2());
                            q.galley.job.text == name
                                && screen.contains_rect(r)
                                && s.clip_rect.contains_rect(r)
                        })
                        .count();
                    assert_eq!(visible, count, "{name} at {size:?}");
                }
            }
        }
    }
}
