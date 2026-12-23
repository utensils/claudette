//! The per-factory dashboard's charts and tables, shown under the report.

use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, Utc};
use claudette::factory::insights::{SpendPoint, TimelineEvent, TimelineKind};
use claudette::factory::usage::RoleUsage;
use claudette::model::{FactoryRun, FactoryTask, RoleKind, RunStatus, TaskStage};
use egui::{Color32, Rect, Sense, Stroke, StrokeKind, Ui, pos2, vec2};

use crate::backend::factory::Snapshot;
use crate::i18n::{t as tr, tf};
use crate::theme::ThemeTokens;
use crate::theme::fonts::{Type, Weight, mono, sans};
use crate::ui::primitives::{Button, label, radius, text, text_font, truncated};

use super::super::model;

const NS: &str = "factory";
/// Task rows in the progress table before "Show all".
const TASK_ROWS: usize = 20;
/// Stacking order, bottom first: finished work sits on the baseline.
const STACK: [TaskStage; 5] = [
    TaskStage::Done,
    TaskStage::AwaitingApproval,
    TaskStage::InReview,
    TaskStage::InFlight,
    TaskStage::Backlog,
];

fn stage_key(s: TaskStage) -> &'static str {
    match s {
        TaskStage::Backlog => "stage.backlog",
        TaskStage::InFlight => "stage.in_flight",
        TaskStage::InReview => "stage.in_review",
        TaskStage::AwaitingApproval => "stage.awaiting_approval",
        TaskStage::Done => "stage.done",
    }
}

/// Fill and border of a stage (`.stage_*`).
fn stage_colors(t: &ThemeTokens, s: TaskStage) -> (Color32, Color32) {
    let tint = |c: Color32| (c.gamma_multiply(0.12), c.gamma_multiply(0.32));
    match s {
        TaskStage::Backlog => tint(t.c.category_e_fg),
        TaskStage::InFlight => tint(t.c.category_a_fg),
        TaskStage::InReview => tint(t.c.category_b_fg),
        TaskStage::AwaitingApproval => (t.c.accent_warning_bg, t.c.accent_warning_border),
        TaskStage::Done => (t.c.accent_success_bg, t.c.accent_success_border),
    }
}

/// `.chart`: a 140px box on `--hover-bg-subtle`.
fn chart_box(ui: &mut Ui, t: &ThemeTokens) -> Rect {
    let width = ui.available_width();
    let (r, _) = ui.allocate_exact_size(vec2(width, 140.0), Sense::hover());
    ui.painter()
        .rect_filled(r, radius(t.radii.sm), t.c.hover_bg_subtle);
    r
}

/// What a legend entry's 10px swatch looks like.
#[derive(Clone, Copy)]
enum Swatch {
    Stage(Color32, Color32),
    Line(Color32),
    Dashed(Color32),
    Rule(Color32),
    None,
}

fn legend(ui: &mut Ui, t: &ThemeTokens, entries: &[(Swatch, String)]) {
    ui.add_space(8.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(16.0, 4.0);
        ui.spacing_mut().interact_size.y = 16.0;
        for (swatch, name) in entries {
            let g = ui.painter().layout_no_wrap(
                name.clone(),
                sans(13.0, Weight::Regular),
                t.c.text_muted,
            );
            let mark = if matches!(swatch, Swatch::None) {
                0.0
            } else {
                14.0
            };
            let (e, _) =
                ui.allocate_exact_size(vec2(mark + g.size().x, g.size().y), Sense::hover());
            ui.painter()
                .galley(pos2(e.left() + mark, e.top()), g, t.c.text_muted);
            let r = Rect::from_min_size(pos2(e.left(), e.center().y - 5.0), vec2(10.0, 10.0));
            match *swatch {
                Swatch::Stage(fill, line) => {
                    ui.painter().rect(
                        r,
                        radius(3.0),
                        fill,
                        Stroke::new(1.0, line),
                        StrokeKind::Inside,
                    );
                }
                Swatch::Line(c) => {
                    ui.painter().rect_filled(r, radius(3.0), c);
                }
                Swatch::Dashed(c) => dashed_box(ui, r, c),
                Swatch::Rule(c) => {
                    ui.painter().extend(egui::Shape::dashed_line(
                        &[r.left_center(), r.right_center()],
                        Stroke::new(2.0, c),
                        4.0,
                        2.0,
                    ));
                }
                Swatch::None => {}
            }
        }
    });
}

fn dashed_box(ui: &Ui, r: Rect, color: Color32) {
    let r = r.shrink(0.5);
    let points = [
        r.left_top(),
        r.right_top(),
        r.right_bottom(),
        r.left_bottom(),
        r.left_top(),
    ];
    ui.painter().extend(egui::Shape::dashed_line(
        &points,
        Stroke::new(1.0, color),
        3.0,
        2.0,
    ));
}

