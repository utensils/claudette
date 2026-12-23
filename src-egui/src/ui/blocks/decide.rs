//! The decision blocks: `CalloutBlock`, `ChoiceBlock`, `DecisionBlock` and
//! `PlanBlock`.

use std::sync::Arc;

use egui::text::{LayoutJob, TextFormat};
use egui::{Galley, Rect, Sense, Shape, Stroke, StrokeKind, Ui, pos2, vec2};

use super::Draw;
use super::format::{choice_markdown, decision_markdown};
use super::frame::{BlockFrame, Caption, badge, foot_text, link, wrap};
use super::geometry::{local_now, plan_layout};
use super::host::{BlockIntent, push_intent};
use super::spec::{
    CalloutKind, CalloutSpec, ChoiceSpec, DecisionSpec, PlanSpec, PlanStep, PlanUnit,
};
use crate::i18n::{interpolate, word};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, sans};
use crate::ui::icons;
use crate::ui::primitives::{Button, radius, truncated};

/// Narrow layouts switch at this block width (`@container (max-width: 480px)`).
pub const NARROW: f32 = 480.0;

/// The ask, a risk, a note or a caveat: a glyph and a word, never colour alone.
pub fn callout(ui: &mut Ui, t: &ThemeTokens, spec: &CalloutSpec) {
    ui.add_space(12.0);
    let w = ui.available_width();
    let text_w = (w - 28.0 - 16.0 - 12.0).max(40.0);
    let body = sans(Type::Body.size(), Weight::Regular);
    let mut job = LayoutJob::default();
    let fmt = |font, color| TextFormat {
        font_id: font,
        color,
        line_height: Some(Type::Body.line_height()),
        ..Default::default()
    };
    job.append(
        spec.level.word(),
        0.0,
        fmt(sans(Type::Body.size(), Weight::SemiBold), t.c.text_primary),
    );
    job.append(": ", 0.0, fmt(body.clone(), t.c.text_primary));
    job.append(&spec.text, 0.0, fmt(body.clone(), t.c.text_primary));
    if let Some(by) = &spec.by {
        job.append(
            &interpolate(word!("chat", "rich_block_callout_by"), &[("by", by)]),
            8.0,
            fmt(body, t.c.text_muted),
        );
    }
    job.wrap.max_width = text_w;
    let g = ui.fonts_mut(|f| f.layout_job(job));
    let h = g.size().y.max(16.0) + 24.0;
    let (rect, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        p.rect(
            rect,
            radius(t.radii.lg),
            t.c.surface_raised,
            Stroke::new(1.0, t.c.text_separator),
            StrokeKind::Inside,
        );
        let tint = match spec.level {
            CalloutKind::Ask => t.c.accent_warning,
            CalloutKind::Risk => t.c.accent_error,
            CalloutKind::Note => t.c.accent_info,
            CalloutKind::Caveat => t.c.text_muted,
        };
        icons::paint(
            p,
            Rect::from_min_size(
                pos2(rect.left() + 14.0, rect.top() + 14.0),
                vec2(16.0, 16.0),
            ),
            spec.level.glyph(),
            tint,
        );
        p.galley(
            pos2(rect.left() + 14.0 + 16.0 + 12.0, rect.top() + 12.0),
            g,
            t.c.text_primary,
        );
    }
    ui.add_space(12.0);
}

fn cell_galley(ui: &Ui, s: &str, color: egui::Color32, w: f32, strong: bool) -> Arc<Galley> {
    let weight = if strong {
        Weight::Medium
    } else {
        Weight::Regular
    };
    wrap(ui, s, sans(Type::Caption.size(), weight), color, w)
}

/// Room for the `Recommended` badge and the gap before it.
const BADGE_W: f32 = 96.0;

