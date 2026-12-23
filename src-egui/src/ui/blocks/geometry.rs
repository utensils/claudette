//! Pure geometry: chart scales and label thinning and
//! plan bars.

use super::spec::{ChartType, PlanSpec, PlanStart, PlanUnit};

#[derive(Debug, Clone, PartialEq)]
pub struct Scale {
    pub min: f64,
    pub max: f64,
    pub ticks: Vec<f64>,
}

fn nice_step(raw: f64) -> f64 {
    if raw.is_nan() || raw <= 0.0 {
        return 1.0;
    }
    let exp = 10f64.powf(raw.log10().floor());
    let f = raw / exp;
    let nice = if f <= 1.0 {
        1.0
    } else if f <= 2.0 {
        2.0
    } else if f <= 2.5 {
        2.5
    } else if f <= 5.0 {
        5.0
    } else {
        10.0
    };
    nice * exp
}

/// `Number(x.toPrecision(12))`.
fn precision12(x: f64) -> f64 {
    format!("{x:.11e}").parse().unwrap_or(x)
}

/// A y scale that always includes zero, rounded out to nice ticks.
pub fn nice_scale(values: &[f64], tick_count: usize) -> Scale {
    let mut lo = values.iter().copied().fold(0.0_f64, f64::min);
    let mut hi = values.iter().copied().fold(0.0_f64, f64::max);
    if hi == lo {
        hi = lo + 1.0;
    }
    let step = nice_step((hi - lo) / (tick_count.max(2) - 1) as f64);
    lo = (lo / step).floor() * step;
    hi = (hi / step).ceil() * step;
    let steps = ((hi - lo) / step).round() as usize;
    let ticks = (0..=steps)
        .map(|k| {
            let raw = lo + k as f64 * step;
            if raw.abs() < step * 1e-9 {
                0.0
            } else {
                precision12(raw)
            }
        })
        .collect();
    Scale {
        min: lo,
        max: hi,
        ticks,
    }
}

/// Approximate width of one mono axis character at 11px.
pub const AXIS_CHAR_PX: f32 = 7.0;
const AXIS_LABEL_GAP_PX: f32 = 12.0;

fn js_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// Which x labels to draw so they don't collide at this width. Counts back
/// from the last label in equal steps.
pub fn visible_label_indices(labels: &[String], plot_width: f32) -> Vec<usize> {
    let count = labels.len();
    if count == 0 {
        return Vec::new();
    }
    let longest = labels.iter().map(|l| js_len(l)).max().unwrap_or(1).max(1);
    let slot = longest as f32 * AXIS_CHAR_PX + AXIS_LABEL_GAP_PX;
    let fit = ((plot_width / slot).floor() as usize).max(1);
    let step = count.div_ceil(fit).max(1);
    let mut out: Vec<usize> = (0..count).rev().step_by(step).collect();
    out.reverse();
    out
}

/// Index of the x slot under a pointer at `offset` px into the plot.
pub fn slot_at(offset: f32, plot_width: f32, count: usize, ty: ChartType) -> usize {
    if count <= 1 || plot_width <= 0.0 {
        return 0;
    }
    let raw = match ty {
        ChartType::Bar => ((offset / plot_width) * count as f32).floor(),
        ChartType::Line => ((offset / plot_width) * (count - 1) as f32).round(),
    };
    (raw.max(0.0) as usize).min(count - 1)
}

/// Most columns the plan axis draws; steps past it are clipped.
pub const PLAN_MAX_COLUMNS: usize = 60;
const MIN_DAY_COLUMNS: usize = 5;
const MIN_WEEK_COLUMNS: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlanBar {
    pub start_col: usize,
    pub span: usize,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PlanLayout {
    pub columns: usize,
    /// A weekday index (0 = Monday) or a week offset per column.
    pub column_ids: Vec<usize>,
    /// Now along the axis, 0..1.
    pub today: f64,
    pub bars: Vec<PlanBar>,
    pub weekday_axis: bool,
}

fn clip(start: usize, span: usize, columns: usize) -> PlanBar {
    let start_col = start.min(columns);
    PlanBar {
        start_col,
        span: span.min(columns - start_col),
    }
}

/// `planLayout(spec, now)`: `today_idx` is Monday = 0, `moment` how far
/// through the local day it is (0..1).
pub fn plan_layout(spec: &PlanSpec, today_idx: usize, moment: f64) -> PlanLayout {
    let start_of = |s: &PlanStart, origin: usize| match s {
        PlanStart::Offset(n) => origin + *n as usize,
        PlanStart::Weekday(d) => *d,
    };
    if spec.unit == PlanUnit::Week {
        let raw: Vec<(usize, usize)> = spec
            .steps
            .iter()
            .map(|s| (start_of(&s.start, 0), s.length as usize))
            .collect();
        let columns = raw
            .iter()
            .map(|(a, b)| a + b)
            .chain([MIN_WEEK_COLUMNS])
            .max()
            .unwrap_or(MIN_WEEK_COLUMNS)
            .min(PLAN_MAX_COLUMNS);
        return PlanLayout {
            columns,
            column_ids: (0..columns).collect(),
            today: (today_idx as f64 + moment) / 7.0 / columns as f64,
            bars: raw.iter().map(|(a, b)| clip(*a, *b, columns)).collect(),
            weekday_axis: false,
        };
    }
    let weekday_axis = spec
        .steps
        .iter()
        .any(|s| matches!(s.start, PlanStart::Weekday(_)));
    let origin = if weekday_axis { today_idx } else { 0 };
    let raw: Vec<(usize, usize)> = spec
        .steps
        .iter()
        .map(|s| (start_of(&s.start, origin), s.length as usize))
        .collect();
    let columns = raw
        .iter()
        .map(|(a, b)| a + b)
        .chain([MIN_DAY_COLUMNS])
        .max()
        .unwrap_or(MIN_DAY_COLUMNS)
        .min(PLAN_MAX_COLUMNS);
    let first = if weekday_axis { 0 } else { today_idx };
    PlanLayout {
        columns,
        column_ids: (0..columns).map(|i| (first + i) % 7).collect(),
        today: (origin as f64 + moment) / columns as f64,
        bars: raw.iter().map(|(a, b)| clip(*a, *b, columns)).collect(),
        weekday_axis,
    }
}

/// Today's weekday (Monday = 0) and how far through the local day it is.
pub fn local_now() -> (usize, f64) {
    use chrono::{Datelike, Timelike};
    let now = chrono::Local::now();
    let idx = now.weekday().num_days_from_monday() as usize;
    let secs = now.num_seconds_from_midnight() as f64;
    (idx, secs / 86_400.0)
}
