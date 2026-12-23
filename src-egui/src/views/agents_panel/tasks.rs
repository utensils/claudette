//! Checklists in the Agents tab: the current list, other
//! sessions still working, history runs, and the pill that returns to the
//! active task after the user scrolled away.
use super::pane;
use crate::i18n::{t as tr, tf};
use crate::state::AppState;
use crate::tasks::{List, Run, Status, Workspace};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, sans};
use crate::ui::icons;
use crate::ui::primitives::{label, radius, text, text_font, truncated};
use egui::{Id, Rect, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};

/// `.sectionHeader`: a caption, its count at the right.
pub(super) fn heading(
    ui: &mut Ui,
    t: &ThemeTokens,
    title: &str,
    meta: &str,
    live: bool,
    spoken: &str,
) {
    let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 28.6), Sense::hover());
    resp.widget_info(|| {
        let name = format!("{spoken}, {meta}");
        egui::WidgetInfo::labeled(egui::Role::Label, true, name)
    });
    // `.section { gap: 2px }`.
    ui.add_space(2.);
    let p = ui.painter();
    let font = sans(12., Weight::SemiBold);
    let m = p.layout_no_wrap(meta.into(), Type::Caption.font(), t.c.text_dim);
    let right = r.right() - 8. - m.size().x;
    p.galley(pos2(right, r.center().y - m.size().y / 2.), m, t.c.text_dim);
    let room = right - r.left() - 14. - if live { 14. } else { 0. };
    let g = truncated(ui, title, font, t.c.text_dim, room.max(8.));
    let end = r.left() + 8. + g.size().x;
    let cut = g.text() != title;
    ui.painter().galley(
        pos2(r.left() + 8., r.center().y - g.size().y / 2.),
        g,
        t.c.text_dim,
    );
    if live {
        let c = pos2(end + 10., r.center().y);
        let accent = t.c.accent_dim;
        ui.painter()
            .circle_filled(c, 6., t.c.accent_primary.gamma_multiply(0.25));
        ui.painter().circle_filled(c, 4., accent);
    }
    if cut {
        resp.on_hover_text(title);
    }
}

fn mark(t: &ThemeTokens, s: Status) -> (&'static str, &'static str, egui::Color32) {
    match s {
        Status::Pending => ("○", "tasks_status_pending", t.c.text_dim),
        Status::InProgress => ("◐", "tasks_status_in_progress", t.c.accent_dim),
        Status::Completed => ("●", "tasks_status_completed", t.c.diff_added_text),
        Status::Blocked => ("◌", "tasks_status_blocked", t.c.tool_task),
        Status::Cancelled => ("✕", "tasks_status_cancelled", t.c.text_dim),
    }
}

/// The status shapes, drawn so every font shows the same five.
fn glyph(ui: &Ui, c: egui::Pos2, s: Status, color: egui::Color32) {
    let p = ui.painter();
    let ring = Stroke::new(1.2, color);
    match s {
        Status::Completed => {
            p.circle_filled(c, 4.8, color);
        }
        Status::Cancelled => {
            for d in [vec2(3., 3.), vec2(3., -3.)] {
                p.line_segment([c - d, c + d], ring);
            }
        }
        Status::Blocked => {
            let points = (0..=24)
                .map(|i| c + Vec2::angled(i as f32 * std::f32::consts::TAU / 24.) * 4.)
                .collect::<Vec<_>>();
            p.extend(egui::Shape::dashed_line(&points, ring, 1.6, 1.6));
        }
        Status::Pending | Status::InProgress => {
            p.circle_stroke(c, 4., ring);
            if s == Status::InProgress {
                let half = p.with_clip_rect(
                    Rect::from_min_max(c - vec2(5., 5.), c + vec2(0., 5.)).intersect(p.clip_rect()),
                );
                half.circle_filled(c, 4., color);
            }
        }
    }
}

