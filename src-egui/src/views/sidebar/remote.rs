//! "Nearby" (unpaired servers on the network) and the paired machines with
//! their repositories and workspaces.
use egui::{Align2, Color32, CursorIcon, Rect, Response, Sense, Ui, Vec2, pos2, vec2};

use claudette::model::WorkspaceStatus;

use super::list::toggle;
use super::prefs;
use crate::i18n::t as tr;
use crate::state::{Action, AppState};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::agent_status::{self, AgentState, GlyphSize};
use crate::ui::icons;
use crate::ui::primitives::{divider, radius, text_font, truncated};
use crate::views::Cx;
use crate::views::remote::{RemoteAction, is_own};
use crate::views::settings::sections::agents::repo_icon;
use crate::workspace_ops::WsAction;

const HEADER_H: f32 = 30.;
const ROW_H: f32 = 44.;

/// A trailing `.iconBtn`.
#[derive(Clone, Copy)]
enum Mark {
    Icon(&'static str),
    Text(&'static str),
}

struct Button {
    mark: Mark,
    title: &'static str,
    opacity: f32,
    enabled: bool,
}

impl Button {
    fn new(mark: Mark, title: &'static str) -> Self {
        Self {
            mark,
            title,
            opacity: 1.,
            enabled: true,
        }
    }
}

/// Buttons from the trailing edge inwards, shown while the row is hovered.
/// Returns the clicked one and the space they take.
fn buttons(ui: &mut Ui, t: &ThemeTokens, row: Rect, list: &[Button]) -> (Option<usize>, f32) {
    let mut right = row.right() - 8.;
    let mut clicked = None;
    for (i, b) in list.iter().enumerate() {
        let color = |hot: bool| if hot { t.c.text_primary } else { t.c.text_dim };
        let font = sans(11., Weight::Regular);
        let width = match b.mark {
            Mark::Icon(_) => 22.,
            Mark::Text(s) => {
                let g = ui
                    .painter()
                    .layout_no_wrap(s.into(), font.clone(), Color32::PLACEHOLDER);
                g.size().x + 8.
            }
        };
        let rect =
            Rect::from_center_size(pos2(right - width / 2., row.center().y), vec2(width, 18.));
        right -= width;
        let sense = if b.enabled {
            Sense::click()
        } else {
            Sense::hover()
        };
        let resp = ui.interact(rect, ui.auto_id_with(("remote-button", i, b.title)), sense);
        let hot = b.enabled && resp.hovered();
        if hot {
            ui.painter().rect_filled(rect, radius(4.), t.c.hover_bg);
        }
        let color = color(hot).gamma_multiply(b.opacity);
        match b.mark {
            Mark::Icon(name) => icons::paint(
                ui.painter(),
                Rect::from_center_size(rect.center(), Vec2::splat(14.)),
                name,
                color,
            ),
            Mark::Text(s) => {
                ui.painter()
                    .text(rect.center(), Align2::CENTER_CENTER, s, font, color);
            }
        }
        if resp
            .on_hover_text(b.title)
            .on_hover_cursor(CursorIcon::PointingHand)
            .clicked()
        {
            clicked = Some(i);
        }
    }
    (clicked, row.right() - right)
}

/// A row inside the list's 8px side padding, washed while hovered.
fn row(ui: &mut Ui, t: &ThemeTokens, id: &str, height: f32, selected: bool) -> (Response, bool) {
    let (full, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let rect = full.shrink2(vec2(8., 0.));
    let resp = ui.interact(rect, ui.scope_id().with(("remote-row", id)), Sense::click());
    let hovered = ui.rect_contains_pointer(rect);
    if selected || hovered {
        let bg = if selected {
            t.c.selected_bg
        } else {
            t.c.hover_bg
        };
        let r = if height == ROW_H { t.radii.md } else { 6. };
        ui.painter().rect_filled(rect, radius(r), bg);
    }
    (resp, hovered)
}

fn paint_text(
    ui: &mut Ui,
    resp: &Response,
    s: &str,
    font: egui::FontId,
    color: Color32,
    at: egui::Pos2,
    width: f32,
) -> f32 {
    let g = truncated(ui, s, font, color, width.max(8.));
    if g.elided {
        resp.clone().on_hover_text(s);
    }
    let w = g.size().x;
    ui.painter()
        .galley(at - vec2(0., g.size().y / 2.), g, color);
    w
}

/// `.wsInfo`: the name over its meta line.
fn info(ui: &mut Ui, t: &ThemeTokens, resp: &Response, name: &str, line: &str, right: f32) {
    let left = resp.rect.left() + 48.;
    let (y, width) = (resp.rect.center().y, right - left);
    let font = sans(Type::BodyStrong.size(), Weight::Medium);
    let dy = if line.is_empty() { 0. } else { 8.5 };
    let at = pos2(left, y - dy);
    paint_text(ui, resp, name, font, t.c.text_primary, at, width);
    if !line.is_empty() {
        let font = mono(11.5, Weight::Regular);
        let at = pos2(left, y + 9.);
        paint_text(ui, resp, line, font, t.c.text_dim, at, width);
    }
}

fn dot(ui: &Ui, center: egui::Pos2, color: Color32) {
    ui.painter().circle_filled(center, 3., color);
}

pub(super) fn show(ui: &mut Ui, s: &mut AppState, cx: &Cx) {
    let t = cx.t;
    let own = s.remote.host.cert_fingerprint.clone().unwrap_or_default();
    let nearby: Vec<_> = s
        .remote
        .discovered
        .iter()
        // Not this machine's own advertisement while sharing.
        .filter(|d| !d.is_paired && !is_own(&own, &d.cert_fingerprint_prefix))
        .cloned()
        .collect();
    if !nearby.is_empty() {
        divider(ui, t.c.divider);
        let (resp, _) = row(ui, t, "nearby", HEADER_H, false);
        ui.painter().text(
            resp.rect.left_center() + vec2(8., 0.),
            Align2::LEFT_CENTER,
            tr("sidebar", "nearby_section"),
            sans(Type::Caption.size(), Weight::Medium),
            t.c.text_muted.gamma_multiply(0.7),
        );
        for d in nearby {
            let name = if d.name.is_empty() { &d.host } else { &d.name };
            let key = format!("{}:{}", d.host, d.port);
            let (resp, hovered) = row(ui, t, &key, ROW_H, false);
            dot(ui, resp.rect.left_center() + vec2(31., 0.), t.c.status_idle);
            let mut taken = 8.;
            if hovered {
                let title = tr("sidebar", "workspace_connect");
                let connect = [Button::new(Mark::Text(title), title)];
                let (clicked, width) = buttons(ui, t, resp.rect, &connect);
                taken = width;
                if clicked.is_some() {
                    s.act(Action::Remote(RemoteAction::OpenPair(d.clone())));
                }
            }
            info(ui, t, &resp, name, &d.host, resp.rect.right() - taken);
        }
    }
    if s.remote.saved.is_empty() {
        return;
    }
    divider(ui, t.c.divider);
    if let Some(error) = s.remote.connect_error.clone() {
        egui::Frame::NONE
            .inner_margin(egui::Margin::symmetric(20, 4))
            .show(ui, |ui| {
                let font = sans(11., Weight::Regular);
                ui.add(egui::Label::new(text_font(error, font, t.c.status_stopped)).wrap());
            });
    }
    for conn in s.remote.saved.clone() {
        machine(ui, s, t, &conn.id, &conn.name);
        ui.add_space(4.);
    }
}

fn machine(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, id: &str, name: &str) {
    let active = s.remote.active.contains(id);
    let connecting = s.remote.connecting.contains(id);
    let reconnecting = s.remote.reconnecting(id);
    let (resp, hovered) = row(ui, t, id, HEADER_H, false);
    let status = if connecting || reconnecting {
        t.c.status_idle
    } else if active {
        t.c.status_running
    } else {
        t.c.status_stopped
    };
    let center = resp.rect.left_center() + vec2(15., 0.);
    dot(ui, center, status.gamma_multiply(0.8));
    let mut taken = 8.;
    if hovered {
        let mut list = Vec::new();
        let mut acts = Vec::new();
        let own = |mark, key, opacity, enabled| Button {
            opacity,
            enabled,
            ..Button::new(mark, tr("sidebar", key))
        };
        if reconnecting && !connecting {
            list.push(own(Mark::Text("…"), "remote_cancel_reconnect", 0.5, true));
            acts.push(RemoteAction::Disconnect(id.into()));
        } else if connecting {
            list.push(own(Mark::Text("…"), "workspace_connecting", 0.5, false));
            acts.push(RemoteAction::Connect(id.into()));
        } else if active {
            list.push(own(Mark::Text("×"), "workspace_disconnect", 1., true));
            acts.push(RemoteAction::Disconnect(id.into()));
        } else {
            list.push(own(Mark::Text("→"), "workspace_connect", 1., true));
            acts.push(RemoteAction::Connect(id.into()));
        }
        if !active && !connecting {
            list.push(own(Mark::Icon("close"), "remote_remove", 0.5, true));
            acts.push(RemoteAction::Remove(id.into()));
        }
        let (clicked, width) = buttons(ui, t, resp.rect, &list);
        taken = width;
        if let Some(i) = clicked {
            s.act(Action::Remote(acts.swap_remove(i)));
        }
    }
    let left = resp.rect.left() + 28.;
    paint_text(
        ui,
        &resp,
        name,
        sans(Type::Caption.size(), Weight::Medium),
        t.c.text_muted.gamma_multiply(0.8),
        pos2(left, resp.rect.center().y),
        resp.rect.right() - taken - left,
    );
    if !active {
        return;
    }
    let repos: Vec<(String, String, Option<String>)> = s
        .remotes
        .machine(id)
        .into_iter()
        .flat_map(|m| &m.repositories)
        .map(|r| (r.id.clone(), r.name.clone(), r.icon.clone()))
        .collect();
    if repos.is_empty() {
        let (resp, _) = row(ui, t, "no-repositories", ROW_H, false);
        let at = resp.rect.left_center() + vec2(24., 0.);
        ui.painter().text(
            at,
            Align2::LEFT_CENTER,
            tr("sidebar", "no_remote_repos"),
            sans(Type::BodyStrong.size(), Weight::Medium),
            t.c.text_primary.gamma_multiply(0.5),
        );
    }
    for (id, name, icon) in repos {
        repo(ui, s, t, &id, &name, icon.as_deref());
    }
}

fn repo(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, id: &str, name: &str, icon: Option<&str>) {
    let rows: Vec<(String, String, String, AgentState)> = s
        .remotes
        .active_workspaces()
        .filter(|w| w.repository_id == id && w.status == WorkspaceStatus::Active)
        .map(|w| {
            let state = s.workspace_state(w);
            (w.id.clone(), w.name.clone(), w.branch_name.clone(), state)
        })
        .collect();
    let collapsed = s.collapsed_repos.contains(id);
    let (resp, hovered) = row(ui, t, id, HEADER_H, false);
    let caret = Rect::from_center_size(resp.rect.left_center() + vec2(19., 0.), Vec2::splat(14.));
    crate::ui::icons::text_chevron(ui.painter(), caret, collapsed, t.c.text_dim);
    let mut left = caret.right() + 6.;
    if let Some(icon) = icon {
        let r = Rect::from_center_size(pos2(left + 7., resp.rect.center().y), Vec2::splat(14.));
        repo_icon::paint(ui.painter(), r, icon, t.c.text_primary);
        left += 22.;
    }
    let mut taken = 8.;
    let mut create = false;
    if hovered {
        let add = Button {
            enabled: !s.remotes.busy.contains(id),
            ..Button::new(Mark::Icon("add"), tr("sidebar", "new_workspace_remote"))
        };
        let (clicked, width) = buttons(ui, t, resp.rect, &[add]);
        taken = width;
        create = clicked.is_some();
    }
    let y = resp.rect.center().y;
    let right = resp.rect.right() - taken;
    let running = rows
        .iter()
        .filter(|(.., state)| *state == AgentState::Running)
        .count();
    let font = sans(Type::BodyStrong.size(), Weight::SemiBold);
    let reserve = if running > 0 { 20. } else { 0. };
    let at = pos2(left, y);
    let width = paint_text(
        ui,
        &resp,
        name,
        font,
        t.c.text_primary,
        at,
        right - left - reserve,
    );
    if running > 0 {
        ui.painter().text(
            pos2(left + width + 6., y),
            Align2::LEFT_CENTER,
            running.to_string(),
            mono(11.5, Weight::Regular),
            t.c.text_dim,
        );
    }
    if create {
        s.act(Action::Remote(RemoteAction::CreateWorkspace(id.into())));
    } else if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
        toggle(&mut s.collapsed_repos, id);
        prefs::save(s);
    }
    if !collapsed {
        for (id, name, branch, state) in rows {
            workspace(ui, s, t, &id, &name, &branch, state);
        }
    }
}

fn workspace(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    id: &str,
    name: &str,
    branch: &str,
    state: AgentState,
) {
    let selected = s.selected_workspace.as_deref() == Some(id);
    let (resp, hovered) = row(ui, t, id, ROW_H, selected);
    if s.sidebar.reveal.as_deref() == Some(id) {
        s.sidebar.reveal = None;
        resp.scroll_to_me(None);
    }
    crate::ui::menu::context(&resp, t, |ui| menu(ui, s, t, id));
    let glyph = Rect::from_center_size(resp.rect.left_center() + vec2(31., 0.), Vec2::splat(14.));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(glyph).layout(
        egui::Layout::centered_and_justified(egui::Direction::LeftToRight),
    ));
    agent_status::agent_status(&mut child, t, state, GlyphSize::X1).on_hover_text(state.label());
    let mut taken = 8.;
    let mut archive = false;
    if hovered {
        let button = Button {
            enabled: !s.remotes.busy.contains(id),
            ..Button::new(Mark::Icon("archive"), tr("sidebar", "archive_workspace"))
        };
        let (clicked, width) = buttons(ui, t, resp.rect, &[button]);
        taken = width;
        archive = clicked.is_some();
    }
    info(ui, t, &resp, name, branch, resp.rect.right() - taken);
    if archive {
        s.act(Action::Remote(RemoteAction::ArchiveWorkspace(id.into())));
    } else if resp.on_hover_cursor(CursorIcon::PointingHand).clicked() {
        s.act(Action::SelectWorkspace(id.into()));
    }
}

/// `buildWorkspaceContextMenuItems` with `remote: true`.
fn menu(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, id: &str) {
    let item = |ui: &mut Ui, key, icon| {
        let label = tr("sidebar", key);
        let row = crate::ui::menu::Item {
            label,
            icon,
            ..Default::default()
        };
        crate::ui::menu::item(ui, t, row)
    };
    if item(ui, "context_mark_as_unread", "mail") {
        s.act(Action::Workspace(WsAction::MarkUnread(id.into())));
        ui.close();
    }
    crate::ui::menu::separator(ui);
    if item(ui, "archive_workspace", "archive") {
        s.act(Action::Remote(RemoteAction::ArchiveWorkspace(id.into())));
        ui.close();
    }
}
