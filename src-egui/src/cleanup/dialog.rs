//! A wide modal with a scrollable body. Keep Cancel and
//! Delete visible even when a large font leaves room for only one row.
use super::{AppState, Outcome, Row, State, tf, tr};
use crate::theme::{
    ThemeTokens,
    fonts::{Type, Weight, mono, sans},
};
use crate::ui::{
    icons, modal,
    primitives::{radius, text, truncated},
};
use crate::views::settings::sections::workspace::storage_model::format_bytes;
use egui::{Frame, Id, Margin, Rect, Sense, Stroke, Ui, Vec2, pos2, vec2};
use std::sync::atomic::Ordering;

const FILTERS: [(i64, &str); 6] = [
    (0, "bulk_cleanup_filter_all"),
    (30, "bulk_cleanup_filter_30"),
    (60, "bulk_cleanup_filter_60"),
    (90, "bulk_cleanup_filter_90"),
    (180, "bulk_cleanup_filter_180"),
    (365, "bulk_cleanup_filter_365"),
];

fn age(row: &Row, now: i64) -> String {
    let Some(created) = row.created else {
        return "—".into();
    };
    let days = now.saturating_sub(created).max(0) / 86_400;
    let (key, count) = match days {
        0 => return tr("bulk_cleanup_age_today").into(),
        1..=29 => ("bulk_cleanup_age_days", days),
        30..=364 => ("bulk_cleanup_age_months", days / 30),
        _ => ("bulk_cleanup_age_years", days / 365),
    };
    tf("modals", key, &[("count", &count)])
}

fn filters(ui: &mut Ui, t: &ThemeTokens, m: &mut State) {
    ui.add_enabled_ui(m.run.is_none(), |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(12., 4.);
            // Centred on the 30px filter group beside it.
            let older = ui.painter().layout_no_wrap(
                tr("bulk_cleanup_older_than").into(),
                sans(12., Weight::Regular),
                t.c.text_muted,
            );
            let (r, _) = ui.allocate_exact_size(vec2(older.size().x, 30.), Sense::hover());
            let y = r.center().y - older.size().y / 2.;
            ui.painter()
                .galley(egui::pos2(r.left(), y), older, t.c.text_muted);
            let available = ui.max_rect().width();
            let wrap = ui.available_width() < 395.;
            if wrap {
                ui.end_row();
            }
            Frame::NONE
                .fill(t.c.chat_input_bg)
                .stroke(Stroke::new(1., t.c.divider))
                .corner_radius(6.)
                .inner_margin(2)
                .show(ui, |ui| {
                    ui.set_max_width((available - 6.).max(1.));
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::splat(4.);
                        for (days, key) in FILTERS {
                            let active = days == m.days;
                            let c = if active {
                                t.c.text_primary
                            } else {
                                t.c.text_muted
                            };
                            let label = tr(key);
                            let g = ui.painter().layout_no_wrap(
                                label.into(),
                                sans(12., Weight::Regular),
                                c,
                            );
                            let (r, resp) =
                                ui.allocate_exact_size(vec2(g.size().x + 20., 27.), Sense::click());
                            if active || resp.hovered() {
                                ui.painter().rect_filled(
                                    r,
                                    4.,
                                    if active {
                                        t.c.selected_bg
                                    } else {
                                        t.c.hover_bg
                                    },
                                );
                            }
                            ui.painter().galley(r.center() - g.size() * 0.5, g, c);
                            if resp
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                m.days = days;
                            }
                        }
                    });
                });
        });
    });
}

fn checkbox(ui: &Ui, t: &ThemeTokens, rect: Rect, checked: bool) {
    let (bg, fg) = if checked && !t.dark {
        (t.c.text_primary, t.c.app_bg)
    } else if checked {
        (t.c.hover_bg, t.c.text_primary)
    } else {
        (t.c.chat_input_bg, t.c.text_muted)
    };
    let border = if checked { bg } else { t.c.text_faint };
    ui.painter().rect(
        rect,
        3.,
        bg,
        Stroke::new(1., border),
        egui::StrokeKind::Inside,
    );
    if checked {
        icons::paint(ui.painter(), rect.shrink(1.), "check", fg);
    }
}

