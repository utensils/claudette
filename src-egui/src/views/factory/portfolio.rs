//! The repository Portfolio: dashboard chrome, a collapsible project summary,
//! the "All factories" table (sortable,
//! "Needs you" filter, totals row, inbox strip), open proposals and the
//! factories that have ended.

mod card;
pub use card::dashboard;

use crate::i18n::{t as tr, tf};
use egui::{Align, Id, Layout, Sense, Stroke, Ui, pos2, vec2};
use std::borrow::Borrow;

use claudette::factory::insights::{FactoryOverviewRow, UsageTotals};
use claudette::model::FactoryStatus;
use claudette::model::factory_overview::HealthKind;

use crate::backend::factory::{FactoryCmd, Portfolio};
use crate::factory_state::{FactoryAction, FactoryTab, PORTFOLIO_REFRESH};
use crate::state::AppState;
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::agent_status::AgentState;
use crate::ui::primitives::{Button, label, text, text_font};
use crate::views::Cx;

use super::{act, glyph, meta, meter, model, pane, panel, panel_empty, para, row, tile, tile_row};

const NS: &str = "factoryPortfolio";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Sort {
    #[default]
    Attention,
    Name,
    Health,
    Needs,
    Spend,
}

/// Sort rows: attention is needs-you desc, then
/// health severity, then name.
pub fn sort_rows(rows: &mut [impl Borrow<FactoryOverviewRow>], sort: Sort, desc: bool) {
    rows.sort_by(|a, b| {
        let (a, b) = (a.borrow(), b.borrow());
        let o = match sort {
            Sort::Attention => b.needs_you.cmp(&a.needs_you).then(
                model::health_rank(a.health.as_ref()).cmp(&model::health_rank(b.health.as_ref())),
            ),
            Sort::Name => std::cmp::Ordering::Equal,
            Sort::Health => {
                model::health_rank(a.health.as_ref()).cmp(&model::health_rank(b.health.as_ref()))
            }
            Sort::Needs => b.needs_you.cmp(&a.needs_you),
            Sort::Spend => b
                .spent_usd
                .partial_cmp(&a.spent_usd)
                .unwrap_or(std::cmp::Ordering::Equal),
        }
        .then_with(|| by_name(a, b));
        if desc { o.reverse() } else { o }
    });
}

fn by_name(a: &FactoryOverviewRow, b: &FactoryOverviewRow) -> std::cmp::Ordering {
    a.name
        .to_lowercase()
        .cmp(&b.name.to_lowercase())
        .then_with(|| a.factory_id.cmp(&b.factory_id))
}

fn draft(r: &FactoryOverviewRow) -> bool {
    r.never_started
        || r.health
            .as_ref()
            .is_some_and(|h| h.kind == HealthKind::NeverStarted)
}

fn live(r: &FactoryOverviewRow) -> bool {
    r.status == FactoryStatus::Active && !draft(r)
}

fn money(value: f64) -> String {
    if value == 0. {
        "$0.00".into()
    } else {
        model::usd(value)
    }
}

fn today<'a>(usage: impl Iterator<Item = &'a UsageTotals>) -> String {
    let mut priced = false;
    let mut estimated = false;
    let mut amount = 0.;
    for u in usage {
        priced |= u.turns > u.unpriced_turns;
        estimated |= u.estimated_cost > 0.;
        amount += u.cost;
    }
    if !priced {
        return tr(NS, "none").into();
    }
    let text = money(amount);
    if estimated {
        tf("factory", "header.spend_estimated", &[("amount", &text)])
    } else {
        text
    }
}

fn counts(rows: &[FactoryOverviewRow]) -> (usize, usize, usize) {
    let paused = rows
        .iter()
        .filter(|r| r.status == FactoryStatus::Paused)
        .count();
    let active = rows.iter().filter(|r| live(r)).count();
    (active, paused, rows.len() - paused - active)
}

