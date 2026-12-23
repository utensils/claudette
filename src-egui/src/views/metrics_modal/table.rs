//! The detail list (the metric detail's table section): title and
//! count, filter chips, the session table and the capped-rows note.

use egui::{Align, Color32, Layout, Sense, Stroke, Ui, pos2, vec2};

use crate::i18n::{t as tr, tf};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::primitives::{Button, paint_focus_ring, radius, truncated};
use crate::views::dashboard::text_width;

use super::model::{DetailView, Row, Tone};
use super::{MetricModal, NS, Out, PENDING, chart, tone_color};

#[allow(clippy::too_many_arguments)]
pub(super) fn table(
    ui: &mut Ui,
    t: &ThemeTokens,
    m: &mut MetricModal,
    v: &DetailView,
    rows: &[&Row],
    shown: &[usize],
    out: &mut Out,
) {
    chart::section_rule(ui, t);
    // Title, "N of M", Show all days.
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.label(
            egui::RichText::new(v.table_title)
                .font(Type::BodyStrong.font())
                .color(t.c.text_primary),
        );
        if !v.rows.is_empty() {
            let (shown_n, total) = if m.day.is_some() || m.filter.is_some() {
                (rows.len() as u64, v.rows.len() as u64)
            } else {
                (v.rows.len() as u64, v.row_total.max(v.rows.len() as u64))
            };
            ui.label(
                egui::RichText::new(tf(
                    NS,
                    "workspaces_shown",
                    &[("shown", &shown_n), ("total", &total)],
                ))
                .font(mono(Type::Caption.size(), Weight::Regular))
                .color(t.c.text_muted),
            );
        }
        if m.day.is_some() {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if Button::ghost(tr(NS, "detail_clear_day"))
                    .small()
                    .show(ui, t)
                    .clicked()
                {
                    m.day = None;
                }
            });
        }
    });
    ui.add_space(8.0);
    if let Some(f) = &v.filters
        && !f.options.is_empty()
    {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
            // Only the success detail has filters.
            let group = tr(NS, "detail_success_filter_label");
            if named_chip(ui, t, Some(group), f.all_label, None, m.filter.is_none()) {
                m.filter = None;
            }
            for (value, label, count) in &f.options {
                if named_chip(
                    ui,
                    t,
                    Some(group),
                    label,
                    Some(*count),
                    m.filter.as_deref() == Some(value),
                ) {
                    m.filter = Some(value.clone());
                }
            }
        });
        ui.add_space(8.0);
    }
    if rows.is_empty() {
        ui.label(
            egui::RichText::new(tr(NS, "detail_table_empty"))
                .font(sans(Type::Caption.size(), Weight::Regular))
                .color(t.c.text_muted),
        );
    } else {
        grid(ui, t, v, rows, shown, out);
    }
    if let Some(note) = &v.capped_note
        && v.row_total > v.rows.len() as u64
    {
        ui.add_space(8.0);
        ui.add(
            egui::Label::new(
                egui::RichText::new(note)
                    .font(sans(Type::Caption.size(), Weight::Regular))
                    .color(t.c.text_muted),
            )
            .wrap(),
        );
    }
}

/// A filter chip: 24px, radius xs; selected
/// is a 10% text-primary wash, never coral. Returns whether it was clicked.
pub(crate) fn chip(
    ui: &mut Ui,
    t: &ThemeTokens,
    label: &str,
    count: Option<u64>,
    on: bool,
) -> bool {
    named_chip(ui, t, None, label, count, on)
}

