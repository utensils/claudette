//! The Overview tab: pulse, tiles, the
//! stage pipeline, Needs you | Lead, stall diagnostics, Working now, and
//! Up next | Finished.

use egui::{Id, Ui, vec2};

use claudette::model::factory_overview::{NeedItem, NeedKind, WaitsOn};
use claudette::model::{DeliveryMode, FactoryStatus, StallAction, StallInfo, TaskStage};

use crate::backend::factory::{FactoryCmd, Snapshot};
use crate::factory_state::{FactoryAction, FactoryTab};
use crate::state::{Action, AppState};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono};
use crate::ui::agent_status::AgentState;
use crate::ui::primitives::{Button, label, text};
use crate::views::Cx;

use super::tile_heights::TileHeights;
use super::{
    act, chip, glyph, line, meta, meter, model, pane, panel, panel_empty, para, row, text_area,
    tile_row, two_cols,
};

pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx, factory_id: &str) {
    let t = cx.t;
    let Some(snap) = s.factory.snapshot(factory_id).cloned() else {
        super::loading_or_error(ui, t, s, factory_id);
        return;
    };
    pane(ui, "overview", 16.0, 16.0, |ui| {
        if let Some(e) = s
            .factory
            .snapshots
            .get(factory_id)
            .and_then(|l| l.error.clone())
        {
            para(
                ui,
                crate::i18n::tf("factoryOverview", "load_error", &[("message", &(e))]),
                Type::Body,
                t.c.status_stopped,
            );
            ui.add_space(12.0);
        }
        pulse(ui, t, &snap);
        ui.add_space(20.0);
        tiles(ui, t, &snap);
        ui.add_space(20.0);
        two_cols(
            ui,
            s,
            1.25 / 2.25,
            1100.0,
            |ui, s| needs_you(ui, s, t, &snap),
            |ui, s| lead(ui, s, t, &snap),
        );
        ui.add_space(20.0);
        stalls(ui, s, t, &snap);
        working_now(ui, s, t, &snap);
        ui.add_space(20.0);
        two_cols(
            ui,
            s,
            1.25 / 2.25,
            1100.0,
            |ui, s| up_next(ui, s, t, &snap),
            |ui, s| finished(ui, s, t, &snap),
        );
        // The pipeline stays below the Overview's charts.
        ui.add_space(20.0);
        pipeline(ui, s, t, &snap);
    });
}

fn ended(snap: &Snapshot) -> bool {
    matches!(
        snap.factory.status,
        FactoryStatus::Completed | FactoryStatus::Archived
    )
}

fn pulse(ui: &mut Ui, t: &ThemeTokens, snap: &Snapshot) {
    let (state, title, sub) = model::pulse(&snap.overview, ended(snap));
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 16.0;
        glyph(ui, t, state, true);
        ui.vertical(|ui| {
            label(ui, text(title, Type::Title, t.c.text_primary));
            para(ui, sub, Type::Body, t.c.text_muted);
        });
    });
}

fn tiles(ui: &mut Ui, t: &ThemeTokens, snap: &Snapshot) {
    let o = &snap.overview;
    let queued = o
        .up_next
        .iter()
        .filter(|n| matches!(n.waits_on, WaitsOn::Slot))
        .count();
    let columns = if ui.available_width() <= 1100. { 2 } else { 4 };
    let id = Id::unique(("overview-tiles", &snap.factory.id));
    tile_row(ui, columns, |ui, w, per_row| {
        let mut heights = TileHeights::load(ui, id, per_row);
        // Workers
        let ctx = match &o.full_since {
            Some(since) => {
                let clock = crate::format::format_timestamp_short(since);
                if queued > 0 {
                    crate::i18n::tf(
                        "factoryOverview",
                        "tiles.workers_full_queued",
                        &[("count", &(queued)), ("time", &clock)],
                    )
                } else {
                    crate::i18n::tf(
                        "factoryOverview",
                        "tiles.workers_full",
                        &[("time", &(clock))],
                    )
                }
            }
            None => crate::i18n::tf(
                "factoryOverview",
                "tiles.workers_free",
                &[("count", &(o.capacity_left.max(0)))],
            ),
        };
        chart_tile(
            ui,
            t,
            w,
            crate::i18n::t("factoryOverview", "tiles.workers"),
            &format!("{} / {}", o.workers_busy, o.max_workers),
            Some((ctx, t.c.text_muted)),
            &mut heights,
            |_| {},
            |_| {},
        );
        // Done
        let ctx = (o.total > 0).then(|| {
            let n = &o.pace.done_today as &dyn std::fmt::Display;
            let c = match o.pace.median_to_ready_seconds {
                Some(m) => crate::i18n::tf(
                    "factoryOverview",
                    "tiles.done_today_median",
                    &[("count", n), ("median", &model::duration(m, true))],
                ),
                None => crate::i18n::tf("factoryOverview", "tiles.done_today", &[("count", n)]),
            };
            (c, t.c.text_muted)
        });
        let frac = if o.total > 0 {
            o.done as f32 / o.total as f32
        } else {
            0.0
        };
        chart_tile(
            ui,
            t,
            w,
            crate::i18n::t("factory", "stage.done"),
            &format!("{} / {}", o.done, o.total),
            ctx,
            &mut heights,
            |ui| {
                if o.total > 0 {
                    // What is left beside the number in a narrow tile.
                    let room = ui.available_width().min(90.0);
                    if room >= 16.0 {
                        meter(ui, t, frac, room);
                    }
                }
            },
            |ui| spark_bars(ui, t, &o.pace.done_per_day),
        );
        // Spend
        let sp = &o.spend;
        let ctx = match (sp.projected_usd, sp.budget_usd) {
            (Some(p), Some(b)) if sp.over_budget => Some((
                crate::i18n::tf(
                    "factoryOverview",
                    "tiles.spend_over",
                    &[
                        ("projected", &(model::usd(p))),
                        ("budget", &(model::usd(b))),
                    ],
                ),
                t.c.accent_warning,
            )),
            (Some(p), _) => Some((
                crate::i18n::tf(
                    "factoryOverview",
                    "tiles.spend_pace",
                    &[("projected", &(model::usd(p)))],
                ),
                t.c.text_muted,
            )),
            (None, Some(b)) => Some((
                crate::i18n::tf(
                    "factoryOverview",
                    "tiles.spend_budget",
                    &[("budget", &(model::usd(b)))],
                ),
                t.c.text_muted,
            )),
            (None, None) => None,
        };
        let metric = if sp.spent_usd > 0.0 {
            model::usd(sp.spent_usd)
        } else {
            "–".into()
        };
        let mut hours: Vec<_> = snap.insights.spend_by_hour.iter().collect();
        hours.sort_by(|a, b| a.hour.cmp(&b.hour));
        let series: Vec<f64> = hours
            .iter()
            .scan(0.0, |total, p| {
                *total += p.totals.cost;
                Some(*total)
            })
            .collect();
        chart_tile(
            ui,
            t,
            w,
            crate::i18n::t("factory", "dashboard.spend"),
            &metric,
            ctx,
            &mut heights,
            |_| {},
            |ui| spark_line(ui, t, &series),
        );
        // Waiting on you (excluding the budget item)
        let needs: Vec<&NeedItem> = o.needs_you.iter().filter(|n| !n.budget_reached).collect();
        let oldest = needs.iter().map(|n| n.waiting_seconds).max();
        let blocks: usize = needs.iter().map(|n| n.unblocks).sum();
        let ctx = match oldest {
            None => crate::i18n::t("factoryOverview", "tiles.waiting_none").to_string(),
            Some(o) if blocks > 0 => crate::i18n::tf(
                "factoryOverview",
                "tiles.waiting_oldest_blocks",
                &[("count", &(blocks)), ("oldest", &model::duration(o, true))],
            ),
            Some(o) => crate::i18n::tf(
                "factoryOverview",
                "tiles.waiting_oldest",
                &[("oldest", &(model::duration(o, true)))],
            ),
        };
        chart_tile(
            ui,
            t,
            w,
            crate::i18n::t("factory", "card.stall.waiting_on_owner"),
            &needs.len().to_string(),
            Some((ctx, t.c.text_muted)),
            &mut heights,
            |ui| {
                if !needs.is_empty() {
                    glyph(ui, t, AgentState::NeedsYou, true);
                }
            },
            |_| {},
        );
        heights.store(ui);
    });
}

