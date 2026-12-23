//! What the `+` adds to a message, and the repository's
//! MCP servers with their switches.
use super::*;
use crate::backend::settings::agents::net::NetCmd;
use crate::backend::settings::agents::ops::RepositoryMcpServer;
use crate::backend::settings::{SettingsCmd, agents::Cmd};
use crate::i18n::{t as tr, tf};
use crate::ui::primitives::{plugin_switch, truncated};
use crate::views::settings::sections::agents::{net_ui, repo::source_label};

/// `min-width: 260px` less the padding and border.
const WIDTH: f32 = 250.;

pub(super) fn show(resp: &Response, s: &mut AppState, t: &ThemeTokens, ws: &str, cs: &str) {
    if resp.clicked() && !egui::Popup::is_id_open(&resp.ctx, egui::Popup::default_response_id(resp))
    {
        detect(s, ws);
    }
    egui::Popup::menu(resp)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
        .align(egui::RectAlign::TOP_START)
        .gap(6.)
        .frame(
            Frame::NONE
                .inner_margin(4.)
                .fill(t.c.sidebar_bg)
                .stroke(Stroke::new(1., t.c.sidebar_border))
                .corner_radius(10.)
                .shadow(t.shadow_lg.to_egui()),
        )
        .show(|ui| {
            ui.set_width(WIDTH.min(ui.ctx().content_rect().width() - 34.));
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            egui::ScrollArea::vertical()
                .max_height((resp.rect.top() - 60.).max(80.))
                .show(ui, |ui| rows(ui, s, t, ws, cs));
        });
}

/// Look for servers again, as each opening of the menu does.
fn detect(s: &mut AppState, ws: &str) {
    if crate::backend::remote::ids::is_remote(ws) {
        return;
    }
    if let Some(repo) = s.workspace(ws).map(|w| w.repository_id.clone()) {
        let cmd = Cmd::Net(NetCmd::FollowMcps(repo));
        s.send(crate::backend::Command::Settings(SettingsCmd::Agents(cmd)));
    }
}

fn rows(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens, ws: &str, cs: &str) {
    let remote = crate::backend::remote::ids::is_remote(ws);
    let why = |key| remote.then(|| tr("chat", key));
    let ink = t.c.text_primary;
    let files = Item {
        icon: "attach",
        label: tr("chat", "add_files"),
        size: 13.,
        ink,
        disabled: why("attachments_not_supported"),
    };
    if files.show(ui, t) {
        s.act(Action::PickAttachments(cs.to_string()));
        ui.close();
    }
    let directory = Item {
        icon: "folder-new",
        label: tr("chat", "add_directory"),
        size: 13.,
        ink,
        disabled: why("add_directory_remote_unsupported"),
    };
    if directory.show(ui, t) {
        let worktree = s
            .workspace(ws)
            .and_then(|w| w.worktree_path.clone())
            .unwrap_or_default();
        s.send(crate::backend::Command::SessionDirs {
            chat_session_id: cs.to_string(),
            worktree,
            op: crate::backend::DirOp::Pick,
        });
        ui.close();
    }
    // A paired machine keeps its own servers.
    if remote {
        return;
    }
    let Some(repo) = s.workspace(ws).map(|w| w.repository_id.clone()) else {
        return;
    };
    let known = s.settings_ui.agents.net.mcp.rows.get(&repo);
    for (source, servers) in by_source(known.map_or(&[], Vec::as_slice)) {
        divider(ui, t);
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 24.), Sense::hover());
        let font = sans(Type::Micro.size(), Weight::Medium);
        let g = truncated(
            ui,
            source_label(&source),
            font,
            t.c.text_dim,
            r.width() - 20.,
        );
        ui.painter().galley(
            pos2(r.left() + 10., r.center().y - g.size().y / 2.),
            g,
            t.c.text_dim,
        );
        for server in servers {
            connector(ui, s, t, &repo, server);
        }
    }
    divider(ui, t);
    let manage = Item {
        icon: "settings",
        label: tr("chat", "manage_connectors"),
        size: 12.,
        ink: t.c.text_dim,
        disabled: None,
    };
    if manage.show(ui, t) {
        ui.close();
        crate::views::settings::open_at(s, &format!("repo:{repo}"));
    }
}

/// Servers grouped by where they were found, in the order they came.
fn by_source(rows: &[RepositoryMcpServer]) -> Vec<(String, Vec<RepositoryMcpServer>)> {
    let mut out: Vec<(String, Vec<RepositoryMcpServer>)> = Vec::new();
    for row in rows {
        match out.iter_mut().find(|(source, _)| *source == row.source) {
            Some((_, list)) => list.push(row.clone()),
            None => out.push((row.source.clone(), vec![row.clone()])),
        }
    }
    out
}

fn divider(ui: &mut Ui, t: &ThemeTokens) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 9.), Sense::hover());
    let line = Rect::from_center_size(r.center(), vec2(r.width(), 1.));
    ui.painter().rect_filled(line, 0., t.c.divider);
}

/// `.menuItem`: a 16px icon, 8px and the label in a 32px row.
struct Item<'a> {
    icon: &'a str,
    label: &'a str,
    size: f32,
    ink: Color32,
    /// Why it can't be used.
    disabled: Option<&'a str>,
}