fn choice_table(ui: &mut Ui, t: &ThemeTokens, spec: &ChoiceSpec) {
    let w = ui.available_width();
    let n = spec.options.len();
    let first = (w * 0.24).clamp(80.0, 180.0);
    let col = (w - first) / n.max(1) as f32;
    let pad = 8.0;
    // Header row.
    // The badge sits beside a name that leaves room for it, else below.
    let heads: Vec<(Arc<Galley>, bool)> = spec
        .options
        .iter()
        .map(|o| {
            let name = format!("{} · {}", o.id, o.name);
            let g = cell_galley(ui, &name, t.c.text_primary, col - pad * 2.0, true);
            let below = o.recommended && g.size().x + BADGE_W > col - pad * 2.0;
            (g, below)
        })
        .collect();
    let crit_head = cell_galley(
        ui,
        word!("chat", "rich_block_choice_criterion"),
        t.c.text_dim,
        first - pad * 2.0,
        true,
    );
    let head_h = heads
        .iter()
        .map(|(g, below)| g.size().y + if *below { 22.0 } else { 0.0 })
        .fold(crit_head.size().y, f32::max)
        + pad * 2.0;
    let mut rows: Vec<(Arc<Galley>, Vec<Arc<Galley>>, f32)> = Vec::new();
    for (ci, c) in spec.criteria.iter().enumerate() {
        let name = cell_galley(ui, c, t.c.text_dim, first - pad * 2.0, false);
        let cells: Vec<Arc<Galley>> = spec
            .options
            .iter()
            .map(|o| cell_galley(ui, &o.cells[ci], t.c.text_muted, col - pad * 2.0, false))
            .collect();
        let h = cells
            .iter()
            .map(|g| g.size().y)
            .fold(name.size().y, f32::max)
            + pad * 2.0;
        rows.push((name, cells, h));
    }
    let total = head_h + rows.iter().map(|r| r.2).sum::<f32>();
    let (rect, _) = ui.allocate_exact_size(vec2(w, total), Sense::hover());
    if !ui.is_rect_visible(rect) {
        return;
    }
    let p = ui.painter().clone();
    for (oi, o) in spec.options.iter().enumerate() {
        if o.recommended {
            let x = rect.left() + first + oi as f32 * col;
            p.rect_filled(
                Rect::from_min_size(pos2(x, rect.top()), vec2(col, total)),
                0.0,
                t.c.hover_bg_subtle,
            );
        }
    }
    p.galley(rect.min + vec2(pad, pad), crit_head, t.c.text_dim);
    for (oi, (o, (g, below))) in spec.options.iter().zip(heads).enumerate() {
        let x = rect.left() + first + oi as f32 * col + pad;
        let badge_at = if below {
            pos2(x, rect.top() + pad + g.size().y + 4.0)
        } else {
            pos2(x + g.size().x + 6.0, rect.top() + pad)
        };
        p.galley(pos2(x, rect.top() + pad), g, t.c.text_primary);
        if o.recommended {
            let mut child = ui.new_child(
                egui::UiBuilder::new().max_rect(Rect::from_min_size(badge_at, vec2(BADGE_W, 20.0))),
            );
            badge(&mut child, t, word!("chat", "rich_block_recommended"));
        }
    }
    let mut y = rect.top() + head_h;
    for (name, cells, h) in rows {
        p.hline(rect.x_range(), y + 0.5, Stroke::new(1.0, t.c.data_track));
        p.galley(pos2(rect.left() + pad, y + pad), name, t.c.text_dim);
        for (oi, g) in cells.into_iter().enumerate() {
            let x = rect.left() + first + oi as f32 * col + pad;
            p.galley(pos2(x, y + pad), g, t.c.text_muted);
        }
        y += h;
    }
}