/// One row per task; returns the rect of row `active`.
pub(super) fn rows(
    ui: &mut Ui,
    t: &ThemeTokens,
    list: &List,
    active: Option<usize>,
) -> Option<Rect> {
    let mut found = None;
    for (i, task) in list.tasks.iter().enumerate() {
        if i > 0 {
            ui.add_space(2.);
        }
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 28.), Sense::hover());
        if active == Some(i) {
            found = Some(r);
        }
        if !ui.is_rect_visible(r) {
            continue;
        }
        if resp.hovered() {
            ui.painter().rect_filled(r, radius(6.), t.c.hover_bg);
        }
        let (_, state, color) = mark(t, task.status);
        glyph(ui, pos2(r.left() + 15., r.center().y), task.status, color);
        let struck = matches!(task.status, Status::Completed | Status::Cancelled);
        let mut right = r.right() - 8.;
        if let Some(high) = task.high {
            let (word, color) = if high {
                ("!", t.c.diff_removed_text)
            } else {
                (tr("common", "tasks_priority_low"), t.c.text_dim)
            };
            let font = sans(10., Weight::SemiBold);
            let g = ui.painter().layout_no_wrap(word.into(), font, color);
            right -= g.size().x + 4.;
            ui.painter()
                .galley(pos2(right, r.center().y - g.size().y / 2.), g, color);
            right -= 12.;
        }
        let fallback;
        let what = if task.text.is_empty() {
            fallback = tf("common", "tasks_task_n", &[("id", &task.id)]);
            &fallback
        } else {
            &task.text
        };
        let color = if struck { t.c.text_dim } else { t.c.text_muted };
        let x = r.left() + 30.;
        let g = truncated(ui, what, Type::Body.font(), color, (right - x).max(8.));
        let w = g.size().x;
        ui.painter()
            .galley(pos2(x, r.center().y - g.size().y / 2.), g, color);
        if struck {
            ui.painter()
                .hline(x..=x + w, r.center().y + 0.5, Stroke::new(1., t.c.text_dim));
        }
        let state = tr("common", state);
        resp.widget_info(|| {
            egui::WidgetInfo::labeled(egui::Role::Label, true, format!("{state}: {what}"))
        });
        resp.on_hover_text(what);
    }
    found
}

fn note(ui: &mut Ui, t: &ThemeTokens, list: &List) {
    if let Some(note) = &list.note {
        egui::Frame::NONE
            .inner_margin(egui::Margin {
                left: 8,
                right: 8,
                top: 4,
                bottom: 6,
            })
            .show(ui, |ui| {
                let rich = text(note, Type::Caption, t.c.text_muted);
                ui.add(egui::Label::new(rich).wrap());
            });
    }
}

fn tally(list: &List) -> String {
    format!("{}/{}", list.done(), list.tasks.len())
}

/// The checklist in progress, kept scrolled to its active row until the user
/// scrolls the tab.
pub(super) fn current(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, list: &List) {
    let Some(active) = list.active() else {
        s.tasks.scroll = Default::default();
        return;
    };
    heading(
        ui,
        t,
        tr("common", "tasks_current"),
        &tally(list),
        false,
        tr("common", "tasks_current_aria"),
    );
    note(ui, t, list);
    let row = rows(ui, t, list, Some(active));
    ui.add_space(10.);
    let scroll = &mut s.tasks.scroll;
    let id = &list.tasks[active].id;
    let moved = scroll.task.as_ref() != Some(id);
    scroll.task = Some(id.clone());
    let clip = ui.clip_rect();
    // Only a wheel or drag over the list is the user taking over.
    if ui.rect_contains_pointer(clip) && ui.input(|i| i.smooth_scroll_delta.y != 0.) {
        scroll.away = true;
    }
    if let Some(row) = row {
        if std::mem::take(&mut scroll.jump) || (moved && !scroll.away) {
            scroll.away = false;
            ui.scroll_to_rect(row, None);
        }
        scroll.hidden = row.bottom() <= clip.top() || row.top() >= clip.bottom();
    }
}

