//! Draft tasks keep proposal scope and dependencies until the owner edits them.
//! Like the web setup sheet, reorder and remove refer to tasks, not row labels.

use super::{DraftTask, SetupSheet};
use claudette::factory::estimate::{Estimate, estimate_from_samples};
use claudette::model::TaskRisk;

#[derive(Debug, Clone, Default)]
pub(super) struct EstimateCache {
    counts: Option<(usize, usize, i64)>,
    estimate: Option<Estimate>,
}

impl SetupSheet {
    pub fn move_task(&mut self, from: usize, to: usize) {
        self.tasks.swap(from, to);
        for task in &mut self.tasks {
            for index in &mut task.depends_on_index {
                if *index == from {
                    *index = to;
                } else if *index == to {
                    *index = from;
                }
            }
        }
    }

    pub fn remove_task(&mut self, row: usize) {
        self.tasks.remove(row);
        for task in &mut self.tasks {
            task.depends_on_index.retain_mut(|index| {
                if *index == row {
                    return false;
                }
                if *index > row {
                    *index -= 1
                }
                true
            });
        }
    }

    // Ignore whitespace-only rows in the plan and remove edges to them.
    pub(super) fn kept_tasks(&self) -> Vec<DraftTask> {
        let mut tasks = Vec::with_capacity(self.tasks.len());
        let mut positions = vec![None; self.tasks.len()];
        for (i, t) in self.tasks.iter().enumerate() {
            let title = t.title.trim();
            if title.is_empty() {
                continue;
            }
            positions[i] = Some(tasks.len());
            let mut kept = t.clone();
            kept.title = title.to_owned();
            tasks.push(kept);
        }
        for task in &mut tasks {
            task.depends_on_index = task
                .depends_on_index
                .iter()
                .filter_map(|&i| positions.get(i).copied().flatten())
                .collect();
        }
        tasks
    }

    /// Historical samples arrive with the other repository defaults. Recompute
    /// the quartiles only when the plan's mix or concurrency changes.
    pub fn estimate(&mut self) -> Option<&Estimate> {
        let defaults = self.defaults.data.as_ref()?;
        let (tasks, risky) = self
            .tasks
            .iter()
            .filter(|t| !t.title.trim().is_empty())
            .fold((0, 0), |(n, r), t| {
                (n + 1, r + usize::from(t.risk == Some(TaskRisk::Risky)))
            });
        let workers = self.workers().unwrap_or(defaults.max_workers);
        let counts = (tasks, risky, workers);
        if self.estimate.counts != Some(counts) {
            self.estimate = EstimateCache {
                counts: Some(counts),
                estimate: estimate_from_samples(&defaults.samples, tasks, risky, workers),
            };
        }
        self.estimate.estimate.as_ref()
    }
}
