//! The project page's optional Issues list. It shares rows and the cached
//! provider payloads with the full list, with its own disclosure, scope and
//! pagination. Pull requests have their own tab (`views/project`).
use super::*;
use crate::{
    scm_state::load_list,
    ui::{chrome, icons},
};
use egui::{Align2, Frame, Margin, Rect, Vec2};

#[derive(Clone, Copy, Default)]
struct Section {
    open: bool,
    filter: usize,
    last_frame: Option<u64>,
    checked: Option<std::time::Instant>,
}

pub(crate) fn project_lists(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, repo: &str) {
    if s.settings.get(PROJECT_VIEW_KEY).is_none_or(|v| v != "true") {
        return;
    }
    ui.push_id(("project-list", repo), |ui| {
        ui.set_width(ui.available_width());
        section(ui, s, t, repo);
    });
}

fn section(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, repo: &str) {
    let id = ui.scope_id().with("filter");
    let mut section = ui.data(|d| d.get_temp::<Section>(id)).unwrap_or_default();
    let frame = ui.ctx().cumulative_frame_nr();
    let mounted = section.last_frame.is_none_or(|prev| frame > prev + 1);
    if mounted {
        section = Section::default();
    }
    section.last_frame = Some(frame);
    let kind =
        |i: usize| ListKind::Issues([IssueScope::Open, IssueScope::Mine, IssueScope::Assigned][i]);
    let selected = kind(section.filter);
    let key = (repo.to_owned(), selected);
    let data = s.scm.lists.get(&key);
    // Render known provider sections while refreshing a different scope.
    let shown = data.is_some_and(|p| !p.disabled && p.provider.is_some())
        || s.scm
            .lists
            .iter()
            .any(|((rid, _), p)| rid == repo && !p.disabled && p.provider.is_some());
    let loading = s.scm.loading.contains(&key);
    let payload = data.cloned();
    // As in useRepoOpenIssues, poll the mounted scope once a minute.
    let interval = std::time::Duration::from_secs(60);
    let left = section.checked.map_or(std::time::Duration::ZERO, |at| {
        interval.saturating_sub(at.elapsed())
    });
    if !loading && (mounted || data.is_none() || (shown && left.is_zero())) {
        load_list(s, repo, selected, false);
        section.checked = Some(std::time::Instant::now());
    } else if shown && !loading {
        ui.ctx().request_repaint_after(left);
    }
    if shown {
        let count = payload.as_ref().map_or(0, |p| p.issues.len());
        let title = tr("common", "repo_issues_title");
        let scopes = [
            (0, tr("common", "repo_scope_open")),
            (1, tr("common", "repo_scope_mine")),
            (2, tr("common", "repo_scope_assigned")),
        ];
        crate::ui::primitives::divider(ui, t.c.divider);
        Frame::NONE
            .inner_margin(Margin {
                left: 20,
                right: 20,
                top: 16,
                bottom: 8,
            })
            .show(ui, |ui| {
                let width = ui.available_width();
                ui.set_width(width);
                let narrow = width < 441.;
                let (r, _) = ui.allocate_exact_size(
                    vec2(width, if narrow { 56. } else { 25. }),
                    Sense::hover(),
                );
                let header = Rect::from_min_size(
                    r.min,
                    vec2(if narrow { width } else { width - 232. }, 25.),
                );
                let resp = ui
                    .interact(header, id.with("toggle"), Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand);
                if resp.clicked() {
                    section.open = !section.open;
                }
                let color = if resp.hovered() {
                    t.c.text_primary
                } else {
                    t.c.text_muted
                };
                for (off, icon) in [
                    (
                        7.,
                        if section.open {
                            "chevron-down"
                        } else {
                            "chevron-right"
                        },
                    ),
                    (29., "issue"),
                ] {
                    icons::paint(
                        ui.painter(),
                        Rect::from_center_size(
                            header.left_center() + vec2(off, 0.),
                            Vec2::splat(14.),
                        ),
                        icon,
                        color,
                    );
                }
                let tg = truncated(
                    ui,
                    title,
                    Type::Title.font(),
                    t.c.text_primary,
                    header.width() - 82.,
                );
                let origin = header.left_center() + vec2(44., -tg.size().y * 0.5);
                let right = origin.x + tg.size().x;
                ui.painter().galley(origin, tg, t.c.text_primary);
                if count > 0 {
                    ui.painter().text(
                        egui::pos2(right + 8., header.center().y),
                        Align2::LEFT_CENTER,
                        count.to_string(),
                        mono(12., Weight::Regular),
                        t.c.text_dim,
                    );
                }
                let mut controls = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(Rect::from_min_max(
                            egui::pos2(
                                if narrow { r.left() } else { header.right() },
                                r.bottom() - 25.,
                            ),
                            r.max,
                        ))
                        .layout(Layout::right_to_left(Align::Center)),
                );
                controls.spacing_mut().item_spacing.x = 6.;
                let refresh = chrome::header_button(
                    &mut controls,
                    t,
                    "refresh",
                    tr("common", "repo_refresh"),
                    false,
                )
                .clicked()
                    && !loading;
                let hints = Some(super::issue_scope_hints());
                if controls.available_width() >= 190. {
                    scope_tabs(&mut controls, t, &mut section.filter, &scopes, hints);
                } else {
                    egui::ComboBox::from_id_salt(id)
                        .selected_text(scopes[section.filter].1)
                        .show_ui(&mut controls, |ui| {
                            for (i, name) in scopes {
                                let item = ui.selectable_value(&mut section.filter, i, name);
                                if let Some(hints) = hints {
                                    item.on_hover_text(hints[i]);
                                }
                            }
                        });
                }
                if refresh || kind(section.filter) != selected {
                    section.checked = Some(std::time::Instant::now());
                    load_list(s, repo, kind(section.filter), refresh);
                }
                if section.open {
                    ui.add_space(12.);
                    if let Some(payload) = &payload {
                        super::issues(ui, s, t, repo, payload, width, selected);
                    } else {
                        muted(ui, t, "Loading…");
                    }
                }
            });
    }
    ui.data_mut(|d| d.insert_temp(id, section));
}

