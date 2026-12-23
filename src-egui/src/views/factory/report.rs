//! The Report tab: the dashboard, then what it doesn't say: commits and
//! churn from the worker workspaces, and each finished task's pull request.

mod dashboard;

use std::collections::BTreeMap;

use egui::{Ui, vec2};

use claudette::model::{RoleKind, TaskStage};

use crate::backend::factory::Snapshot;
use crate::state::{Action, AppState};
use crate::theme::ThemeTokens;
use crate::theme::fonts::Type;
use crate::ui::agent_status::AgentState;
use crate::views::Cx;

use super::{meta, pane, panel, panel_empty, row, tile, tile_row};

/// Totals the report's tiles show.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Totals {
    pub done: usize,
    pub total: usize,
    pub commits: i64,
    pub additions: i64,
    pub deletions: i64,
    pub cost: f64,
    pub tokens: i64,
    pub turns: i64,
}

pub fn totals(snap: &Snapshot) -> Totals {
    let mut out = Totals {
        done: snap
            .tasks
            .iter()
            .filter(|t| t.stage == TaskStage::Done)
            .count(),
        total: snap.tasks.len(),
        cost: snap.usage.cost,
        tokens: snap.usage.tokens,
        turns: snap.usage.turns,
        ..Default::default()
    };
    for c in snap.churn.values() {
        out.commits += c.commits;
        out.additions += c.additions;
        out.deletions += c.deletions;
    }
    out
}

/// Spend per role kind, joining `by_run` with the runs (lead turns
/// without a run count as Lead).
pub fn spend_by_role(snap: &Snapshot) -> BTreeMap<&'static str, f64> {
    let mut out: BTreeMap<&'static str, f64> = BTreeMap::new();
    for u in &snap.insights.by_run {
        let kind = snap.run(&u.run_id).map(|r| r.role_kind);
        let label = match kind {
            Some(RoleKind::Lead) | None => crate::i18n::t("factory", "role_kind.lead"),
            Some(RoleKind::Implement) => crate::i18n::t("factory", "role_kind.implement"),
            Some(RoleKind::Review) => crate::i18n::t("factory", "role_kind.review"),
            Some(RoleKind::MergeReview) => crate::i18n::t("factory", "role_kind.merge_review"),
            Some(RoleKind::Fix) => crate::i18n::t("factory", "tracks.role_short.fix"),
        };
        *out.entry(label).or_default() += u.totals.cost;
    }
    if snap.insights.lead_without_run.cost > 0.0 {
        *out.entry(crate::i18n::t("factory", "role_kind.lead"))
            .or_default() += snap.insights.lead_without_run.cost;
    }
    out
}

pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx, factory_id: &str) {
    let t = cx.t;
    let Some(snap) = s.factory.snapshot(factory_id).cloned() else {
        super::loading_or_error(ui, t, s, factory_id);
        return;
    };
    let tot = totals(&snap);
    pane(ui, "report", 20.0, 16.0, |ui| {
        super::stale_error(ui, t, s, factory_id, "dashboard.load_error");
        dashboard::show(ui, t, &snap);
        ui.add_space(20.0);
        // What the worker workspaces produced, which the dashboard above
        // doesn't say.
        tile_row(ui, 1, |ui, w, _| {
            let churn = if tot.commits == 0 && tot.additions == 0 && tot.deletions == 0 {
                "No commits yet".to_string()
            } else {
                format!(
                    "{} lines · {} lines",
                    crate::format::format_churn(tot.additions as f64, true),
                    crate::format::format_churn(tot.deletions as f64, false)
                )
            };
            tile(
                ui,
                t,
                w,
                crate::i18n::t("common", "rs_commits"),
                &tot.commits.to_string(),
                Some((churn, t.c.text_muted)),
                |_| {},
            );
        });
        ui.add_space(20.0);
        finished(ui, s, t, &snap);
    });
}

fn finished(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, snap: &Snapshot) {
    let items: Vec<_> = snap
        .overview
        .finished
        .iter()
        .filter(|f| f.stage == TaskStage::Done)
        .collect();
    panel(
        ui,
        t,
        "Completed tasks",
        Some(AgentState::Done),
        Some(items.len().to_string()),
        |_| {},
        |ui| {
            if items.is_empty() {
                panel_empty(ui, t, crate::i18n::t("factoryOverview", "finished.empty"));
            }
            for (i, f) in items.iter().enumerate() {
                row(ui, t, i == 0, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 12.0;
                        let w = (ui.available_width() * 0.5).max(120.0);
                        ui.allocate_ui(vec2(w, 20.0), |ui| {
                            super::overview::task_link(
                                ui,
                                s,
                                t,
                                &snap.factory.id,
                                Some(&f.task_id),
                                &f.title,
                            );
                        });
                        if let Some(c) = snap.churn.get(&f.task_id) {
                            meta(
                                ui,
                                crate::format::format_churn(c.additions as f64, true),
                                t.c.diff_added_text,
                            );
                            meta(
                                ui,
                                crate::format::format_churn(c.deletions as f64, false),
                                t.c.diff_removed_text,
                            );
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 12.0;
                            if let Some(n) = f.pr_number {
                                let r = super::link(
                                    ui,
                                    t,
                                    &format!("PR #{n}"),
                                    t.c.text_muted,
                                    Type::Meta,
                                );
                                if let Some(url) = &f.pr_url
                                    && r.clicked()
                                {
                                    s.act(Action::OpenUrl(url.clone()));
                                }
                            }
                        });
                    });
                });
            }
        },
    );
}
