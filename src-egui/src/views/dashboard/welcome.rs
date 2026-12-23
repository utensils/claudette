//! The welcome card of an empty project and the first-run call to action,
//! with wrapping buttons for narrow panes.
use super::{text_width, workspaces};
use crate::{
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
    views::settings::sections::{
        agents::repo_icon,
        workspace::hotkeys::{Platform, binding_label},
    },
};
use claudette::model::Repository;
use egui::{Color32, Frame, Margin, Rect, Sense, Stroke, Ui, Vec2, pos2, vec2};

/// Both dashboard entry points use the latest message, falling back to
/// workspace creation time. Include archived workspaces, too.
pub(super) fn recent_projects(s: &AppState) -> Vec<Repository> {
    let mut latest = std::collections::HashMap::<&str, &str>::new();
    for ws in &s.workspaces {
        let stamp = s
            .last_messages
            .get(&ws.id)
            .map_or(ws.created_at.as_str(), |m| m.created_at.as_str());
        let current = latest.entry(&ws.repository_id).or_default();
        *current = (*current).max(stamp);
    }
    let mut repos = s.repos.clone();
    repos.sort_by_key(|r| {
        (
            std::cmp::Reverse(latest.get(r.id.as_str()).copied()),
            r.sort_order,
        )
    });
    repos
}

pub(super) fn empty(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens) {
    let repos = recent_projects(s);
    card(ui, s, t, repos.first(), 0, &repos);
}

pub(in crate::views) fn card(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    repo: Option<&Repository>,
    active: usize,
    all: &[Repository],
) {
    let scoped = all.is_empty() && repo.is_some();
    let w = ui.available_width();
    let (title, description) = match repo {
        Some(r) if scoped => (
            tf("common", "dashboard_scoped_title", &[("name", &r.name)]),
            if active == 0 {
                tr("common", "dashboard_scoped_subtitle_empty")
            } else {
                tr("common", "dashboard_scoped_subtitle_jump")
            },
        ),
        Some(_) => (
            tr("common", "welcome_title_ready").into(),
            tr("common", "welcome_subtitle_ready"),
        ),
        None => (
            tr("common", "welcome_title_setup").into(),
            tr("common", "welcome_subtitle_setup"),
        ),
    };
    let top = ui.cursor().top();
    card_frame(ui, t, &title, description, false, |ui| {
        if let Some(r) = repo {
            project_link(ui, s, t, r, active, true);
            ui.add_space(20.);
        }
        actions(ui, s, t, repo);
        if all.len() > 1 {
            section(ui, t, tr("common", "welcome_your_projects"));
            for r in all {
                project_link(ui, s, t, r, 0, false);
                ui.add_space(2.);
            }
        }
        section(ui, t, tr("common", "welcome_tips"));
        tips(ui, s, t);
    });
    // The card is top aligned. On tall windows the welcome section takes
    // spare space ahead of the grid, with a floor for the card itself.
    if scoped && w >= 480. && active > 0 {
        let available = ui.max_rect().bottom() - top;
        let cols = workspaces::card_columns((w - 40.).max(1.));
        let rows = active.div_ceil(cols);
        let reserved =
            59. + rows as f32 * workspaces::CARD_HEIGHT + rows.saturating_sub(1) as f32 * 16.;
        let extra = available - reserved - (ui.cursor().top() - top);
        if extra.is_finite() && (0.0..5000.).contains(&extra) {
            ui.add_space(extra);
        }
    }
}

