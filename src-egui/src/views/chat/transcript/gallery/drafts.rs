//! ComposerAttachmentStrip: a single horizontal track of 64pt previews,
//! each with its own remove target. Keep the track usable in short panes.
use super::{Source, lightbox_id, menu};
use crate::backend::ComposerAttachment;
use crate::i18n::t as tr;
use crate::state::{Action, AppState};
use crate::theme::{
    ThemeTokens,
    fonts::{Weight, sans},
};
use crate::ui::{
    blocks::loader::{self, Load, Res},
    icons,
    primitives::{radius, truncated},
};
use egui::{Align2, Color32, Context, Rect, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};
use std::sync::Arc;

pub(in crate::views::chat) const HEIGHT: f32 = 76.;
pub(in crate::views::chat) fn height(s: &AppState, cs: &str) -> f32 {
    if s.composers
        .get(cs)
        .is_some_and(|c| !c.attachments.is_empty())
    {
        HEIGHT
    } else {
        0.
    }
}

pub(super) fn load(
    ctx: &Context,
    key: uuid::Uuid,
    bytes: &Arc<Vec<u8>>,
    mime: &str,
    full: bool,
) -> Load<Res> {
    let key = format!("draft\0{key}\0{full}");
    let bytes = Arc::clone(bytes);
    let path = match mime {
        "application/pdf" => "draft.pdf",
        "image/svg+xml" => "draft.svg",
        _ => "draft.image",
    };
    loader::fetch(ctx, key.clone(), move |ctx| {
        let cap = if full {
            crate::ui::pictures::MAX_SIDE
        } else {
            256
        };
        crate::ui::pictures::upload_limited(ctx, key, path, &bytes, cap).map(Res::Image)
    })
}

/// Object-fit cover: crop the long axis in texture space.
fn cover(size: [usize; 2]) -> Rect {
    let aspect = size[0].max(1) as f32 / size[1].max(1) as f32;
    Rect::from_center_size(pos2(0.5, 0.5), vec2(aspect.recip().min(1.), aspect.min(1.)))
}

fn badge(ui: &Ui, r: Rect, t: &ThemeTokens, a: &ComposerAttachment) {
    let p = ui.painter();
    let x = r.center().x;
    p.rect_filled(r, radius(6.), t.c.hover_bg_subtle);
    let glyph = Rect::from_center_size(pos2(x, r.top() + r.height() * 0.34), Vec2::splat(16.));
    icons::paint(p, glyph, "file-text", t.c.text_muted);
    let label = truncated(
        ui,
        &a.filename,
        sans(9., Weight::Regular),
        t.c.text_muted,
        r.width() - 8.,
    );
    let y = r.bottom() - if r.height() < 54. { 9. } else { 20. };
    p.galley(pos2(x, y) - label.size() * 0.5, label, t.c.text_muted);
    if r.height() >= 54. {
        let n = a.data.len();
        let size = if n >= 1024 {
            format!("{:.0} KB", n as f64 / 1024.)
        } else {
            format!("{n} B")
        };
        p.text(
            pos2(x, r.bottom() - 9.),
            Align2::CENTER_CENTER,
            size,
            sans(9., Weight::Regular),
            t.c.text_faint,
        );
    }
}

fn item(ui: &mut Ui, t: &ThemeTokens, a: &ComposerAttachment, cs: &str, size: f32) -> bool {
    let (r, body) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    if !ui.is_rect_visible(r) {
        return false;
    }
    let pdf = a.media_type == "application/pdf";
    if (pdf || a.is_image())
        && let Load::Ready(Res::Image(pic)) =
            load(ui.ctx(), a.preview_id, &a.data, &a.media_type, false)
    {
        ui.painter().add(
            egui::epaint::RectShape::filled(r, radius(6.), Color32::WHITE)
                .with_texture(pic.texture.id(), cover(pic.size)),
        );
    } else {
        badge(ui, r, t, a);
    }
    ui.painter().rect_stroke(
        r,
        radius(6.),
        Stroke::new(1., t.c.divider),
        StrokeKind::Inside,
    );
    let close = Rect::from_center_size(r.right_top() + vec2(-11., 11.), Vec2::splat(18.));
    let remove = ui
        .interact(close, body.id.with("remove"), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(tr("chat", "remove_attachment"));
    ui.painter().circle_filled(
        close.center(),
        9.,
        if remove.hovered() {
            t.c.hover_bg
        } else {
            t.c.chat_input_bg
        },
    );
    icons::paint(ui.painter(), close.shrink(2.), "close", t.c.text_primary);
    let body = body.on_hover_text(&a.filename);
    crate::ui::menu::context(&body, t, |ui| menu(ui, &Source::draft(a)));
    if a.is_image()
        && body
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
    {
        ui.data_mut(|d| d.insert_temp(lightbox_id(cs), Source::draft(a)));
    }
    remove.clicked()
}

pub(in crate::views::chat) fn show(
    ui: &mut Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    rect: Rect,
    cs: &str,
) {
    let Some(c) = s.composers.get(cs).filter(|c| !c.attachments.is_empty()) else {
        return;
    };
    let size = (rect.height() - 12.).clamp(24., 64.);
    let track = Rect::from_min_max(rect.min + vec2(14., 4.), rect.max - vec2(14., 4.));
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(track));
    child.set_clip_rect(ui.clip_rect().intersect(track));
    let mut removed = None;
    egui::ScrollArea::horizontal()
        .id_salt(("draft-files", cs))
        .min_scrolled_width(1.)
        .auto_shrink([false, false])
        .show(&mut child, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.;
                for (index, a) in c.attachments.iter().enumerate() {
                    if item(ui, t, a, cs, size) {
                        removed = Some(index);
                    }
                }
            });
        });
    if let Some(index) = removed {
        s.act(Action::RemoveAttachment {
            chat_session_id: cs.to_string(),
            index,
        });
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn square_thumbnails_crop_without_stretching() {
        let r = cover([200, 100]);
        assert_eq!(r.min, pos2(0.25, 0.));
        assert_eq!(r.max, pos2(0.75, 1.));
        assert!((cover([90, 270]).size() - vec2(1., 1. / 3.)).length() < 0.0001);
    }
}
