//! `TableBlock`: sortable headers, numeric columns right-aligned in tabular
//! mono, change tones, a row limit with Show all, and sideways scroll for
//! wide tables. Rows come inline or from a workspace / document file.

use egui::{Align2, Rect, ScrollArea, Sense, Stroke, Ui, pos2, vec2};

use super::Draw;
use std::sync::Arc;

use super::format::{cell_string, format_number, format_signed, to_csv, with_unit};
use super::frame::{BlockFrame, Caption, body_note, error_frame, foot_text, link, source_line};
use super::loader::{self, Load};
use super::spec::{Align, Cell, SortDir, TableColumn, TableSort, TableSpec};
use super::table_data::{CellTone, SourceRows, cell_tone, is_numeric_column, next_sort, sort_rows};
use crate::i18n::{interpolate, word};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::primitives::truncated;

const PAD_X: f32 = 10.0;
const ROW_H: f32 = 36.0;
const HEAD_H: f32 = 24.0;
const MAX_TEXT_COL: f32 = 320.0;
/// Rows measured for column widths.
const MEASURE_ROWS: usize = 200;

fn cell_text(value: &Cell, col: &TableColumn) -> String {
    match value {
        Cell::Num(n) => {
            let text = if col.tone.is_some() {
                format_signed(*n)
            } else {
                format_number(*n)
            };
            with_unit(&text, col.unit.as_deref())
        }
        Cell::Null => String::new(),
        other => cell_string(other),
    }
}

#[derive(Clone, Default)]
struct TableUi {
    sort: Option<TableSort>,
    show_all: bool,
}

/// The rows a grid draws: all rows, the shown ones in order, which
/// columns are numeric, and the sort in force.
struct Shown<'a> {
    rows: &'a [Vec<Cell>],
    order: &'a [usize],
    numeric: &'a [bool],
    sort: Option<&'a TableSort>,
}