/// Shared welcome layout for project dashboards and workspaces with no chats.
pub(crate) fn card_frame(
    ui: &mut Ui,
    t: &ThemeTokens,
    title: &str,
    description: &str,
    mascot: bool,
    body: impl FnOnce(&mut Ui),
) {
    let w = ui.available_width();
    let narrow = w < 480.;
    let width = (w - if narrow { 16. } else { 48. }).clamp(1., 760.);
    let px = if narrow { 14 } else { 36 };
    let inner = (width - 2. - 2. * px as f32).max(1.);
    let pad = if narrow { 16 } else { 32 };
    ui.add_space(if narrow { 16. } else { 40. });
    ui.horizontal_top(|ui| {
        ui.add_space((w - width) * 0.5);
        Frame::NONE
            .inner_margin(Margin::symmetric(px, pad))
            .corner_radius(radius(14.))
            .stroke(Stroke::new(1., t.c.divider))
            .shadow(t.shadow_md.to_egui())
            .fill(t.c.app_bg.blend(t.c.hover_bg_subtle))
            .show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.set_width(inner);
                    ui.spacing_mut().item_spacing = Vec2::ZERO;
                    if mascot {
                        use crate::ui::mascot::{MascotSize, Pose, mascot};
                        mascot(ui, Pose::Idle, MascotSize::S64, t);
                        ui.add_space(20.);
                    }
                    paragraph(
                        ui,
                        title,
                        sans(if narrow { 20. } else { 24. }, Weight::SemiBold),
                        t.c.text_primary,
                        if narrow { 25. } else { 29. },
                    );
                    ui.add_space(6.);
                    ui.scope(|ui| {
                        ui.set_max_width(inner.min(500.));
                        paragraph(
                            ui,
                            description,
                            sans(13., Weight::Regular),
                            t.c.text_muted,
                            20.15,
                        );
                    });
                    ui.add_space(20.);
                    body(ui);
                });
            });
    });
    ui.add_space(if narrow { 22. } else { 56. });
}

fn paragraph(ui: &mut Ui, text: &str, font: egui::FontId, fg: Color32, height: f32) {
    let rich = egui::RichText::new(text)
        .font(font)
        .color(fg)
        .line_height(Some(height));
    ui.add(egui::Label::new(rich).selectable(false).wrap());
}

pub(crate) fn section(ui: &mut Ui, t: &ThemeTokens, label: &str) {
    ui.add_space(20.);
    ui.painter().hline(
        ui.available_rect_before_wrap().x_range(),
        ui.cursor().top() + 0.5,
        Stroke::new(1., t.c.divider),
    );
    ui.add_space(17.);
    paragraph(
        ui,
        &label.to_uppercase(),
        sans(11., Weight::Medium),
        t.c.text_muted,
        15.,
    );
    ui.add_space(10.);
}

fn actions(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, repo: Option<&Repository>) {
    let add = tr(
        "common",
        if repo.is_some() {
            "welcome_add_repository"
        } else {
            "welcome_add_first_repository"
        },
    );
    let new = tr("common", "welcome_create_workspace");
    let width = ui.available_width();
    let button_width = |label: &str| text_width(ui, label, sans(13., Weight::Medium)) + 58.;
    let row = repo.is_some() && button_width(add) + button_width(new) + 10. <= width;
    let draw = |ui: &mut Ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(10.);
        if let Some(repo) = repo
            && Button::primary(new)
                .size(ButtonSize::Lg)
                .icon("add")
                .enabled(s.new_workspace.is_none())
                .show(ui, t)
                .clicked()
        {
            s.act(Action::ShowNewWorkspace(Some(repo.id.clone())));
        }
        let btn = if repo.is_some() {
            Button::new(add)
        } else {
            Button::primary(add)
        };
        if btn
            .size(ButtonSize::Lg)
            .icon("folder-new")
            .show(ui, t)
            .clicked()
        {
            s.act(Action::Repo(crate::repo_ops::RepoAction::ShowAdd));
        }
    };
    if row {
        ui.horizontal(draw);
    } else {
        ui.vertical(draw);
    }
}

