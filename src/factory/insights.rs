//! What the factory view's Tracks and Dashboard tabs and the app
//! dashboard's factories tile read, on top of the board snapshot and
//! [`super::usage`]:
//!
//! - [`factory_insights`]: spend per run (for a Tracks segment), spend per
//!   hour (the dashboard's spend-over-time chart) and the timeline events
//!   (stage changes, attention spans, owner actions).
//! - [`factories_overview`]: one row per active or paused factory, with
//!   its health and counts from [`super::overview`];
//!   [`factories_portfolio_with`] adds the inbox line across them.
//!
//! Spend uses the same turn scope and run attribution as
//! [`super::usage::factory_usage`], so per-run figures plus the lead's add
//! up to `spent_usd`. Usage is keyed by chat session with no foreign key
//! (D10), so turns of a deleted worker workspace still count.

use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, Timelike, Utc};
use serde::{Deserialize, Serialize};

use crate::db::Database;
use crate::model::factory_overview::FactoryHealth;
use crate::model::{
    CostSource, FactoryEvent, FactoryEventKind, FactoryStatus, RunStatus, TaskStage, TurnUsage,
};

use super::orchestration::{RUN_ATTENTION_CLEARED, RUN_NEEDS_ATTENTION};
use super::stall::StallInputs;
use super::state::get_factory;
use super::status::pending_approvals;
use super::usage::{AttributedTurn, attributed_turns};
use super::{Result, parse_time};

/// Spend and tokens of a set of turns.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UsageTotals {
    pub turns: i64,
    /// Sum of known costs, reported and estimated. Unpriced turns add 0.
    pub cost: f64,
    /// The part of `cost` whose `cost_source` is `estimated`.
    pub estimated_cost: f64,
    /// Turns with no cost at all, so the UI can show a dash instead of
    /// `$0.00` when every turn is unpriced.
    pub unpriced_turns: i64,
    /// Input plus output tokens.
    pub tokens: i64,
}

impl UsageTotals {
    fn add(&mut self, turn: &TurnUsage) {
        let cost = turn.cost_usd.unwrap_or(0.0);
        self.turns += 1;
        self.cost += cost;
        if turn.cost_source == Some(CostSource::Estimated) {
            self.estimated_cost += cost;
        }
        if turn.cost_usd.is_none() {
            self.unpriced_turns += 1;
        }
        self.tokens += turn.input_tokens.unwrap_or(0) + turn.output_tokens.unwrap_or(0);
    }
}

/// One run's turns.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RunUsage {
    pub run_id: String,
    #[serde(flatten)]
    pub totals: UsageTotals,
}

/// One UTC hour's turns.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SpendPoint {
    /// Start of the hour, RFC 3339 UTC (`2026-11-27T13:00:00Z`).
    pub hour: String,
    #[serde(flatten)]
    pub totals: UsageTotals,
}

/// What a timeline event is about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TimelineKind {
    StageChanged,
    NeedsAttention,
    AttentionCleared,
    OwnerAction,
    OwnerActionDone,
}

/// One event the Tracks view draws.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TimelineEvent {
    pub id: i64,
    pub kind: TimelineKind,
    pub task_id: Option<String>,
    pub run_id: Option<String>,
    pub created_at: String,
    /// `stage_changed` only.
    pub from: Option<TaskStage>,
    pub to: Option<TaskStage>,
    /// `owner_action_done` only: the action it completes.
    pub action_id: Option<i64>,
    /// First line of the event body; empty for attention notes.
    pub summary: String,
}

/// Everything the Tracks and Dashboard tabs need beyond the snapshot,
/// usage totals and the runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FactoryInsights {
    pub factory_id: String,
    /// Runs with at least one turn, in run order.
    pub by_run: Vec<RunUsage>,
    /// Lead-session turns that belong to no run.
    pub lead_without_run: UsageTotals,
    /// Hours with at least one turn, oldest first. Turns whose time does
    /// not parse are left out here but counted in `by_run`.
    pub spend_by_hour: Vec<SpendPoint>,
    /// Oldest first.
    pub timeline: Vec<TimelineEvent>,
}

/// Longest summary carried per timeline event, in characters.
const TIMELINE_SUMMARY_CHARS: usize = 160;

fn hour_of(t: DateTime<Utc>) -> String {
    t.with_minute(0)
        .and_then(|t| t.with_second(0))
        .and_then(|t| t.with_nanosecond(0))
        .unwrap_or(t)
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string()
}

