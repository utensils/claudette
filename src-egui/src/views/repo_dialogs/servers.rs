//! After worktree discovery, offer the MCP choices found during Add.
//! Merely opening the dialog must never launch a server.
use super::error_line;
use crate::ui::mascot::Pose;
use crate::{
    backend::settings::agents::mcp,
    i18n::t as tr,
    repo_ops::RepoAction,
    state::{Action, AppState},
    theme::{
        ThemeTokens,
        fonts::{Weight, sans},
    },
    ui::{
        modal::{self, button},
        primitives::{paint_focus_ring, radius, truncated},
    },
};
use claudette::mcp::{McpServer, McpSource};
use egui::{Context, CursorIcon, Rect, ScrollArea, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

fn source(server: &McpServer) -> &'static str {
    match server.source {
        McpSource::UserProjectConfig => "~/.claude.json",
        McpSource::RepoLocalConfig => ".claude.json",
        McpSource::UserGlobalConfig => "user_global_config",
        McpSource::ProjectMcpJson => "project_mcp_json",
        McpSource::Plugin => "plugin",
    }
}

fn row(ui: &mut Ui, t: &ThemeTokens, server: &McpServer, on: bool, enabled: bool) -> bool {
    let width = ui.available_width();
    let source = truncated(
        ui,
        source(server),
        sans(11., Weight::Regular),
        t.c.text_dim,
        (width - 16.) * 0.33,
    );
    let transport = mcp::transport(&server.config).to_uppercase();
    let badge = truncated(
        ui,
        &transport,
        sans(10., Weight::Regular),
        t.c.text_dim,
        54.,
    );
    let max_name = (width - 36. - source.size().x - badge.size().x - 22.).max(1.);
    let mut job = egui::text::LayoutJob::default();
    job.append(
        &server.name,
        0.,
        egui::TextFormat {
            font_id: sans(13., Weight::Medium),
            color: t.c.text_primary,
            line_height: Some(20.),
            ..Default::default()
        },
    );
    job.wrap.max_width = max_name;
    job.wrap.max_rows = 2;
    let name = ui.fonts_mut(|f| f.layout_job(job));
    let height = 35. + name.size().y.max(20.);
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (r, response) = ui.allocate_exact_size(vec2(width, height), sense);
    if response.hovered() {
        ui.painter().rect_filled(r, radius(6.), t.c.hover_bg);
    }
    if response.has_focus() {
        paint_focus_ring(ui.painter(), r, 6., t);
    }
    let inner = r.shrink(8.);
    // The checkbox and its label are a single keyboard stop and click target.
    let p = ui.painter();
    let check = Rect::from_min_size(inner.min + vec2(0., 2.), vec2(12., 12.));
    let fill = if !on {
        t.c.chat_input_bg
    } else if t.dark {
        t.c.selected_bg
    } else {
        t.c.text_primary
    };
    p.rect(
        check,
        radius(3.),
        fill,
        Stroke::new(1., t.c.divider),
        StrokeKind::Inside,
    );
    if on {
        let ink = if t.dark { t.c.text_primary } else { t.c.app_bg };
        crate::ui::icons::paint(p, check.shrink(1.), "check", ink);
    }
    let x = inner.left() + 20.;
    let y = inner.top() + name.size().y * 0.5;
    p.galley(
        pos2(inner.right() - source.size().x, y - source.size().y * 0.5),
        source,
        t.c.text_dim,
    );
    let bg = Rect::from_min_size(
        pos2(x + name.size().x + 6., y - 9.),
        vec2(badge.size().x + 10., 18.),
    );
    p.galley(pos2(x, inner.top()), name, t.c.text_primary);
    p.rect_filled(bg, radius(3.), t.c.selected_bg);
    p.galley(bg.center() - badge.size() * 0.5, badge, t.c.text_dim);
    let detail = truncated(
        ui,
        &mcp::summary(&server.config),
        sans(11., Weight::Regular),
        t.c.text_dim,
        inner.right() - x,
    );
    p.galley(
        pos2(x, inner.bottom() - detail.size().y),
        detail,
        t.c.text_dim,
    );
    enabled
        && response
            .on_hover_cursor(CursorIcon::PointingHand)
            .on_hover_text(&server.name)
            .clicked()
}