/// The row's status glyph.
pub fn row_glyph(r: &FactoryOverviewRow) -> AgentState {
    match r.health.as_ref().map(|h| h.kind) {
        Some(HealthKind::WaitingOnYou) => AgentState::NeedsYou,
        _ if r.status == FactoryStatus::Paused => AgentState::Sleeping,
        Some(HealthKind::Paused) => AgentState::Sleeping,
        Some(HealthKind::Done) => AgentState::Done,
        _ if draft(r) => AgentState::Idle,
        _ if r.workers_busy > 0 => AgentState::Running,
        _ => AgentState::Idle,
    }
}

/// The inbox order is independent of the visible table's filter and sort.
fn waiting(rows: &[FactoryOverviewRow]) -> Vec<&FactoryOverviewRow> {
    let mut waiting: Vec<_> = rows.iter().filter(|r| r.needs_you > 0).collect();
    waiting.sort_by(|a, b| {
        b.needs_you
            .cmp(&a.needs_you)
            .then_with(|| b.needs_you_oldest_seconds.cmp(&a.needs_you_oldest_seconds))
            .then_with(|| by_name(a, b))
    });
    waiting
}

/// Format the inbox in the supplied order.
pub fn inbox_text(rows: &[impl Borrow<FactoryOverviewRow>]) -> String {
    let with: Vec<_> = rows
        .iter()
        .map(Borrow::borrow)
        .filter(|r| r.needs_you > 0)
        .collect();
    let total: usize = with.iter().map(|r| r.needs_you).sum();
    let mut line = match with.as_slice() {
        [] => return tr(NS, "inbox_none").into(),
        [r] => tf(
            NS,
            "inbox_one_factory",
            &[("count", &total), ("name", &r.name)],
        ),
        _ => {
            let mut parts: Vec<_> = with
                .iter()
                .take(3)
                .map(|r| {
                    tf(
                        NS,
                        "inbox_in",
                        &[("count", &r.needs_you), ("name", &r.name)],
                    )
                })
                .collect();
            if with.len() > 3 {
                parts.push(tf(NS, "inbox_more", &[("count", &(with.len() - 3))]));
            }
            tf(
                NS,
                "inbox_many",
                &[("count", &total), ("list", &parts.join(", "))],
            )
        }
    };
    if let Some(oldest) = with.iter().filter_map(|r| r.needs_you_oldest_seconds).max() {
        line.push(' ');
        line.push_str(&tf(
            NS,
            "inbox_oldest",
            &[("duration", &model::duration(oldest, true))],
        ));
    }
    line
}

pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx) {
    let t = cx.t;
    let Some(repo_id) = s.factory.portfolio_repo.clone() else {
        crate::views::empty_state(ui, t, "Pick a repository.");
        return;
    };
    if let Some(c) = s.factory.want_portfolio(Some(&repo_id), PORTFOLIO_REFRESH) {
        s.send(c);
    }
    ui.ctx().request_repaint_after(PORTFOLIO_REFRESH);
    let repo_name = s
        .repo(&repo_id)
        .map(|r| r.name.clone())
        .unwrap_or_else(|| crate::i18n::t("documents", "library.filter_repository").into());
    crate::views::dashboard::page_header(ui, s, cx, "portfolio");
    let data = s
        .factory
        .portfolios
        .get(&repo_id)
        .and_then(|l| l.data.clone());
    let err = s
        .factory
        .portfolios
        .get(&repo_id)
        .and_then(|l| l.error.clone());
    let inset = if ui.available_width() < 390. {
        16.
    } else {
        48.
    };
    pane(ui, "portfolio", inset, 36., |ui| {
        card::show(ui, s, t, data.as_deref(), err.as_deref());
        let Some(p) = data else { return };
        // Keep the native details reachable without pushing the portfolio
        // table off the first screen on short windows.
        let details_id = Id::unique(("portfolio-summary", &repo_id));
        let open = ui.data(|d| d.get_temp::<bool>(details_id)).unwrap_or(false);
        ui.add_space(12.);
        if Button::ghost(&format!("Project summary · {repo_name}"))
            .icon(if open {
                "chevron-down"
            } else {
                "chevron-right"
            })
            .small()
            .max_width(ui.available_width())
            .show(ui, t)
            .clicked()
        {
            ui.data_mut(|d| d.insert_temp(details_id, !open));
        }
        if open {
            ui.add_space(8.);
            summary(ui, t, &p);
        }
        if !p.proposals.is_empty() {
            ui.add_space(16.0);
            super::proposals::list(ui, s, t, &repo_id, &p.proposals);
        }
        if !p.ended.is_empty() {
            ui.add_space(16.0);
            ended(ui, s, t, &p);
        }
    });
}