fn project_link(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    r: &Repository,
    count: usize,
    featured: bool,
) {
    let w = ui.available_width();
    let stacked = featured && w < 420.;
    let h = if !featured {
        54.
    } else if stacked {
        80.
    } else {
        63.
    };
    let (rect, response) = ui.allocate_exact_size(vec2(w, h), Sense::click());
    let p = ui.painter();
    let accent = t.c.accent_primary;
    let rgba = |a| Color32::from_rgba_unmultiplied(accent.r(), accent.g(), accent.b(), a);
    let hot = response.hovered() || response.has_focus();
    if featured {
        p.rect(
            rect,
            radius(10.),
            rgba(if hot { 31 } else { 18 }),
            Stroke::new(1., rgba(if hot { 102 } else { 56 })),
            egui::StrokeKind::Inside,
        );
    } else if hot {
        p.rect_filled(rect, radius(7.), t.c.hover_bg);
    }
    let icon = r.icon.as_deref().filter(|i| !i.is_empty());
    let mut x = rect.left() + if featured { 17. } else { 38. };
    let y = rect.top() + if featured { 15. } else { 8. };
    if !featured {
        let glyph = Rect::from_center_size(rect.left_center() + vec2(18., 0.), Vec2::splat(14.));
        match icon {
            Some(icon) => repo_icon::paint(p, glyph, icon, t.c.text_muted),
            None => icons::paint(p, glyph, "repository", t.c.text_dim),
        }
    }
    // The row's meta sits at its right edge; the text stops before it.
    let meta = (!featured).then(|| {
        let workspaces = s
            .active_workspaces()
            .filter(|w| w.repository_id == r.id)
            .count();
        row_meta(ui, t, workspaces, r.path_valid)
    });
    let meta_w = meta.as_ref().map_or(0., |m| m.size().x + 8.);
    let mut available = (rect.right() - x - 16. - meta_w).max(1.);
    if featured && let Some(icon) = icon {
        let glyph = Rect::from_min_size(pos2(x, y + 1.), Vec2::splat(14.));
        repo_icon::paint(p, glyph, icon, accent);
        x += 20.;
        available -= 20.;
    }
    let name = if featured {
        r.name.to_uppercase()
    } else {
        r.name.clone()
    };
    let title = truncated(
        ui,
        &name,
        sans(13., Weight::SemiBold),
        if featured { accent } else { t.c.text_primary },
        available,
    );
    let shift = title.size().x + 8.;
    p.galley(pos2(x, y), title, t.c.text_primary);
    if !featured || stacked || shift + 18. < available {
        let (off, down) = if stacked || !featured {
            (0., 18.)
        } else {
            (shift, 0.)
        };
        let path = truncated(
            ui,
            &r.path,
            mono(12., Weight::Regular),
            t.c.text_muted,
            available - off,
        );
        p.galley(pos2(x + off, y + down), path, t.c.text_muted);
    }
    if let Some(meta) = meta {
        let pos = pos2(
            rect.right() - 12. - meta.size().x,
            rect.center().y - meta.size().y / 2.,
        );
        p.galley(pos, meta, t.c.text_dim);
    }
    if featured {
        let x = rect.left() + 17.;
        let available = (rect.right() - x - 16.).max(1.);
        let line = if r.path_valid {
            tf(
                "common",
                if count == 1 {
                    "welcome_active_workspaces_one"
                } else {
                    "welcome_active_workspaces_other"
                },
                &[("count", &count)],
            )
        } else {
            tr("common", "welcome_path_missing").to_string()
        };
        let cy = rect.bottom() - 20.;
        let color = if r.path_valid {
            t.c.text_dim
        } else {
            t.c.status_stopped
        };
        icons::paint(
            p,
            Rect::from_center_size(pos2(x + 5., cy), Vec2::splat(10.)),
            "layers",
            color,
        );
        let meta = truncated(
            ui,
            &line,
            sans(11., Weight::Regular),
            color,
            available - 15.,
        );
        p.galley(pos2(x + 15., cy - meta.size().y / 2.), meta, color);
    }
    let create = tf("common", "welcome_create_in", &[("name", &r.name)]);
    response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &create));
    if response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(&create)
        .clicked()
        && s.new_workspace.is_none()
    {
        s.act(Action::ShowNewWorkspace(Some(r.id.clone())));
    }
}

/// The workspace count, then "missing" for a lost path.
fn row_meta(
    ui: &Ui,
    t: &ThemeTokens,
    workspaces: usize,
    path_valid: bool,
) -> std::sync::Arc<egui::Galley> {
    let mut job = egui::text::LayoutJob::default();
    let font = sans(11., Weight::Regular);
    let format = |color| egui::TextFormat {
        font_id: font.clone(),
        color,
        ..Default::default()
    };
    if workspaces > 0 {
        let count = tf(
            "common",
            "welcome_workspace_count",
            &[("count", &workspaces)],
        );
        job.append(&count, 0., format(t.c.text_dim));
    }
    if !path_valid {
        let gap = if job.text.is_empty() { 0. } else { 8. };
        job.append(
            tr("common", "welcome_missing"),
            gap,
            format(t.c.status_stopped),
        );
    }
    ui.painter().layout_job(job)
}

fn tips(ui: &mut Ui, s: &AppState, t: &ThemeTokens) {
    let tips = [
        (
            "repository",
            "welcome_tip_new_workspace",
            "global.new-workspace",
        ),
        (
            "search",
            "welcome_tip_fuzzy_finder",
            "global.toggle-fuzzy-finder",
        ),
        (
            "shortcut",
            "welcome_tip_command_palette",
            "global.toggle-command-palette",
        ),
        ("add", "welcome_tip_worktree", ""),
    ];
    tip_grid(ui, s, t, "common", &tips);
}

