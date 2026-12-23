//! The Board tab:
//! five stage columns, task cards, the inline new-task form, backlog
//! reorder arrows and the collapsed Done list.

use egui::{Align, Frame, Id, Layout, Margin, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

use claudette::model::factory_overview::NeedKind;
use claudette::model::{
    DeliveryMode, FactoryStatus, RunSummary, StallAction, StallCause, StallInfo, TaskRisk,
    TaskStage, TaskSummary,
};

use crate::backend::factory::{FactoryCmd, Snapshot};
use crate::factory_state::{FactoryAction, NewTaskDraft};
use crate::state::{Action, AppState};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::agent_status::{self, AgentState, GlyphSize};
use crate::ui::primitives::{Button, label, radius, text, text_font};
use crate::views::{Cx, text_input};

use super::{act, glyph, meta, meter, model, para, text_area};

const MIN_GRID_W: f32 = 1000.0;

pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx, factory_id: &str) {
    let t = cx.t;
    let Some(snap) = s.factory.snapshot(factory_id).cloned() else {
        super::loading_or_error(ui, t, s, factory_id);
        return;
    };
    super::pane(ui, "board", 20.0, 16.0, |ui| {
        super::stale_error(ui, t, s, factory_id, "board.load_error");
        let needs = snap
            .overview
            .needs_you
            .iter()
            .filter(|n| !n.budget_reached)
            .count();
        if needs > 0 {
            let msg = crate::i18n::tf("factoryOverview", "link.needs_you", &[("count", &(needs))]);
            let strip = Frame::NONE
                .fill(t.c.accent_warning_bg)
                .corner_radius(radius(t.radii.sm))
                .inner_margin(Margin::symmetric(16, 8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let link = text(&msg, Type::Caption, t.c.accent_warning).underline();
                    ui.add(egui::Label::new(link).sense(Sense::click()))
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .clicked()
                });
            if strip.inner {
                act(
                    s,
                    FactoryAction::SetTab {
                        factory_id: factory_id.to_string(),
                        tab: crate::factory_state::FactoryTab::Overview,
                    },
                );
            }
            ui.add_space(16.0);
        }
        let cols = model::board_columns(&snap.status);
        if cols.iter().all(|c| c.total == 0) && !s.factory.new_task.contains_key(factory_id) {
            empty_notice(ui, t);
            ui.add_space(16.0);
        }
        let w = ui.available_width().max(MIN_GRID_W);
        let gap = 12.0;
        let done_w = ((w - 4.0 * gap) / 5.0).clamp(150.0, 180.0);
        let col_w = ((w - 4.0 * gap - done_w) / 4.0).max(200.0);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing = vec2(gap, 0.0);
            for c in &cols {
                let cw = if c.stage == TaskStage::Done {
                    done_w
                } else {
                    col_w
                };
                ui.allocate_ui_with_layout(vec2(cw, 0.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(cw);
                    column(ui, s, t, &snap, c);
                });
            }
        });
    });
}

fn empty_notice(ui: &mut Ui, t: &ThemeTokens) {
    let w = ui.available_width();
    let r = Frame::NONE
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ui.set_width(w - 24.0);
            para(
                ui,
                crate::i18n::word!("factory", "board.empty"),
                Type::Body,
                t.c.text_muted,
            );
        })
        .response
        .rect;
    dashed_rect(ui, r, t.c.divider, t.radii.md);
}

fn dashed_rect(ui: &Ui, r: Rect, color: egui::Color32, _radius: f32) {
    let stroke = Stroke::new(1.0, color);
    let p = ui.painter();
    for (a, b) in [
        (r.left_top(), r.right_top()),
        (r.right_top(), r.right_bottom()),
        (r.right_bottom(), r.left_bottom()),
        (r.left_bottom(), r.left_top()),
    ] {
        p.extend(egui::Shape::dashed_line(&[a, b], stroke, 4.0, 3.0));
    }
}