fn role_key(k: RoleKind) -> &'static str {
    match k {
        RoleKind::Lead => "role_kind.lead",
        RoleKind::Implement => "role_kind.implement",
        RoleKind::Review => "role_kind.review",
        RoleKind::MergeReview => "role_kind.merge_review",
        RoleKind::Fix => "role_kind.fix",
    }
}

fn parse(ts: &str) -> Option<i64> {
    crate::format::parse_timestamp(ts).map(|d| d.timestamp())
}

/// A cost in text: a dash when nothing is priced, "est." when any part is
/// estimated (`useFormatters.usd`).
fn money(cost: f64, estimated: f64) -> String {
    if cost <= 0.0 {
        dash()
    } else if estimated > 0.0 {
        let amount = model::usd(cost);
        tf(NS, "header.spend_estimated", &[("amount", &amount)])
    } else {
        model::usd(cost)
    }
}

/// Cumulative `(time, spent, estimated)`, one point per hour that had turns,
/// at the hour's end or `now`; from zero at the first hour, ending at `now`.
fn cumulative(hours: &[SpendPoint], now: i64) -> Vec<(i64, f64, f64)> {
    let mut hours: Vec<(i64, &SpendPoint)> = hours
        .iter()
        .filter_map(|p| Some((parse(&p.hour)?, p)))
        .collect();
    hours.sort_by_key(|h| h.0);
    let Some(first) = hours.first() else {
        return Vec::new();
    };
    let mut out = vec![(first.0, 0.0, 0.0)];
    let (mut cost, mut estimated) = (0.0, 0.0);
    for (at, p) in hours {
        cost += p.totals.cost;
        estimated += p.totals.estimated_cost;
        out.push(((at + 3600).min(now.max(at)), cost, estimated));
    }
    if out.last().is_some_and(|l| l.0 < now) {
        out.push((now, cost, estimated));
    }
    out
}

fn spend_chart(ui: &mut Ui, t: &ThemeTokens, points: &[(i64, f64, f64)], budget: Option<f64>) {
    let (Some(first), Some(last)) = (points.first(), points.last()) else {
        return;
    };
    let r = chart_box(ui, t);
    let span = (last.0 - first.0).max(1) as f32;
    let top = last.1.max(budget.unwrap_or(0.0)).max(0.01) * 1.1;
    let at = |time: i64, value: f64| {
        pos2(
            r.left() + (time - first.0) as f32 / span * r.width(),
            r.bottom() - (value / top) as f32 * r.height(),
        )
    };
    if let Some(budget) = budget {
        let line = [at(first.0, budget), at(last.0, budget)];
        ui.painter().extend(egui::Shape::dashed_line(
            &line,
            Stroke::new(1.5, t.c.accent_error),
            6.0,
            4.0,
        ));
    }
    let spent: Vec<_> = points.iter().map(|p| at(p.0, p.1)).collect();
    let estimated: Vec<_> = points.iter().map(|p| at(p.0, p.2)).collect();
    ui.painter().add(egui::Shape::line(
        spent,
        Stroke::new(2.0, t.c.accent_primary),
    ));
    ui.painter().extend(egui::Shape::dashed_line(
        &estimated,
        Stroke::new(1.5, t.c.text_muted),
        2.0,
        3.0,
    ));
    let day = |s: i64| {
        DateTime::from_timestamp(s, 0).map_or_else(String::new, |d| {
            d.with_timezone(&chrono::Local).format("%b %-d").to_string()
        })
    };
    let mut keys = vec![
        (
            Swatch::Line(t.c.accent_primary),
            tr(NS, "dashboard.legend_spend").to_owned(),
        ),
        (
            Swatch::Dashed(t.c.text_muted),
            tr(NS, "dashboard.legend_estimated").to_owned(),
        ),
    ];
    if let Some(budget) = budget {
        let amount = model::budget(budget);
        keys.push((
            Swatch::Rule(t.c.accent_error),
            tf(NS, "dashboard.budget", &[("amount", &amount)]),
        ));
    }
    keys.push((
        Swatch::None,
        format!("{} \u{2013} {}", day(first.0), day(last.0)),
    ));
    legend(ui, t, &keys);
}

/// The sentence over the spend chart: the total, its estimated part and the
/// budget.
fn spend_summary(spent: f64, estimated: f64, budget: Option<f64>) -> String {
    let mut line = if spent <= 0.0 {
        tr(NS, "dashboard.spend_unpriced").to_owned()
    } else if estimated > 0.0 {
        tf(
            NS,
            "dashboard.spend_total_estimated",
            &[
                ("amount", &model::usd(spent)),
                ("estimated", &model::usd(estimated)),
            ],
        )
    } else {
        tf(
            NS,
            "dashboard.spend_total",
            &[("amount", &model::usd(spent))],
        )
    };
    if let Some(budget) = budget {
        let amount = model::budget(budget);
        line.push(' ');
        line.push_str(&tf(NS, "dashboard.budget", &[("amount", &amount)]));
    }
    line
}