fn summary(ui: &mut Ui, t: &ThemeTokens, p: &Portfolio) {
    let (active, paused, drafts) = counts(&p.rows);
    let needs: usize = p.rows.iter().map(|r| r.needs_you).sum();
    let busy: usize = p
        .rows
        .iter()
        .filter(|r| live(r))
        .map(|r| r.workers_busy)
        .sum();
    tile_row(ui, 4, |ui, w, _| {
        tile(
            ui,
            t,
            w,
            crate::i18n::t("factory", "tile.title"),
            &p.rows.len().to_string(),
            Some((
                [
                    ("count_active", active),
                    ("count_paused", paused),
                    ("count_not_started", drafts),
                ]
                .map(|(key, n)| crate::i18n::tf("factoryPortfolio", key, &[("count", &n)]))
                .join(" · "),
                t.c.text_muted,
            )),
            |_| {},
        );
        tile(
            ui,
            t,
            w,
            "Workers busy",
            &busy.to_string(),
            Some((
                model::plural(p.ended.len(), "factory ended", "factories ended"),
                t.c.text_muted,
            )),
            |ui| {
                if busy > 0 {
                    glyph(ui, t, AgentState::Running, false);
                }
            },
        );
        tile(
            ui,
            t,
            w,
            crate::i18n::t("factoryOverview", "needs.title"),
            &needs.to_string(),
            Some((inbox_text(&waiting(&p.rows)), t.c.text_muted)),
            |ui| {
                if needs > 0 {
                    glyph(ui, t, AgentState::NeedsYou, false);
                }
            },
        );
        tile(
            ui,
            t,
            w,
            "Spend today",
            &today(p.rows.iter().map(|r| &r.today)),
            Some((
                format!("{} total", money(p.rows.iter().map(|r| r.spent_usd).sum())),
                t.c.text_muted,
            )),
            |_| {},
        );
    });
}

// Column widths at the 880 px scroll floor.
// The status gutter stays fixed. Allow for translations and a sort arrow.
const COLS: [(&str, f32, Option<Sort>); 8] = [
    ("", 44., None),
    ("col.factory", 105., Some(Sort::Name)),
    ("col.health", 162., Some(Sort::Health)),
    ("col.workers", 104., None),
    ("col.needs_you", 85., Some(Sort::Needs)),
    ("col.done", 111., None),
    ("col.spend", 149., Some(Sort::Spend)),
    ("col.per_day", 127., None),
];

fn widths(ui: &Ui) -> [f32; 8] {
    let mut widths = COLS.map(|(key, w, sort)| {
        if key.is_empty() {
            return w;
        }
        let label = tr(NS, key);
        let gap = if sort.is_some() { 22. } else { 16. };
        w.max(crate::views::dashboard::text_width(ui, label, Type::Caption.font()) + gap)
    });
    let scale = ((ui.available_width() - widths[0]) / widths[1..].iter().sum::<f32>()).max(1.);
    for w in &mut widths[1..] {
        *w *= scale;
    }
    widths[7] -= 24.;
    widths
}