/// A stat tile with a chart between the metric and its context line, and an
/// optional 90px meter at the metric's right.
#[allow(clippy::too_many_arguments)]
fn chart_tile(
    ui: &mut Ui,
    t: &ThemeTokens,
    width: f32,
    caption: &str,
    metric: &str,
    context: Option<(String, egui::Color32)>,
    heights: &mut TileHeights,
    trailing: impl FnOnce(&mut Ui),
    chart: impl FnOnce(&mut Ui),
) {
    let layout = egui::Layout::top_down(egui::Align::Min);
    ui.allocate_ui_with_layout(vec2(width, 0.0), layout, |ui| {
        crate::ui::primitives::surface(ui, t, crate::ui::primitives::Level::Raised, 16.0, |ui| {
            ui.set_width(width - 34.0);
            ui.spacing_mut().item_spacing.y = 8.0;
            label(ui, text(caption, Type::Caption, t.c.text_muted));
            ui.horizontal(|ui| {
                label(ui, text(metric, Type::Metric, t.c.text_primary));
                // `justify-content: space-between`
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), trailing);
            });
            chart(ui);
            if let Some((c, color)) = context {
                para(ui, c, Type::Caption, color);
            }
            heights.stretch(ui);
        });
    });
}

/// `Sparkline kind="bars"`: 72×20, the last bar highlighted.
fn spark_bars(ui: &mut Ui, t: &ThemeTokens, values: &[i64]) {
    let max = values.iter().copied().max().unwrap_or(0);
    if values.len() < 2 || max <= 0 {
        return;
    }
    let (rect, _) = ui.allocate_exact_size(vec2(72.0, 20.0), egui::Sense::hover());
    let n = values.len() as f32;
    let w = (72.0 - 2.0 * (n - 1.0)) / n;
    for (i, v) in values.iter().enumerate() {
        let h = (*v as f32 / max as f32 * 20.0).max(1.0);
        let x = rect.left() + i as f32 * (w + 2.0);
        let color = if i + 1 == values.len() {
            t.c.data_highlight
        } else {
            t.c.data_base
        };
        ui.painter().rect_filled(
            egui::Rect::from_min_max(
                egui::pos2(x, rect.bottom() - h),
                egui::pos2(x + w, rect.bottom()),
            ),
            0.0,
            color,
        );
    }
}

/// `Sparkline kind="line"`: 120×28, a square on the last point.
fn spark_line(ui: &mut Ui, t: &ThemeTokens, values: &[f64]) {
    let max = values.iter().copied().fold(0.0, f64::max);
    if values.len() < 2 || max <= 0.0 {
        return;
    }
    let (rect, _) = ui.allocate_exact_size(vec2(120.0, 28.0), egui::Sense::hover());
    let points: Vec<egui::Pos2> = values
        .iter()
        .enumerate()
        .map(|(i, v)| {
            egui::pos2(
                rect.left() + 2.0 + i as f32 / (values.len() - 1) as f32 * 116.0,
                rect.bottom() - 2.0 - (*v / max) as f32 * 24.0,
            )
        })
        .collect();
    let last = points[points.len() - 1];
    ui.painter()
        .line(points, egui::Stroke::new(1.5, t.c.data_base));
    ui.painter().rect_filled(
        egui::Rect::from_center_size(last, vec2(4.0, 4.0)),
        0.0,
        t.c.data_highlight,
    );
}

