//! The empty-tabs view shares the dashboard welcome card. The project
//! chip is informational. Only New Session and the listed chats are actions.
use super::super::dashboard::welcome;
use crate::{
    chat_state::launch,
    i18n::{t as tr, tf},
    state::{Action, AppState},
    theme::{
        ThemeTokens,
        fonts::{Weight, mono, sans},
    },
    ui::{
        icons,
        primitives::{Button, ButtonSize, radius, truncated},
    },
    views::settings::sections::agents::repo_icon,
};
use claudette::model::{ChatSession, Repository, Workspace};
use egui::{Frame, Margin, Rect, ScrollArea, Sense, Stroke, Ui, Vec2, pos2, vec2};

fn relative(timestamp: &str) -> String {
    let Some(then) = crate::format::parse_timestamp(timestamp) else {
        return String::new();
    };
    let seconds = (chrono::Utc::now() - then).num_seconds().max(0);
    let (key, count) = match seconds {
        0..60 => return tr("chat", "empty_tabs_just_now").into(),
        60..3600 => ("empty_tabs_minutes_ago", seconds / 60),
        3600..86400 => ("empty_tabs_hours_ago", seconds / 3600),
        86400..604800 => ("empty_tabs_days_ago", seconds / 86400),
        _ => {
            return then
                .with_timezone(&chrono::Local)
                .format("%b %-d")
                .to_string();
        }
    };
    tf("chat", key, &[("count", &count)])
}

pub(super) fn show(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, ws: &Workspace) {
    let title = tf("chat", "empty_tabs_title", &[("name", &ws.name)]);
    let mut resume = None;
    ScrollArea::vertical()
        .id_salt(("empty-chats", &ws.id))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            welcome::card_frame(
                ui,
                t,
                &title,
                tr("chat", "empty_tabs_subtitle"),
                true,
                |ui| {
                    let count = s.recent_sessions.get(&ws.id).map_or(0, Vec::len);
                    if let Some(repo) = s.repo(&ws.repository_id) {
                        project(ui, t, ws, repo, count);
                        ui.add_space(20.);
                    }
                    if Button::primary(tr("chat", "empty_tabs_new_session"))
                        .size(ButtonSize::Lg)
                        .icon("add")
                        .show(ui, t)
                        .clicked()
                    {
                        s.act(Action::NewSession(ws.id.clone()));
                    }
                    if let Some(recent) = s.recent_sessions.get(&ws.id).filter(|v| !v.is_empty()) {
                        welcome::section(ui, t, tr("chat", "empty_tabs_recent_sessions"));
                        for (i, session) in recent.iter().enumerate() {
                            if i > 0 {
                                ui.add_space(2.);
                            }
                            if row(ui, t, session, s.opening_session.is_none()) {
                                resume = Some(session.id.clone());
                            }
                        }
                    }
                    welcome::section(ui, t, tr("chat", "empty_tabs_tips"));
                    welcome::tip_grid(
                        ui,
                        s,
                        t,
                        "chat",
                        &[
                            ("shortcut", "empty_tabs_tip_new_tab", "global.new-tab"),
                            ("close", "empty_tabs_tip_close_tab", "global.close-tab"),
                            ("repository", "empty_tabs_tip_plus", ""),
                            (
                                "clock",
                                "empty_tabs_tip_fuzzy_finder",
                                "global.toggle-fuzzy-finder",
                            ),
                        ],
                    );
                },
            );
        });
    if let Some(cs) = resume {
        launch::open(s, ws.id.clone(), cs);
    }
}