fn counter(ui: &mut Ui, t: &ThemeTokens, m: &mut State) {
    let rows: Vec<_> = m.rows.iter().filter(|r| m.visible(r)).collect();
    let total = rows.len();
    if let Some(run) = &m.run {
        let deleted = run
            .progress
            .values()
            .filter(|o| matches!(o, Outcome::Deleted))
            .count();
        let failed = run
            .progress
            .values()
            .filter(|o| matches!(o, Outcome::Failed(_)))
            .count();
        let line = tf(
            "modals",
            "bulk_cleanup_live_counter",
            &[
                ("deleted", &deleted),
                ("total", &total),
                ("failed", &failed),
            ],
        );
        ui.label(text(line, Type::Caption, t.c.text_muted));
        return;
    }
    let eligible: Vec<_> = rows.into_iter().filter(|r| m.eligible(r)).collect();
    let ids = m.selection();
    let selected = ids.len();
    let all = selected > 0 && selected == eligible.len();
    let mut line = tf(
        "modals",
        "bulk_cleanup_counter",
        &[("selected", &selected), ("total", &total)],
    );
    if selected > 0 {
        let size = m
            .estimate
            .filter(|_| m.requested == ids)
            .unwrap_or_else(|| {
                ids.iter()
                    .filter_map(|id| m.sizes.as_ref()?.get(id))
                    .fold(0u64, |a, &b| a.saturating_add(b))
            });
        line.push_str(" · ");
        line.push_str(&tf(
            "modals",
            "bulk_cleanup_selected_size",
            &[("size", &format_bytes(size))],
        ));
    }
    let g = ui
        .painter()
        .layout_no_wrap(line, sans(12., Weight::Regular), t.c.text_muted);
    let label = tr("bulk_cleanup_select_all");
    let label_g =
        ui.painter()
            .layout_no_wrap(label.into(), sans(13., Weight::Regular), t.c.text_primary);
    let label_width = label_g.size().x + 21.;
    let stacked = label_width + g.size().x + 20. > ui.available_width();
    let (rect, _) = ui.allocate_exact_size(
        vec2(ui.available_width(), if stacked { 42. } else { 20. }),
        Sense::hover(),
    );
    let area = Rect::from_min_size(rect.min + vec2(4., 0.), vec2(label_width, 20.));
    checkbox(
        ui,
        t,
        Rect::from_center_size(area.left_center() + vec2(6.5, 0.), Vec2::splat(13.)),
        all,
    );
    ui.painter().galley(
        pos2(area.left() + 21., area.center().y - label_g.size().y / 2.),
        label_g,
        t.c.text_primary,
    );
    let toggle = !eligible.is_empty()
        && ui
            .interact(area, ui.scope_id().with("all"), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked();
    let x = if stacked {
        rect.left() + 4.
    } else {
        rect.right() - 4. - g.size().x
    };
    ui.painter().galley(
        pos2(x, rect.bottom() - 10. - g.size().y / 2.),
        g,
        t.c.text_muted,
    );
    if toggle {
        m.errors.clear();
        m.selected = if all {
            Default::default()
        } else {
            eligible.iter().map(|r| r.id.clone()).collect()
        };
    }
}

fn draw_row(ui: &mut Ui, t: &ThemeTokens, m: &State, row: &Row) -> bool {
    let width = ui.available_width();
    let narrow = width < 430.;
    let enabled = m.run.is_none() && m.eligible(row);
    let (rect, resp) = ui.allocate_exact_size(
        vec2(width, if narrow { 56. } else { 38. }),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let p = ui.painter();
    p.rect(
        rect,
        radius(6.),
        if resp.hovered() && enabled {
            t.c.hover_bg
        } else {
            t.c.hover_bg_subtle
        },
        Stroke::new(1., t.c.divider),
        egui::StrokeKind::Inside,
    );
    let y = rect.top() + 19.;
    let bx = Rect::from_center_size(pos2(rect.left() + 20., y), Vec2::splat(14.));
    let mut note = m
        .errors
        .get(&row.id)
        .map(|e| (e.as_str(), t.c.status_stopped));
    let mut status = None;
    if let Some(run) = &m.run {
        let (key, icon, c) = match run.progress.get(&row.id) {
            Some(Outcome::Deleted) => (
                "bulk_cleanup_row_deleted",
                Some("check"),
                t.c.accent_success,
            ),
            Some(Outcome::Failed(e)) => {
                note = Some((e, t.c.status_stopped));
                ("bulk_cleanup_row_failed", Some("close"), t.c.status_stopped)
            }
            Some(Outcome::Cancelled) => {
                ("bulk_cleanup_row_cancelled", Some("remove"), t.c.text_muted)
            }
            None => ("bulk_cleanup_row_pending", None, t.c.text_muted),
        };
        status = Some(tr(key));
        if let Some(icon) = icon {
            icons::paint(p, bx, icon, c);
        } else {
            egui::Spinner::new().color(c).paint_at(ui, bx);
        }
    } else {
        checkbox(
            ui,
            t,
            bx.shrink(0.5),
            enabled && m.selected.contains(&row.id),
        );
        if !enabled && m.sizes.is_some() {
            note = Some((tr("bulk_cleanup_pending_archive"), t.c.text_faint));
        }
    }
    let right = age(row, m.now);
    let color = t.c.text_faint;
    let right_edge = rect.right() - 12.;
    let right_label = p.layout_no_wrap(right, sans(11., Weight::Regular), color);
    let right_width = right_label.size().x.max(60.);
    p.galley(
        pos2(
            right_edge - right_label.size().x,
            y - right_label.size().y * 0.5,
        ),
        right_label,
        color,
    );
    let size = m
        .sizes
        .as_ref()
        .and_then(|s| s.get(&row.id))
        .copied()
        .map(format_bytes)
        .unwrap_or_else(|| "—".into());
    let size_g = p.layout_no_wrap(size, sans(11., Weight::Regular), t.c.text_dim);
    let size_x = right_edge - right_width - 12.;
    let end = size_x - size_g.size().x.max(if narrow { 24. } else { 56. }) - 12.;
    p.galley(
        pos2(size_x - size_g.size().x, y - size_g.size().y * 0.5),
        size_g,
        t.c.text_dim,
    );
    let x = bx.right() + 12.;
    let branch = truncated(
        ui,
        &row.branch,
        mono(11., Weight::Regular),
        t.c.text_dim,
        if narrow {
            right_edge - x - 16.
        } else {
            (end - x) * 0.45
        },
    );
    let branch_x = if narrow {
        x + 16.
    } else {
        end - branch.size().x
    };
    let branch_y = if narrow { y + 20. } else { y };
    icons::paint(
        p,
        Rect::from_center_size(pos2(branch_x - 10., branch_y), Vec2::splat(12.)),
        "branch",
        t.c.text_dim,
    );
    let name = truncated(
        ui,
        &row.name,
        sans(13., Weight::Medium),
        t.c.text_primary,
        if narrow { end - x } else { branch_x - x - 28. },
    );
    let cut = name.elided || branch.elided;
    p.galley(
        pos2(branch_x, branch_y - branch.size().y * 0.5),
        branch,
        t.c.text_dim,
    );
    p.galley(pos2(x, y - name.size().y * 0.5), name, t.c.text_primary);
    if let Some((message, c)) = note {
        ui.add(egui::Label::new(text(message, Type::Caption, c)).wrap());
    }
    let resp = if let Some(label) = status {
        resp.on_hover_text(label)
    } else if cut {
        resp.on_hover_text(format!("{}\n{}", row.name, row.branch))
    } else {
        resp
    };
    enabled
        && resp
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
}

fn body(ui: &mut Ui, t: &ThemeTokens, m: &mut State, s: &AppState) {
    ui.spacing_mut().item_spacing.y = 0.;
    Frame::NONE
        .fill(t.c.chat_system_bg)
        .corner_radius(6.)
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.add(
                egui::Label::new(
                    egui::RichText::new(tr("bulk_cleanup_warning"))
                        .font(sans(12., Weight::Regular))
                        .line_height(Some(18.6))
                        .color(t.c.text_muted),
                )
                .wrap(),
            );
        });
    ui.add_space(12.);
    filters(ui, t, m);
    ui.add_space(12.);
    counter(ui, t, m);
    ui.add_space(8.);
    let mut last = None;
    let mut toggle = None;
    for row in m.rows.iter().filter(|row| m.visible(row)) {
        if m.repo.is_none()
            && last != Some(&row.repo)
            && let Some(repo) = s.repo(&row.repo)
        {
            ui.add_space(8.);
            ui.add(
                egui::Label::new(
                    egui::RichText::new(repo.name.to_uppercase())
                        .font(sans(11., Weight::SemiBold))
                        .line_height(Some(17.))
                        .color(t.c.text_muted),
                )
                .truncate(),
            );
            ui.add_space(4.);
        }
        last = Some(&row.repo);
        if draw_row(ui, t, m, row) {
            toggle = Some(row.id.clone());
        }
        ui.add_space(4.);
    }
    if let Some(id) = toggle {
        m.errors.clear();
        if !m.selected.remove(&id) {
            m.selected.insert(id);
        }
    }
    if last.is_none() {
        ui.add_space(24.);
        ui.vertical_centered(|ui| {
            ui.label(text(
                tr("bulk_cleanup_no_eligible"),
                Type::Body,
                t.c.text_muted,
            ));
        });
        ui.add_space(24.);
    }
}