/// The portfolio keeps the 1px stubs even for seven empty days.
pub(super) fn day_bars(ui: &mut Ui, t: &ThemeTokens, days: &[i64], w: f32, h: f32) {
    let (rect, resp) = ui.allocate_exact_size(vec2(w, h), egui::Sense::hover());
    let values: Vec<String> = days.iter().map(i64::to_string).collect();
    let values = values.join(", ");
    let name = crate::i18n::tf("factoryPortfolio", "per_day_aria", &[("values", &values)]);
    super::named(resp, name);
    let max = days.iter().copied().max().unwrap_or(1).max(1) as f32;
    let n = days.len().max(1) as f32;
    let gap = 1.5;
    let bw = (w - gap * (n - 1.0)) / n;
    for (i, d) in days.iter().enumerate() {
        let bh = if *d <= 0 {
            1.0
        } else {
            ((*d as f32 / max) * h).max(2.0)
        };
        let x = rect.left() + i as f32 * (bw + gap);
        ui.painter().rect_filled(
            egui::Rect::from_min_max(
                egui::pos2(x, rect.bottom() - bh),
                egui::pos2(x + bw, rect.bottom()),
            ),
            1.0,
            t.c.data_base,
        );
    }
}

/// The deterministic stage pipeline: backlog → in flight → in review →
/// awaiting you → done, each with its count; click jumps to the board.
fn pipeline(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, snap: &Snapshot) {
    let cols = model::board_columns(&snap.status);
    let total: usize = cols.iter().map(|c| c.total).sum::<usize>().max(1);
    let w = ui.available_width();
    let per_row = (((w + 6.) / 102.).floor() as usize).clamp(1, cols.len().max(1));
    let rows = cols.len().div_ceil(per_row);
    let (rect, _) = ui.allocate_exact_size(vec2(w, rows as f32 * 50. - 6.), egui::Sense::hover());
    for (i, c) in cols.iter().enumerate() {
        let row = i / per_row;
        let count = per_row.min(cols.len() - row * per_row);
        let seg_w = (w + 6.) / count as f32 - 6.;
        let r = egui::Rect::from_min_size(
            egui::pos2(
                rect.left() + (i % per_row) as f32 * (seg_w + 6.),
                rect.top() + row as f32 * 50.,
            ),
            vec2(seg_w, 44.0),
        );
        let resp = ui
            .interact(
                r,
                Id::unique(("pipeline", i, &snap.factory.id)),
                egui::Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let bg = if resp.hovered() {
            t.c.hover_bg
        } else {
            t.c.hover_bg_subtle
        };
        ui.painter().rect(
            r,
            crate::ui::primitives::radius(t.radii.md),
            bg,
            egui::Stroke::new(1.0, t.c.divider),
            egui::StrokeKind::Inside,
        );
        let g =
            ui.painter()
                .layout_no_wrap(c.title.to_string(), Type::Caption.font(), t.c.text_muted);
        ui.painter().galley(
            egui::pos2(r.left() + 10.0, r.top() + 6.0),
            g,
            t.c.text_muted,
        );
        let n = ui.painter().layout_no_wrap(
            c.total.to_string(),
            mono(13.0, Weight::SemiBold),
            t.c.text_primary,
        );
        ui.painter().galley(
            egui::pos2(r.left() + 10.0, r.top() + 22.0),
            n,
            t.c.text_primary,
        );
        if c.workers > 0 {
            let full = crate::i18n::tf("factory", "column.workers", &[("count", &(c.workers))]);
            let wg = ui.painter().layout_no_wrap(
                if seg_w < 118. {
                    format!("{} active", c.workers)
                } else {
                    full
                },
                mono(11.0, Weight::Regular),
                t.c.text_dim,
            );
            ui.painter().galley(
                egui::pos2(r.right() - 10.0 - wg.size().x, r.top() + 24.0),
                wg,
                t.c.text_dim,
            );
        }
        // Share of all tasks, as a 2px bar along the bottom.
        let frac = c.total as f32 / total as f32;
        if frac > 0.0 {
            ui.painter().rect_filled(
                egui::Rect::from_min_size(
                    egui::pos2(r.left() + 1.0, r.bottom() - 3.0),
                    vec2((r.width() - 2.0) * frac, 2.0),
                ),
                1.0,
                t.c.data_base,
            );
        }
        if resp.clicked() {
            act(
                s,
                FactoryAction::SetTab {
                    factory_id: snap.factory.id.clone(),
                    tab: FactoryTab::Board,
                },
            );
        }
    }
}

fn needs_you(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, snap: &Snapshot) {
    let o = &snap.overview;
    let fid = snap.factory.id.clone();
    let items: Vec<NeedItem> = o.needs_you.clone();
    let shown: Vec<&NeedItem> = items.iter().filter(|n| !n.budget_reached).collect();
    panel(
        ui,
        t,
        crate::i18n::t("factoryOverview", "needs.title"),
        Some(AgentState::NeedsYou),
        Some(shown.len().to_string()),
        |ui| {
            label(
                ui,
                text(
                    crate::i18n::t("factoryOverview", "needs.note"),
                    Type::Caption,
                    t.c.text_muted,
                ),
            );
        },
        |ui| {
            if snap.status.budget_wakes_held {
                row(ui, t, true, |ui| {
                    super::frame::budget_held(ui, t, snap, "owner.budget_held")
                });
            }
            if shown.is_empty() {
                panel_empty(ui, t, crate::i18n::t("factoryOverview", "needs.empty"));
                return;
            }
            let first_approval = shown.iter().position(|n| n.kind == NeedKind::Approval);
            for (i, n) in shown.iter().enumerate() {
                row(ui, t, i == 0 && !snap.status.budget_wakes_held, |ui| {
                    need_row(ui, s, t, snap, &fid, n, first_approval == Some(i));
                });
            }
            let blocked: Vec<_> = o
                .up_next
                .iter()
                .filter_map(|n| match &n.waits_on {
                    WaitsOn::Blocked { reason } => Some(reason.clone()),
                    _ => None,
                })
                .collect();
            if let Some(first) = blocked.first() {
                row(ui, t, false, |ui| {
                    let s = crate::i18n::tf(
                        "factoryOverview",
                        "needs.outside",
                        &[("count", &blocked.len()), ("reason", &first)],
                    );
                    para(ui, s, Type::Caption, t.c.text_muted);
                });
            }
        },
    );
}

fn need_row(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    snap: &Snapshot,
    fid: &str,
    n: &NeedItem,
    primary: bool,
) {
    let title = n
        .task_title
        .clone()
        .unwrap_or_else(|| crate::i18n::t("factoryOverview", "needs.untitled").into());
    let key = format!("{fid}:need:{}", n.event_id.unwrap_or(-1));
    let w = ui.available_width();
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing = vec2(12.0, 0.0);
        ui.allocate_ui_with_layout(
            vec2(w - 110.0, 0.0),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_width(w - 110.0);
                ui.spacing_mut().item_spacing.y = 4.0;
                match n.kind {
                    NeedKind::Approval => {
                        task_link(
                            ui,
                            s,
                            t,
                            fid,
                            n.task_id.as_deref(),
                            &crate::i18n::tf(
                                "factoryOverview",
                                "needs.approve_title",
                                &[("title", &(title))],
                            ),
                        );
                        if let Some(r) = &n.review {
                            let mut d = if r.blocking == 0 {
                                crate::i18n::tf(
                                    "factoryOverview",
                                    "needs.review_clean",
                                    &[("count", &(r.reviewers))],
                                )
                            } else {
                                crate::i18n::tf(
                                    "factoryOverview",
                                    "needs.review_blocking",
                                    &[("count", &(r.reviewers)), ("blocking", &r.blocking)],
                                )
                            };
                            if n.merge_after_approval
                                && snap.factory.delivery_mode != DeliveryMode::IntegrationBranch
                            {
                                d.push(' ');
                                d.push_str(crate::i18n::t("factoryOverview", "needs.merge_note"));
                            }
                            para(ui, d, Type::Caption, t.c.text_muted);
                        }
                        approval_controls(ui, s, t, fid, n, primary, &key);
                    }
                    NeedKind::Question => {
                        task_link(
                            ui,
                            s,
                            t,
                            fid,
                            n.task_id.as_deref(),
                            &crate::i18n::tf(
                                "factoryOverview",
                                "needs.question_title",
                                &[("title", &(title))],
                            ),
                        );
                        para(ui, n.summary.clone(), Type::Caption, t.c.text_muted);
                        if Button::new(crate::i18n::t("factory", "card.action.open_session"))
                            .small()
                            .show(ui, t)
                            .clicked()
                        {
                            match &n.chat_session_id {
                                Some(cs) => act(s, FactoryAction::OpenSessionById(cs.clone())),
                                None => s.toasts.push(
                                    crate::backend::ToastKind::Info,
                                    crate::i18n::t("factoryDetail", "header.no_session"),
                                ),
                            }
                        }
                    }
                    NeedKind::Action => {
                        para(ui, n.summary.clone(), Type::BodyStrong, t.c.text_primary);
                        if n.task_title.is_some() {
                            para(
                                ui,
                                crate::i18n::tf(
                                    "factoryOverview",
                                    "needs.action_task",
                                    &[("title", &(title))],
                                ),
                                Type::Caption,
                                t.c.text_muted,
                            );
                        }
                        action_controls(ui, s, t, fid, n, &key);
                    }
                }
            },
        );
        ui.vertical(|ui| {
            meta(ui, model::duration(n.waiting_seconds, true), t.c.text_dim);
            if n.unblocks > 0 {
                let args = [("count", &n.unblocks as &dyn std::fmt::Display)];
                let line = crate::i18n::tf("factoryOverview", "needs.unblocks", &args);
                meta(ui, line, t.c.text_dim);
            }
        });
    });
}

