//! The slide-over task drawer: a Level 3
//! panel on the right of the factory pane, `min(560px, 100%)` wide, with
//! the meta line, approval controls, the backlog edit form, Right now,
//! acceptance, the story, cost by run, review rounds (with the loop's
//! question), the spec and the run history.

use egui::{Area, Frame, Id, Key, Margin, Order, Rect, ScrollArea, Stroke, Ui, vec2};

use claudette::factory::review_rounds::ReviewRoundDetail;
use claudette::factory::state::TaskPatch;
use claudette::model::factory_overview::{StoryEntry, TaskStory};
use claudette::model::{
    DeliveryMode, FactoryTask, ReviewVerdict, RunStatus, RunSummary, TaskRisk, TaskStage,
};

use crate::backend::factory::{FactoryCmd, Snapshot, TaskDetail};
use crate::factory_state::{FactoryAction, TaskEdit, lines};
use crate::state::{Action, AppState};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::agent_status::AgentState;
use crate::ui::primitives::{Button, label, radius, text};
use crate::views::{Cx, text_input};

use super::{Tone, act, glyph, meta, meter, model, para, pill, text_area};

pub fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx, body: Rect) {
    let t = cx.t;
    let Some(d) = s.factory.drawer.clone() else {
        return;
    };
    let w = body.width().min(560.0);
    let rect = Rect::from_min_max(
        egui::pos2(body.right() - w, body.top()),
        body.right_bottom(),
    );
    if ui.input(|i| i.key_pressed(Key::Escape)) && s.confirm.is_none() {
        act(s, FactoryAction::CloseDrawer);
        return;
    }
    let snap = s.factory.snapshot(&d.factory_id).cloned();
    Area::new(Id::unique("factory-task-drawer"))
        .order(Order::Middle)
        .fixed_pos(rect.min)
        .show(ui.ctx(), |ui| {
            ui.set_clip_rect(rect.expand(24.0));
            let shadow = t.shadow_lg.to_egui();
            ui.painter().add(shadow.as_shape(rect, 0.0));
            ui.painter().rect_filled(rect, 0.0, t.c.app_bg);
            ui.painter().vline(
                rect.left() + 0.5,
                rect.y_range(),
                Stroke::new(1.0, t.c.divider),
            );
            // The area is as big as the drawer, or the wheel passes through it
            // to the board underneath.
            ui.expand_to_include_rect(rect);
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
            child.set_clip_rect(rect);
            let ui = &mut child;
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            head(ui, s, t, &d.task_id, snap.as_deref());
            ScrollArea::vertical()
                .id_salt("factory-drawer-body")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    Frame::NONE
                        .inner_margin(Margin {
                            left: 20,
                            right: 20,
                            top: 16,
                            bottom: 32,
                        })
                        .show(ui, |ui| {
                            ui.set_width(w - 40.0);
                            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
                            match (&d.detail.data, &snap) {
                                (Some(detail), Some(snap)) => body_sections(ui, s, t, snap, detail),
                                _ => match &d.detail.error {
                                    Some(e) => {
                                        para(
                                            ui,
                                            crate::i18n::tf(
                                                "factoryDetail",
                                                "story.error",
                                                &[("message", &(e))],
                                            ),
                                            Type::Body,
                                            t.c.status_stopped,
                                        );
                                    }
                                    None => {
                                        para(
                                            ui,
                                            crate::i18n::t("factory", "loading"),
                                            Type::Body,
                                            t.c.text_muted,
                                        );
                                    }
                                },
                            }
                        });
                });
        });
}

/// `taskAgentState`: what the task's runs are doing, not just its stage.
fn head_state(snap: Option<&Snapshot>, task: &FactoryTask) -> AgentState {
    use claudette::model::RunStatus;
    let runs: Vec<_> = snap
        .iter()
        .flat_map(|x| x.status.active_runs.iter())
        .filter(|r| r.task_id.as_deref() == Some(task.id.as_str()))
        .map(|r| r.status)
        .collect();
    let asked = snap
        .iter()
        .flat_map(|x| x.status.stages.iter())
        .flat_map(|c| c.tasks.iter())
        .find(|t| t.id == task.id)
        .is_some_and(|t| t.pending_approval_action_id.is_some());
    if runs.contains(&RunStatus::NeedsAttention)
        || (task.stage == TaskStage::AwaitingApproval && asked)
    {
        AgentState::NeedsYou
    } else if task.blocked_reason.is_some() {
        AgentState::Stopped
    } else if task.stage == TaskStage::Done {
        AgentState::Done
    } else if runs
        .iter()
        .any(|s| matches!(s, RunStatus::Running | RunStatus::Queued))
    {
        AgentState::Running
    } else {
        AgentState::Idle
    }
}

fn head(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, task_id: &str, snap: Option<&Snapshot>) {
    let task = snap.and_then(|x| x.task(task_id));
    let title = task.map(|t| t.title.clone()).unwrap_or_default();
    let state = task.map_or(AgentState::Idle, |task| head_state(snap, task));
    let r = Frame::NONE
        .inner_margin(Margin::symmetric(20, 16))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                glyph(ui, t, state, true);
                let w = ui.available_width() - 40.0;
                ui.allocate_ui(vec2(w, 22.0), |ui| {
                    ui.set_width(w);
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(title)
                                .font(sans(16.0, Weight::SemiBold))
                                .color(t.c.text_primary),
                        )
                        .wrap(),
                    );
                });
                if close_button(ui, t) {
                    act(s, FactoryAction::CloseDrawer);
                }
            });
        })
        .response
        .rect;
    ui.painter()
        .hline(r.x_range(), r.bottom() - 0.5, Stroke::new(1.0, t.c.divider));
}

/// The drawer's bordered 22px close button (`.iconBtn`).
fn close_button(ui: &mut Ui, t: &ThemeTokens) -> bool {
    let name = crate::i18n::t("factory", "drawer.close");
    let (r, resp) = ui.allocate_exact_size(vec2(22.0, 22.0), egui::Sense::click());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, name));
    let hover = resp.hovered();
    ui.painter().rect(
        r,
        radius(t.radii.sm),
        if hover {
            t.c.hover_bg
        } else {
            egui::Color32::TRANSPARENT
        },
        Stroke::new(1.0, t.c.divider),
        egui::StrokeKind::Inside,
    );
    crate::ui::icons::paint(
        ui.painter(),
        Rect::from_center_size(r.center(), vec2(14.0, 14.0)),
        "close",
        if hover {
            t.c.text_primary
        } else {
            t.c.text_muted
        },
    );
    if resp.has_focus() {
        crate::ui::primitives::paint_focus_ring(ui.painter(), r, t.radii.sm, t);
    }
    resp.on_hover_text(name).clicked()
}