/// [`chip`], naming the filter it belongs to.
fn named_chip(
    ui: &mut Ui,
    t: &ThemeTokens,
    group: Option<&str>,
    label: &str,
    count: Option<u64>,
    on: bool,
) -> bool {
    let font = Type::Caption.font();
    let lg = ui
        .painter()
        .layout_no_wrap(label.to_string(), font.clone(), Color32::PLACEHOLDER);
    let cg = count.map(|n| {
        ui.painter().layout_no_wrap(
            n.to_string(),
            mono(Type::Caption.size(), Weight::Regular),
            Color32::PLACEHOLDER,
        )
    });
    let w = 16.0 + lg.size().x + cg.as_ref().map_or(0.0, |g| 4.0 + g.size().x) + 2.0;
    let (rect, resp) = ui.allocate_exact_size(vec2(w, 24.0), Sense::click());
    resp.widget_info(|| {
        let mut name = group.map_or_else(String::new, |g| format!("{g}: "));
        name.push_str(label);
        if let Some(n) = count {
            name.push_str(&format!(" ({n})"));
        }
        egui::WidgetInfo::selected(egui::Role::RadioButton, true, on, name)
    });
    let hovered = resp.hovered();
    let p = ui.painter();
    let (bg, border, fg) = if on {
        (
            t.c.text_primary.gamma_multiply(0.10),
            Color32::TRANSPARENT,
            t.c.text_primary,
        )
    } else if hovered {
        (t.c.hover_bg, t.c.border_subtle, t.c.text_primary)
    } else {
        (Color32::TRANSPARENT, t.c.border_subtle, t.c.text_muted)
    };
    p.rect(
        rect,
        radius(t.radii.xs),
        bg,
        Stroke::new(1.0, border),
        egui::StrokeKind::Inside,
    );
    let x = rect.left() + 9.0;
    p.galley(pos2(x, rect.center().y - lg.size().y / 2.0), lg.clone(), fg);
    if let Some(g) = cg {
        p.galley(
            pos2(x + lg.size().x + 4.0, rect.center().y - g.size().y / 2.0),
            g,
            t.c.text_muted,
        );
    }
    if resp.gained_focus() {
        resp.scroll_to_me(None);
    }
    if resp.has_focus() {
        paint_focus_ring(p, rect, t.radii.xs, t);
    }
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

/// Auto column widths (text capped at 280px), 8px cell padding,
/// `--border-subtle` rules, hover wash on openable rows.
fn grid(
    ui: &mut Ui,
    t: &ThemeTokens,
    v: &DetailView,
    rows: &[&Row],
    shown: &[usize],
    out: &mut Out,
) {
    let layout = Columns::measure(ui, v, rows, shown);
    if layout.width() > ui.available_width() + 0.5 {
        // Even the headings and dates cannot fit. Keep them legible and
        // limit horizontal scrolling to the table, not the entire report.
        egui::ScrollArea::horizontal()
            .id_salt(("metric-table", v.table_title))
            .show(ui, |ui| {
                paint_grid(ui, t, v, rows, shown, out, &layout);
            });
    } else {
        paint_grid(ui, t, v, rows, shown, out, &layout);
    }
}

struct Columns {
    widths: Vec<f32>,
    padding: f32,
}

impl Columns {
    fn width(&self) -> f32 {
        self.widths.iter().sum()
    }

    fn measure(ui: &Ui, v: &DetailView, rows: &[&Row], shown: &[usize]) -> Self {
        let w = ui.available_width();
        let mut natural = Vec::with_capacity(shown.len());
        let mut minimum = Vec::with_capacity(shown.len());
        for &c in shown {
            let col = &v.columns[c];
            let font = if col.numeric {
                mono(Type::Body.size(), Weight::Regular)
            } else {
                Type::Body.font()
            };
            let header = text_width(ui, col.label, Type::Caption.font()).ceil();
            let cells = rows
                .iter()
                .map(|r| {
                    let text = r.cells[c]
                        .as_ref()
                        .map_or(PENDING, |cell| cell.text.as_str());
                    text_width(ui, text, font.clone()).ceil()
                })
                .fold(0., f32::max);
            // Flexible names can elide. Preserve dates, durations and numbers.
            let flexible = !col.numeric && !matches!(col.key, "started" | "ended");
            // The line under a closed session's name is part of its column.
            let cells = if c == shown[0] {
                rows.iter()
                    .filter(|r| r.open.is_none())
                    .filter_map(|r| r.hint.as_deref())
                    .map(|hint| {
                        text_width(ui, hint, sans(Type::Micro.size(), Weight::Medium)).ceil()
                    })
                    .fold(cells, f32::max)
            } else {
                cells
            };
            let width = header.max(if flexible { cells.min(264.) } else { cells });
            natural.push(width);
            minimum.push(if flexible {
                header.max(width.min(68.))
            } else {
                width
            });
        }
        let sum: f32 = natural.iter().sum();
        let min: f32 = minimum.iter().sum();
        let padding = if sum + 16. * shown.len() as f32 <= w {
            8.
        } else {
            4.
        };
        let available = w - 2. * padding * shown.len() as f32;
        let widths = natural
            .iter()
            .enumerate()
            .map(|(k, &n)| {
                let space = if available < sum && sum > min {
                    minimum[k] + (n - minimum[k]) * ((available - min) / (sum - min)).max(0.)
                } else {
                    // Automatic table layout: the spare width is shared in
                    // proportion to each column's cell width.
                    let cell = n + 2. * padding;
                    cell + (available - sum).max(0.) * cell
                        / (sum + 2. * padding * shown.len() as f32)
                        - 2. * padding
                };
                space + 2. * padding
            })
            .collect();
        Self { widths, padding }
    }
}

fn paint_grid(
    ui: &mut Ui,
    t: &ThemeTokens,
    v: &DetailView,
    rows: &[&Row],
    shown: &[usize],
    out: &mut Out,
    layout: &Columns,
) {
    let w = layout.width();
    let widths = &layout.widths;
    let pad = layout.padding;
    let head_font = Type::Caption.font();
    let text_font = Type::Body.font();
    let num_font = mono(Type::Body.size(), Weight::Regular);

    // Header.
    let (hr, _) = ui.allocate_exact_size(vec2(w, 36.5), Sense::hover());
    let p = ui.painter().clone();
    let mut x = hr.left();
    for (k, &c) in shown.iter().enumerate() {
        let col = &v.columns[c];
        let g = truncated(
            ui,
            col.label,
            head_font.clone(),
            t.c.text_muted,
            widths[k] - 2. * pad,
        );
        let gx = if col.numeric {
            x + widths[k] - pad - g.size().x
        } else {
            x + pad
        };
        p.galley(
            pos2(gx, hr.center().y - g.size().y / 2.0),
            g,
            t.c.text_muted,
        );
        x += widths[k];
    }
    p.hline(
        hr.x_range(),
        hr.bottom() - 0.5,
        Stroke::new(1.0, t.c.border_subtle),
    );

    for row in rows {
        let openable = row.open.is_some();
        let h = if !openable && row.hint.is_some() {
            17.0 + Type::Body.line_height() + Type::Micro.line_height()
        } else {
            17.0 + Type::Body.line_height()
        };
        let (rr, resp) = ui.allocate_exact_size(
            vec2(w, h),
            if openable {
                Sense::click()
            } else {
                Sense::hover()
            },
        );
        if resp.gained_focus() {
            resp.scroll_to_me(None);
        }
        if !ui.is_rect_visible(rr) {
            continue;
        }
        let p = ui.painter().clone();
        if openable && resp.hovered() {
            p.rect_filled(rr, 0.0, t.c.hover_bg);
        }
        let mut x = rr.left();
        let mut clipped = Vec::new();
        for (k, &c) in shown.iter().enumerate() {
            let col = &v.columns[c];
            let cell = row.cells[c].as_ref();
            let (txt, color) = match cell {
                Some(cell) if !openable && cell.tone == Tone::Normal => {
                    (cell.text.as_str(), t.c.text_muted)
                }
                Some(cell) => (cell.text.as_str(), tone_color(t, cell.tone)),
                None => (
                    PENDING,
                    if openable {
                        t.c.text_primary
                    } else {
                        t.c.text_muted
                    },
                ),
            };
            let font = if col.numeric {
                num_font.clone()
            } else {
                text_font.clone()
            };
            let g = truncated(ui, txt, font, color, widths[k] - 2. * pad);
            if g.elided && resp.hovered() {
                clipped.push(txt);
            }
            let gx = if col.numeric {
                x + widths[k] - pad - g.size().x
            } else {
                x + pad
            };
            let gy = rr.top() + 8.0 + (Type::Body.line_height() - g.size().y) / 2.0;
            p.galley(pos2(gx, gy), g, color);
            if k == 0
                && !openable
                && let Some(hint) = &row.hint
            {
                let hg = truncated(
                    ui,
                    hint,
                    sans(Type::Micro.size(), Weight::Medium),
                    t.c.text_muted,
                    widths[k] - 2. * pad,
                );
                p.galley(
                    pos2(x + pad, rr.top() + 8.0 + Type::Body.line_height()),
                    hg,
                    t.c.text_muted,
                );
            }
            x += widths[k];
        }
        p.hline(
            rr.x_range(),
            rr.bottom() - 0.5,
            Stroke::new(1.0, t.c.border_subtle),
        );
        if resp.has_focus() {
            paint_focus_ring(&p, rr.shrink(4.), t.radii.xs, t);
        }
        if let Some(hint) = row.hint.as_deref().filter(|_| !openable) {
            clipped.push(hint);
        }
        if !clipped.is_empty() && resp.hovered() {
            resp.clone().on_hover_text(clipped.join("\n"));
        }
        if openable {
            let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
            if resp.clicked() {
                out.open = row.open.clone();
            }
        }
    }
}