fn table(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, p: &Portfolio, needs: bool) {
    let sort_id = Id::unique(("portfolio-sort", &p.repo_id));
    let (mut sort, mut desc): (Sort, bool) = ui.data(|d| d.get_temp(sort_id)).unwrap_or_default();
    let mut rows: Vec<_> = p
        .rows
        .iter()
        .filter(|r| !needs || r.needs_you > 0)
        .collect();
    if rows.is_empty() {
        panel_empty(ui, t, tr(NS, "filter_empty"));
        return;
    }
    sort_rows(&mut rows, sort, desc);
    let w = widths(ui);
    egui::ScrollArea::horizontal()
        .id_salt(("portfolio-table", &p.repo_id))
        .auto_shrink([false, true])
        .min_scrolled_width(1.)
        .show(ui, |ui| {
            ui.set_width(w.iter().sum::<f32>() + 24.);
            egui::Frame::NONE
                .inner_margin(egui::Margin::symmetric(12, 8))
                .show(ui, |ui| {
                    ui.spacing_mut().interact_size.y = 18.;
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.;
                        for (i, (name, _, key)) in COLS.iter().enumerate() {
                            let (r, resp) = ui.allocate_exact_size(
                                vec2(w[i], 18.),
                                if key.is_some() {
                                    Sense::click()
                                } else {
                                    Sense::hover()
                                },
                            );
                            if name.is_empty() {
                                continue;
                            }
                            let arrow = if *key == Some(sort) {
                                if desc { " ↓" } else { " ↑" }
                            } else {
                                ""
                            };
                            let color = if key.is_some() && resp.hovered() {
                                t.c.text_primary
                            } else {
                                t.c.text_muted
                            };
                            ui.painter().text(
                                r.left_center(),
                                egui::Align2::LEFT_CENTER,
                                format!("{}{arrow}", tr(NS, name)),
                                Type::Caption.font(),
                                color,
                            );
                            if let Some(k) = key
                                && resp
                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                    .clicked()
                            {
                                if *k == sort {
                                    desc = !desc;
                                } else {
                                    sort = *k;
                                    desc = false;
                                }
                            }
                        }
                    });
                });
            for row in &rows {
                table_row(ui, s, t, p, row, &w);
            }
            totals(ui, t, &rows, &w);
        });
    ui.data_mut(|d| d.insert_temp(sort_id, (sort, desc)));
}

fn open_overview(s: &mut AppState, r: &FactoryOverviewRow) {
    act(
        s,
        FactoryAction::OpenFactory {
            factory_id: r.factory_id.clone(),
            lead_workspace_id: r.lead_workspace_id.clone(),
            tab: FactoryTab::Overview,
        },
    );
}

fn cell<R>(ui: &mut Ui, w: f32, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.allocate_ui_with_layout(vec2(w, 20.0), Layout::top_down(Align::Min), |ui| {
        // Keep an 8 px gutter for cell text without subtracting it from
        // each column's advance. The heading and totals use the same grid.
        ui.set_width(w - 8.0);
        let result = add(ui);
        ui.set_min_width(w);
        result
    })
    .inner
}

/// Text wrapped to `width` in 20px lines.
fn wrapped(
    ui: &Ui,
    text: String,
    font: egui::FontId,
    color: egui::Color32,
    width: f32,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::single_section(
        text,
        egui::TextFormat {
            font_id: font,
            color,
            line_height: Some(20.),
            ..Default::default()
        },
    );
    job.wrap.max_width = width;
    ui.painter().layout_job(job)
}

/// "$spent / $budget" as one text, the budget faint.
fn spend_of(ui: &mut Ui, t: &ThemeTokens, spent: &str, budget: &str) {
    let format = |color| egui::TextFormat {
        font_id: mono(Type::Meta.size(), Weight::Regular),
        color,
        ..Default::default()
    };
    let mut job = egui::text::LayoutJob::default();
    job.append(spent, 0.0, format(t.c.text_primary));
    job.append(&format!(" / {budget}"), 0.0, format(t.c.text_faint));
    ui.label(job);
}

