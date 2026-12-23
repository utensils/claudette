//! The Pull requests tab: what is fetched, the filters, and what shows
//! instead of the table.

use std::sync::Arc;
use std::time::{Duration, Instant};

use claudette::model::Repository;
use claudette::ops::review_changes::ListedPr;
use claudette::scm::types::PullRequestScope;
use egui::{Align, Id, Rect, Sense, Stroke, TextFormat, Ui, pos2, text::LayoutJob, vec2};

use super::tabs::hint;
use super::view::{View, current_user};
use crate::backend::scm::{ListKind, ListPayload};
use crate::i18n::{t as tr, tf};
use crate::project::pulls::{self, Filter, Query, is_sign_in_error, provider_cli};
use crate::project::time::format_age;
use crate::state::AppState;
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::icons;
use crate::ui::primitives::{Button, loading_label, radius};
use crate::views::settings::widgets;

const POLL: Duration = Duration::from_secs(60);

fn payload(s: &AppState, repo: &str, scope: PullRequestScope) -> Option<Arc<ListPayload>> {
    s.scm
        .lists
        .get(&(repo.to_owned(), ListKind::Prs(scope)))
        .cloned()
}

pub(super) fn open_payload(s: &AppState, repo: &str) -> Option<Arc<ListPayload>> {
    payload(s, repo, PullRequestScope::Open)
}

/// The scopes this page keeps current. "Mine" is asked of the provider only
/// when the login is unknown, so it can't be worked out here.
fn scopes(s: &AppState, repo: &str) -> Vec<PullRequestScope> {
    let open = open_payload(s, repo);
    let review = payload(s, repo, PullRequestScope::ReviewRequested);
    let mut scopes = vec![PullRequestScope::Open, PullRequestScope::ReviewRequested];
    if open.as_deref().is_some_and(|p| !p.unsupported)
        && current_user(open.as_deref(), review.as_deref()).is_none()
    {
        scopes.push(PullRequestScope::Mine);
    }
    scopes
}

/// Once a frame while the page shows: fetch when it appears and every minute
/// after. Settings replaces the page, and a hidden window draws no frames.
pub(super) fn poll(ctx: &egui::Context, s: &mut AppState, repo: &str) {
    let hidden =
        ctx.input(|i| i.viewport().minimized == Some(true) || i.viewport().occluded == Some(true));
    if hidden {
        return;
    }
    let due = s.project_page.polled.is_none_or(|at| at.elapsed() >= POLL);
    if due {
        s.project_page.polled = Some(Instant::now());
    }
    for scope in scopes(s, repo) {
        if due || payload(s, repo, scope).is_none() {
            // A request already on its way is not sent twice.
            crate::scm_state::load_list(s, repo, ListKind::Prs(scope), false);
        }
    }
    if let Some(at) = s.project_page.polled {
        ctx.request_repaint_after(POLL.saturating_sub(at.elapsed()));
    }
}

fn refresh(s: &mut AppState, repo: &str) {
    s.project_page.polled = Some(Instant::now());
    for scope in scopes(s, repo) {
        crate::scm_state::load_list(s, repo, ListKind::Prs(scope), true);
    }
}

/// Ask what the reviewed pull requests gained since, once per list and again
/// when a list is refreshed or a review records another commit.
fn count_new_commits(s: &mut AppState, repo: &str, view: &View) {
    if view.listed.is_empty() {
        return;
    }
    let mut reviewed: Vec<String> = s
        .scm
        .links
        .get(repo)
        .into_iter()
        .flatten()
        .filter(|l| l.purpose == "review")
        .map(|l| format!("{}:{}", l.number, l.reviewed_sha.as_deref().unwrap_or("")))
        .collect();
    if reviewed.is_empty() {
        return;
    }
    reviewed.sort();
    // The heads can only change with a refresh.
    let key = format!("{repo}|{}|{reviewed:?}", view.heads_key);
    if s.project_page.changes_key == key {
        return;
    }
    s.project_page.changes_key = key;
    let listed = view
        .listed
        .iter()
        .map(|(number, head_sha)| ListedPr {
            number: *number,
            head_sha: head_sha.clone(),
        })
        .collect();
    crate::review_state::ask_changes(s, repo, listed);
}

/// The provider has nothing to show here at all.
fn no_provider(p: &ListPayload) -> bool {
    p.provider.is_none() && !p.unsupported && p.error.is_none()
}

