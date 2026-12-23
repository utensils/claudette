//! TextDataAttachmentCard. Collapsed cards cap their preview at 320pt.
//! Long rows scroll inside the card, independently of the transcript.
use super::{Source, kind, menu};
use crate::i18n::t as tr;
use crate::theme::{
    ThemeTokens,
    fonts::{Weight, mono, sans},
};
use crate::ui::{
    blocks::loader::{Load, Res},
    icons, markdown,
    primitives::{icon_button_sized, radius, text_font, truncated},
};
use claudette::model::AttachmentMeta;
use egui::{Align2, Frame, Id, Margin, Rect, ScrollArea, Sense, Stroke, Ui, Vec2, pos2, vec2};

fn header(ui: &mut Ui, t: &ThemeTokens, file: &AttachmentMeta) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 35.), Sense::hover());
    let c = &t.c;
    let center = r.center().y;
    ui.painter().rect_filled(
        r,
        egui::CornerRadius {
            nw: 7,
            ne: 7,
            sw: 0,
            se: 0,
        },
        c.chat_input_bg,
    );
    ui.painter()
        .hline(r.x_range(), r.bottom(), Stroke::new(1., c.divider));
    let icon = match kind(file) {
        "text/csv" => "file-sheet",
        "application/json" => "file-code",
        _ => "file-text",
    };
    icons::paint(
        ui.painter(),
        Rect::from_center_size(pos2(r.left() + 17., center), Vec2::splat(14.)),
        icon,
        c.text_muted,
    );
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(Rect::from_min_size(
        pos2(r.right() - 32., center - 11.),
        Vec2::splat(22.),
    )));
    let trigger = icon_button_sized(
        &mut child,
        t,
        "more",
        tr("chat", "attachment_file_actions"),
        false,
        14.,
        4.,
    );
    crate::ui::menu::show(egui::Popup::menu(&trigger), t, |ui| {
        menu(ui, &Source::Saved(file.clone()))
    });
    let size = crate::backend::viewer::format_bytes(file.size_bytes.max(0) as u64);
    let right = if r.width() > 190. {
        ui.painter()
            .text(
                pos2(r.right() - 40., center),
                Align2::RIGHT_CENTER,
                size,
                sans(12., Weight::Regular),
                c.text_faint,
            )
            .left()
            - 8.
    } else {
        r.right() - 40.
    };
    let g = truncated(
        ui,
        &file.filename,
        sans(12., Weight::Regular),
        c.text_primary,
        (right - r.left() - 32.).max(1.),
    );
    ui.painter().galley(
        pos2(r.left() + 32., center - g.size().y * 0.5),
        g,
        c.text_primary,
    );
}

fn columns(ui: &Ui, rows: &[Vec<String>]) -> Vec<f32> {
    let count = rows.iter().map(Vec::len).max().unwrap_or(0).min(128);
    let mut widths = vec![33_f32; count];
    let font = sans(12., Weight::SemiBold);
    for row in rows.iter().take(51) {
        for (w, cell) in widths.iter_mut().zip(row) {
            if *w >= 320. {
                continue;
            }
            let g = ui.painter().layout_no_wrap(
                crate::format::snippet(&cell[..cell.floor_char_boundary(512)], 100),
                font.clone(),
                egui::Color32::WHITE,
            );
            *w = w.max((g.size().x + 19.).min(320.));
        }
    }
    widths
}

const ROW: f32 = 27.;

fn table_row(ui: &mut Ui, t: &ThemeTokens, row: &[String], widths: &[f32], i: usize) {
    let (r, _) = ui.allocate_exact_size(vec2(widths.iter().sum(), ROW), Sense::hover());
    if i.is_multiple_of(2) {
        ui.painter().rect_filled(r, 0., t.c.chat_input_bg);
    }
    let mut x = r.left();
    let color = if i == 0 {
        t.c.text_muted
    } else {
        t.c.text_primary
    };
    for (j, w) in widths.iter().copied().enumerate() {
        let rect = Rect::from_min_size(pos2(x, r.top()), vec2(w, ROW));
        if ui.is_rect_visible(rect)
            && let Some(cell) = row.get(j)
        {
            let g = truncated(
                ui,
                &crate::format::snippet(&cell[..cell.floor_char_boundary(512)], 100),
                sans(
                    12.,
                    if i == 0 {
                        Weight::SemiBold
                    } else {
                        Weight::Regular
                    },
                ),
                color,
                w - 16.,
            );
            ui.painter()
                .galley(pos2(x + 8., r.center().y - g.size().y * 0.5), g, color);
            ui.interact(rect, ui.scope_id().with((i, j)), Sense::hover())
                .on_hover_text(&cell[..cell.floor_char_boundary(4096)]);
        }
        x += w;
        if j + 1 < widths.len() {
            ui.painter()
                .vline(x, r.y_range(), Stroke::new(1., t.c.divider));
        }
    }
    ui.painter()
        .hline(r.x_range(), r.bottom(), Stroke::new(1., t.c.divider));
}