fn timeline_event(e: FactoryEvent) -> Option<TimelineEvent> {
    let data = e.data.as_ref();
    let field = |key: &str| data.and_then(|d| d.get(key));
    let stage = |key: &str| {
        field(key)
            .and_then(|v| v.as_str())
            .and_then(|s| s.parse::<TaskStage>().ok())
    };
    let kind = match e.kind {
        FactoryEventKind::StageChanged => TimelineKind::StageChanged,
        FactoryEventKind::OwnerAction => TimelineKind::OwnerAction,
        FactoryEventKind::OwnerActionDone => TimelineKind::OwnerActionDone,
        FactoryEventKind::Note => match field("event").and_then(|v| v.as_str()) {
            Some(RUN_NEEDS_ATTENTION) => TimelineKind::NeedsAttention,
            Some(RUN_ATTENTION_CLEARED) => TimelineKind::AttentionCleared,
            _ => return None,
        },
        _ => return None,
    };
    let summary = match kind {
        TimelineKind::NeedsAttention | TimelineKind::AttentionCleared => String::new(),
        _ => super::one_line(&e.body, TIMELINE_SUMMARY_CHARS),
    };
    Some(TimelineEvent {
        id: e.id,
        kind,
        from: stage("from"),
        to: stage("to"),
        action_id: field("action_id").and_then(|v| v.as_i64()),
        task_id: e.task_id,
        run_id: e.run_id,
        created_at: e.created_at,
        summary,
    })
}

/// Spend per run and per hour, and the timeline, for `factory_id`.
pub fn factory_insights(db: &Database, factory_id: &str) -> Result<FactoryInsights> {
    let factory = get_factory(db, factory_id)?;
    let runs = db.list_factory_runs(factory_id)?;
    let turns = attributed_turns(db, &factory, &runs)?;

    let mut by_run: HashMap<&str, UsageTotals> = HashMap::new();
    let mut lead_without_run = UsageTotals::default();
    let mut by_hour: BTreeMap<String, UsageTotals> = BTreeMap::new();
    for AttributedTurn { turn, run } in &turns {
        match run {
            Some(run) => by_run.entry(run.id.as_str()).or_default().add(turn),
            None => lead_without_run.add(turn),
        }
        if let Some(t) = parse_time(&turn.created_at) {
            by_hour.entry(hour_of(t)).or_default().add(turn);
        }
    }

    let timeline = db
        .list_factory_timeline_events(factory_id, &[RUN_NEEDS_ATTENTION, RUN_ATTENTION_CLEARED])?
        .into_iter()
        .filter_map(timeline_event)
        .collect();

    Ok(FactoryInsights {
        factory_id: factory.id,
        by_run: runs
            .iter()
            .filter_map(|r| {
                by_run.remove(r.id.as_str()).map(|totals| RunUsage {
                    run_id: r.id.clone(),
                    totals,
                })
            })
            .collect(),
        lead_without_run,
        spend_by_hour: by_hour
            .into_iter()
            .map(|(hour, totals)| SpendPoint { hour, totals })
            .collect(),
        timeline,
    })
}

/// One factory on the app dashboard's tile.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FactoryOverviewRow {
    pub factory_id: String,
    pub name: String,
    pub status: FactoryStatus,
    pub lead_workspace_id: String,
    /// Runs `running` or `needs_attention`, the lead's included.
    pub running_agents: i64,
    /// `awaiting_approval` tasks with an open approval action (D32).
    pub awaiting_approval: i64,
    pub open_owner_actions: i64,
    /// Turns at or after `since` (the caller's local midnight).
    pub today: UsageTotals,
    /// The factory's health ([`super::overview`]). `None` from an app that
    /// predates it.
    #[serde(default)]
    pub health: Option<FactoryHealth>,
    /// Items waiting on the owner (the overview's `needs_you`).
    #[serde(default)]
    pub needs_you: usize,
    /// The longest any of them has waited.
    #[serde(default)]
    pub needs_you_oldest_seconds: Option<i64>,
    /// Implement and fix runs holding a worker slot: what `max_workers`
    /// limits (see `FactoryOverview::workers_busy`).
    #[serde(default)]
    pub workers_busy: usize,
    /// Occupied lanes: worker runs plus review rounds (can exceed
    /// `max_workers`).
    #[serde(default)]
    pub lanes_busy: usize,
    #[serde(default)]
    pub max_workers: i64,
    /// Worker slots free; 0 or less: full.
    #[serde(default)]
    pub capacity_left: i64,
    #[serde(default)]
    pub done: usize,
    #[serde(default)]
    pub total: usize,
    #[serde(default)]
    pub spent_usd: f64,
    #[serde(default)]
    pub budget_usd: Option<f64>,
    /// Tasks done on each of the last seven local days, oldest first.
    #[serde(default)]
    pub done_per_day: Vec<i64>,
    /// Seconds since it was paused; `None` unless paused.
    #[serde(default)]
    pub paused_seconds: Option<i64>,
    /// A paused draft never started.
    #[serde(default)]
    pub never_started: bool,
    /// The repository the factory works in. Empty from an older app.
    #[serde(default)]
    pub repository_id: String,
    #[serde(default)]
    pub delivery_mode: crate::model::DeliveryMode,
    #[serde(default)]
    pub integration_branch: Option<String>,
    #[serde(default)]
    pub pr_number: Option<i64>,
    #[serde(default)]
    pub pr_url: Option<String>,
}