fn choice_cards(ui: &mut Ui, t: &ThemeTokens, spec: &ChoiceSpec) {
    ui.spacing_mut().item_spacing.y = 8.0;
    for o in &spec.options {
        let w = ui.available_width();
        let fill = if o.recommended {
            t.c.hover_bg_subtle
        } else {
            egui::Color32::TRANSPARENT
        };
        egui::Frame::NONE
            .fill(fill)
            .stroke(Stroke::new(1.0, t.c.data_track))
            .corner_radius(radius(t.radii.md))
            .inner_margin(egui::Margin::same(10))
            .show(ui, |ui| {
                ui.set_width(w - 22.0);
                ui.horizontal(|ui| {
                    crate::ui::primitives::label(
                        ui,
                        crate::ui::primitives::text_font(
                            format!("{} · {}", o.id, o.name),
                            sans(Type::Caption.size(), Weight::Medium),
                            t.c.text_primary,
                        ),
                    );
                    if o.recommended {
                        badge(ui, t, word!("chat", "rich_block_recommended"));
                    }
                });
                for (ci, c) in spec.criteria.iter().enumerate() {
                    ui.add_space(4.0);
                    let g = cell_galley(ui, c, t.c.text_dim, ui.available_width(), false);
                    let (r, _) = ui.allocate_exact_size(g.size(), Sense::hover());
                    ui.painter().galley(r.min, g, t.c.text_dim);
                    let g = cell_galley(
                        ui,
                        &o.cells[ci],
                        t.c.text_muted,
                        ui.available_width(),
                        false,
                    );
                    let (r, _) = ui.allocate_exact_size(g.size(), Sense::hover());
                    ui.painter().galley(r.min, g, t.c.text_muted);
                }
            });
        ui.add_space(8.0);
    }
}

/// Two to four options set against the same criteria. Choose hands the
/// pick to the composer as a reply; it never blocks anything.
pub fn choice(ui: &mut Ui, t: &ThemeTokens, spec: &ChoiceSpec, d: &Draw) {
    let copy = || choice_markdown(spec);
    let session = d.host.chat_session_id.clone();
    let mut foot = |ui: &mut Ui| {
        let Some(cs) = &session else {
            return;
        };
        foot_text(ui, t, word!("chat", "rich_block_choice_note"));
        for o in &spec.options {
            let label = interpolate(word!("chat", "rich_block_choose"), &[("id", &o.id)]);
            let b = if o.recommended {
                Button::primary(&label)
            } else {
                Button::new(&label)
            };
            let r = b.small().show(ui, t).on_hover_text(interpolate(
                word!("chat", "rich_block_choose_named"),
                &[("id", &o.id), ("name", &o.name)],
            ));
            if r.clicked() {
                push_intent(
                    ui,
                    BlockIntent::Choose {
                        chat_session_id: cs.clone(),
                        document: d.host.document.clone(),
                        option_id: o.id.clone(),
                        option_name: o.name.clone(),
                        caption: spec.caption.clone(),
                    },
                );
            }
        }
    };
    BlockFrame {
        kind: d.kind(),
        caption: Caption::from(spec.caption.clone()),
        source: d.source,
        copy: Some(&copy),
        id: d.id,
    }
    .show(
        ui,
        t,
        |ui| {
            if ui.available_width() < NARROW {
                choice_cards(ui, t, spec);
            } else {
                choice_table(ui, t, spec);
            }
        },
        session
            .is_some()
            .then_some(&mut foot as &mut dyn FnMut(&mut Ui)),
    );
}

