//! The Pull requests / Archived workspaces tabs.

use claudette::model::{Repository, WorkspaceStatus};
use egui::{Rect, Sense, Stroke, Ui, pos2, vec2};

use super::{Tab, pulls};
use crate::i18n::{t as tr, tf};
use crate::project::page::pull_request_count_label;
use crate::state::{Action, AppState};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::icons;
use crate::ui::primitives::{Button, paint_focus_ring, radius, truncated};
use crate::views::Cx;

/// This project's archived workspaces, newest first.
fn archived<'a>(s: &'a AppState, repo: &str) -> Vec<&'a claudette::model::Workspace> {
    let mut list: Vec<_> = s
        .workspaces
        .iter()
        .chain(s.remotes.archived_workspaces())
        .filter(|w| w.repository_id == repo && w.status == WorkspaceStatus::Archived)
        .collect();
    list.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    list
}

pub(super) fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx, repo: &Repository, remote: bool) {
    let t = cx.t;
    let count = if remote || super::header::provider(s, &repo.id).is_none() {
        None
    } else {
        pulls::open_payload(s, &repo.id).and_then(|p| {
            pull_request_count_label(
                p.pull_requests.len(),
                p.unsupported,
                p.error.is_some(),
                p.hit_limit,
            )
        })
    };
    let tabs = [
        (Tab::Pulls, tr("common", "project_tab_pull_requests"), count),
        (
            Tab::Archived,
            tr("common", "project_tab_archived"),
            Some(archived(s, &repo.id).len().to_string()),
        ),
    ];
    ui.scope(|ui| {
        role(ui, egui::Role::TabList, tr("common", "project_tabs_label"));
        tab_list(ui, t, &mut s.project_page.tab, &tabs);
    });
    ui.add_space(12.0);
    let chosen = s.project_page.tab;
    let name = tabs
        .iter()
        .find(|(tab, ..)| *tab == chosen)
        .map_or("", |(_, label, _)| *label);
    ui.scope(|ui| {
        role(ui, egui::Role::TabPanel, name);
        match chosen {
            Tab::Pulls => pulls::show(ui, s, t, repo, remote),
            Tab::Archived => archived_list(ui, s, t, repo, remote),
        }
    });
}

/// Give the node of the region `ui` lays out a role and a name.
pub(super) fn role(ui: &Ui, role: egui::Role, name: &str) {
    ui.ctx().accesskit_node_builder(ui.unique_id(), |node| {
        node.set_role(role);
        node.set_label(name);
    });
}

fn tab_list(
    ui: &mut Ui,
    t: &ThemeTokens,
    selected: &mut Tab,
    tabs: &[(Tab, &str, Option<String>)],
) {
    let width = ui.available_width();
    let ids: Vec<_> = tabs
        .iter()
        .map(|(tab, ..)| ui.scope_id().with(("project-tab", *tab as u8)))
        .collect();
    let mut x = ui.cursor().left();
    let mut line = 0.0;
    let top = ui.cursor().top();
    let origin = x;
    let mut placed = Vec::new();
    for (tab, label, count) in tabs {
        let color = if *selected == *tab {
            t.c.text_primary
        } else {
            t.c.text_muted
        };
        let title = ui.painter().layout_no_wrap(
            (*label).to_owned(),
            Type::Title.font(),
            egui::Color32::PLACEHOLDER,
        );
        let badge = count.as_ref().map(|c| {
            ui.painter().layout_no_wrap(
                c.clone(),
                mono(Type::Meta.size(), Weight::Regular),
                t.c.text_dim,
            )
        });
        let w = 4.0 + title.size().x + badge.as_ref().map_or(0.0, |b| b.size().x + 8.0);
        if x + w > origin + width && x > origin {
            x = origin;
            line += 40.0;
        }
        placed.push((
            Rect::from_min_size(pos2(x, top + line), vec2(w, 36.0)),
            title,
            badge,
            color,
        ));
        x += w + 24.0;
    }
    let (area, _) = ui.allocate_exact_size(vec2(width, line + 37.0), Sense::hover());
    ui.painter().hline(
        area.x_range(),
        area.bottom() - 0.5,
        Stroke::new(1.0, t.c.divider),
    );
    for (i, (rect, title, badge, color)) in placed.into_iter().enumerate() {
        let (tab, label, count) = &tabs[i];
        let chosen = *selected == *tab;
        let response = ui.interact(rect, ids[i], crate::ui::roving::sense(ui, ids[i], chosen));
        let name = count
            .as_ref()
            .map_or_else(|| label.to_string(), |c| format!("{label} {c}"));
        response
            .widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, chosen, &name));
        ui.ctx().accesskit_node_builder(ids[i], |node| {
            node.set_role(egui::Role::Tab);
            node.set_selected(chosen);
        });
        if response.clicked() {
            *selected = *tab;
        }
        let color = if response.hovered() {
            t.c.text_primary
        } else {
            color
        };
        let at = pos2(rect.left() + 2.0, rect.center().y - title.size().y / 2.0);
        let right = at.x + title.size().x;
        ui.painter().galley(at, title, color);
        if let Some(badge) = badge {
            ui.painter().galley(
                pos2(right + 8.0, rect.center().y - badge.size().y / 2.0),
                badge,
                t.c.text_dim,
            );
        }
        if chosen {
            ui.painter().hline(
                rect.x_range(),
                rect.bottom(),
                Stroke::new(2.0, t.c.text_primary),
            );
        }
        if response.has_focus() {
            paint_focus_ring(ui.painter(), rect, 3.0, t);
        }
        response.on_hover_cursor(egui::CursorIcon::PointingHand);
    }
    if let Some(next) = crate::ui::roving::arrows(ui, &ids) {
        *selected = tabs[next].0;
    }
}

