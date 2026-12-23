//! Ranged dashboard data and the responsive AnalyticsSection grid.
use super::Entry;
use crate::backend::{Command, metric_detail::MetricCmd};
use crate::format::{format_cost, format_count};
use crate::i18n::{t, tf};
use crate::state::AppState;
use crate::theme::{
    ThemeTokens,
    fonts::{Type, Weight, mono, sans},
};
use crate::ui::{
    icons,
    primitives::{lerp_color, paint_edge_highlight, truncated},
};
use chrono::Datelike;
use claudette::{
    metrics::MetricsRange,
    model::{AnalyticsMetrics, WorkspaceMetrics},
};
use egui::{Align2, Rect, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};
use std::collections::HashMap;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Default)]
pub(crate) struct Analytics {
    req: u64,
    range: Option<MetricsRange>,
    ids: Vec<String>,
    last: Option<Instant>,
    collapsed: bool,
    data: Option<Box<AnalyticsMetrics>>,
    error: Option<String>,
    pub(super) costs: HashMap<String, f64>,
    pub(in crate::views) totals: HashMap<String, WorkspaceMetrics>,
}

impl Analytics {
    pub(crate) fn apply(
        &mut self,
        req: u64,
        costs: HashMap<String, f64>,
        totals: HashMap<String, WorkspaceMetrics>,
        result: Result<Box<AnalyticsMetrics>, String>,
    ) {
        if self.req != req {
            return;
        }
        self.costs = costs;
        self.totals = totals;
        match result {
            Ok(data) => {
                self.data = Some(data);
                self.error = None;
            }
            Err(e) => {
                self.error = Some(e);
                self.data = None;
            }
        }
    }
}

pub(in crate::views) fn refresh(ui: &Ui, s: &mut AppState, entries: &[Entry], mounted: bool) {
    let a = &mut s.dashboard.analytics;
    let range = s.metrics_range;
    let changed = a.range != Some(range) || !a.ids.iter().eq(entries.iter().map(|e| &e.id));
    let interval = Duration::from_secs(30);
    if !mounted
        && !changed
        && let Some(left) = a.last.and_then(|last| interval.checked_sub(last.elapsed()))
    {
        ui.ctx().request_repaint_after(left);
        return;
    }
    if changed {
        a.data = None;
        a.error = None;
        a.costs.clear();
        a.totals.clear();
        a.range = Some(range);
        a.ids = entries.iter().map(|e| e.id.clone()).collect();
    }
    a.last = Some(Instant::now());
    a.req += 1;
    let cmd = MetricCmd::Analytics {
        req: a.req,
        range,
        ids: a.ids.clone(),
    };
    s.send(Command::Metrics(cmd));
    let breakdown = s.usage.breakdown.request();
    s.send(Command::Metrics(breakdown));
    if !mounted && !changed {
        s.send(Command::RefreshMetrics { range: Some(range) });
    }
    ui.ctx().request_repaint_after(interval);
}

pub(super) fn range_text(range: MetricsRange) -> &'static str {
    let key = match range {
        MetricsRange::Today => "analytics_range_today",
        MetricsRange::SevenDays => "analytics_range_7d",
        MetricsRange::ThirtyDays => "analytics_range_30d",
    };
    t("dashboard", key)
}

const BUCKETS: [&str; 8] = ["≤2", "≤4", "≤8", "≤16", "≤32", "≤64", "≤128", "129+"];

fn median_bucket(counts: &[u32]) -> Option<&'static str> {
    let total: u64 = counts.iter().map(|&v| u64::from(v)).sum();
    if total == 0 {
        return None;
    }
    let mut seen = 0;
    counts.iter().zip(BUCKETS).find_map(|(&v, label)| {
        seen += u64::from(v);
        (seen * 2 >= total).then_some(label)
    })
}

fn columns(w: f32) -> usize {
    (((w + 16.0) / 376.0).floor() as usize).clamp(1, 4)
}