/// Tasks per stage (in `STACK` order) at each change, ending at `now`.
fn stages_over_time(
    tasks: &[FactoryTask],
    timeline: &[TimelineEvent],
    now: i64,
) -> Vec<(i64, [u32; 5])> {
    let index = |s: TaskStage| STACK.iter().position(|x| *x == s).unwrap_or(0);
    let mut changes: Vec<(i64, i64, &str, TaskStage)> = tasks
        .iter()
        .filter_map(|t| Some((parse(&t.created_at)?, -1, t.id.as_str(), TaskStage::Backlog)))
        .collect();
    let known: HashMap<&str, ()> = tasks.iter().map(|t| (t.id.as_str(), ())).collect();
    for e in timeline {
        if e.kind == TimelineKind::StageChanged
            && let (Some(task), Some(to), Some(at)) =
                (e.task_id.as_deref(), e.to, parse(&e.created_at))
            && known.contains_key(task)
        {
            changes.push((at, e.id, task, to));
        }
    }
    changes.sort_by_key(|c| (c.0, c.1));
    let mut counts = [0u32; 5];
    let mut stage_of = HashMap::new();
    let mut out: Vec<(i64, [u32; 5])> = Vec::new();
    for (at, _, task, to) in changes {
        if let Some(from) = stage_of.insert(task, to) {
            let i = index(from);
            counts[i] = counts[i].saturating_sub(1);
        }
        counts[index(to)] += 1;
        match out.last_mut() {
            Some(last) if last.0 == at => last.1 = counts,
            _ => out.push((at, counts)),
        }
    }
    if out.last().is_some_and(|l| l.0 < now) {
        out.push((now, counts));
    }
    out
}

/// Seconds from leaving the backlog to first reaching approval or done.
fn cycle_times(timeline: &[TimelineEvent]) -> HashMap<String, i64> {
    let mut events: Vec<&TimelineEvent> = timeline
        .iter()
        .filter(|e| e.kind == TimelineKind::StageChanged)
        .collect();
    events.sort_by_key(|e| e.id);
    let mut started = HashMap::new();
    let mut out = HashMap::new();
    for e in events {
        let (Some(task), Some(at)) = (&e.task_id, parse(&e.created_at)) else {
            continue;
        };
        if e.from == Some(TaskStage::Backlog) {
            started.entry(task.clone()).or_insert(at);
        }
        if let Some(start) = started.get(task)
            && matches!(e.to, Some(TaskStage::AwaitingApproval | TaskStage::Done))
        {
            out.entry(task.clone()).or_insert(at - start);
        }
    }
    out
}

fn median(mut v: Vec<i64>) -> Option<i64> {
    v.sort_unstable();
    let mid = v.len() / 2;
    match v.len() {
        0 => None,
        n if n % 2 == 1 => Some(v[mid]),
        _ => Some((v[mid - 1] + v[mid]) / 2),
    }
}

/// Fix runs per task that has had any worker run.
fn fix_rounds(runs: &[FactoryRun]) -> HashMap<&str, u32> {
    let mut out = HashMap::new();
    for r in runs.iter().filter(|r| r.role_kind != RoleKind::Lead) {
        if let Some(task) = &r.task_id {
            *out.entry(task.as_str()).or_insert(0) += u32::from(r.role_kind == RoleKind::Fix);
        }
    }
    out
}

fn verdict(r: &FactoryRun) -> Option<bool> {
    if r.status != RunStatus::Completed {
        return None;
    }
    match r.report.as_ref()?.get("verdict")?.as_str()? {
        "approve" => Some(true),
        "changes_requested" => Some(false),
        _ => None,
    }
}

/// Whether each reviewed task passed its first review round: the reviews
/// before its first fix run, the merge's verdict winning over reviewers'.
fn first_pass(runs: &[FactoryRun]) -> HashMap<&str, bool> {
    let mut by_task: HashMap<&str, Vec<&FactoryRun>> = HashMap::new();
    for r in runs {
        if let Some(task) = &r.task_id {
            by_task.entry(task).or_default().push(r);
        }
    }
    let mut out = HashMap::new();
    for (task, mut list) in by_task {
        list.sort_by_key(|r| parse(&r.created_at));
        let end = list
            .iter()
            .position(|r| r.role_kind == RoleKind::Fix)
            .unwrap_or(list.len());
        let round = &list[..end];
        let of = |kind| {
            round
                .iter()
                .filter(move |r| r.role_kind == kind)
                .filter_map(|r| verdict(r))
        };
        let passed = of(RoleKind::MergeReview)
            .next_back()
            .or_else(|| of(RoleKind::Review).fold(None, |all, v| Some(all.unwrap_or(true) && v)));
        if let Some(p) = passed {
            out.insert(task, p);
        }
    }
    out
}