fn table_row(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    p: &Portfolio,
    r: &FactoryOverviewRow,
    w: &[f32; 8],
) {
    crate::ui::primitives::divider(ui, t.c.divider);
    let status = model::health_sentence(r.health.as_ref());
    let has_delivery = r.integration_branch.is_some() || r.pr_number.is_some();
    let has_work = p
        .working_on
        .get(&r.factory_id)
        .is_some_and(|v| !v.is_empty());
    let show_draft = r.never_started
        && !r
            .health
            .as_ref()
            .is_some_and(|h| h.kind == HealthKind::NeverStarted);
    let lines = u8::from(has_delivery) + u8::from(has_work) + u8::from(show_draft);
    let health_h = wrapped(
        ui,
        status.clone(),
        Type::Body.font(),
        t.c.text_muted,
        w[2] - 24.,
    )
    .size()
    .y;
    // A long name wraps onto a second line, as a table cell does.
    let name = wrapped(
        ui,
        r.name.clone(),
        sans(13.0, Weight::Medium),
        t.c.text_primary,
        w[1] - 24.,
    );
    let name_h = 20. * name.rows.len().clamp(1, 3) as f32;
    let height = (name_h + 18. + 16. * f32::from(lines)).max(health_h);
    let center = |ui: &mut Ui, h: f32| ui.add_space(((height - h) / 2.).max(0.));
    let resp = egui::Frame::NONE
        .inner_margin(egui::Margin::symmetric(12, 12))
        .show(ui, |ui| {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                cell(ui, w[0], |ui| {
                    ui.set_min_height(height);
                    center(ui, 20.);
                    glyph(ui, t, row_glyph(r), true);
                });
                cell(ui, w[1], |ui| {
                    center(ui, name_h + 18. + 16. * f32::from(lines));
                    let (rr, _) =
                        ui.allocate_exact_size(vec2(name.size().x, name_h), Sense::hover());
                    ui.painter().galley(
                        pos2(rr.left(), rr.center().y - name.size().y / 2.),
                        name,
                        t.c.text_primary,
                    );
                    if let Some(repo) = s.repo(&r.repository_id) {
                        super::line(ui, &repo.name, Type::Caption, t.c.text_muted, w[1] - 12.)
                            .on_hover_text(&repo.name);
                    }
                    let mut delivery = r.integration_branch.clone().unwrap_or_default();
                    if let Some(n) = r.pr_number {
                        if !delivery.is_empty() {
                            delivery.push_str(" · ");
                        }
                        delivery.push_str(&tf(NS, "pr", &[("number", &n)]));
                    }
                    if !delivery.is_empty() {
                        super::line(ui, &delivery, Type::Caption, t.c.text_muted, w[1] - 12.)
                            .on_hover_text(delivery);
                    }
                    if let Some(titles) = p.working_on.get(&r.factory_id)
                        && !titles.is_empty()
                    {
                        let shown: Vec<_> = titles.iter().take(2).cloned().collect();
                        let tasks = shown.join(", ");
                        let line = match titles.len().checked_sub(2) {
                            Some(more @ 1..) => {
                                let args = [
                                    ("tasks", &tasks as &dyn std::fmt::Display),
                                    ("count", &more),
                                ];
                                crate::i18n::tf("factoryPortfolio", "working_on_more", &args)
                            }
                            _ => crate::i18n::tf(
                                "factoryPortfolio",
                                "working_on",
                                &[("tasks", &tasks)],
                            ),
                        };
                        super::line(ui, &line, Type::Caption, t.c.text_muted, w[1] - 12.0);
                    }
                    if show_draft {
                        label(
                            ui,
                            text(
                                crate::i18n::t("common", "pr_banner_draft"),
                                Type::Caption,
                                t.c.text_dim,
                            ),
                        );
                    }
                });
                cell(ui, w[2], |ui| {
                    let color = if model::health_warns(r.health.as_ref()) {
                        t.c.accent_warning
                    } else {
                        t.c.text_muted
                    };
                    center(ui, health_h);
                    let g = wrapped(ui, status, Type::Body.font(), color, w[2] - 24.);
                    let (r, _) = ui.allocate_exact_size(g.size(), Sense::hover());
                    ui.painter().galley(r.min, g, color);
                });
                cell(ui, w[3], |ui| {
                    center(ui, 20.);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let live = live(r);
                        let busy = if live { r.workers_busy } else { 0 };
                        if r.max_workers > 0 {
                            let args = [
                                ("busy", &busy as &dyn std::fmt::Display),
                                ("max", &r.max_workers),
                            ];
                            let name = crate::i18n::tf("factoryPortfolio", "workers_aria", &args);
                            let bar = meter(ui, t, busy as f32 / r.max_workers as f32, 48.0);
                            super::named(bar, name);
                            meta(ui, format!("{busy}/{}", r.max_workers), t.c.text_primary);
                        } else {
                            meta(ui, "—", t.c.text_dim);
                        }
                    });
                });
                cell(ui, w[4], |ui| {
                    center(ui, 16.);
                    let (font, color) = if r.needs_you > 0 {
                        (mono(12.0, Weight::SemiBold), t.c.accent_warning)
                    } else {
                        (mono(12.0, Weight::Regular), t.c.text_faint)
                    };
                    label(ui, text_font(r.needs_you.to_string(), font, color));
                });
                cell(ui, w[5], |ui| {
                    center(ui, 20.);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let frac = if r.total > 0 {
                            r.done as f32 / r.total as f32
                        } else {
                            0.0
                        };
                        let args = [
                            ("done", &r.done as &dyn std::fmt::Display),
                            ("total", &r.total),
                        ];
                        let name = crate::i18n::tf("factoryPortfolio", "done_aria", &args);
                        super::named(meter(ui, t, frac, 48.0), name);
                        meta(ui, format!("{}/{}", r.done, r.total), t.c.text_primary);
                    });
                });
                cell(ui, w[6], |ui| {
                    center(ui, 38.);
                    let budget = r
                        .budget_usd
                        .filter(|b| *b > 0.)
                        .map(model::budget)
                        .unwrap_or_else(|| "—".into());
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        ui.spacing_mut().interact_size.y = 20.;
                        spend_of(ui, t, &money(r.spent_usd), &budget);
                        ui.add_space(8.);
                        if let Some(b) = r.budget_usd.filter(|b| *b > 0.0) {
                            let pct = (r.spent_usd / b * 100.0).round() as i64;
                            meta(
                                ui,
                                format!("{pct}%"),
                                if pct >= 100 {
                                    t.c.accent_warning
                                } else {
                                    t.c.text_muted
                                },
                            );
                        }
                    });
                    meta(
                        ui,
                        tf(
                            NS,
                            "today",
                            &[("amount", &today(std::iter::once(&r.today)))],
                        ),
                        t.c.text_dim,
                    );
                });
                cell(ui, w[7], |ui| {
                    center(ui, 18.);
                    super::overview::day_bars(ui, t, &r.done_per_day, 72.0, 18.0);
                });
            });
        })
        .response;
    let resp = ui
        .interact(
            resp.rect,
            Id::unique(("portfolio-row", &r.factory_id)),
            Sense::click(),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(crate::i18n::tf(
            "factoryPortfolio",
            "open_aria",
            &[("name", &(r.name))],
        ));
    if resp.hovered() {
        ui.painter()
            .rect_filled(resp.rect, 0.0, t.c.hover_bg_subtle.gamma_multiply(0.6));
    }
    if resp.clicked() {
        open_overview(s, r);
    }
    crate::ui::menu::context(&resp, t, |ui| {
        let factory_id = r.factory_id.clone();
        let cmd = match r.status {
            FactoryStatus::Active => ui
                .button(crate::i18n::t("factory", "header.pause"))
                .clicked()
                .then_some(FactoryCmd::Pause { factory_id }),
            FactoryStatus::Paused if r.never_started => ui
                .button(crate::i18n::t("factoryStart", "header.start"))
                .on_hover_text("Starting sends the lead its first brief.")
                .clicked()
                .then_some(FactoryCmd::Resume { factory_id }),
            FactoryStatus::Paused => ui
                .button(crate::i18n::t("factory", "header.resume"))
                .clicked()
                .then_some(FactoryCmd::Resume { factory_id }),
            _ => None,
        };
        if let Some(cmd) = cmd {
            act(s, FactoryAction::Run(cmd));
            ui.close();
        }
    });
}