pub(super) fn show(ui: &mut Ui, s: &mut AppState, theme: &ThemeTokens) {
    let c = &theme.c;
    let w = ui.available_width();
    let (r, button) = ui.allocate_exact_size(vec2(w, 32.0), Sense::click());
    let a = &mut s.dashboard.analytics;
    if button
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
    {
        a.collapsed = !a.collapsed;
    }
    let p = ui.painter();
    let y = r.center().y - 0.5;
    p.hline(r.x_range(), r.bottom() - 0.5, Stroke::new(1.0, c.divider));
    icons::paint(
        p,
        Rect::from_center_size(pos2(r.left() + 11.0, y), Vec2::splat(14.0)),
        if a.collapsed {
            "chevron-right"
        } else {
            "chevron-down"
        },
        c.text_muted,
    );
    let title = p.text(
        pos2(r.left() + 28.0, y),
        Align2::LEFT_CENTER,
        t("common", "metrics_analytics"),
        Type::Title.font(),
        c.text_primary,
    );
    p.text(
        pos2(title.right() + 10.0, y),
        Align2::LEFT_CENTER,
        range_text(s.metrics_range),
        Type::Meta.font(),
        c.text_muted,
    );
    if a.collapsed {
        return;
    }
    if let Some(err) = &a.error {
        ui.label(err);
    }
    let n = columns(w);
    let width = (w + 16.0) / n as f32 - 16.0;
    let data = s.dashboard.analytics.data.as_deref();
    let panels = [
        (
            t("common", "metrics_leaderboard"),
            data.filter(|d| !d.repo_leaderboard.is_empty())
                .map(|d| 24.0 + 44.0 * d.repo_leaderboard.len() as f32),
        ),
        (
            t("dashboard", "heatmap_title"),
            data.filter(|d| d.heatmap.iter().any(|v| v.count > 0))
                .map(|_| (width - 34.0) * 89.0 / 167.0 + 28.0),
        ),
        (
            t("common", "metrics_turns_per_session"),
            data.filter(|d| d.turn_histogram.iter().any(|&v| v > 0))
                .map(|_| 186.0),
        ),
        (
            t("common", "metrics_top_slash"),
            data.filter(|d| !d.top_slash_commands.is_empty())
                .map(|d| 24.0 * d.top_slash_commands.len() as f32 + 22.0),
        ),
    ];
    for (row, chunk) in panels.chunks(n).enumerate() {
        ui.add_space(16.0);
        let height = 66.0 + chunk.iter().filter_map(|(_, h)| *h).fold(15.0, f32::max);
        let (line, _) = ui.allocate_exact_size(vec2(w, height), Sense::hover());
        for (col, (title, h)) in chunk.iter().enumerate() {
            let rect = Rect::from_min_size(
                line.min + vec2(col as f32 * (width + 16.0), 0.0),
                vec2(width, height),
            );
            if !ui.is_rect_visible(rect) {
                continue;
            }
            let p = ui.painter();
            p.rect(
                rect,
                8,
                c.surface_raised,
                Stroke::new(1.0, c.border_subtle),
                StrokeKind::Inside,
            );
            paint_edge_highlight(p, rect, theme.radii.lg, c.edge_highlight);
            let inner = rect.shrink(17.0);
            let title_rect = p.text(
                inner.min + vec2(0.0, 10.0),
                Align2::LEFT_CENTER,
                title,
                sans(13.0, Weight::SemiBold),
                c.text_primary,
            );
            let mut body = inner;
            body.min.y += 32.0;
            if let (Some(d), Some(_)) = (data, h) {
                let index = row * n + col;
                let detail = match index {
                    1 => {
                        let today = chrono::Local::now().weekday().num_days_from_sunday();
                        let count = d
                            .heatmap
                            .iter()
                            .find(|v| v.week == 0 && u32::from(v.dow) == today)
                            .map_or(0, |v| v.count);
                        Some(tf("dashboard", "heatmap_today", &[("count", &count)]))
                    }
                    2 => median_bucket(&d.turn_histogram)
                        .map(|bucket| tf("dashboard", "turns_median", &[("bucket", &bucket)])),
                    _ => None,
                };
                if let Some(detail) = detail {
                    let label = truncated(
                        ui,
                        &detail,
                        Type::Meta.font(),
                        c.text_muted,
                        inner.right() - title_rect.right() - 12.0,
                    );
                    p.galley(
                        pos2(
                            inner.right() - label.size().x,
                            title_rect.center().y - label.size().y / 2.0,
                        ),
                        label,
                        c.text_muted,
                    );
                }
                chart(ui, theme, s, d, index, body);
            } else if data.is_some() {
                p.text(
                    body.min,
                    Align2::LEFT_TOP,
                    t("common", "metrics_no_data"),
                    sans(12.0, Weight::Regular),
                    c.text_muted,
                );
            }
        }
    }
    ui.add_space(16.0);
    crate::views::usage::breakdown::show(ui, s, theme);
}

