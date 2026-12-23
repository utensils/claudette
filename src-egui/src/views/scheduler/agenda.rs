//! "Up next": what needs attention, then the next
//! fires by day, repeating loops once at the top, and paused tasks at the
//! foot. Also the `FireCard` a chip, band, lane or agenda row opens.

use egui::{
    Align2, Area, Frame, Id, Key, Margin, Order, Pos2, Rect, Sense, Stroke, Ui, pos2, vec2,
};

use claudette::scheduling::ScheduledTaskKind;

use crate::scheduler_state::SchedAction;
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::icons;
use crate::ui::primitives::{Button, label, radius, text_font, truncated};

use super::model::{
    AgendaRow, CARD_W, DAY_MS, TaskStatus, agenda_key, can_edit, can_resume, format_ago,
    format_countdown, is_loop, local_date, needs_attention, parse_ms, task_title,
};
use super::{Page, fmt, icon, link, running_glyph, tr, trf};

/// What a card is about.
#[derive(Debug, Clone, Copy)]
pub enum CardAt {
    /// A loop as a whole (a band): its next fire.
    Loop,
    /// One fire; `Some(ok)` when it already happened.
    Fire(i64, Option<bool>),
    /// A day-view lane: its next fire that day, if any.
    Day(Option<i64>),
}

pub fn show(ui: &mut Ui, page: &Page, w: f32, out: &mut Vec<SchedAction>) {
    let t = page.t;
    Frame::NONE
        .fill(t.c.sidebar_bg)
        .stroke(Stroke::new(1.0, t.c.sidebar_border))
        .corner_radius(radius(t.radii.md))
        .inner_margin(Margin {
            left: 0,
            right: 0,
            top: 12,
            bottom: 8,
        })
        .show(ui, |ui| {
            ui.set_width(w - 2.0);
            ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
            if !page.d.attention.is_empty() {
                attention(ui, page, out);
            }
            let (hr, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
            ui.painter().text(
                pos2(hr.left() + 16.0, hr.center().y - 2.0),
                Align2::LEFT_CENTER,
                tr("agenda_heading"),
                sans(Type::Body.size(), Weight::SemiBold),
                t.c.text_primary,
            );
            ui.painter().text(
                pos2(hr.right() - 16.0, hr.center().y - 2.0),
                Align2::RIGHT_CENTER,
                trf("agenda_range", &[("count", &page.d.days.len())]),
                sans(Type::Micro.size(), Weight::Regular),
                t.c.text_dim,
            );
            let a = &page.d.agenda;
            if a.repeating.is_empty() && a.groups.is_empty() {
                let (r, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::hover());
                ui.painter().text(
                    pos2(r.left() + 16.0, r.center().y),
                    Align2::LEFT_CENTER,
                    tr("agenda_empty"),
                    sans(Type::Caption.size(), Weight::Regular),
                    t.c.text_dim,
                );
            }
            if !a.repeating.is_empty() {
                day_label(ui, t, tr("agenda_repeating"));
                for r in &a.repeating {
                    row(ui, page, r, true, out);
                }
            }
            let today = local_date(page.minute_now);
            for (day, rows) in &a.groups {
                let name = if *day == today {
                    tr("today_badge").to_string()
                } else {
                    fmt::day(*day)
                };
                day_label(ui, t, &name);
                for r in rows {
                    row(ui, page, r, false, out);
                }
            }
            for &i in &page.d.paused {
                paused_foot(ui, page, i, out);
            }
        });
}

fn day_label(ui: &mut Ui, t: &ThemeTokens, s: &str) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
    ui.painter().text(
        pos2(r.left() + 16.0, r.bottom() - 4.0),
        Align2::LEFT_BOTTOM,
        s,
        sans(Type::Caption.size(), Weight::Medium),
        t.c.text_muted,
    );
}

