//! WorkspaceCard and MicroStats. The model yields space first, then the
//! chip elides. The ranged cost stays legible even on a narrow project card.
use crate::{
    format::{format_churn, format_cost, format_count},
    i18n::{t, tf},
    state::AppState,
    theme::{ThemeTokens, fonts::Type},
    ui::primitives::truncated,
};
use claudette::model::WorkspaceMetrics;
use egui::{Align2, Color32, Rect, Sense, Stroke, TextFormat, Ui, pos2, text::LayoutJob};

fn activity(m: &WorkspaceMetrics, theme: &ThemeTokens, width: f32) -> LayoutJob {
    let c = &theme.c;
    let mut job = LayoutJob::default();
    job.wrap.max_width = width.max(1.);
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    let mut add = |value: &str, color: Color32, separate: bool| {
        let format = |color| TextFormat {
            color,
            font_id: Type::Meta.font(),
            ..Default::default()
        };
        let gap = if separate && !job.text.is_empty() {
            job.append("·", 6., format(c.text_dim));
            6.
        } else {
            0.
        };
        job.append(value, gap, format(color));
    };
    if m.additions > 0 || m.deletions > 0 {
        add(
            &format_churn(m.additions as f64, true),
            if m.additions > 0 {
                c.diff_added_text
            } else {
                c.text_muted
            },
            false,
        );
        add(" ", c.text_dim, false);
        add(
            &format_churn(m.deletions as f64, false),
            if m.deletions > 0 {
                c.diff_removed_text
            } else {
                c.text_muted
            },
            false,
        );
    }
    if m.commits_count > 0 {
        add(&format!("{}c", m.commits_count), c.text_muted, true);
    }
    let tokens = m.total_input_tokens.saturating_add(m.total_output_tokens);
    if tokens > 0 {
        add(
            &format!("{}t", format_count(tokens as f64)),
            c.text_muted,
            true,
        );
    }
    job
}

/// What each `·`-separated part of [`activity`] counts, in order.
fn part_keys(m: &WorkspaceMetrics) -> Vec<&'static str> {
    [
        (
            m.additions > 0 || m.deletions > 0,
            "metrics_lines_added_removed",
        ),
        (m.commits_count > 0, "metrics_commits"),
        (
            m.total_input_tokens.saturating_add(m.total_output_tokens) > 0,
            "metrics_tokens_in_out",
        ),
    ]
    .into_iter()
    .filter_map(|(shown, key)| shown.then_some(key))
    .collect()
}

/// The part under the `cursor`th character of the line.
fn part_at(text: &str, cursor: usize, m: &WorkspaceMetrics) -> Option<&'static str> {
    let part = text.chars().take(cursor).filter(|c| *c == '·').count();
    part_keys(m).get(part).copied()
}

pub(super) fn paint(
    ui: &Ui,
    s: &AppState,
    theme: &ThemeTokens,
    inner: Rect,
    ws: &str,
    model: Option<&str>,
) {
    let p = ui.painter();
    let fg = theme.c.text_muted;
    p.hline(
        inner.x_range(),
        inner.bottom() - 28.5,
        Stroke::new(1., theme.c.divider),
    );
    let center = inner.bottom() - 8.;
    let analytics = &s.dashboard.analytics;
    let mut left = inner.left();
    let mut right = inner.right();
    let id = ui.scope_id().with(("card-footer", ws));
    if let Some(cost) = analytics.costs.get(ws) {
        let r = p.text(
            pos2(right, center),
            Align2::RIGHT_CENTER,
            format_cost(*cost),
            Type::Meta.font(),
            fg,
        );
        right = r.left() - 12.;
        ui.interact(r, id.with("cost"), Sense::hover())
            .on_hover_ui(|ui| {
                ui.label(tf(
                    "dashboard",
                    "card_cost_title",
                    &[("range", &super::analytics::range_text(s.metrics_range))],
                ));
            });
    }
    if let Some(m) = analytics.totals.get(ws)
        && right - left > 10.
    {
        let job = activity(m, theme, right - left);
        if !job.text.is_empty() {
            let g = ui.fonts_mut(|f| f.layout_job(job));
            let rect = Rect::from_min_size(pos2(left, center - g.size().y / 2.), g.size());
            left = rect.right() + 12.;
            let hover = ui.interact(rect, id.with("activity"), Sense::hover());
            let part = hover.hover_pos().and_then(|at| {
                let cursor = g.cursor_from_pos(at - rect.min);
                part_at(g.text(), cursor.index.into(), m)
            });
            hover.on_hover_ui(|ui| {
                if let Some(key) = part {
                    ui.label(t("common", key));
                }
                ui.label(t("dashboard", "card_micro_all_time"));
                if g.elided {
                    ui.label(g.text().replace('·', " · "));
                }
            });
            p.galley(rect.min, g, fg);
        }
    }
    if let Some(name) = model
        && right - left > 10.
    {
        let g = truncated(ui, name, Type::Meta.font(), fg, right - left);
        let rect = Rect::from_min_size(pos2(left, center - g.size().y / 2.), g.size());
        if g.elided {
            ui.interact(rect, id.with("model"), Sense::hover())
                .on_hover_text(name);
        }
        p.galley(rect.min, g, fg);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_micro_stat_names_itself() {
        let m = WorkspaceMetrics {
            commits_count: 2,
            total_input_tokens: 5,
            ..Default::default()
        };
        assert_eq!(part_at("2c·5t", 1, &m), Some("metrics_commits"));
        assert_eq!(part_at("2c·5t", 4, &m), Some("metrics_tokens_in_out"));
    }

    #[test]
    fn micro_stats_omit_empty_parts_and_include_both_token_directions() {
        let themes = crate::theme::ThemeRegistry::load();
        let theme = themes.get(crate::theme::DEFAULT_DARK);
        let mut m = WorkspaceMetrics::default();
        assert!(activity(&m, &theme, 220.).text.is_empty());
        m.total_input_tokens = 910;
        m.total_output_tokens = 290;
        assert_eq!(activity(&m, &theme, 220.).text, "1.2kt");
        m.commits_count = 2;
        m.deletions = 3;
        let job = activity(&m, &theme, 220.);
        assert_eq!(job.text, "0 −3·2c·1.2kt");
        assert_eq!(job.sections[0].format.color, theme.c.text_muted);
        assert_eq!(job.sections[2].format.color, theme.c.diff_removed_text);
    }
}