#[derive(Debug, PartialEq)]
struct AgentStat {
    role: RoleKind,
    agent: String,
    runs: u32,
    /// Completed, failed, timed out, stopped, active.
    by_status: [u32; 5],
    median_s: Option<i64>,
}

fn agent_stats(runs: &[FactoryRun]) -> Vec<AgentStat> {
    /// Role, runs, runs by status, durations.
    type Group = (RoleKind, u32, [u32; 5], Vec<i64>);
    let mut groups: BTreeMap<(&str, String), Group> = BTreeMap::new();
    for r in runs.iter().filter(|r| r.role_kind != RoleKind::Lead) {
        let agent = model::agent_label(r.backend_id.as_deref(), r.model.as_deref());
        let g = groups.entry((r.role_kind.as_str(), agent)).or_insert((
            r.role_kind,
            0,
            [0; 5],
            Vec::new(),
        ));
        g.1 += 1;
        let slot = match r.status {
            RunStatus::Completed => 0,
            RunStatus::Failed => 1,
            RunStatus::TimedOut => 2,
            RunStatus::Stopped => 3,
            _ => 4,
        };
        g.2[slot] += 1;
        let span = r
            .started_at
            .as_deref()
            .and_then(parse)
            .zip(r.finished_at.as_deref().and_then(parse));
        if slot < 4
            && let Some((start, end)) = span
            && end >= start
        {
            g.3.push(end - start);
        }
    }
    let mut out: Vec<_> = groups
        .into_iter()
        .map(
            |((_, agent), (role, runs, by_status, durations))| AgentStat {
                role,
                agent,
                runs,
                by_status,
                median_s: median(durations),
            },
        )
        .collect();
    out.sort_by_key(|a| std::cmp::Reverse(a.runs));
    out
}

/// Cost per model and harness, costliest first.
fn by_model(rows: &[RoleUsage]) -> Vec<(String, f64)> {
    let mut out: BTreeMap<String, f64> = BTreeMap::new();
    for r in rows {
        let harness = r.harness.as_deref().map(|h| match h {
            "claude_code" => tr(NS, "dashboard.harness_claude_code"),
            "codex_app_server" => tr(NS, "dashboard.harness_codex"),
            "antigravity_acp" => tr(NS, "dashboard.harness_antigravity"),
            other => other,
        });
        let name = r
            .model
            .as_deref()
            .unwrap_or_else(|| tr(NS, "dashboard.unknown_model"));
        let key = match harness {
            Some(h) => format!("{h} · {name}"),
            None => name.to_owned(),
        };
        *out.entry(key).or_default() += r.cost;
    }
    let mut out: Vec<_> = out.into_iter().collect();
    out.sort_by(|a, b| b.1.total_cmp(&a.1));
    out
}

fn dash() -> String {
    "—".to_owned()
}

fn percent(ratio: f64) -> String {
    format!("{:.0}%", ratio * 100.0)
}

fn stage_chart(ui: &mut Ui, t: &ThemeTokens, points: &[(i64, [u32; 5])]) {
    let (Some(first), Some(last)) = (points.first(), points.last()) else {
        return;
    };
    let r = chart_box(ui, t);
    let span = (last.0 - first.0).max(1) as f32;
    let max = points
        .iter()
        .map(|p| p.1.iter().sum::<u32>())
        .max()
        .unwrap_or(1)
        .max(1) as f32;
    let x = |at: i64| r.left() + (at - first.0) as f32 / span * r.width();
    let y = |v: u32| r.bottom() - v as f32 / max * r.height();
    let mut below = vec![0u32; points.len()];
    // A stacked step chart: each stage's band is filled per step and its
    // outline runs along the top and the bottom of the band.
    for (k, stage) in STACK.iter().enumerate() {
        let (fill, line) = stage_colors(t, *stage);
        let mut top = Vec::new();
        let mut bottom = Vec::new();
        for (i, p) in points.iter().enumerate() {
            let right = points.get(i + 1).map_or(r.right(), |n| x(n.0));
            let above = below[i] + p.1[k];
            if p.1[k] > 0 {
                let band = Rect::from_min_max(pos2(x(p.0), y(above)), pos2(right, y(below[i])));
                ui.painter().rect_filled(band, 0, fill);
            }
            top.extend([pos2(x(p.0), y(above)), pos2(right, y(above))]);
            bottom.extend([pos2(x(p.0), y(below[i])), pos2(right, y(below[i]))]);
            below[i] = above;
        }
        for edge in [top, bottom] {
            ui.painter()
                .add(egui::Shape::line(edge, Stroke::new(1.0, line)));
        }
    }
    let keys: Vec<_> = STACK
        .iter()
        .zip(last.1)
        .map(|(stage, count)| {
            let (fill, line) = stage_colors(t, *stage);
            (
                Swatch::Stage(fill, line),
                format!("{} {count}", tr(NS, stage_key(*stage))),
            )
        })
        .collect();
    legend(ui, t, &keys);
}