pub(super) fn show(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    repo: &Repository,
    remote: bool,
) {
    if remote {
        hint(ui, t, tr("common", "project_prs_remote"));
        return;
    }
    let repo_id = repo.id.as_str();
    let open = open_payload(s, repo_id);
    match open.as_deref() {
        None => {
            ui.add_space(8.0);
            loading_label(ui, t, tr("common", "loading"), started(ui, repo_id));
            ui.add_space(8.0);
            return;
        }
        Some(p) if no_provider(p) => {
            hint(ui, t, tr("common", "project_prs_no_provider"));
            return;
        }
        _ => {}
    }
    egui::Frame::NONE
        .fill(t.c.surface_raised)
        .stroke(Stroke::new(1.0, t.c.border_subtle))
        .corner_radius(radius(t.radii.lg))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            section(ui, s, t, repo_id);
        });
}

/// When the loading line of this list first showed, for its elapsed time.
fn started(ui: &Ui, key: &str) -> Instant {
    let id = Id::unique(("project-loading", key));
    let frame = ui.ctx().cumulative_frame_nr();
    let since = ui
        .data(|d| d.get_temp::<(Instant, u64)>(id))
        .filter(|(_, last)| frame <= last + 1)
        .map_or_else(Instant::now, |(since, _)| since);
    ui.data_mut(|d| d.insert_temp(id, (since, frame)));
    since
}

fn message(ui: &mut Ui, t: &ThemeTokens, text: &str) {
    egui::Frame::NONE.inner_margin(16.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.add(
            egui::Label::new(
                egui::RichText::new(text)
                    .font(Type::Body.font())
                    .color(t.c.text_muted),
            )
            .wrap(),
        );
    });
}

/// A titled block with at most one button. True when it was pressed.
fn notice(ui: &mut Ui, t: &ThemeTokens, title: &str, lines: &[String], action: &str) -> bool {
    let mut pressed = false;
    egui::Frame::NONE.inner_margin(16.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 6.0;
        let mut line = |text: &str, color, font: egui::FontId| {
            ui.add(egui::Label::new(egui::RichText::new(text).font(font).color(color)).wrap());
        };
        line(title, t.c.text_primary, Type::BodyStrong.font());
        for text in lines {
            line(text, t.c.text_muted, Type::Body.font());
        }
        pressed = Button::new(action).small().show(ui, t).clicked();
    });
    pressed
}

/// A failed fetch: not signed in, or anything else. `stale` is set when
/// earlier rows are still on screen, and empty when their age is unknown.
fn fetch_error(
    ui: &mut Ui,
    t: &ThemeTokens,
    error: &str,
    provider: Option<&str>,
    stale: Option<&str>,
) -> bool {
    let cli = provider_cli(provider);
    let sign_in = is_sign_in_error(Some(error));
    let age = stale
        .map(|at| format_age(at, chrono::Utc::now()))
        .unwrap_or_default();
    let mut lines = Vec::new();
    if sign_in {
        lines.push(match cli {
            Some((name, command)) => tf(
                "common",
                "pr_signin_body",
                &[("provider", &name), ("command", &command)],
            ),
            None => tr("common", "pr_signin_body_generic").to_owned(),
        });
    } else if stale.is_none() {
        lines.push(tr("common", "repo_prs_load_failed").to_owned());
    }
    if !age.is_empty() {
        lines.push(tf("common", "pr_stale_body", &[("age", &age)]));
    } else if stale.is_some() {
        lines.push(tr("common", "pr_stale_body_unknown").to_owned());
    }
    let title = match (sign_in, cli) {
        (false, _) => tr("common", "pr_refresh_failed_title").to_owned(),
        (true, Some((name, _))) => tf("common", "pr_signin_title", &[("provider", &name)]),
        (true, None) => tr("common", "pr_signin_title_generic").to_owned(),
    };
    notice(ui, t, &title, &lines, tr("common", "repo_retry"))
}