fn column(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, snap: &Snapshot, c: &model::Column) {
    let fid = snap.factory.id.clone();
    let ended = matches!(
        snap.factory.status,
        FactoryStatus::Completed | FactoryStatus::Archived
    );
    let w = ui.available_width();
    let r = Frame::NONE
        .fill(t.c.hover_bg_subtle)
        .stroke(Stroke::new(1.0, t.c.divider))
        .corner_radius(radius(t.radii.lg))
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ui.set_width(w - 26.0);
            ui.spacing_mut().item_spacing = vec2(0.0, 8.0);
            // Head: title, count, worker count, "New task".
            ui.horizontal(|ui| {
                ui.set_min_height(24.0);
                ui.spacing_mut().item_spacing.x = 8.0;
                label(
                    ui,
                    egui::RichText::new(c.title)
                        .font(sans(13.0, Weight::SemiBold))
                        .color(t.c.text_primary),
                );
                label(
                    ui,
                    text_font(
                        c.total.to_string(),
                        mono(12.0, Weight::Regular),
                        t.c.text_dim,
                    ),
                );
                if c.workers > 0 {
                    label(
                        ui,
                        text(
                            crate::i18n::tf(
                                "factory",
                                "column.workers",
                                &[("count", &(c.workers))],
                            ),
                            Type::Caption,
                            t.c.text_muted,
                        ),
                    );
                }
                if c.stage == TaskStage::Backlog && !ended && !s.factory.new_task.contains_key(&fid)
                {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if super::frame::header_btn(
                            ui,
                            t,
                            crate::i18n::t("factory", "board.new_task"),
                        ) {
                            s.factory
                                .new_task
                                .insert(fid.clone(), NewTaskDraft::default());
                        }
                    });
                }
            });
            if c.stage == TaskStage::Backlog && s.factory.new_task.contains_key(&fid) {
                new_task_form(ui, s, t, &fid);
            }
            if c.stage == TaskStage::Done {
                done_list(ui, s, t, snap, c);
            } else {
                let n = c.tasks.len();
                let mut cards = Vec::with_capacity(n);
                for (i, task) in c.tasks.iter().enumerate() {
                    if c.stage == TaskStage::Backlog {
                        let resp = super::backlog_drag::card(ui, &task.id, |ui| {
                            card(ui, s, t, snap, c.stage, task, (i, n));
                        });
                        cards.push((task.id.as_str(), resp.rect));
                    } else {
                        card(ui, s, t, snap, c.stage, task, (i, n));
                    }
                }
                if c.stage == TaskStage::Backlog
                    && let Some(task_ids) = super::backlog_drag::drop_target(ui, t, &cards)
                {
                    act(
                        s,
                        FactoryAction::Run(FactoryCmd::ReorderBacklog {
                            factory_id: fid.clone(),
                            task_ids,
                        }),
                    );
                }
            }
            if c.total > c.tasks.len() {
                label(
                    ui,
                    text(
                        crate::i18n::tf(
                            "factory",
                            "board.showing",
                            &[("shown", &(c.tasks.len())), ("total", &(c.total))],
                        ),
                        Type::Caption,
                        t.c.text_dim,
                    ),
                );
            }
        })
        .response;
    let _ = r;
}

fn done_list(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, snap: &Snapshot, c: &model::Column) {
    let fid = snap.factory.id.clone();
    let expanded = s.factory.done_expanded.contains(&fid);
    if expanded {
        let n = c.tasks.len();
        for (i, task) in c.tasks.iter().enumerate() {
            card(ui, s, t, snap, TaskStage::Done, task, (i, n));
        }
    } else {
        for task in &c.tasks {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                glyph(ui, t, AgentState::Done, false);
                let w = ui.available_width();
                // `.doneTitle` wraps rather than truncating.
                let g = ui.painter().layout(
                    task.title.clone(),
                    sans(12.0, Weight::Regular),
                    egui::Color32::PLACEHOLDER,
                    w,
                );
                let (r, resp) = ui.allocate_exact_size(g.size(), Sense::click());
                let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                let color = if resp.hovered() {
                    t.c.text_primary
                } else {
                    t.c.text_muted
                };
                ui.painter().galley(r.min, g, color);
                if resp.clicked() {
                    act(
                        s,
                        FactoryAction::OpenTask {
                            factory_id: fid.clone(),
                            task_id: task.id.clone(),
                        },
                    );
                }
            });
        }
    }
    if !c.tasks.is_empty() {
        let label = if expanded {
            crate::i18n::t("factory", "column.done_show_fewer")
        } else {
            crate::i18n::t("factory", "column.done_show_all")
        };
        let toggle = text(label, Type::Caption, t.c.text_primary).underline();
        if ui
            .add(egui::Label::new(toggle).sense(Sense::click()))
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
        {
            if expanded {
                s.factory.done_expanded.remove(&fid);
            } else {
                s.factory.done_expanded.insert(fid);
            }
        }
    }
}

