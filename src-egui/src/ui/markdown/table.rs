//! Tables: columns share the width by how much they hold.
use super::inline::{self, Look, Pictures, Piece};
use super::{Inline, Surface, Table, with_alpha};
use crate::theme::ThemeTokens;
use crate::theme::fonts::Weight;
use egui::{Align, Color32, CornerRadius, Frame, Margin, Rect, Shape, Stroke, Ui, UiBuilder, vec2};

const PAD_X: f32 = 12.0;

/// A cell's width on one line.
fn wants(ui: &Ui, t: &ThemeTokens, cell: &[Inline], look: &Look) -> f32 {
    let host = crate::ui::blocks::current_host(ui.ctx());
    inline::layout(host.as_ref(), cell, t, look, true)
        .into_iter()
        .map(|piece| match piece {
            Piece::Line(mut line) => {
                line.job.wrap.max_width = f32::INFINITY;
                ui.fonts_mut(|f| f.layout_job(line.job)).size().x
            }
            Piece::Images(row) => row.iter().map(|i| i.width.unwrap_or(80.0)).sum(),
        })
        .fold(0.0, f32::max)
}

/// How tall a cell of text is at `width`; pictures only show when drawn.
fn tall(ui: &Ui, t: &ThemeTokens, cell: &[Inline], look: &Look, width: f32) -> Option<f32> {
    let host = crate::ui::blocks::current_host(ui.ctx());
    let mut height = 0.0;
    for piece in inline::layout(host.as_ref(), cell, t, look, true) {
        let Piece::Line(mut line) = piece else {
            return None;
        };
        line.job.wrap.max_width = width;
        height += ui.fonts_mut(|f| f.layout_job(line.job)).size().y;
    }
    Some(height)
}

/// Share `room` by `wants`; no column that needs it gets under half its even
/// share.
fn share(wants: &[f32], room: f32) -> Vec<f32> {
    let floor = room / (2 * wants.len().max(1)) as f32;
    let total: f32 = wants.iter().sum();
    if total <= room {
        return wants.iter().map(|w| w * room / total.max(1.0)).collect();
    }
    let least: Vec<f32> = wants.iter().map(|w| w.min(floor)).collect();
    let spare = room - least.iter().sum::<f32>();
    let over: f32 = wants.iter().zip(&least).map(|(w, l)| w - l).sum();
    wants
        .iter()
        .zip(&least)
        .map(|(w, l)| l + (w - l) * spare / over.max(1.0))
        .collect()
}

pub(super) fn show(
    ui: &mut Ui,
    t: &ThemeTokens,
    table: &Table,
    body: &Look,
    surface: Surface,
    image: &mut Option<Pictures>,
) {
    let head = Look {
        size: 12.0,
        line_height: body.line_height / body.size * 12.0,
        color: t.c.accent_primary,
        weight: Weight::SemiBold,
        upper: true,
        spacing: 0.03,
        ..body.clone()
    };
    let mut cell = body.clone();
    cell.code.scale = 0.85;
    let cols = std::iter::once(&table.header)
        .chain(&table.rows)
        .map(Vec::len)
        .max()
        .unwrap_or(0);
    if cols == 0 {
        return;
    }
    let mut widths = vec![0.0_f32; cols];
    for (row, look) in
        std::iter::once((&table.header, &head)).chain(table.rows.iter().map(|r| (r, &cell)))
    {
        for (c, text) in row.iter().enumerate() {
            widths[c] = widths[c].max(wants(ui, t, text, look).ceil() + PAD_X * 2.0);
        }
    }
    let preview = surface == Surface::Diff;
    let tint = |a| with_alpha(t.c.accent_primary, a);
    let outer = ui.available_width();
    let widths = share(&widths, outer - 2.0);
    let count = usize::from(!table.header.is_empty()) + table.rows.len();
    // `border-collapse` leaves the outline undrawn, but keeps its room.
    Frame::NONE.inner_margin(Margin::same(1)).show(ui, |ui| {
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        let mut draw = |ui: &mut Ui, cells: &[Vec<Inline>], n: usize| {
            let header = n == 0 && !table.header.is_empty();
            let at = ui.cursor().min;
            let back = ui.painter().add(Shape::Noop);
            let (look, pad) = match header {
                true => (&head, 8.0),
                false => (&cell, if preview { 8.0 } else { 7.0 }),
            };
            let inner = |width: f32| (width - PAD_X * 2.0).max(1.0);
            let heights: Vec<_> = cells
                .iter()
                .zip(&widths)
                .map(|(cell, w)| tall(ui, t, cell, look, inner(*w)))
                .collect();
            let row = heights.iter().flatten().copied().fold(0.0, f32::max);
            let mut x = at.x;
            let mut bottom = at.y + pad + row.max(look.line_height);
            for (c, width) in widths.iter().enumerate() {
                // Cells sit in the middle of their row.
                let height = heights.get(c).copied().flatten().unwrap_or(row);
                let y = at.y + pad + (row - height) * 0.5;
                let size = vec2(inner(*width), 1e5);
                let room = Rect::from_min_size(egui::pos2(x + PAD_X, y), size);
                x += width;
                let mut child = ui.new_child(UiBuilder::new().id_salt((n, c)).max_rect(room));
                let align = table.align.get(c).copied().unwrap_or(Align::Min);
                let look = Look {
                    align,
                    ..look.clone()
                };
                if let Some(text) = cells.get(c) {
                    let image = image.as_mut().map(|f| &mut **f as Pictures);
                    inline::show(&mut child, t, text, &look, None, image);
                }
                bottom = bottom.max(child.min_rect().bottom());
            }
            let last = n + 1 == count;
            let rule = if last { 0.0 } else { 1.0 };
            let r = Rect::from_min_max(at, egui::pos2(at.x + outer - 2.0, bottom + pad + rule));
            ui.allocate_rect(r, egui::Sense::hover());
            let body_row = n - usize::from(!table.header.is_empty()).min(n);
            let fill = if header {
                tint(if preview { 0.08 } else { 0.06 })
            } else if body_row % 2 == 1 {
                t.c.hover_bg_subtle
            } else {
                Color32::TRANSPARENT
            };
            let (top, end) = (if n == 0 { 7 } else { 0 }, if last { 7 } else { 0 });
            let corners = CornerRadius {
                nw: top,
                ne: top,
                sw: end,
                se: end,
            };
            ui.painter().set(back, Shape::rect_filled(r, corners, fill));
            if !last {
                let color = if header {
                    tint(if preview { 0.18 } else { 0.12 })
                } else {
                    t.c.divider
                };
                let line = Stroke::new(1.0, color);
                ui.painter().hline(r.x_range(), r.bottom() - 0.5, line);
            }
        };
        let mut n = 0;
        if !table.header.is_empty() {
            draw(ui, &table.header, n);
            n += 1;
        }
        for row in &table.rows {
            draw(ui, row, n);
            n += 1;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn columns_share_the_width_by_content() {
        assert_eq!(share(&[10.0, 30.0], 80.0), [20.0, 60.0]);
        let tight = share(&[20.0, 2000.0], 200.0);
        assert_eq!(tight[0], 20.0);
        assert!((tight.iter().sum::<f32>() - 200.0).abs() < 0.01);
        let even = share(&[900.0, 900.0], 200.0);
        assert_eq!(even[0], even[1]);
        assert!(share(&[], 10.0).is_empty());
    }
}
