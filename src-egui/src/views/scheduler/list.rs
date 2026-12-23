//! The List view: Loops,
//! Schedules and Recent activity. A row shows its status pill, title,
//! backend and model pin, actions, schedule, target and countdown; expanding
//! it shows the prompt, reason and recent runs.

use egui::{Frame, Margin, Rect, Sense, Stroke, Ui, pos2, vec2};

use claudette::scheduling::{ScheduledTaskKind, ScheduledTaskRun};

use crate::backend::scheduler::TaskView;
use crate::scheduler_state::SchedAction;
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::icons;
use crate::ui::primitives::{label, radius, text_font, truncated};

use super::list_widgets::{icon_btn, link_btn, pill, status_colors};
use super::model::{
    TaskStatus, can_edit, can_resume, cycle_progress, format_ago, format_countdown, parse_ms,
    task_title,
};
use super::{Page, fmt, icon, tr, trf};

const META: f32 = 11.0;

pub fn show(ui: &mut Ui, page: &Page, out: &mut Vec<SchedAction>) {
    let t = page.t;
    let has_any = !page.snap.tasks.is_empty();
    // `.section` has a 20px top margin; the calendar views start at 16.
    ui.add_space(4.0);
    section(ui, t, "repeat", tr("loops_heading"), page.d.loops.len());
    if page.d.loops.is_empty() {
        empty(
            ui,
            t,
            if has_any {
                tr("filtered_empty")
            } else {
                tr("loops_empty")
            },
        );
    } else {
        rows(ui, page, &page.d.loops, out);
    }
    ui.add_space(20.0);
    section(
        ui,
        t,
        "schedule",
        tr("schedules_heading"),
        page.d.schedules.len(),
    );
    if page.d.schedules.is_empty() {
        empty(
            ui,
            t,
            if has_any {
                tr("filtered_empty")
            } else {
                tr("schedules_empty")
            },
        );
    } else {
        rows(ui, page, &page.d.schedules, out);
    }
    ui.add_space(20.0);
    let runs = &page.snap.recent_runs;
    section(ui, t, "history", tr("activity_heading"), runs.len());
    if runs.is_empty() {
        empty(ui, t, tr("activity_empty"));
        return;
    }
    ui.add_space(6.0);
    for run in runs {
        let task = page.snap.tasks.iter().find(|v| v.task.id == run.task_id);
        let title = task.map_or(tr("deleted_task"), |v| task_title(&v.task));
        run_item(ui, page, run, task, Some(title), out);
    }
}

/// `.sectionHeader`: icon, title, count at the right, over a divider.
fn section(ui: &mut Ui, t: &ThemeTokens, glyph: &str, title: &str, count: usize) {
    let w = ui.available_width();
    let (r, _) = ui.allocate_exact_size(vec2(w, 29.0), Sense::hover());
    let p = ui.painter();
    icons::paint(
        p,
        Rect::from_min_size(pos2(r.left(), r.top() + 2.0), vec2(14.0, 14.0)),
        glyph,
        t.c.text_primary,
    );
    p.text(
        pos2(r.left() + 22.0, r.top() + 9.0),
        egui::Align2::LEFT_CENTER,
        title,
        sans(Type::BodyStrong.size(), Weight::SemiBold),
        t.c.text_primary,
    );
    p.text(
        pos2(r.right(), r.top() + 9.0),
        egui::Align2::RIGHT_CENTER,
        count.to_string(),
        sans(Type::BodyStrong.size(), Weight::Medium),
        t.c.text_faint,
    );
    p.hline(r.x_range(), r.bottom() - 0.5, Stroke::new(1.0, t.c.divider));
}

fn empty(ui: &mut Ui, t: &ThemeTokens, s: &str) {
    ui.add_space(10.0);
    ui.add(
        egui::Label::new(text_font(
            s,
            sans(Type::Caption.size(), Weight::Regular),
            t.c.text_faint,
        ))
        .wrap(),
    );
}

fn rows(ui: &mut Ui, page: &Page, idx: &[usize], out: &mut Vec<SchedAction>) {
    for &i in idx {
        ui.add_space(if i == idx[0] { 8.0 } else { 6.0 });
        row(ui, page, i, out);
    }
}

fn sep(ui: &mut Ui, t: &ThemeTokens, s: &str) {
    label(
        ui,
        text_font(s, sans(META, Weight::Regular), t.c.text_faint),
    );
}