fn new_task_form(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, fid: &str) {
    let Some(mut d) = s.factory.new_task.remove(fid) else {
        return;
    };
    let mut keep = true;
    let w = ui.available_width();
    Frame::NONE
        .fill(t.c.app_bg)
        .stroke(Stroke::new(1.0, t.c.divider))
        .corner_radius(radius(t.radii.md))
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            let iw = w - 26.0;
            ui.set_width(iw);
            ui.spacing_mut().item_spacing.y = 0.0;
            super::field(ui, t, crate::i18n::t("factory", "new_task.title"), |ui| {
                text_input(ui, t, &mut d.title, "", Id::unique(("nt-title", fid)), iw)
            });
            super::field(ui, t, crate::i18n::t("factory", "new_task.spec"), |ui| {
                text_area(ui, t, &mut d.spec, "", Id::unique(("nt-spec", fid)), 3, iw)
            });
            super::field(
                ui,
                t,
                crate::i18n::t("factory", "new_task.acceptance"),
                |ui| {
                    text_area(
                        ui,
                        t,
                        &mut d.acceptance,
                        crate::i18n::t("factory", "new_task.acceptance_hint"),
                        Id::unique(("nt-acc", fid)),
                        3,
                        iw,
                    )
                },
            );
            super::field(ui, t, crate::i18n::t("factory", "new_task.risk"), |ui| {
                let mut risk = if d.risky {
                    TaskRisk::Risky
                } else {
                    TaskRisk::Routine
                };
                crate::ui::primitives::segmented(
                    ui,
                    t,
                    &mut risk,
                    &[
                        (TaskRisk::Routine, crate::i18n::t("factory", "risk.routine")),
                        (TaskRisk::Risky, crate::i18n::t("factory", "risk.risky")),
                    ],
                );
                d.risky = risk == TaskRisk::Risky;
            });
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if Button::new(crate::i18n::t("factory", "common.cancel"))
                    .small()
                    .show(ui, t)
                    .clicked()
                {
                    keep = false;
                }
                let ok = !d.title.trim().is_empty();
                if Button::new(crate::i18n::t("factory", "new_task.add"))
                    .small()
                    .enabled(ok)
                    .show(ui, t)
                    .clicked()
                {
                    act(
                        s,
                        FactoryAction::Run(FactoryCmd::CreateTask(Box::new(d.to_new_task(fid)))),
                    );
                    keep = false;
                }
            });
        });
    if keep {
        s.factory.new_task.insert(fid.to_string(), d);
    }
}

/// The question a run of the task waits on the owner with.
fn question(snap: &Snapshot, task_id: &str) -> Option<String> {
    let need = snap
        .overview
        .needs_you
        .iter()
        .find(|n| n.kind == NeedKind::Question && n.task_id.as_deref() == Some(task_id))?;
    let args = [("question", &need.summary as &dyn std::fmt::Display)];
    Some(crate::i18n::tf("factory", "card.question", &args))
}

