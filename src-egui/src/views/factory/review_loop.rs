//! The Review loop tab: the recipe's loop policy per review role
//! (`review_rounds::review_loop_lines`) and every task the loop engine has
//! touched, with its rounds, ledger and the owner's pending question.

use egui::Ui;

use claudette::factory::review_rounds;
use claudette::model::ReviewLoopState;

use crate::state::AppState;
use crate::theme::fonts::Type;
use crate::ui::agent_status::AgentState;
use crate::ui::primitives::{label, text};
use crate::views::Cx;

use super::{chip, model, pane, panel, panel_empty, para, row};

pub fn loop_state_label(s: ReviewLoopState) -> &'static str {
    match s {
        ReviewLoopState::Running => "Reviewing",
        ReviewLoopState::Fixing => "Fixing",
        ReviewLoopState::WaitingOnOwner => crate::i18n::t("factoryOverview", "next.owner"),
        ReviewLoopState::Converged => "Converged",
        ReviewLoopState::AcceptedOpen => "Accepted with findings open",
        ReviewLoopState::Stopped => crate::i18n::t("factory", "run_status.stopped"),
    }
}

pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx, factory_id: &str) {
    let t = cx.t;
    let Some(snap) = s.factory.snapshot(factory_id).cloned() else {
        super::loading_or_error(ui, t, s, factory_id);
        return;
    };
    pane(ui, "review-loop", 20.0, 16.0, |ui| {
        let policy = review_rounds::review_loop_lines(&snap.factory.recipe);
        panel(
            ui,
            t,
            "Loop rules",
            None,
            Some(policy.len().to_string()),
            |ui| {
                label(
                    ui,
                    text(
                        "From the recipe's review roles",
                        Type::Caption,
                        t.c.text_muted,
                    ),
                );
            },
            |ui| {
                if policy.is_empty() {
                    panel_empty(ui, t, &review_rounds::no_loop_line());
                }
                for (i, (role, line)) in policy.iter().enumerate() {
                    row(ui, t, i == 0, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            chip(ui, t, role);
                            para(ui, line.clone(), Type::Body, t.c.text_primary);
                        });
                    });
                }
            },
        );
        ui.add_space(20.0);
        let summaries: Vec<_> = snap
            .status
            .stages
            .iter()
            .flat_map(|c| c.tasks.iter().map(move |t| (c.stage, t.clone())))
            .filter(|(_, t)| snap.rounds.contains_key(&t.id))
            .collect();
        let waiting = summaries
            .iter()
            .filter(|(_, t)| t.review_loop_state == Some(ReviewLoopState::WaitingOnOwner))
            .count();
        panel(
            ui,
            t,
            "Tasks in review",
            Some(if waiting > 0 {
                AgentState::NeedsYou
            } else {
                AgentState::Idle
            }),
            Some(summaries.len().to_string()),
            |ui| {
                if waiting > 0 {
                    label(
                        ui,
                        text(
                            model::plural(waiting, "waits on you", "wait on you"),
                            Type::Caption,
                            t.c.badge_ask,
                        ),
                    );
                }
            },
            |ui| {
                if summaries.is_empty() {
                    panel_empty(ui, t, "No task has been through a review round yet.");
                }
                for (i, (stage, task)) in summaries.iter().enumerate() {
                    row(ui, t, i == 0, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            super::overview::task_link(
                                ui,
                                s,
                                t,
                                &snap.factory.id,
                                Some(&task.id),
                                &task.title,
                            );
                            chip(ui, t, model::stage_label(*stage));
                            if let Some(st) = task.review_loop_state {
                                chip(ui, t, loop_state_label(st));
                            }
                        });
                        ui.add_space(6.0);
                        if let Some(rounds) = snap.rounds.get(&task.id) {
                            super::rounds::list(ui, s, t, &snap.factory.id, &task.id, rounds);
                        }
                    });
                }
            },
        );
    });
}