fn row(ui: &mut Ui, page: &Page, i: usize, out: &mut Vec<SchedAction>) {
    let t = page.t;
    let v: &TaskView = &page.snap.tasks[i];
    let task = &v.task;
    let st = page.d.status[i];
    let busy = page.busy == Some(task.id.as_str());
    let expanded = page.expanded.contains(&task.id);
    let (edge, ..) = status_colors(t, st);
    let w = ui.available_width();
    let inner = Frame::NONE
        .fill(t.c.hover_bg_subtle)
        .stroke(Stroke::new(1.0, t.c.divider))
        .corner_radius(radius(6.0))
        .inner_margin(Margin {
            left: 10,
            right: 12,
            top: 8,
            bottom: 10,
        })
        .show(ui, |ui| {
            ui.set_width(w - 24.0);
            if matches!(st, TaskStatus::Paused | TaskStatus::Done) {
                ui.multiply_opacity(0.7);
            }
            ui.spacing_mut().item_spacing = vec2(8.0, 4.0);
            head(ui, page, i, busy, expanded, out);
            // The two lines under the head are text high, not control high.
            ui.spacing_mut().interact_size.y = 16.0;
            meta_line(ui, page, v, out);
            timing_line(ui, page, v, out);
            if matches!(st, TaskStatus::Failing | TaskStatus::Disabled)
                && let Some(err) = &task.last_error
            {
                row_error(ui, t, err);
            }
            if expanded {
                detail(ui, page, v, out);
            }
        });
    // `border-left: 3px` in the status colour.
    let r = inner.response.rect;
    ui.painter().rect_filled(
        Rect::from_min_max(r.min, pos2(r.left() + 3.0, r.bottom())),
        egui::CornerRadius {
            nw: 6,
            sw: 6,
            ne: 0,
            se: 0,
        },
        edge,
    );
}

fn head(
    ui: &mut Ui,
    page: &Page,
    i: usize,
    busy: bool,
    expanded: bool,
    out: &mut Vec<SchedAction>,
) {
    let t = page.t;
    let v = &page.snap.tasks[i];
    let task = &v.task;
    let st = page.d.status[i];
    let badge = page.labels.backend_model(task);
    let count = 2 + usize::from(can_edit(v)) + usize::from(task.enabled || can_resume(task));
    let actions_w = count as f32 * 30. - 4.;
    let mut stacked = false;
    ui.horizontal(|ui| {
        let (er, er_resp) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::click());
        let hov = er_resp.hovered();
        if hov {
            ui.painter().rect_filled(er, radius(4.0), t.c.hover_bg);
        }
        icons::paint(
            ui.painter(),
            Rect::from_center_size(er.center(), vec2(14.0, 14.0)),
            if expanded {
                "chevron-down"
            } else {
                "chevron-right"
            },
            if hov { t.c.text_primary } else { t.c.text_dim },
        );
        let er_resp = er_resp
            .on_hover_text(if expanded {
                tr("collapse")
            } else {
                tr("expand")
            })
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if er_resp.clicked() {
            out.push(SchedAction::ToggleExpanded(task.id.clone()));
        }
        pill(ui, t, st, &page.status_label(i), task.last_error.as_deref());

        // Actions sit at the right; the title takes what's left.
        let room = ui.available_width();
        let badge = badge
            .as_ref()
            .map(|b| truncated(ui, b, mono(10., Weight::Regular), t.c.text_muted, 206.));
        let badge_w = badge.as_ref().map_or(0., |g| g.size().x + 22.);
        let remaining = room - actions_w - badge_w - 8.;
        stacked = remaining < 110.;
        let title_w = if stacked { room } else { remaining };
        let g = truncated(
            ui,
            task_title(task),
            sans(Type::Body.size(), Weight::Regular),
            t.c.text_primary,
            title_w,
        );
        let (tr_rect, tr_resp) = ui.allocate_exact_size(vec2(title_w, 18.0), Sense::hover());
        ui.painter().galley(
            pos2(tr_rect.left(), tr_rect.center().y - g.size().y / 2.0),
            g,
            t.c.text_primary,
        );
        tr_resp.on_hover_text(&task.prompt);
        if !stacked {
            controls(ui, t, v, badge, busy, out);
        }
    });
    if stacked {
        ui.horizontal(|ui| {
            let max_badge = (ui.available_width() - actions_w - 22.).max(1.);
            let badge = badge
                .as_ref()
                .map(|b| truncated(ui, b, mono(10., Weight::Regular), t.c.text_muted, max_badge));
            controls(ui, t, v, badge, busy, out);
        });
    }
}

