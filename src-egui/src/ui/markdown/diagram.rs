//! ```mermaid fences. Where nothing can draw one, the
//! source shows as any other code.

use egui::{Color32, CornerRadius, Frame, Margin, Rect, Stroke, Ui, pos2, vec2};

use super::super::primitives::label;
use crate::i18n::t as tr;
use crate::theme::ThemeTokens;
use crate::webview::{Diagram, Look, diagram};

pub const LANG: &str = "mermaid";

/// Returns `false` when the caller should draw the source.
pub fn show(ui: &mut Ui, t: &ThemeTokens, source: &str) -> bool {
    let look = Look {
        dark: t.dark,
        background: t.c.app_bg,
    };
    let framed = |stroke: Color32, pad: Margin| {
        Frame::NONE
            .stroke(Stroke::new(1., stroke))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(pad)
    };
    match diagram(ui.ctx(), source, look) {
        Diagram::Unsupported => return false,
        Diagram::Drawn(picture, size) => {
            framed(t.c.divider, Margin::same(16)).show(ui, |ui| {
                let width = ui.available_width();
                let fit = (width / size.x).min(1.);
                let (row, _) =
                    ui.allocate_exact_size(vec2(width, size.y * fit), egui::Sense::hover());
                let at = Rect::from_center_size(row.center(), size * fit);
                let uv = Rect::from_min_max(pos2(0., 0.), pos2(1., 1.));
                ui.painter().image(picture.id(), at, uv, Color32::WHITE);
            });
        }
        Diagram::Drawing => {
            framed(t.c.divider, Margin::symmetric(16, 12)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                let words = tr("chat", "mermaid_rendering");
                label(
                    ui,
                    egui::RichText::new(words).size(13.).color(t.c.text_muted),
                );
            });
        }
        Diagram::Failed(why) => {
            framed(t.c.accent_error_border, Margin::symmetric(16, 12))
                .fill(t.c.accent_error_bg)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    failed(ui, t, source, &why);
                });
        }
    }
    true
}

fn failed(ui: &mut Ui, t: &ThemeTokens, source: &str, why: &str) {
    use crate::theme::fonts::{Weight, mono, sans};
    let head = egui::RichText::new(tr("chat", "mermaid_failed"))
        .font(sans(12., Weight::SemiBold))
        .color(t.c.diff_removed_text);
    label(ui, head);
    ui.add_space(8.);
    let words = |s: &str, c: Color32| {
        egui::RichText::new(s)
            .font(mono(12., Weight::Regular))
            .color(c)
    };
    Frame::NONE
        .fill(t.c.hover_bg_subtle)
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(egui::Label::new(words(source, t.c.text_primary)).wrap());
        });
    if !why.is_empty() {
        ui.add_space(8.);
        ui.add(egui::Label::new(words(why, t.c.text_muted)).wrap());
    }
}