fn section(ui: &mut Ui, t: &ThemeTokens, title: &str) {
    ui.add_space(16.0);
    label(ui, text(title, Type::BodyStrong, t.c.text_muted));
    ui.add_space(8.0);
}

/// The rule under a section.
fn section_end(ui: &mut Ui, t: &ThemeTokens) {
    ui.add_space(16.0);
    crate::ui::primitives::divider(ui, t.c.divider);
}

/// `.btn` / `.btnPrimary` of the factory view: 36px, bordered, the primary
/// one on `--accent-bg`.
pub(super) fn view_btn(
    ui: &mut Ui,
    t: &ThemeTokens,
    s: &str,
    primary: bool,
    enabled: bool,
) -> bool {
    let g = ui.painter().layout_no_wrap(
        s.to_string(),
        sans(Type::Caption.size(), Weight::Regular),
        egui::Color32::PLACEHOLDER,
    );
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let (r, resp) = ui.allocate_exact_size(vec2(g.size().x + 34.0, 36.0), sense);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, enabled, s));
    let dim = if enabled { 1.0 } else { 0.5 };
    let fill = if enabled && resp.hovered() {
        t.c.hover_bg
    } else if primary {
        t.c.accent_bg
    } else {
        t.c.selected_bg
    };
    ui.painter().rect(
        r,
        radius(t.radii.md),
        fill.gamma_multiply(dim),
        Stroke::new(1.0, t.c.divider.gamma_multiply(dim)),
        egui::StrokeKind::Inside,
    );
    ui.painter().galley(
        r.center() - g.size() / 2.0,
        g,
        t.c.text_primary.gamma_multiply(dim),
    );
    if resp.has_focus() {
        crate::ui::primitives::paint_focus_ring(ui.painter(), r, t.radii.md, t);
    }
    resp.clicked() && enabled
}

fn body_sections(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    snap: &Snapshot,
    detail: &TaskDetail,
) {
    let task = &detail.task;
    let story = &detail.story;
    let fid = snap.factory.id.clone();
    meta_line(ui, s, t, snap, detail);
    section_end(ui, t);
    approval(ui, s, t, snap, task);
    if task.stage == TaskStage::Backlog {
        edit_form(ui, s, t, &fid, task);
    }
    right_now(ui, s, t, snap, task, story, &detail.rounds);
    section_end(ui, t);
    acceptance(ui, t, story, task);
    section_end(ui, t);
    story_section(ui, t, snap, story);
    section_end(ui, t);
    cost_by_run(ui, t, story);
    rounds(ui, s, t, &fid, &task.id, &detail.rounds);
    if task.stage != TaskStage::Done {
        // The heading stands over the loop's button before the first round.
        if detail.rounds.is_empty() {
            section_end(ui, t);
            section(ui, t, crate::i18n::t("factoryDetail", "rounds.title"));
        }
        ui.add_space(8.0);
        super::review_setup::task_override(
            ui,
            s,
            t,
            &fid,
            &task.id,
            detail.review_loop.as_ref(),
            detail.loop_overridden,
        );
    }
    branch(ui, t, detail);
    spec(ui, t, snap, task);
    history(ui, t, detail);
    restart(ui, s, t, &fid, task);
}

fn meta_line(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, snap: &Snapshot, d: &TaskDetail) {
    let task = &d.task;
    let row_h = std::mem::replace(&mut ui.spacing_mut().interact_size.y, 16.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(16.0, 8.0);
        let mut stage = model::stage_label(task.stage).to_string();
        if task.stage == TaskStage::InReview
            && let Some(r) = d.rounds.last()
        {
            stage.push_str(" · ");
            stage.push_str(&crate::i18n::tf(
                "factoryDetail",
                "header.round",
                &[("round", &r.record.round)],
            ));
        }
        label(ui, text(stage, Type::Caption, t.c.text_muted));
        match task.risk {
            TaskRisk::Risky => {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    crate::ui::icons::icon(ui, "warning", 12.0, t.c.accent_warning);
                    label(
                        ui,
                        text(
                            crate::i18n::t("factory", "risk.risky"),
                            Type::Caption,
                            t.c.accent_warning,
                        ),
                    );
                });
            }
            TaskRisk::Routine => {
                label(
                    ui,
                    text(
                        crate::i18n::t("factory", "risk.routine"),
                        Type::Caption,
                        t.c.text_muted,
                    ),
                );
            }
        }
        if let Some(r) = &task.blocked_reason {
            label(
                ui,
                text(
                    crate::i18n::tf("factory", "card.line.blocked", &[("reason", &(r))]),
                    Type::Caption,
                    t.c.accent_warning,
                ),
            );
        }
        if let Some(n) = task.pr_number {
            meta(ui, format!("PR #{n}"), t.c.text_muted);
        }
        if d.story.cost_usd > 0.0 {
            meta(ui, model::usd(d.story.cost_usd), t.c.text_muted);
        }
        let now = chrono::Utc::now();
        let start = first_at(&d.story)
            .unwrap_or(task.created_at.as_str())
            .to_string();
        let elapsed = if task.stage == TaskStage::Done {
            model::seconds_since(&start, now)
                .zip(model::seconds_since(&task.updated_at, now))
                .map(|(a, b)| a - b)
        } else {
            model::seconds_since(&start, now)
        };
        if let Some(e) = elapsed {
            meta(ui, model::duration(e, true), t.c.text_muted);
        }
    });
    ui.spacing_mut().interact_size.y = row_h;
    ui.add_space(12.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
        if let Some(url) = &task.pr_url
            && Button::new(crate::i18n::t("factory", "header.open_pr"))
                .small()
                .show(ui, t)
                .clicked()
        {
            s.act(Action::OpenUrl(url.clone()));
        }
        let active = d.story.right_now.first();
        if let Some(run) = active
            && let Some(ws) = &run.workspace_id
        {
            let label = if run.role_kind == claudette::model::RoleKind::Review {
                crate::i18n::t("factoryDetail", "header.open_review_session")
            } else {
                crate::i18n::t("factoryDetail", "header.open_session")
            };
            if Button::new(label)
                .small()
                .icon("chat")
                .show(ui, t)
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
        }
        run_controls(ui, s, t, &d.task.factory_id, d);
        if active.is_none()
            && let Some(ws) = &task.workspace_id
            && s.workspace(ws).is_some()
            && Button::new(crate::i18n::t("factoryDetail", "header.open_session"))
                .small()
                .icon("chat")
                .show(ui, t)
                .clicked()
        {
            act(
                s,
                FactoryAction::OpenSession {
                    workspace_id: ws.clone(),
                    chat_session_id: None,
                },
            );
        }
        if task.stage == TaskStage::Backlog
            && s.factory
                .drawer
                .as_ref()
                .is_some_and(|d| d.editing.is_none())
            && Button::new(crate::i18n::t("factory", "drawer.edit"))
                .small()
                .show(ui, t)
                .clicked()
            && let Some(d) = &mut s.factory.drawer
        {
            d.editing = Some(TaskEdit {
                title: task.title.clone(),
                spec: task.spec.clone(),
                acceptance: task.acceptance.join("\n"),
                out_of_scope: task.out_of_scope.clone(),
                hot_files: task.hot_files.join("\n"),
                risk: Some(task.risk),
            });
        }
        stop_task(ui, s, t, snap, &task.id);
    });
}

