//! What the factory view's Tracks and Dashboard tabs and the app
//! dashboard's factories tile read, on top of the board snapshot and
//! [`super::usage`]:
//!
//! - [`factory_insights`]: spend per run (for a Tracks segment), spend per
//!   hour (the dashboard's spend-over-time chart) and the timeline events
//!   (stage changes, attention spans, owner actions).
//! - [`factories_overview`]: one row per active or paused factory.
//!
//! Spend uses the same turn scope and run attribution as
//! [`super::usage::factory_usage`], so per-run figures plus the lead's add
//! up to `spent_usd`. Usage is keyed by chat session with no foreign key
//! (D10), so turns of a deleted worker workspace still count.

use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, Timelike, Utc};
use serde::{Deserialize, Serialize};

use crate::db::Database;
use crate::model::{
    CostSource, FactoryEvent, FactoryEventKind, FactoryStatus, RunStatus, TaskStage, TurnUsage,
};

use super::orchestration::{RUN_ATTENTION_CLEARED, RUN_NEEDS_ATTENTION};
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
}

/// One row per active or paused factory, oldest first. `since` bounds the
/// `today` figures; the caller passes its local midnight so "today" is the
/// owner's day, not UTC's. A turn whose time does not parse is left out of
/// `today`.
pub fn factories_overview(db: &Database, since: DateTime<Utc>) -> Result<Vec<FactoryOverviewRow>> {
    let mut rows = Vec::new();
    for factory in db.list_factories()? {
        if !matches!(
            factory.status,
            FactoryStatus::Active | FactoryStatus::Paused
        ) {
            continue;
        }
        let runs = db.list_factory_runs(&factory.id)?;
        let tasks = db.list_factory_tasks(&factory.id)?;
        let open = db.list_open_factory_owner_actions(&factory.id)?;
        let awaiting_approval = pending_approvals(db, &factory.id, &tasks)?.len() as i64;
        let mut today = UsageTotals::default();
        for AttributedTurn { turn, .. } in attributed_turns(db, &factory, &runs)? {
            if parse_time(&turn.created_at).is_some_and(|t| t >= since) {
                today.add(&turn);
            }
        }
        rows.push(FactoryOverviewRow {
            running_agents: runs
                .iter()
                .filter(|r| matches!(r.status, RunStatus::Running | RunStatus::NeedsAttention))
                .count() as i64,
            awaiting_approval,
            open_owner_actions: open.len() as i64,
            today,
            factory_id: factory.id,
            name: factory.name,
            status: factory.status,
            lead_workspace_id: factory.lead_workspace_id,
        });
    }
    Ok(rows)
}

#[cfg(test)]
mod tests;
