//! Guarded and all-or-none factory operations. Each method is one IMMEDIATE
//! transaction (or one conditional statement), so a concurrent writer can
//! neither interleave with it nor have its own write overwritten by it.
//!
//! Unlike the raw `update_*` methods in `factory.rs`, which overwrite every
//! mutable column from a caller-held struct, these write only the columns
//! they own and check the state they expect first. Validation and policy
//! (which moves are legal, which leases a role needs, what a report must look
//! like) live in `crate::factory`; this file only makes the writes atomic.
//! Methods are crate-private: callers outside the crate use the service
//! layer.

use rusqlite::{Connection, OptionalExtension, params};

use super::starter_ops::record_starter_in;
use super::{
    EVENT_COLUMNS, FACTORY_COLUMNS, RUN_COLUMNS, TASK_COLUMNS, collect_known, insert_event_in, now,
    read_event, read_factory, read_run, read_task, to_json,
};
use crate::db::{Database, retry_on_busy};
use crate::factory::approval::{ROUND_NOTE_KEYS, TaskApproval, approval_from_events};
use crate::factory::decided_by::{DecidedBy, with_author};
use crate::factory::outcome::{
    AgentFinish, AttachOutcome, CreateFactoryOutcome, FactoryStatusOutcome, OwnerActionOutcome,
    PlanRunOutcome, RunPlan, RunTransitionOutcome, SettingsOutcome, StageMoveOutcome,
    StartRunOutcome, WorkspaceProblem,
};
use crate::factory::starter::Starter;
use crate::factory::state::FactorySettingsPatch;
use crate::factory::{FactoryError, parse_time, review_evidence};
use crate::model::{
    Factory, FactoryEvent, FactoryEventKind, FactoryMembership, FactoryRun, FactoryStatus,
    FactoryTask, LeaseConflict, LeaseKind, MembershipRole, RunStatus, SpawnBlock, SpawnDecision,
    TaskStage,
};

/// Run statuses that still occupy a slot (and may hold leases), as SQL.
const ACTIVE_SQL: &str = "('queued', 'running', 'needs_attention')";

/// A JSON array of the statuses' strings, for `IN (SELECT value FROM json_each(?))`.
fn status_list<T: Copy>(statuses: &[T], as_str: fn(&T) -> &'static str) -> String {
    serde_json::Value::from(statuses.iter().map(as_str).collect::<Vec<_>>()).to_string()
}

fn run_statuses(statuses: &[RunStatus]) -> String {
    status_list(statuses, RunStatus::as_str)
}

/// Who holds `(kind, resource)`, if anyone.
fn lease_holder(
    conn: &Connection,
    kind: LeaseKind,
    resource: &str,
) -> rusqlite::Result<Option<String>> {
    conn.query_row(
        "SELECT run_id FROM factory_leases WHERE kind = ?1 AND resource = ?2",
        params![kind.as_str(), resource],
        |r| r.get(0),
    )
    .optional()
}

fn insert_lease(
    conn: &Connection,
    kind: LeaseKind,
    resource: &str,
    factory_id: &str,
    run_id: &str,
) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO factory_leases (kind, resource, factory_id, run_id, acquired_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![kind.as_str(), resource, factory_id, run_id, now()],
    )?;
    Ok(())
}

pub(super) fn get_factory_in(conn: &Connection, id: &str) -> rusqlite::Result<Option<Factory>> {
    conn.query_row(
        &format!("SELECT {FACTORY_COLUMNS} FROM factories WHERE id = ?1"),
        [id],
        read_factory,
    )
    .optional()
}

/// Set a factory's status and write its `factory_status_changed` note.
pub(super) fn change_status_in(
    conn: &Connection,
    factory_id: &str,
    from: FactoryStatus,
    to: FactoryStatus,
) -> rusqlite::Result<Factory> {
    let changed = conn.query_row(
        &format!(
            "UPDATE factories SET status = ?2, updated_at = ?3
             WHERE id = ?1 RETURNING {FACTORY_COLUMNS}"
        ),
        params![factory_id, to.as_str(), now()],
        read_factory,
    )?;
    insert_event_in(
        conn,
        factory_id,
        None,
        None,
        FactoryEventKind::Note,
        &format!("Factory {}", to.as_str()),
        Some(&serde_json::json!({
            "event": "factory_status_changed",
            "from": from.as_str(),
            "to": to.as_str(),
        })),
    )?;
    Ok(changed)
}

pub(super) fn get_task_in(conn: &Connection, id: &str) -> rusqlite::Result<Option<FactoryTask>> {
    conn.query_row(
        &format!("SELECT {TASK_COLUMNS} FROM factory_tasks WHERE id = ?1"),
        [id],
        read_task,
    )
    .optional()
}

fn get_run_in(conn: &Connection, id: &str) -> rusqlite::Result<Option<FactoryRun>> {
    conn.query_row(
        &format!("SELECT {RUN_COLUMNS} FROM factory_runs WHERE id = ?1"),
        [id],
        read_run,
    )
    .optional()
}

/// The oldest unsettled run on a task, if any.
pub(super) fn active_run_on_task(
    conn: &Connection,
    task_id: &str,
) -> rusqlite::Result<Option<String>> {
    conn.query_row(
        &format!(
            "SELECT id FROM factory_runs WHERE task_id = ?1 AND status IN {ACTIVE_SQL}
             ORDER BY created_at, rowid LIMIT 1"
        ),
        [task_id],
        |r| r.get(0),
    )
    .optional()
}

/// Dependencies of `task` not `done` (missing ones count as unmet).
fn unmet_dependencies(conn: &Connection, task: &FactoryTask) -> rusqlite::Result<Vec<String>> {
    let mut unmet = Vec::new();
    for dep in &task.depends_on {
        let stage: Option<String> = conn
            .query_row(
                "SELECT stage FROM factory_tasks WHERE id = ?1 AND factory_id = ?2",
                params![dep, task.factory_id],
                |r| r.get(0),
            )
            .optional()?;
        if stage.as_deref() != Some(TaskStage::Done.as_str()) {
            unmet.push(dep.clone());
        }
    }
    Ok(unmet)
}

pub(super) fn move_stage_in(
    conn: &Connection,
    task_id: &str,
    from: TaskStage,
    to: TaskStage,
    run_id: Option<&str>,
    reason: Option<&str>,
) -> rusqlite::Result<Option<FactoryTask>> {
    let Some(moved) = conn
        .query_row(
            &format!(
                "UPDATE factory_tasks SET stage = ?3, updated_at = ?4
                 WHERE id = ?1 AND stage = ?2 RETURNING {TASK_COLUMNS}"
            ),
            params![task_id, from.as_str(), to.as_str(), now()],
            read_task,
        )
        .optional()?
    else {
        return Ok(None);
    };
    insert_event_in(
        conn,
        &moved.factory_id,
        Some(task_id),
        run_id,
        FactoryEventKind::StageChanged,
        reason.unwrap_or(""),
        Some(&serde_json::json!({ "from": from.as_str(), "to": to.as_str() })),
    )?;
    if from == TaskStage::AwaitingApproval && to != TaskStage::AwaitingApproval {
        super::insights_ops::close_round_on_leave_in(conn, &moved.factory_id, task_id)?;
    }
    Ok(Some(moved))
}