fn table(ui: &mut Ui, t: &ThemeTokens, rows: &[Vec<String>], widths: &[f32], count: usize) {
    let Some(header) = rows.first() else {
        ui.label("(empty)");
        return;
    };
    ui.spacing_mut().item_spacing = Vec2::ZERO;
    ScrollArea::horizontal()
        .auto_shrink([false, true])
        .min_scrolled_width(1.)
        .show(ui, |ui| {
            ui.set_width(widths.iter().sum());
            table_row(ui, t, header, widths, 0);
            ScrollArea::vertical()
                .max_height(320. - ROW)
                .min_scrolled_height(1.)
                .auto_shrink([false, true])
                .show_rows(ui, ROW, rows.len() - 1, |ui, range| {
                    for i in range {
                        table_row(ui, t, &rows[i + 1], widths, i + 1);
                    }
                });
        });
    if rows.len() < count {
        ui.label(text_font(
            format!("+ {} more rows", count - rows.len()),
            sans(11., Weight::Regular),
            t.c.text_faint,
        ));
    }
}

fn logs(ui: &mut Ui, t: &ThemeTokens, lines: &[String], expanded: bool) {
    Frame::NONE
        .inner_margin(Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ScrollArea::both()
                .max_height(if expanded { 1600. } else { 304. })
                .auto_shrink([false, true])
                .min_scrolled_width(1.)
                .min_scrolled_height(1.)
                .show_rows(ui, 17.4, lines.len(), |ui, range| {
                    for i in range {
                        let style =
                            text_font(&lines[i], mono(12., Weight::Regular), t.c.text_primary)
                                .line_height(Some(17.4));
                        ui.add(egui::Label::new(style).extend().selectable(true));
                    }
                });
        });
}

fn content(ui: &mut Ui, t: &ThemeTokens, file: &AttachmentMeta, text: &str, expanded: bool) {
    let md = kind(file) == "text/markdown";
    let h = if expanded { 1600. } else { 320. };
    let mut area = if md {
        ScrollArea::vertical()
    } else {
        ScrollArea::both()
    };
    area = area
        .max_height(h)
        .min_scrolled_height(1.)
        .auto_shrink([false, true]);
    area.show(ui, |ui| {
        Frame::NONE
            .inner_margin(Margin::symmetric(if md { 12 } else { 10 }, 8))
            .show(ui, |ui| {
                if md {
                    ui.set_width(ui.available_width());
                    markdown::render(
                        ui,
                        t,
                        text,
                        &markdown::Style {
                            collapse: false,
                            ..markdown::Style::chat(t)
                        },
                        ("attachment", &file.id),
                    );
                } else {
                    let style = text_font(
                        text.trim_end_matches('\n'),
                        mono(12., Weight::Regular),
                        t.c.text_primary,
                    )
                    .line_height(Some(17.4));
                    ui.add(egui::Label::new(style).extend().selectable(true));
                }
            });
    });
}

pub(super) fn show(ui: &mut Ui, t: &ThemeTokens, file: &AttachmentMeta, loaded: Load<Res>) {
    let key = Id::unique(("attachment-expanded", &file.id));
    let expanded = ui.data(|d| d.get_temp::<bool>(key)).unwrap_or(false);
    let widths = if let Load::Ready(Res::Csv(ref rows, _, _)) = loaded {
        columns(ui, rows)
    } else {
        vec![]
    };
    let width = if kind(file) == "text/csv" {
        widths.iter().sum::<f32>().max(320.)
    } else {
        720.
    }
    .min(ui.available_width());
    let out = Frame::NONE
        .fill(t.c.hover_bg_subtle)
        .corner_radius(radius(8.))
        .stroke(Stroke::new(1., t.c.divider))
        .show(ui, |ui| {
            ui.set_width((width - 2.).max(1.));
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            header(ui, t, file);
            match loaded {
                Load::Ready(Res::Csv(rows, _, count)) => table(ui, t, &rows, &widths, count),
                Load::Ready(res @ (Res::Text(_) | Res::Lines(..))) => {
                    match res {
                        Res::Text(data) => {
                            content(ui, t, file, data.content.as_deref().unwrap_or(""), expanded)
                        }
                        Res::Lines(lines, _) => logs(ui, t, &lines, expanded),
                        _ => unreachable!(),
                    }
                    let (r, b) =
                        ui.allocate_exact_size(vec2(ui.available_width(), 28.), Sense::click());
                    if b.hovered() {
                        ui.painter().rect_filled(r, radius(7.), t.c.hover_bg_subtle);
                    }
                    ui.painter()
                        .hline(r.x_range(), r.top(), Stroke::new(1., t.c.divider));
                    ui.painter().text(
                        r.center(),
                        Align2::CENTER_CENTER,
                        tr(
                            "chat",
                            if expanded {
                                "attachment_collapse"
                            } else {
                                "attachment_expand"
                            },
                        ),
                        sans(12., Weight::Regular),
                        t.c.text_muted,
                    );
                    if b.on_hover_cursor(egui::CursorIcon::PointingHand).clicked() {
                        crate::views::chat::transcript::hold::hold(ui);
                        ui.data_mut(|d| d.insert_temp(key, !expanded));
                    }
                }
                Load::Error(e) => {
                    ui.label(e);
                }
                _ => {
                    ui.add_space(32.);
                }
            }
        });
    crate::ui::menu::container(&out.response, t, |ui| {
        menu(ui, &Source::Saved(file.clone()))
    });
}