pub fn decision(ui: &mut Ui, t: &ThemeTokens, spec: &DecisionSpec, d: &Draw) {
    let copy = || decision_markdown(spec);
    let mut rows: Vec<(&str, String)> = vec![
        (
            word!("chat", "rich_block_decision_decided"),
            spec.decided.clone(),
        ),
        (
            word!("chat", "rich_block_decision_because"),
            spec.because.clone(),
        ),
    ];
    if !spec.rejected.is_empty() {
        rows.push((
            word!("chat", "rich_block_decision_rejected"),
            spec.rejected.join("\n"),
        ));
    }
    if let Some(r) = &spec.revisit_if {
        rows.push((word!("chat", "rich_block_decision_revisit_if"), r.clone()));
    }
    if let Some(s) = &spec.supersedes {
        rows.push((word!("chat", "rich_block_decision_supersedes"), s.clone()));
    }
    let session = d.host.chat_session_id.clone();
    let mut foot = |ui: &mut Ui| {
        if let Some(cs) = &session
            && link(ui, t, word!("chat", "rich_block_decision_accept"))
                .on_hover_text(word!("chat", "rich_block_decision_accept_hint"))
                .clicked()
        {
            push_intent(
                ui,
                BlockIntent::AcceptDecision {
                    chat_session_id: cs.clone(),
                    document: d.host.document.clone(),
                    decided: spec.decided.clone(),
                },
            );
        }
    };
    BlockFrame {
        kind: d.kind(),
        caption: Caption::from(word!("chat", "rich_block_caption_decision")),
        source: d.source,
        copy: Some(&copy),
        id: d.id,
    }
    .show(
        ui,
        t,
        |ui| {
            let w = ui.available_width();
            let narrow = w < NARROW;
            let font = sans(Type::Caption.size(), Weight::Regular);
            for (i, (term, value)) in rows.iter().enumerate() {
                if i > 0 {
                    ui.add_space(8.0);
                }
                let tg = wrap(
                    ui,
                    term,
                    font.clone(),
                    t.c.text_dim,
                    if narrow { w } else { 96.0 },
                );
                let vw = if narrow { w } else { w - 96.0 - 12.0 };
                let mut job =
                    LayoutJob::simple(value.clone(), font.clone(), t.c.text_primary, vw.max(20.0));
                for s in &mut job.sections {
                    s.format.line_height = Some(18.0);
                }
                let vg = ui.fonts_mut(|f| f.layout_job(job));
                let h = if narrow {
                    tg.size().y + vg.size().y
                } else {
                    tg.size().y.max(vg.size().y)
                };
                let (r, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
                let tgh = tg.size().y;
                ui.painter().galley(r.min, tg, t.c.text_dim);
                let vpos = if narrow {
                    pos2(r.left(), r.top() + tgh)
                } else {
                    pos2(r.left() + 96.0 + 12.0, r.top())
                };
                ui.painter().galley(vpos, vg, t.c.text_primary);
            }
        },
        session
            .is_some()
            .then_some(&mut foot as &mut dyn FnMut(&mut Ui)),
    );
}

fn plan_column_label(unit: PlanUnit, id: usize, i: usize) -> String {
    match unit {
        PlanUnit::Week if i == 0 => word!("chat", "rich_block_plan_this_week").into(),
        PlanUnit::Week => interpolate(word!("chat", "rich_block_plan_weeks_ahead"), &[("n", &i)]),
        PlanUnit::Day => word!("common", "date_weekdays")
            .split('|')
            .nth(id % 7)
            .unwrap_or_default()
            .to_string(),
    }
}

/// A plan row's accessible name (`PlanBlock.tsx`).
fn step_label(
    spec: &PlanSpec,
    step: &PlanStep,
    start: usize,
    span: usize,
    ids: &[usize],
) -> String {
    let column = |i: usize| plan_column_label(spec.unit, ids.get(i).copied().unwrap_or(i), i);
    let last = start.max((start + span).saturating_sub(1));
    let mut out = interpolate(
        word!("chat", "rich_block_plan_step"),
        &[
            ("name", &step.name),
            ("from", &column(start)),
            ("to", &column(last)),
        ],
    );
    if step.visible {
        out = format!("{out}, {}", word!("chat", "rich_block_plan_visible"));
    }
    out
}

/// Steps against days or weeks with a today line from the local clock.
/// Coral marks the one step users will see.
pub fn plan(ui: &mut Ui, t: &ThemeTokens, spec: &PlanSpec, d: &Draw) {
    let (today, moment) = local_now();
    let layout = plan_layout(spec, today, moment);
    let copy = || {
        spec.steps
            .iter()
            .map(|s| format!("- {}", s.name))
            .collect::<Vec<_>>()
            .join("\n")
    };
    let has_visible = spec.steps.iter().any(|s| s.visible);
    let mut foot = |ui: &mut Ui| {
        foot_text(ui, t, word!("chat", "rich_block_plan_today_note"));
        if has_visible {
            foot_text(ui, t, word!("chat", "rich_block_plan_visible_note"));
        }
    };
    BlockFrame {
        kind: d.kind(),
        caption: Caption::from(spec.caption.clone()),
        source: d.source,
        copy: Some(&copy),
        id: d.id,
    }
    .show(
        ui,
        t,
        |ui| {
            let w = ui.available_width();
            let name_w = if w < NARROW { 84.0 } else { 140.0 };
            let row_h = 28.0;
            let h = row_h * (spec.steps.len() + 1) as f32;
            let (rect, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
            if !ui.is_rect_visible(rect) {
                return;
            }
            let p = ui.painter();
            let track_x = rect.left() + name_w;
            let track_w = (w - name_w).max(10.0);
            let cols = layout.columns.max(1);
            let col_w = track_w / cols as f32;
            let tick = sans(Type::Micro.size(), Weight::Regular);
            for (i, id) in layout.column_ids.iter().enumerate() {
                let label = plan_column_label(spec.unit, *id, i);
                let probe = p.layout_no_wrap(label.clone(), tick.clone(), t.c.text_dim);
                let label = if probe.size().x > col_w - 2.0 {
                    label.chars().next().map(String::from).unwrap_or_default()
                } else {
                    label
                };
                p.text(
                    pos2(track_x + col_w * (i as f32 + 0.5), rect.top() + row_h / 2.0),
                    egui::Align2::CENTER_CENTER,
                    label,
                    tick.clone(),
                    t.c.text_dim,
                );
            }
            p.hline(
                rect.x_range(),
                rect.top() + row_h - 0.5,
                Stroke::new(1.0, t.c.data_track),
            );
            for (si, (step, bar)) in spec.steps.iter().zip(&layout.bars).enumerate() {
                let top = rect.top() + row_h * (si + 1) as f32;
                let name = truncated(
                    ui,
                    &step.name,
                    sans(Type::Caption.size(), Weight::Regular),
                    t.c.text_primary,
                    name_w - 8.0,
                );
                p.galley(
                    pos2(rect.left(), top + (row_h - name.size().y) / 2.0),
                    name,
                    t.c.text_primary,
                );
                for c in 1..cols {
                    p.vline(
                        track_x + c as f32 * col_w - 0.5,
                        top..=(top + row_h),
                        Stroke::new(1.0, t.c.data_track),
                    );
                }
                let row = Rect::from_min_size(pos2(rect.left(), top), vec2(w, row_h));
                let label = step_label(spec, step, bar.start_col, bar.span, &layout.column_ids);
                ui.interact(
                    row,
                    ui.scope_id().with(("plan-step", d.id, si)),
                    Sense::hover(),
                )
                .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &label));
                if bar.span > 0 {
                    let br = Rect::from_min_size(
                        pos2(track_x + bar.start_col as f32 * col_w + 1.0, top + 8.0),
                        vec2(bar.span as f32 * col_w - 2.0, row_h - 16.0),
                    );
                    let color = if step.visible {
                        t.c.data_highlight
                    } else {
                        t.c.data_base
                    };
                    p.rect_filled(br, radius(2.0), color);
                }
                if si + 1 < spec.steps.len() {
                    p.hline(
                        rect.x_range(),
                        top + row_h - 0.5,
                        Stroke::new(1.0, t.c.data_track),
                    );
                }
            }
            let tx = track_x + (layout.today as f32).clamp(0.0, 1.0) * track_w;
            p.extend(Shape::dashed_line(
                &[pos2(tx, rect.top()), pos2(tx, rect.bottom())],
                Stroke::new(1.0, t.c.text_dim),
                3.0,
                3.0,
            ));
        },
        Some(&mut foot),
    );
}