/// The task's runs a drawer-wide Stop ends.
fn active_run_ids(runs: &[RunSummary], task_id: &str) -> Vec<String> {
    runs.iter()
        .filter(|r| r.task_id.as_deref() == Some(task_id))
        .filter(|r| {
            matches!(
                r.status,
                RunStatus::Running | RunStatus::Queued | RunStatus::NeedsAttention
            )
        })
        .map(|r| r.id.clone())
        .collect()
}

fn stop_task(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, snap: &Snapshot, task_id: &str) {
    let run_ids = active_run_ids(&snap.status.active_runs, task_id);
    if run_ids.is_empty() {
        return;
    }
    if Button::new(crate::i18n::t("factoryDetail", "header.stop"))
        .small()
        .show(ui, t)
        .clicked()
    {
        s.confirm = Some(crate::ui::modal::Confirm {
            title: crate::i18n::t("factoryDetail", "header.stop_confirm").into(),
            body: String::new(),
            confirm: crate::i18n::t("factoryDetail", "header.stop_yes").into(),
            danger: true,
            action: Action::Factory(FactoryAction::Run(FactoryCmd::StopRuns {
                factory_id: snap.factory.id.clone(),
                run_ids,
            })),
        });
    }
}

fn first_at(story: &TaskStory) -> Option<&str> {
    story.entries.first().map(|e| match e {
        StoryEntry::Decision { at, .. }
        | StoryEntry::StageChanged { at, .. }
        | StoryEntry::Run { at, .. }
        | StoryEntry::ReviewRound { at, .. }
        | StoryEntry::OwnerAction { at, .. }
        | StoryEntry::ChangeRequest { at, .. } => at.as_str(),
    })
}

/// `ApprovalControls` (drawer variant).
fn approval(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, snap: &Snapshot, task: &FactoryTask) {
    let summary = snap
        .status
        .stages
        .iter()
        .flat_map(|c| c.tasks.iter())
        .find(|x| x.id == task.id)
        .cloned();
    let Some(summary) = summary else { return };
    if summary.pending_approval_action_id.is_none() && summary.changes_requested.is_none() {
        return;
    }
    ui.add_space(16.0);
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 8.0;
        if let Some(note) = &summary.changes_requested {
            pill(
                ui,
                t,
                crate::i18n::t("factoryDetail", "story.change_request"),
                Tone::Warning,
            );
            para(ui, note.clone(), Type::Caption, t.c.text_muted);
        } else {
            pill(
                ui,
                t,
                crate::i18n::t("factory", "approval.awaiting"),
                Tone::Warning,
            );
        }
        let Some(action_id) = summary.pending_approval_action_id else {
            return;
        };
        let merge = snap.factory.permissions.merge_after_approval
            && snap.factory.delivery_mode == DeliveryMode::PerTaskPr;
        let (open, mut note) = s
            .factory
            .drawer
            .as_ref()
            .map(|d| (d.changes_open, d.change_note.clone()))
            .unwrap_or_default();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let label = if merge {
                crate::i18n::t("factory", "approval.approve_merge")
            } else {
                crate::i18n::t("factory", "approval.approve")
            };
            if view_btn(ui, t, label, true, true) {
                act(
                    s,
                    FactoryAction::Run(FactoryCmd::CompleteAction {
                        factory_id: snap.factory.id.clone(),
                        action_id,
                        note: None,
                    }),
                );
            }
            if !open
                && view_btn(
                    ui,
                    t,
                    crate::i18n::t("factory", "approval.request_changes"),
                    false,
                    true,
                )
                && let Some(d) = &mut s.factory.drawer
            {
                d.changes_open = true;
            }
        });
        if open {
            let w = ui.available_width();
            text_area(
                ui,
                t,
                &mut note,
                crate::i18n::t("factory", "approval.note_placeholder"),
                Id::unique("drawer-changes"),
                3,
                w,
            );
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if view_btn(
                    ui,
                    t,
                    crate::i18n::t("factory", "common.cancel"),
                    false,
                    true,
                ) && let Some(d) = &mut s.factory.drawer
                {
                    d.changes_open = false;
                    d.change_note.clear();
                    note.clear();
                    return;
                }
                let ready = !note.trim().is_empty() && note.chars().count() <= 2000;
                if view_btn(
                    ui,
                    t,
                    crate::i18n::t("factory", "approval.send"),
                    true,
                    ready,
                ) {
                    act(
                        s,
                        FactoryAction::Run(FactoryCmd::RequestChanges {
                            factory_id: snap.factory.id.clone(),
                            task_id: task.id.clone(),
                            note: note.trim().to_string(),
                        }),
                    );
                }
            });
            if let Some(d) = &mut s.factory.drawer
                && d.changes_open
            {
                d.change_note = note;
            }
        }
    });
}

fn edit_form(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, fid: &str, task: &FactoryTask) {
    let Some(mut e) = s.factory.drawer.as_mut().and_then(|d| d.editing.take()) else {
        return;
    };
    let mut keep = true;
    ui.add_space(16.0);
    let w = ui.available_width();
    super::field(ui, t, crate::i18n::t("factory", "new_task.title"), |ui| {
        text_input(ui, t, &mut e.title, "", Id::unique("edit-title"), w)
    });
    super::field(ui, t, crate::i18n::t("factory", "new_task.spec"), |ui| {
        text_area(ui, t, &mut e.spec, "", Id::unique("edit-spec"), 4, w)
    });
    super::field(
        ui,
        t,
        crate::i18n::t("factory", "new_task.acceptance"),
        |ui| {
            text_area(
                ui,
                t,
                &mut e.acceptance,
                crate::i18n::t("factory", "new_task.acceptance_hint"),
                Id::unique("edit-acc"),
                4,
                w,
            )
        },
    );
    super::field(
        ui,
        t,
        crate::i18n::t("factory", "drawer.out_of_scope"),
        |ui| text_area(ui, t, &mut e.out_of_scope, "", Id::unique("edit-oos"), 2, w),
    );
    super::field(ui, t, crate::i18n::t("factory", "drawer.hot_files"), |ui| {
        text_area(
            ui,
            t,
            &mut e.hot_files,
            crate::i18n::t("factory", "drawer.hot_files_hint"),
            Id::unique("edit-hot"),
            2,
            w,
        )
    });
    super::field(ui, t, crate::i18n::t("factory", "new_task.risk"), |ui| {
        let mut r = e.risk.unwrap_or(TaskRisk::Routine);
        crate::ui::primitives::segmented(
            ui,
            t,
            &mut r,
            &[
                (TaskRisk::Routine, crate::i18n::t("factory", "risk.routine")),
                (TaskRisk::Risky, crate::i18n::t("factory", "risk.risky")),
            ],
        );
        e.risk = Some(r);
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
        let patch = edit_patch(task, &e);
        if Button::new(crate::i18n::t("factory", "drawer.save"))
            .small()
            .enabled(patch != TaskPatch::default() && !e.title.trim().is_empty())
            .show(ui, t)
            .clicked()
        {
            act(
                s,
                FactoryAction::Run(FactoryCmd::UpdateTask {
                    factory_id: fid.to_string(),
                    task_id: task.id.clone(),
                    patch: Box::new(patch),
                }),
            );
        }
    });
    if keep && let Some(d) = &mut s.factory.drawer {
        d.editing = Some(e);
    }
}