pub fn task_link(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    fid: &str,
    task: Option<&str>,
    title: &str,
) {
    match task {
        Some(id) => {
            if super::link(ui, t, title, t.c.text_primary, Type::BodyStrong).clicked() {
                act(
                    s,
                    FactoryAction::OpenTask {
                        factory_id: fid.to_string(),
                        task_id: id.to_string(),
                    },
                );
            }
        }
        None => {
            label(ui, text(title, Type::BodyStrong, t.c.text_primary));
        }
    }
}

/// Approval controls (overview variant): Approve / Request changes / Open PR.
fn approval_controls(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    fid: &str,
    n: &NeedItem,
    primary: bool,
    key: &str,
) {
    let mut note = s.factory.notes.remove(key).unwrap_or_default();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        let label = if n.merge_after_approval {
            crate::i18n::t("factory", "approval.approve_merge")
        } else {
            crate::i18n::t("factory", "approval.approve")
        };
        let b = if primary {
            Button::primary(label)
        } else {
            Button::new(label)
        };
        if let Some(action_id) = n.event_id
            && b.small().show(ui, t).clicked()
        {
            act(
                s,
                FactoryAction::Run(FactoryCmd::CompleteAction {
                    factory_id: fid.to_string(),
                    action_id,
                    note: None,
                }),
            );
        }
        if !note.open
            && Button::new(crate::i18n::t("factory", "approval.request_changes"))
                .small()
                .show(ui, t)
                .clicked()
        {
            note.open = true;
        }
        if let Some(url) = &n.pr_url
            && Button::new(crate::i18n::t("factoryOverview", "needs.open_pr"))
                .small()
                .show(ui, t)
                .clicked()
        {
            s.act(Action::OpenUrl(url.clone()));
        }
    });
    if note.open {
        ui.add_space(4.0);
        let w = ui.available_width();
        text_area(
            ui,
            t,
            &mut note.text,
            crate::i18n::t("factoryOverview", "needs.changes_placeholder"),
            Id::unique(key),
            3,
            w,
        );
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if Button::new(crate::i18n::t("factory", "common.cancel"))
                .small()
                .show(ui, t)
                .clicked()
            {
                note = Default::default();
            }
            let ok = !note.text.trim().is_empty();
            if let Some(task_id) = n.task_id.clone()
                && Button::new(crate::i18n::t("factoryOverview", "needs.send_changes"))
                    .small()
                    .enabled(ok)
                    .show(ui, t)
                    .clicked()
            {
                act(
                    s,
                    FactoryAction::Run(FactoryCmd::RequestChanges {
                        factory_id: fid.to_string(),
                        task_id,
                        note: note.text.trim().to_string(),
                    }),
                );
            }
        });
    }
    if note.open || !note.text.is_empty() {
        s.factory.notes.insert(key.to_string(), note);
    }
}