/// Links to the runs beside the one the card's line opens.
fn other_runs(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, runs: &[&RunSummary]) {
    let primary = runs
        .iter()
        .find(|r| r.workspace_id.is_some())
        .map(|r| &r.id);
    let others = runs.iter().filter(|r| Some(&r.id) != primary);
    for r in others {
        let role = model::role_label(&r.role);
        let agent = model::agent_label(r.backend_id.as_deref(), r.model.as_deref());
        let line = format!("{role} · {agent}");
        let Some(workspace_id) = &r.workspace_id else {
            para(ui, line, Type::Caption, t.c.text_muted);
            continue;
        };
        let open = crate::i18n::tf("factory", "card.open_run", &[("role", &role)]);
        if super::link(ui, t, &line, t.c.text_primary, Type::Caption)
            .on_hover_text(open)
            .clicked()
        {
            act(
                s,
                FactoryAction::OpenSession {
                    workspace_id: workspace_id.clone(),
                    chat_session_id: r.chat_session_id.clone(),
                },
            );
        }
    }
}

/// `pickAction`: the first suggested action a card can run, as its label key.
fn pick_action(stall: &StallInfo) -> Option<(&'static str, StallAction)> {
    let d = &stall.detail;
    stall.actions.iter().find_map(|a| {
        let label = match a {
            StallAction::Nudge if d.run_id.is_some() => "card.action.nudge",
            StallAction::Stop if d.run_id.is_some() => "card.action.stop",
            StallAction::Resume if d.resume_run_id.is_some() => "card.action.resume",
            StallAction::OpenSession if d.workspace_id.is_some() => "card.action.open_session",
            StallAction::AnswerOwnerAction => "card.action.answer",
            _ => return None,
        };
        Some((label, *a))
    })
}

/// `CardException`: the cause, then the action as an underlined link.
#[allow(clippy::too_many_arguments)]
fn exception_line(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    factory_id: &str,
    task_id: &str,
    stall: &StallInfo,
    cause: String,
    color: egui::Color32,
) {
    let font = sans(Type::Caption.size(), Weight::Regular);
    let mut clicked = false;
    let action = pick_action(stall);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        ui.spacing_mut().interact_size.y = 17.0;
        let styled = |s: String, color| text_font(s, font.clone(), color).line_height(Some(17.0));
        ui.label(styled(cause, color));
        if let Some((key, _)) = action {
            ui.label(styled(" · ".into(), color));
            let link = styled(crate::i18n::t("factory", key).into(), t.c.text_primary);
            clicked = ui
                .add(egui::Label::new(link.underline()).sense(Sense::click()))
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked();
        }
    });
    let Some((_, action)) = action.filter(|_| clicked) else {
        return;
    };
    let d = &stall.detail;
    let factory_id = factory_id.to_string();
    let run_id = d.run_id.clone().unwrap_or_default();
    let next = match action {
        StallAction::Nudge => FactoryAction::Run(FactoryCmd::NudgeRun { factory_id, run_id }),
        StallAction::Stop => FactoryAction::Run(FactoryCmd::StopRun {
            factory_id,
            run_id,
            reason: None,
        }),
        StallAction::Resume => FactoryAction::Run(FactoryCmd::ResumeRun {
            factory_id,
            run_id: d.resume_run_id.clone().unwrap_or_default(),
            note: None,
        }),
        _ => match &d.workspace_id {
            Some(ws) => FactoryAction::OpenSession {
                workspace_id: ws.clone(),
                chat_session_id: d.session_id.clone(),
            },
            None => FactoryAction::OpenTask {
                factory_id,
                task_id: task_id.to_string(),
            },
        },
    };
    act(s, next);
}

