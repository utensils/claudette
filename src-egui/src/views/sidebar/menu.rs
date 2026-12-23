//! The workspace view menu. One scrollable surface with inline
//! submenus, including when the sidebar is narrower than the controls.
use super::prefs::{self, GroupBy, SortBy};
use crate::{
    state::AppState,
    theme::{
        ThemeTokens,
        fonts::{Type, Weight, sans},
    },
    ui::{
        chrome, icons,
        primitives::{self, Level, radius, truncated},
    },
};
use egui::{
    Align2, Key, Modifiers, Popup, PopupCloseBehavior, Rect, RectAlign, ScrollArea, Sense, Stroke,
    Ui, Vec2, pos2, vec2,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Projects,
    Sort,
    Display,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Row {
    Header(Section),
    Project(Option<usize>),
    Sort(SortBy),
    Group,
    Turns,
    Commands,
    Tag,
    Branch,
    Archived,
    Sleeping,
    Base,
}

fn items(s: &AppState) -> Vec<Row> {
    use Row::*;
    let mut v = vec![Header(Section::Projects)];
    if s.sidebar.menu == Some(Section::Projects) {
        v.push(Project(None));
        v.extend((0..s.repos.len()).map(|i| Project(Some(i))));
    }
    v.extend([Group, Header(Section::Sort)]);
    if s.sidebar.menu == Some(Section::Sort) {
        v.extend(SortBy::CHOICES.map(Sort))
    }
    v.push(Header(Section::Display));
    if s.sidebar.menu == Some(Section::Display) {
        v.extend([Turns, Commands, Tag, Branch])
    }
    v.extend([Archived, Sleeping, Base]);
    v
}

pub(super) fn show(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, full: Rect) {
    let count = s.sidebar.prefs.count();
    if count > 0 {
        let (badge, _) = ui.allocate_exact_size(Vec2::splat(14.), Sense::hover());
        ui.painter().rect_filled(badge, 7., t.c.hover_bg);
        ui.painter().text(
            badge.center(),
            Align2::CENTER_CENTER,
            count.to_string(),
            Type::Micro.font(),
            t.c.text_muted,
        );
    }
    let button = chrome::header_button(ui, t, "filter", tr("filter_workspaces"), false);
    if count > 0 {
        button.widget_info(|| {
            let name = crate::i18n::tf("sidebar", "filter_workspaces_active", &[("count", &count)]);
            egui::WidgetInfo::labeled(egui::Role::Button, true, name)
        });
    }
    let screen = ui.ctx().content_rect();
    let outer = (full.width() - 16.).max(222.).min(screen.width() - 16.);
    let point = pos2(full.left() + 8., button.rect.bottom() + 12.);
    let anchor = Rect::from_min_size(point, vec2(outer, 0.));
    let max_h = (screen.height() * 0.7)
        .min(screen.bottom() - point.y - 18.)
        .max(48.);
    let popup = Popup::from_toggle_button_response(&button)
        .anchor(anchor)
        .align(RectAlign::BOTTOM_START)
        .align_alternatives(&[])
        .gap(0.)
        .width(outer - 10.)
        .close_behavior(PopupCloseBehavior::CloseOnClickOutside)
        .frame(primitives::surface_frame(t, Level::Overlay, 4.));
    let shown = popup.show(|ui| {
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        ui.set_width(outer - 10.);
        ui.set_max_height(max_h);
        ui.interact(
            ui.max_rect(),
            ui.scope_id().with("workspace-filters"),
            Sense::hover(),
        )
        .widget_info(|| {
            let name = tr("workspace_filters_aria");
            egui::WidgetInfo::labeled(egui::Role::Window, true, name)
        });
        ScrollArea::vertical()
            .max_height(max_h)
            .auto_shrink([false, true])
            .id_salt("workspace-view-menu")
            .show(ui, |ui| contents(ui, s, t));
    });
    if shown.is_none() {
        s.sidebar.menu = None;
        s.sidebar.nav = None;
    }
}

fn label(ui: &Ui, r: Rect, value: &str, font: egui::FontId, color: egui::Color32, right: bool) {
    let g = truncated(ui, value, font, color, r.width().max(1.));
    let align = if right {
        Align2::RIGHT_CENTER
    } else {
        Align2::LEFT_CENTER
    };
    let pos = if right {
        r.right_center()
    } else {
        r.left_center()
    };
    ui.painter()
        .galley(align.anchor_size(pos, g.size()).min, g, color);
}

fn tr(key: &'static str) -> &'static str {
    crate::i18n::t("sidebar", key)
}

fn project_name(s: &AppState) -> String {
    let set = &s.sidebar.prefs.projects;
    match set.len() {
        0 => tr("view_all_projects").to_string(),
        1 => set.first().and_then(|id| s.repo(id)).map_or_else(
            || crate::i18n::tf("sidebar", "view_projects_count", &[("count", &1)]),
            |r| r.name.clone(),
        ),
        n => crate::i18n::tf("sidebar", "view_projects_count_other", &[("count", &n)]),
    }
}

fn keyboard(ui: &Ui, s: &mut AppState, rows: &[Row]) -> (Option<usize>, Option<Key>) {
    use Key::*;
    let mut pos = s.sidebar.nav.filter(|i| *i < rows.len());
    let mut key = ui.input_mut(|i| {
        [
            ArrowDown, ArrowUp, ArrowLeft, ArrowRight, Enter, Space, Escape,
        ]
        .into_iter()
        .find(|&k| i.consume_key(Modifiers::NONE, k))
    });
    if ui.input(|i| i.pointer.delta() != Vec2::ZERO) {
        pos = None;
    }
    let len = rows.len();
    match key {
        Some(ArrowDown) => pos = Some(pos.map_or(0, |i| (i + 1) % len)),
        Some(ArrowUp) => pos = Some(pos.map_or(len - 1, |i| (i + len - 1) % len)),
        Some(ArrowLeft | Escape)
            if s.sidebar.menu.is_some()
                && pos.is_none_or(|i| rows[i] != Row::Group || key == Some(Escape)) =>
        {
            let section = s.sidebar.menu.take().unwrap();
            pos = rows.iter().position(|r| *r == Row::Header(section));
            key = None;
        }
        Some(Escape) => ui.close(),
        Some(ArrowRight) if pos.is_some_and(|i| matches!(rows[i], Row::Header(_))) => {
            let i = pos.unwrap();
            if let Row::Header(section) = rows[i] {
                s.sidebar.menu = Some(section);
            }
            pos = Some(i + 1);
            key = None;
        }
        _ => {}
    }
    s.sidebar.nav = pos;
    (pos, key)
}

fn contents(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens) {
    use Row::*;
    let mut rows = items(s);
    let (pos, key) = keyboard(ui, s, &rows);
    if key.is_none() {
        rows = items(s);
    }
    let commands = s
        .settings
        .get("show_sidebar_running_commands")
        .is_some_and(|v| v == "true");
    let mut changed = false;
    for (i, row) in rows.iter().copied().enumerate() {
        let selected = pos == Some(i);
        let activate = selected && matches!(key, Some(Key::Space | Key::Enter));
        if row == Group {
            changed |= segments(ui, t, &mut s.sidebar.prefs.group, selected, key);
            continue;
        }
        if row == Archived {
            ui.add_space(4.);
            let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 29.), Sense::hover());
            ui.painter().hline(
                r.x_range(),
                r.top() + 0.5,
                Stroke::new(1., t.c.border_subtle),
            );
            label(
                ui,
                r.shrink2(vec2(8., 0.)).translate(vec2(0., 2.5)),
                tr("view_filters"),
                Type::Caption.font(),
                t.c.text_muted,
                false,
            );
            let search =
                Rect::from_center_size(r.right_center() + vec2(-16., 2.5), Vec2::splat(20.));
            let response = ui.interact(search, ui.auto_id_with("filter-text"), Sense::click());
            if response.hovered() || s.filter_open {
                icons::paint(ui.painter(), search.shrink(3.), "search", t.c.text_dim);
            } else if ui.rect_contains_pointer(r) {
                icons::paint(ui.painter(), search.shrink(3.), "search", t.c.text_muted);
            }
            if response
                .on_hover_text("Filter workspace names and branches")
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                s.filter_open = !s.filter_open;
                if s.filter_open {
                    ui.memory_mut(|m| m.request_focus(egui::Id::unique("sidebar-filter")));
                } else {
                    s.filter.clear();
                }
                ui.close();
            }
        }
        let sub = matches!(row, Project(_) | Sort(_) | Turns | Commands | Tag | Branch);
        let height = if sub { 28. } else { 30. };
        let (full, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
        let mut r = full;
        if sub {
            ui.painter().vline(
                r.left() + 12.5,
                r.y_range(),
                Stroke::new(1., t.c.border_subtle),
            );
            r.min.x += 17.;
        }
        let resp = ui
            .interact(r, ui.auto_id_with(("option", i)), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if selected || resp.hovered() {
            ui.painter()
                .rect_filled(r, radius(t.radii.sm), t.c.hover_bg);
        }
        if selected {
            primitives::paint_focus_ring(ui.painter(), r, t.radii.sm, t);
            if key.is_some() {
                resp.scroll_to_me(None);
            }
        }
        let mut click = resp.clicked() || activate;
        let mut text = r.shrink2(vec2(8., 0.));
        let p = &s.sidebar.prefs;
        let (name, checked) = match row {
            Header(section) => {
                let (name, value) = match section {
                    Section::Projects => (tr("view_projects"), project_name(s)),
                    Section::Sort => (tr("view_sort_by"), p.sort.label().into()),
                    Section::Display => (tr("view_row_display"), String::new()),
                };
                let open = s.sidebar.menu == Some(section);
                icons::paint(
                    ui.painter(),
                    Rect::from_center_size(text.right_center() - vec2(8., 0.), Vec2::splat(16.)),
                    if open {
                        "chevron-down"
                    } else {
                        "chevron-right"
                    },
                    t.c.text_muted,
                );
                text.max.x -= 24.;
                if !value.is_empty() {
                    let mut val = text;
                    val.min.x += (val.width() * 0.43).max(66.);
                    label(ui, val, &value, Type::Body.font(), t.c.text_muted, true);
                    text.max.x = val.min.x - 4.;
                }
                if click {
                    s.sidebar.menu = (!open).then_some(section);
                }
                (name, false)
            }
            Project(None) => (tr("view_all_projects"), p.projects.is_empty()),
            Project(Some(j)) => (
                s.repos[j].name.as_str(),
                p.projects.contains(&s.repos[j].id),
            ),
            Sort(sort) => (sort.label(), p.sort == sort),
            Turns => (tr("view_row_turn_count"), p.turns),
            Commands => (tr("view_row_running_commands"), commands),
            Tag => (tr("view_row_pr_tag"), p.pr),
            Branch => (tr("view_row_branch"), p.branch),
            Archived => (tr("filter_show_archived"), p.archived),
            Sleeping => (tr("filter_hide_sleeping"), p.hide_sleeping),
            Base => (tr("filter_hide_base_branch"), p.hide_base),
            Group => unreachable!(),
        };
        if sub {
            if checked {
                icons::paint(
                    ui.painter(),
                    Rect::from_center_size(text.left_center() + vec2(8., 0.), Vec2::splat(16.)),
                    "check",
                    t.c.text_muted,
                );
            }
            text.min.x += 24.;
            if rows
                .get(i + 1)
                .is_none_or(|r| matches!(r, Header(_) | Group | Archived))
            {
                ui.add_space(4.);
            }
        } else if !matches!(row, Header(_)) {
            let r = Rect::from_center_size(text.right_center() - vec2(18., 0.), vec2(36., 20.));
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(r));
            let mut on = checked;
            click |= primitives::switch(&mut child, t, &mut on).clicked();
            text.max.x -= 44.;
        }
        label(ui, text, name, Type::Body.font(), t.c.text_primary, false);
        if click {
            let p = &mut s.sidebar.prefs;
            match row {
                Header(_) | Group => continue,
                Project(None) => p.projects.clear(),
                Project(Some(j)) => p.toggle(&s.repos[j].id, &s.repos),
                Sort(v) => p.sort = v,
                Turns => p.turns = !p.turns,
                Commands => {
                    s.set_setting("show_sidebar_running_commands", (!commands).to_string());
                    continue;
                }
                Tag => p.pr = !p.pr,
                Branch => p.branch = !p.branch,
                Archived => p.archived = !p.archived,
                Sleeping => p.hide_sleeping = !p.hide_sleeping,
                Base => p.hide_base = !p.hide_base,
            }
            changed = true;
        }
    }
    if changed {
        prefs::save(s);
    }
}

