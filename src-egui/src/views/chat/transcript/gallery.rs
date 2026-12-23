//! Chat attachments are paged as metadata. The same bounded cache as
//! Markdown loads only visible previews and keeps the original off the UI thread.
pub(in crate::views::chat) mod drafts;
mod json;
mod text_card;
use super::RowCx;
use crate::backend::attachments::{self, Operation, Request, Source};
use crate::i18n::t as tr;
use crate::state::AppState;
use crate::theme::ThemeTokens;
use crate::ui::blocks::{
    loader::{self, Load, Picture, Res, TextFile},
    table_data,
};
use crate::ui::menu as menus;
use crate::ui::primitives::radius;
use crate::views::Cx;
use claudette::model::AttachmentMeta;
use egui::{Color32, Context, Id, Rect, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};
use std::path::Path;
use std::sync::Arc;

fn kind(file: &AttachmentMeta) -> &str {
    file.media_type.split(';').next().unwrap_or("").trim()
}
fn visual(file: &AttachmentMeta) -> bool {
    let mime = kind(file);
    mime.starts_with("image/") || mime == "application/pdf"
}

fn load(ctx: &Context, db: &Path, file: &AttachmentMeta, visible: bool, full: bool) -> Load<Res> {
    let key = format!(
        "attachment\0{}\0{}\0{}\0{full}",
        db.display(),
        file.message_id,
        file.id
    );
    if !visible {
        return loader::cached(ctx, &key).unwrap_or(Load::Loading);
    }
    let path = db.to_owned();
    let meta = file.clone();
    loader::fetch(ctx, key.clone(), move |ctx| {
        let file = attachments::read(&path, &meta)?;
        let mime = kind(&meta);
        if visual(&meta) {
            let suffix = match mime {
                "application/pdf" => "pdf",
                "image/svg+xml" => "svg",
                _ => "image",
            };
            let cap = if full {
                crate::ui::pictures::MAX_SIDE
            } else {
                720
            };
            return crate::ui::pictures::upload_limited(
                ctx,
                key,
                &format!("attachment.{suffix}"),
                &file.data,
                cap,
            )
            .map(Res::Image);
        }
        let mut text = String::from_utf8(file.data).map_err(|_| "Invalid UTF-8 attachment")?;
        if mime == "text/csv" {
            let rows = table_data::parse_csv(&text, 51);
            let size = rows
                .iter()
                .map(|r| r.len() * std::mem::size_of::<String>())
                .sum::<usize>()
                + text.len();
            return Ok(Res::Csv(
                Arc::new(rows),
                size,
                table_data::count_csv_rows(&text),
            ));
        }
        if mime == "application/json"
            && let Some(pretty) = json::pretty(&text)
        {
            text = pretty;
        }
        // Keep the viewport cost independent of long logs and generated
        // data. Wrap exceptionally long lines in bounded UTF-8 chunks.
        if text.len() > 32768 || text.lines().take(250).count() == 250 {
            let mut lines = Vec::new();
            for mut line in text.lines() {
                while line.len() > 4096 {
                    let end = line.floor_char_boundary(4096);
                    lines.push(line[..end].to_owned());
                    line = &line[end..];
                }
                lines.push(line.to_owned());
            }
            let size = lines.len() * size_of::<String>() + text.len();
            return Ok(Res::Lines(Arc::new(lines), size));
        }
        Ok(Res::Text(Arc::new(TextFile {
            content: Some(text),
            is_binary: false,
            truncated: false,
        })))
    })
}

fn fit(size: [usize; 2], limit: Vec2) -> Vec2 {
    let src = vec2(size[0].max(1) as f32, size[1].max(1) as f32);
    src * (limit.x / src.x).min(limit.y / src.y).clamp(0., 1.)
}

fn paint(ui: &mut Ui, pic: &Picture, size: Vec2, t: &ThemeTokens) -> egui::Response {
    let (rect, r) = ui.allocate_exact_size(size, Sense::click());
    let shape = egui::epaint::RectShape::filled(rect, radius(8.), Color32::WHITE).with_texture(
        pic.texture.id(),
        Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)),
    );
    ui.painter().add(shape);
    ui.painter().rect_stroke(
        rect,
        radius(8.),
        Stroke::new(1., t.c.divider),
        StrokeKind::Inside,
    );
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn act(ui: &Ui, file: &Source, op: Operation) {
    ui.data_mut(|d| {
        d.insert_temp(
            Id::unique("attachment-action"),
            Some(Request {
                file: file.clone(),
                op,
            }),
        )
    });
}