pub(crate) fn tip_grid(
    ui: &mut Ui,
    s: &AppState,
    t: &ThemeTokens,
    ns: &str,
    tips: &[(&str, &'static str, &str)],
) {
    let w = ui.available_width();
    let cols = (((w + 16.) / 236.).floor() as usize).clamp(1, 3);
    let width = (w - (cols - 1) as f32 * 16.) / cols as f32;
    for (i, row) in tips.chunks(cols).enumerate() {
        if i > 0 {
            ui.add_space(10.);
        }
        let origin = ui.cursor().min;
        let mut height: f32 = 0.;
        for (j, &(icon, key, action)) in row.iter().enumerate() {
            let origin = origin + vec2(j as f32 * (width + 16.), 0.);
            let keys = binding_label(
                s.os.keymap.effective_of(action),
                Platform::current() == Platform::Mac,
            );
            let value = tf(ns, key, &[("shortcut", &keys)]);
            let mut job = egui::text::LayoutJob::default();
            job.wrap.max_width = (width - 22.).max(1.);
            let normal = egui::TextFormat {
                font_id: sans(12., Weight::Regular),
                color: t.c.text_dim,
                line_height: Some(18.),
                ..Default::default()
            };
            if let Some((before, tail)) = value.split_once("<kbd>")
                && let Some((shortcut, after)) = tail.split_once("</kbd>")
            {
                job.append(before, 0., normal.clone());
                if !shortcut.is_empty() {
                    job.append(
                        &format!(" {shortcut} "),
                        0.,
                        egui::TextFormat {
                            font_id: mono(11., Weight::Medium),
                            color: t.c.text_muted,
                            background: t.c.hover_bg,
                            line_height: Some(19.),
                            ..Default::default()
                        },
                    );
                }
                job.append(after, 0., normal);
            } else if let Some((before, tail)) = value.split_once("<strong>")
                && let Some((bold, after)) = tail.split_once("</strong>")
            {
                job.append(before, 0., normal.clone());
                job.append(
                    bold,
                    0.,
                    egui::TextFormat {
                        font_id: sans(12., Weight::SemiBold),
                        ..normal.clone()
                    },
                );
                job.append(after, 0., normal);
            } else {
                job.append(&value, 0., normal);
            }
            let g = ui.fonts_mut(|f| f.layout_job(job));
            height = height.max(g.size().y);
            icons::paint(
                ui.painter(),
                Rect::from_min_size(origin + vec2(0., 3.), Vec2::splat(14.)),
                icon,
                t.c.text_faint,
            );
            ui.painter().galley(origin + vec2(22., 0.), g, t.c.text_dim);
        }
        ui.allocate_exact_size(vec2(w, height), Sense::hover());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::tests_support::repository;

    #[test]
    fn welcome_actions_fit_after_resize_with_or_without_projects() {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        let themes = crate::theme::ThemeRegistry::load();
        let mut s = AppState::default();
        let mut r = repository("project");
        r.name = "A long project name ".repeat(5);
        r.path = "/path/to/projects".repeat(6);
        let repos = [r, repository("second")];
        for name in [crate::theme::DEFAULT_LIGHT, crate::theme::DEFAULT_DARK] {
            let t = themes.get(name);
            ctx.global_style_mut(|st| crate::theme::visuals::apply(st, &t));
            for (width, n) in [
                (220., 0),
                (280., 1),
                (340., 2),
                (860., 2),
                (480., 1),
                (220., 2),
            ] {
                let screen = Rect::from_min_size(egui::Pos2::ZERO, vec2(width, 1600.));
                let mut out = ctx.run_ui(
                    egui::RawInput {
                        screen_rect: Some(screen),
                        ..Default::default()
                    },
                    |ui| {
                        ui.set_width(width);
                        ui.spacing_mut().item_spacing = Vec2::ZERO;
                        s.repos = repos[..n].to_vec();
                        if n == 1 {
                            card(ui, &mut s, &t, Some(&repos[0]), 1, &[]);
                        } else {
                            empty(ui, &mut s, &t);
                        }
                        assert!(
                            ui.min_rect().width() <= width + 0.5,
                            "width {width} with {n} projects expanded to {:?}",
                            ui.min_rect()
                        );
                    },
                );
                out.textures_delta.clear();
            }
        }
    }
}