/// `.table`: columns as wide as their content asks, the rest shared out,
/// with a rule under every row.
fn table(ui: &mut Ui, t: &ThemeTokens, head: &[&str], rows: &[Vec<String>]) {
    let width = ui.available_width();
    let font = sans(Type::Caption.size(), Weight::Regular);
    let small = sans(11.0, Weight::Medium);
    let measure = |s: &str, f: &egui::FontId| {
        ui.painter()
            .layout_no_wrap(s.to_owned(), f.clone(), t.c.text_primary)
            .size()
            .x
    };
    let mut natural: Vec<f32> = head.iter().map(|h| measure(h, &small) + 16.0).collect();
    for row in rows {
        for (i, v) in row.iter().enumerate() {
            natural[i] = natural[i].max(measure(v, &font) + 16.0);
        }
    }
    let total: f32 = natural.iter().sum::<f32>().max(1.0);
    let columns: Vec<f32> = natural.iter().map(|w| w / total * width).collect();
    let line = |ui: &mut Ui, values: &[&str], header: bool| {
        let height = if header { 26.0 } else { 27.0 };
        let (r, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        let mut x = r.left();
        for (i, value) in values.iter().enumerate() {
            let (f, color) = if header {
                (small.clone(), t.c.text_muted)
            } else {
                (font.clone(), t.c.text_primary)
            };
            let g = truncated(ui, value, f, color, columns[i] - 8.0);
            ui.painter()
                .galley(pos2(x + 8.0, r.center().y - g.size().y / 2.0), g, color);
            x += columns[i];
        }
        ui.painter()
            .hline(r.x_range(), r.bottom() - 0.5, Stroke::new(1.0, t.c.divider));
    };
    ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        line(ui, head, true);
        for values in rows {
            let values: Vec<&str> = values.iter().map(String::as_str).collect();
            line(ui, &values, false);
        }
    });
}

fn section_title(ui: &mut Ui, t: &ThemeTokens, key: &'static str) {
    label(
        ui,
        text_font(tr(NS, key), sans(14.0, Weight::SemiBold), t.c.text_primary),
    );
    ui.add_space(12.0);
}

/// One column of `.bars`: label, track and value per row.
fn bars(ui: &mut Ui, t: &ThemeTokens, title: &'static str, rows: &[(String, f64)]) {
    label(
        ui,
        text_font(tr(NS, title), sans(12.0, Weight::Medium), t.c.text_muted),
    );
    ui.add_space(8.0);
    let max = rows.iter().map(|r| r.1).fold(0.0_f64, f64::max).max(0.0001);
    let width = ui.available_width();
    let values: Vec<_> = rows
        .iter()
        .map(|(_, cost)| {
            ui.painter().layout_no_wrap(
                money(*cost, 0.0),
                mono(11.0, Weight::Regular),
                t.c.text_muted,
            )
        })
        .collect();
    let value_w = values.iter().map(|g| g.size().x).fold(0.0_f32, f32::max);
    let rest = (width - value_w - 16.0).max(40.0);
    let label_w = rest * 1.2 / 2.2;
    for ((name, cost), value) in rows.iter().zip(values) {
        let (r, _) = ui.allocate_exact_size(vec2(width, 18.0), Sense::hover());
        let g = truncated(
            ui,
            name,
            sans(12.0, Weight::Regular),
            t.c.text_primary,
            label_w,
        );
        ui.painter().galley(
            pos2(r.left(), r.center().y - g.size().y / 2.0),
            g,
            t.c.text_primary,
        );
        let track = Rect::from_min_size(
            pos2(r.left() + label_w + 8.0, r.center().y - 4.0),
            vec2(rest - label_w, 8.0),
        );
        ui.painter().rect_filled(track, radius(4.0), t.c.hover_bg);
        let fill = Rect::from_min_size(track.min, vec2(track.width() * (*cost / max) as f32, 8.0));
        ui.painter()
            .rect_filled(fill, radius(4.0), t.c.accent_primary);
        ui.painter().galley(
            pos2(
                r.right() - value.size().x,
                r.center().y - value.size().y / 2.0,
            ),
            value,
            t.c.text_muted,
        );
        ui.add_space(4.0);
    }
}

