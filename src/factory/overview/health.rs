//! A factory's one-word health and its detail.

use super::*;

/// What [`health`] judges.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct HealthInputs {
    pub status: Option<FactoryStatus>,
    pub never_started: bool,
    /// `(waiting_seconds, unblocks-task-ids)` per item waiting on the owner.
    pub needs: Vec<(i64, Vec<String>)>,
    pub spent_usd: f64,
    pub budget_usd: Option<f64>,
    pub budget_wakes_held: bool,
    /// `(seconds, cause)` of each `no_run` / `run_silent` task stall.
    pub stalls: Vec<(i64, StallCause)>,
    /// The lead's silence, in seconds.
    pub lead_silent_seconds: Option<i64>,
    pub capacity_left: i64,
    /// Ready work waiting for a slot.
    pub queued: usize,
    pub paused_seconds: Option<i64>,
    pub done: usize,
    pub total: usize,
    pub eta_seconds: Option<i64>,
}

/// A factory's health. Ended factories are `done`, and a never-started
/// draft is `never_started`, before anything else: neither is expected to
/// move. Then, first that applies: `waiting_on_you`, `budget`, `stalled`,
/// `capacity`, `paused`, `done` (every task done), `on_track`.
pub fn health(h: &HealthInputs) -> FactoryHealth {
    let of = |kind, detail| FactoryHealth { kind, detail };
    if matches!(
        h.status,
        Some(FactoryStatus::Completed | FactoryStatus::Archived)
    ) {
        return of(HealthKind::Done, HealthDetail::default());
    }
    if h.never_started {
        return of(HealthKind::NeverStarted, HealthDetail::default());
    }
    if !h.needs.is_empty() {
        let blocks: HashSet<&String> = h.needs.iter().flat_map(|(_, ts)| ts).collect();
        return of(
            HealthKind::WaitingOnYou,
            HealthDetail {
                count: Some(h.needs.len()),
                oldest_seconds: h.needs.iter().map(|(s, _)| *s).max(),
                blocks_tasks: Some(blocks.len()),
                ..Default::default()
            },
        );
    }
    let reached = h.budget_usd.is_some_and(|b| h.spent_usd >= b);
    if reached || h.budget_wakes_held {
        return of(
            HealthKind::Budget,
            HealthDetail {
                spent_usd: Some(h.spent_usd),
                budget_usd: h.budget_usd,
                held: h.budget_wakes_held,
                ..Default::default()
            },
        );
    }
    if !h.stalls.is_empty() || h.lead_silent_seconds.is_some() {
        let longest = h.stalls.iter().max_by_key(|(s, _)| *s).copied();
        let lead_longer = match (h.lead_silent_seconds, longest) {
            (Some(l), Some((s, _))) => l > s,
            (Some(_), None) => true,
            _ => false,
        };
        return of(
            HealthKind::Stalled,
            HealthDetail {
                count: Some(h.stalls.len() + usize::from(h.lead_silent_seconds.is_some())),
                longest_seconds: if lead_longer {
                    h.lead_silent_seconds
                } else {
                    longest.map(|(s, _)| s)
                },
                cause: if lead_longer {
                    Some(StallCause::RunSilent)
                } else {
                    longest.map(|(_, c)| c)
                },
                lead: h.lead_silent_seconds.is_some(),
                ..Default::default()
            },
        );
    }
    if h.status == Some(FactoryStatus::Active) && h.capacity_left <= 0 && h.queued > 0 {
        return of(
            HealthKind::Capacity,
            HealthDetail {
                queued: Some(h.queued),
                ..Default::default()
            },
        );
    }
    if h.status == Some(FactoryStatus::Paused) {
        return of(
            HealthKind::Paused,
            HealthDetail {
                by_owner: None,
                seconds: h.paused_seconds,
                ..Default::default()
            },
        );
    }
    if h.total > 0 && h.done == h.total {
        return of(HealthKind::Done, HealthDetail::default());
    }
    of(
        HealthKind::OnTrack,
        HealthDetail {
            eta_seconds: h.eta_seconds,
            ..Default::default()
        },
    )
}