fn worker_total(rows: &[&FactoryOverviewRow]) -> String {
    let (busy, max) = rows
        .iter()
        .filter(|r| live(r) && r.max_workers > 0)
        .fold((0, 0), |(busy, max), r| {
            (busy + r.workers_busy, max + r.max_workers)
        });
    if max > 0 {
        format!("{busy}/{max}")
    } else {
        tr(NS, "none").into()
    }
}

fn spend_total(rows: &[&FactoryOverviewRow]) -> String {
    let spent: f64 = rows.iter().map(|r| r.spent_usd).sum();
    let budget: Option<f64> = rows.iter().map(|r| r.budget_usd.filter(|b| *b > 0.)).sum();
    let cap = budget
        .map(model::budget)
        .unwrap_or_else(|| tr(NS, "none").into());
    format!("{} / {cap}", money(spent))
}

fn totals(ui: &mut Ui, t: &ThemeTokens, rows: &[&FactoryOverviewRow], w: &[f32; 8]) {
    let needs: usize = rows.iter().map(|r| r.needs_you).sum();
    let done: usize = rows.iter().map(|r| r.done).sum();
    let total: usize = rows.iter().map(|r| r.total).sum();
    crate::ui::primitives::divider(ui, t.c.divider);
    egui::Frame::NONE
        .inner_margin(egui::Margin::symmetric(12, 12))
        .show(ui, |ui| {
            ui.spacing_mut().interact_size.y = 20.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                cell(ui, w[0] + w[1] + w[2], |ui| {
                    label(ui, text(tr(NS, "totals"), Type::Caption, t.c.text_muted));
                });
                cell(ui, w[3], |ui| {
                    meta(ui, worker_total(rows), t.c.text_primary);
                });
                cell(ui, w[4], |ui| {
                    meta(
                        ui,
                        needs.to_string(),
                        if needs > 0 {
                            t.c.accent_warning
                        } else {
                            t.c.text_dim
                        },
                    );
                });
                cell(ui, w[5], |ui| {
                    meta(ui, format!("{done}/{total}"), t.c.text_primary);
                });
                cell(ui, w[6], |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        ui.spacing_mut().interact_size.y = 18.0;
                        let spend = spend_total(rows);
                        match spend.split_once(" / ") {
                            Some((spent, budget)) => {
                                meta(ui, spent.to_string(), t.c.text_primary);
                                meta(ui, format!(" / {budget}"), t.c.text_faint);
                            }
                            None => {
                                meta(ui, spend.clone(), t.c.text_primary);
                            }
                        }
                    });
                });
            });
        });
}

