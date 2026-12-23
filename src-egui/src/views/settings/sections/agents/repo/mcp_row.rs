//! RepoSettings .mcpRow. Wrap the trailing actions as a unit and give
//! full server names and diagnostics hover text, including on small windows.
use super::super::net_ui;
use crate::backend::settings::agents::ops::RepositoryMcpServer;
use crate::state::AppState;
use crate::theme::fonts::{Weight, sans};
use crate::ui::primitives::{plugin_switch, truncated};
use crate::views::Cx;
use crate::views::settings::sections::workspace::kit;
use egui::{Align, Frame, Layout, Margin, Sense, Ui, vec2};

pub(super) fn show(
    ui: &mut Ui,
    s: &mut AppState,
    cx: &Cx,
    repo_id: &str,
    server: &RepositoryMcpServer,
) -> bool {
    let t = cx.t;
    let c = &t.c;
    let name = server.name.as_str();
    let (dot, status, error) = net_ui::mcp_dot(s, t, repo_id, name);
    let enabled = server.enabled;
    let failed = enabled && status == "failed";
    let m = &s.settings_ui.agents.net.mcp;
    let toggling = m.toggling.contains(&(repo_id.to_string(), name.to_owned()));
    let busy = m.validating.contains(repo_id) || toggling;
    let label = crate::i18n::t("settings", "repo_mcp_reconnect");
    let controls = 36.
        + if failed {
            ui.painter()
                .layout_no_wrap(label.into(), sans(11., Weight::Regular), c.text_primary)
                .size()
                .x
                + 24.
        } else {
            0.
        };
    let mut toggle = false;
    let mut reconnect = false;
    let bg = ui.painter().add(egui::Shape::Noop);
    let rect = Frame::NONE
        .inner_margin(Margin::symmetric(8, 6))
        .show(ui, |ui| {
            let width = ui.available_width();
            ui.set_min_width(width);
            ui.spacing_mut().interact_size.y = 20.;
            ui.spacing_mut().item_spacing = vec2(6., 4.);
            ui.horizontal_wrapped(|ui| {
                let (rect, resp) = ui.allocate_exact_size(vec2(8., 8.), Sense::hover());
                ui.painter().circle_filled(
                    rect.center(),
                    4.,
                    if enabled { dot } else { c.text_faint },
                );
                resp.on_hover_text(if enabled { status.as_str() } else { "disabled" });
                let color = if enabled { c.text_primary } else { c.text_dim };
                let text = truncated(ui, name, sans(13., Weight::Medium), color, width - 86.);
                ui.add(egui::Label::new(text).selectable(false))
                    .on_hover_text(name);
                Frame::NONE
                    .inner_margin(Margin::symmetric(5, 1))
                    .fill(c.selected_bg)
                    .corner_radius(3.)
                    .show(ui, |ui| {
                        ui.label(
                            egui::RichText::new(
                                super::transport(&server.config_json).to_uppercase(),
                            )
                            .font(sans(10., Weight::Regular))
                            .extra_letter_spacing(0.5)
                            .line_height(Some(15.5))
                            .color(c.text_dim),
                        );
                    });
                if failed && let Some(error) = error {
                    let short: String = error.chars().take(40).collect();
                    let text = truncated(
                        ui,
                        &short,
                        sans(11., Weight::Regular),
                        c.status_stopped,
                        200_f32.min(width),
                    );
                    ui.add(egui::Label::new(text)).on_hover_text(error);
                }
                let free = ui.available_size_before_wrap().x;
                let slot = if free >= controls { free } else { width };
                ui.allocate_ui_with_layout(
                    vec2(slot, 20.),
                    Layout::right_to_left(Align::Center).with_main_wrap(true),
                    |ui| {
                        let key = if enabled {
                            "repo_mcp_disable_aria"
                        } else {
                            "repo_mcp_enable_aria"
                        };
                        let aria = crate::i18n::tf("settings", key, &[("name", &name)]);
                        let switch = ui.add_enabled_ui(!toggling, |ui| {
                            crate::views::settings::a11y::switch(ui, &aria, enabled, |ui| {
                                plugin_switch(ui, t, enabled)
                            })
                        });
                        toggle = switch.inner;
                        switch.response.on_hover_text(aria);
                        if failed {
                            reconnect = ui
                                .add_enabled_ui(!busy, |ui| kit::small_btn(ui, t, label))
                                .inner
                                .clicked();
                        }
                    },
                );
            });
        })
        .response
        .rect;
    if ui.rect_contains_pointer(rect) {
        ui.painter()
            .set(bg, egui::Shape::rect_filled(rect, 4., c.hover_bg));
    }
    if reconnect {
        net_ui::reconnect(s, repo_id, name);
    }
    toggle
}