fn row(ui: &mut Ui, page: &Page, r: &AgendaRow, repeating: bool, out: &mut Vec<SchedAction>) {
    let t = page.t;
    let v = &page.snap.tasks[r.task];
    let task = &v.task;
    let key = agenda_key(page.view, &task.id, r.at, repeating);
    let selected = page.selected == Some(&key);
    let running = page.d.status[r.task] == TaskStatus::Running;
    let w = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 44.0), Sense::click());
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if !ui.is_rect_visible(rect) {
        return;
    }
    let p = ui.painter();
    if selected {
        p.rect_filled(rect, 0.0, t.c.hover_bg);
        p.rect_filled(
            Rect::from_min_size(rect.min, vec2(2.0, rect.height())),
            0.0,
            t.c.text_primary,
        );
    } else if resp.hovered() {
        p.rect_filled(rect, 0.0, t.c.hover_bg_subtle);
    }
    let x0 = rect.left() + 16.0;
    let top = rect.top() + 5.0;
    let time_c = if running {
        t.c.accent_text
    } else {
        t.c.text_muted
    };
    p.text(
        pos2(x0, top + 10.0),
        Align2::LEFT_CENTER,
        fmt::time(r.at),
        mono(Type::Caption.size(), Weight::Regular),
        time_c,
    );
    let ir = Rect::from_min_size(pos2(x0 + 64.0 + 8.0, top + 3.0), vec2(14.0, 14.0));
    if running {
        crate::ui::agent_status::paint(
            ui,
            ir.translate(vec2(1.5, 1.5)),
            t,
            crate::ui::agent_status::AgentState::Running,
            crate::ui::agent_status::GlyphSize::X1,
            true,
        );
    } else {
        let g = if is_loop(task) { "repeat" } else { "schedule" };
        icons::paint(ui.painter(), ir, g, t.c.text_dim);
    }
    let soon = r.at - page.minute_now < DAY_MS;
    let when = if soon {
        format_countdown(Some(r.at), page.minute_now)
    } else {
        String::new()
    };
    let wg = ui.painter().layout_no_wrap(
        when,
        mono(Type::Micro.size(), Weight::Regular),
        t.c.text_dim,
    );
    let wx = rect.right() - 16.0 - wg.size().x;
    let tx = ir.right() + 2.0 + 8.0;
    let tw = (wx - 8.0 - tx).max(20.0);
    let sub = if repeating {
        if r.more > 0 {
            trf("agenda_more", &[("count", &r.more)])
        } else {
            v.human_schedule
                .clone()
                .or_else(|| task.cron_expr.clone())
                .unwrap_or_default()
        }
    } else {
        format!(
            "{} · {}",
            page.labels.workspace(task),
            page.labels.target(task)
        )
    };
    // Both lines sit in their CSS line boxes (20px and 16px).
    let name = truncated(
        ui,
        task_title(task),
        sans(Type::Body.size(), Weight::Medium),
        t.c.text_primary,
        tw,
    );
    let subg = truncated(
        ui,
        &sub,
        sans(Type::Caption.size(), Weight::Regular),
        t.c.text_muted,
        tw,
    );
    let p = ui.painter();
    p.galley(
        pos2(tx, top + 10.0 - name.size().y / 2.0),
        name,
        t.c.text_primary,
    );
    p.galley(
        pos2(tx, top + 28.0 - subg.size().y / 2.0),
        subg,
        t.c.text_muted,
    );
    p.galley(pos2(wx, top + 10.0 - wg.size().y / 2.0), wg, t.c.text_dim);
    if resp.clicked() {
        out.push(SchedAction::Select((!selected).then_some(key)));
    }
}