pub(crate) enum Choice {
    Toggle(String),
    Save,
    Close,
}

pub(crate) struct Choices<'a> {
    pub servers: &'a [McpServer],
    pub checked: &'a dyn Fn(&str) -> bool,
    pub saving: bool,
    pub error: Option<&'a str>,
    pub loading: bool,
}

/// The same picker is used during Add and when re-detecting in Settings.
/// Keep the title and actions on screen while the body scrolls.
pub(crate) fn picker(ctx: &Context, t: &ThemeTokens, data: Choices<'_>) -> Option<Choice> {
    let (width, height) = modal::bounds(ctx, 420.);
    let mut choice = None;
    let has_servers = !data.servers.is_empty();
    let response = crate::ui::modal::new(egui::Id::unique("repo-mcp-selection"))
        .backdrop_color(t.c.overlay_bg_heavy)
        .frame(modal::frame(t))
        .show(ctx, |ui| {
            ui.set_width((width - 42.).max(1.));
            ui.set_max_height((height - 38.).max(1.));
            ui.spacing_mut().item_spacing = vec2(0., 0.);
            let title = if has_servers {
                "mcp_servers_detected_title"
            } else {
                "mcp_servers_title"
            };
            ui.add(
                egui::Label::new(
                    egui::RichText::new(tr("modals", title))
                        .font(sans(16., Weight::SemiBold))
                        .color(t.c.text_primary)
                        .line_height(Some(22.5)),
                )
                .truncate(),
            );
            ui.add_space(16.);
            ScrollArea::vertical()
                .id_salt(("servers", data.servers.first().map(|s| &s.name)))
                .min_scrolled_height(1.)
                .max_height((height - 122.5).clamp(1., 348.))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    let description = if data.loading {
                        "mcp_servers_detecting"
                    } else if has_servers {
                        "mcp_servers_detected_desc"
                    } else {
                        "mcp_servers_none_found"
                    };
                    if !has_servers && data.error.is_none() {
                        let pose = if data.loading {
                            Pose::Working
                        } else {
                            Pose::Idle
                        };
                        super::mascot_state(ui, t, pose, tr("modals", description));
                    } else if has_servers {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(tr("modals", description))
                                    .font(sans(12., Weight::Regular))
                                    .color(t.c.text_muted)
                                    .line_height(Some(18.)),
                            )
                            .wrap(),
                        );
                    }
                    for (i, server) in data.servers.iter().enumerate() {
                        ui.add_space(if i == 0 { 12. } else { 4. });
                        if row(ui, t, server, (data.checked)(&server.name), !data.saving) {
                            choice = Some(Choice::Toggle(server.name.clone()));
                        }
                    }
                    error_line(ui, t, data.error);
                });
            ui.add_space(16.);
            crate::ui::modal::actions(ui, |ui| {
                ui.spacing_mut().item_spacing.x = 8.;
                let key = if has_servers { "skip" } else { "close" };
                if button(ui, t, tr("common", key), false, !data.saving).clicked() {
                    choice = Some(Choice::Close);
                }
                if has_servers {
                    let key = if data.saving {
                        "mcp_servers_saving"
                    } else {
                        "mcp_servers_confirm"
                    };
                    if modal::primary_button(ui, t, tr("modals", key), !data.saving).clicked() {
                        choice = Some(Choice::Save);
                    }
                }
            });
        });
    if response.should_close() && !data.saving {
        return Some(Choice::Close);
    }
    choice
}

pub(super) fn show(ctx: &Context, t: &ThemeTokens, s: &mut AppState) {
    let Some(dialog) = s.repo_ops.servers.as_mut() else {
        return;
    };
    let action = picker(
        ctx,
        t,
        Choices {
            servers: &dialog.servers,
            checked: &|name| !dialog.excluded.contains(name),
            saving: dialog.saving,
            error: dialog.error.as_deref(),
            loading: false,
        },
    );
    match action {
        Some(Choice::Toggle(name)) => {
            let was_excluded = dialog.excluded.remove(&name);
            if !was_excluded {
                dialog.excluded.insert(name);
            }
        }
        Some(Choice::Save) => s.act(Action::Repo(RepoAction::SaveServers)),
        Some(Choice::Close) => s.act(Action::Repo(RepoAction::CloseServers)),
        None => {}
    }
}