fn section(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, repo: &str) {
    let mut view = super::view::get(ui, s, repo);
    let unsupported = view.open.as_deref().is_some_and(|p| p.unsupported);
    count_new_commits(s, repo, &view);

    if !unsupported {
        let fetched_at = view
            .source
            .as_deref()
            .filter(|p| p.error.is_none() || !p.pull_requests.is_empty())
            .and_then(|p| p.fetched_at.clone());
        // Only the list on show: another scope's load holds nothing up.
        let shown = match s.project_page.filter {
            Filter::Review => PullRequestScope::ReviewRequested,
            Filter::Mine if view.user.is_none() => PullRequestScope::Mine,
            _ => PullRequestScope::Open,
        };
        let loading = s
            .scm
            .loading
            .contains(&(repo.to_owned(), ListKind::Prs(shown)));
        toolbar(ui, s, t, repo, &view, fetched_at.as_deref(), loading);
        // The toolbar may have changed the filters.
        view = super::view::get(ui, s, repo);
        let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
        ui.painter().hline(
            line.x_range(),
            line.center().y,
            Stroke::new(1.0, t.c.divider),
        );
    }

    if unsupported {
        message(ui, t, tr("common", "repo_prs_unsupported"));
        return;
    }
    let filter = s.project_page.filter;
    let Some(source) = view.source.as_deref() else {
        egui::Frame::NONE.inner_margin(16.0).show(ui, |ui| {
            loading_label(ui, t, tr("common", "loading"), started(ui, repo));
        });
        return;
    };
    // Rows can be cached yet all filtered out by "Mine", so staleness is
    // judged on what was fetched.
    let cached = !source.pull_requests.is_empty();
    if let Some(error) = &source.error {
        let stale = cached.then(|| source.fetched_at.as_deref().unwrap_or(""));
        if fetch_error(ui, t, error, source.provider.as_deref(), stale) {
            refresh(s, repo);
        }
        if view.rows == 0 && !cached {
            return;
        }
    }
    if view.rows == 0 {
        empty_state(ui, s, t, filter, view.open.as_deref());
        return;
    }
    if !s.project_page.query.is_empty() {
        // Read out when the count changes.
        let text = tf("common", "pr_match_count", &[("count", &view.matches)]);
        let at = ui.cursor().min;
        ui.interact(
            Rect::from_min_size(at, vec2(1.0, 1.0)),
            ui.scope_id().with("match-count"),
            Sense::hover(),
        )
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Status, true, &text));
    }
    if view.matches == 0 {
        if notice(
            ui,
            t,
            tr("common", "pr_no_match_title"),
            &[],
            tr("common", "pr_clear_filters"),
        ) {
            s.project_page.query = Query::default();
        }
    } else {
        ui.scope(|ui| {
            super::tabs::role(ui, egui::Role::Table, tr("common", "pr_table_label"));
            super::table::show(ui, s, t, repo, &source.pull_requests, &view);
        });
    }
    let more = view.visible.len() < view.matches;
    if more || source.hit_limit {
        let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
        ui.painter().hline(
            line.x_range(),
            line.center().y,
            Stroke::new(1.0, t.c.divider),
        );
        egui::Frame::NONE
            .inner_margin(egui::Margin::symmetric(16, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(16.0, 4.0);
                    if more {
                        let label = tf("common", "repo_show_all", &[("count", &view.matches)]);
                        if super::strip::text_link(ui, t, &label).clicked() {
                            s.project_page.show_all = true;
                        }
                    }
                    if source.hit_limit {
                        let text = tf(
                            "common",
                            "pr_hit_limit",
                            &[("count", &source.pull_requests.len())],
                        );
                        ui.label(
                            egui::RichText::new(text)
                                .font(Type::Caption.font())
                                .color(t.c.text_muted),
                        );
                    }
                });
            });
    }
}

fn empty_state(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    filter: Filter,
    open: Option<&ListPayload>,
) {
    if filter != Filter::Review {
        let key = if filter == Filter::Mine {
            "pr_none_mine"
        } else {
            "repo_prs_none_open"
        };
        message(ui, t, tr("common", key));
        return;
    }
    let others = open.map_or(0, |p| p.pull_requests.len());
    let key = if open.is_some_and(|p| p.hit_limit) {
        "pr_other_open_at_least"
    } else {
        "pr_other_open"
    };
    let lines: Vec<String> = (others > 0)
        .then(|| tf("common", key, &[("count", &others)]))
        .into_iter()
        .collect();
    if notice(
        ui,
        t,
        tr("common", "pr_none_to_review_title"),
        &lines,
        tr("common", "pr_show_all_open"),
    ) {
        select_filter(s, Filter::Open);
    }
}

fn select_filter(s: &mut AppState, filter: Filter) {
    s.project_page.filter = filter;
    s.project_page.show_all = false;
}