/// Why `workspace_id` cannot be attached to `task` (no workspace yet), or
/// `None` if it can.
fn attach_problem(
    conn: &Connection,
    task: &FactoryTask,
    workspace_id: &str,
) -> rusqlite::Result<Option<WorkspaceProblem>> {
    if let Some(current) = task.workspace_id.as_deref().filter(|w| *w != workspace_id) {
        return Ok(Some(WorkspaceProblem::TaskHas {
            workspace_id: current.to_string(),
        }));
    }
    let repo: Option<String> = conn
        .query_row(
            "SELECT repository_id FROM workspaces WHERE id = ?1",
            [workspace_id],
            |r| r.get(0),
        )
        .optional()?;
    let Some(repo) = repo else {
        return Ok(Some(WorkspaceProblem::Missing));
    };
    let factory_repo: String = conn.query_row(
        "SELECT repository_id FROM factories WHERE id = ?1",
        [&task.factory_id],
        |r| r.get(0),
    )?;
    if repo != factory_repo {
        return Ok(Some(WorkspaceProblem::WrongRepository {
            factory_repository_id: factory_repo,
            actual: repo,
        }));
    }
    if let Some(factory_id) = conn
        .query_row(
            "SELECT id FROM factories WHERE lead_workspace_id = ?1",
            [workspace_id],
            |r| r.get(0),
        )
        .optional()?
    {
        return Ok(Some(WorkspaceProblem::IsLead { factory_id }));
    }
    if let Some((factory_id, task_id)) = conn
        .query_row(
            "SELECT factory_id, id FROM factory_tasks WHERE workspace_id = ?1 AND id <> ?2
             LIMIT 1",
            params![workspace_id, task.id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
    {
        return Ok(Some(WorkspaceProblem::IsWorker {
            factory_id,
            task_id,
        }));
    }
    Ok(None)
}

fn set_task_workspace_in(
    conn: &Connection,
    task_id: &str,
    workspace_id: &str,
) -> rusqlite::Result<FactoryTask> {
    conn.query_row(
        &format!(
            "UPDATE factory_tasks SET workspace_id = ?2, updated_at = ?3
             WHERE id = ?1 RETURNING {TASK_COLUMNS}"
        ),
        params![task_id, workspace_id, now()],
        read_task,
    )
}

/// Pure gate arithmetic. `count_capacity` is false for runs that do not
/// take a worker slot.
fn decide(
    factory: &Factory,
    active_workers: i64,
    spent_usd: f64,
    count_capacity: bool,
) -> SpawnDecision {
    let capacity_left = (factory.max_workers - active_workers).max(0);
    let blocked_by = if factory.status != FactoryStatus::Active {
        Some(SpawnBlock::NotActive)
    } else if count_capacity && capacity_left == 0 {
        Some(SpawnBlock::AtCapacity)
    } else if factory.budget_usd.is_some_and(|b| spent_usd >= b) {
        Some(SpawnBlock::OverBudget)
    } else {
        None
    };
    SpawnDecision {
        allowed: blocked_by.is_none(),
        blocked_by,
        status: factory.status,
        active_workers,
        max_workers: factory.max_workers,
        capacity_left,
        spent_usd,
        budget_usd: factory.budget_usd,
    }
}

/// Spend: `turn_usage` over the factory's run sessions and its lead
/// session, each session once (`IN`, so a resumed session is not
/// double-counted), only turns at or after the factory's creation. NULL
/// costs count as zero. Times are parsed, not string-compared; a turn
/// whose time does not parse is counted (fail closed).
fn spent_in(conn: &Connection, factory: &Factory) -> rusqlite::Result<f64> {
    let created = parse_time(&factory.created_at);
    let mut stmt = conn.prepare(
        "SELECT cost_usd, created_at FROM turn_usage
         WHERE cost_usd IS NOT NULL AND chat_session_id IN (
            SELECT chat_session_id FROM factory_runs
            WHERE factory_id = ?1 AND chat_session_id IS NOT NULL
            UNION SELECT lead_session_id FROM factories
            WHERE id = ?1 AND lead_session_id IS NOT NULL)",
    )?;
    let rows = stmt.query_map([&factory.id], |r| {
        Ok((r.get::<_, f64>(0)?, r.get::<_, String>(1)?))
    })?;
    let mut spent = 0.0;
    for row in rows {
        let (cost, at) = row?;
        let before = match (created, parse_time(&at)) {
            (Some(c), Some(t)) => t < c,
            _ => false,
        };
        if !before {
            spent += cost;
        }
    }
    Ok(spent)
}

pub(super) fn spawn_decision_in(
    conn: &Connection,
    factory: &Factory,
    count_capacity: bool,
) -> rusqlite::Result<SpawnDecision> {
    let active: i64 = conn.query_row(
        &format!(
            "SELECT COUNT(*) FROM factory_runs
             WHERE factory_id = ?1 AND role_kind IN ('implement', 'fix')
               AND status IN {ACTIVE_SQL}"
        ),
        [&factory.id],
        |r| r.get(0),
    )?;
    let spent = spent_in(conn, factory)?;
    Ok(decide(factory, active, spent, count_capacity))
}

/// [`Database::add_owner_action_once`] on a connection already inside a
/// write transaction.
pub(super) fn add_owner_action_once_in(
    conn: &Connection,
    factory_id: &str,
    event_key: &str,
    body: &str,
) -> rusqlite::Result<Option<FactoryEvent>> {
    let open: i64 = conn.query_row(
        "SELECT COUNT(*) FROM factory_events a
         WHERE a.factory_id = ?1 AND a.kind = 'owner_action'
           AND json_extract(a.data_json, '$.event') = ?2
           AND NOT EXISTS (
             SELECT 1 FROM factory_events d
             WHERE d.factory_id = a.factory_id AND d.kind = 'owner_action_done'
               AND json_extract(d.data_json, '$.action_id') = a.id)",
        params![factory_id, event_key],
        |r| r.get(0),
    )?;
    if open > 0 {
        return Ok(None);
    }
    insert_event_in(
        conn,
        factory_id,
        None,
        None,
        FactoryEventKind::OwnerAction,
        body,
        Some(&serde_json::json!({ "event": event_key })),
    )
    .map(Some)
}

impl Database {
    // ----- factories -----

    /// Insert a factory after checking, in the same transaction, that its
    /// lead workspace exists, belongs to `f.repository_id`, and is neither a
    /// factory lead nor attached to a factory task. Writes a `note` event
    /// with `data.event = "factory_created"`.
    pub(crate) fn create_factory_checked(
        &self,
        f: &Factory,
    ) -> rusqlite::Result<CreateFactoryOutcome> {
        retry_on_busy(|| {
            let tx = self.conn.unchecked_transaction()?;
            let out = self.insert_factory_checked_in(&tx, f)?;
            if matches!(out, CreateFactoryOutcome::Created(_)) {
                tx.commit()?;
            }
            Ok(out)
        })
    }

    /// The checks and writes of [`Self::create_factory_checked`] inside the
    /// caller's transaction, which commits only on `Created`.
    fn insert_factory_checked_in(
        &self,
        tx: &Connection,
        f: &Factory,
    ) -> rusqlite::Result<CreateFactoryOutcome> {
        let repo: Option<String> = tx
            .query_row(
                "SELECT repository_id FROM workspaces WHERE id = ?1",
                [&f.lead_workspace_id],
                |r| r.get(0),
            )
            .optional()?;
        let Some(repo) = repo else {
            return Ok(CreateFactoryOutcome::WorkspaceMissing);
        };
        if repo != f.repository_id {
            return Ok(CreateFactoryOutcome::WrongRepository {
                workspace_repository_id: repo,
            });
        }
        if let Some(factory_id) = tx
            .query_row(
                "SELECT id FROM factories WHERE lead_workspace_id = ?1",
                [&f.lead_workspace_id],
                |r| r.get(0),
            )
            .optional()?
        {
            return Ok(CreateFactoryOutcome::AlreadyLead { factory_id });
        }
        if let Some((factory_id, task_id)) = tx
            .query_row(
                "SELECT factory_id, id FROM factory_tasks WHERE workspace_id = ?1 LIMIT 1",
                [&f.lead_workspace_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?
        {
            return Ok(CreateFactoryOutcome::AlreadyWorker {
                factory_id,
                task_id,
            });
        }
        let stored = self.insert_factory(f)?;
        insert_event_in(
            tx,
            &stored.id,
            None,
            None,
            FactoryEventKind::Note,
            &format!("Factory created: {}", stored.name),
            Some(&serde_json::json!({ "event": "factory_created" })),
        )?;
        Ok(CreateFactoryOutcome::Created(Box::new(stored)))
    }

    /// Create a factory, its initial tasks and its lead run (already
    /// `running` in the lead's session) in one transaction (D26), with the
    /// same lead-workspace checks as [`Self::create_factory_checked`] and a
    /// `run_spawned` event for the lead. Stores `starter`, who must have
    /// access now. Any refusal or error writes nothing, so no factory can
    /// exist without its lead run.
    pub(crate) fn create_factory_with_lead_checked(
        &self,
        f: &Factory,
        tasks: &[FactoryTask],
        lead: &FactoryRun,
        starter: &Starter,
    ) -> rusqlite::Result<CreateFactoryOutcome> {
        retry_on_busy(|| {
            let tx = self.conn.unchecked_transaction()?;
            let out = self.insert_factory_checked_in(&tx, f)?;
            if !matches!(out, CreateFactoryOutcome::Created(_)) {
                return Ok(out);
            }
            if !record_starter_in(&tx, &f.id, starter)? {
                return Ok(CreateFactoryOutcome::StarterWithoutAccess);
            }
            for task in tasks {
                self.insert_factory_task(task)?;
            }
            let run = self.insert_factory_run(lead)?;
            insert_event_in(
                &tx,
                &run.factory_id,
                None,
                Some(&run.id),
                FactoryEventKind::RunSpawned,
                &format!("{} run started", run.role),
                Some(&serde_json::json!({
                    "role": run.role,
                    "role_kind": run.role_kind.as_str(),
                    "workspace_id": run.workspace_id,
                    "chat_session_id": run.chat_session_id,
                })),
            )?;
            tx.commit()?;
            Ok(out)
        })
    }

    /// Delete a factory row (cascading to its tasks, runs, leases and
    /// events) when it has never had a non-lead run. Only for undoing a
    /// creation that failed before the factory was handed over. Returns
    /// whether a row was deleted.
    pub(crate) fn discard_new_factory(&self, factory_id: &str) -> rusqlite::Result<bool> {
        let n = self.conn.execute(
            "DELETE FROM factories WHERE id = ?1 AND NOT EXISTS (
                SELECT 1 FROM factory_runs WHERE factory_id = ?1 AND role_kind <> 'lead')",
            [factory_id],
        )?;
        Ok(n > 0)
    }

    /// Set a factory's status if it is currently one of `expected` (and,
    /// with `refuse_if_active_runs`, none of its runs is unsettled), writing
    /// a `note` event (`data.event = "factory_status_changed"`, `from`,
    /// `to`) in the same transaction. Touches only `status` and `updated_at`.
    pub(crate) fn set_factory_status_checked(
        &self,
        factory_id: &str,
        expected: &[FactoryStatus],
        to: FactoryStatus,
        refuse_if_active_runs: bool,
    ) -> rusqlite::Result<FactoryStatusOutcome> {
        retry_on_busy(|| {
            let tx = self.conn.unchecked_transaction()?;
            let Some(current) = get_factory_in(&tx, factory_id)? else {
                return Ok(FactoryStatusOutcome::NotFound);
            };
            if !expected.contains(&current.status) {
                return Ok(FactoryStatusOutcome::Unchanged(current));
            }
            if refuse_if_active_runs {
                let active: i64 = tx.query_row(
                    &format!(
                        "SELECT COUNT(*) FROM factory_runs
                         WHERE factory_id = ?1 AND status IN {ACTIVE_SQL}"
                    ),
                    [factory_id],
                    |r| r.get(0),
                )?;
                if active > 0 {
                    return Ok(FactoryStatusOutcome::ActiveRuns(active));
                }
            }
            let changed = change_status_in(&tx, factory_id, current.status, to)?;
            tx.commit()?;
            Ok(FactoryStatusOutcome::Changed(changed))
        })
    }

    /// End a factory together with its lead run, in one transaction: if
    /// its status is one of `expected` and no non-lead run is unsettled,
    /// settle every unsettled lead run as `lead_to` (releasing its leases,
    /// one `run_settled` event each, `data.reason = reason`), then set the
    /// status to `to` with its `factory_status_changed` note. Any refusal
    /// writes nothing, so the lead run stays as it was.
    pub(crate) fn end_factory_with_lead(
        &self,
        factory_id: &str,
        expected: &[FactoryStatus],
        to: FactoryStatus,
        lead_to: RunStatus,
        reason: &str,
    ) -> rusqlite::Result<FactoryStatusOutcome> {
        retry_on_busy(|| {
            let tx = self.conn.unchecked_transaction()?;
            let Some(current) = get_factory_in(&tx, factory_id)? else {
                return Ok(FactoryStatusOutcome::NotFound);
            };
            if !expected.contains(&current.status) {
                return Ok(FactoryStatusOutcome::Unchanged(current));
            }
            let others: i64 = tx.query_row(
                &format!(
                    "SELECT COUNT(*) FROM factory_runs
                     WHERE factory_id = ?1 AND role_kind <> 'lead' AND status IN {ACTIVE_SQL}"
                ),
                [factory_id],
                |r| r.get(0),
            )?;
            if others > 0 {
                return Ok(FactoryStatusOutcome::ActiveRuns(others));
            }
            let stamp = now();
            let leads: Vec<FactoryRun> = {
                let mut stmt = tx.prepare(&format!(
                    "UPDATE factory_runs SET status = ?2, finished_at = ?3
                     WHERE factory_id = ?1 AND role_kind = 'lead' AND status IN {ACTIVE_SQL}
                     RETURNING {RUN_COLUMNS}"
                ))?;
                stmt.query_map(params![factory_id, lead_to.as_str(), stamp], read_run)?
                    .collect::<rusqlite::Result<_>>()?
            };
            for run in &leads {
                tx.execute("DELETE FROM factory_leases WHERE run_id = ?1", [&run.id])?;
                insert_event_in(
                    &tx,
                    factory_id,
                    None,
                    Some(&run.id),
                    FactoryEventKind::RunSettled,
                    &format!("{} run {}", run.role, lead_to.as_str()),
                    Some(&serde_json::json!({
                        "role": run.role,
                        "role_kind": run.role_kind.as_str(),
                        "status": lead_to.as_str(),
                        "error": serde_json::Value::Null,
                        "reason": reason,
                    })),
                )?;
            }
            let changed = tx.query_row(
                &format!(
                    "UPDATE factories SET status = ?2, updated_at = ?3
                     WHERE id = ?1 RETURNING {FACTORY_COLUMNS}"
                ),
                params![factory_id, to.as_str(), stamp],
                read_factory,
            )?;
            insert_event_in(
                &tx,
                factory_id,
                None,
                None,
                FactoryEventKind::Note,
                &format!("Factory {}", to.as_str()),
                Some(&serde_json::json!({
                    "event": "factory_status_changed",
                    "from": current.status.as_str(),
                    "to": to.as_str(),
                })),
            )?;
            tx.commit()?;
            Ok(FactoryStatusOutcome::Changed(changed))
        })
    }

    /// Write the fields `patch` sets, and only those columns, plus a `note`
    /// event naming them (`data.event = "factory_settings_changed"`,
    /// `data.fields`), in one transaction. Refused on an archived factory.
    /// An empty patch writes nothing. The caller validates the values.
    ///
    /// A budget change that leaves spend under the new budget (or clears
    /// it) also closes the open owner actions tagged `budget_action.0`,
    /// completed with the reason `budget_action.1`, in the same
    /// transaction.
    pub(crate) fn update_factory_settings_checked(
        &self,
        factory_id: &str,
        patch: &FactorySettingsPatch,
        budget_action: (&str, &str),
    ) -> rusqlite::Result<SettingsOutcome> {
        let fields = patch.field_names();
        let recipe = patch.recipe.as_ref().map(to_json).transpose()?;
        let permissions = patch.permissions.as_ref().map(to_json).transpose()?;
        retry_on_busy(|| {
            let tx = self.conn.unchecked_transaction()?;
            let Some(current) = get_factory_in(&tx, factory_id)? else {
                return Ok(SettingsOutcome::NotFound);
            };
            if current.status == FactoryStatus::Archived {
                return Ok(SettingsOutcome::Archived);
            }
            if fields.is_empty() {
                return Ok(SettingsOutcome::Updated(Box::new(current)));
            }
            let stamp = now();
            let mut sets: Vec<&str> = Vec::new();
            let mut values: Vec<&dyn rusqlite::ToSql> = vec![&factory_id, &stamp];
            if let Some(name) = &patch.name {
                values.push(name);
                sets.push("name");
            }
            if let Some(goal) = &patch.goal {
                values.push(goal);
                sets.push("goal");
            }
            if let Some(n) = &patch.max_workers {
                values.push(n);
                sets.push("max_workers");
            }
            if let Some(b) = &patch.budget_usd {
                values.push(b);
                sets.push("budget_usd");
            }
            if let Some(p) = &permissions {
                values.push(p);
                sets.push("permissions_json");
            }
            if let Some(r) = &recipe {
                values.push(r);
                sets.push("recipe_json");
            }
            let assignments = sets
                .iter()
                .enumerate()
                .map(|(i, col)| format!("{col} = ?{}", i + 3))
                .collect::<Vec<_>>()
                .join(", ");
            let updated = tx.query_row(
                &format!(
                    "UPDATE factories SET {assignments}, updated_at = ?2
                     WHERE id = ?1 RETURNING {FACTORY_COLUMNS}"
                ),
                values.as_slice(),
                read_factory,
            )?;
            insert_event_in(
                &tx,
                factory_id,
                None,
                None,
                FactoryEventKind::Note,
                &format!("Factory settings changed: {}", fields.join(", ")),
                Some(&serde_json::json!({
                    "event": "factory_settings_changed",
                    "fields": fields,
                })),
            )?;
            if patch.budget_usd.is_some() {
                let spend = spawn_decision_in(&tx, &updated, true)?;
                if !spend.budget_usd.is_some_and(|b| spend.spent_usd >= b) {
                    super::budget_ops::close_owner_actions_in(
                        &tx,
                        factory_id,
                        budget_action.0,
                        budget_action.1,
                    )?;
                }
            }
            tx.commit()?;
            Ok(SettingsOutcome::Updated(Box::new(updated)))
        })
    }

    /// Link (or with both `None`, unlink) the factory's pull request, writing a
    /// `note` event (`data.event = "factory_pr_linked"`) in the same transaction.
    pub(crate) fn update_factory_pr(
        &self,
        factory_id: &str,
        pr_number: Option<i64>,
        pr_url: Option<&str>,
    ) -> rusqlite::Result<Option<Factory>> {
        retry_on_busy(|| {
            let tx = self.conn.unchecked_transaction()?;
            let Some(updated) = tx
                .query_row(
                    &format!(
                        "UPDATE factories SET pr_number = ?2, pr_url = ?3, updated_at = ?4
                         WHERE id = ?1 RETURNING {FACTORY_COLUMNS}"
                    ),
                    params![factory_id, pr_number, pr_url, now()],
                    read_factory,
                )
                .optional()?
            else {
                return Ok(None);
            };
            let body = match (pr_number, pr_url) {
                (Some(n), Some(u)) => format!("Factory PR linked: #{n} ({u})"),
                (Some(n), None) => format!("Factory PR linked: #{n}"),
                (None, Some(u)) => format!("Factory PR linked: {u}"),
                (None, None) => "Factory PR unlinked".to_string(),
            };
            insert_event_in(
                &tx,
                factory_id,
                None,
                None,
                FactoryEventKind::Note,
                &body,
                Some(&serde_json::json!({
                    "event": "factory_pr_linked",
                    "pr_number": pr_number,
                    "pr_url": pr_url,
                })),
            )?;
            tx.commit()?;
            Ok(Some(updated))
        })
    }

    // ----- tasks -----

    /// Move a task from `from` to `to` and write its `stage_changed` event
    /// (`data = {from, to}`) in one transaction. Nothing is written if the
    /// stored stage is no longer `from`; if `require_deps_done` and any
    /// dependency is not `done` (a missing one counts as unmet); or if
    /// `refuse_if_active_run` and a run on the task is unsettled.
    ///
    /// With `finish` (an agent's move to `done`, D32) it is also refused
    /// unless the owner approved the task's current round or, with
    /// `auto_approve_tasks` and nobody asked, a review of the task's
    /// current work passed (`factory::review_evidence`). The
    /// round is read inside this write transaction (`BEGIN IMMEDIATE`: the
    /// write lock is held from the first read), so an owner's change
    /// request either committed before and is seen here, or waits for this
    /// commit and then finds the task no longer `awaiting_approval`. A busy
    /// database is retried from the top, re-reading the round; when it
    /// stays busy the error is returned and nothing is written.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn set_task_stage_checked(
        &self,
        task_id: &str,
        from: TaskStage,
        to: TaskStage,
        require_deps_done: bool,
        refuse_if_active_run: bool,
        finish: Option<AgentFinish<'_>>,
        reason: Option<&str>,
    ) -> rusqlite::Result<StageMoveOutcome> {
        retry_on_busy(|| {
            let tx = self.conn.unchecked_transaction()?;
            let Some(current) = get_task_in(&tx, task_id)? else {
                return Ok(StageMoveOutcome::NotFound);
            };
            if current.stage != from {
                return Ok(StageMoveOutcome::StageChanged(current));
            }
            if require_deps_done {
                let unmet = unmet_dependencies(&tx, &current)?;
                if !unmet.is_empty() {
                    return Ok(StageMoveOutcome::DependenciesUnmet(unmet));
                }
            }
            if refuse_if_active_run && let Some(run_id) = active_run_on_task(&tx, task_id)? {
                return Ok(StageMoveOutcome::ActiveRun(run_id));
            }
            if let Some(finish) = finish {
                // On `self.conn`, the transaction's own connection.
                let auto = get_factory_in(&tx, &current.factory_id)?
                    .filter(|f| f.permissions.auto_approve_tasks);
                let events =
                    self.list_factory_timeline_events(&current.factory_id, ROUND_NOTE_KEYS)?;
                let approval = approval_from_events(&events, task_id);
                match (&approval, auto) {
                    (TaskApproval::Approved, _) => {}
                    (TaskApproval::NotRequested, Some(factory)) => {
                        let stands = review_evidence::for_task(self, &factory, &current)
                            .map_err(|e| match e {
                                FactoryError::Db(e) => e,
                                e => rusqlite::Error::ToSqlConversionFailure(Box::new(e)),
                            })?
                            .and_then(|passed| passed.at_head(finish.head));
                        if let Err(gap) = stands {
                            return Ok(StageMoveOutcome::ReviewRequired(gap));
                        }
                    }
                    _ => return Ok(StageMoveOutcome::ApprovalRequired(approval)),
                }
            }
            let Some(moved) = move_stage_in(&tx, task_id, from, to, None, reason)? else {
                return Ok(StageMoveOutcome::StageChanged(current));
            };
            tx.commit()?;
            Ok(StageMoveOutcome::Moved(moved))
        })
    }

    /// [`Database::list_factory_events_page`] for one task: only events of
    /// `factory_id` whose `task_id` is `task_id`, filtered before the limit,
    /// so a long log of other tasks' events never pushes them out. Same
    /// order and cursor: with `after_id` the first `limit` events after it,
    /// without it the last `limit`, ascending by id either way.
    pub(crate) fn list_factory_task_events_page(
        &self,
        factory_id: &str,
        task_id: &str,
        after_id: Option<i64>,
        limit: u32,
    ) -> rusqlite::Result<Vec<FactoryEvent>> {
        let sql = match after_id {
            Some(_) => format!(
                "SELECT {EVENT_COLUMNS} FROM factory_events
                 WHERE factory_id = ?1 AND task_id = ?2 AND id > ?3 ORDER BY id LIMIT ?4"
            ),
            None => format!(
                "SELECT {EVENT_COLUMNS} FROM (
                    SELECT {EVENT_COLUMNS} FROM factory_events
                    WHERE factory_id = ?1 AND task_id = ?2 AND ?3 IS NULL
                    ORDER BY id DESC LIMIT ?4
                 ) ORDER BY id"
            ),
        };
        let mut stmt = self.conn.prepare(&sql)?;
        collect_known(
            "factory_events",
            stmt.query_map(params![factory_id, task_id, after_id, limit], read_event)?,
        )
    }

    /// Insert a task and a `note` event on it (`body`, `data`) in one
    /// transaction; returns the stored task.
    pub(crate) fn insert_factory_task_noted(
        &self,
        task: &FactoryTask,
        body: &str,
        data: &serde_json::Value,
    ) -> rusqlite::Result<FactoryTask> {
        retry_on_busy(|| {
            let tx = self.conn.unchecked_transaction()?;
            // On `self.conn`, the transaction's own connection.
            let stored = self.insert_factory_task(task)?;
            insert_event_in(
                &tx,
                &stored.factory_id,
                Some(&stored.id),
                None,
                FactoryEventKind::Note,
                body,
                Some(data),
            )?;
            tx.commit()?;
            Ok(stored)
        })
    }

    /// Edit a task's definition (title, spec, acceptance, out of scope,
    /// risk, dependencies, hot files) inside one transaction. `edit` gets the
    /// current row to change and the factory's other tasks to validate
    /// against; returning `Err` writes nothing. Stage, blocked reason,
    /// links, workspace and order are never written here. Not wrapped in
    /// `retry_on_busy` (the closure runs once); the 30 s busy timeout
    /// covers ordinary contention.
    pub(crate) fn edit_factory_task_definition<E>(
        &self,
        task_id: &str,
        edit: impl FnOnce(&mut FactoryTask, &[FactoryTask]) -> Result<(), E>,
    ) -> Result<Option<FactoryTask>, E>
    where
        E: From<rusqlite::Error>,
    {
        let tx = self.conn.unchecked_transaction()?;
        let Some(mut task) = get_task_in(&tx, task_id)? else {
            return Ok(None);
        };
        let siblings: Vec<FactoryTask> = self
            .list_factory_tasks(&task.factory_id)?
            .into_iter()
            .filter(|t| t.id != task.id)
            .collect();
        edit(&mut task, &siblings)?;
        let stored = tx.query_row(
            &format!(
                "UPDATE factory_tasks SET title = ?2, spec = ?3, acceptance_json = ?4,
                    out_of_scope = ?5, risk = ?6, depends_on_json = ?7, hot_files_json = ?8,
                    implement_role = ?9, review_role = ?10, updated_at = ?11
                 WHERE id = ?1 RETURNING {TASK_COLUMNS}"
            ),
            params![
                task.id,
                task.title,
                task.spec,
                to_json(&task.acceptance)?,
                task.out_of_scope,
                task.risk.as_str(),
                to_json(&task.depends_on)?,
                to_json(&task.hot_files)?,
                task.implement_role,
                task.review_role,
                now(),
            ],
            read_task,
        )?;
        tx.commit()?;
        Ok(Some(stored))
    }

    fn set_task_columns(
        &self,
        task_id: &str,
        set: &str,
        values: &[&dyn rusqlite::ToSql],
    ) -> rusqlite::Result<Option<FactoryTask>> {
        let mut all: Vec<&dyn rusqlite::ToSql> = vec![&task_id];
        all.extend_from_slice(values);
        let stamp = now();
        all.push(&stamp);
        let stamp_idx = all.len();
        self.conn
            .query_row(
                &format!(
                    "UPDATE factory_tasks SET {set}, updated_at = ?{stamp_idx}
                     WHERE id = ?1 RETURNING {TASK_COLUMNS}"
                ),
                all.as_slice(),
                read_task,
            )
            .optional()
    }

    /// Set or clear (`None`) a task's blocked reason. Touches nothing else.
    pub(crate) fn set_factory_task_blocked(
        &self,
        task_id: &str,
        reason: Option<&str>,
    ) -> rusqlite::Result<Option<FactoryTask>> {
        self.set_task_columns(task_id, "blocked_reason = ?2", &[&reason])
    }

    /// Set a task's issue link. Touches nothing else.
    pub(crate) fn set_factory_task_issue(
        &self,
        task_id: &str,
        number: Option<i64>,
        url: Option<&str>,
    ) -> rusqlite::Result<Option<FactoryTask>> {
        self.set_task_columns(
            task_id,
            "issue_number = ?2, issue_url = ?3",
            &[&number, &url],
        )
    }

    /// Set a task's PR link. Touches nothing else.
    pub(crate) fn set_factory_task_pr(
        &self,
        task_id: &str,
        number: Option<i64>,
        url: Option<&str>,
    ) -> rusqlite::Result<Option<FactoryTask>> {
        self.set_task_columns(task_id, "pr_number = ?2, pr_url = ?3", &[&number, &url])
    }

    /// Clear a task's workspace. Touches nothing else.
    pub(crate) fn detach_factory_task_workspace(
        &self,
        task_id: &str,
    ) -> rusqlite::Result<Option<FactoryTask>> {
        self.set_task_columns(task_id, "workspace_id = NULL", &[])
    }

    /// Attach `workspace_id` to a task, checked and written in one
    /// transaction: the task has no workspace or already this one; the
    /// workspace exists in the factory's repository; it is no factory's lead;
    /// no other task has it.
    pub(crate) fn attach_factory_task_workspace(
        &self,
        task_id: &str,
        workspace_id: &str,
    ) -> rusqlite::Result<AttachOutcome> {
        retry_on_busy(|| {
            let tx = self.conn.unchecked_transaction()?;
            let Some(task) = get_task_in(&tx, task_id)? else {
                return Ok(AttachOutcome::NotFound);
            };
            if let Some(problem) = attach_problem(&tx, &task, workspace_id)? {
                return Ok(AttachOutcome::Refused(problem));
            }
            let stored = set_task_workspace_in(&tx, task_id, workspace_id)?;
            tx.commit()?;
            Ok(AttachOutcome::Attached(Box::new(stored)))
        })
    }

    /// Link the workspace being set up for a `queued` run to the run and
    /// its task, checked as attaching is, in one transaction. Returns
    /// `NotFound`, writing nothing, when the run is not `queued` or has no
    /// task. Settling the run before it starts undoes the link
    /// ([`Database::settle_factory_run`]).
    pub(crate) fn attach_provisioning_workspace(
        &self,
        run_id: &str,
        workspace_id: &str,
    ) -> rusqlite::Result<AttachOutcome> {
        retry_on_busy(|| {
            let tx = self.conn.unchecked_transaction()?;
            let Some(run) = get_run_in(&tx, run_id)?.filter(|r| r.status == RunStatus::Queued)
            else {
                return Ok(AttachOutcome::NotFound);
            };
            let Some(task) = (match &run.task_id {
                Some(id) => get_task_in(&tx, id)?,
                None => None,
            }) else {
                return Ok(AttachOutcome::NotFound);
            };
            if let Some(problem) = attach_problem(&tx, &task, workspace_id)? {
                return Ok(AttachOutcome::Refused(problem));
            }
            let stored = set_task_workspace_in(&tx, &task.id, workspace_id)?;
            tx.execute(
                "UPDATE factory_runs SET workspace_id = ?2 WHERE id = ?1",
                params![run_id, workspace_id],
            )?;
            tx.commit()?;
            Ok(AttachOutcome::Attached(Box::new(stored)))
        })
    }

    /// Give `ordered` tasks `sort_order` 0, 1, 2, ... in one transaction.
    /// Returns `false`, writing nothing, if any id is not a `backlog` task
    /// of `factory_id`.
    pub(crate) fn reorder_factory_tasks(
        &self,
        factory_id: &str,
        ordered: &[String],
    ) -> rusqlite::Result<bool> {
        retry_on_busy(|| {
            let tx = self.conn.unchecked_transaction()?;
            let stamp = now();
            for (i, id) in ordered.iter().enumerate() {
                let n = tx.execute(
                    "UPDATE factory_tasks SET sort_order = ?3, updated_at = ?4
                     WHERE id = ?1 AND factory_id = ?2 AND stage = 'backlog'",
                    params![id, factory_id, i as i64, stamp],
                )?;
                if n == 0 {
                    return Ok(false);
                }
            }
            tx.commit()?;
            Ok(true)
        })
    }

    /// The next `sort_order` after every task of the factory.
    pub(crate) fn next_factory_task_sort_order(&self, factory_id: &str) -> rusqlite::Result<i64> {
        self.conn.query_row(
            "SELECT COALESCE(MAX(sort_order) + 1, 0) FROM factory_tasks WHERE factory_id = ?1",
            [factory_id],
            |r| r.get(0),
        )
    }

    // ----- runs -----

    /// The spawn gate for a factory, counting worker capacity. `None` if the
    /// factory does not exist.
    pub(crate) fn factory_spawn_decision(
        &self,
        factory_id: &str,
    ) -> rusqlite::Result<Option<SpawnDecision>> {
        let Some(factory) = self.get_factory(factory_id)? else {
            return Ok(None);
        };
        spawn_decision_in(&self.conn, &factory, true).map(Some)
    }

    /// Plan a run in one transaction. The factory and task are read inside
    /// it and handed to `build`, which validates them and returns the run,
    /// its leases, the gate to apply and the task stage move; `Err` from
    /// `build` writes nothing. Then, all or none: the spawn gate, the
    /// dependency check, every lease (a held one refuses the plan), the
    /// `queued` run, the leases, and the stage move with its event.
    pub(crate) fn plan_factory_run<E>(
        &self,
        factory_id: &str,
        task_id: Option<&str>,
        build: impl FnOnce(&Factory, Option<&FactoryTask>) -> Result<RunPlan, E>,
    ) -> Result<PlanRunOutcome, E>
    where
        E: From<rusqlite::Error>,
    {
        let tx = self.conn.unchecked_transaction()?;
        let Some(factory) = get_factory_in(&tx, factory_id)? else {
            return Ok(PlanRunOutcome::FactoryNotFound);
        };
        let task = match task_id {
            Some(id) => match get_task_in(&tx, id)?.filter(|t| t.factory_id == factory.id) {
                Some(t) => Some(t),
                None => return Ok(PlanRunOutcome::TaskNotFound),
            },
            None => None,
        };
        let plan = build(&factory, task.as_ref())?;
        if plan.gate {
            let decision = spawn_decision_in(&tx, &factory, plan.count_capacity)?;
            if !decision.allowed {
                return Ok(PlanRunOutcome::Refused(decision));
            }
        }
        if plan.require_deps_done
            && let Some(task) = &task
        {
            let unmet = unmet_dependencies(&tx, task)?;
            if !unmet.is_empty() {
                return Ok(PlanRunOutcome::DependenciesUnmet(unmet));
            }
        }
        for (kind, resource) in &plan.leases {
            if let Some(holder_run_id) = lease_holder(&tx, *kind, resource)? {
                return Ok(PlanRunOutcome::LeaseHeld(LeaseConflict {
                    kind: *kind,
                    resource: resource.clone(),
                    holder_run_id,
                }));
            }
        }
        let stored = self.insert_factory_run(&plan.run)?;
        for (kind, resource) in &plan.leases {
            insert_lease(&tx, *kind, resource, &stored.factory_id, &stored.id)?;
        }
        if let (Some((from, to)), Some(task)) = (plan.stage_move, &task) {
            // The task was read in this transaction, so the move cannot miss.
            move_stage_in(
                &tx,
                &task.id,
                from,
                to,
                Some(&stored.id),
                Some(&format!("{} run planned", stored.role)),
            )?
            .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
        }
        tx.commit()?;
        Ok(PlanRunOutcome::Planned(Box::new(stored)))
    }

    /// Move a `queued` run to `running` in one transaction, recording its
    /// workspace, session and `started_at`, and write a `run_spawned` event.
    /// Refused, writing nothing, unless the run is `queued` and its factory
    /// `active`. For a run on a task, the workspace is attached to the task
    /// if it has none (same checks as attaching), else it must be the
    /// task's. With `take_workspace_lease`, the workspace lease is taken too
    /// (kept if this run already holds it).
    pub(crate) fn start_factory_run(
        &self,
        run_id: &str,
        workspace_id: &str,
        chat_session_id: &str,
        take_workspace_lease: bool,
    ) -> rusqlite::Result<StartRunOutcome> {
        retry_on_busy(|| {
            let tx = self.conn.unchecked_transaction()?;
            let Some(run) = get_run_in(&tx, run_id)? else {
                return Ok(StartRunOutcome::NotFound);
            };
            if run.status != RunStatus::Queued {
                return Ok(StartRunOutcome::WrongStatus(Box::new(run)));
            }
            let status: String = tx.query_row(
                "SELECT status FROM factories WHERE id = ?1",
                [&run.factory_id],
                |r| r.get(0),
            )?;
            let status: FactoryStatus = status.parse().map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(
                    0,
                    rusqlite::types::Type::Text,
                    Box::new(e),
                )
            })?;
            if status != FactoryStatus::Active {
                return Ok(StartRunOutcome::FactoryNotActive(status));
            }
            if let Some(task) = match &run.task_id {
                Some(id) => get_task_in(&tx, id)?,
                None => None,
            } {
                match task.workspace_id.as_deref() {
                    Some(ws) if ws == workspace_id => {}
                    Some(ws) => {
                        return Ok(StartRunOutcome::WorkspaceMismatch {
                            task_workspace: ws.to_string(),
                        });
                    }
                    None => {
                        if let Some(problem) = attach_problem(&tx, &task, workspace_id)? {
                            return Ok(StartRunOutcome::Workspace(problem));
                        }
                        set_task_workspace_in(&tx, &task.id, workspace_id)?;
                    }
                }
            }
            if take_workspace_lease {
                match lease_holder(&tx, LeaseKind::Workspace, workspace_id)? {
                    Some(holder) if holder == run_id => {}
                    Some(holder_run_id) => {
                        return Ok(StartRunOutcome::LeaseHeld(LeaseConflict {
                            kind: LeaseKind::Workspace,
                            resource: workspace_id.to_string(),
                            holder_run_id,
                        }));
                    }
                    None => insert_lease(
                        &tx,
                        LeaseKind::Workspace,
                        workspace_id,
                        &run.factory_id,
                        run_id,
                    )?,
                }
            }
            let started = tx.query_row(
                &format!(
                    "UPDATE factory_runs SET status = 'running', workspace_id = ?2,
                        chat_session_id = ?3, started_at = ?4
                     WHERE id = ?1 AND status = 'queued' RETURNING {RUN_COLUMNS}"
                ),
                params![run_id, workspace_id, chat_session_id, now()],
                read_run,
            )?;
            insert_event_in(
                &tx,
                &started.factory_id,
                started.task_id.as_deref(),
                Some(run_id),
                FactoryEventKind::RunSpawned,
                &format!("{} run started", started.role),
                Some(&serde_json::json!({
                    "role": started.role,
                    "role_kind": started.role_kind.as_str(),
                    "workspace_id": workspace_id,
                    "chat_session_id": chat_session_id,
                })),
            )?;
            tx.commit()?;
            Ok(StartRunOutcome::Started(Box::new(started)))
        })
    }

    /// Change a run's status if it is one of `expected`, touching only
    /// `status`. For non-terminal moves (`running` <-> `needs_attention`);
    /// settling goes through [`Database::settle_factory_run`].
    pub(crate) fn set_factory_run_status(
        &self,
        run_id: &str,
        expected: &[RunStatus],
        to: RunStatus,
    ) -> rusqlite::Result<RunTransitionOutcome> {
        let changed = self
            .conn
            .query_row(
                &format!(
                    "UPDATE factory_runs SET status = ?2
                     WHERE id = ?1 AND status IN (SELECT value FROM json_each(?3))
                     RETURNING {RUN_COLUMNS}"
                ),
                params![run_id, to.as_str(), run_statuses(expected)],
                read_run,
            )
            .optional()?;
        Ok(match changed {
            Some(run) => RunTransitionOutcome::Changed(run),
            None => match self.get_factory_run(run_id)? {
                Some(run) => RunTransitionOutcome::Unchanged(run),
                None => RunTransitionOutcome::NotFound,
            },
        })
    }

    /// Settle a run in one transaction: set its terminal status, report,
    /// error and `finished_at` if its status is one of `expected`, release
    /// every lease it holds, and write one `run_settled` event. The first
    /// writer wins: if the status is no longer expected, nothing is written
    /// and the stored run comes back as `Unchanged`.
    pub(crate) fn settle_factory_run(
        &self,
        run_id: &str,
        expected: &[RunStatus],
        to: RunStatus,
        report: Option<&serde_json::Value>,
        error: Option<&str>,
        event_data: Option<&serde_json::Value>,
    ) -> rusqlite::Result<RunTransitionOutcome> {
        retry_on_busy(|| {
            let tx = self.conn.unchecked_transaction()?;
            // A queued run has a workspace only while that workspace is
            // being set up for it. It never started, so the task must not
            // keep it: a retry would reuse a worktree whose setup may not
            // have finished. Rolled back below if nothing settles.
            tx.execute(
                "UPDATE factory_tasks SET workspace_id = NULL, updated_at = ?2
                 WHERE (id, workspace_id) IN (SELECT task_id, workspace_id FROM factory_runs
                                              WHERE id = ?1 AND status = 'queued')",
                params![run_id, now()],
            )?;
            tx.execute(
                "UPDATE factory_runs SET workspace_id = NULL WHERE id = ?1 AND status = 'queued'",
                [run_id],
            )?;
            let settled = tx
                .query_row(
                    &format!(
                        "UPDATE factory_runs SET status = ?2, report_json = ?3, error = ?4,
                            finished_at = ?5
                         WHERE id = ?1 AND status IN (SELECT value FROM json_each(?6))
                         RETURNING {RUN_COLUMNS}"
                    ),
                    params![
                        run_id,
                        to.as_str(),
                        report.map(to_json).transpose()?,
                        error,
                        now(),
                        run_statuses(expected),
                    ],
                    read_run,
                )
                .optional()?;
            let Some(settled) = settled else {
                return Ok(match get_run_in(&tx, run_id)? {
                    Some(run) => RunTransitionOutcome::Unchanged(run),
                    None => RunTransitionOutcome::NotFound,
                });
            };
            tx.execute("DELETE FROM factory_leases WHERE run_id = ?1", [run_id])?;
            tx.execute(
                "DELETE FROM factory_waiting_sends WHERE run_id = ?1",
                [run_id],
            )?;
            let mut data = serde_json::json!({
                "role": settled.role,
                "role_kind": settled.role_kind.as_str(),
                "status": to.as_str(),
                "error": error,
            });
            if let (Some(extra), Some(map)) =
                (event_data.and_then(|v| v.as_object()), data.as_object_mut())
            {
                for (k, v) in extra {
                    map.insert(k.clone(), v.clone());
                }
            }
            insert_event_in(
                &tx,
                &settled.factory_id,
                settled.task_id.as_deref(),
                Some(run_id),
                FactoryEventKind::RunSettled,
                &format!("{} run {}", settled.role, to.as_str()),
                Some(&data),
            )?;
            tx.commit()?;
            Ok(RunTransitionOutcome::Changed(settled))
        })
    }

    /// Runs in `queued | running | needs_attention`, oldest first, for one
    /// factory or (with `None`) every factory.
    pub(crate) fn list_active_factory_runs(
        &self,
        factory_id: Option<&str>,
    ) -> rusqlite::Result<Vec<FactoryRun>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {RUN_COLUMNS} FROM factory_runs
             WHERE (?1 IS NULL OR factory_id = ?1) AND status IN {ACTIVE_SQL}
             ORDER BY created_at, rowid"
        ))?;
        collect_known("factory_runs", stmt.query_map([factory_id], read_run)?)
    }

    /// A task's runs, oldest first.
    pub(crate) fn list_factory_runs_for_task(
        &self,
        task_id: &str,
    ) -> rusqlite::Result<Vec<FactoryRun>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {RUN_COLUMNS} FROM factory_runs WHERE task_id = ?1 ORDER BY created_at, rowid"
        ))?;
        collect_known("factory_runs", stmt.query_map([task_id], read_run)?)
    }

    /// The newest unsettled run bound to a chat session, if any.
    pub(crate) fn active_factory_run_for_session(
        &self,
        chat_session_id: &str,
    ) -> rusqlite::Result<Option<FactoryRun>> {
        self.conn
            .query_row(
                &format!(
                    "SELECT {RUN_COLUMNS} FROM factory_runs
                     WHERE chat_session_id = ?1 AND status IN {ACTIVE_SQL}
                     ORDER BY created_at DESC, rowid DESC LIMIT 1"
                ),
                [chat_session_id],
                read_run,
            )
            .optional()
    }

    // ----- events -----

    /// Owner actions with no `owner_action_done` event yet, oldest first.
    /// Not limited: an old open action must never drop off.
    pub(crate) fn list_open_factory_owner_actions(
        &self,
        factory_id: &str,
    ) -> rusqlite::Result<Vec<FactoryEvent>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {EVENT_COLUMNS} FROM factory_events a
             WHERE a.factory_id = ?1 AND a.kind = 'owner_action'
               AND NOT EXISTS (
                 SELECT 1 FROM factory_events d
                 WHERE d.factory_id = a.factory_id AND d.kind = 'owner_action_done'
                   AND json_extract(d.data_json, '$.action_id') = a.id)
             ORDER BY a.id"
        ))?;
        collect_known("factory_events", stmt.query_map([factory_id], read_event)?)
    }

    /// Add an owner action tagged `data.event = event_key`, unless an open
    /// one with that tag exists (checked in the same transaction). Returns
    /// the new event, or `None` when one was already open.
    pub(crate) fn add_owner_action_once(
        &self,
        factory_id: &str,
        event_key: &str,
        body: &str,
    ) -> rusqlite::Result<Option<FactoryEvent>> {
        retry_on_busy(|| {
            let tx = self.conn.unchecked_transaction()?;
            let event = add_owner_action_once_in(&tx, factory_id, event_key, body)?;
            if event.is_some() {
                tx.commit()?;
            }
            Ok(event)
        })
    }

    /// The last `limit` decisions, oldest first.
    pub(crate) fn list_recent_factory_decisions(
        &self,
        factory_id: &str,
        limit: u32,
    ) -> rusqlite::Result<Vec<FactoryEvent>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {EVENT_COLUMNS} FROM (
                SELECT {EVENT_COLUMNS} FROM factory_events
                WHERE factory_id = ?1 AND kind = 'decision' ORDER BY id DESC LIMIT ?2
             ) ORDER BY id"
        ))?;
        collect_known(
            "factory_events",
            stmt.query_map(params![factory_id, limit], read_event)?,
        )
    }

    /// Mark an owner action done by writing one `owner_action_done` event
    /// (`data.action_id`, and who did it when that is the remote caller
    /// `by`). Exactly once: a second call writes nothing.
    pub(crate) fn complete_owner_action(
        &self,
        factory_id: &str,
        action_event_id: i64,
        note: &str,
        by: Option<&DecidedBy>,
    ) -> rusqlite::Result<OwnerActionOutcome> {
        retry_on_busy(|| {
            let tx = self.conn.unchecked_transaction()?;
            type Action = (Option<String>, i64, Option<String>, Option<String>);
            let action: Option<Action> = tx
                .query_row(
                    "SELECT task_id, (SELECT COUNT(*) FROM factory_events d
                        WHERE d.factory_id = a.factory_id AND d.kind = 'owner_action_done'
                          AND json_extract(d.data_json, '$.action_id') = a.id),
                        CASE WHEN json_valid(a.data_json)
                             THEN json_extract(a.data_json, '$.event') END,
                        CASE WHEN json_valid(a.data_json)
                             THEN json_extract(a.data_json, '$.options') END
                     FROM factory_events a
                     WHERE a.id = ?1 AND a.factory_id = ?2 AND a.kind = 'owner_action'",
                    params![action_event_id, factory_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()?;
            let Some((task_id, done, tag, options)) = action else {
                return Ok(OwnerActionOutcome::NotFound);
            };
            if done > 0 {
                return Ok(OwnerActionOutcome::AlreadyDone);
            }
            use crate::factory::review_rounds::{REVIEW_LOOP_ANSWER, REVIEW_LOOP_ASK};
            if tag.as_deref() == Some(REVIEW_LOOP_ASK) {
                // A loop's ask is answered, never ticked off: "done" would
                // leave the loop waiting with nothing to answer.
                // The answers the ask offers: "one more round" only when
                // its options list it (older asks carry no list).
                let offered = options
                    .and_then(|o| serde_json::from_str::<Vec<String>>(&o).ok())
                    .is_none_or(|o| o.iter().any(|a| a == "run_round"));
                return Ok(OwnerActionOutcome::ReviewLoopAsk(task_id, offered));
            }
            if let Some(task) = task_id.as_deref()
                && get_task_in(&tx, task)?
                    .is_some_and(|t| t.stage == crate::model::TaskStage::AwaitingApproval)
                && completes_approval(&tx, factory_id, task, action_event_id)?
            {
                // The owner approves the task while its loop waits on
                // them: the approval settles the loop (accepted), so the
                // ask closes and is never asked again.
                super::review_loop_ops::settle_asks_in(
                    &tx,
                    factory_id,
                    task,
                    REVIEW_LOOP_ASK,
                    REVIEW_LOOP_ANSWER,
                    crate::factory::owner_review::REVIEW_LOOP_CLOSED_REASON,
                    &with_author(
                        serde_json::json!({ "answer": "accept", "by": "approval" }),
                        by,
                    ),
                )?;
            }
            let event = insert_event_in(
                &tx,
                factory_id,
                task_id.as_deref(),
                None,
                FactoryEventKind::OwnerActionDone,
                note,
                Some(&with_author(
                    serde_json::json!({ "action_id": action_event_id }),
                    by,
                )),
            )?;
            tx.commit()?;
            Ok(OwnerActionOutcome::Completed(event))
        })
    }

    // ----- membership -----

    /// The factory a workspace leads or works for, if any, with its status.
    pub(crate) fn factory_membership_for_workspace(
        &self,
        workspace_id: &str,
    ) -> rusqlite::Result<Option<FactoryMembership>> {
        let parse = |r: &rusqlite::Row<'_>, idx: usize| -> rusqlite::Result<FactoryStatus> {
            let s: String = r.get(idx)?;
            s.parse().map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(
                    idx,
                    rusqlite::types::Type::Text,
                    Box::new(e),
                )
            })
        };
        if let Some(m) = self
            .conn
            .query_row(
                "SELECT id, status FROM factories WHERE lead_workspace_id = ?1",
                [workspace_id],
                |r| {
                    Ok(FactoryMembership {
                        factory_id: r.get(0)?,
                        status: parse(r, 1)?,
                        role: MembershipRole::Lead,
                        task_id: None,
                    })
                },
            )
            .optional()?
        {
            return Ok(Some(m));
        }
        self.conn
            .query_row(
                "SELECT t.factory_id, f.status, t.id FROM factory_tasks t
                 JOIN factories f ON f.id = t.factory_id
                 WHERE t.workspace_id = ?1 ORDER BY t.created_at, t.id LIMIT 1",
                [workspace_id],
                |r| {
                    Ok(FactoryMembership {
                        factory_id: r.get(0)?,
                        status: parse(r, 1)?,
                        role: MembershipRole::Worker,
                        task_id: Some(r.get(2)?),
                    })
                },
            )
            .optional()
    }
}

/// Whether completing `action_id` approves `task`'s current round in
/// `awaiting_approval`: the action was added in that round and is the
/// last of the round's open owner actions (loop asks aside).
fn completes_approval(
    conn: &rusqlite::Connection,
    factory_id: &str,
    task_id: &str,
    action_id: i64,
) -> rusqlite::Result<bool> {
    let start = super::insights_ops::round_start(conn, factory_id, task_id)?;
    if action_id <= start {
        return Ok(false);
    }
    let mut others = 0;
    for id in super::insights_ops::open_round_actions(conn, factory_id, task_id, start)? {
        if id == action_id {
            continue;
        }
        let tag: Option<String> = conn.query_row(
            "SELECT CASE WHEN json_valid(data_json)
                         THEN json_extract(data_json, '$.event') END
               FROM factory_events WHERE id = ?1",
            [id],
            |r| r.get(0),
        )?;
        if tag.as_deref() != Some(crate::factory::review_rounds::REVIEW_LOOP_ASK) {
            others += 1;
        }
    }
    Ok(others == 0)
}