/// The task card.
fn card(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    snap: &Snapshot,
    stage: TaskStage,
    task: &TaskSummary,
    (index, count): (usize, usize),
) {
    let fid = snap.factory.id.clone();
    let runs: Vec<&RunSummary> = snap
        .status
        .active_runs
        .iter()
        .filter(|r| r.task_id.as_deref() == Some(task.id.as_str()))
        .filter(|r| model::is_active_run(r.status))
        .collect();
    let paused = snap.factory.status == FactoryStatus::Paused;
    let ask = stage == TaskStage::AwaitingApproval && task.pending_approval_action_id.is_some();
    let w = ui.available_width();
    let inner = Frame::NONE
        .fill(t.c.app_bg)
        .stroke(Stroke::new(
            1.0,
            if ask { t.c.badge_ask } else { t.c.divider },
        ))
        .corner_radius(radius(t.radii.md))
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ui.set_width(w - 26.0);
            ui.spacing_mut().item_spacing = vec2(0.0, 4.0);
            // Title row.
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let state = model::card_glyph(task, stage, &runs, paused);
                let (gr, _) = ui.allocate_exact_size(vec2(9.0, 18.0), Sense::hover());
                agent_status::paint(
                    ui,
                    Rect::from_min_size(pos2(gr.left(), gr.top() + 4.5), vec2(9.0, 9.0)),
                    t,
                    state,
                    GlyphSize::X1,
                    true,
                );
                let risky = task.risk == TaskRisk::Risky;
                let tw = ui.available_width() - if risky { 20.0 } else { 0.0 };
                let resp = ui
                    .allocate_ui(vec2(tw, 18.0), |ui| {
                        ui.set_width(tw);
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(&task.title)
                                    .font(sans(13.0, Weight::Medium))
                                    .line_height(Some(18.0))
                                    .color(t.c.text_primary),
                            )
                            .wrap()
                            .sense(Sense::click()),
                        )
                    })
                    .inner
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                if resp.hovered() {
                    ui.painter().hline(
                        resp.rect.x_range(),
                        resp.rect.bottom(),
                        Stroke::new(1.0, t.c.text_primary),
                    );
                }
                if resp.clicked() {
                    act(
                        s,
                        FactoryAction::OpenTask {
                            factory_id: fid.clone(),
                            task_id: task.id.clone(),
                        },
                    );
                }
                if risky {
                    crate::ui::icons::icon(ui, "warning", 12.0, t.c.accent_warning)
                        .on_hover_text(crate::i18n::t("factory", "risk.risky"));
                }
            });
            // The line.
            let line = if stage == TaskStage::Backlog {
                snap.overview
                    .up_next
                    .iter()
                    .find(|n| n.task_id == task.id)
                    .map(|n| model::backlog_line(&n.waits_on))
            } else {
                model::card_line(
                    task,
                    stage,
                    &runs,
                    snap.factory.permissions.merge_after_approval,
                )
            };
            if let Some(l) = line {
                let target = runs.iter().find(|r| r.workspace_id.is_some());
                match target {
                    Some(r) => {
                        if super::link(ui, t, &l, t.c.text_muted, Type::Caption)
                            .on_hover_text(crate::i18n::t("factory", "card.action.open_session"))
                            .clicked()
                        {
                            act(
                                s,
                                FactoryAction::OpenSession {
                                    workspace_id: r.workspace_id.clone().unwrap_or_default(),
                                    chat_session_id: r.chat_session_id.clone(),
                                },
                            );
                        }
                    }
                    None => {
                        para(ui, l, Type::Caption, t.c.text_muted);
                    }
                }
            }
            other_runs(ui, s, t, &runs);
            // Exceptions: stall, reviewers asked for changes.
            if let Some(stall) = &task.stall {
                let holder = super::overview::holder_title(snap, stall);
                let asked = question(snap, &task.id).filter(|_| {
                    stall.cause == StallCause::WaitingOnOwner && !stall.detail.approval
                });
                if let Some(e) = asked.or_else(|| model::card_exception(stall, holder.as_deref())) {
                    let color = if stall.cause == StallCause::WaitingOnOwner {
                        t.c.badge_ask
                    } else {
                        t.c.accent_warning
                    };
                    exception_line(ui, s, t, &fid, &task.id, stall, e, color);
                }
            } else if let Some(asked) = question(snap, &task.id) {
                para(ui, asked, Type::Caption, t.c.badge_ask);
            } else if task.latest_review_verdict
                == Some(claudette::model::ReviewVerdict::ChangesRequested)
                && task.changes_requested.is_none()
                && runs.is_empty()
            {
                para(
                    ui,
                    crate::i18n::t("factory", "card.reviewers_changes"),
                    Type::Caption,
                    t.c.accent_warning,
                );
            }
            // `ApprovalControls` (card): the change note, then the links.
            if let Some(note) = &task.changes_requested {
                let words = note.split_whitespace().collect::<Vec<_>>().join(" ");
                let note =
                    crate::i18n::tf("factory", "approval.changes_requested", &[("note", &words)]);
                let mut job = egui::text::LayoutJob::single_section(
                    note,
                    egui::TextFormat {
                        font_id: sans(Type::Caption.size(), Weight::Regular),
                        color: t.c.text_muted,
                        line_height: Some(17.0),
                        ..Default::default()
                    },
                );
                job.wrap.max_width = ui.available_width();
                job.wrap.max_rows = 4;
                let g = ui.painter().layout_job(job);
                let (r, resp) = ui.allocate_exact_size(g.size(), Sense::hover());
                ui.painter().galley(r.min, g, t.c.text_muted);
                resp.on_hover_text(task.changes_requested.as_deref().unwrap_or_default());
            }
            let pending = task.pending_approval_action_id;
            if pending.is_some() || task.changes_requested.is_some() {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(8.0, 4.0);
                    ui.spacing_mut().interact_size.y = 17.0;
                    let underlined = |ui: &mut Ui, s: &str| {
                        let link = text(s, Type::Caption, t.c.text_primary).underline();
                        ui.add(egui::Label::new(link).extend().sense(Sense::click()))
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .clicked()
                    };
                    if let Some(action_id) = pending {
                        let merge = snap.factory.permissions.merge_after_approval
                            && snap.factory.delivery_mode == DeliveryMode::PerTaskPr;
                        let approve = if merge {
                            crate::i18n::t("factory", "approval.approve_merge")
                        } else {
                            crate::i18n::t("factory", "approval.approve")
                        };
                        if underlined(ui, approve) {
                            act(
                                s,
                                FactoryAction::Run(FactoryCmd::CompleteAction {
                                    factory_id: fid.clone(),
                                    action_id,
                                    note: None,
                                }),
                            );
                        }
                        label(ui, text("·", Type::Caption, t.c.badge_ask));
                    }
                    if underlined(ui, crate::i18n::t("factory", "approval.request_changes")) {
                        act(
                            s,
                            FactoryAction::OpenTask {
                                factory_id: fid.clone(),
                                task_id: task.id.clone(),
                            },
                        );
                    }
                });
            }
            // Footer: acceptance meter, churn, cost, PR, fix rounds, review round, reorder.
            footer(ui, s, t, snap, stage, task, index, count);
        });
    let _ = inner;
    ui.add_space(0.0);
}