/// `.tiles`: one grid with 1px rules, the value over its caption.
fn tile_grid(ui: &mut Ui, t: &ThemeTokens, tiles: &[(String, String)]) {
    let width = ui.available_width() - 2.0;
    let columns = (((width + 1.0) / 141.0).floor() as usize).clamp(1, tiles.len());
    let lines = tiles.len().div_ceil(columns);
    let cell = (width - (columns as f32 - 1.0)) / columns as f32;
    const H: f32 = 72.0;
    let size = vec2(width + 2.0, lines as f32 * H + (lines as f32 - 1.0) + 2.0);
    // Cells past the last tile stay blank rather than showing the rule colour.
    let (outer, _) = ui.allocate_exact_size(size, Sense::hover());
    ui.painter()
        .rect_filled(outer, radius(t.radii.md), t.c.divider);
    for i in 0..lines * columns {
        let at = outer.min
            + vec2(
                1.0 + (i % columns) as f32 * (cell + 1.0),
                1.0 + (i / columns) as f32 * (H + 1.0),
            );
        let r = Rect::from_min_size(at, vec2(cell, H));
        ui.painter().rect_filled(r, 0, t.c.app_bg);
        let Some((value, caption)) = tiles.get(i) else {
            continue;
        };
        let g = truncated(
            ui,
            value,
            sans(20.0, Weight::SemiBold),
            t.c.text_primary,
            cell - 32.0,
        );
        ui.painter()
            .galley(r.min + vec2(16.0, 12.0), g, t.c.text_primary);
        let g = ui.painter().layout(
            caption.clone(),
            sans(11.0, Weight::Regular),
            t.c.text_muted,
            cell - 32.0,
        );
        ui.painter()
            .with_clip_rect(r)
            .galley(r.min + vec2(16.0, 42.0), g, t.c.text_muted);
    }
}

/// The top tiles: workers, done, spend, tokens, then fix rounds, cycle time
/// and first-review pass rate.
fn tiles(
    ui: &mut Ui,
    t: &ThemeTokens,
    snap: &Snapshot,
    cycles: &HashMap<String, i64>,
    fixes: &HashMap<&str, u32>,
    passes: &HashMap<&str, bool>,
) {
    let usage = &snap.detail_usage;
    let spend = &snap.status.spend;
    let done = snap
        .tasks
        .iter()
        .filter(|x| x.stage == TaskStage::Done)
        .count();
    let mut out = Vec::new();
    let workers = format!("{} / {}", spend.active_workers, spend.max_workers);
    let caption = tf(
        NS,
        "dashboard.tile_workers",
        &[("count", &spend.active_workers)],
    );
    out.push((workers, caption));
    let progress = format!("{done} / {}", snap.tasks.len());
    out.push((progress, tr(NS, "dashboard.tile_done").to_owned()));
    let caption = if usage.estimated_usd > 0.0 {
        let amount = model::usd(usage.estimated_usd);
        tf(NS, "dashboard.tile_spent_estimated", &[("amount", &amount)])
    } else {
        tr(NS, "dashboard.tile_spent").to_owned()
    };
    out.push((money(usage.spent_usd, 0.0), caption));
    let input = usage.input_tokens + usage.cache_read_tokens;
    let caption = if input > 0 {
        let share = percent(usage.cache_read_tokens as f64 / input as f64);
        tf(NS, "dashboard.tile_tokens_cached", &[("share", &share)])
    } else {
        tr(NS, "dashboard.tile_tokens").to_owned()
    };
    let tokens = (usage.input_tokens + usage.output_tokens) as f64;
    out.push((crate::format::format_count(tokens), caption));
    let mean =
        (!fixes.is_empty()).then(|| f64::from(fixes.values().sum::<u32>()) / fixes.len() as f64);
    let cycle = median(cycles.values().copied().collect());
    let rate = (!passes.is_empty())
        .then(|| passes.values().filter(|p| **p).count() as f64 / passes.len() as f64);
    for (key, value) in [
        (
            "dashboard.tile_fix_rounds",
            mean.map_or_else(dash, |m| format!("{m:.1}")),
        ),
        (
            "dashboard.tile_cycle",
            cycle.map_or_else(dash, |s| model::duration(s, true)),
        ),
        ("dashboard.tile_first_pass", rate.map_or_else(dash, percent)),
    ] {
        out.push((value, tr(NS, key).to_owned()));
    }
    tile_grid(ui, t, &out);
}

