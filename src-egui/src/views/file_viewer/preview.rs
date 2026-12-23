//! Image and large text panes.
use crate::{
    backend::viewer::{LargeText, format_bytes},
    theme::{
        ThemeTokens,
        fonts::{Type, Weight, mono, sans},
    },
    ui::blocks::loader::Picture,
};
use egui::{Align2, Frame, Margin, Rect, Sense, Stroke, Ui, Vec2, pos2, vec2};

pub(super) fn message(ui: &mut Ui, t: &ThemeTokens, text: &str) {
    let area = ui.available_rect_before_wrap();
    ui.allocate_rect(area, Sense::hover());
    let g = ui.painter().layout(
        text.into(),
        sans(Type::Body.size(), Weight::Regular),
        t.c.text_muted,
        (area.width() - 36.0).max(1.0),
    );
    ui.painter()
        .galley(area.center() - g.size() / 2.0, g, t.c.text_muted);
}

fn fitted(size: [usize; 2], area: Rect) -> Rect {
    // Reserve the metadata row before fitting. Otherwise a tall
    // image can use the entire height and push its caption out of view.
    let w = size[0].max(1) as f32;
    let h = size[1].max(1) as f32;
    let pad = 24.0_f32.min(area.width() / 8.0).min(area.height() / 8.0);
    let caption = 29.0;
    let box_size = (area.size() - vec2(2.0 * pad, 2.0 * pad + caption)).max(Vec2::splat(1.0));
    let scale = (box_size.x / w).min(box_size.y / h).min(1.0);
    Rect::from_center_size(
        area.center() - vec2(0.0, caption * 0.5),
        vec2(w * scale, h * scale),
    )
}

pub(super) fn image(ui: &mut Ui, t: &ThemeTokens, pic: &Picture, bytes: u64) {
    let area = ui.available_rect_before_wrap();
    ui.allocate_rect(area, Sense::hover());
    let r = fitted(pic.size, area);
    let p = ui.painter().with_clip_rect(ui.clip_rect().intersect(area));
    p.add(
        egui::epaint::RectShape::filled(r, 4.0, egui::Color32::WHITE).with_texture(
            pic.texture.id(),
            Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)),
        ),
    );
    p.rect_stroke(
        r,
        4.0,
        Stroke::new(1.0, t.c.divider),
        egui::StrokeKind::Outside,
    );
    let [w, h] = pic.size;
    let label = format!("{w} × {h} · {}", format_bytes(bytes));
    p.text(
        pos2(r.center().x, r.bottom() + 12.0),
        Align2::CENTER_TOP,
        label,
        mono(Type::Micro.size(), Weight::Regular),
        t.c.text_dim,
    );
}

/// The agent badge. Reserve the toggle first and keep
/// the trailing filename visible even with a long localized badge.
pub(super) fn badge(
    ui: &mut Ui,
    t: &ThemeTokens,
    kind: claudette::agent_files::AgentFileKind,
    row: Rect,
    end: f32,
) -> f32 {
    use claudette::agent_files::AgentFileKind::*;
    let key = match kind {
        Plan => "agent_file_badge_plan",
        Memory => "agent_file_badge_memory",
        MemoryIndex => "agent_file_badge_memory_index",
        ProjectFile => "agent_file_badge_project",
    };
    let accent = t.c.accent_primary;
    let limit = ((end - row.left() - 22.) * 0.56).max(24.);
    let title = crate::i18n::t("chat", key);
    let g =
        crate::ui::primitives::truncated(ui, title, sans(11., Weight::Medium), accent, limit - 16.);
    let w = (g.size().x + 18.).min(limit);
    let rect = Rect::from_center_size(pos2(end - w / 2., row.center().y), vec2(w, 23.05));
    let p = ui.painter();
    p.rect_filled(rect, 10., accent.gamma_multiply(0.12));
    p.rect_stroke(
        rect,
        10.,
        Stroke::new(1., accent.gamma_multiply(0.25)),
        egui::StrokeKind::Inside,
    );
    p.galley(rect.center() - g.size() / 2., g, accent);
    let tip = crate::i18n::t("chat", "file_agent_managed_readonly");
    ui.interact(rect, ui.scope_id().with("agent-badge"), Sense::hover())
        .on_hover_text(format!("{title} · {tip}"));
    rect.left() - 10.
}

pub(super) fn large_footer(ui: &mut Ui, t: &ThemeTokens, large: &LargeText, area: Rect) -> Rect {
    let bytes = format_bytes(large.size);
    let msg = if large.truncated {
        crate::i18n::tf("chat", "file_truncated_banner", &[("size", &bytes)])
    } else {
        format!("{bytes} · Read only")
    };
    let (text, footer) = area.split_top_bottom_at_y((area.bottom() - 52.).max(area.top()));
    let mut bar = ui.new_child(egui::UiBuilder::new().max_rect(footer.shrink2(vec2(16.0, 8.0))));
    Frame::NONE
        .fill(t.c.selected_bg)
        .corner_radius(6.0)
        .inner_margin(Margin::symmetric(12, 8))
        .show(&mut bar, |ui| {
            ui.set_min_width(ui.available_width());
            ui.add(
                egui::Label::new(
                    egui::RichText::new(msg)
                        .font(sans(Type::Caption.size(), Weight::Regular))
                        .color(t.c.text_muted),
                )
                .truncate(),
            );
        });
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn resizing_reserves_the_caption_preserves_aspect_ratio_and_does_not_upscale() {
        for size in [[40, 20], [3192, 2080], [1024, 1024], [2, 9000]] {
            for viewport in [[1280., 800.], [252., 172.], [456., 203.], [1280., 800.]] {
                let area = Rect::from_min_size(pos2(8., 34.), viewport.into());
                let r = fitted(size, area);
                assert!(area.contains_rect(r));
                assert!(r.width() <= size[0] as f32 + 0.01);
                assert!(r.bottom() + 29.0 <= area.bottom());
                assert!((r.aspect_ratio() - size[0] as f32 / size[1] as f32).abs() < 0.001);
            }
        }
    }
}