fn ended(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, p: &Portfolio) {
    panel(
        ui,
        t,
        crate::i18n::t("factoryOverview", "lead.state_ended"),
        Some(AgentState::Done),
        Some(p.ended.len().to_string()),
        |ui| {
            label(
                ui,
                text("Completed and archived", Type::Caption, t.c.text_muted),
            );
        },
        |ui| {
            for (i, e) in p.ended.iter().enumerate() {
                row(ui, t, i == 0, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 12.0;
                        glyph(ui, t, AgentState::Done, false);
                        let open = s.workspace(&e.lead_workspace_id).is_some()
                            && e.status == FactoryStatus::Completed;
                        if open {
                            if super::link(ui, t, &e.name, t.c.text_primary, Type::BodyStrong)
                                .clicked()
                            {
                                act(
                                    s,
                                    FactoryAction::OpenFactory {
                                        factory_id: e.factory_id.clone(),
                                        lead_workspace_id: e.lead_workspace_id.clone(),
                                        tab: FactoryTab::Report,
                                    },
                                );
                            }
                        } else {
                            label(ui, text(&e.name, Type::BodyStrong, t.c.text_muted));
                        }
                        super::pill(
                            ui,
                            t,
                            model::status_label(e.status),
                            super::status_tone(e.status),
                        );
                        meta(ui, format!("{}/{} done", e.done, e.total), t.c.text_muted);
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            meta(
                                ui,
                                crate::format::format_timestamp_short(&e.updated_at),
                                t.c.text_faint,
                            );
                        });
                    });
                });
            }
        },
    );
    let _ = (pos2, Stroke::NONE);
}

#[cfg(test)]
pub(crate) mod tests;