fn grid(ui: &mut Ui, t: &ThemeTokens, spec: &TableSpec, g: Shown, state: &mut TableUi) {
    let Shown {
        rows,
        order,
        numeric,
        sort,
    } = g;
    let head_font = sans(Type::Caption.size(), Weight::Medium);
    let num_font = mono(Type::Caption.size(), Weight::Regular);
    let text_font = sans(Type::Code.size(), Weight::Regular);
    let font_for = |ci: usize| {
        if numeric[ci] || spec.columns[ci].mono {
            num_font.clone()
        } else {
            text_font.clone()
        }
    };
    let mut widths: Vec<f32> = spec
        .columns
        .iter()
        .map(|c| {
            ui.painter()
                .layout_no_wrap(format!("{} ↓", c.label), head_font.clone(), t.c.text_muted)
                .size()
                .x
        })
        .collect();
    for &ri in order.iter().take(MEASURE_ROWS) {
        for (ci, col) in spec.columns.iter().enumerate() {
            let s = cell_text(rows[ri].get(ci).unwrap_or(&Cell::Null), col);
            let w = ui
                .painter()
                .layout_no_wrap(s, font_for(ci), t.c.text_primary)
                .size()
                .x;
            widths[ci] = widths[ci].max(w);
        }
    }
    for (ci, w) in widths.iter_mut().enumerate() {
        if !numeric[ci] {
            *w = w.min(MAX_TEXT_COL);
        }
        *w += PAD_X * 2.0;
    }
    let avail = ui.available_width();
    let total: f32 = widths.iter().sum();
    if total < avail {
        let extra = (avail - total) / widths.len() as f32;
        widths.iter_mut().for_each(|w| *w += extra);
    }
    let total: f32 = widths.iter().sum();
    let right = |ci: usize| match spec.columns[ci].align {
        Some(Align::Right) => true,
        Some(Align::Left) => false,
        None => numeric[ci],
    };
    let mut clicked: Option<usize> = None;
    let scroll = ScrollArea::horizontal()
        .id_salt("rich-table-scroll")
        .auto_shrink([false, true]);
    scroll.show(ui, |ui| {
        let h = HEAD_H + ROW_H * order.len() as f32;
        let (rect, _) = ui.allocate_exact_size(vec2(total, h), Sense::hover());
        let p = ui.painter().clone();
        let mut x = rect.left();
        for (ci, col) in spec.columns.iter().enumerate() {
            let cell = Rect::from_min_size(pos2(x, rect.top()), vec2(widths[ci], HEAD_H));
            let resp = ui.interact(cell, ui.scope_id().with(("th", ci)), Sense::click());
            if resp.clicked() {
                clicked = Some(ci);
            }
            let color = if resp.hovered() {
                t.c.text_primary
            } else {
                t.c.text_muted
            };
            let mark = match sort {
                Some(s) if s.key == col.key => {
                    if s.dir == SortDir::Asc {
                        " ↑"
                    } else {
                        " ↓"
                    }
                }
                _ => "",
            };
            let label = format!("{}{mark}", col.label);
            let g = truncated(
                ui,
                &label,
                head_font.clone(),
                color,
                widths[ci] - PAD_X * 2.0,
            );
            let gx = if right(ci) {
                cell.right() - PAD_X - g.size().x
            } else {
                cell.left() + PAD_X
            };
            p.galley(pos2(gx, cell.top()), g, color);
            resp.on_hover_cursor(egui::CursorIcon::PointingHand);
            x += widths[ci];
        }
        p.hline(
            rect.x_range(),
            rect.top() + HEAD_H - 0.5,
            Stroke::new(1.0, t.c.data_track),
        );
        let pointer = ui.ctx().pointer_hover_pos();
        for (k, &ri) in order.iter().enumerate() {
            let rr = Rect::from_min_size(
                pos2(rect.left(), rect.top() + HEAD_H + k as f32 * ROW_H),
                vec2(total, ROW_H),
            );
            if !ui.is_rect_visible(rr) {
                continue;
            }
            if ui.is_enabled()
                && pointer.is_some_and(|q| rr.contains(q) && ui.clip_rect().contains(q))
            {
                p.rect_filled(rr, 0.0, t.c.hover_bg_subtle);
            }
            if k + 1 < order.len() {
                p.hline(
                    rr.x_range(),
                    rr.bottom() - 0.5,
                    Stroke::new(1.0, t.c.border_subtle),
                );
            }
            let mut x = rr.left();
            for (ci, col) in spec.columns.iter().enumerate() {
                let v = rows[ri].get(ci).unwrap_or(&Cell::Null);
                let color = match cell_tone(v, col.tone) {
                    Some(CellTone::Good) => t.c.diff_added_text,
                    Some(CellTone::Bad) => t.c.diff_removed_text,
                    None => t.c.text_primary,
                };
                let g = truncated(
                    ui,
                    &cell_text(v, col),
                    font_for(ci),
                    color,
                    widths[ci] - PAD_X * 2.0,
                );
                let (pos, align) = if right(ci) {
                    (
                        pos2(x + widths[ci] - PAD_X, rr.center().y),
                        Align2::RIGHT_CENTER,
                    )
                } else {
                    (pos2(x + PAD_X, rr.center().y), Align2::LEFT_CENTER)
                };
                let r = align.anchor_size(pos, g.size());
                p.galley(r.min, g, color);
                x += widths[ci];
            }
        }
    });
    if let Some(ci) = clicked {
        state.sort = Some(next_sort(sort, &spec.columns[ci].key, numeric[ci]));
    }
}