/// "Jump to current", over the bottom of the list.
pub(in crate::views) fn pill(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, list: Rect) {
    let scroll = &mut s.tasks.scroll;
    if scroll.task.is_none() || !scroll.away || !scroll.hidden {
        return;
    }
    let word = tr("common", "tasks_jump");
    let g = ui
        .painter()
        .layout_no_wrap(word.into(), sans(12., Weight::Medium), t.c.text_primary);
    let size = vec2(g.size().x + 48., 30.);
    let r = Rect::from_center_size(pos2(list.center().x, list.bottom() - 27.), size);
    let resp = ui
        .interact(r, Id::unique("tasks-jump"), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    resp.widget_info(|| {
        let name = tr("common", "tasks_jump_aria");
        egui::WidgetInfo::labeled(egui::Role::Button, true, name)
    });
    let p = ui.painter();
    p.add(t.shadow_md.to_egui().as_shape(r, radius(15.)));
    let (fill, edge) = if resp.hovered() {
        (t.c.hover_bg, t.c.text_dim)
    } else {
        (t.c.chat_input_bg, t.c.divider)
    };
    p.rect_filled(r, radius(15.), t.c.chat_input_bg);
    p.rect(
        r,
        radius(15.),
        fill,
        Stroke::new(1., edge),
        StrokeKind::Inside,
    );
    let icon = Rect::from_center_size(pos2(r.left() + 21., r.center().y), Vec2::splat(14.));
    icons::paint(p, icon, "chevron-down", t.c.text_primary);
    p.galley(
        pos2(r.left() + 34., r.center().y - g.size().y / 2.),
        g,
        t.c.text_primary,
    );
    if resp.clicked() {
        scroll.jump = true;
        ui.ctx().request_repaint();
    }
}

/// Teammate sessions still at work.
pub(super) fn lanes(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, ws: &str, all: &Workspace) {
    for lane in &all.lanes {
        let list = &lane.tracked.current;
        let name = &lane.session.name;
        let spoken = tf("common", "tasks_sibling_aria", &[("name", name)]);
        heading(ui, t, name, &tally(list), true, &spoken);
        rows(ui, t, list, None);
        for run in &lane.tracked.agents {
            let meta = if run.list.tasks.is_empty() {
                String::new()
            } else {
                tally(&run.list)
            };
            let title = run.title();
            heading(ui, t, &title, &meta, false, &title);
            if let Some(agent) = &run.agent {
                pane::status(ui, t, &agent.status);
                pane::details(ui, s, t, ws, agent, true);
            }
            rows(ui, t, &run.list, None);
        }
        ui.add_space(10.);
    }
}

/// Finished runs, by session.
pub(super) fn history(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, ws: &str, all: &Workspace) {
    if all.history.is_empty() {
        return;
    }
    let count: usize = all.history.iter().map(|(_, runs)| runs.len()).sum();
    heading(
        ui,
        t,
        tr("common", "tasks_history"),
        &count.to_string(),
        false,
        tr("common", "tasks_history_aria"),
    );
    for (session, runs) in &all.history {
        ui.horizontal(|ui| {
            ui.add_space(8.);
            ui.set_height(27.);
            ui.spacing_mut().item_spacing.x = 6.;
            let archived = session.status == claudette::model::SessionStatus::Archived;
            let badge = tr("common", "tasks_archived");
            let room = ui.available_width() - if archived { 70. } else { 8. };
            let name = text_font(&session.name, sans(13., Weight::SemiBold), t.c.text_muted);
            ui.scope(|ui| {
                ui.set_max_width(room);
                ui.add(egui::Label::new(name).truncate());
            });
            if archived {
                label(ui, text(badge, Type::Caption, t.c.text_dim));
            }
        });
        for run in runs {
            ui.add_space(2.);
            self::run(ui, s, t, ws, &session.id, run);
        }
        ui.add_space(4.);
    }
}

fn run(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, ws: &str, session: &str, run: &Run) {
    let key = format!("{session}:{}", run.id);
    let open = s.tasks.open.contains(&key);
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.1), Sense::hover());
    let resp = ui
        .interact(r, ui.scope_id().with(("task-run", &key)), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    if resp.hovered() {
        ui.painter().rect_filled(r, radius(6.), t.c.hover_bg);
    }
    if resp.has_focus() {
        crate::ui::primitives::paint_focus_ring(ui.painter(), r, 6., t);
    }
    let y = r.center().y;
    icons::paint(
        ui.painter(),
        Rect::from_center_size(pos2(r.left() + 15., y), Vec2::splat(14.)),
        if open {
            "chevron-down"
        } else {
            "chevron-right"
        },
        t.c.text_dim,
    );
    let mut right = r.right() - 8.;
    if run.agent.is_none() || !run.list.tasks.is_empty() {
        let g = ui
            .painter()
            .layout_no_wrap(tally(&run.list), Type::Caption.font(), t.c.text_dim);
        right -= g.size().x;
        ui.painter()
            .galley(pos2(right, y - g.size().y / 2.), g, t.c.text_dim);
        right -= 6.;
    }
    if let Some(agent) = &run.agent {
        right = pane::status_at(ui, t, &agent.status, pos2(right, y)) - 6.;
    }
    let title = run.title();
    let x = r.left() + 28.;
    let g = truncated(
        ui,
        &title,
        Type::Body.font(),
        t.c.text_muted,
        (right - x).max(8.),
    );
    ui.painter()
        .galley(pos2(x, y - g.size().y / 2.), g, t.c.text_muted);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, open, &title));
    if resp
        .on_hover_text(run.tip.as_ref().unwrap_or(&title))
        .clicked()
    {
        if open {
            s.tasks.open.remove(&key);
        } else {
            s.tasks.open.insert(key);
        }
    }
    if open {
        egui::Frame::NONE
            .inner_margin(egui::Margin {
                left: 18,
                ..Default::default()
            })
            .show(ui, |ui| {
                if let Some(agent) = &run.agent {
                    pane::details(ui, s, t, ws, agent, true);
                }
                note(ui, t, &run.list);
                rows(ui, t, &run.list, None);
            });
    }
}