fn attention(ui: &mut Ui, page: &Page, out: &mut Vec<SchedAction>) {
    let t = page.t;
    ui.horizontal(|ui| {
        ui.add_space(12.0);
        Frame::NONE
            .fill(t.c.accent_warning_bg)
            .stroke(Stroke::new(1.0, t.c.accent_warning_border))
            .corner_radius(radius(t.radii.sm))
            .inner_margin(Margin::symmetric(12, 10))
            .show(ui, |ui| {
                ui.set_width(ui.available_width() - 14.0);
                // The card sits in a horizontal row, so stack its contents.
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing = vec2(8.0, 0.0);
                    ui.horizontal(|ui| {
                        icon(ui, "warning", 14.0, t.c.accent_warning);
                        label(
                            ui,
                            text_font(
                                tr("attention_heading"),
                                sans(Type::Caption.size(), Weight::SemiBold),
                                t.c.accent_warning,
                            ),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            label(
                                ui,
                                text_font(
                                    page.d.attention.len().to_string(),
                                    mono(Type::Caption.size(), Weight::Regular),
                                    t.c.accent_warning,
                                ),
                            );
                        });
                    });
                    for &i in &page.d.attention {
                        let v = &page.snap.tasks[i];
                        let task = &v.task;
                        ui.add_space(8.0);
                        let w = ui.available_width();
                        let name = truncated(
                            ui,
                            task_title(task),
                            sans(Type::Body.size(), Weight::Medium),
                            t.c.text_primary,
                            w,
                        );
                        let (r, _) = ui.allocate_exact_size(vec2(w, 20.0), Sense::hover());
                        let at = pos2(r.left(), r.center().y - name.size().y / 2.0);
                        ui.painter().galley(at, name, t.c.text_primary);
                        let mut sub = page.status_label(i);
                        if let Some(e) = &task.last_error {
                            sub.push_str(" · ");
                            sub.push_str(e);
                        }
                        let sg = truncated(
                            ui,
                            &sub,
                            sans(Type::Caption.size(), Weight::Regular),
                            t.c.text_muted,
                            w,
                        );
                        let (r, sresp) = ui.allocate_exact_size(vec2(w, 16.0), Sense::hover());
                        ui.painter().galley(r.min, sg, t.c.text_muted);
                        if let Some(e) = &task.last_error {
                            sresp.on_hover_text(e);
                        }
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 12.0;
                            if Button::new(tr("run_now"))
                                .small()
                                .icon("play")
                                .enabled(page.busy != Some(task.id.as_str()))
                                .show(ui, t)
                                .clicked()
                            {
                                out.push(SchedAction::RunNow(task.id.clone()));
                            }
                            if !task.enabled
                                && link(ui, t, tr("resume"), Type::Caption.size()).clicked()
                            {
                                out.push(SchedAction::Resume(task.id.clone()));
                            }
                            if let Some(run) = &v.last_run
                                && let Some(cs) = &run.chat_session_id
                                && let Some(ws) =
                                    run.workspace_id.as_ref().or(task.workspace_id.as_ref())
                                && link(ui, t, tr("open_session"), Type::Caption.size()).clicked()
                            {
                                out.push(SchedAction::OpenSession {
                                    workspace_id: ws.clone(),
                                    session_id: cs.clone(),
                                });
                            }
                        });
                    }
                });
            });
    });
    ui.add_space(12.0);
}

fn paused_foot(ui: &mut Ui, page: &Page, i: usize, out: &mut Vec<SchedAction>) {
    let t = page.t;
    let task = &page.snap.tasks[i].task;
    ui.add_space(8.0);
    let w = ui.available_width();
    let (r, _) = ui.allocate_exact_size(vec2(w, 1.0), Sense::hover());
    ui.painter().hline(
        r.x_range(),
        r.center().y,
        Stroke::new(1.0, t.c.sidebar_border),
    );
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.add_space(16.0);
        icon(ui, "pause", 14.0, t.c.text_muted);
        let resume_w = ui
            .painter()
            .layout_no_wrap(
                tr("resume").to_string(),
                sans(Type::Caption.size(), Weight::Regular),
                t.c.text_muted,
            )
            .size()
            .x;
        let tw = (ui.available_width() - resume_w - 16.0 - 8.0).max(20.0);
        let g = truncated(
            ui,
            &trf("agenda_paused", &[("title", &task_title(task))]),
            sans(Type::Caption.size(), Weight::Regular),
            t.c.text_muted,
            tw,
        );
        let (r, _) = ui.allocate_exact_size(vec2(tw, g.size().y), Sense::hover());
        ui.painter().galley(r.min, g, t.c.text_muted);
        if page.busy != Some(task.id.as_str())
            && link(ui, t, tr("resume"), Type::Caption.size()).clicked()
        {
            out.push(SchedAction::Resume(task.id.clone()));
        }
    });
    ui.add_space(4.0);
}

// ------------------------------------------------------------- FireCard

fn fact(ui: &mut Ui, t: &ThemeTokens, dt: &str, dd: impl FnOnce(&mut Ui)) {
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        let (r, _) = ui.allocate_exact_size(vec2(72.0, 18.0), Sense::hover());
        ui.painter().text(
            pos2(r.left(), r.center().y),
            Align2::LEFT_CENTER,
            dt,
            sans(Type::Caption.size(), Weight::Regular),
            t.c.text_dim,
        );
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 2.0);
            dd(ui)
        });
    });
}

fn cap(ui: &mut Ui, s: impl Into<String>, color: egui::Color32) {
    label(
        ui,
        text_font(s, sans(Type::Caption.size(), Weight::Regular), color),
    );
}

fn cap_mono(ui: &mut Ui, s: impl Into<String>, color: egui::Color32) {
    label(
        ui,
        text_font(s, mono(Type::Caption.size(), Weight::Regular), color),
    );
}