/// The three 10.5px uppercase pills share a compact 25px track.
fn scope_tabs(
    ui: &mut Ui,
    t: &ThemeTokens,
    index: &mut usize,
    options: &[(usize, &str); 3],
    hints: Option<[&str; 3]>,
) {
    let labels = options.map(|(_, v)| v.to_uppercase());
    let font = sans(10.5, Weight::Medium);
    let widths = labels.each_ref().map(|name| {
        ui.painter()
            .layout_no_wrap(name.clone(), font.clone(), t.c.text_muted)
            .size()
            .x
            + 22.
    });
    let sum = widths.iter().sum::<f32>();
    let width = (sum + 10.).min(ui.available_width());
    let (track, _) = ui.allocate_exact_size(vec2(width, 25.), Sense::hover());
    ui.painter().rect(
        track,
        radius(12.5),
        t.c.hover_bg_subtle,
        Stroke::new(1., t.c.divider),
        egui::StrokeKind::Inside,
    );
    let mut x = track.left() + 3.;
    for (i, label) in labels.iter().enumerate() {
        let w = widths[i] * (width - 10.) / sum;
        let r = Rect::from_min_size(egui::pos2(x, track.top() + 3.), vec2(w, 19.));
        let resp = ui
            .interact(r, ui.scope_id().with(("scope", i)), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        resp.widget_info(|| {
            egui::WidgetInfo::selected(egui::Role::Button, true, *index == i, options[i].1)
        });
        if resp.clicked() {
            *index = i;
        }
        let color = if *index == i {
            ui.painter().rect_filled(r, radius(9.5), t.c.hover_bg);
            t.c.text_primary
        } else if resp.hovered() {
            t.c.text_muted
        } else {
            t.c.text_faint
        };
        let g = truncated(ui, label, font.clone(), color, w - 6.);
        if let Some(hints) = hints {
            resp.on_hover_text(hints[i]);
        } else if g.elided {
            resp.on_hover_text(options[i].1);
        }
        ui.painter().galley(r.center() - g.size() / 2., g, color);
        x += w + 2.;
    }
}