pub(super) fn hint(ui: &mut Ui, t: &ThemeTokens, text: &str) {
    ui.add_space(8.0);
    ui.add(
        egui::Label::new(
            egui::RichText::new(text)
                .font(Type::Body.font())
                .color(t.c.text_muted),
        )
        .wrap(),
    );
    ui.add_space(8.0);
}

fn archived_list(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, repo: &Repository, remote: bool) {
    let list: Vec<(String, String, String)> = archived(s, &repo.id)
        .into_iter()
        .map(|w| (w.id.clone(), w.name.clone(), w.branch_name.clone()))
        .collect();
    if list.is_empty() {
        hint(ui, t, tr("common", "project_archived_none"));
        return;
    }
    if !remote {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
            if Button::new(tr("common", "dashboard_clean_up"))
                .small()
                .show(ui, t)
                .clicked()
            {
                crate::cleanup::open(s, Some(repo.id.clone()));
            }
        });
        ui.add_space(8.0);
    }
    let restoring = list.iter().any(|(id, ..)| s.ws_ops.in_flight(id));
    let width = ui.available_width();
    let restore = tr("common", "dashboard_restore");
    for (id, name, branch) in &list {
        let narrow = width < 420.0;
        let height = if narrow { 52.0 } else { 44.0 };
        let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        ui.add_space(4.0);
        // Only the rows on screen are laid out, and the ones just past the
        // edge: Tab can only reach a control that exists.
        if !ui.is_rect_visible(rect.expand2(vec2(0.0, 64.0))) {
            // In place of the button's child, so later ones keep their ids.
            ui.skip_ahead_auto_ids(1);
            continue;
        }
        ui.painter().rect(
            rect,
            radius(6.0),
            t.c.hover_bg_subtle,
            Stroke::new(1.0, t.c.divider),
            egui::StrokeKind::Inside,
        );
        let button = ui
            .painter()
            .layout_no_wrap(
                restore.to_owned(),
                sans(Type::Caption.size(), Weight::Medium),
                t.c.text_primary,
            )
            .size()
            .x
            + 40.0;
        let text = (rect.width() - 36.0 - button).max(1.0);
        let title = truncated(
            ui,
            name,
            Type::Body.font(),
            t.c.text_muted,
            if narrow { text } else { text * 0.55 },
        );
        let title_at = if narrow {
            pos2(rect.left() + 12.0, rect.top() + 8.0)
        } else {
            pos2(rect.left() + 12.0, rect.center().y - title.size().y / 2.0)
        };
        let title_width = title.size().x;
        ui.painter().galley(title_at, title, t.c.text_muted);
        let (bx, by) = if narrow {
            (rect.left() + 12.0, rect.bottom() - 14.0)
        } else {
            (title_at.x + title_width + 12.0, rect.center().y)
        };
        icons::paint(
            ui.painter(),
            Rect::from_center_size(pos2(bx + 6.0, by), egui::Vec2::splat(12.0)),
            "branch",
            t.c.text_dim,
        );
        let branch = truncated(
            ui,
            branch,
            mono(Type::Meta.size(), Weight::Regular),
            t.c.text_dim,
            rect.right() - button - 24.0 - (bx + 16.0),
        );
        ui.painter().galley(
            pos2(bx + 16.0, by - branch.size().y / 2.0),
            branch,
            t.c.text_dim,
        );
        let label = tf("common", "dashboard_restore_named", &[("name", name)]);
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .id_salt(("restore", id))
                .max_rect(Rect::from_min_max(
                    pos2(rect.right() - button - 12.0, rect.center().y - 13.0),
                    pos2(rect.right() - 12.0, rect.center().y + 13.0),
                ))
                .layout(egui::Layout::right_to_left(egui::Align::Center)),
        );
        let response = Button::ghost(restore)
            .small()
            .icon("reset")
            .enabled(!restoring)
            .show(&mut child, t);
        crate::ui::primitives::name_control(&response, &label, false);
        if response.gained_focus() {
            response.scroll_to_me(None);
        }
        if response.on_hover_text(&label).clicked() {
            s.act(Action::RestoreWorkspace(id.clone()));
        }
    }
}