/// Owner-action row: Mark done / Add a note.
fn action_controls(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    fid: &str,
    n: &NeedItem,
    key: &str,
) {
    let Some(action_id) = n.event_id else {
        return;
    };
    let mut note = s.factory.notes.remove(key).unwrap_or_default();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        if Button::new(crate::i18n::t("factoryOverview", "needs.mark_done"))
            .small()
            .show(ui, t)
            .clicked()
        {
            act(
                s,
                FactoryAction::Run(FactoryCmd::CompleteAction {
                    factory_id: fid.to_string(),
                    action_id,
                    note: None,
                }),
            );
        }
        if !note.open
            && Button::ghost(crate::i18n::t("factoryOverview", "needs.add_note"))
                .small()
                .show(ui, t)
                .clicked()
        {
            note.open = true;
        }
    });
    if note.open {
        ui.add_space(4.0);
        let w = ui.available_width();
        text_area(
            ui,
            t,
            &mut note.text,
            crate::i18n::t("factoryOverview", "needs.note_placeholder"),
            Id::unique(key),
            3,
            w,
        );
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if Button::new(crate::i18n::t("factory", "common.cancel"))
                .small()
                .show(ui, t)
                .clicked()
            {
                note = Default::default();
            }
            if Button::new(crate::i18n::t("factoryOverview", "needs.send_note"))
                .small()
                .show(ui, t)
                .clicked()
            {
                act(
                    s,
                    FactoryAction::Run(FactoryCmd::CompleteAction {
                        factory_id: fid.to_string(),
                        action_id,
                        note: Some(note.text.trim().to_string()).filter(|x| !x.is_empty()),
                    }),
                );
            }
        });
    }
    if note.open || !note.text.is_empty() {
        s.factory.notes.insert(key.to_string(), note);
    }
}

fn lead(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, snap: &Snapshot) {
    let (state_text, state) = model::lead_line(&snap.status, &snap.overview);
    let lane = &snap.overview.lead;
    let agent = model::agent_label(lane.backend_id.as_deref(), lane.model.as_deref());
    super::panel_with_icon(
        ui,
        t,
        crate::i18n::t("factory", "role_kind.lead"),
        None,
        Some("chat"),
        None,
        |ui| {
            label(
                ui,
                text(format!(" · {agent}"), Type::Caption, t.c.text_muted),
            );
            label(
                ui,
                text(capitalise(state_text), Type::Caption, t.c.text_muted),
            );
            glyph(ui, t, state, false);
        },
        |ui| {
            if let Some(stall) = &snap.status.lead_stall {
                row(ui, t, true, |ui| {
                    para(
                        ui,
                        crate::i18n::t("factoryOverview", "lead.stalled"),
                        Type::Body,
                        t.c.accent_warning,
                    );
                    para(
                        ui,
                        model::stall_sentence(stall, None),
                        Type::Caption,
                        t.c.text_muted,
                    );
                });
            }
            let decisions =
                super::lead_decisions::newest_first(&snap.overview, &snap.status.recent_decisions);
            if decisions.is_empty() {
                panel_empty(
                    ui,
                    t,
                    crate::i18n::t("factoryOverview", "lead.no_decisions"),
                );
            } else {
                if snap.status.lead_stall.is_some() {
                    crate::ui::primitives::divider(ui, t.c.divider);
                }
                super::lead_decisions::show(ui, t, &snap.factory.id, &decisions);
            }
            row(ui, t, false, |ui| {
                super::lead_ask::show(ui, s, t, snap);
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if Button::new("Open lead chat")
                        .small()
                        .icon("chat")
                        .show(ui, t)
                        .clicked()
                    {
                        act(
                            s,
                            FactoryAction::SetTab {
                                factory_id: snap.factory.id.clone(),
                                tab: FactoryTab::Chat,
                            },
                        );
                    }
                    if snap.status.lead_wakes_held {
                        para(
                            ui,
                            crate::i18n::t("factoryOverview", "lead.held_hint"),
                            Type::Caption,
                            t.c.text_muted,
                        );
                    }
                });
            });
        },
    );
}

fn capitalise(s: &str) -> String {
    model::role_label(s)
}

/// Stall diagnostics: every stalled task with its cause and recovery.
fn stalls(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, snap: &Snapshot) {
    let stalled: Vec<_> = snap
        .status
        .stages
        .iter()
        .flat_map(|c| c.tasks.iter().map(move |t| (c.stage, t)))
        .filter(|(stage, t)| *stage != TaskStage::Done && t.stall.is_some())
        .map(|(stage, t)| (stage, t.clone()))
        .collect();
    if stalled.is_empty() {
        return;
    }
    panel(
        ui,
        t,
        "Stalls",
        Some(AgentState::Stopped),
        Some(stalled.len().to_string()),
        |ui| {
            label(
                ui,
                text("Cause · suggested recovery", Type::Caption, t.c.text_muted),
            );
        },
        |ui| {
            for (i, (stage, task)) in stalled.iter().enumerate() {
                let Some(stall) = &task.stall else { continue };
                row(ui, t, i == 0, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        task_link(ui, s, t, &snap.factory.id, Some(&task.id), &task.title);
                        chip(ui, t, model::stage_label(*stage));
                    });
                    ui.add_space(4.0);
                    let holder = holder_title(snap, stall);
                    para(
                        ui,
                        model::stall_sentence(stall, holder.as_deref()),
                        Type::Caption,
                        t.c.accent_warning,
                    );
                    stall_controls(ui, s, t, snap, &task.id, stall);
                });
            }
        },
    );
    ui.add_space(20.0);
}