pub(super) fn show(ui: &mut Ui, t: &ThemeTokens, snap: &Snapshot) {
    let cycles = cycle_times(&snap.insights.timeline);
    let fixes = fix_rounds(&snap.runs);
    let passes = first_pass(&snap.runs);
    let usage = &snap.detail_usage;
    tiles(ui, t, snap, &cycles, &fixes, &passes);
    let nothing_ran = snap.runs.iter().all(|r| r.role_kind == RoleKind::Lead)
        && usage.spent_usd == 0.0
        && usage.input_tokens + usage.output_tokens == 0;
    if nothing_ran {
        ui.add_space(8.0);
        let empty = tr(NS, "dashboard.empty");
        label(ui, text(empty, Type::Body, t.c.text_muted));
    }
    ui.add_space(20.0);
    let points = stages_over_time(&snap.tasks, &snap.insights.timeline, Utc::now().timestamp());
    let mut tasks: Vec<&FactoryTask> = snap.tasks.iter().collect();
    tasks.sort_by_key(|x| (STACK.iter().position(|s| *s == x.stage), x.sort_order));
    let cost: HashMap<&str, String> = usage
        .by_task
        .iter()
        .map(|x| (x.task_id.as_str(), money(x.cost, x.estimated_cost)))
        .collect();
    let all_id = egui::Id::unique(("dashboard-all-tasks", &snap.factory.id));
    let mut all = ui.data(|d| d.get_temp::<bool>(all_id)).unwrap_or(false);
    section_title(ui, t, "dashboard.progress");
    if !tasks.is_empty() {
        ui.scope(|ui| {
            if points.len() > 1 {
                stage_chart(ui, t, &points);
                ui.add_space(12.0);
            }
            let shown = if all { tasks.len() } else { TASK_ROWS };
            let rows: Vec<Vec<String>> = tasks
                .iter()
                .take(shown)
                .map(|x| {
                    let id = x.id.as_str();
                    vec![
                        x.title.clone(),
                        tr(NS, stage_key(x.stage)).to_owned(),
                        cycles
                            .get(id)
                            .map_or_else(dash, |s| model::duration(*s, true)),
                        fixes.get(id).copied().unwrap_or(0).to_string(),
                        passes.get(id).map_or_else(dash, |p| {
                            let key = if *p {
                                "dashboard.first_pass_passed"
                            } else {
                                "dashboard.first_pass_failed"
                            };
                            tr(NS, key).to_owned()
                        }),
                        cost.get(id).cloned().unwrap_or_else(dash),
                    ]
                })
                .collect();
            let head = [
                "dashboard.col_task",
                "dashboard.col_stage",
                "dashboard.col_cycle",
                "dashboard.col_fix_rounds",
                "dashboard.col_first_pass",
                "dashboard.col_cost",
            ]
            .map(|k| tr(NS, k));
            table(ui, t, &head, &rows);
            if tasks.len() > TASK_ROWS {
                let more = tf(NS, "dashboard.show_all", &[("count", &tasks.len())]);
                let title = if all {
                    tr(NS, "dashboard.show_fewer")
                } else {
                    &more
                };
                if Button::ghost(title).small().show(ui, t).clicked() {
                    all = !all;
                }
            }
        });
    }
    ui.data_mut(|d| d.insert_temp(all_id, all));
    ui.add_space(20.0);
    let agents = agent_stats(&snap.runs);
    section_title(ui, t, "dashboard.agents");
    if agents.is_empty() {
        let none = tr(NS, "dashboard.no_runs");
        label(ui, text(none, Type::Caption, t.c.text_muted));
    } else {
        let head = [
            "dashboard.col_role",
            "dashboard.col_agent",
            "dashboard.col_runs",
            "run_status.completed",
            "run_status.failed",
            "run_status.timed_out",
            "run_status.stopped",
            "dashboard.col_active",
            "dashboard.col_median",
        ]
        .map(|k| tr(NS, k));
        let rows: Vec<Vec<String>> = agents
            .iter()
            .map(|a| {
                let mut v = vec![
                    tr(NS, role_key(a.role)).to_owned(),
                    a.agent.clone(),
                    a.runs.to_string(),
                ];
                v.extend(a.by_status.map(|n| n.to_string()));
                v.push(a.median_s.map_or_else(dash, |s| model::duration(s, true)));
                v
            })
            .collect();
        table(ui, t, &head, &rows);
    }
    ui.add_space(20.0);
    let budget = snap.factory.budget_usd;
    section_title(ui, t, "dashboard.spend");
    let line = spend_summary(usage.spent_usd, usage.estimated_usd, budget);
    label(ui, text(line, Type::Caption, t.c.text_muted));
    let points = cumulative(&snap.insights.spend_by_hour, Utc::now().timestamp());
    if points.len() > 1 {
        ui.add_space(12.0);
        spend_chart(ui, t, &points, budget);
    }
    ui.add_space(12.0);
    let mut roles: Vec<(String, f64)> = super::spend_by_role(snap)
        .into_iter()
        .map(|(role, cost)| (role.to_owned(), cost))
        .collect();
    roles.sort_by(|a, b| b.1.total_cmp(&a.1));
    let titles: HashMap<&str, &str> = snap
        .tasks
        .iter()
        .map(|x| (x.id.as_str(), x.title.as_str()))
        .collect();
    let top: Vec<(String, f64)> = usage
        .by_task
        .iter()
        .filter(|x| x.cost > 0.0 || x.tokens > 0)
        .take(5)
        .map(|x| {
            let title = titles.get(x.task_id.as_str()).copied();
            (title.unwrap_or(&x.task_id).to_owned(), x.cost)
        })
        .collect();
    let columns: Vec<_> = [
        ("dashboard.by_role", roles),
        ("dashboard.by_model", by_model(&usage.by_role)),
        ("dashboard.top_tasks", top),
    ]
    .into_iter()
    .filter(|c| !c.1.is_empty())
    .collect();
    if !columns.is_empty() {
        // `repeat(auto-fit, minmax(240px, 1fr))`.
        let width = ui.available_width();
        let fit = (((width + 16.0) / 256.0).floor() as usize).clamp(1, columns.len());
        let cell = (width - 16.0 * (fit as f32 - 1.0)) / fit as f32;
        for line in columns.chunks(fit) {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 16.0;
                for (title, rows) in line {
                    ui.vertical(|ui| {
                        ui.set_width(cell);
                        ui.spacing_mut().item_spacing.y = 0.0;
                        bars(ui, t, title, rows);
                    });
                }
            });
            ui.add_space(16.0);
        }
    }
    ui.add_space(4.0);
    section_title(ui, t, "dashboard.tokens");
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = vec2(20.0, 8.0);
        for (key, n) in [
            ("dashboard.tokens_input", usage.input_tokens),
            ("dashboard.tokens_output", usage.output_tokens),
            ("dashboard.tokens_cache", usage.cache_read_tokens),
        ] {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                label(
                    ui,
                    text_font(tr(NS, key), sans(11.0, Weight::Regular), t.c.text_muted),
                );
                label(
                    ui,
                    text_font(
                        crate::format::format_count(n as f64),
                        sans(16.0, Weight::SemiBold),
                        t.c.text_primary,
                    ),
                );
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(task: &str, kind: &str, at: u32, verdict: Option<&str>) -> FactoryRun {
        serde_json::from_value(serde_json::json!({
            "id": format!("{task}-{at}"), "factory_id": "f", "task_id": task,
            "role": "r", "role_kind": kind, "status": "completed",
            "report": verdict.map(|v| serde_json::json!({ "verdict": v })),
            "started_at": format!("2026-12-01T10:{at:02}:00Z"),
            "finished_at": format!("2026-12-01T10:{:02}:00Z", at + 2),
            "created_at": format!("2026-12-01T10:{at:02}:00Z"),
        }))
        .unwrap()
    }

    fn change(id: i64, at: u32, from: TaskStage, to: TaskStage) -> TimelineEvent {
        TimelineEvent {
            id,
            kind: TimelineKind::StageChanged,
            task_id: Some("a".into()),
            run_id: None,
            created_at: format!("2026-12-01T10:{at:02}:00Z"),
            from: Some(from),
            to: Some(to),
            action_id: None,
            summary: String::new(),
        }
    }

    #[test]
    fn first_pass_takes_the_first_round_and_the_merge_wins() {
        let runs = [
            run("a", "review", 1, Some("changes_requested")),
            run("a", "merge_review", 2, Some("approve")),
            run("b", "review", 1, Some("approve")),
            run("b", "review", 2, Some("changes_requested")),
            run("b", "fix", 3, None),
            run("b", "review", 4, Some("approve")),
            run("c", "implement", 1, None),
        ];
        let p = first_pass(&runs);
        assert_eq!(
            (p.get("a"), p.get("b"), p.get("c")),
            (Some(&true), Some(&false), None)
        );
        assert_eq!(fix_rounds(&runs)["b"], 1);
        let stats = agent_stats(&runs);
        assert_eq!(
            (stats[0].role, stats[0].runs, stats[0].median_s),
            (RoleKind::Review, 4, Some(120))
        );
    }

    #[test]
    fn cycle_time_runs_from_the_backlog_to_the_first_arrival() {
        use TaskStage::{AwaitingApproval, Backlog, Done, InFlight};
        let line = [
            change(1, 0, Backlog, InFlight),
            change(2, 5, InFlight, AwaitingApproval),
            change(3, 9, AwaitingApproval, Done),
        ];
        assert_eq!(cycle_times(&line)["a"], 300);
    }

    #[test]
    fn spend_accumulates_by_hour_up_to_now_and_says_what_is_estimated() {
        let hours: Vec<SpendPoint> = [
            ("2026-12-01T10:00:00Z", 1.0, 0.0),
            ("2026-12-01T12:00:00Z", 2.0, 0.5),
        ]
        .map(|(hour, cost, estimated)| {
            serde_json::from_value(serde_json::json!({
                "hour": hour, "cost": cost, "estimated_cost": estimated,
                "turns": 1, "unpriced_turns": 0, "input_tokens": 0,
                "output_tokens": 0, "cache_read_tokens": 0, "tokens": 0,
            }))
            .unwrap()
        })
        .into();
        let now = parse("2026-12-01T12:30:00Z").unwrap();
        let points = cumulative(&hours, now);
        let spent: Vec<f64> = points.iter().map(|p| p.1).collect();
        assert_eq!(spent, [0.0, 1.0, 3.0]);
        assert_eq!(points.last().unwrap().0, now);
        assert_eq!(money(0.0, 0.0), "—");
        assert_eq!(money(3.0, 0.5), "$3.00 est.");
        assert_eq!(
            spend_summary(3.0, 0.5, Some(10.0)),
            "$3.00 spent, $0.50 of it estimated. Budget $10."
        );
        assert_eq!(parse("2026-12-01 12:30:00"), Some(now));
    }
}
