//! "Usage by model": recorded turns grouped by harness,
//! backend kind and model, with tokens, turns and cost per group.

use claudette::model::usage_breakdown::{UNKNOWN_MODEL, UsageBreakdownRow, UsageRange};
use claudette::usage::pricing;
use egui::{Rect, Sense, Stroke, Ui, pos2, vec2};

use crate::backend::Command;
use crate::format::format_count;
use crate::i18n::{t as tr, tf};
use crate::state::AppState;
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::primitives::{Level, paint_edge_highlight, radius, surface_frame, truncated};

const NS: &str = "common";
const RANGES: [UsageRange; 3] = [UsageRange::Day, UsageRange::Week, UsageRange::Month];

/// A group's cost as the row shows it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum RowCost {
    Reported(f64),
    /// Estimated from list prices: by the backend when it recorded the turn,
    /// or here from `claudette::usage::pricing` when it recorded none.
    Estimated(f64),
    /// No price known.
    Unpriced,
}

/// Every token the group used (`rowTokens`).
pub fn row_tokens(r: &UsageBreakdownRow) -> i64 {
    r.input_tokens
        + r.output_tokens
        + r.cache_read_tokens
        + r.cache_creation_tokens
        + r.subagent_tokens
}

/// The row's cost. A group with no recorded cost falls back to the
/// `llm-prices` table, so a known model is never shown as unpriced.
pub fn row_cost(r: &UsageBreakdownRow) -> RowCost {
    match r.cost {
        Some(c) if r.estimated_turns > 0 => RowCost::Estimated(c),
        Some(c) => RowCost::Reported(c),
        None if r.model != UNKNOWN_MODEL => pricing::lookup(&r.model)
            .map_or(RowCost::Unpriced, |p| {
                RowCost::Estimated(p.cost(r.input_tokens, r.output_tokens))
            }),
        None => RowCost::Unpriced,
    }
}

/// `formatUsd`: `$12.34`, `$1.2k`.
pub fn format_usd(n: f64) -> String {
    if n >= 1000.0 {
        format!("${:.1}k", n / 1000.0)
    } else {
        format!("${n:.2}")
    }
}

/// The cost cell's text: "—", "est. $1.20" or "$1.20".
pub fn cost_text(c: RowCost) -> String {
    match c {
        RowCost::Unpriced => "\u{2014}".into(),
        RowCost::Estimated(v) => format!("{} {}", tr(NS, "metrics_usage_est"), format_usd(v)),
        RowCost::Reported(v) => format_usd(v),
    }
}

/// `harnessLabel`.
pub fn harness_label(id: Option<&str>) -> String {
    match id {
        None => tr(NS, "metrics_usage_unknown_harness").into(),
        Some("claude_code") => tr(NS, "metrics_usage_harness_claude_code").into(),
        Some("codex_app_server") => tr(NS, "metrics_usage_harness_codex").into(),
        Some("antigravity_acp") => tr(NS, "metrics_usage_harness_antigravity").into(),
        Some(other) => other.into(),
    }
}

fn range_label(r: UsageRange) -> &'static str {
    match r {
        UsageRange::Day => tr(NS, "metrics_usage_range_24h"),
        UsageRange::Week => tr(NS, "metrics_usage_range_7d"),
        UsageRange::Month => tr(NS, "metrics_usage_range_30d"),
    }
}

/// The panel (`.panel.panelFull`): a level 2 surface, 16px padding.
pub fn show(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens) {
    let inner = surface_frame(t, Level::Raised, 16.0).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing = vec2(0.0, 0.0);
        header(ui, s, t);
        let b = &s.usage.breakdown;
        if let Some(e) = &b.error {
            ui.add_space(12.0);
            ui.label(
                egui::RichText::new(tf(NS, "metrics_usage_error", &[("error", e)]))
                    .font(sans(11.0, Weight::Regular))
                    .color(t.c.text_dim),
            );
        }
        match b.rows.as_deref() {
            Some([]) => {
                ui.add_space(12.0);
                ui.label(
                    egui::RichText::new(tr(NS, "metrics_usage_empty"))
                        .font(sans(Type::Caption.size(), Weight::Medium))
                        .color(t.c.text_muted),
                );
            }
            Some(rows) => {
                ui.add_space(12.0);
                let max = rows.iter().map(row_tokens).max().unwrap_or(0).max(0);
                for (i, r) in rows.iter().enumerate() {
                    if i > 0 {
                        ui.add_space(6.0);
                    }
                    row(ui, t, r, max);
                }
            }
            None => {}
        }
    });
    paint_edge_highlight(
        ui.painter(),
        inner.response.rect,
        t.radii.lg,
        t.c.edge_highlight,
    );
}