/// A task's details and actions, opened from a chip, band, lane or agenda
/// row. Escape and the close button close it.
pub fn fire_card(
    ctx: &egui::Context,
    page: &Page,
    pos: Pos2,
    i: usize,
    at: CardAt,
    out: &mut Vec<SchedAction>,
) {
    let t = page.t;
    let v = &page.snap.tasks[i];
    let task = &v.task;
    let status = page.d.status[i];
    let busy = page.busy == Some(task.id.as_str());
    if ctx.input(|inp| inp.key_pressed(Key::Escape)) {
        out.push(SchedAction::Select(None));
    }
    let (when, result) = match at {
        CardAt::Loop => (task.next_fire_at.as_deref().and_then(parse_ms), None),
        CardAt::Fire(ms, r) => (Some(ms), r),
        CardAt::Day(ms) => (
            ms.or_else(|| task.next_fire_at.as_deref().and_then(parse_ms)),
            None,
        ),
    };
    Area::new(Id::unique(("sched-card", &task.id)))
        .order(Order::Foreground)
        .fixed_pos(pos)
        .constrain_to(ctx.content_rect().shrink(12.))
        .show(ctx, |ui| {
            Frame::NONE
                .fill(t.c.surface_overlay)
                .stroke(Stroke::new(1.0, t.c.border_subtle))
                .corner_radius(radius(t.radii.md))
                .shadow(t.shadow_md.to_egui())
                .inner_margin(Margin::symmetric(14, 12))
                .show(ui, |ui| {
                    ui.set_width(CARD_W - 30.0);
                    ui.spacing_mut().item_spacing = vec2(8.0, 4.0);
                    ui.horizontal(|ui| {
                        if status == TaskStatus::Running {
                            running_glyph(ui, t);
                        } else {
                            icon(
                                ui,
                                if is_loop(task) { "repeat" } else { "schedule" },
                                14.0,
                                t.c.text_muted,
                            );
                        }
                        let words = page.status_label(i);
                        let warn = needs_attention(status);
                        let pg = ui.painter().layout_no_wrap(
                            words,
                            sans(Type::Micro.size(), Weight::Medium),
                            if warn {
                                t.c.accent_warning
                            } else {
                                t.c.text_muted
                            },
                        );
                        let title_w =
                            (ui.available_width() - pg.size().x - 12.0 - 8.0 - 30.0 - 8.0)
                                .max(30.0);
                        let tg = truncated(
                            ui,
                            task_title(task),
                            sans(Type::Body.size(), Weight::SemiBold),
                            t.c.text_primary,
                            title_w,
                        );
                        let (tr_rect, _) =
                            ui.allocate_exact_size(vec2(title_w, 18.0), Sense::hover());
                        ui.painter().galley(
                            pos2(tr_rect.left(), tr_rect.center().y - tg.size().y / 2.0),
                            tg,
                            t.c.text_primary,
                        );
                        let (pr, _) =
                            ui.allocate_exact_size(vec2(pg.size().x + 12.0, 18.0), Sense::hover());
                        ui.painter().rect_filled(
                            pr,
                            radius(t.radii.xs),
                            if warn {
                                t.c.accent_warning_bg
                            } else {
                                t.c.hover_bg
                            },
                        );
                        let pc = if warn {
                            t.c.accent_warning
                        } else {
                            t.c.text_muted
                        };
                        ui.painter().galley(
                            pos2(pr.left() + 6.0, pr.center().y - pg.size().y / 2.0),
                            pg,
                            pc,
                        );
                        if Button::ghost("")
                            .small()
                            .icon("close")
                            .show(ui, t)
                            .on_hover_text(tr("card_close"))
                            .clicked()
                        {
                            out.push(SchedAction::Select(None));
                        }
                    });
                    if task.name.is_some() {
                        ui.add_space(4.0);
                        let mut job = egui::text::LayoutJob::simple(
                            task.prompt.clone(),
                            sans(Type::Caption.size(), Weight::Regular),
                            t.c.text_muted,
                            ui.available_width(),
                        );
                        job.wrap.max_rows = 3;
                        job.wrap.overflow_character = Some('…');
                        let g = ui.fonts_mut(|f| f.layout_job(job));
                        let (r, _) = ui.allocate_exact_size(g.size(), Sense::hover());
                        ui.painter().galley(r.min, g, t.c.text_muted);
                        ui.add_space(6.0);
                    } else {
                        ui.add_space(6.0);
                    }
                    if let Some(when) = when {
                        let dt = if result.is_some() {
                            tr("card_fired")
                        } else {
                            tr("card_fires")
                        };
                        fact(ui, t, dt, |ui| {
                            match result {
                                Some(true) => {
                                    icon(ui, "check", 12.0, t.c.accent_success);
                                }
                                Some(false) => {
                                    icon(ui, "close", 12.0, t.c.status_stopped);
                                }
                                None => {}
                            }
                            cap(ui, fmt::day_time(when), t.c.text_primary);
                            if result.is_none() && when > page.now {
                                cap_mono(
                                    ui,
                                    trf(
                                        "in_time",
                                        &[("time", &format_countdown(Some(when), page.now))],
                                    ),
                                    t.c.text_dim,
                                );
                            }
                        });
                    }
                    fact(ui, t, tr("card_schedule"), |ui| {
                        if task.kind == ScheduledTaskKind::Cron {
                            if let Some(h) = v.human_schedule.as_deref()
                                && Some(h) != task.cron_expr.as_deref()
                            {
                                cap(ui, h, t.c.text_primary);
                            }
                            cap_mono(ui, task.cron_expr.clone().unwrap_or_default(), t.c.text_dim);
                        } else {
                            cap(ui, tr("mode_one_shot"), t.c.text_primary);
                        }
                    });
                    fact(ui, t, tr("card_runs_in"), |ui| {
                        cap(
                            ui,
                            format!(
                                "{} · {}",
                                page.labels.workspace(task),
                                page.labels.target(task)
                            ),
                            t.c.text_primary,
                        );
                    });
                    if let Some(b) = page.labels.backend_model(task) {
                        fact(ui, t, tr("card_backend"), |ui| {
                            cap_mono(ui, b, t.c.text_primary)
                        });
                    }
                    fact(ui, t, tr("card_last_run"), |ui| match &v.last_run {
                        Some(run) => {
                            if run.error.is_some() {
                                icon(ui, "close", 12.0, t.c.status_stopped);
                            } else {
                                icon(ui, "check", 12.0, t.c.accent_success);
                            }
                            let ago = format_ago(parse_ms(&run.fired_at), page.now);
                            cap(ui, trf("ago", &[("time", &ago)]), t.c.text_primary);
                            let ws = run.workspace_id.as_ref().or(task.workspace_id.as_ref());
                            if let (Some(cs), Some(ws)) = (&run.chat_session_id, ws)
                                && link(ui, t, tr("open_session"), Type::Caption.size()).clicked()
                            {
                                out.push(SchedAction::OpenSession {
                                    workspace_id: ws.clone(),
                                    session_id: cs.clone(),
                                });
                            }
                        }
                        None => cap(ui, tr("history_empty"), t.c.text_dim),
                    });
                    if let Some(err) = v.last_run.as_ref().and_then(|r| r.error.as_deref()) {
                        ui.horizontal(|ui| {
                            ui.add_space(82.0);
                            ui.add(
                                egui::Label::new(text_font(
                                    err,
                                    sans(Type::Caption.size(), Weight::Regular),
                                    t.c.accent_warning,
                                ))
                                .wrap(),
                            );
                        });
                    }
                    ui.add_space(8.0);
                    let (r, _) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
                    ui.painter()
                        .hline(r.x_range(), r.center().y, Stroke::new(1.0, t.c.divider));
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        if Button::new(tr("run_now"))
                            .small()
                            .icon("play")
                            .enabled(!busy)
                            .show(ui, t)
                            .clicked()
                        {
                            out.push(SchedAction::RunNow(v.task.id.clone()));
                        }
                        if can_edit(v)
                            && Button::ghost(tr("edit"))
                                .small()
                                .icon("edit")
                                .enabled(!busy)
                                .show(ui, t)
                                .clicked()
                        {
                            out.push(SchedAction::EditTask(task.id.clone()));
                        }
                        if task.enabled {
                            if Button::ghost(tr("pause"))
                                .small()
                                .icon("pause")
                                .enabled(!busy)
                                .show(ui, t)
                                .clicked()
                            {
                                out.push(SchedAction::Pause(task.id.clone()));
                            }
                        } else if can_resume(task)
                            && Button::ghost(tr("resume"))
                                .small()
                                .enabled(!busy)
                                .show(ui, t)
                                .clicked()
                        {
                            out.push(SchedAction::Resume(task.id.clone()));
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if Button::ghost(tr("delete"))
                                .small()
                                .icon("delete")
                                .enabled(!busy)
                                .show(ui, t)
                                .clicked()
                            {
                                out.push(SchedAction::AskDelete(task.id.clone()));
                            }
                        });
                    });
                });
        });
}