impl Item<'_> {
    fn show(self, ui: &mut Ui, t: &ThemeTokens) -> bool {
        let sense = if self.disabled.is_some() {
            Sense::hover()
        } else {
            Sense::click()
        };
        let (r, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 32.), sense);
        let fade = if self.disabled.is_some() { 0.4 } else { 1. };
        let hot = self.disabled.is_none() && (resp.hovered() || resp.has_focus());
        if hot {
            ui.painter().rect_filled(r, 7., t.c.hover_bg);
        }
        let ink = if hot { t.c.text_primary } else { self.ink };
        let cy = r.center().y;
        let at = Rect::from_center_size(pos2(r.left() + 18., cy), Vec2::splat(14.));
        icons::paint(
            ui.painter(),
            at,
            self.icon,
            t.c.text_muted.gamma_multiply(fade),
        );
        let font = sans(self.size, Weight::Regular);
        let ink = ink.gamma_multiply(fade);
        let g = truncated(ui, self.label, font, ink, r.width() - 44.);
        ui.painter()
            .galley(pos2(r.left() + 34., cy - g.size().y / 2.), g, ink);
        let enabled = self.disabled.is_none();
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::MenuItem, enabled, self.label));
        match self.disabled {
            Some(why) => {
                resp.on_hover_text(why);
                false
            }
            None => resp
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked(),
        }
    }
}

/// `.serverRow`: its state, its name (a failed one retries) and a switch.
fn connector(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    repo: &str,
    server: RepositoryMcpServer,
) {
    let (dot, status, error) = net_ui::mcp_dot(s, t, repo, &server.name);
    let failed = status == "failed";
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.), Sense::hover());
    if ui.rect_contains_pointer(r) {
        ui.painter().rect_filled(r, 7., t.c.hover_bg);
    }
    let cy = r.center().y;
    let switch = Rect::from_min_size(pos2(r.right() - 46., cy - 10.), vec2(36., 20.));
    ui.painter()
        .circle_filled(pos2(r.left() + 14., cy), 4., dot);
    let ink = if server.enabled {
        t.c.text_primary
    } else {
        t.c.text_dim
    };
    let retry = failed.then(|| {
        let font = sans(10., Weight::Regular);
        ui.painter()
            .layout_no_wrap(tr("chat", "mcp_retry").into(), font, t.c.status_stopped)
    });
    let hint = retry.as_ref().map_or(0., |g| g.size().x + 12.);
    let left = r.left() + 26.;
    let room = switch.left() - 8. - left - hint;
    let name = truncated(ui, &server.name, sans(13., Weight::Regular), ink, room);
    let (w, cut) = (name.size().x, name.elided);
    let at = pos2(left, cy - name.size().y / 2.);
    let info = Rect::from_min_max(
        pos2(r.left() + 10., r.top() + 5.),
        pos2(left + w + hint, r.bottom() - 5.),
    );
    let sense = if failed {
        Sense::click()
    } else {
        Sense::hover()
    };
    let resp = ui.interact(info, ui.scope_id().with(("mcp", &server.id)), sense);
    if failed && resp.hovered() {
        let y = at.y + name.size().y - 2.;
        ui.painter().hline(left..=left + w, y, Stroke::new(1., ink));
    }
    ui.painter().galley(at, name, ink);
    if let Some(g) = retry {
        let at = pos2(left + w + 12., cy - g.size().y / 2.);
        ui.painter().galley(at, g, t.c.status_stopped);
    }
    if failed {
        let error = error.unwrap_or_else(|| tr("chat", "mcp_unknown_error").into());
        let tip = tf("chat", "mcp_reconnect_aria", &[("error", &error)]);
        let resp = resp
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(tip);
        if resp.clicked() {
            net_ui::reconnect(s, repo, &server.name);
        }
    } else if cut {
        resp.on_hover_text(server.name.as_str());
    }
    let toggling = &s.settings_ui.agents.net.mcp.toggling;
    let busy = toggling.contains(&(repo.to_string(), server.name.clone()));
    let mut child = ui.new_child(egui::UiBuilder::new().id_salt(&server.id).max_rect(switch));
    let shown = child.add_enabled_ui(!busy, |ui| plugin_switch(ui, t, server.enabled));
    let key = if server.enabled {
        "mcp_disable_aria"
    } else {
        "mcp_enable_aria"
    };
    let tip = tf("chat", key, &[("name", &server.name)]);
    shown.response.on_hover_text(tip);
    if shown.inner {
        net_ui::toggle(s, repo, server.id, server.name, !server.enabled);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn servers_group_by_source_in_first_seen_order() {
        let row = |name: &str, source: &str| RepositoryMcpServer {
            id: name.into(),
            repository_id: "r".into(),
            name: name.into(),
            config_json: "{}".into(),
            source: source.into(),
            created_at: String::new(),
            enabled: true,
        };
        let rows = [
            row("a", "project_mcp_json"),
            row("b", "plugin"),
            row("c", "project_mcp_json"),
        ];
        let groups: Vec<(String, Vec<String>)> = by_source(&rows)
            .into_iter()
            .map(|(source, list)| (source, list.into_iter().map(|r| r.name).collect()))
            .collect();
        assert_eq!(groups[0].0, "project_mcp_json");
        assert_eq!(groups[0].1, ["a", "c"]);
        assert_eq!(groups[1].1, ["b"]);
    }
}