fn segments(
    ui: &mut Ui,
    t: &ThemeTokens,
    value: &mut GroupBy,
    selected: bool,
    key: Option<Key>,
) -> bool {
    let old = *value;
    let one_line = ui.available_width() >= 300.;
    let (row, _) = ui.allocate_exact_size(
        vec2(ui.available_width(), if one_line { 36. } else { 64. }),
        Sense::hover(),
    );
    let mut inner = row.shrink2(vec2(8., 4.));
    inner.max.y = inner.min.y + if one_line { 28. } else { 20. };
    label(
        ui,
        inner,
        tr("filter_group_by"),
        Type::Body.font(),
        t.c.text_primary,
        false,
    );
    let width = inner.width().min(196.);
    let track = Rect::from_min_size(
        pos2(inner.right() - width, row.bottom() - 32.),
        vec2(width, 28.),
    );
    ui.painter().rect(
        track,
        radius(t.radii.sm),
        t.c.chat_input_bg,
        Stroke::new(1., t.c.border_subtle),
        egui::StrokeKind::Inside,
    );
    let options = GroupBy::CHOICES;
    if selected {
        let index = options.iter().position(|(v, _)| v == value).unwrap_or(0);
        let next = match key {
            Some(Key::ArrowRight | Key::Space | Key::Enter) => (index + 1) % 4,
            Some(Key::ArrowLeft) => (index + 3) % 4,
            _ => index,
        };
        *value = options[next].0;
        primitives::paint_focus_ring(ui.painter(), track, t.radii.sm, t);
        if key.is_some() {
            ui.scroll_to_rect(row, None);
        }
    }
    let mut x = track.left() + 3.;
    for (i, (v, title)) in options.into_iter().enumerate() {
        let width = [47., 50., 31., 56.][i] * (track.width() - 12.) / 184.;
        let rect = Rect::from_min_size(pos2(x, track.top() + 3.), vec2(width, 22.));
        let resp = ui
            .interact(rect, ui.auto_id_with(("group", i)), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        if resp.clicked() {
            *value = v;
        }
        let color = if v == *value {
            ui.painter()
                .rect_filled(rect, radius(t.radii.sm), t.c.surface_overlay);
            t.c.text_primary
        } else if resp.hovered() {
            t.c.text_primary
        } else {
            t.c.text_muted
        };
        let title = tr(title);
        let g = truncated(ui, title, sans(12., Weight::Medium), color, width - 4.);
        if g.elided {
            resp.on_hover_text(title);
        }
        ui.painter()
            .galley(rect.center() - g.size() * 0.5, g, color);
        x += width + 2.;
    }
    old != *value
}