pub fn holder_title(snap: &Snapshot, stall: &StallInfo) -> Option<String> {
    stall
        .detail
        .holder_task_id
        .as_deref()
        .and_then(|id| snap.task(id))
        .map(|t| t.title.clone())
}

/// The session a stall's "Open session" shows, the run's standing in for what
/// the stall does not name; `None` when its workspace is not open here.
fn stall_session(
    s: &AppState,
    stall: &StallInfo,
    run: Option<&claudette::model::FactoryRun>,
) -> Option<(String, Option<String>)> {
    let d = &stall.detail;
    let ws = d
        .workspace_id
        .clone()
        .or_else(|| run.and_then(|r| r.workspace_id.clone()))?;
    s.workspace(&ws)?;
    let chat = d
        .session_id
        .clone()
        .or_else(|| run.and_then(|r| r.chat_session_id.clone()));
    Some((ws, chat))
}

/// The one-click recoveries (open the session, nudge,
/// stop or resume the run, start the task over); the rest as suggestions.
pub fn stall_controls(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    snap: &Snapshot,
    task_id: &str,
    stall: &StallInfo,
) {
    ui.add_space(4.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 4.0);
        for a in &stall.actions {
            match a {
                StallAction::OpenSession => {
                    if Button::new(crate::i18n::t("factory", "card.action.open_session"))
                        .small()
                        .show(ui, t)
                        .clicked()
                    {
                        let run = stall.detail.run_id.as_deref().and_then(|id| snap.run(id));
                        match stall_session(s, stall, run) {
                            Some((workspace_id, chat_session_id)) => act(
                                s,
                                FactoryAction::OpenSession {
                                    workspace_id,
                                    chat_session_id,
                                },
                            ),
                            None => s.toasts.push(
                                crate::backend::ToastKind::Info,
                                crate::i18n::t("factoryOverview", "stall.no_session"),
                            ),
                        }
                    }
                }
                StallAction::Restart => {
                    if Button::new("Restart task").small().show(ui, t).clicked() {
                        s.confirm = Some(crate::ui::modal::Confirm {
                            title: "Start this task over?".into(),
                            body: "The task goes back to the backlog and its workspace is \
                                   detached (kept with its branch)."
                                .into(),
                            confirm: "Restart".into(),
                            danger: true,
                            action: Action::Factory(FactoryAction::Run(FactoryCmd::RestartTask {
                                factory_id: snap.factory.id.clone(),
                                task_id: task_id.to_string(),
                                reason: format!(
                                    "Restarted by the owner: {}",
                                    model::stall_sentence(stall, None)
                                ),
                            })),
                        });
                    }
                }
                StallAction::AnswerOwnerAction | StallAction::Approve => {
                    if Button::new(crate::i18n::t("factory", "card.action.answer"))
                        .small()
                        .show(ui, t)
                        .clicked()
                    {
                        act(
                            s,
                            FactoryAction::OpenTask {
                                factory_id: snap.factory.id.clone(),
                                task_id: task_id.to_string(),
                            },
                        );
                    }
                }
                StallAction::Nudge if stall.detail.run_id.is_some() => {
                    if Button::new(crate::i18n::t("factory", "card.action.nudge"))
                        .small()
                        .show(ui, t)
                        .clicked()
                    {
                        act(
                            s,
                            FactoryAction::Run(FactoryCmd::NudgeRun {
                                factory_id: snap.factory.id.clone(),
                                run_id: stall.detail.run_id.clone().unwrap_or_default(),
                            }),
                        );
                    }
                }
                StallAction::Stop if stall.detail.run_id.is_some() => {
                    if Button::new(crate::i18n::t("factoryOverview", "stall.stop_yes"))
                        .small()
                        .show(ui, t)
                        .clicked()
                    {
                        s.confirm = Some(crate::ui::modal::Confirm {
                            title: crate::i18n::t("factoryOverview", "stall.stop_confirm").into(),
                            body: "The agent is stopped and the run settles as stopped. The \
                                   lead is told and decides what happens next."
                                .into(),
                            confirm: crate::i18n::t("factory", "card.action.stop").into(),
                            danger: true,
                            action: Action::Factory(FactoryAction::Run(FactoryCmd::StopRun {
                                factory_id: snap.factory.id.clone(),
                                run_id: stall.detail.run_id.clone().unwrap_or_default(),
                                reason: None,
                            })),
                        });
                    }
                }
                StallAction::Resume if stall.detail.resume_run_id.is_some() => {
                    if Button::new(crate::i18n::t("factory", "header.resume"))
                        .small()
                        .show(ui, t)
                        .clicked()
                    {
                        act(
                            s,
                            FactoryAction::Run(FactoryCmd::ResumeRun {
                                factory_id: snap.factory.id.clone(),
                                run_id: stall.detail.resume_run_id.clone().unwrap_or_default(),
                                note: None,
                            }),
                        );
                    }
                }
                other => {
                    if let Some(sugg) = model::stall_suggestion(*other) {
                        label(ui, text(sugg, Type::Caption, t.c.text_dim));
                    }
                }
            }
        }
    });
}