/// Only the fields that changed (`update_factory_task`'s patch).
pub fn edit_patch(task: &FactoryTask, e: &TaskEdit) -> TaskPatch {
    let title = e.title.trim().to_string();
    let acceptance = lines(&e.acceptance);
    let hot = lines(&e.hot_files);
    TaskPatch {
        title: (title != task.title).then_some(title),
        spec: (e.spec != task.spec).then(|| e.spec.clone()),
        acceptance: (acceptance != task.acceptance).then_some(acceptance),
        out_of_scope: (e.out_of_scope != task.out_of_scope).then(|| e.out_of_scope.clone()),
        hot_files: (hot != task.hot_files).then_some(hot),
        risk: e.risk.filter(|r| *r != task.risk),
        ..Default::default()
    }
}

fn right_now(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    snap: &Snapshot,
    task: &FactoryTask,
    story: &TaskStory,
    rounds: &[ReviewRoundDetail],
) {
    section(ui, t, crate::i18n::t("factoryDetail", "right_now.title"));
    // The task's own stall, unless a run's card already says it.
    let stall = snap
        .status
        .stages
        .iter()
        .flat_map(|c| c.tasks.iter())
        .find(|x| x.id == task.id)
        .and_then(|x| x.stall.clone())
        .filter(|st| {
            !story
                .right_now
                .iter()
                .any(|r| r.stall.as_ref().is_some_and(|o| o.cause == st.cause))
        });
    if story.right_now.is_empty() && stall.is_none() {
        use claudette::model::factory_overview::NextStepKind as K;
        let idle = match story.next.kind {
            K::Unblock => crate::i18n::t("factoryDetail", "right_now.wait_unblock"),
            K::Dependencies => crate::i18n::t("factoryDetail", "right_now.wait_dependencies"),
            K::Implement => crate::i18n::t("factoryDetail", "right_now.wait_implement"),
            K::Wait => crate::i18n::t("factoryDetail", "right_now.wait_wait"),
            K::Review => crate::i18n::t("factoryDetail", "right_now.wait_review"),
            K::Fix => crate::i18n::t("factoryDetail", "right_now.wait_fix"),
            K::Approve => crate::i18n::t("factoryDetail", "right_now.wait_approve"),
            K::Nothing => crate::i18n::t("factoryDetail", "right_now.idle"),
        };
        para(ui, idle, Type::Caption, t.c.text_muted);
        return;
    }
    let w = ui.available_width();
    for run in &story.right_now {
        crate::ui::primitives::surface(ui, t, crate::ui::primitives::Level::Raised, 12.0, |ui| {
            ui.set_width(w - 26.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                glyph(ui, t, model::run_glyph(run.status), true);
                let role = match run.review_round {
                    Some(n) => {
                        crate::i18n::tf("factory", "card.line.review_round", &[("round", &(n))])
                    }
                    None if run.role_label.is_empty() => model::role_label(&run.role),
                    None => run.role_label.clone(),
                };
                label(ui, text(role, Type::BodyStrong, t.c.text_primary));
                if run.run_ids.len() > 1 {
                    label(
                        ui,
                        text(
                            crate::i18n::tf(
                                "factoryDetail",
                                "right_now.reviewers",
                                &[("count", &(run.run_ids.len()))],
                            ),
                            Type::Caption,
                            t.c.text_muted,
                        ),
                    );
                }
                meta(
                    ui,
                    model::agent_label(run.backend_id.as_deref(), run.model.as_deref()),
                    t.c.text_dim,
                );
                meta(
                    ui,
                    crate::format::format_elapsed_compact(run.age_seconds.max(0) as u64),
                    t.c.text_faint,
                );
            });
            if let Some(r) = &run.review {
                let lines = reviewer_lines(snap, rounds, run.review_round);
                if lines.is_empty() {
                    let args = [
                        ("reported", &r.reported as &dyn std::fmt::Display),
                        ("reviewers", &r.reviewers),
                        ("reading", &r.reading),
                    ];
                    let line = crate::i18n::tf("factoryDetail", "right_now.panel_summary", &args);
                    para(ui, line, Type::Caption, t.c.text_muted);
                }
                for line in lines {
                    para(ui, line, Type::Caption, t.c.text_muted);
                }
            }
            if let Some(stall) = &run.stall {
                para(
                    ui,
                    model::stall_sentence(
                        stall,
                        super::overview::holder_title(snap, stall).as_deref(),
                    ),
                    Type::Caption,
                    t.c.accent_warning,
                );
                if let Some(task_id) = &run.task_id {
                    super::overview::stall_controls(ui, s, t, snap, task_id, stall);
                }
            }
        });
        ui.add_space(8.0);
    }
    if let Some(stall) = stall {
        stall_line(ui, s, t, snap, &task.id, &stall);
    }
}

