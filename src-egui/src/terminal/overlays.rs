//! Banners over a terminal tab: the environment still loading and a shell that failed to start

use egui::{CornerRadius, Frame, Margin, Rect, RichText, Stroke, Ui, UiBuilder, pos2, vec2};

use super::pane_tree::PaneId;
use crate::i18n::{t as tr, try_t};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Weight, mono, sans};

/// Draw the loading banner at the top of `rect`; returns what is left.
pub(super) fn env_banner(
    ui: &mut Ui,
    t: &ThemeTokens,
    rect: Rect,
    environment: Option<&crate::env_state::State>,
    ws: &str,
) -> Rect {
    let Some((plugin, seconds)) = environment.and_then(|e| e.progress(ws)) else {
        return rect;
    };
    let message = env_message(plugin, seconds);
    ui.ctx()
        .request_repaint_after(std::time::Duration::from_secs(1));
    let at = Rect::from_min_max(
        rect.min + vec2(12.0, 8.0),
        pos2(rect.right() - 12.0, rect.bottom()),
    );
    let mut child = ui.new_child(UiBuilder::new().max_rect(at));
    let banner = Frame::NONE
        .fill(t.c.accent_bg)
        .stroke(Stroke::new(1.0, t.c.divider))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(12, 8))
        .show(&mut child, |ui| {
            ui.set_width(ui.available_width());
            ui.label(
                RichText::new(message)
                    .font(sans(12.0, Weight::Regular))
                    .color(t.c.text_primary),
            );
        });
    Rect::from_min_max(
        pos2(rect.left(), banner.response.rect.bottom() + 4.0),
        rect.max,
    )
}

fn env_message(plugin: Option<&str>, seconds: u64) -> String {
    let (key, english) = match plugin {
        Some(_) => (
            "terminal_env_overlay_with_plugin",
            "Loading {{plugin}} environment ({{seconds}}s)…",
        ),
        None => (
            "terminal_env_overlay_progress",
            "Preparing workspace environment ({{seconds}}s)…",
        ),
    };
    let plugin = match plugin.unwrap_or_default() {
        "env-nix-devshell" => "nix devshell",
        p => p.strip_prefix("env-").unwrap_or(p),
    };
    crate::i18n::interpolate(
        try_t("settings", key).unwrap_or(english),
        &[("plugin", &plugin), ("seconds", &seconds)],
    )
}

/// The failed-to-start card with its Retry button; true when clicked.
pub(super) fn spawn_error(
    ui: &mut Ui,
    t: &ThemeTokens,
    pane: PaneId,
    rect: Rect,
    error: &str,
) -> bool {
    ui.painter().rect_filled(rect, 0.0, t.c.terminal_bg);
    let at = Rect::from_min_max(rect.min + vec2(12.0, 12.0), rect.max - vec2(12.0, 0.0));
    let mut child = ui.new_child(UiBuilder::new().id_salt(("spawn-error", pane)).max_rect(at));
    child.set_clip_rect(rect.intersect(ui.clip_rect()));
    let mut retry = false;
    Frame::NONE
        .fill(t.c.accent_error_bg)
        .stroke(Stroke::new(1.0, t.c.accent_error_border))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(Margin::symmetric(12, 10))
        .show(&mut child, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 6.0;
            let line = |text: &str, weight, color: egui::Color32| {
                RichText::new(text).font(mono(12.0, weight)).color(color)
            };
            let fg = t.c.text_primary;
            ui.label(line(
                tr("chat", "terminal_failed_to_start"),
                Weight::SemiBold,
                fg,
            ));
            ui.label(line(error, Weight::Regular, fg.gamma_multiply(0.85)));
            let button = egui::Button::new(
                RichText::new(tr("common", "retry"))
                    .font(sans(11.0, Weight::SemiBold))
                    .color(t.c.on_accent),
            )
            .fill(t.c.accent_primary)
            .stroke(Stroke::NONE);
            retry = ui.add(button).clicked();
        });
    retry
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_banner_names_the_plugin() {
        assert_eq!(
            env_message(Some("env-direnv"), 3),
            "Loading direnv environment (3s)…"
        );
        assert_eq!(
            env_message(Some("env-nix-devshell"), 12),
            "Loading nix devshell environment (12s)…"
        );
        assert_eq!(
            env_message(None, 0),
            "Preparing workspace environment (0s)…"
        );
    }
}
