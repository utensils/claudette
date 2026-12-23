//! The full Usage panel: Claude, Codex and Antigravity plan usage plus
//! the per-model token and cost breakdown. Keep the underlying pane
//! mounted while the user checks usage.
//!
//! Plan readings happen when the panel opens (`Action::OpenUsage`) and on
//! Refresh, never on a timer: Codex and Antigravity readings spawn CLIs.

pub(super) mod breakdown;
mod cards;
pub(crate) use cards::{Band, CLAUDE_USAGE_URL, band, bucket_list};

use egui::{Align, Layout, ScrollArea, Ui, vec2};

use crate::backend::Command;
use crate::i18n::t as tr;
use crate::state::AppState;
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, sans};
use crate::ui::primitives::radius;

const NS: &str = "settings";

pub fn open(s: &mut AppState) {
    if !s.usage.open {
        s.usage.open = true;
        s.usage.scroll_to_top = true;
        s.send(Command::LoadUsage { force: false });
        let cmd = s.usage.breakdown.request();
        s.send(Command::Metrics(cmd));
    }
}

/// Refresh: re-read every provider (bypassing the CLI caches) and the
/// breakdown.
pub fn refresh(s: &mut AppState) {
    s.send(Command::LoadUsage { force: true });
    let cmd = s.usage.breakdown.request();
    s.send(Command::Metrics(cmd));
}

pub fn show(ctx: &egui::Context, t: &ThemeTokens, s: &mut AppState) {
    if !s.usage.open {
        return;
    }
    let (width, height) = crate::ui::modal::bounds(ctx, 640.);
    let width = width - 2.;
    let modal = crate::ui::modal::new(egui::Id::unique("usage-modal"))
        .backdrop_color(t.c.overlay_bg_heavy)
        .frame(
            egui::Frame::NONE
                .fill(t.c.app_bg)
                .stroke(egui::Stroke::new(1., t.c.sidebar_border))
                .corner_radius(radius(t.radii.xl))
                .shadow(t.shadow_lg.to_egui()),
        )
        .show(ctx, |ui| {
            ui.set_width(width);
            ui.set_max_height(height - 2.);
            ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
            let header = egui::Frame::NONE
                .inner_margin(egui::Margin {
                    left: 20,
                    right: 20,
                    top: 16,
                    bottom: 0,
                })
                .show(ui, |ui| {
                    ui.set_min_height(23.);
                    ui.label(
                        egui::RichText::new(tr(NS, "usage_title"))
                            .font(sans(16., Weight::SemiBold))
                            .color(t.c.text_primary),
                    );
                });
            let mut scroll = ScrollArea::vertical().id_salt("usage-scroll");
            if std::mem::take(&mut s.usage.scroll_to_top) {
                scroll = scroll.vertical_scroll_offset(0.);
            }
            scroll
                .max_height((height - header.response.rect.height() - 2.).max(80.))
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    egui::Frame::NONE
                        .inner_margin(egui::Margin {
                            left: 20,
                            right: 20,
                            top: 16,
                            bottom: 20,
                        })
                        .show(ui, |ui| {
                            ui.set_width(width - 40.);
                            ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
                            toolbar(ui, s, t);
                            for p in s.usage.providers() {
                                ui.add_space(16.);
                                cards::card(ui, s, t, p);
                            }
                            ui.add_space(16.);
                            breakdown::show(ui, s, t);
                        });
                });
        });
    if modal.should_close() {
        s.usage.open = false;
    }
}

/// `.toolbar`: subtitle | Refresh.
fn toolbar(ui: &mut Ui, s: &mut AppState, t: &crate::theme::ThemeTokens) {
    ui.horizontal(|ui| {
        ui.set_width(ui.available_width());
        let refresh_w = 120.0;
        ui.allocate_ui_with_layout(
            vec2(ui.available_width() - refresh_w - 12.0, 26.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(tr(NS, "usage_panel_subtitle"))
                            .font(sans(12.0, Weight::Regular))
                            .color(t.c.text_dim),
                    )
                    .wrap(),
                );
            },
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if cards::refresh_button(ui, t, tr(NS, "usage_panel_refresh")).clicked() {
                refresh(s);
            }
        });
    });
}
