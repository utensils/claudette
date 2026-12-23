//! Project headers, actions and count badges.
use super::{Target, list, model::Group, open_project, prefs, reorder};
use crate::{
    backend::repo_ops::{SidebarOrder, order_key},
    factory_state::FactoryAction,
    i18n::{t as tr, tf},
    repo_ops::RepoAction,
    state::{Action, AppState},
    theme::{
        ThemeTokens,
        fonts::{Weight, mono, sans},
    },
    ui::{
        agent_status::AgentState,
        icons, menu,
        primitives::{icon_button_sized, radius, truncated},
    },
    views::{settings, workspace_meta},
};
use claudette::model::WorkspaceStatus;
use egui::{Align2, CursorIcon, Rect, Sense, Ui, Vec2, pos2, vec2};

fn project_menu(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, id: &str) {
    let auto = tr("sidebar", "sort_workspaces_auto");
    let discover = tr("sidebar", "context_discover_worktrees");
    let factory = tr("factory", "create.menu");
    let item = |ui: &mut Ui, label, icon, disabled| {
        let row = menu::Item {
            label,
            icon,
            disabled,
            ..Default::default()
        };
        menu::item(ui, t, row)
    };
    if item(ui, discover, "find-repository", None) {
        s.act(Action::Repo(RepoAction::Discover(id.into())));
        ui.close();
    }
    if item(ui, factory, "workflow", None) {
        s.act(Action::Factory(FactoryAction::ShowSetup(Some(id.into()))));
        ui.close();
    }
    menu::separator(ui);
    let manual = s
        .settings
        .get(&order_key(id))
        .is_some_and(|v| v == "manual");
    if item(ui, auto, "sort", (!manual).then_some("")) {
        reorder::save(s, SidebarOrder::Automatic(id.into()));
        ui.close();
    }
    // Keep both existing native shortcuts reachable.
    menu::separator(ui);
    if item(ui, "Issues & Pull Requests", "pull-request", None) {
        s.act(Action::Scm(crate::scm_state::ScmAction::OpenView(
            id.to_owned(),
        )));
        ui.close();
    }
    if item(ui, "Factories", "workflow", None) {
        s.act(Action::Factory(FactoryAction::OpenPortfolio(id.into())));
        ui.close();
    }
}

#[derive(Default, Debug, PartialEq)]
struct Counts {
    running: usize,
    check: usize,
    ask: bool,
}

fn counts(s: &AppState, id: &str) -> Counts {
    let mut counts = Counts::default();
    for ws in s
        .workspaces
        .iter()
        .filter(|w| w.repository_id == id && w.status == WorkspaceStatus::Active)
    {
        if s.live.values().any(|turn| turn.workspace_id == ws.id) {
            counts.running += 1;
        }
        match s.workspace_state(ws) {
            AgentState::NeedsYou => {
                counts.check += 1;
                counts.ask = true;
            }
            AgentState::Plan | AgentState::Done => counts.check += 1,
            _ => {}
        }
    }
    counts
}