fn controls(
    ui: &mut Ui,
    t: &ThemeTokens,
    v: &TaskView,
    badge: Option<std::sync::Arc<egui::Galley>>,
    busy: bool,
    out: &mut Vec<SchedAction>,
) {
    let task = &v.task;
    if let Some(bg) = badge {
        let (br, br_resp) = ui.allocate_exact_size(vec2(bg.size().x + 14.0, 16.0), Sense::hover());
        ui.painter().rect_filled(br, radius(4.0), t.c.hover_bg);
        ui.painter().galley(
            pos2(br.left() + 7.0, br.center().y - bg.size().y / 2.0),
            bg.clone(),
            t.c.text_muted,
        );
        if bg.elided {
            br_resp.on_hover_text(bg.text());
        } else {
            br_resp.on_hover_text(tr("backend_badge_title"));
        }
    }
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        if icon_btn(ui, t, "delete", tr("delete"), true, !busy).clicked() {
            out.push(SchedAction::AskDelete(task.id.clone()));
        }
        if task.enabled {
            if icon_btn(ui, t, "pause", tr("pause"), false, !busy).clicked() {
                out.push(SchedAction::Pause(task.id.clone()));
            }
        } else if can_resume(task) && icon_btn(ui, t, "reset", tr("resume"), false, !busy).clicked()
        {
            out.push(SchedAction::Resume(task.id.clone()));
        }
        if can_edit(v) && icon_btn(ui, t, "edit", tr("edit"), false, !busy).clicked() {
            out.push(SchedAction::EditTask(task.id.clone()));
        }
        if icon_btn(ui, t, "play", tr("run_now"), false, !busy).clicked() {
            out.push(SchedAction::RunNow(task.id.clone()));
        }
    });
}

fn meta_line(ui: &mut Ui, page: &Page, v: &TaskView, out: &mut Vec<SchedAction>) {
    let t = page.t;
    let task = &v.task;
    let wakeup = task.kind == ScheduledTaskKind::Wakeup;
    let schedule = if wakeup {
        task.fire_at
            .as_deref()
            .and_then(parse_ms)
            .map_or_else(|| tr("fire_at_unknown").to_string(), fmt::date_time_medium)
    } else {
        v.human_schedule
            .clone()
            .or_else(|| task.cron_expr.clone())
            .unwrap_or_else(|| tr("schedule_unknown").to_string())
    };
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 2.0);
        ui.add_space(26.0);
        label(
            ui,
            text_font(&schedule, sans(META, Weight::Regular), t.c.text_primary),
        );
        if !wakeup && let Some(cron) = task.cron_expr.as_deref().filter(|c| *c != schedule) {
            let g = ui.painter().layout_no_wrap(
                cron.to_string(),
                mono(10.0, Weight::Regular),
                t.c.text_muted,
            );
            let (r, _) = ui.allocate_exact_size(vec2(g.size().x + 10.0, 15.0), Sense::hover());
            ui.painter().rect_filled(r, radius(4.0), t.c.hover_bg);
            ui.painter().galley(
                pos2(r.left() + 5.0, r.center().y - g.size().y / 2.0),
                g,
                t.c.text_muted,
            );
        }
        if !wakeup && !task.recurring {
            label(
                ui,
                text_font(
                    tr("mode_one_shot"),
                    sans(META, Weight::Regular),
                    t.c.text_muted,
                ),
            );
        }
        sep(ui, t, "·");
        label(
            ui,
            text_font(
                page.labels.workspace(task),
                sans(META, Weight::Regular),
                t.c.text_muted,
            ),
        );
        sep(ui, t, "›");
        let target = page.labels.target(task);
        let reuse = !(task.create_new_workspace || task.create_new_session);
        match (reuse, &task.chat_session_id, &task.workspace_id) {
            (true, Some(cs), Some(ws)) => {
                if link_btn(ui, t, &target, None)
                    .on_hover_text(tr("open_session"))
                    .clicked()
                {
                    out.push(SchedAction::OpenSession {
                        workspace_id: ws.clone(),
                        session_id: cs.clone(),
                    });
                }
            }
            _ => {
                label(
                    ui,
                    egui::RichText::new(target)
                        .font(sans(META, Weight::Regular))
                        .color(t.c.text_muted)
                        .italics(),
                );
            }
        }
    });
}