fn project(ui: &mut Ui, t: &ThemeTokens, ws: &Workspace, repo: &Repository, count: usize) {
    let accent = t.c.accent_primary;
    Frame::NONE
        .inner_margin(Margin::symmetric(16, 14))
        .corner_radius(radius(10.))
        .fill(accent.gamma_multiply(0.07))
        .stroke(Stroke::new(1., accent.gamma_multiply(0.22)))
        .show(ui, |ui| {
            let w = ui.available_width().max(1.);
            let icon = repo.icon.as_deref().filter(|v| !v.is_empty() && w > 55.);
            let inset = if icon.is_some() { 22. } else { 0. };
            let name = truncated(
                ui,
                &repo.name.to_uppercase(),
                sans(13., Weight::SemiBold),
                accent,
                (w - inset).max(1.),
            );
            let offset = inset + name.size().x + 8.;
            let stacked = w - offset < 90.;
            let (r, _) =
                ui.allocate_exact_size(vec2(w, if stacked { 39. } else { 20. }), Sense::hover());
            let origin = r.left_top();
            if let Some(icon) = icon {
                repo_icon::paint(
                    ui.painter(),
                    Rect::from_min_size(origin + vec2(0., 3.), Vec2::splat(14.)),
                    icon,
                    accent,
                );
            }
            ui.painter().galley(
                origin + vec2(inset, (20. - name.size().y) / 2.),
                name,
                accent,
            );
            let path = ws.worktree_path.as_deref().unwrap_or(&repo.path);
            let delta = if stacked {
                vec2(0., 19.)
            } else {
                vec2(offset, 0.)
            };
            let path = truncated(
                ui,
                path,
                mono(12., Weight::Regular),
                t.c.text_dim,
                (w - delta.x).max(1.),
            );
            ui.painter().galley(
                origin + delta + vec2(0., (20. - path.size().y) / 2.),
                path,
                t.c.text_dim,
            );
            ui.add_space(4.);
            let age = relative(&ws.created_at);
            let mut meta = vec![("branch", ws.branch_name.clone())];
            if !age.is_empty() {
                meta.push(("clock", tf("chat", "empty_tabs_created", &[("age", &age)])));
            }
            if count > 0 {
                meta.push((
                    "chat",
                    tf("chat", "empty_tabs_past_sessions", &[("count", &count)]),
                ));
            }
            let origin = ui.cursor().min;
            let (mut x, mut y) = (0., 0.);
            for (icon, label) in meta {
                let text = truncated(
                    ui,
                    &label,
                    sans(11., Weight::Regular),
                    t.c.text_faint,
                    (w - 18.).max(1.),
                );
                let advance = text.size().x + 18.;
                if x > 0. && x + advance > w {
                    x = 0.;
                    y += 20.;
                }
                icons::paint(
                    ui.painter(),
                    Rect::from_min_size(origin + vec2(x, y + 1.5), Vec2::splat(14.)),
                    icon,
                    t.c.text_faint,
                );
                ui.painter().galley(
                    origin + vec2(x + 18., y + (17. - text.size().y) / 2.),
                    text,
                    t.c.text_faint,
                );
                x += advance + 12.;
            }
            ui.allocate_exact_size(vec2(w, y + 17.), Sense::hover());
        });
}

fn row(ui: &mut Ui, t: &ThemeTokens, cs: &ChatSession, enabled: bool) -> bool {
    let w = ui.available_width();
    let stacked = w < 225.;
    let (rect, response) = ui.allocate_exact_size(
        vec2(w, if stacked { 73. } else { 55. }),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    if !ui.is_rect_visible(rect) {
        return false;
    }
    let p = ui.painter();
    if enabled && (response.hovered() || response.has_focus()) {
        p.rect(
            rect,
            radius(8.),
            t.c.hover_bg,
            Stroke::new(1., t.c.divider),
            egui::StrokeKind::Inside,
        );
    }
    icons::paint(
        p,
        Rect::from_center_size(rect.left_center() + vec2(20., 0.), Vec2::splat(14.)),
        "clock",
        t.c.text_dim,
    );
    let left = rect.left() + 39.;
    let room = (rect.right() - left - 13.).max(1.);
    let turns = tf("chat", "empty_tabs_turns", &[("count", &cs.turn_count)]);
    let count = truncated(
        ui,
        &turns,
        sans(11., Weight::Regular),
        t.c.text_faint,
        if stacked { room } else { room * 0.4 },
    );
    let available = if stacked {
        room
    } else {
        (room - count.size().x - 10.).max(1.)
    };
    let title = truncated(
        ui,
        &cs.name,
        sans(13., Weight::Medium),
        t.c.text_primary,
        available,
    );
    let age = relative(cs.archived_at.as_deref().unwrap_or(&cs.created_at));
    let archived = tf("chat", "empty_tabs_archived", &[("age", &age)]);
    let when = truncated(
        ui,
        &archived,
        mono(11., Weight::Regular),
        t.c.text_dim,
        available,
    );
    p.galley(pos2(left, rect.top() + 10.), title, t.c.text_primary);
    p.galley(pos2(left, rect.top() + 29.), when, t.c.text_dim);
    let at = if stacked {
        pos2(left, rect.top() + 47.)
    } else {
        pos2(
            left + room - count.size().x,
            rect.center().y - count.size().y / 2.,
        )
    };
    p.galley(at, count, t.c.text_faint);
    enabled
        && response
            .on_hover_text(tf("chat", "empty_tabs_resume", &[("name", &cs.name)]))
            .clicked()
}
