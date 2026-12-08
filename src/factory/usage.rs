//! What a factory has spent: `turn_usage` over the sessions of its runs
//! and its lead session, grouped by role and by task.
//!
//! Scope matches the spawn gate's budget (`spent_usd` here equals
//! `runs::can_spawn(..).spent_usd`): every turn of those sessions recorded
//! at or after the factory's creation, each turn once however many runs
//! share its session. A turn whose time does not parse is counted.

use std::collections::{BTreeMap, HashMap};

use serde::{Deserialize, Serialize};

use crate::db::Database;
use crate::model::{CostSource, Factory, FactoryRun, RoleKind, TurnUsage};

use super::state::get_factory;
use super::{Result, parse_time};

/// One (role kind, model, harness) group.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RoleUsage {
    pub role_kind: RoleKind,
    /// `turn_usage.model`; `None` when the turns recorded none.
    pub model: Option<String>,
    pub harness: Option<String>,
    pub turns: i64,
    /// Sum of known costs (reported and estimated). Unpriced turns add 0.
    pub cost: f64,
    /// The part of `cost` whose `cost_source` is `estimated`.
    pub estimated_cost: f64,
    /// Input plus output tokens.
    pub tokens: i64,
}

/// One task's runs and what their turns cost.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskUsage {
    pub task_id: String,
    pub cost: f64,
    /// The part of `cost` whose `cost_source` is `estimated`.
    #[serde(default)]
    pub estimated_cost: f64,
    /// Input plus output tokens.
    pub tokens: i64,
    /// Runs of any kind on the task, settled or not.
    pub runs: i64,
    /// `fix` runs on the task.
    pub fix_rounds: i64,
}

/// A factory's spend and token use.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FactoryUsage {
    /// Sum of known costs, reported and estimated. Unpriced turns add 0.
    pub spent_usd: f64,
    /// The part of `spent_usd` whose `cost_source` is `estimated`.
    pub estimated_usd: f64,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cache_read_tokens: i64,
    /// Highest cost first.
    pub by_role: Vec<RoleUsage>,
    /// Every task with at least one run, highest cost first.
    pub by_task: Vec<TaskUsage>,
}

/// The run a turn belongs to: of the runs on its session, the newest one
/// that started (or was created) at or before the turn, else the oldest.
/// `runs` is oldest first.
fn owner<'a>(runs: &[&'a FactoryRun], at: &str) -> Option<&'a FactoryRun> {
    let at = parse_time(at);
    let started = |r: &FactoryRun| parse_time(r.started_at.as_deref().unwrap_or(&r.created_at));
    runs.iter()
        .rev()
        .find(|r| match (started(r), at) {
            (Some(s), Some(t)) => s <= t,
            _ => false,
        })
        .or_else(|| runs.first())
        .copied()
}

/// One turn in a factory's scope and the run it belongs to; `run` is
/// `None` for a lead-session turn with no run.
pub(super) struct AttributedTurn<'a> {
    pub turn: TurnUsage,
    pub run: Option<&'a FactoryRun>,
}

/// Every turn in `factory`'s spend scope (see the module docs), oldest
/// first, each once, with its owning run from `runs` (the factory's runs,
/// oldest first). [`factory_usage`], the insights and the overview all
/// attribute turns through this one walk.
pub(super) fn attributed_turns<'a>(
    db: &Database,
    factory: &Factory,
    runs: &'a [FactoryRun],
) -> Result<Vec<AttributedTurn<'a>>> {
    let mut by_session: HashMap<&str, Vec<&FactoryRun>> = HashMap::new();
    for run in runs {
        if let Some(s) = run.chat_session_id.as_deref() {
            by_session.entry(s).or_default().push(run);
        }
    }
    let mut sessions: Vec<String> = by_session.keys().map(|s| s.to_string()).collect();
    if let Some(lead) = &factory.lead_session_id
        && !by_session.contains_key(lead.as_str())
    {
        sessions.push(lead.clone());
    }

    let created = parse_time(&factory.created_at);
    Ok(db
        .list_turn_usage_for_sessions(&sessions)?
        .into_iter()
        .filter(|turn| {
            !matches!(
                (created, parse_time(&turn.created_at)),
                (Some(c), Some(t)) if t < c
            )
        })
        .map(|turn| {
            let run = by_session
                .get(turn.chat_session_id.as_str())
                .and_then(|rs| owner(rs, &turn.created_at));
            AttributedTurn { turn, run }
        })
        .collect())
}