pub fn table(ui: &mut Ui, t: &ThemeTokens, spec: &TableSpec, d: &Draw) {
    let loaded: Option<Load<Arc<SourceRows>>> = spec
        .source
        .as_deref()
        .map(|path| loader::table_rows(ui, d, path, &spec.columns));
    let caption = spec
        .caption
        .clone()
        .unwrap_or_else(|| word!("chat", "rich_block_caption_table").into());
    match &loaded {
        Some(Load::Error(e)) => {
            error_frame(ui, t, d.kind(), e, d.source, d.id);
            return;
        }
        Some(Load::Loading) => {
            BlockFrame {
                kind: d.kind(),
                caption: Caption::from(caption),
                source: d.source,
                copy: None,
                id: d.id,
            }
            .show(
                ui,
                t,
                |ui| {
                    body_note(
                        ui,
                        t,
                        &interpolate(
                            word!("chat", "rich_block_loading_source"),
                            &[("path", &spec.source.as_deref().unwrap_or(""))],
                        ),
                    )
                },
                None,
            );
            return;
        }
        _ => {}
    }
    let (rows, src): (&[Vec<Cell>], Option<&SourceRows>) = match &loaded {
        Some(Load::Ready(r)) => (&r.rows, Some(&**r)),
        _ => (spec.rows.as_deref().unwrap_or(&[]), None),
    };
    let state_id = d.id.with("table-ui");
    let mut state: TableUi = ui.data(|m| m.get_temp(state_id)).unwrap_or_default();
    let sort = state
        .sort
        .clone()
        .filter(|s| spec.columns.iter().any(|c| c.key == s.key))
        .or_else(|| spec.sort.clone());
    let numeric: Vec<bool> = (0..spec.columns.len())
        .map(|ci| is_numeric_column(rows, ci))
        .collect();
    let order = sort_rows(rows, &spec.columns, sort.as_ref());
    let limited = spec
        .limit
        .is_some_and(|l| !state.show_all && order.len() > l);
    let shown: &[usize] = if limited {
        &order[..spec.limit.unwrap_or(order.len())]
    } else {
        &order
    };
    let before = (state.sort.clone(), state.show_all);
    let copy = || {
        let all: Vec<&Vec<Cell>> = order.iter().map(|&i| &rows[i]).collect();
        to_csv(&spec.columns, &all)
    };
    let mut show_all = state.show_all;
    let sorted_label = sort
        .as_ref()
        .and_then(|s| spec.columns.iter().find(|c| c.key == s.key))
        .map(|c| c.label.clone());
    BlockFrame {
        kind: d.kind(),
        caption: Caption::from(caption),
        source: d.source,
        copy: Some(&copy),
        id: d.id,
    }
    .show(
        ui,
        t,
        |ui| {
            if order.is_empty() {
                body_note(ui, t, word!("chat", "rich_block_empty_table"));
            } else {
                let g = Shown {
                    rows,
                    order: shown,
                    numeric: &numeric,
                    sort: sort.as_ref(),
                };
                grid(ui, t, spec, g, &mut state);
            }
        },
        Some(&mut |ui: &mut Ui| {
            if limited || show_all {
                crate::ui::primitives::label(
                    ui,
                    crate::ui::primitives::text_font(
                        interpolate(
                            word!("chat", "rich_block_rows_shown"),
                            &[("shown", &shown.len()), ("total", &order.len())],
                        ),
                        mono(Type::Caption.size(), Weight::Regular),
                        t.c.text_muted,
                    ),
                );
            }
            if limited && link(ui, t, word!("chat", "rich_block_show_all")).clicked() {
                show_all = true;
            }
            if show_all
                && spec.limit.is_some_and(|l| order.len() > l)
                && link(ui, t, word!("chat", "rich_block_show_fewer")).clicked()
            {
                show_all = false;
            }
            if let Some(r) = src {
                if r.total > r.rows.len() {
                    foot_text(
                        ui,
                        t,
                        &interpolate(
                            word!("chat", "rich_block_source_capped"),
                            &[("count", &r.rows.len()), ("total", &r.total)],
                        ),
                    );
                }
                if r.file_truncated {
                    foot_text(ui, t, word!("chat", "rich_block_source_truncated"));
                }
            }
            if let Some(l) = &sorted_label {
                foot_text(
                    ui,
                    t,
                    &interpolate(word!("chat", "rich_block_sorted_by"), &[("label", l)]),
                );
            }
            source_line(
                ui,
                t,
                spec.source.as_deref().or(spec.source_label.as_deref()),
                spec.as_of.as_deref(),
            );
        }),
    );
    state.show_all = show_all;
    if (state.sort.clone(), state.show_all) != before {
        ui.data_mut(|m| m.insert_temp(state_id, state));
    }
}