/// Each reviewer of the round still out, and where it stands.
fn reviewer_lines(snap: &Snapshot, rounds: &[ReviewRoundDetail], n: Option<u32>) -> Vec<String> {
    let Some(round) = rounds.iter().rev().find(|r| Some(r.record.round) == n) else {
        return Vec::new();
    };
    let lines = round.record.reviewers.iter().map(|rev| {
        let run = rev.run_id.as_deref().and_then(|id| snap.run(id));
        // A finished member's report is on its run until the round resolves.
        let verdict = rev.verdict.or_else(|| {
            let report = run?.report.as_ref()?;
            serde_json::from_value(report.get("verdict")?.clone()).ok()
        });
        let blocking = if rev.verdict.is_some() {
            rev.blocking as usize
        } else {
            run.and_then(|r| r.report.as_ref()?.get("blocking")?.as_array())
                .map_or(0, Vec::len)
        };
        let settled = run.is_some_and(|r| {
            !matches!(
                r.status,
                claudette::model::RunStatus::Queued | claudette::model::RunStatus::Running
            )
        });
        let state = match verdict {
            Some(v) => {
                let key = match v {
                    ReviewVerdict::Approve => "verdict.approve",
                    ReviewVerdict::ChangesRequested => "verdict.changes_requested",
                };
                let args = [
                    (
                        "verdict",
                        &crate::i18n::t("factory", key) as &dyn std::fmt::Display,
                    ),
                    ("blocking", &blocking),
                ];
                crate::i18n::tf("factoryDetail", "right_now.reviewer_reported", &args)
            }
            None if settled => {
                crate::i18n::t("factoryDetail", "right_now.reviewer_failed").to_owned()
            }
            None => {
                let secs = run
                    .and_then(|r| {
                        let at = r.started_at.as_ref().unwrap_or(&r.created_at);
                        model::seconds_since(at, chrono::Utc::now())
                    })
                    .unwrap_or_default();
                let elapsed = model::duration(secs, false);
                let args = [("elapsed", &elapsed as &dyn std::fmt::Display)];
                crate::i18n::tf("factoryDetail", "right_now.reviewer_reading", &args)
            }
        };
        format!("{} · {state}", rev.label)
    });
    lines.collect()
}

/// `DrawerStallLine`: the amber strip with the cause and its actions.
fn stall_line(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    snap: &Snapshot,
    task_id: &str,
    stall: &claudette::model::StallInfo,
) {
    use claudette::model::StallAction as A;
    let answered_here = stall
        .actions
        .iter()
        .all(|a| matches!(a, A::Approve | A::AnswerOwnerAction));
    let w = ui.available_width();
    Frame::NONE
        .fill(t.c.accent_warning_bg)
        .corner_radius(radius(t.radii.md))
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(w - 24.0);
            ui.spacing_mut().interact_size.y = 18.0;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(8.0, 6.0);
                crate::ui::icons::icon(ui, "warning", 14.0, t.c.accent_warning);
                let holder = super::overview::holder_title(snap, stall);
                let sentence = model::stall_sentence(stall, holder.as_deref());
                let sentence = text(sentence, Type::Caption, t.c.accent_warning);
                ui.add(egui::Label::new(sentence).wrap());
                if answered_here {
                    // This drawer is where it is answered: say so, at the right,
                    // or on the next line when the sentence leaves no room.
                    let hint = crate::i18n::t("factoryOverview", "stall.suggest_approve");
                    let font = sans(Type::Caption.size(), Weight::Regular);
                    let need = ui
                        .painter()
                        .layout_no_wrap(hint.into(), font, t.c.text_muted);
                    if ui.available_size_before_wrap().x < need.size().x {
                        ui.end_row();
                    }
                    let fits_row = need.size().x <= ui.available_width();
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let hint = text(hint, Type::Caption, t.c.text_muted);
                        let label = if fits_row {
                            egui::Label::new(hint).extend()
                        } else {
                            egui::Label::new(hint).wrap()
                        };
                        ui.add(label);
                    });
                }
            });
            // Their own line, so a narrow drawer wraps them instead of
            // cutting them off.
            if !answered_here {
                super::overview::stall_controls(ui, s, t, snap, task_id, stall);
            }
        });
}

fn acceptance(ui: &mut Ui, t: &ThemeTokens, story: &TaskStory, task: &FactoryTask) {
    let title = if story.acceptance.total > 0 {
        crate::i18n::tf(
            "factoryDetail",
            "acceptance.title",
            &[
                ("met", &(story.acceptance.met)),
                ("total", &(story.acceptance.total)),
            ],
        )
    } else {
        crate::i18n::t("factory", "new_task.acceptance").to_string()
    };
    section(ui, t, &title);
    let items: Vec<(String, bool)> = if story.acceptance_items.is_empty() {
        task.acceptance.iter().map(|a| (a.clone(), false)).collect()
    } else {
        story
            .acceptance_items
            .iter()
            .map(|a| (a.text.clone(), a.met))
            .collect()
    };
    if items.is_empty() {
        para(
            ui,
            crate::i18n::t("factory", "drawer.none"),
            Type::Body,
            t.c.text_dim,
        );
    }
    for (text_s, met) in items {
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if met {
                crate::ui::icons::icon(ui, "check", 12.0, t.c.accent_success);
            } else {
                let (r, _) = ui.allocate_exact_size(vec2(12.0, 16.0), egui::Sense::hover());
                let b = Rect::from_center_size(r.center(), vec2(12.0, 12.0));
                ui.painter().rect_stroke(
                    b,
                    crate::ui::primitives::radius(3.0),
                    Stroke::new(1.5, t.c.text_dim),
                    egui::StrokeKind::Inside,
                );
            }
            para(
                ui,
                text_s,
                Type::Body,
                if met {
                    t.c.text_primary
                } else {
                    t.c.text_muted
                },
            );
        });
        ui.add_space(4.0);
    }
}