#[allow(clippy::too_many_arguments)]
fn footer(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    snap: &Snapshot,
    stage: TaskStage,
    task: &TaskSummary,
    index: usize,
    count: usize,
) {
    let fid = snap.factory.id.clone();
    // The wrapped row takes its minimum height from the parent's style.
    let row_h = std::mem::replace(&mut ui.spacing_mut().interact_size.y, 16.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(12.0, 4.0);
        // Items move to the next line whole, never split mid-label.
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        if let Some(acc) = snap.overview.acceptance.get(&task.id)
            && acc.total > 0
        {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let met = [
                    ("met", &acc.met as &dyn std::fmt::Display),
                    ("total", &acc.total),
                ];
                let name = crate::i18n::tf("factory", "card.acceptance_aria", &met);
                meter(ui, t, acc.met as f32 / acc.total as f32, 40.0).widget_info(|| {
                    egui::WidgetInfo::labeled(egui::Role::Label, true, name.clone())
                });
                meta(ui, format!("{}/{}", acc.met, acc.total), t.c.text_dim);
            });
        }
        if let Some(c) = snap.churn.get(&task.id) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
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
            })
            .response
            .on_hover_text(model::plural(c.commits as usize, "commit", "commits"));
        }
        if let Some(cost) = snap.overview.task_cost_usd.get(&task.id) {
            // `formatUsd`: a recorded cost of nothing is "$0.00", not a dash.
            let cost = if *cost <= 0.0 {
                "$0.00".to_owned()
            } else {
                model::usd(*cost)
            };
            meta(ui, cost, t.c.text_dim);
        }
        if let Some(n) = task.pr_number {
            let pr = crate::i18n::tf("factory", "card.pr", &[("number", &n)]);
            let r = super::link(ui, t, &pr, t.c.text_dim, Type::Meta);
            if let Some(url) = &task.pr_url
                && r.clicked()
            {
                s.act(Action::OpenUrl(url.clone()));
            }
        }
        if let Some(round) = task.review_round {
            super::chip(
                ui,
                t,
                &crate::i18n::tf("factoryDetail", "header.round", &[("round", &round)]),
            );
        }
        if task.fix_rounds > 0 {
            meta(
                ui,
                crate::i18n::tf(
                    "factory",
                    "card.fix_rounds",
                    &[("count", &(task.fix_rounds))],
                ),
                t.c.text_dim,
            );
        }
        if let Some(full) = snap.task(&task.id) {
            let age = model::seconds_since(&full.updated_at, chrono::Utc::now())
                .map(model::age)
                .unwrap_or_default();
            meta(ui, age, t.c.text_dim);
        }
        if stage == TaskStage::Backlog && count > 1 {
            // `margin-left: auto`: at the right, on a new line if need be.
            const PAIR: f32 = 48.0;
            if ui.available_rect_before_wrap().width() < PAIR {
                ui.end_row();
            }
            let rest = ui.available_rect_before_wrap().width().max(PAIR);
            let (slot, _) = ui.allocate_exact_size(vec2(rest, 22.0), Sense::hover());
            let at = Rect::from_min_max(pos2(slot.right() - PAIR, slot.top()), slot.max);
            let layout = Layout::left_to_right(Align::Center);
            ui.scope_builder(egui::UiBuilder::new().max_rect(at).layout(layout), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                let up = index > 0;
                let down = index + 1 < count;
                let order: Vec<String> = snap
                    .status
                    .stages
                    .iter()
                    .find(|c| c.stage == TaskStage::Backlog)
                    .map(|c| c.tasks.iter().map(|t| t.id.clone()).collect())
                    .unwrap_or_default();
                let mv = |delta: isize| {
                    let mut o = order.clone();
                    let j = (index as isize + delta) as usize;
                    o.swap(index, j);
                    o
                };
                if arrow(
                    ui,
                    t,
                    "chevron-up",
                    &crate::i18n::tf("factory", "card.move_up", &[("title", &task.title)]),
                    up,
                ) {
                    act(
                        s,
                        FactoryAction::Run(FactoryCmd::ReorderBacklog {
                            factory_id: fid.clone(),
                            task_ids: mv(-1),
                        }),
                    );
                }
                if arrow(
                    ui,
                    t,
                    "chevron-down",
                    &crate::i18n::tf("factory", "card.move_down", &[("title", &task.title)]),
                    down,
                ) {
                    act(
                        s,
                        FactoryAction::Run(FactoryCmd::ReorderBacklog {
                            factory_id: fid.clone(),
                            task_ids: mv(1),
                        }),
                    );
                }
            });
        }
    });
    ui.spacing_mut().interact_size.y = row_h;
}

/// 22px square reorder button.
fn arrow(ui: &mut Ui, t: &ThemeTokens, glyph: &str, tip: &str, enabled: bool) -> bool {
    let (rect, resp) = ui.allocate_exact_size(vec2(22.0, 22.0), Sense::click());
    let hovered = enabled && resp.hovered();
    ui.painter().rect(
        rect,
        radius(t.radii.sm),
        if hovered {
            t.c.hover_bg
        } else {
            egui::Color32::TRANSPARENT
        },
        Stroke::new(1.0, t.c.divider),
        StrokeKind::Inside,
    );
    crate::ui::icons::paint(
        ui.painter(),
        Rect::from_center_size(rect.center(), vec2(12.0, 12.0)),
        glyph,
        if enabled {
            t.c.text_muted
        } else {
            t.c.text_faint
        },
    );
    enabled && resp.on_hover_text(tip).clicked()
}