/// Each run's known cost and the factory's whole spend, from one
/// [`attributed_turns`] walk. A turn with no `cost_usd` adds nothing, so a
/// run whose turns are all unpriced is absent from the map.
pub(super) fn run_costs(
    db: &Database,
    factory: &Factory,
    runs: &[FactoryRun],
) -> Result<(HashMap<String, f64>, f64)> {
    let mut by_run: HashMap<String, f64> = HashMap::new();
    let mut spent = 0.0;
    for AttributedTurn { turn, run } in attributed_turns(db, factory, runs)? {
        let Some(cost) = turn.cost_usd else {
            continue;
        };
        spent += cost;
        if let Some(run) = run {
            *by_run.entry(run.id.clone()).or_default() += cost;
        }
    }
    Ok((by_run, spent))
}

/// Spend and tokens of `factory_id`, by role and by task.
pub fn factory_usage(db: &Database, factory_id: &str) -> Result<FactoryUsage> {
    let factory = get_factory(db, factory_id)?;
    let runs = db.list_factory_runs(factory_id)?;
    let turns = attributed_turns(db, &factory, &runs)?;

    let mut usage = FactoryUsage::default();
    let mut roles: HashMap<(RoleKind, Option<String>, Option<String>), RoleUsage> = HashMap::new();
    let mut tasks: BTreeMap<String, TaskUsage> = BTreeMap::new();
    for run in &runs {
        if let Some(task_id) = &run.task_id {
            let t = tasks.entry(task_id.clone()).or_insert_with(|| TaskUsage {
                task_id: task_id.clone(),
                cost: 0.0,
                estimated_cost: 0.0,
                tokens: 0,
                runs: 0,
                fix_rounds: 0,
            });
            t.runs += 1;
            if run.role_kind == RoleKind::Fix {
                t.fix_rounds += 1;
            }
        }
    }

    for AttributedTurn { turn, run } in turns {
        let cost = turn.cost_usd.unwrap_or(0.0);
        let estimated = if turn.cost_source == Some(CostSource::Estimated) {
            cost
        } else {
            0.0
        };
        let (input, output) = (
            turn.input_tokens.unwrap_or(0),
            turn.output_tokens.unwrap_or(0),
        );
        let tokens = input + output;
        usage.spent_usd += cost;
        usage.estimated_usd += estimated;
        usage.input_tokens += input;
        usage.output_tokens += output;
        usage.cache_read_tokens += turn.cache_read_tokens.unwrap_or(0);

        // Only the lead session has turns and no run.
        let kind = run.map_or(RoleKind::Lead, |r| r.role_kind);
        let role = roles
            .entry((kind, turn.model.clone(), turn.harness.clone()))
            .or_insert_with(|| RoleUsage {
                role_kind: kind,
                model: turn.model.clone(),
                harness: turn.harness.clone(),
                turns: 0,
                cost: 0.0,
                estimated_cost: 0.0,
                tokens: 0,
            });
        role.turns += 1;
        role.cost += cost;
        role.estimated_cost += estimated;
        role.tokens += tokens;

        if let Some(t) = run
            .and_then(|r| r.task_id.as_ref())
            .and_then(|id| tasks.get_mut(id))
        {
            t.cost += cost;
            t.estimated_cost += estimated;
            t.tokens += tokens;
        }
    }

    usage.by_role = roles.into_values().collect();
    usage.by_role.sort_by(|a, b| {
        b.cost
            .total_cmp(&a.cost)
            .then(b.tokens.cmp(&a.tokens))
            .then(a.role_kind.as_str().cmp(b.role_kind.as_str()))
            .then(a.model.cmp(&b.model))
            .then(a.harness.cmp(&b.harness))
    });
    usage.by_task = tasks.into_values().collect();
    usage.by_task.sort_by(|a, b| {
        b.cost
            .total_cmp(&a.cost)
            .then(b.tokens.cmp(&a.tokens))
            .then(a.task_id.cmp(&b.task_id))
    });
    Ok(usage)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::factory::runs::{can_spawn, mark_running};
    use crate::factory::test_support::*;
    use crate::model::Factory;

    fn turn(
        id: &str,
        session: &str,
        cost: Option<f64>,
        source: Option<CostSource>,
        model: &str,
        tokens: (i64, i64),
    ) -> crate::model::TurnUsage {
        crate::model::TurnUsage {
            cost_source: source,
            model: Some(model.into()),
            harness: Some("claude_code".into()),
            input_tokens: Some(tokens.0),
            output_tokens: Some(tokens.1),
            cache_read_tokens: Some(1),
            ..usage(id, session, cost)
        }
    }

    fn with_lead_session(db: &Database, f: &Factory, session: &str) -> Factory {
        db.conn()
            .execute(
                "UPDATE factories SET lead_session_id = ?2 WHERE id = ?1",
                [f.id.as_str(), session],
            )
            .unwrap();
        db.get_factory(&f.id).unwrap().unwrap()
    }

    #[test]
    fn usage_covers_the_lead_and_each_run_once_by_role_and_task() {
        let (db, f) = db_with_factory();
        let f = with_lead_session(&db, &f, "lead-s");
        let a = add_task(&db, &f, "a");
        let b = add_task(&db, &f, "b");
        let impl_a = plan_ok(&db, &f, Some(&a), RoleKind::Implement);
        mark_running(&db, &impl_a.id, "w1", "s-a").unwrap();
        let impl_b = plan_ok(&db, &f, Some(&b), RoleKind::Implement);
        mark_running(&db, &impl_b.id, "w2", "s-b").unwrap();

        // Lead: reported. Run a: estimated. Run b: one reported, one unpriced.
        let rows = [
            turn(
                "m1",
                "lead-s",
                Some(1.0),
                Some(CostSource::Reported),
                "opus",
                (10, 5),
            ),
            turn(
                "m2",
                "s-a",
                Some(0.5),
                Some(CostSource::Estimated),
                "gpt",
                (20, 2),
            ),
            turn(
                "m3",
                "s-b",
                Some(0.25),
                Some(CostSource::Reported),
                "opus",
                (4, 4),
            ),
            turn("m4", "s-b", None, None, "opus", (3, 3)),
            // A turn from before the factory existed never counts.
            crate::model::TurnUsage {
                created_at: "2000-01-01T00:00:00Z".into(),
                ..turn(
                    "m0",
                    "lead-s",
                    Some(100.0),
                    Some(CostSource::Reported),
                    "opus",
                    (50, 50),
                )
            },
            // Another session's turn never counts.
            turn(
                "m5",
                "elsewhere",
                Some(9.0),
                Some(CostSource::Reported),
                "opus",
                (1, 1),
            ),
        ];
        for r in &rows {
            db.upsert_turn_usage(r).unwrap();
        }

        let u = factory_usage(&db, &f.id).unwrap();
        assert_eq!(u.spent_usd, 1.75);
        assert_eq!(u.estimated_usd, 0.5);
        assert_eq!((u.input_tokens, u.output_tokens), (37, 14));
        assert_eq!(u.cache_read_tokens, 4);
        // Same scope as the budget gate.
        assert_eq!(u.spent_usd, can_spawn(&db, &f.id).unwrap().spent_usd);

        let role = |kind: RoleKind, model: &str| {
            u.by_role
                .iter()
                .find(|r| r.role_kind == kind && r.model.as_deref() == Some(model))
                .unwrap()
                .clone()
        };
        let lead = role(RoleKind::Lead, "opus");
        assert_eq!((lead.turns, lead.cost, lead.tokens), (1, 1.0, 15));
        let est = role(RoleKind::Implement, "gpt");
        assert_eq!((est.cost, est.estimated_cost), (0.5, 0.5));
        let mixed = role(RoleKind::Implement, "opus");
        // The NULL-cost turn counts as a turn and its tokens, not its cost.
        assert_eq!(
            (mixed.turns, mixed.cost, mixed.estimated_cost, mixed.tokens),
            (2, 0.25, 0.0, 14)
        );
        assert_eq!(u.by_role.len(), 3);
        assert_eq!(u.by_role[0].role_kind, RoleKind::Lead, "highest cost first");

        let task = |id: &str| u.by_task.iter().find(|t| t.task_id == id).unwrap().clone();
        assert_eq!((task(&a.id).cost, task(&a.id).tokens), (0.5, 22));
        assert_eq!(
            task(&a.id).estimated_cost,
            0.5,
            "run a's turn was estimated"
        );
        assert_eq!(
            task(&b.id).estimated_cost,
            0.0,
            "run b's were reported or unpriced"
        );
        assert_eq!((task(&b.id).cost, task(&b.id).tokens), (0.25, 14));
    }

    #[test]
    fn fix_rounds_count_fix_runs_and_a_shared_session_is_counted_once() {
        let (db, f) = db_with_factory();
        let t = add_task(&db, &f, "t");
        let implement = plan_ok(&db, &f, Some(&t), RoleKind::Implement);
        mark_running(&db, &implement.id, "w1", "s").unwrap();
        db.upsert_turn_usage(&turn(
            "m1",
            "s",
            Some(1.0),
            Some(CostSource::Reported),
            "m",
            (1, 1),
        ))
        .unwrap();
        crate::factory::runs::settle_run(
            &db,
            &implement.id,
            crate::factory::runs::RunOutcome::Stopped { reason: None },
        )
        .unwrap();
        // Two fix rounds resume the same session.
        for (i, msg) in ["m2", "m3"].into_iter().enumerate() {
            let fix = plan_ok(&db, &f, Some(&t), RoleKind::Fix);
            mark_running(&db, &fix.id, "w1", "s").unwrap();
            db.upsert_turn_usage(&turn(
                msg,
                "s",
                Some(2.0),
                Some(CostSource::Reported),
                "m",
                (1, 1),
            ))
            .unwrap();
            if i == 0 {
                crate::factory::runs::settle_run(
                    &db,
                    &fix.id,
                    crate::factory::runs::RunOutcome::Stopped { reason: None },
                )
                .unwrap();
            }
        }
        let u = factory_usage(&db, &f.id).unwrap();
        assert_eq!(u.spent_usd, 5.0, "three turns, each once");
        assert_eq!(u.spent_usd, can_spawn(&db, &f.id).unwrap().spent_usd);
        let task = &u.by_task[0];
        assert_eq!((task.runs, task.fix_rounds, task.cost), (3, 2, 5.0));
        let turns: i64 = u.by_role.iter().map(|r| r.turns).sum();
        assert_eq!(turns, 3);
    }

    #[test]
    fn a_factory_with_no_turns_has_zero_usage_and_lists_tasks_with_runs() {
        let (db, f) = db_with_factory();
        let t = add_task(&db, &f, "t");
        add_task(&db, &f, "never run");
        plan_ok(&db, &f, Some(&t), RoleKind::Implement);
        let u = factory_usage(&db, &f.id).unwrap();
        assert_eq!(u.spent_usd, 0.0);
        assert!(u.by_role.is_empty());
        assert_eq!(u.by_task.len(), 1);
        assert_eq!(u.by_task[0].runs, 1);
        assert!(matches!(
            factory_usage(&db, "missing"),
            Err(crate::factory::FactoryError::NotFound { .. })
        ));
    }
}