fn working_now(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, snap: &Snapshot) {
    let o = &snap.overview;
    let fid = snap.factory.id.clone();
    panel(
        ui,
        t,
        crate::i18n::t("factoryOverview", "working.title"),
        Some(if o.lanes_busy > 0 {
            AgentState::Running
        } else {
            AgentState::Idle
        }),
        Some(format!("{} of {}", o.lanes_busy, o.max_workers)),
        |ui| {
            label(
                ui,
                text(
                    crate::i18n::t("factoryOverview", "working.note"),
                    Type::Caption,
                    t.c.text_muted,
                ),
            );
        },
        |ui| {
            if o.lanes.is_empty() {
                panel_empty(ui, t, "No worker slots.");
            }
            for (i, lane) in o.lanes.iter().enumerate() {
                row(ui, t, i == 0, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 12.0;
                        let (r, _) = ui.allocate_exact_size(vec2(20.0, 18.0), egui::Sense::hover());
                        let g = ui.painter().layout_no_wrap(
                            (lane.slot + 1).to_string(),
                            mono(11.0, Weight::Regular),
                            t.c.text_dim,
                        );
                        ui.painter().galley(r.left_top(), g, t.c.text_dim);
                        let Some(run) = &lane.run else {
                            glyph(ui, t, AgentState::Idle, false);
                            label(ui, text(crate::i18n::t("factoryOverview", "working.free"), Type::Body, t.c.text_dim));
                            return;
                        };
                        glyph(ui, t, model::run_glyph(run.status), true);
                        let w = ui.available_width() - 170.0;
                        ui.allocate_ui_with_layout(
                            vec2(w, 0.0),
                            egui::Layout::top_down(egui::Align::Min),
                            |ui| {
                                ui.set_width(w);
                                ui.spacing_mut().item_spacing.y = 2.0;
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 8.0;
                                    let title = run.task_title.clone().unwrap_or_default();
                                    task_link(ui, s, t, &fid, run.task_id.as_deref(), &title);
                                    let role = match run.review_round {
                                        Some(n) => crate::i18n::tf("factoryOverview", "working.review_round", &[("round", &(n))]),
                                        None if run.role_label.is_empty() => {
                                            model::role_label(&run.role)
                                        }
                                        None => run.role_label.clone(),
                                    };
                                    chip(ui, t, &role);
                                    meta(
                                        ui,
                                        model::agent_label(
                                            run.backend_id.as_deref(),
                                            run.model.as_deref(),
                                        ),
                                        t.c.text_dim,
                                    );
                                });
                                if run.status == claudette::model::RunStatus::NeedsAttention {
                                    para(ui, crate::i18n::t("factoryOverview", "working.paused"), Type::Caption, t.c.badge_ask);
                                }
                                if let Some(stall) = &run.stall {
                                    para(
                                        ui,
                                        model::stall_sentence(stall, holder_title(snap, stall).as_deref()),
                                        Type::Caption,
                                        t.c.accent_warning,
                                    );
                                }
                                if let Some(ws) = &run.workspace_id
                                    && super::link(ui, t, crate::i18n::t("factoryOverview", "stall.open_session"), t.c.text_muted, Type::Caption)
                                        .clicked()
                                {
                                    act(
                                        s,
                                        FactoryAction::OpenSession {
                                            workspace_id: ws.clone(),
                                            chat_session_id: run.chat_session_id.clone(),
                                        },
                                    );
                                }
                            },
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            meta(ui, model::usd(run.cost_usd), t.c.text_muted);
                            if run.acceptance.total > 0 {
                                meta(
                                    ui,
                                    format!("{}/{}", run.acceptance.met, run.acceptance.total),
                                    t.c.text_muted,
                                );
                                let args = [
    ("met", &run.acceptance.met as &dyn std::fmt::Display),
    ("total", &run.acceptance.total),
];
let key = "working.acceptance_aria";
let name = crate::i18n::tf("factoryOverview", key, &args);
let frac = run.acceptance.met as f32 / run.acceptance.total as f32;
super::named(meter(ui, t, frac, 64.0), name);
                            }
                            meta(
                                ui,
                                crate::format::format_elapsed_compact(run.age_seconds.max(0) as u64),
                                t.c.text_muted,
                            );
                        });
                    });
                });
            }
            for n in o
                .up_next
                .iter()
                .filter(|n| matches!(n.waits_on, WaitsOn::Slot))
            {
                row(ui, t, false, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        crate::ui::icons::icon(ui, "history", 14.0, t.c.text_dim);
                        para(
                            ui,
                            crate::i18n::tf(
                                "factoryOverview",
                                "working.queued",
                                &[("title", &(n.title))],
                            ),
                            Type::Caption,
                            t.c.text_muted,
                        );
                    });
                });
            }
        },
    );
}

fn up_next(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, snap: &Snapshot) {
    let o = &snap.overview;
    let fid = snap.factory.id.clone();
    panel(
        ui,
        t,
        crate::i18n::t("factoryOverview", "next.title"),
        None,
        Some(o.up_next.len().to_string()),
        |ui| {
            label(
                ui,
                text(
                    crate::i18n::t("factoryOverview", "next.note"),
                    Type::Caption,
                    t.c.text_muted,
                ),
            );
        },
        |ui| {
            if o.up_next.is_empty() {
                panel_empty(ui, t, crate::i18n::t("factoryOverview", "next.empty"));
            }
            for (i, n) in o.up_next.iter().enumerate() {
                row(ui, t, i == 0, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 12.0;
                        let blocked = matches!(n.waits_on, WaitsOn::Blocked { .. });
                        glyph(
                            ui,
                            t,
                            if blocked {
                                AgentState::Stopped
                            } else {
                                AgentState::Idle
                            },
                            false,
                        );
                        let mut title = n.title.clone();
                        if n.stage != TaskStage::Backlog {
                            title.push_str(&format!(" · {}", model::stage_label(n.stage)));
                        }
                        let w = (ui.available_width() * 0.5).max(80.0);
                        ui.allocate_ui(vec2(w, 20.0), |ui| {
                            task_link(ui, s, t, &fid, Some(&n.task_id), &title);
                        });
                        if n.risk == claudette::model::TaskRisk::Risky {
                            crate::ui::icons::icon(ui, "warning", 12.0, t.c.accent_warning)
                                .on_hover_text(crate::i18n::t("factory", "risk.risky"));
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let reason = model::waits_on_text(&n.waits_on, o.capacity_left);
                            line(
                                ui,
                                &reason,
                                Type::Caption,
                                t.c.text_muted,
                                ui.available_width(),
                            );
                        });
                    });
                });
            }
        },
    );
}