fn story_section(ui: &mut Ui, t: &ThemeTokens, snap: &Snapshot, story: &TaskStory) {
    section(ui, t, crate::i18n::t("factoryDetail", "story.title"));
    if story.entries.is_empty() {
        para(
            ui,
            crate::i18n::t("factoryDetail", "story.empty"),
            Type::Body,
            t.c.text_dim,
        );
    }
    if story.truncated {
        para(
            ui,
            crate::i18n::tf(
                "factoryDetail",
                "story.truncated",
                &[("n", &story.entries.len())],
            ),
            Type::Caption,
            t.c.text_dim,
        );
    }
    for (i, e) in story.entries.iter().enumerate() {
        let (state, line, at) = story_line(e);
        if i > 0 {
            crate::ui::primitives::divider(ui, t.c.border_subtle);
        }
        ui.add_space(8.0);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            // Stage moves, decisions and change requests take an icon.
            let icon = match e {
                StoryEntry::StageChanged { .. } => Some("chevron-right"),
                StoryEntry::Decision { .. } => Some("flag"),
                StoryEntry::ChangeRequest { .. } => Some("edit"),
                _ => None,
            };
            match icon {
                Some(name) => {
                    crate::ui::icons::icon(ui, name, 14.0, t.c.text_dim);
                }
                None => {
                    glyph(ui, t, state, false);
                }
            }
            let time = ui.painter().layout_no_wrap(
                story_time(at),
                mono(Type::Meta.size(), Weight::Regular),
                t.c.text_dim,
            );
            let w = ui.available_width() - time.size().x - 8.0;
            ui.allocate_ui_with_layout(
                vec2(w, 0.0),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_width(w);
                    para(ui, line, Type::Body, t.c.text_primary);
                    for extra in story_extras(e) {
                        para(ui, extra, Type::Caption, t.c.text_dim);
                    }
                    story_findings(ui, t, e);
                    if let StoryEntry::Run {
                        run_id,
                        checks_passed,
                        checks_total,
                        unverified,
                        ..
                    } = e
                    {
                        let mut checks = Vec::new();
                        if *checks_total > 0 {
                            checks.push(crate::i18n::tf(
                                "factoryDetail",
                                "story.checks",
                                &[("passed", &checks_passed), ("total", &checks_total)],
                            ));
                        }
                        if *unverified > 0 {
                            checks.push(crate::i18n::tf(
                                "factoryDetail",
                                "story.unverified",
                                &[("count", &unverified)],
                            ));
                        }
                        if !checks.is_empty() {
                            para(ui, checks.join(" \u{b7} "), Type::Caption, t.c.text_dim);
                        }
                        if let Some(report) = snap.run(run_id).and_then(|r| r.report.as_ref()) {
                            if let Some(sum) = report.get("summary").and_then(|v| v.as_str()) {
                                para(ui, sum.to_string(), Type::Caption, t.c.text_dim);
                            }
                            super::run_report::show(ui, t, run_id, report);
                        }
                    }
                },
            );
            let (r, _) = ui.allocate_exact_size(time.size(), egui::Sense::hover());
            ui.painter().galley(r.min, time, t.c.text_dim);
        });
        ui.add_space(8.0);
    }
    crate::ui::primitives::divider(ui, t.c.border_subtle);
    ui.add_space(8.0);
    let integration = snap.factory.delivery_mode == DeliveryMode::IntegrationBranch;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        crate::ui::icons::icon(ui, "clock", 12.0, t.c.text_dim);
        para(
            ui,
            model::next_step_text(
                story.next.kind,
                story.next.merge_after_approval,
                integration,
            ),
            Type::Body,
            t.c.text_muted,
        );
    });
}

/// The clock time (`formatClock`).
fn story_time(at: &str) -> String {
    let Ok(when) = chrono::DateTime::parse_from_rfc3339(at)
        .map(|d| d.with_timezone(&chrono::Utc))
        .or_else(|_| {
            chrono::NaiveDateTime::parse_from_str(at, "%Y-%m-%d %H:%M:%S%.f").map(|d| d.and_utc())
        })
    else {
        return String::new();
    };
    crate::views::scheduler::fmt::time(when.timestamp_millis())
}

/// One story row: glyph, sentence, timestamp.
pub fn story_line(e: &StoryEntry) -> (AgentState, String, &str) {
    match e {
        StoryEntry::Decision {
            seq, summary, at, ..
        } => (
            AgentState::Idle,
            match seq {
                Some(n) => format!("D{n} {summary}"),
                None => summary.clone(),
            },
            at,
        ),
        StoryEntry::StageChanged { from, to, at, .. } => (
            AgentState::Idle,
            match (from, to) {
                (Some(a), Some(b)) => crate::i18n::tf(
                    "factoryDetail",
                    "story.stage_from_to",
                    &[
                        ("from", &(model::stage_label(*a))),
                        ("to", &(model::stage_label(*b))),
                    ],
                ),
                (None, Some(b)) => crate::i18n::tf(
                    "factoryDetail",
                    "story.stage_to",
                    &[("to", &(model::stage_label(*b)))],
                ),
                _ => "Moved".into(),
            },
            at,
        ),
        StoryEntry::Run {
            fix_round,
            backend_id,
            model: m,
            status,
            role_kind,
            at,
            ..
        } => {
            let agent = model::agent_label(backend_id.as_deref(), m.as_deref());
            let role = match fix_round {
                Some(n) => crate::i18n::tf("factoryDetail", "story.fix_round", &[("fix", &(n))]),
                None => {
                    use claudette::model::RoleKind as K;
                    let key = match role_kind {
                        K::Lead => "role_kind.lead",
                        K::Implement => "role_kind.implement",
                        K::Review => "role_kind.review",
                        K::MergeReview => "role_kind.merge_review",
                        K::Fix => "role_kind.fix",
                    };
                    crate::i18n::t("factory", key).to_string()
                }
            };
            use claudette::model::RunStatus;
            let key = match status {
                RunStatus::Queued => "story.run_queued",
                RunStatus::Running => "story.run_running",
                RunStatus::NeedsAttention => "story.run_needs_attention",
                RunStatus::Completed => "story.run_completed",
                RunStatus::Failed => "story.run_failed",
                RunStatus::Stopped => "story.run_stopped",
                RunStatus::TimedOut => "story.run_timed_out",
            };
            let line = crate::i18n::tf("factoryDetail", key, &[("role", &role), ("agent", &agent)]);
            (model::run_glyph(*status), line, at)
        }
        StoryEntry::ReviewRound {
            round,
            tally,
            finished_at,
            at,
            ..
        } => {
            let n = tally.reviewers;
            let blocking = tally.open_blocking.unwrap_or(tally.blocking);
            let (state, line) = if finished_at.is_none() {
                (
                    AgentState::Running,
                    crate::i18n::tf(
                        "factoryDetail",
                        "story.round_running",
                        &[("round", &round), ("reviewers", &n)],
                    ),
                )
            } else if tally.reported == 0 {
                (
                    AgentState::Stopped,
                    crate::i18n::tf(
                        "factoryDetail",
                        "story.round_no_report",
                        &[("round", &(round))],
                    ),
                )
            } else if tally.verdict == Some(ReviewVerdict::Approve) {
                (
                    AgentState::Done,
                    crate::i18n::tf(
                        "factoryDetail",
                        "story.round_approve",
                        &[("round", &round), ("reviewers", &n)],
                    ),
                )
            } else {
                (
                    AgentState::Stopped,
                    crate::i18n::tf(
                        "factoryDetail",
                        "story.round_changes",
                        &[
                            ("round", &round),
                            ("reviewers", &n),
                            ("blocking", &blocking),
                        ],
                    ),
                )
            };
            (state, line, at)
        }
        StoryEntry::OwnerAction {
            summary,
            done_at,
            at,
            ..
        } => (
            if done_at.is_some() {
                AgentState::Done
            } else {
                AgentState::NeedsYou
            },
            if done_at.is_some() {
                crate::i18n::tf(
                    "factoryDetail",
                    "story.owner_action_done",
                    &[("summary", &(summary))],
                )
            } else {
                crate::i18n::tf(
                    "factoryDetail",
                    "story.owner_action_open",
                    &[("summary", &(summary))],
                )
            },
            at,
        ),
        StoryEntry::ChangeRequest { note, at, .. } => (
            AgentState::NeedsYou,
            crate::i18n::tf(
                "factory",
                "approval.changes_requested",
                &[("note", &(note))],
            ),
            at,
        ),
    }
}