fn menu(ui: &mut Ui, file: &Source) {
    let image = file.mime().starts_with("image/");
    let pdf = file.mime() == "application/pdf";
    let download = if image {
        "attachment_menu_download_Image"
    } else if pdf {
        "attachment_menu_download_PDF"
    } else {
        "attachment_menu_download_File"
    };
    let copy = if image {
        "attachment_menu_copy_Image"
    } else if pdf {
        "attachment_menu_copy_PDF"
    } else {
        "attachment_menu_copy_File"
    };
    for (key, operation) in [
        (download, Operation::Save),
        (copy, Operation::Copy),
        ("attachment_menu_open_new_window", Operation::Browser),
        ("attachment_menu_open_default_app", Operation::Open),
        ("share", Operation::Share),
    ] {
        if !offered(operation, image) {
            continue;
        }
        if ui.button(tr("chat", key)).clicked() {
            act(ui, file, operation);
            ui.close();
        }
    }
}

/// Images open in a window of their own, everything else in its app. Only
/// macOS has a share sheet.
fn offered(op: Operation, image: bool) -> bool {
    match op {
        Operation::Browser => image,
        Operation::Open => !image,
        Operation::Share => cfg!(target_os = "macos"),
        _ => true,
    }
}

fn preview(ui: &mut Ui, rc: &RowCx, file: &AttachmentMeta, limit: Vec2) {
    let t = rc.t;
    let pdf = kind(file) == "application/pdf";
    let r = match load(ui.ctx(), rc.db_path, file, ui.is_visible(), false) {
        Load::Ready(Res::Image(pic)) => paint(ui, &pic, fit(pic.size, limit), t),
        Load::Loading => {
            let size = match (file.width, file.height) {
                (Some(w), Some(h)) if w > 0 && h > 0 => [w as usize, h as usize],
                _ => [192, 120],
            };
            let (rect, r) = ui.allocate_exact_size(fit(size, limit), Sense::hover());
            ui.painter()
                .rect_filled(rect, radius(8.), t.c.hover_bg_subtle);
            r
        }
        _ => ui.add(
            egui::Button::new(egui::RichText::new(&file.filename).color(t.c.accent_primary))
                .truncate(),
        ),
    };
    r.widget_info(|| {
        let name = crate::i18n::tf(
            "chat",
            "attachment_open_aria",
            &[("filename", &file.filename)],
        );
        egui::WidgetInfo::labeled(egui::Role::Button, true, name)
    });
    if r.clicked() {
        if pdf {
            act(ui, &Source::Saved(file.clone()), Operation::Open);
        } else {
            ui.data_mut(|d| d.insert_temp(lightbox_id(rc.cs), Source::Saved(file.clone())));
        }
    }
    let r = r.on_hover_text(&file.filename);
    menus::context(&r, t, |ui| menu(ui, &Source::Saved(file.clone())));
}

pub(super) fn show(ui: &mut Ui, rc: &RowCx, message_id: &str) {
    let files = rc.transcript.gallery.at(message_id);
    if files.is_empty() {
        return;
    }
    let limit = vec2(ui.available_width().min(300.), 300.);
    let mut rest = files;
    while let Some(file) = rest.first() {
        if visual(file) {
            let n = rest.iter().take_while(|item| visual(item)).count();
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = vec2(8., 8.);
                for item in &rest[..n] {
                    // Allocate directly on this row. A nested Ui calculates its
                    // width before the wrapping layout can move it to the next line.
                    preview(ui, rc, item, limit);
                }
            });
            rest = &rest[n..];
        } else {
            let loaded = load(ui.ctx(), rc.db_path, file, ui.is_visible(), false);
            ui.push_id(&file.id, |ui| text_card::show(ui, rc.t, file, loaded));
            rest = &rest[1..];
        }
        ui.add_space(8.);
    }
}