fn finished_count(integration: bool, done: usize, waiting: usize) -> String {
    let key = match (integration, waiting > 0) {
        (true, true) => "finished.count_landed_waiting",
        (true, false) => "finished.count_landed",
        (false, true) => "finished.count_waiting",
        (false, false) => "finished.count",
    };
    let args = [
        ("count", &done as &dyn std::fmt::Display),
        ("merged", &done),
        ("waiting", &waiting),
    ];
    crate::i18n::tf("factoryOverview", key, &args)
}

fn finished(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, snap: &Snapshot) {
    let o = &snap.overview;
    let fid = snap.factory.id.clone();
    let integration = snap.factory.delivery_mode == DeliveryMode::IntegrationBranch;
    let done = o
        .finished
        .iter()
        .filter(|f| f.stage == TaskStage::Done)
        .count();
    let waiting = o.finished.len() - done;
    let count = finished_count(integration, done, waiting);
    panel(
        ui,
        t,
        crate::i18n::t("factoryOverview", "finished.title"),
        Some(AgentState::Done),
        Some(count),
        |ui| {
            label(
                ui,
                text(
                    crate::i18n::t("factoryOverview", "finished.note"),
                    Type::Caption,
                    t.c.text_muted,
                ),
            );
        },
        |ui| {
            if o.finished.is_empty() {
                panel_empty(ui, t, crate::i18n::t("factoryOverview", "finished.empty"));
            }
            for (i, f) in o.finished.iter().enumerate() {
                row(ui, t, i == 0, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        let (state, chip_text) = if f.pending_approval_action_id.is_some() {
                            (
                                AgentState::NeedsYou,
                                Some(crate::i18n::t("factoryOverview", "finished.awaiting")),
                            )
                        } else if f.changes_requested {
                            (
                                AgentState::Idle,
                                Some(crate::i18n::t(
                                    "factoryOverview",
                                    "finished.changes_in_progress",
                                )),
                            )
                        } else if f.stage != TaskStage::Done {
                            (
                                AgentState::Idle,
                                Some(crate::i18n::t("factoryOverview", "finished.with_lead")),
                            )
                        } else {
                            (AgentState::Done, None)
                        };
                        glyph(ui, t, state, false);
                        let w = (ui.available_width() * 0.45).max(80.0);
                        ui.allocate_ui(vec2(w, 20.0), |ui| {
                            task_link(ui, s, t, &fid, Some(&f.task_id), &f.title);
                        });
                        if let Some(c) = chip_text {
                            chip(ui, t, c);
                        }
                        if let Some(n) = f.pr_number {
                            let r = super::link(
                                ui,
                                t,
                                &format!("PR #{n}"),
                                t.c.text_muted,
                                Type::Caption,
                            );
                            if let Some(url) = &f.pr_url
                                && r.on_hover_text(crate::i18n::tf(
                                    "factoryOverview",
                                    "finished.open_pr_aria",
                                    &[("pr", &n)],
                                ))
                                .clicked()
                            {
                                s.act(Action::OpenUrl(url.clone()));
                            }
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 12.0;
                            meta(
                                ui,
                                if f.cost_usd > 0.0 {
                                    model::usd(f.cost_usd)
                                } else {
                                    String::new()
                                },
                                t.c.text_dim,
                            );
                            meta(
                                ui,
                                crate::i18n::tf(
                                    "factoryOverview",
                                    "finished.fixes",
                                    &[("count", &(f.fix_rounds.max(0)))],
                                ),
                                t.c.text_dim,
                            );
                            if let Some(c) = f.cycle_seconds {
                                meta(ui, model::duration(c, true), t.c.text_dim);
                            }
                        });
                    });
                });
            }
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The cards' outlines at rest, in drawing order.
    fn cards(snap: &Snapshot, width: f32) -> Vec<egui::Rect> {
        let t = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK);
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        let mut found = Vec::new();
        for _ in 0..4 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    vec2(width, 900.0),
                )),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| tiles(ui, &t, snap));
            out.textures_delta.clear();
            found = out
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Rect(r) if r.fill == t.c.surface_raised => Some(r.rect),
                    _ => None,
                })
                .collect();
        }
        found
    }

    #[test]
    fn the_cards_of_a_row_are_equally_tall() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("claudette.db");
        let db = claudette::db::Database::open(&path).unwrap();
        let repo = dir.path().join("shop");
        let seeded = claudette::factory::dev_seed::seed(&db, &repo.to_string_lossy()).unwrap();
        let now = chrono::Utc::now();
        let snap = crate::backend::factory::load::snapshot(&db, &path, &seeded.active.id, now);
        let snap = snap.unwrap();
        for (width, per_row) in [(1160.0, 4), (900.0, 2), (340.0, 1)] {
            let cards = cards(&snap, width);
            assert_eq!(cards.len(), 4, "{width}: {cards:?}");
            for row in cards.chunks(per_row) {
                let tall = row[0].y_range();
                assert!(row.iter().all(|r| r.y_range() == tall), "{width}: {row:?}");
            }
        }
    }

    #[test]
    fn a_stall_session_whose_workspace_is_not_open_is_refused() {
        let stall = StallInfo {
            cause: claudette::model::StallCause::RunSilent,
            since: String::new(),
            seconds: 60,
            detail: claudette::model::StallDetail {
                workspace_id: Some("gone".into()),
                ..Default::default()
            },
            actions: vec![StallAction::OpenSession],
        };
        assert_eq!(stall_session(&AppState::default(), &stall, None), None);
    }
}