/// The all-factories table and its inbox line: every row, and what waits
/// on the owner across them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct FactoriesPortfolio {
    pub rows: Vec<FactoryOverviewRow>,
    #[serde(default)]
    pub needs_you_total: usize,
    /// The longest any item has waited, across every factory.
    #[serde(default)]
    pub needs_you_oldest_seconds: Option<i64>,
}

/// One row per active or paused factory, oldest first. `since` bounds the
/// `today` figures; the caller passes its local midnight so "today" is the
/// owner's day, not UTC's. A turn whose time does not parse is left out of
/// `today`. Stalls are judged with the settings' threshold and no
/// live-session facts; see [`factories_overview_with`].
pub fn factories_overview(db: &Database, since: DateTime<Utc>) -> Result<Vec<FactoryOverviewRow>> {
    factories_overview_with(db, since, Utc::now(), &StallInputs::from_settings(db)?)
}

/// [`factories_overview`] at `now`, with stalls judged by `inputs`. Each
/// row's health and counts come from the factory's overview
/// ([`super::overview::factory_overview_with`]), so the table and the
/// Overview tab agree.
pub fn factories_overview_with(
    db: &Database,
    since: DateTime<Utc>,
    now: DateTime<Utc>,
    inputs: &StallInputs,
) -> Result<Vec<FactoryOverviewRow>> {
    let mut rows = Vec::new();
    for factory in db.list_factories()? {
        if !matches!(
            factory.status,
            FactoryStatus::Active | FactoryStatus::Paused
        ) {
            continue;
        }
        let facts = super::overview::load(db, &factory.id, now, inputs)?;
        let overview = super::overview::build(&facts, since, now);
        let awaiting_approval = pending_approvals(db, &factory.id, &facts.tasks)?.len() as i64;
        let mut today = UsageTotals::default();
        for AttributedTurn { turn, .. } in attributed_turns(db, &factory, &facts.runs)? {
            if parse_time(&turn.created_at).is_some_and(|t| t >= since) {
                today.add(&turn);
            }
        }
        rows.push(FactoryOverviewRow {
            running_agents: facts
                .runs
                .iter()
                .filter(|r| matches!(r.status, RunStatus::Running | RunStatus::NeedsAttention))
                .count() as i64,
            awaiting_approval,
            open_owner_actions: facts.open.len() as i64,
            today,
            needs_you: overview.needs_you.len(),
            needs_you_oldest_seconds: overview.needs_you.iter().map(|n| n.waiting_seconds).max(),
            workers_busy: overview.workers_busy,
            lanes_busy: overview.lanes_busy,
            max_workers: overview.max_workers,
            capacity_left: overview.capacity_left,
            done: overview.done,
            total: overview.total,
            spent_usd: overview.spend.spent_usd,
            budget_usd: overview.spend.budget_usd,
            done_per_day: overview.pace.done_per_day,
            paused_seconds: overview.paused_seconds,
            never_started: overview.never_started,
            health: Some(overview.health),
            factory_id: factory.id,
            name: factory.name,
            status: factory.status,
            lead_workspace_id: factory.lead_workspace_id,
            repository_id: factory.repository_id,
            delivery_mode: factory.delivery_mode,
            integration_branch: factory.integration_branch,
            pr_number: factory.pr_number,
            pr_url: factory.pr_url,
        });
    }
    Ok(rows)
}

/// [`factories_overview_with`] and the inbox line across its rows.
pub fn factories_portfolio_with(
    db: &Database,
    since: DateTime<Utc>,
    now: DateTime<Utc>,
    inputs: &StallInputs,
) -> Result<FactoriesPortfolio> {
    let rows = factories_overview_with(db, since, now, inputs)?;
    Ok(FactoriesPortfolio {
        needs_you_total: rows.iter().map(|r| r.needs_you).sum(),
        needs_you_oldest_seconds: rows.iter().filter_map(|r| r.needs_you_oldest_seconds).max(),
        rows,
    })
}

#[cfg(test)]
mod tests;