fn timing_line(ui: &mut Ui, page: &Page, v: &TaskView, out: &mut Vec<SchedAction>) {
    let t = page.t;
    let task = &v.task;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 2.0);
        ui.add_space(26.0);
        if let Some(p) = cycle_progress(task, page.now) {
            let (r, _) = ui.allocate_exact_size(vec2(96.0, 4.0), Sense::hover());
            ui.painter().rect_filled(r, radius(2.0), t.c.hover_bg);
            ui.painter().rect_filled(
                Rect::from_min_size(r.min, vec2(r.width() * p, r.height())),
                radius(2.0),
                t.c.accent_primary,
            );
        }
        let next = match task.next_fire_at.as_deref() {
            Some(n) => trf(
                "next_in",
                &[("time", &format_countdown(parse_ms(n), page.now))],
            ),
            None => tr("not_scheduled").to_string(),
        };
        label(
            ui,
            text_font(next, sans(META, Weight::Regular), t.c.text_muted),
        );
        if let Some(run) = &v.last_run {
            sep(ui, t, "·");
            if run.error.is_some() {
                icon(ui, "warning", 12.0, t.c.accent_warning);
            }
            let ago = format_ago(parse_ms(&run.fired_at), page.now);
            label(
                ui,
                text_font(
                    trf("last_run_ago", &[("time", &ago)]),
                    sans(META, Weight::Regular),
                    t.c.text_muted,
                ),
            );
            let ws = run.workspace_id.as_ref().or(task.workspace_id.as_ref());
            if let (Some(cs), Some(ws)) = (&run.chat_session_id, ws)
                && link_btn(ui, t, tr("open_last_run"), Some("arrow-up-right"))
                    .on_hover_text(tr("open_last_run"))
                    .clicked()
            {
                out.push(SchedAction::OpenSession {
                    workspace_id: ws.clone(),
                    session_id: cs.clone(),
                });
            }
        } else if let Some(fired) = task.last_fired_at.as_deref() {
            sep(ui, t, "·");
            let ago = format_ago(parse_ms(fired), page.now);
            label(
                ui,
                text_font(
                    trf("last_run_ago", &[("time", &ago)]),
                    sans(META, Weight::Regular),
                    t.c.text_muted,
                ),
            );
        }
    });
}

fn row_error(ui: &mut Ui, t: &ThemeTokens, err: &str) {
    ui.horizontal(|ui| {
        ui.add_space(26.0);
        Frame::NONE
            .fill(t.c.accent_warning_bg)
            .corner_radius(radius(4.0))
            .inner_margin(Margin::symmetric(8, 6))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    icon(ui, "warning", 14.0, t.c.accent_warning);
                    ui.add(
                        egui::Label::new(text_font(
                            err,
                            sans(META, Weight::Regular),
                            t.c.accent_warning,
                        ))
                        .wrap(),
                    );
                });
            });
    });
}

fn detail_label(ui: &mut Ui, t: &ThemeTokens, s: &str) {
    ui.add_space(8.0);
    label(
        ui,
        text_font(
            s,
            sans(Type::Caption.size(), Weight::Medium),
            t.c.text_muted,
        ),
    );
}

fn detail(ui: &mut Ui, page: &Page, v: &TaskView, out: &mut Vec<SchedAction>) {
    let t = page.t;
    let task = &v.task;
    ui.horizontal(|ui| {
        ui.add_space(20.0);
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing = vec2(0.0, 4.0);
            ui.add_space(2.0);
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
            ui.painter()
                .hline(r.x_range(), r.center().y, Stroke::new(1.0, t.c.divider));
            ui.add_space(4.0);
            label(
                ui,
                text_font(
                    tr("prompt_label"),
                    sans(Type::Caption.size(), Weight::Medium),
                    t.c.text_muted,
                ),
            );
            Frame::NONE
                .fill(t.c.hover_bg)
                .corner_radius(radius(4.0))
                .inner_margin(Margin::same(8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    egui::ScrollArea::vertical()
                        .id_salt(("sched-prompt", &task.id))
                        .max_height(224.0)
                        .show(ui, |ui| {
                            ui.add(
                                egui::Label::new(text_font(
                                    &task.prompt,
                                    mono(META, Weight::Regular),
                                    t.c.text_primary,
                                ))
                                .wrap(),
                            );
                        });
                });
            if let Some(reason) = &task.reason {
                detail_label(ui, t, tr("reason_label"));
                ui.add(
                    egui::Label::new(text_font(
                        reason,
                        sans(Type::Caption.size(), Weight::Regular),
                        t.c.text_muted,
                    ))
                    .wrap(),
                );
            }
            detail_label(ui, t, tr("history_heading"));
            match page.history.get(&task.id) {
                None => {
                    label(
                        ui,
                        text_font(
                            tr("loading"),
                            sans(Type::Caption.size(), Weight::Regular),
                            t.c.text_muted,
                        ),
                    );
                }
                Some(runs) if runs.is_empty() => {
                    label(
                        ui,
                        text_font(
                            tr("history_empty"),
                            sans(Type::Caption.size(), Weight::Regular),
                            t.c.text_muted,
                        ),
                    );
                }
                Some(runs) => {
                    for run in runs {
                        run_item(ui, page, run, Some(v), None, out);
                    }
                }
            }
        });
    });
}