/// A round's blocking findings: the priority in red, the location as code,
/// then what goes wrong (`.finding`).
fn story_findings(ui: &mut Ui, t: &ThemeTokens, e: &StoryEntry) {
    const SHOWN: usize = 6;
    let StoryEntry::ReviewRound { findings, .. } = e else {
        return;
    };
    for f in findings.iter().take(SHOWN) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 2.0);
            if let Some(p) = f.priority {
                let p = format!("{p:?}");
                label(ui, text(p, Type::Caption, t.c.status_stopped));
            }
            let line = f.line.map(|l| format!(":{l}")).unwrap_or_default();
            let location = egui::RichText::new(format!("{}{line}", f.path))
                .font(mono(11.5, Weight::Regular))
                .color(t.c.text_primary)
                .background_color(t.c.hover_bg);
            ui.add(egui::Label::new(location).wrap());
            let scenario = text(f.scenario.clone(), Type::Caption, t.c.text_dim);
            ui.add(egui::Label::new(scenario).wrap());
        });
    }
    if findings.len() > SHOWN {
        let more = findings.len() - SHOWN;
        let args = [("count", &more as &dyn std::fmt::Display)];
        let more = crate::i18n::tf("factoryDetail", "story.more_findings", &args);
        para(ui, more, Type::Caption, t.c.text_dim);
    }
}

/// A decision's reason, under its row.
fn story_extras(e: &StoryEntry) -> Vec<String> {
    match e {
        StoryEntry::Decision {
            reason: Some(reason),
            ..
        } => vec![crate::i18n::tf(
            "factoryDetail",
            "story.quote",
            &[("text", reason)],
        )],
        _ => Vec::new(),
    }
}

fn cost_by_run(ui: &mut Ui, t: &ThemeTokens, story: &TaskStory) {
    if story.cost_by_run.is_empty() {
        return;
    }
    section(ui, t, crate::i18n::t("factoryDetail", "cost.title"));
    let max = story
        .cost_by_run
        .iter()
        .map(|c| c.usd)
        .fold(0.0_f64, f64::max)
        .max(0.0001);
    for c in &story.cost_by_run {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let (r, _) = ui.allocate_exact_size(vec2(140.0, 18.0), egui::Sense::hover());
            // The label already counts the round ("Review 2", "Fix 1").
            let g = crate::ui::primitives::truncated(
                ui,
                &c.label,
                mono(11.5, Weight::Regular),
                t.c.text_muted,
                140.0,
            );
            ui.painter().galley(r.left_top(), g, t.c.text_muted);
            let w = ui.available_width() - 70.0;
            let args = [("label", &c.label as &dyn std::fmt::Display)];
            let name = crate::i18n::tf("factoryDetail", "cost.bar_aria", &args);
            meter(ui, t, (c.usd / max) as f32, w)
                .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, name.clone()));
            meta(ui, model::usd(c.usd), t.c.text_primary);
        });
    }
}

/// The review rounds table, one surface per round, plus the loop's question.
fn rounds(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    fid: &str,
    task_id: &str,
    rounds: &[ReviewRoundDetail],
) {
    if rounds.is_empty() {
        return;
    }
    section(ui, t, crate::i18n::t("factoryDetail", "rounds.title"));
    super::rounds::list(ui, s, t, fid, task_id, rounds);
}

fn branch(ui: &mut Ui, t: &ThemeTokens, d: &TaskDetail) {
    if d.branch.is_none() && d.task.workspace_id.is_none() && d.task.pr_url.is_none() {
        return;
    }
    section(ui, t, "Branch & commits");
    if let Some(b) = &d.branch {
        meta(ui, format!("branch {b}"), t.c.text_muted);
    }
    if let Some(ws) = &d.task.workspace_id {
        meta(ui, format!("workspace {ws}"), t.c.text_dim);
    }
    if let Some(n) = d.task.issue_number {
        meta(ui, format!("issue #{n}"), t.c.text_dim);
    }
}

fn spec(ui: &mut Ui, t: &ThemeTokens, snap: &Snapshot, task: &FactoryTask) {
    ui.add_space(16.0);
    egui::CollapsingHeader::new(text(
        crate::i18n::t("factory", "new_task.spec"),
        Type::BodyStrong,
        t.c.text_primary,
    ))
    .id_salt(("drawer-spec", &task.id))
    .default_open(false)
    .show(ui, |ui| {
        let none = |s: &str| {
            if s.trim().is_empty() {
                crate::i18n::t("factory", "drawer.none").to_string()
            } else {
                s.to_string()
            }
        };
        sub(ui, t, crate::i18n::t("factory", "new_task.spec"));
        para(ui, none(&task.spec), Type::Body, t.c.text_primary);
        sub(ui, t, crate::i18n::t("factory", "drawer.out_of_scope"));
        para(ui, none(&task.out_of_scope), Type::Body, t.c.text_primary);
        sub(ui, t, crate::i18n::t("factory", "drawer.depends_on"));
        if task.depends_on.is_empty() {
            para(
                ui,
                crate::i18n::t("factory", "drawer.none"),
                Type::Body,
                t.c.text_dim,
            );
        }
        for d in &task.depends_on {
            let title = snap.task(d).map(|x| x.title.clone()).unwrap_or(d.clone());
            para(ui, format!("• {title}"), Type::Body, t.c.text_primary);
        }
        sub(ui, t, crate::i18n::t("factory", "drawer.hot_files"));
        if task.hot_files.is_empty() {
            para(
                ui,
                crate::i18n::t("factory", "drawer.none"),
                Type::Body,
                t.c.text_dim,
            );
        }
        for f in &task.hot_files {
            meta(ui, f.clone(), t.c.text_primary);
        }
    });
}

fn sub(ui: &mut Ui, t: &ThemeTokens, s: &str) {
    ui.add_space(8.0);
    label(ui, text(s, Type::Micro, t.c.text_muted));
    ui.add_space(2.0);
}

fn history(ui: &mut Ui, t: &ThemeTokens, d: &TaskDetail) {
    ui.add_space(8.0);
    egui::CollapsingHeader::new(text(
        crate::i18n::t("factoryDetail", "records.title"),
        Type::BodyStrong,
        t.c.text_primary,
    ))
    .id_salt(("drawer-history", &d.task.id))
    .default_open(false)
    .show(ui, |ui| {
        sub(ui, t, crate::i18n::t("factory", "drawer.history"));
        super::run_history::show(ui, t, &d.runs, &d.events, &d.task.id);
        sub(ui, t, crate::i18n::t("factory", "drawer.decisions"));
        let decisions: Vec<_> = d
            .story
            .entries
            .iter()
            .filter_map(|e| match e {
                StoryEntry::Decision { seq, summary, .. } => Some((*seq, summary.clone())),
                _ => None,
            })
            .collect();
        if decisions.is_empty() {
            para(
                ui,
                crate::i18n::t("factory", "drawer.no_decisions"),
                Type::Body,
                t.c.text_dim,
            );
        }
        for (seq, s) in decisions {
            let line = seq.map(|n| format!("D{n} {s}")).unwrap_or(s);
            para(ui, line, Type::Body, t.c.text_primary);
        }
    });
}