fn lightbox_id(cs: &str) -> Id {
    Id::unique(("chat-lightbox", cs))
}
pub(in crate::views::chat) fn overlays(ctx: &Context, s: &mut AppState, cx: &Cx, cs: &str) {
    let id = lightbox_id(cs);
    if let Some(file) = ctx.data(|d| d.get_temp::<Source>(id)) {
        let area = (ctx.content_rect().size() - vec2(64., 128.)).max(Vec2::splat(40.));
        let t = cx.t;
        let out = crate::ui::modal::new(id)
            .frame(egui::Frame::NONE)
            .backdrop_color(t.c.overlay_bg_heavy)
            .show(ctx, |ui| {
                let loaded = match &file {
                    Source::Saved(meta) => load(ctx, cx.db_path, meta, true, true),
                    Source::Draft { key, bytes, .. } => {
                        drafts::load(ctx, *key, bytes, file.mime(), true)
                    }
                };
                match loaded {
                    Load::Ready(Res::Image(pic)) => {
                        let bounds = if file.mime() == "image/svg+xml"
                            && pic.size[0].max(pic.size[1]) < 480
                        {
                            let scale = 480. / pic.size[0].max(pic.size[1]).max(1) as f32;
                            [
                                (pic.size[0] as f32 * scale) as usize,
                                (pic.size[1] as f32 * scale) as usize,
                            ]
                        } else {
                            pic.size
                        };
                        let size = fit(bounds, area);
                        let width = size.x.max(180.).min(area.x);
                        ui.set_width(width);
                        ui.spacing_mut().item_spacing.y = 12.;
                        let (slot, _) = ui.allocate_exact_size(vec2(width, size.y), Sense::hover());
                        let rect = Rect::from_center_size(slot.center(), size);
                        let r = ui.interact(rect, id.with("image"), Sense::click());
                        ui.painter()
                            .add(t.shadow_lg.to_egui().as_shape(rect, radius(8.)));
                        ui.painter().add(
                            egui::epaint::RectShape::filled(rect, radius(8.), Color32::WHITE)
                                .with_texture(
                                    pic.texture.id(),
                                    Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)),
                                ),
                        );
                        menus::context(&r, t, |ui| menu(ui, &file));
                        let (caption, _) = ui.allocate_exact_size(vec2(width, 24.), Sense::hover());
                        let label = crate::ui::primitives::truncated(
                            ui,
                            file.name(),
                            crate::theme::fonts::sans(13., crate::theme::fonts::Weight::Regular),
                            t.c.text_primary,
                            width - 16.,
                        );
                        // The native backdrop doesn't blur the transcript. A thin
                        // opaque backing keeps its labels from bleeding through.
                        ui.painter().rect_filled(
                            Rect::from_center_size(
                                caption.center(),
                                vec2(label.size().x + 16., 24.),
                            ),
                            radius(12.),
                            t.c.chat_input_bg,
                        );
                        ui.painter().galley(
                            caption.center() - label.size() * 0.5,
                            label,
                            t.c.text_primary,
                        );
                    }
                    Load::Error(e) => {
                        ui.label(e);
                    }
                    _ => {
                        ui.spinner();
                    }
                }
                let r = Rect::from_center_size(
                    ctx.content_rect().right_top() + vec2(-32., 32.),
                    Vec2::splat(32.),
                );
                let close = ui
                    .interact(r, id.with("close"), Sense::click())
                    .on_hover_text(tr("chat", "attachment_close_lightbox"));
                ui.painter()
                    .circle_filled(r.center(), 16., t.c.chat_input_bg);
                if close.hovered() || close.has_focus() {
                    ui.painter()
                        .circle_stroke(r.center(), 16., Stroke::new(1., t.c.text_primary));
                }
                crate::ui::icons::paint(ui.painter(), r.shrink(8.), "close", t.c.text_primary);
                close
                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                    .clicked()
            });
        if out.inner || out.should_close() {
            ctx.data_mut(|d| d.remove::<Source>(id));
        }
    }
    if let Some(req) = ctx.data_mut(|d| {
        d.remove_temp::<Option<Request>>(Id::unique("attachment-action"))
            .flatten()
    }) {
        s.send(crate::backend::Command::Attachment(req));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn share_is_offered_where_there_is_a_share_sheet() {
        use super::{Operation, offered};
        assert_eq!(offered(Operation::Share, false), cfg!(target_os = "macos"));
        assert!(!offered(Operation::Browser, false) && offered(Operation::Browser, true));
        assert!(offered(Operation::Open, false) && !offered(Operation::Open, true));
    }

    use super::*;
    #[test]
    fn thumbnails_never_upscale_or_escape_small_panes() {
        assert_eq!(fit([180, 120], vec2(300., 300.)), vec2(180., 120.));
        assert_eq!(fit([600, 480], vec2(150., 300.)), vec2(150., 120.));
        assert_eq!(fit([120, 600], vec2(150., 300.)), vec2(60., 300.));
    }

    fn file(id: &str, media_type: &str) -> AttachmentMeta {
        AttachmentMeta {
            id: id.into(),
            message_id: "m".into(),
            filename: "file".into(),
            media_type: media_type.into(),
            width: Some(288),
            height: Some(144),
            size_bytes: 12,
            origin: Default::default(),
        }
    }
    #[test]
    fn two_previews_wrap_before_the_right_sidebar() {
        let s = AppState::default();
        let mut transcript = crate::state::Transcript::default();
        transcript
            .gallery
            .append(vec![file("a", "image/png"), file("b", "application/pdf")]);
        let themes = crate::theme::ThemeRegistry::load();
        let t = themes.get(crate::theme::DEFAULT_DARK);
        let rc = RowCx {
            paging: false,
            pending: Default::default(),
            archived: false,
            intent: std::cell::Cell::new(None),
            cs: "chat",
            transcript: &transcript,
            db_path: Path::new(""),
            t: &t,
            agents: &s.agents,
            docs: &s.documents,
            proposals: &s.factory.chat,
            live: None,
            failure: None,
            restoring: false,
            net: &s.settings_ui.agents.net,
            setup: None,
            invocation: None,
            progress: Arc::default(),
            mode: super::super::ToolDisplayMode::from_settings(&s.settings),
            extended_tools: false,
            show_thinking: false,
            show_conclusions: false,
        };
        let ctx = Context::default();
        for (width, rows) in [(750., 1.), (365., 2.), (160., 2.), (720., 1.)] {
            let mut frame = ctx.run_ui(Default::default(), |ui| {
                let mut child = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(Rect::from_min_size(pos2(0., 0.), vec2(width, 800.)))
                        .invisible(),
                );
                child.spacing_mut().item_spacing = Vec2::ZERO;
                show(&mut child, &rc, "m");
                let r = child.min_rect();
                assert!(r.width() <= width + 0.5, "{r:?} exceeds {width}");
                let expected = (width.min(288.) * 0.5 + 8.) * rows;
                assert!(
                    (r.height() - expected).abs() < 1.,
                    "{r:?} at {width} should be {expected}pt tall"
                );
            });
            frame.textures_delta.clear();
        }
    }

    #[test]
    fn card_context_menu_does_not_cover_expand_or_collapse() {
        let ctx = Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        let themes = crate::theme::ThemeRegistry::load();
        let t = themes.get(crate::theme::DEFAULT_DARK);
        let file = file("text", "text/plain");
        let key = Id::unique(("attachment-expanded", &file.id));
        let frame = |events| {
            let mut toggle = pos2(0., 0.);
            let mut frame = ctx.run_ui(
                egui::RawInput {
                    events,
                    ..Default::default()
                },
                |ui| {
                    ui.set_width(329.);
                    text_card::show(
                        ui,
                        &t,
                        &file,
                        Load::Ready(Res::Text(Arc::new(TextFile {
                            content: Some("line\n".repeat(25)),
                            is_binary: false,
                            truncated: false,
                        }))),
                    );
                    let rect = ui.min_rect();
                    toggle = pos2(rect.center().x, rect.bottom() - 14.);
                },
            );
            frame.textures_delta.clear();
            toggle
        };
        for expanded in [true, false] {
            let pos = frame(vec![]);
            frame(vec![egui::Event::PointerMoved(pos)]);
            for pressed in [true, false] {
                frame(vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                }]);
            }
            assert_eq!(ctx.data(|d| d.get_temp::<bool>(key)), Some(expanded));
        }
    }
}