/// `RunItem`: result dot, "5m ago", manual mark, title (activity feed),
/// the session link, and the error.
fn run_item(
    ui: &mut Ui,
    page: &Page,
    run: &ScheduledTaskRun,
    task: Option<&TaskView>,
    title: Option<&str>,
    out: &mut Vec<SchedAction>,
) {
    let t = page.t;
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 23.0), Sense::hover());
    // The list's 2px gap (the page stacks with none).
    ui.add_space(2.0);
    if resp.hovered() {
        ui.painter()
            .rect_filled(rect, radius(4.0), t.c.hover_bg_subtle);
    }
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect.shrink2(vec2(4.0, 0.0)))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    let ui = &mut child;
    ui.set_clip_rect(rect.intersect(ui.clip_rect()));
    ui.spacing_mut().item_spacing.x = 8.0;
    let (dr, dot) = ui.allocate_exact_size(vec2(6.0, 6.0), Sense::hover());
    let status = tr(if run.error.is_some() {
        "run_failed"
    } else {
        "run_ok"
    });
    dot.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, status));
    ui.painter().circle_filled(
        dr.center(),
        3.0,
        if run.error.is_some() {
            t.c.accent_warning
        } else {
            t.c.accent_success
        },
    );
    let at = parse_ms(&run.fired_at);
    let ago = trf("ago", &[("time", &format_ago(at, page.now))]);
    let g = ui
        .painter()
        .layout_no_wrap(ago, mono(META, Weight::Regular), t.c.text_dim);
    let (tr_rect, tr_resp) =
        ui.allocate_exact_size(vec2(g.size().x.max(56.0), 16.0), Sense::hover());
    ui.painter().galley(
        pos2(tr_rect.left(), tr_rect.center().y - g.size().y / 2.0),
        g,
        t.c.text_dim,
    );
    if let Some(at) = at {
        tr_resp.on_hover_text(fmt::date_time_medium(at));
    }
    if run.source == "manual" {
        icon(ui, "approve", 12.0, t.c.text_dim).on_hover_text(tr("run_source_manual"));
    }
    if let Some(title) = title {
        let gt = truncated(
            ui,
            title,
            sans(META, Weight::Regular),
            t.c.text_primary,
            (w * 0.4).max(40.0),
        );
        let (r, _) = ui.allocate_exact_size(gt.size(), Sense::hover());
        ui.painter().galley(r.min, gt, t.c.text_primary);
    }
    let ws = run
        .workspace_id
        .clone()
        .or_else(|| task.and_then(|v| v.task.workspace_id.clone()));
    if let (Some(cs), Some(ws)) = (&run.chat_session_id, ws) {
        let name = page.labels.session(cs);
        let text = match task.filter(|v| v.task.create_new_workspace) {
            Some(_) if run.workspace_id.is_some() => {
                format!("{} › {name}", page.labels.workspace_name(&ws))
            }
            _ => name,
        };
        if link_btn(ui, t, &text, None)
            .on_hover_text(tr("open_session"))
            .clicked()
        {
            out.push(SchedAction::OpenSession {
                workspace_id: ws,
                session_id: cs.clone(),
            });
        }
    }
    if let Some(err) = &run.error {
        let room = ui.available_width();
        let ge = truncated(
            ui,
            err,
            sans(META, Weight::Regular),
            t.c.accent_warning,
            room,
        );
        let (r, er) = ui.allocate_exact_size(ge.size(), Sense::hover());
        ui.painter().galley(r.min, ge, t.c.accent_warning);
        er.on_hover_text(err);
    }
}
