//! The setup sheet's estimate for a new factory's plan: cost and time from
//! this repository's own finished factory tasks, never invented.
//!
//! A sample is one `done` task of any factory of the repository: what its
//! runs' turns cost (implement, review and fix rounds together, attributed
//! the way [`super::usage`] attributes them) and how long it took from its
//! first run's start to its last run's end. The estimate is the p25 to p75
//! of those per-task figures, scaled by the plan's task count (risky and
//! routine tasks separately when there are enough of each), and the hours
//! divided by the worker limit. Under [`MIN_SAMPLE`] done tasks there is no
//! estimate.

use serde::{Deserialize, Serialize};

use crate::db::Database;
use crate::model::{RunStatus, TaskRisk, TaskStage};

use super::usage::factory_usage;
use super::{Result, parse_time};

/// Done tasks needed before an estimate is shown.
pub const MIN_SAMPLE: usize = 5;

/// Done tasks of one risk needed before that risk gets its own figures;
/// below it both risks share the pooled figures.
pub const MIN_SAMPLE_PER_RISK: usize = 3;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Estimate {
    pub low_usd: f64,
    pub high_usd: f64,
    pub low_hours: f64,
    pub high_hours: f64,
    /// Runs behind the samples (the "from N past runs" line).
    pub sample_runs: i64,
}

/// One finished task.
#[derive(Debug, Clone, PartialEq)]
pub struct TaskSample {
    pub risk: TaskRisk,
    pub cost_usd: f64,
    pub hours: f64,
    pub runs: i64,
}

/// The `q` quantile (0..=1) of `values` by linear interpolation; `values`
/// must not be empty.
fn quantile(values: &[f64], q: f64) -> f64 {
    let mut v = values.to_vec();
    v.sort_by(f64::total_cmp);
    let pos = q * (v.len() - 1) as f64;
    let (lo, hi) = (pos.floor() as usize, pos.ceil() as usize);
    v[lo] + (v[hi] - v[lo]) * (pos - lo as f64)
}

/// p25 and p75 of a field over `samples`.
fn band(samples: &[&TaskSample], field: fn(&TaskSample) -> f64) -> (f64, f64) {
    let values: Vec<f64> = samples.iter().map(|s| field(s)).collect();
    (quantile(&values, 0.25), quantile(&values, 0.75))
}

/// The estimate for a plan of `task_count` tasks (`risky_count` of them
/// risky) run by `max_workers` workers, from `samples`. `None` under
/// [`MIN_SAMPLE`] samples or for an empty plan.
pub fn estimate_from_samples(
    samples: &[TaskSample],
    task_count: usize,
    risky_count: usize,
    max_workers: i64,
) -> Option<Estimate> {
    if samples.len() < MIN_SAMPLE || task_count == 0 {
        return None;
    }
    let risky_count = risky_count.min(task_count);
    let all: Vec<&TaskSample> = samples.iter().collect();
    let of = |risk: TaskRisk| -> Vec<&TaskSample> {
        let v: Vec<&TaskSample> = samples.iter().filter(|s| s.risk == risk).collect();
        if v.len() >= MIN_SAMPLE_PER_RISK {
            v
        } else {
            all.clone()
        }
    };
    let (routine, risky) = (of(TaskRisk::Routine), of(TaskRisk::Risky));
    let routine_n = (task_count - risky_count) as f64;
    let risky_n = risky_count as f64;
    let (rc_lo, rc_hi) = band(&routine, |s| s.cost_usd);
    let (kc_lo, kc_hi) = band(&risky, |s| s.cost_usd);
    let (rh_lo, rh_hi) = band(&routine, |s| s.hours);
    let (kh_lo, kh_hi) = band(&risky, |s| s.hours);
    let workers = max_workers.max(1) as f64;
    // Workers cannot share a task, so a plan smaller than the worker limit
    // is no faster than one task per worker.
    let parallel = workers.min(task_count as f64);
    Some(Estimate {
        low_usd: routine_n * rc_lo + risky_n * kc_lo,
        high_usd: routine_n * rc_hi + risky_n * kc_hi,
        low_hours: (routine_n * rh_lo + risky_n * kh_lo) / parallel,
        high_hours: (routine_n * rh_hi + risky_n * kh_hi) / parallel,
        sample_runs: samples.iter().map(|s| s.runs).sum(),
    })
}

/// Every done task of `repository_id`'s factories as a sample. A task
/// whose runs have no usable times counts 0 hours.
pub fn repository_samples(db: &Database, repository_id: &str) -> Result<Vec<TaskSample>> {
    let mut out = Vec::new();
    for factory in db.list_factories()? {
        if factory.repository_id != repository_id {
            continue;
        }
        let tasks: Vec<_> = super::state::list_tasks(db, &factory.id)?
            .into_iter()
            .filter(|t| t.stage == TaskStage::Done)
            .collect();
        if tasks.is_empty() {
            continue;
        }
        let usage = factory_usage(db, &factory.id)?;
        let runs = db.list_factory_runs(&factory.id)?;
        for task in tasks {
            let task_runs: Vec<_> = runs
                .iter()
                .filter(|r| r.task_id.as_deref() == Some(task.id.as_str()))
                .collect();
            let start = task_runs
                .iter()
                .filter_map(|r| r.started_at.as_deref().and_then(parse_time))
                .min();
            let end = task_runs
                .iter()
                .filter(|r| r.status != RunStatus::Running)
                .filter_map(|r| r.finished_at.as_deref().and_then(parse_time))
                .max();
            let hours = match (start, end) {
                (Some(s), Some(e)) if e > s => (e - s).num_seconds() as f64 / 3600.0,
                _ => 0.0,
            };
            let cost_usd = usage
                .by_task
                .iter()
                .find(|u| u.task_id == task.id)
                .map_or(0.0, |u| u.cost);
            out.push(TaskSample {
                risk: task.risk,
                cost_usd,
                hours,
                runs: task_runs.len() as i64,
            });
        }
    }
    Ok(out)
}

/// The setup sheet's estimate for `repository_id`; see the module docs.
pub fn factory_setup_estimate(
    db: &Database,
    repository_id: &str,
    task_count: usize,
    risky_count: usize,
    max_workers: i64,
) -> Result<Option<Estimate>> {
    let samples = repository_samples(db, repository_id)?;
    Ok(estimate_from_samples(
        &samples,
        task_count,
        risky_count,
        max_workers,
    ))
}

#[cfg(test)]
#[path = "estimate/tests.rs"]
mod tests;