fn filter_control(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, counts: &[Option<String>; 3]) {
    let options = [
        (Filter::Open, tr("common", "pr_filter_all")),
        (Filter::Review, tr("common", "pr_filter_review")),
        (Filter::Mine, tr("common", "repo_scope_mine")),
    ];
    let galleys = options
        .iter()
        .zip(counts)
        .map(|((_, label), count)| {
            let mut job = LayoutJob::default();
            job.append(
                label,
                0.0,
                TextFormat {
                    font_id: sans(Type::Caption.size(), Weight::Medium),
                    color: egui::Color32::PLACEHOLDER,
                    ..Default::default()
                },
            );
            if let Some(count) = count {
                job.append(
                    count,
                    6.0,
                    TextFormat {
                        font_id: mono(Type::Meta.size(), Weight::Regular),
                        color: t.c.text_muted,
                        valign: Align::Center,
                        ..Default::default()
                    },
                );
            }
            ui.fonts_mut(|f| f.layout_job(job))
        })
        .collect();
    let mut value = s.project_page.filter;
    let changed = ui
        .push_id("pr-filter", |ui| {
            crate::ui::primitives::segmented_labels(ui, t, &mut value, &options, galleys).changed()
        })
        .inner;
    if changed {
        select_filter(s, value);
    }
}

#[allow(clippy::too_many_arguments)]
fn toolbar(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    repo: &str,
    view: &View,
    fetched_at: Option<&str>,
    loading: bool,
) {
    egui::Frame::NONE
        .inner_margin(egui::Margin::symmetric(16, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(10.0, 10.0);
                filter_control(ui, s, t, &view.counts);
                label_select(ui, s, t, &view.labels, view.selects[0]);
                let user = view.user.as_deref();
                person_select(ui, s, t, &view.people, user, view.selects[1]);
                let age = fetched_at
                    .map(|at| format_age(at, chrono::Utc::now()))
                    .filter(|age| !age.is_empty())
                    .map(|age| tf("common", "pr_updated_ago", &[("age", &age)]));
                if age.is_some() {
                    ui.ctx().request_repaint_after(Duration::from_secs(5));
                }
                let age = age.map(|text| {
                    ui.painter()
                        .layout_no_wrap(text, Type::Caption.font(), t.c.text_muted)
                });
                let needed = 30.0 + age.as_ref().map_or(0.0, |g| g.size().x + 8.0);
                search_box(ui, s, t, needed + 10.0);
                if ui.available_size_before_wrap().x < needed {
                    ui.end_row();
                }
                // Flush right in whatever line it lands on.
                ui.add_space((ui.available_size_before_wrap().x - needed - 0.5).max(0.0));
                ui.spacing_mut().item_spacing.x = 8.0;
                if let Some(galley) = age {
                    let (rect, response) =
                        ui.allocate_exact_size(vec2(galley.size().x, 30.0), Sense::hover());
                    response.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::Role::Label, true, galley.text())
                    });
                    let at = pos2(rect.left(), rect.center().y - galley.size().y / 2.0);
                    ui.painter().galley(at, galley, t.c.text_muted);
                }
                let (rect, response) = ui.allocate_exact_size(
                    vec2(30.0, 30.0),
                    if loading {
                        Sense::hover()
                    } else {
                        Sense::click()
                    },
                );
                let name = tr("common", "repo_prs_refresh");
                response
                    .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, !loading, name));
                widgets_frame(ui, t, rect, response.hovered() && !loading);
                icons::paint(
                    ui.painter(),
                    Rect::from_center_size(rect.center(), egui::Vec2::splat(14.0)),
                    "refresh",
                    if loading {
                        t.c.text_primary.gamma_multiply(0.5)
                    } else {
                        t.c.text_primary
                    },
                );
                if response.has_focus() {
                    crate::ui::primitives::paint_focus_ring(ui.painter(), rect, t.radii.md, t);
                }
                if response
                    .on_hover_text(tr("common", "repo_refresh"))
                    .clicked()
                {
                    refresh(s, repo);
                }
            });
        });
}

/// The bordered 30px box the toolbar's controls sit in.
fn widgets_frame(ui: &Ui, t: &ThemeTokens, rect: Rect, hovered: bool) {
    ui.painter().rect(
        rect,
        radius(t.radii.md),
        if hovered {
            t.c.hover_bg
        } else {
            t.c.sidebar_bg
        },
        Stroke::new(1.0, t.c.border_subtle),
        egui::StrokeKind::Inside,
    );
}