/// The live run controls: Nudge on the task's working run, and
/// Resume (a fix round) on a settled implement or fix run of an open task.
fn run_controls(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    factory_id: &str,
    d: &crate::backend::factory::TaskDetail,
) {
    use claudette::model::RoleKind;
    let fid = factory_id.to_string();
    if let Some(run) = d.story.right_now.first() {
        if Button::new(crate::i18n::t("factory", "card.action.nudge"))
            .small()
            .show(ui, t)
            .on_hover_text("Steer a short check-in into a silent run.")
            .clicked()
        {
            act(
                s,
                FactoryAction::Run(FactoryCmd::NudgeRun {
                    factory_id: fid.clone(),
                    run_id: run.run_id.clone(),
                }),
            );
        }
        return;
    }
    let resumable = d.task.stage != TaskStage::Done
        && d.runs.first().is_some_and(|r| {
            matches!(r.role_kind, RoleKind::Implement | RoleKind::Fix)
                && !matches!(r.status, RunStatus::Running | RunStatus::NeedsAttention)
        });
    if resumable
        && let Some(run) = d.runs.first()
        && Button::new(crate::i18n::t("factory", "header.resume"))
            .small()
            .icon("play")
            .show(ui, t)
            .on_hover_text("Start a fix round on the last run.")
            .clicked()
    {
        act(
            s,
            FactoryAction::Run(FactoryCmd::ResumeRun {
                factory_id: fid,
                run_id: run.id.clone(),
                note: None,
            }),
        );
    }
}

/// "Start over": the owner's `restart_task`, with a reason.
fn restart(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, fid: &str, task: &FactoryTask) {
    if matches!(task.stage, TaskStage::Done)
        || (task.stage == TaskStage::Backlog && task.workspace_id.is_none())
    {
        return;
    }
    ui.add_space(16.0);
    let (open, mut reason) = s
        .factory
        .drawer
        .as_ref()
        .map(|d| (d.restart_open, d.restart_reason.clone()))
        .unwrap_or_default();
    if !open {
        if Button::ghost("Start this task over…")
            .small()
            .icon("reset")
            .show(ui, t)
            .clicked()
            && let Some(d) = &mut s.factory.drawer
        {
            d.restart_open = true;
        }
        return;
    }
    let w = ui.available_width();
    para(
        ui,
        "The task goes back to the backlog. Its workspace is detached and kept with its branch.",
        Type::Caption,
        t.c.text_muted,
    );
    ui.add_space(4.0);
    text_area(
        ui,
        t,
        &mut reason,
        "Why start it over?",
        Id::unique("drawer-restart"),
        2,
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
            if let Some(d) = &mut s.factory.drawer {
                d.restart_open = false;
                d.restart_reason.clear();
            }
            return;
        }
        if Button::new("Restart task")
            .small()
            .variant(crate::ui::primitives::ButtonVariant::Destructive)
            .enabled(!reason.trim().is_empty())
            .show(ui, t)
            .clicked()
        {
            act(
                s,
                FactoryAction::Run(FactoryCmd::RestartTask {
                    factory_id: fid.to_string(),
                    task_id: task.id.clone(),
                    reason: reason.trim().to_string(),
                }),
            );
        }
        if let Some(d) = &mut s.factory.drawer
            && d.restart_open
        {
            d.restart_reason = reason;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drawer_stop_takes_every_active_run_of_the_task() {
        let run = |id: &str, task: &str, status: &str| -> RunSummary {
            serde_json::from_value(serde_json::json!({
                "id": id, "task_id": task, "role": "implement", "role_kind": "implement",
                "backend_id": null, "model": null, "status": status, "workspace_id": null,
                "chat_session_id": null, "age_seconds": 0, "deadline_at": null,
                "overdue": false,
            }))
            .unwrap()
        };
        let runs = [
            run("a", "t", "running"),
            run("b", "t", "queued"),
            run("c", "t", "needs_attention"),
            run("d", "t", "completed"),
            run("e", "other", "running"),
        ];
        assert_eq!(active_run_ids(&runs, "t"), ["a", "b", "c"]);
    }

    #[test]
    fn a_round_counts_its_reviewers_and_what_is_still_open() {
        let entry: StoryEntry = serde_json::from_value(serde_json::json!({
            "kind": "review_round", "round": 1, "run_ids": ["a", "b", "merge"],
            "tally": { "reviewers": 2, "reported": 2, "blocking": 3, "open_blocking": 1,
                       "verdict": "changes_requested" },
            "finished_at": "2026-12-21T12:39:00Z", "at": "2026-12-21T12:39:00Z",
        }))
        .unwrap();
        let (_, line, _) = story_line(&entry);
        assert!(line.contains("2 reviewers"), "{line}");
        assert!(line.contains("1 blocking"), "{line}");
    }

    #[test]
    fn the_wheel_over_the_drawer_reaches_the_drawer() {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        let themes = crate::theme::ThemeRegistry::load();
        let tokens = themes.get(crate::theme::DEFAULT_DARK);
        let appearance = crate::theme::Appearance::default();
        let db = std::path::PathBuf::new();
        let cx = Cx {
            t: &tokens,
            chrome: crate::ui::panel_header::Chrome {
                mac_overlay: false,
                left_sidebar_open: true,
                zoom: 1.0,
            },
            themes: &themes,
            appearance: &appearance,
            db_path: &db,
            version: "test",
        };
        let mut s = AppState::default();
        s.factory.drawer = Some(crate::factory_state::Drawer {
            factory_id: "f".into(),
            task_id: "t".into(),
            detail: Default::default(),
            change_note: String::new(),
            changes_open: false,
            restart_reason: String::new(),
            restart_open: false,
            editing: None,
        });
        let body = Rect::from_min_size(egui::pos2(0., 0.), vec2(900., 600.));
        for _ in 0..3 {
            let input = egui::RawInput {
                screen_rect: Some(body),
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| show(ui, &mut s, &cx, body));
            out.textures_delta.clear();
        }
        let layer = ctx.layer_id_at(egui::pos2(700., 400.));
        assert_eq!(layer.map(|l| l.id), Some(Id::unique("factory-task-drawer")));
    }
}