/// `.header`: title | 24h · 7d · 30d switch.
fn header(ui: &mut Ui, s: &mut AppState, t: &ThemeTokens) {
    let w = ui.available_width();
    let (row, _) = ui.allocate_exact_size(vec2(w, 20.0), Sense::hover());
    let p = ui.painter().clone();
    let title = p.layout_no_wrap(
        tr(NS, "metrics_usage_title").into(),
        sans(Type::BodyStrong.size(), Weight::SemiBold),
        t.c.text_primary,
    );
    p.galley(
        pos2(row.left(), row.center().y - title.size().y / 2.0),
        title,
        t.c.text_primary,
    );
    // `.rangeSwitch`: 1px divider border, radius sm; buttons 2×8, 10.5px.
    let font = sans(10.5, Weight::Regular);
    let galleys: Vec<_> = RANGES
        .iter()
        .map(|r| {
            p.layout_no_wrap(
                range_label(*r).into(),
                font.clone(),
                egui::Color32::PLACEHOLDER,
            )
        })
        .collect();
    let total: f32 = galleys.iter().map(|g| g.size().x + 16.0).sum();
    let sw = Rect::from_min_size(
        pos2(row.right() - total - 2.0, row.center().y - 9.0),
        vec2(total + 2.0, 18.0),
    );
    let mut x = sw.left() + 1.0;
    let mut picked = None;
    for (r, g) in RANGES.iter().zip(galleys) {
        let br = Rect::from_min_size(pos2(x, sw.top() + 1.0), vec2(g.size().x + 16.0, 16.0));
        let resp = ui
            .interact(
                br,
                ui.scope_id().with(("usage-range", range_label(*r))),
                Sense::click(),
            )
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let on = *r == s.usage.breakdown.range;
        resp.widget_info(|| {
            let group = tr(NS, "metrics_usage_range_label");
            let name = format!("{group}: {}", range_label(*r));
            egui::WidgetInfo::selected(egui::Role::RadioButton, true, on, name)
        });
        if on || resp.hovered() {
            p.rect_filled(br, 0.0, t.c.hover_bg);
        }
        let fg = if on {
            t.c.accent_primary
        } else {
            t.c.text_muted
        };
        p.galley(
            pos2(br.left() + 8.0, br.center().y - g.size().y / 2.0),
            g,
            fg,
        );
        if resp.clicked() && !on {
            picked = Some(*r);
        }
        x = br.right();
    }
    p.rect_stroke(
        sw,
        radius(t.radii.sm),
        Stroke::new(1.0, t.c.divider),
        egui::StrokeKind::Inside,
    );
    if let Some(r) = picked {
        s.usage.breakdown.range = r;
        let cmd = s.usage.breakdown.request();
        s.send(Command::Metrics(cmd));
    }
}