/// A select sized to what it shows, 160px at most.
fn select(
    ui: &mut Ui,
    t: &ThemeTokens,
    id: &str,
    current: &str,
    options: &[(String, String)],
    width: f32,
) -> Option<String> {
    let pairs: Vec<(&str, &str)> = options
        .iter()
        .map(|(v, l)| (v.as_str(), l.as_str()))
        .collect();
    widgets::select(ui, t, Id::unique(id), current, &pairs, width).map(str::to_owned)
}

pub(super) fn person_label(person: &pulls::PersonOption, user: Option<&str>) -> String {
    if user.map(str::to_lowercase).as_deref() == Some(&person.value) {
        tf("common", "pr_person_option_you", &[("name", &person.name)])
    } else {
        person.name.clone()
    }
}

fn label_select(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, labels: &[String], width: f32) {
    let mut names = labels.to_vec();
    // A selection a refresh removed stays selectable, so the control never
    // claims "any" while still filtering.
    let current = s.project_page.query.label.clone();
    if !current.is_empty() && !names.contains(&current) {
        names.push(current.clone());
    }
    let mut options = vec![(String::new(), tr("common", "pr_filter_label").to_owned())];
    options.extend(names.into_iter().map(|n| (n.clone(), n)));
    let trigger = ui.next_auto_id();
    if let Some(value) = select(ui, t, "pr-label", &current, &options, width) {
        s.project_page.query.label = value;
    }
    let name = tr("common", "pr_filter_label");
    crate::views::settings::a11y::label(ui.ctx(), trigger, name);
}

fn person_select(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    people: &[pulls::PersonOption],
    user: Option<&str>,
    width: f32,
) {
    let current = s.project_page.query.person.clone();
    let mut people = people.to_vec();
    if !current.is_empty() && !people.iter().any(|p| p.value == current) {
        people.push(pulls::PersonOption {
            value: current.clone(),
            name: current.clone(),
        });
    }
    let mut options = vec![(String::new(), tr("common", "pr_filter_person").to_owned())];
    options.extend(people.into_iter().map(|p| {
        let label = person_label(&p, user);
        (p.value, label)
    }));
    let trigger = ui.next_auto_id();
    if let Some(value) = select(ui, t, "pr-person", &current, &options, width) {
        s.project_page.query.person = value;
    }
    let name = tr("common", "pr_filter_person");
    crate::views::settings::a11y::label(ui.ctx(), trigger, name);
}

/// Grows from 160 to 260 into what the line has beside `trailing`, the age and
/// the refresh button.
fn search_box(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, trailing: f32) {
    let mut left = ui.available_size_before_wrap().x;
    // Too little: it takes the next line, which it shares with them.
    if left < 160.0 {
        left = ui.max_rect().width();
    }
    let width = (left - trailing).clamp(160.0, 260.0);
    let (rect, _) = ui.allocate_exact_size(vec2(width, 30.0), Sense::hover());
    let id = Id::unique("pr-search");
    let focused = ui.memory(|m| m.has_focus(id));
    widgets_frame(ui, t, rect, false);
    if focused {
        crate::ui::primitives::paint_focus_ring(ui.painter(), rect, t.radii.md, t);
    }
    icons::paint(
        ui.painter(),
        Rect::from_center_size(
            pos2(rect.left() + 17.0, rect.center().y),
            egui::Vec2::splat(14.0),
        ),
        "search",
        t.c.text_muted,
    );
    let field = Rect::from_min_max(
        pos2(rect.left() + 32.0, rect.top() + 1.0),
        pos2(rect.right() - 10.0, rect.bottom() - 1.0),
    );
    ui.place(
        field,
        egui::TextEdit::singleline(&mut s.project_page.query.search)
            .id(id)
            .frame(egui::Frame::NONE)
            .margin(egui::Margin::ZERO)
            .align(egui::Align2::LEFT_CENTER)
            .font(Type::Caption.font())
            .text_color(t.c.text_primary)
            .hint_text(
                egui::RichText::new(tr("common", "pr_search_placeholder"))
                    .font(Type::Caption.font())
                    .color(t.c.text_dim),
            ),
    );
    crate::views::settings::a11y::label(ui.ctx(), id, tr("common", "pr_search_label"));
}