pub(super) fn header(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    g: &Group,
    width: f32,
    index: usize,
) {
    let id = g.key.as_str();
    if matches!(&s.sidebar.dragging,Some(Target::Project(key)) if key==id) {
        ui.set_opacity(0.35);
    }
    // The chevron is the Tab stop, not the row.
    let (r, resp) = ui.allocate_exact_size(vec2(width, 30.), Sense::CLICK | Sense::DRAG);
    reorder::begin(s, &resp, || Target::Project(id.into()));
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &g.title));
    menu::context(&resp, t, |ui| project_menu(ui, s, t, id));
    list::reveal(ui, s, id, &resp);
    let hovered = resp.hovered() || ui.rect_contains_pointer(r);
    let active =
        s.sidebar.project.as_deref() == Some(id) && s.view == crate::state::View::Dashboard;
    if active || hovered {
        ui.painter().rect_filled(
            r,
            radius(6.),
            if active {
                t.c.selected_bg
            } else {
                t.c.hover_bg
            },
        );
    }
    let chevron = Rect::from_center_size(r.left_center() + vec2(15., 0.), Vec2::splat(14.));
    crate::ui::icons::text_chevron(ui.painter(), chevron, g.collapsed, t.c.text_dim);
    let toggle = ui
        .interact(chevron.expand(2.), resp.id.with("collapse"), Sense::click())
        .on_hover_cursor(CursorIcon::PointingHand);
    toggle.widget_info(|| {
        let key = if g.collapsed {
            "expand_repo_aria"
        } else {
            "collapse_repo_aria"
        };
        let label = tf("sidebar", key, &[("name", &g.title)]);
        egui::WidgetInfo::labeled(egui::Role::Button, true, label)
    });
    if toggle.clicked() {
        if !s.collapsed_repos.remove(id) {
            s.collapsed_repos.insert(id.into());
        }
        prefs::save(s);
        return;
    }
    let Some(repo) = s.repo(id) else {
        return;
    };
    let valid = repo.path_valid;
    let shortcut = index < 9 && crate::ui::shortcut_badge::opacity(ui.ctx()) > 0.;
    let actions = hovered && !shortcut && s.sidebar.dragging.is_none();
    let mut left = chevron.right() + 6.;
    let mut right = r.right()
        - 8.
        - if shortcut {
            38.
        } else if actions || width >= 200. {
            54.
        } else {
            0.
        };
    if !valid {
        ui.painter().text(
            pos2(right, r.center().y),
            Align2::RIGHT_CENTER,
            "!",
            sans(13., Weight::Bold),
            t.c.status_stopped,
        );
        right -= 12.;
    }
    if let Some(icon) = repo.icon.as_deref().filter(|v| !v.is_empty())
        && right - left >= 48.
    {
        settings::sections::agents::repo_icon::paint(
            ui.painter(),
            Rect::from_center_size(pos2(left + 7., r.center().y), Vec2::splat(14.)),
            icon,
            t.c.text_primary,
        );
        left += 18.;
    }
    let counts = counts(s, id);
    let mut badges = Vec::new();
    for (count, key, color) in [
        (counts.running, "repo_running_count", t.c.text_dim),
        (
            counts.check,
            "repo_attention_count",
            if counts.ask {
                t.c.badge_ask
            } else {
                t.c.text_dim
            },
        ),
    ] {
        if count == 0 {
            continue;
        }
        let galley =
            ui.painter()
                .layout_no_wrap(count.to_string(), mono(11.5, Weight::Regular), color);
        if right - left - galley.size().x >= 32. {
            right -= galley.size().x + 8.;
            badges.push((galley, color, key, count));
        }
    }
    let title = truncated(
        ui,
        &g.title,
        sans(13., Weight::SemiBold),
        t.c.text_primary,
        right - left,
    );
    let mut x = left + title.size().x;
    let mut own_tip = title.elided && resp.hovered();
    if own_tip {
        resp.clone().on_hover_text(&g.title);
    }
    ui.painter().galley(
        pos2(left, r.center().y - title.size().y / 2.),
        title,
        t.c.text_primary,
    );
    for (badge, color, key, count) in badges {
        let b = Rect::from_min_size(
            pos2(x + 8., r.center().y - badge.size().y / 2.),
            badge.size(),
        );
        ui.painter().galley(b.min, badge, color);
        if ui.rect_contains_pointer(b) {
            own_tip = true;
            resp.clone()
                .on_hover_text(tf("sidebar", key, &[("count", &count)]));
        }
        x = b.right();
    }
    if actions {
        let mut button = |dx, glyph, key| {
            let b = Rect::from_center_size(r.right_center() - vec2(dx, 0.), Vec2::splat(20.));
            let mut child = ui.new_child(egui::UiBuilder::new().max_rect(b));
            icon_button_sized(&mut child, t, glyph, tr("sidebar", key), false, 14., 3.).clicked()
        };
        if valid {
            if button(46., "add", "new_workspace") {
                s.act(Action::ShowNewWorkspace(Some(id.into())));
                return;
            }
            if button(18., "settings", "settings") {
                settings::open_at(
                    s,
                    &format!("{}{id}", settings::registry::REPO_SECTION_PREFIX),
                );
                return;
            }
        } else {
            if button(46., "link", "relink") {
                s.act(Action::Repo(RepoAction::Relink(id.into())));
                return;
            }
            if button(18., "close", "remove") {
                s.act(Action::Repo(RepoAction::AskRemove(id.into())));
                return;
            }
        }
    } else if !shortcut
        && g.rows
            .iter()
            .any(|&i| s.factory.member(&s.workspaces[i].id).is_some())
        && right + 17. < r.right()
    {
        icons::paint(
            ui.painter(),
            Rect::from_center_size(r.right_center() - vec2(18., 0.), Vec2::splat(12.)),
            "workflow",
            t.c.text_dim,
        );
    }
    list::shortcut(ui, s, t, r, index);
    let resp = match workspace_meta::jump_hint(s, index, "jump_to_project") {
        // The title and badge tooltips take precedence over the jump hint.
        Some(hint) if !own_tip => resp.on_hover_text(hint),
        _ => resp,
    };
    if resp.on_hover_cursor(CursorIcon::Grab).clicked() {
        open_project(s, id.into());
    }
}