fn chart(ui: &Ui, theme: &ThemeTokens, s: &AppState, d: &AnalyticsMetrics, index: usize, r: Rect) {
    let c = &theme.c;
    let p = ui.painter().with_clip_rect(r.intersect(ui.clip_rect()));
    let small = mono(Type::Caption.size(), Weight::Regular);
    let text_w =
        |text: &str, font: egui::FontId| p.layout_no_wrap(text.into(), font, c.text_muted).size().x;
    let bar = |rect: Rect, share: f32| {
        let radius = (rect.height() / 2.0).round() as u8;
        p.rect_filled(rect, radius, c.data_track);
        if share > 0.0 {
            p.rect_filled(
                Rect::from_min_size(rect.min, vec2(rect.width() * share, rect.height())),
                radius,
                c.data_base,
            );
        }
    };
    // `.histRow` / `.slashRow`: an 18px line of label | track | value.
    let bar_row = |i: usize, label: &str, fg, label_w: f32, share: f32, value: u32| {
        let y = r.top() + i as f32 * 24.0 + 9.0;
        let label = truncated(ui, label, small.clone(), fg, label_w);
        p.galley(pos2(r.left(), y - label.size().y / 2.0), label, fg);
        let left = r.left() + label_w + 10.0;
        bar(
            Rect::from_min_max(pos2(left, y - 3.0), pos2(r.right() - 50.0, y + 3.0)),
            share,
        );
        p.text(
            pos2(r.right(), y),
            Align2::RIGHT_CENTER,
            value,
            small.clone(),
            c.text_primary,
        );
    };
    match index {
        0 => {
            let max = d
                .repo_leaderboard
                .iter()
                .map(|v| v.sessions)
                .max()
                .unwrap_or(1)
                .max(1);
            let head = [
                "repo_col_repository",
                "repo_col_sessions",
                "repo_col_commits",
                "repo_col_tokens",
                "repo_col_cost",
            ]
            .map(|key| t("dashboard", key));
            let values: Vec<[String; 4]> = d
                .repo_leaderboard
                .iter()
                .map(|v| {
                    [
                        v.sessions.to_string(),
                        v.commits.to_string(),
                        format_count((v.total_input_tokens + v.total_output_tokens) as f64),
                        format_cost(v.total_cost_usd),
                    ]
                })
                .collect();
            // Number columns fit their content, 12px apart; the repository
            // takes the rest.
            let mut widths = [0.0_f32; 4];
            for (i, w) in widths.iter_mut().enumerate() {
                let cells = values
                    .iter()
                    .map(|v| text_w(&v[i], small.clone()))
                    .fold(0.0, f32::max);
                *w = 12.0 + cells.max(text_w(head[i + 1], Type::Caption.font()));
            }
            let name_w = (r.width() - widths.iter().sum::<f32>()).max(40.0);
            let right = |i: usize| r.left() + name_w + widths[..=i].iter().sum::<f32>();
            p.text(
                pos2(r.left(), r.top() + 8.0),
                Align2::LEFT_CENTER,
                head[0],
                Type::Caption.font(),
                c.text_muted,
            );
            for i in 0..4 {
                p.text(
                    pos2(right(i), r.top() + 8.0),
                    Align2::RIGHT_CENTER,
                    head[i + 1],
                    Type::Caption.font(),
                    c.text_muted,
                );
            }
            for (row, v) in d.repo_leaderboard.iter().enumerate() {
                let top = r.top() + 24.0 + row as f32 * 44.0;
                p.hline(r.x_range(), top + 0.5, Stroke::new(1.0, c.divider));
                let y = top + 18.0;
                // `RepoLeaderboard`: the repository's icon before its name.
                let icon = s.repo(&v.repository_id).and_then(|r| r.icon.as_deref());
                let indent = icon.filter(|i| !i.is_empty()).map_or(0.0, |icon| {
                    crate::views::settings::sections::agents::repo_icon::paint(
                        &p,
                        Rect::from_min_size(pos2(r.left(), y - 6.0), vec2(12.0, 12.0)),
                        icon,
                        c.text_muted,
                    );
                    18.0
                });
                let name = s.repo(&v.repository_id).map_or_else(
                    || t("common", "metrics_unknown_repo").to_owned(),
                    |repo| repo.name.clone(),
                );
                let name = truncated(
                    ui,
                    &name,
                    Type::BodyStrong.font(),
                    c.text_primary,
                    name_w - indent,
                );
                p.galley(
                    pos2(r.left() + indent, y - name.size().y / 2.0),
                    name,
                    c.text_primary,
                );
                for (i, value) in values[row].iter().enumerate().take(4) {
                    p.text(
                        pos2(right(i), top + 22.0),
                        Align2::RIGHT_CENTER,
                        value,
                        small.clone(),
                        if i == 2 { c.text_muted } else { c.text_primary },
                    );
                }
                bar(
                    Rect::from_min_size(pos2(r.left(), top + 32.0), vec2(name_w, 3.0)),
                    v.sessions as f32 / max as f32,
                );
            }
        }
        1 => {
            let max = d.heatmap.iter().map(|v| v.count).max().unwrap_or(1).max(1);
            let scale = r.width() / 167.0;
            let today = chrono::Local::now().weekday().num_days_from_sunday();
            // Under the cells, so their hover hints stay on top.
            let grid = Rect::from_min_size(r.min, vec2(168., 90.) * scale);
            ui.interact(grid, ui.scope_id().with("heatmap"), Sense::hover())
                .widget_info(|| {
                    let name = t("common", "metrics_heatmap_aria");
                    egui::WidgetInfo::labeled(egui::Role::Image, true, name)
                });
            for v in &d.heatmap {
                let cell = Rect::from_min_size(
                    r.min + vec2(12.0 - v.week as f32, v.dow as f32) * 13.0 * scale,
                    Vec2::splat(11.0 * scale),
                );
                let step = (v.count as f32 / max as f32 * 4.0).ceil() / 4.0;
                let fill = if v.week == 0 && u32::from(v.dow) == today {
                    c.data_highlight
                } else {
                    lerp_color(c.data_track, c.data_base, step)
                };
                p.rect_filled(cell, 2, fill);
                if ui.rect_contains_pointer(cell) {
                    ui.interact(
                        cell,
                        ui.scope_id().with(("heat", v.week, v.dow)),
                        Sense::hover(),
                    )
                    .on_hover_text(tf(
                        "common",
                        "metrics_heatmap_cell",
                        &[("count", &v.count)],
                    ));
                }
            }
            // `.legend`: Less, the ramp, More, then today's swatch.
            let y = r.top() + 89.0 * scale + 14.0;
            let font = Type::Caption.font();
            let mut x = r.left();
            let word = |key: &'static str, x: &mut f32| {
                let text = t("dashboard", key);
                p.text(
                    pos2(*x, y),
                    Align2::LEFT_CENTER,
                    text,
                    font.clone(),
                    c.text_muted,
                );
                *x += text_w(text, font.clone()) + 6.0;
            };
            let swatch = |color, x: &mut f32| {
                p.rect_filled(
                    Rect::from_min_size(pos2(*x, y - 5.0), Vec2::splat(10.0)),
                    2,
                    color,
                );
                *x += 16.0;
            };
            word("heatmap_less", &mut x);
            for i in 0..5 {
                swatch(
                    lerp_color(c.data_track, c.data_base, i as f32 / 4.0),
                    &mut x,
                );
            }
            word("heatmap_more", &mut x);
            x += 12.0;
            swatch(c.data_highlight, &mut x);
            word("heatmap_today_legend", &mut x);
        }
        2 => {
            let max = d.turn_histogram.iter().copied().max().unwrap_or(1).max(1);
            for (i, (value, label)) in d.turn_histogram.iter().zip(BUCKETS).enumerate() {
                let share = if *value == 0 {
                    0.0
                } else {
                    (*value as f32 / max as f32).max(0.02)
                };
                bar_row(i, label, c.text_muted, 44.0, share, *value);
            }
        }
        _ => {
            let max = d
                .top_slash_commands
                .iter()
                .map(|v| v.1)
                .max()
                .unwrap_or(1)
                .max(1);
            let label_w = 150.0_f32.min((r.width() - 60.0) * 0.6);
            for (i, (name, count)) in d.top_slash_commands.iter().enumerate() {
                bar_row(
                    i,
                    &format!("/{name}"),
                    c.text_primary,
                    label_w,
                    *count as f32 / max as f32,
                    *count,
                );
            }
            let note = truncated(
                ui,
                t("dashboard", "slash_range_note"),
                sans(Type::Meta.size(), Weight::Regular),
                c.text_muted,
                r.width(),
            );
            let y = r.top() + d.top_slash_commands.len() as f32 * 24.0 + 6.0;
            p.galley(pos2(r.left(), y), note, c.text_muted);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn histogram_median_uses_the_lower_bucket_at_a_tie() {
        assert_eq!(median_bucket(&[0; 8]), None);
        assert_eq!(median_bucket(&[0, 2, 2]), Some("≤4"));
        assert_eq!(median_bucket(&[1, 0, 2]), Some("≤8"));
    }

    #[test]
    fn grid_reserves_360_per_panel_and_16_per_gap() {
        for (w, n) in [(280.0, 1), (735.0, 1), (736.0, 2), (1112.0, 3), (1488.0, 4)] {
            assert_eq!(columns(w), n);
        }
    }
    #[test]
    fn leaderboard_draws_the_repository_icon() {
        let ctx = egui::Context::default();
        ctx.set_fonts(crate::theme::fonts::definitions());
        let theme = crate::theme::ThemeRegistry::load().get(crate::theme::DEFAULT_DARK);
        let mut s = AppState::default();
        let mut repo = crate::state::tests_support::repository("r");
        // Not a Lucide name, so it paints as text.
        repo.icon = Some("Zq".into());
        let id = repo.id.clone();
        s.repos.push(repo);
        let metrics = AnalyticsMetrics {
            repo_leaderboard: vec![claudette::model::RepoLeaderRow {
                repository_id: id,
                sessions: 1,
                commits: 0,
                total_cost_usd: 0.0,
                total_input_tokens: 0,
                total_output_tokens: 0,
            }],
            heatmap: vec![],
            turn_histogram: vec![],
            top_slash_commands: vec![],
            recent_sessions_24h: vec![],
        };
        let mut out = ctx.run_ui(Default::default(), |ui| {
            let r = Rect::from_min_size(pos2(0.0, 0.0), vec2(360.0, 200.0));
            chart(ui, &theme, &s, &metrics, 0, r);
        });
        out.textures_delta.clear();
        assert!(out.shapes.iter().any(|c| matches!(
            &c.shape,
            egui::Shape::Text(t) if t.galley.text() == "Zq"
        )));
    }

    #[test]
    fn late_responses_cannot_replace_new_range_costs() {
        let mut a = Analytics {
            req: 2,
            ..Default::default()
        };
        a.apply(
            2,
            HashMap::from([("ws".into(), 3.5)]),
            HashMap::from([(
                "ws".into(),
                WorkspaceMetrics {
                    commits_count: 2,
                    ..Default::default()
                },
            )]),
            Err("unavailable".into()),
        );
        a.apply(1, HashMap::new(), HashMap::new(), Err("stale".into()));
        assert_eq!(a.totals["ws"].commits_count, 2);
        assert_eq!(a.costs["ws"], 3.5);
        assert_eq!(a.error.as_deref(), Some("unavailable"));
    }
}