pub fn show(ctx: &egui::Context, t: &ThemeTokens, s: &mut AppState) {
    let Some(mut m) = s.cleanup.take() else {
        return;
    };
    m.refresh(s);
    let title = match &m.repo {
        Some(id) => tf(
            "modals",
            "bulk_cleanup_title",
            &[(
                "repo",
                &s.repo(id)
                    .map(|r| r.name.as_str())
                    .unwrap_or(tr("bulk_cleanup_title_fallback_repo")),
            )],
        ),
        None => tr("bulk_cleanup_title_all").into(),
    };
    let (width, height) = modal::bounds(ctx, 640.);
    let width = (width - 42.).max(160.);
    let mut cancel = false;
    let mut start = false;
    let id = Id::unique("archive-cleanup");
    let response = crate::ui::modal::new(id)
        .area(crate::ui::modal::area(id).default_size(vec2(width + 42., height)))
        .backdrop_color(t.c.overlay_bg_heavy)
        .frame(modal::frame(t))
        .show(ctx, |ui| {
            ui.set_width(width);
            // Measure against the window cap even on the first frame or
            // after a shorter filter result. The previous dialog height
            // would otherwise move the footer on successive repaints.
            ui.set_max_height(height - 38.);
            ui.spacing_mut().item_spacing = vec2(8., 16.);
            let title_size = if ui
                .painter()
                .layout_no_wrap(title.clone(), sans(16., Weight::SemiBold), t.c.text_primary)
                .size()
                .x
                > width
            {
                14.
            } else {
                16.
            };
            let heading = ui.add(
                egui::Label::new(
                    egui::RichText::new(&title)
                        .font(sans(title_size, Weight::SemiBold))
                        .line_height(Some(22.))
                        .color(t.c.text_primary),
                )
                .truncate(),
            );
            if heading.rect.width() >= width - 1. {
                heading.on_hover_text(title);
            }
            let busy = m.run.is_some();
            // A run shows only the selected rows. Keep the footer stationary
            // while the list shrinks and the action changes to "Deleting…".
            let max_body = (height - 120.).max(40.);
            let fixed = if busy {
                m.body_height.min(max_body)
            } else {
                0.
            };
            let content = egui::ScrollArea::vertical()
                .id_salt(("cleanup-body", m.scan_token))
                .max_height(if fixed > 0. { fixed } else { max_body })
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.set_min_height(fixed);
                    body(ui, t, &mut m, s);
                });
            if !busy {
                // inner_rect is the viewport before auto-shrink.
                m.body_height = content.inner_rect.height().min(content.content_size.y);
            }
            let count = m.selection().len();
            let stopping = m
                .run
                .as_ref()
                .is_some_and(|r| r.cancel.load(Ordering::Relaxed));
            let label = tf("modals", "bulk_cleanup_confirm", &[("count", &count)]);
            let button_width = ui
                .painter()
                .layout_no_wrap(label.clone(), sans(13., Weight::Regular), t.c.text_primary)
                .size()
                .x
                + 34.;
            let button_width = button_width.min((width - 96.).max(32.));
            let delete = if busy {
                tr("bulk_cleanup_deleting")
            } else {
                &label
            };
            let back = if stopping {
                tr("bulk_cleanup_cancelling")
            } else {
                crate::i18n::t("common", "cancel")
            };
            crate::ui::modal::actions(ui, |ui| {
                ui.spacing_mut().item_spacing = Vec2::splat(8.);
                cancel = modal::button(ui, t, back, false, !stopping).clicked();
                start = ui
                    .add_enabled_ui(!busy && count > 0, |ui| {
                        modal::action_button(ui, t, delete, button_width, true)
                    })
                    .inner
                    .clicked();
            });
        });
    if response.should_close() {
        m.cancel();
        return;
    }
    if cancel {
        m.cancel();
        if m.run.is_none() {
            return;
        }
    } else if start {
        m.start(s);
    }
    s.cleanup = Some(m);
}