/// `.row`: name + harness | cost; an 8px bar sized to the group's share of
/// the largest; tokens · turns · unpriced turns.
fn row(ui: &mut Ui, t: &ThemeTokens, r: &UsageBreakdownRow, max: i64) {
    let w = ui.available_width();
    let (rect, resp) =
        ui.allocate_exact_size(vec2(w, 16.0 + 3.0 + 8.0 + 3.0 + 14.0), Sense::hover());
    let p = ui.painter().clone();
    let tokens = row_tokens(r);
    let cost = row_cost(r);
    let cost_g = p.layout_no_wrap(
        cost_text(cost),
        mono(11.5, Weight::Regular),
        t.c.accent_primary,
    );
    let cost_x = rect.right() - cost_g.size().x;
    p.galley(
        pos2(cost_x, rect.top() + (16.0 - cost_g.size().y) / 2.0),
        cost_g,
        t.c.accent_primary,
    );
    let model = if r.model == UNKNOWN_MODEL {
        tr(NS, "metrics_usage_unknown_model").to_string()
    } else {
        r.model.clone()
    };
    let name_room = cost_x - rect.left() - 8.0;
    let name = truncated(
        ui,
        &model,
        sans(11.5, Weight::Regular),
        t.c.text_primary,
        name_room,
    );
    let nx = rect.left() + name.size().x;
    p.galley(
        pos2(rect.left(), rect.top() + (16.0 - name.size().y) / 2.0),
        name,
        t.c.text_primary,
    );
    if nx + 6.0 < cost_x - 8.0 {
        let h = truncated(
            ui,
            &harness_label(r.harness.as_deref()),
            mono(10.5, Weight::Regular),
            t.c.text_dim,
            cost_x - 8.0 - nx - 6.0,
        );
        p.galley(
            pos2(nx + 6.0, rect.top() + (16.0 - h.size().y) / 2.0),
            h,
            t.c.text_dim,
        );
    }
    let pct = if max > 0 {
        tokens as f32 / max as f32
    } else {
        0.0
    };
    let bar_w = (w * pct).max(4.0);
    p.rect_filled(
        Rect::from_min_size(pos2(rect.left(), rect.top() + 19.0), vec2(bar_w, 8.0)),
        radius(4.0),
        t.c.accent_primary,
    );
    let mut sub = vec![
        tf(
            NS,
            "metrics_usage_tokens",
            &[("tokens", &format_count(tokens as f64))],
        ),
        tf(NS, "metrics_usage_turns", &[("count", &r.turns)]),
    ];
    if r.cost.is_some() && r.unpriced_turns > 0 {
        sub.push(tf(
            NS,
            "metrics_usage_partly_unpriced",
            &[("count", &r.unpriced_turns)],
        ));
    }
    // The bar is paint only, so the row's name carries what it shows.
    let spoken = format!(
        "{model}, {}, {}, {}, {}",
        harness_label(r.harness.as_deref()),
        cost_text(cost),
        tf(
            NS,
            "metrics_usage_bar_aria",
            &[("tokens", &format_count(tokens as f64))]
        ),
        sub[1..].join(", "),
    );
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &spoken));
    let mut x = rect.left();
    for line in sub {
        let g = p.layout_no_wrap(line, mono(10.5, Weight::Regular), t.c.text_muted);
        p.galley(pos2(x, rect.top() + 30.0), g.clone(), t.c.text_muted);
        x += g.size().x + 8.0;
    }
    let tip = match cost {
        RowCost::Unpriced => Some(tr(NS, "metrics_usage_unpriced_tooltip")),
        RowCost::Estimated(_) => Some(tr(NS, "metrics_usage_est_tooltip")),
        RowCost::Reported(_) => None,
    };
    if let Some(tip) = tip {
        resp.on_hover_text(tip);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(model: &str, cost: Option<f64>, estimated_turns: i64) -> UsageBreakdownRow {
        UsageBreakdownRow {
            harness: Some("claude_code".into()),
            backend_kind: Some("anthropic".into()),
            model: model.into(),
            turns: 3,
            input_tokens: 1_000_000,
            output_tokens: 1_000_000,
            cache_read_tokens: 10,
            cache_creation_tokens: 20,
            subagent_tokens: 30,
            cost,
            estimated_cost: 0.0,
            estimated_turns,
            unpriced_turns: 0,
        }
    }

    #[test]
    fn tokens_sum_every_kind() {
        assert_eq!(row_tokens(&row("m", None, 0)), 2_000_060);
    }

    #[test]
    fn cost_prefers_recorded_then_pricing_table() {
        assert_eq!(row_cost(&row("x", Some(1.5), 0)), RowCost::Reported(1.5));
        assert_eq!(row_cost(&row("x", Some(1.5), 2)), RowCost::Estimated(1.5));
        assert_eq!(row_cost(&row(UNKNOWN_MODEL, None, 0)), RowCost::Unpriced);
        assert_eq!(
            row_cost(&row("not-a-real-model-xyz", None, 0)),
            RowCost::Unpriced
        );
        // A known model with no recorded cost takes its list price.
        let price = pricing::lookup("gpt-6.3-astra").unwrap();
        assert_eq!(
            row_cost(&row("gpt-6.3-astra", None, 0)),
            RowCost::Estimated(price.cost(1_000_000, 1_000_000))
        );
    }

    #[test]
    fn cost_and_harness_labels() {
        assert_eq!(cost_text(RowCost::Unpriced), "\u{2014}");
        assert_eq!(cost_text(RowCost::Reported(2.5)), "$2.50");
        assert_eq!(cost_text(RowCost::Estimated(1234.0)), "est. $1.2k");
        assert_eq!(harness_label(Some("codex_app_server")), "Codex");
        assert_eq!(harness_label(None), "unknown harness");
        assert_eq!(harness_label(Some("pi")), "pi");
    }
}
