//! Raw CRUD for the factory tables. No policy: stage transitions, lease
//! rules and recipe resolution live in `crate::factory`.

use std::str::FromStr;

use rusqlite::types::Type;
use rusqlite::{Connection, OptionalExtension, Row, Transaction, TransactionBehavior, params};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::model::{
    Factory, FactoryEvent, FactoryEventKind, FactoryLease, FactoryRun, FactoryTask, LeaseKind,
    ParseFactoryEnumError,
};

use super::Database;

// The guarded, all-or-none operations the `crate::factory` service layer is
// built on, kept in a child module so this file stays raw CRUD.
mod budget_ops;
#[cfg(debug_assertions)]
mod dev_seed_ops;
mod insights_ops;
mod ops;
mod orchestration_ops;
mod restart_ops;
mod review_loop_ops;
mod session_ops;
mod stall_ops;
pub(super) mod starter_ops;
mod waiting_send_ops;

/// How many events `list_factory_events` returns: the most recent ones.
pub const DEFAULT_FACTORY_EVENT_LIMIT: u32 = 500;

/// The message every D27 refusal carries.
pub(crate) const FINISH_FACTORY_FIRST: &str = "complete or archive the factory first";

fn running_factory_refusal(what: String) -> rusqlite::Error {
    rusqlite::Error::SqliteFailure(
        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CONSTRAINT),
        Some(format!("{what}; {FINISH_FACTORY_FIRST}")),
    )
}

/// Backstop for D27 in every row delete that would cascade through
/// `factories.lead_workspace_id`: refuse (as a constraint error) when
/// `workspace_id` leads an active or paused factory. The callers' own
/// guards (`factory::lead::check_workspace_removable`) give the typed
/// error first; this keeps a missed call site from wiping a factory.
pub(super) fn refuse_if_running_lead(
    conn: &Connection,
    workspace_id: &str,
) -> rusqlite::Result<()> {
    let factory: Option<String> = conn
        .query_row(
            "SELECT id FROM factories
             WHERE lead_workspace_id = ?1 AND status IN ('active', 'paused')",
            [workspace_id],
            |r| r.get(0),
        )
        .optional()?;
    match factory {
        Some(f) => Err(running_factory_refusal(format!(
            "workspace {workspace_id} leads running factory {f}"
        ))),
        None => Ok(()),
    }
}

/// As [`refuse_if_running_lead`], for deleting a whole repository.
pub(super) fn refuse_if_running_factory_in_repo(
    conn: &Connection,
    repository_id: &str,
) -> rusqlite::Result<()> {
    let factory: Option<String> = conn
        .query_row(
            "SELECT id FROM factories
             WHERE repository_id = ?1 AND status IN ('active', 'paused') LIMIT 1",
            [repository_id],
            |r| r.get(0),
        )
        .optional()?;
    match factory {
        Some(f) => Err(running_factory_refusal(format!(
            "repository {repository_id} has running factory {f}"
        ))),
        None => Ok(()),
    }
}

pub(super) fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, true)
}

fn conversion_error(
    idx: usize,
    err: impl std::error::Error + Send + Sync + 'static,
) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(idx, Type::Text, Box::new(err))
}

/// Read a TEXT column holding one of the factory enums. An unknown value is
/// an error, never silently coerced (same rule as `WorkspaceStatus`).
fn enum_col<T>(row: &Row<'_>, idx: usize) -> rusqlite::Result<T>
where
    T: FromStr,
    T::Err: std::error::Error + Send + Sync + 'static,
{
    let text: String = row.get(idx)?;
    text.parse().map_err(|e| conversion_error(idx, e))
}

fn json_col<T: DeserializeOwned>(row: &Row<'_>, idx: usize) -> rusqlite::Result<T> {
    let text: String = row.get(idx)?;
    serde_json::from_str(&text).map_err(|e| conversion_error(idx, e))
}

fn opt_json_col<T: DeserializeOwned>(row: &Row<'_>, idx: usize) -> rusqlite::Result<Option<T>> {
    let text: Option<String> = row.get(idx)?;
    text.map(|t| serde_json::from_str(&t).map_err(|e| conversion_error(idx, e)))
        .transpose()
}

/// Whether a column conversion failed because a newer build wrote a value
/// this one does not know: an unknown enum string in a TEXT column, or a
/// JSON column that parses but does not fit this build's types (a serde
/// *data* error, such as a recipe role `"kind": "qa"`). Syntactically
/// malformed JSON is not that: it is corruption, and still an error.
fn newer_value(err: &(dyn std::error::Error + Send + Sync + 'static)) -> bool {
    err.downcast_ref::<ParseFactoryEnumError>().is_some()
        || err
            .downcast_ref::<serde_json::Error>()
            .is_some_and(|e| e.classify() == serde_json::error::Category::Data)
}

/// Collect a list query, skipping (and logging) rows holding a value this
/// build does not know (see [`newer_value`]), so one row written by a newer
/// build cannot hide the rest. Every other error still fails the whole
/// list. Single-row gets do not use this: there such a value is an error.
fn collect_known<T>(
    table: &str,
    rows: impl Iterator<Item = rusqlite::Result<T>>,
) -> rusqlite::Result<Vec<T>> {
    let mut out = Vec::new();
    for row in rows {
        match row {
            Ok(v) => out.push(v),
            Err(rusqlite::Error::FromSqlConversionFailure(idx, _, err)) if newer_value(&*err) => {
                tracing::warn!(
                    target: "claudette::db",
                    table,
                    column = idx,
                    error = %err,
                    "skipping factory row with an unknown enum value"
                );
            }
            Err(e) => return Err(e),
        }
    }
    Ok(out)
}

fn to_json<T: Serialize + ?Sized>(value: &T) -> rusqlite::Result<String> {
    serde_json::to_string(value).map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))
}

fn opt_to_json<T: Serialize>(value: Option<&T>) -> rusqlite::Result<Option<String>> {
    value.map(to_json).transpose()
}

const FACTORY_COLUMNS: &str = "id, repository_id, lead_workspace_id, lead_session_id, name, goal,
    recipe_json, permissions_json, max_workers, budget_usd, status, next_decision_seq,
    created_at, updated_at, delivery_mode, integration_branch, pr_number, pr_url";

fn read_factory(row: &Row<'_>) -> rusqlite::Result<Factory> {
    Ok(Factory {
        id: row.get(0)?,
        repository_id: row.get(1)?,
        lead_workspace_id: row.get(2)?,
        lead_session_id: row.get(3)?,
        name: row.get(4)?,
        goal: row.get(5)?,
        recipe: json_col(row, 6)?,
        permissions: json_col(row, 7)?,
        max_workers: row.get(8)?,
        budget_usd: row.get(9)?,
        status: enum_col(row, 10)?,
        next_decision_seq: row.get(11)?,
        created_at: row.get(12)?,
        updated_at: row.get(13)?,
        delivery_mode: enum_col(row, 14)?,
        integration_branch: row.get(15)?,
        pr_number: row.get(16)?,
        pr_url: row.get(17)?,
    })
}

const TASK_COLUMNS: &str = "id, factory_id, title, spec, acceptance_json, out_of_scope, stage,
    blocked_reason, risk, depends_on_json, hot_files_json, workspace_id, issue_number, issue_url,
    pr_number, pr_url, sort_order, created_at, updated_at, implement_role, review_role";

fn read_task(row: &Row<'_>) -> rusqlite::Result<FactoryTask> {
    Ok(FactoryTask {
        id: row.get(0)?,
        factory_id: row.get(1)?,
        title: row.get(2)?,
        spec: row.get(3)?,
        acceptance: json_col(row, 4)?,
        out_of_scope: row.get(5)?,
        stage: enum_col(row, 6)?,
        blocked_reason: row.get(7)?,
        risk: enum_col(row, 8)?,
        depends_on: json_col(row, 9)?,
        hot_files: json_col(row, 10)?,
        workspace_id: row.get(11)?,
        issue_number: row.get(12)?,
        issue_url: row.get(13)?,
        pr_number: row.get(14)?,
        pr_url: row.get(15)?,
        sort_order: row.get(16)?,
        created_at: row.get(17)?,
        updated_at: row.get(18)?,
        implement_role: row.get(19)?,
        review_role: row.get(20)?,
    })
}

const RUN_COLUMNS: &str = "id, factory_id, task_id, role, role_kind, parent_run_id, workspace_id,
    chat_session_id, backend_id, model, effort, permission, status, choice_reason, deadline_at,
    report_json, error, started_at, finished_at, created_at, last_activity_at";

fn read_run(row: &Row<'_>) -> rusqlite::Result<FactoryRun> {
    Ok(FactoryRun {
        id: row.get(0)?,
        factory_id: row.get(1)?,
        task_id: row.get(2)?,
        role: row.get(3)?,
        role_kind: enum_col(row, 4)?,
        parent_run_id: row.get(5)?,
        workspace_id: row.get(6)?,
        chat_session_id: row.get(7)?,
        backend_id: row.get(8)?,
        model: row.get(9)?,
        effort: row.get(10)?,
        permission: row.get(11)?,
        status: enum_col(row, 12)?,
        choice_reason: row.get(13)?,
        deadline_at: row.get(14)?,
        report: opt_json_col(row, 15)?,
        error: row.get(16)?,
        started_at: row.get(17)?,
        finished_at: row.get(18)?,
        created_at: row.get(19)?,
        last_activity_at: row.get(20)?,
    })
}

const LEASE_COLUMNS: &str = "kind, resource, factory_id, run_id, acquired_at";

fn read_lease(row: &Row<'_>) -> rusqlite::Result<FactoryLease> {
    Ok(FactoryLease {
        kind: enum_col(row, 0)?,
        resource: row.get(1)?,
        factory_id: row.get(2)?,
        run_id: row.get(3)?,
        acquired_at: row.get(4)?,
    })
}

const EVENT_COLUMNS: &str =
    "id, factory_id, task_id, run_id, kind, seq, body, data_json, created_at";

fn read_event(row: &Row<'_>) -> rusqlite::Result<FactoryEvent> {
    Ok(FactoryEvent {
        id: row.get(0)?,
        factory_id: row.get(1)?,
        task_id: row.get(2)?,
        run_id: row.get(3)?,
        kind: enum_col(row, 4)?,
        seq: row.get(5)?,
        body: row.get(6)?,
        data: opt_json_col(row, 7)?,
        created_at: row.get(8)?,
    })
}

/// Append an event on `conn`, which must already be inside a write
/// transaction (the decision number is allocated with a read-modify-write).
/// Shared by [`Database::insert_factory_event`] and the multi-row operations
/// in `factory_ops.rs`.
fn insert_event_in(
    conn: &Connection,
    factory_id: &str,
    task_id: Option<&str>,
    run_id: Option<&str>,
    kind: FactoryEventKind,
    body: &str,
    data: Option<&serde_json::Value>,
) -> rusqlite::Result<FactoryEvent> {
    let seq: Option<i64> = if kind == FactoryEventKind::Decision {
        Some(conn.query_row(
            "UPDATE factories SET next_decision_seq = next_decision_seq + 1
             WHERE id = ?1 RETURNING next_decision_seq - 1",
            [factory_id],
            |r| r.get(0),
        )?)
    } else {
        None
    };
    conn.query_row(
        &format!(
            "INSERT INTO factory_events (factory_id, task_id, run_id, kind, seq, body,
                data_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8) RETURNING {EVENT_COLUMNS}"
        ),
        params![
            factory_id,
            task_id,
            run_id,
            kind.as_str(),
            seq,
            body,
            opt_to_json(data)?,
            now(),
        ],
        read_event,
    )
}

impl Database {
    // ----- factories -----

    /// Insert a factory and return the stored row. `created_at` and
    /// `updated_at` are stamped here with [`now`]; the struct's values are
    /// ignored. `next_decision_seq` is taken from the struct; pass 1 for a
    /// new factory.
    pub fn insert_factory(&self, f: &Factory) -> rusqlite::Result<Factory> {
        let stamp = now();
        self.conn.query_row(
            &format!(
                "INSERT INTO factories ({FACTORY_COLUMNS})
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?13, ?14, ?15, ?16, ?17)
                 RETURNING {FACTORY_COLUMNS}"
            ),
            params![
                f.id,
                f.repository_id,
                f.lead_workspace_id,
                f.lead_session_id,
                f.name,
                f.goal,
                to_json(&f.recipe)?,
                to_json(&f.permissions)?,
                f.max_workers,
                f.budget_usd,
                f.status.as_str(),
                f.next_decision_seq,
                stamp,
                f.delivery_mode.as_str(),
                f.integration_branch,
                f.pr_number,
                f.pr_url,
            ],
            read_factory,
        )
    }

    pub fn get_factory(&self, id: &str) -> rusqlite::Result<Option<Factory>> {
        self.conn
            .query_row(
                &format!("SELECT {FACTORY_COLUMNS} FROM factories WHERE id = ?1"),
                [id],
                read_factory,
            )
            .optional()
    }

    pub fn get_factory_by_lead_workspace(
        &self,
        workspace_id: &str,
    ) -> rusqlite::Result<Option<Factory>> {
        self.conn
            .query_row(
                &format!("SELECT {FACTORY_COLUMNS} FROM factories WHERE lead_workspace_id = ?1"),
                [workspace_id],
                read_factory,
            )
            .optional()
    }

    /// Every factory, oldest first.
    pub fn list_factories(&self) -> rusqlite::Result<Vec<Factory>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {FACTORY_COLUMNS} FROM factories ORDER BY created_at, id"
        ))?;
        collect_known("factories", stmt.query_map([], read_factory)?)
    }

    /// Overwrite a factory's mutable fields and stamp `updated_at`. Ids,
    /// `created_at` and `next_decision_seq` (owned by
    /// [`Database::insert_factory_event`]) are not written. Returns the
    /// stored row, or `None` if it does not exist.
    pub fn update_factory(&self, f: &Factory) -> rusqlite::Result<Option<Factory>> {
        self.conn
            .query_row(
                &format!(
                    "UPDATE factories SET lead_session_id = ?2, name = ?3, goal = ?4,
                        recipe_json = ?5, permissions_json = ?6, max_workers = ?7,
                        budget_usd = ?8, status = ?9, updated_at = ?10
                     WHERE id = ?1 RETURNING {FACTORY_COLUMNS}"
                ),
                params![
                    f.id,
                    f.lead_session_id,
                    f.name,
                    f.goal,
                    to_json(&f.recipe)?,
                    to_json(&f.permissions)?,
                    f.max_workers,
                    f.budget_usd,
                    f.status.as_str(),
                    now(),
                ],
                read_factory,
            )
            .optional()
    }

    // ----- tasks -----

    /// Insert a task and return the stored row. `created_at` and
    /// `updated_at` are stamped here; the struct's values are ignored.
    pub fn insert_factory_task(&self, t: &FactoryTask) -> rusqlite::Result<FactoryTask> {
        let stamp = now();
        self.conn.query_row(
            &format!(
                "INSERT INTO factory_tasks ({TASK_COLUMNS})
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16,
                         ?17, ?18, ?18, ?19, ?20)
                 RETURNING {TASK_COLUMNS}"
            ),
            params![
                t.id,
                t.factory_id,
                t.title,
                t.spec,
                to_json(&t.acceptance)?,
                t.out_of_scope,
                t.stage.as_str(),
                t.blocked_reason,
                t.risk.as_str(),
                to_json(&t.depends_on)?,
                to_json(&t.hot_files)?,
                t.workspace_id,
                t.issue_number,
                t.issue_url,
                t.pr_number,
                t.pr_url,
                t.sort_order,
                stamp,
                t.implement_role,
                t.review_role,
            ],
            read_task,
        )
    }

    pub fn get_factory_task(&self, id: &str) -> rusqlite::Result<Option<FactoryTask>> {
        self.conn
            .query_row(
                &format!("SELECT {TASK_COLUMNS} FROM factory_tasks WHERE id = ?1"),
                [id],
                read_task,
            )
            .optional()
    }

    /// A factory's tasks in board order.
    pub fn list_factory_tasks(&self, factory_id: &str) -> rusqlite::Result<Vec<FactoryTask>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {TASK_COLUMNS} FROM factory_tasks WHERE factory_id = ?1
             ORDER BY sort_order, created_at, id"
        ))?;
        collect_known("factory_tasks", stmt.query_map([factory_id], read_task)?)
    }

    /// Overwrite a task's mutable fields and stamp `updated_at`.
    pub fn update_factory_task(&self, t: &FactoryTask) -> rusqlite::Result<Option<FactoryTask>> {
        self.conn
            .query_row(
                &format!(
                    "UPDATE factory_tasks SET title = ?2, spec = ?3, acceptance_json = ?4,
                        out_of_scope = ?5, stage = ?6, blocked_reason = ?7, risk = ?8,
                        depends_on_json = ?9, hot_files_json = ?10, workspace_id = ?11,
                        issue_number = ?12, issue_url = ?13, pr_number = ?14, pr_url = ?15,
                        sort_order = ?16, updated_at = ?17, implement_role = ?18, review_role = ?19
                     WHERE id = ?1 RETURNING {TASK_COLUMNS}"
                ),
                params![
                    t.id,
                    t.title,
                    t.spec,
                    to_json(&t.acceptance)?,
                    t.out_of_scope,
                    t.stage.as_str(),
                    t.blocked_reason,
                    t.risk.as_str(),
                    to_json(&t.depends_on)?,
                    to_json(&t.hot_files)?,
                    t.workspace_id,
                    t.issue_number,
                    t.issue_url,
                    t.pr_number,
                    t.pr_url,
                    t.sort_order,
                    now(),
                    t.implement_role,
                    t.review_role,
                ],
                read_task,
            )
            .optional()
    }

    // ----- runs -----

    /// Insert a run and return the stored row. `created_at` is stamped
    /// here; the struct's value is ignored.
    pub fn insert_factory_run(&self, r: &FactoryRun) -> rusqlite::Result<FactoryRun> {
        self.conn.query_row(
            &format!(
                "INSERT INTO factory_runs ({RUN_COLUMNS})
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16,
                         ?17, ?18, ?19, ?20, ?21)
                 RETURNING {RUN_COLUMNS}"
            ),
            params![
                r.id,
                r.factory_id,
                r.task_id,
                r.role,
                r.role_kind.as_str(),
                r.parent_run_id,
                r.workspace_id,
                r.chat_session_id,
                r.backend_id,
                r.model,
                r.effort,
                r.permission,
                r.status.as_str(),
                r.choice_reason,
                r.deadline_at,
                opt_to_json(r.report.as_ref())?,
                r.error,
                r.started_at,
                r.finished_at,
                now(),
                r.last_activity_at,
            ],
            read_run,
        )
    }

    pub fn get_factory_run(&self, id: &str) -> rusqlite::Result<Option<FactoryRun>> {
        self.conn
            .query_row(
                &format!("SELECT {RUN_COLUMNS} FROM factory_runs WHERE id = ?1"),
                [id],
                read_run,
            )
            .optional()
    }

    /// A factory's runs, oldest first.
    pub fn list_factory_runs(&self, factory_id: &str) -> rusqlite::Result<Vec<FactoryRun>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {RUN_COLUMNS} FROM factory_runs WHERE factory_id = ?1
             ORDER BY created_at, rowid"
        ))?;
        collect_known("factory_runs", stmt.query_map([factory_id], read_run)?)
    }

    /// The run bound to a chat session, if any.
    pub fn get_factory_run_for_session(
        &self,
        chat_session_id: &str,
    ) -> rusqlite::Result<Option<FactoryRun>> {
        self.conn
            .query_row(
                &format!(
                    "SELECT {RUN_COLUMNS} FROM factory_runs WHERE chat_session_id = ?1
                     ORDER BY created_at DESC, rowid DESC LIMIT 1"
                ),
                [chat_session_id],
                read_run,
            )
            .optional()
    }

    /// Overwrite a run's mutable fields (everything but id, factory, task,
    /// role, `created_at` and `last_activity_at`, which only moves forward
    /// through `touch_factory_run_activity`).
    pub fn update_factory_run(&self, r: &FactoryRun) -> rusqlite::Result<Option<FactoryRun>> {
        self.conn
            .query_row(
                &format!(
                    "UPDATE factory_runs SET parent_run_id = ?2, workspace_id = ?3,
                        chat_session_id = ?4, backend_id = ?5, model = ?6, effort = ?7,
                        permission = ?8, status = ?9, choice_reason = ?10, deadline_at = ?11,
                        report_json = ?12, error = ?13, started_at = ?14, finished_at = ?15
                     WHERE id = ?1 RETURNING {RUN_COLUMNS}"
                ),
                params![
                    r.id,
                    r.parent_run_id,
                    r.workspace_id,
                    r.chat_session_id,
                    r.backend_id,
                    r.model,
                    r.effort,
                    r.permission,
                    r.status.as_str(),
                    r.choice_reason,
                    r.deadline_at,
                    opt_to_json(r.report.as_ref())?,
                    r.error,
                    r.started_at,
                    r.finished_at,
                ],
                read_run,
            )
            .optional()
    }

    // ----- events -----

    /// Append an event. Opens its own IMMEDIATE transaction, so it must not
    /// be called while another transaction is open on this connection.
    /// A `Decision` gets the factory's next decision number
    /// (allocated in the same write transaction, so two concurrent decisions
    /// never share a number); every other kind stores a NULL `seq`.
    pub fn insert_factory_event(
        &self,
        factory_id: &str,
        task_id: Option<&str>,
        run_id: Option<&str>,
        kind: FactoryEventKind,
        body: &str,
        data: Option<&serde_json::Value>,
    ) -> rusqlite::Result<FactoryEvent> {
        let tx = Transaction::new_unchecked(&self.conn, TransactionBehavior::Immediate)?;
        let event = insert_event_in(&tx, factory_id, task_id, run_id, kind, body, data)?;
        tx.commit()?;
        Ok(event)
    }

    /// A factory's most recent [`DEFAULT_FACTORY_EVENT_LIMIT`] events, in
    /// append order.
    pub fn list_factory_events(&self, factory_id: &str) -> rusqlite::Result<Vec<FactoryEvent>> {
        self.list_factory_events_page(factory_id, None, DEFAULT_FACTORY_EVENT_LIMIT)
    }

    /// One page of a factory's events, in append order (ascending id).
    /// With `after_id`, the first `limit` events whose id is greater (to
    /// follow the log); without it, the last `limit` events.
    pub fn list_factory_events_page(
        &self,
        factory_id: &str,
        after_id: Option<i64>,
        limit: u32,
    ) -> rusqlite::Result<Vec<FactoryEvent>> {
        let sql = match after_id {
            Some(_) => format!(
                "SELECT {EVENT_COLUMNS} FROM factory_events
                 WHERE factory_id = ?1 AND id > ?2 ORDER BY id LIMIT ?3"
            ),
            None => format!(
                "SELECT {EVENT_COLUMNS} FROM (
                    SELECT {EVENT_COLUMNS} FROM factory_events
                    WHERE factory_id = ?1 AND ?2 IS NULL ORDER BY id DESC LIMIT ?3
                 ) ORDER BY id"
            ),
        };
        let mut stmt = self.conn.prepare(&sql)?;
        collect_known(
            "factory_events",
            stmt.query_map(params![factory_id, after_id, limit], read_event)?,
        )
    }

    // ----- leases (raw; policy lives in crate::factory::leases) -----

    /// Insert a lease row. Returns `false`, writing nothing, when the
    /// `(kind, resource)` is already held by any run.
    pub fn insert_factory_lease(&self, lease: &FactoryLease) -> rusqlite::Result<bool> {
        let inserted = self.conn.execute(
            &format!(
                "INSERT INTO factory_leases ({LEASE_COLUMNS}) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(kind, resource) DO NOTHING"
            ),
            params![
                lease.kind.as_str(),
                lease.resource,
                lease.factory_id,
                lease.run_id,
                lease.acquired_at,
            ],
        )?;
        Ok(inserted > 0)
    }

    /// Delete one lease. Returns whether a row was removed.
    pub fn delete_factory_lease(&self, kind: LeaseKind, resource: &str) -> rusqlite::Result<bool> {
        let deleted = self.conn.execute(
            "DELETE FROM factory_leases WHERE kind = ?1 AND resource = ?2",
            params![kind.as_str(), resource],
        )?;
        Ok(deleted > 0)
    }

    /// Delete every lease a run holds. Returns how many were removed.
    pub fn delete_factory_leases_for_run(&self, run_id: &str) -> rusqlite::Result<usize> {
        self.conn
            .execute("DELETE FROM factory_leases WHERE run_id = ?1", [run_id])
    }

    pub fn list_factory_leases(&self, factory_id: &str) -> rusqlite::Result<Vec<FactoryLease>> {
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {LEASE_COLUMNS} FROM factory_leases WHERE factory_id = ?1
             ORDER BY acquired_at, kind, resource"
        ))?;
        collect_known("factory_leases", stmt.query_map([factory_id], read_lease)?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::test_support::{make_workspace, setup_db_with_workspace};
    use crate::model::{
        FactoryPermissions, FactoryStatus, Recipe, RecipeRole, RoleKind, RunStatus, TaskRisk,
        TaskStage, TurnUsage,
    };

    const STAMP: &str = "caller-supplied-and-ignored";

    fn factory(id: &str, lead_ws: &str) -> Factory {
        Factory {
            id: id.into(),
            repository_id: "r1".into(),
            lead_workspace_id: lead_ws.into(),
            lead_session_id: Some("lead-session".into()),
            name: "Build factories".into(),
            goal: "Ship it".into(),
            recipe: Recipe {
                roles: vec![RecipeRole {
                    id: "implement".into(),
                    kind: RoleKind::Implement,
                    ..Default::default()
                }],
                guidance: "Prefer routine.".into(),
                workflow_lua: None,
            },
            permissions: FactoryPermissions {
                push_branches: true,
                ..Default::default()
            },
            max_workers: 3,
            budget_usd: Some(25.5),
            status: FactoryStatus::Active,
            next_decision_seq: 1,
            created_at: STAMP.into(),
            updated_at: STAMP.into(),
            delivery_mode: crate::model::DeliveryMode::PerTaskPr,
            integration_branch: None,
            pr_number: None,
            pr_url: None,
        }
    }

    /// Every field holds a value distinct from every other field of the
    /// same type, so a swapped column index cannot round-trip.
    fn task(id: &str, factory_id: &str, ws: Option<&str>) -> FactoryTask {
        FactoryTask {
            id: id.into(),
            factory_id: factory_id.into(),
            title: "Per-turn usage".into(),
            spec: "spec".into(),
            acceptance: vec!["a".into(), "b".into()],
            out_of_scope: "none".into(),
            stage: TaskStage::InFlight,
            blocked_reason: Some("waiting on t0".into()),
            risk: TaskRisk::Risky,
            depends_on: vec!["t0".into()],
            hot_files: vec!["src/lib.rs".into()],
            workspace_id: ws.map(Into::into),
            issue_number: Some(12),
            issue_url: Some("https://example.test/issues/12".into()),
            pr_number: Some(34),
            pr_url: Some("https://example.test/pull/34".into()),
            implement_role: Some("implement-risky".into()),
            review_role: Some("review".into()),
            sort_order: 2,
            created_at: STAMP.into(),
            updated_at: STAMP.into(),
        }
    }

    /// Every optional field empty.
    fn bare_task(id: &str, factory_id: &str) -> FactoryTask {
        FactoryTask {
            id: id.into(),
            factory_id: factory_id.into(),
            title: "Bare".into(),
            spec: String::new(),
            acceptance: vec![],
            out_of_scope: String::new(),
            stage: TaskStage::Backlog,
            blocked_reason: None,
            risk: TaskRisk::Routine,
            depends_on: vec![],
            hot_files: vec![],
            workspace_id: None,
            issue_number: None,
            issue_url: None,
            pr_number: None,
            pr_url: None,
            implement_role: None,
            review_role: None,
            sort_order: 0,
            created_at: STAMP.into(),
            updated_at: STAMP.into(),
        }
    }

    fn run(id: &str, factory_id: &str, task_id: Option<&str>, ws: Option<&str>) -> FactoryRun {
        FactoryRun {
            id: id.into(),
            factory_id: factory_id.into(),
            task_id: task_id.map(Into::into),
            role: "implement".into(),
            role_kind: RoleKind::Implement,
            parent_run_id: Some(format!("parent-of-{id}")),
            workspace_id: ws.map(Into::into),
            chat_session_id: Some(format!("session-{id}")),
            backend_id: Some("anthropic".into()),
            model: Some("opus".into()),
            effort: Some("high".into()),
            permission: Some("full".into()),
            status: RunStatus::Running,
            choice_reason: Some("risky".into()),
            deadline_at: Some("2026-11-25T00:45:00Z".into()),
            report: Some(serde_json::json!({"status": "completed"})),
            error: Some("boom".into()),
            started_at: Some("2026-11-25T00:00:02Z".into()),
            finished_at: Some("2026-11-25T00:30:00Z".into()),
            created_at: STAMP.into(),
            last_activity_at: Some("2026-11-25T00:10:00.000000Z".into()),
        }
    }

    /// Every optional field empty.
    fn bare_run(id: &str, factory_id: &str) -> FactoryRun {
        FactoryRun {
            id: id.into(),
            factory_id: factory_id.into(),
            task_id: None,
            role: "lead".into(),
            role_kind: RoleKind::Lead,
            parent_run_id: None,
            workspace_id: None,
            chat_session_id: None,
            backend_id: None,
            model: None,
            effort: None,
            permission: None,
            status: RunStatus::Queued,
            choice_reason: None,
            deadline_at: None,
            report: None,
            error: None,
            started_at: None,
            finished_at: None,
            created_at: STAMP.into(),
            last_activity_at: None,
        }
    }

    fn lease(kind: LeaseKind, resource: &str, run_id: &str) -> FactoryLease {
        FactoryLease {
            kind,
            resource: resource.into(),
            factory_id: "f1".into(),
            run_id: run_id.into(),
            acquired_at: "2026-11-25T00:00:03Z".into(),
        }
    }

    fn count(db: &Database, table: &str) -> i64 {
        db.conn
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap()
    }

    /// A lead workspace `w1` with factory `f1`, plus a worker workspace `w2`
    /// holding task `t1` and run `run1`.
    fn seeded() -> Database {
        let db = setup_db_with_workspace();
        db.insert_workspace(&make_workspace("w2", "r1", "worker"))
            .unwrap();
        db.insert_factory(&factory("f1", "w1")).unwrap();
        db.insert_factory_task(&task("t1", "f1", Some("w2")))
            .unwrap();
        db.insert_factory_run(&run("run1", "f1", Some("t1"), Some("w2")))
            .unwrap();
        db
    }

    fn index_names(db: &Database, table: &str) -> Vec<String> {
        let mut stmt = db
            .conn
            .prepare(
                "SELECT name FROM sqlite_master WHERE type = 'index' AND tbl_name = ?1
                 AND name NOT LIKE 'sqlite_autoindex_%' ORDER BY name",
            )
            .unwrap();
        stmt.query_map([table], |r| r.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    #[test]
    fn migrations_create_factory_and_turn_usage_tables_on_a_fresh_db() {
        let db = Database::open_in_memory().unwrap();
        for table in [
            "turn_usage",
            "factories",
            "factory_tasks",
            "factory_runs",
            "factory_leases",
            "factory_events",
        ] {
            let exists: bool = db
                .conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
                    [table],
                    |r| r.get(0),
                )
                .unwrap();
            assert!(exists, "missing table {table}");
        }
    }

    #[test]
    fn migrations_create_every_factory_and_turn_usage_index() {
        let db = Database::open_in_memory().unwrap();
        let expected: [(&str, &[&str]); 6] = [
            (
                "turn_usage",
                &[
                    "idx_turn_usage_created_at",
                    "idx_turn_usage_session",
                    "idx_turn_usage_workspace",
                ],
            ),
            ("factories", &[]),
            (
                "factory_tasks",
                &["idx_factory_tasks_factory", "idx_factory_tasks_workspace"],
            ),
            (
                "factory_runs",
                &[
                    "idx_factory_runs_factory",
                    "idx_factory_runs_session",
                    "idx_factory_runs_status",
                    "idx_factory_runs_task",
                ],
            ),
            ("factory_leases", &["idx_factory_leases_run"]),
            (
                "factory_events",
                &[
                    "idx_factory_events_abandoned_session",
                    "idx_factory_events_factory",
                ],
            ),
        ];
        for (table, names) in expected {
            assert_eq!(index_names(&db, table), names, "indexes on {table}");
        }
    }

    // ----- SQL defaults: insert only the NOT NULL columns without a
    // default, read back through the typed getters. -----

    #[test]
    fn factories_column_defaults() {
        let db = setup_db_with_workspace();
        db.conn
            .execute(
                "INSERT INTO factories (id, repository_id, lead_workspace_id, name, recipe_json,
                    created_at, updated_at)
                 VALUES ('f1', 'r1', 'w1', 'F', '{\"roles\":[]}', 'c', 'u')",
                [],
            )
            .unwrap();
        let expected = Factory {
            id: "f1".into(),
            repository_id: "r1".into(),
            lead_workspace_id: "w1".into(),
            lead_session_id: None,
            name: "F".into(),
            goal: String::new(),
            recipe: Recipe::default(),
            permissions: FactoryPermissions::default(),
            max_workers: 3,
            budget_usd: None,
            status: FactoryStatus::Active,
            next_decision_seq: 1,
            created_at: "c".into(),
            updated_at: "u".into(),
            delivery_mode: crate::model::DeliveryMode::PerTaskPr,
            integration_branch: None,
            pr_number: None,
            pr_url: None,
        };
        assert_eq!(db.get_factory("f1").unwrap(), Some(expected));
    }

    #[test]
    fn factory_tasks_column_defaults() {
        let db = seeded();
        db.conn
            .execute(
                "INSERT INTO factory_tasks (id, factory_id, title, created_at, updated_at)
                 VALUES ('t9', 'f1', 'Bare', 'c', 'u')",
                [],
            )
            .unwrap();
        let expected = FactoryTask {
            created_at: "c".into(),
            updated_at: "u".into(),
            ..bare_task("t9", "f1")
        };
        assert_eq!(db.get_factory_task("t9").unwrap(), Some(expected));
    }

    #[test]
    fn factory_runs_column_defaults() {
        let db = seeded();
        db.conn
            .execute(
                "INSERT INTO factory_runs (id, factory_id, role, role_kind, created_at)
                 VALUES ('r9', 'f1', 'lead', 'lead', 'c')",
                [],
            )
            .unwrap();
        let expected = FactoryRun {
            created_at: "c".into(),
            ..bare_run("r9", "f1")
        };
        assert_eq!(db.get_factory_run("r9").unwrap(), Some(expected));
    }

    #[test]
    fn factory_events_column_defaults() {
        let db = seeded();
        db.conn
            .execute(
                "INSERT INTO factory_events (factory_id, kind, created_at) VALUES ('f1', 'note', 'c')",
                [],
            )
            .unwrap();
        let events = db.list_factory_events("f1").unwrap();
        assert_eq!(
            events,
            vec![FactoryEvent {
                id: events[0].id,
                factory_id: "f1".into(),
                task_id: None,
                run_id: None,
                kind: FactoryEventKind::Note,
                seq: None,
                body: String::new(),
                data: None,
                created_at: "c".into(),
            }]
        );
    }

    // factory_leases has no defaulted columns: every column is NOT NULL
    // without a default, so its round-trip test covers it.

    #[test]
    fn turn_usage_column_defaults() {
        let db = Database::open_in_memory().unwrap();
        db.conn
            .execute(
                "INSERT INTO turn_usage (message_id, chat_session_id, workspace_id, created_at)
                 VALUES ('m1', 's1', 'w1', 'c')",
                [],
            )
            .unwrap();
        let expected = TurnUsage {
            message_id: "m1".into(),
            chat_session_id: "s1".into(),
            workspace_id: "w1".into(),
            repository_id: None,
            backend_id: None,
            backend_kind: None,
            harness: None,
            model: None,
            effort: None,
            input_tokens: None,
            output_tokens: None,
            cache_read_tokens: None,
            cache_creation_tokens: None,
            subagent_tokens: None,
            cost_usd: None,
            cost_source: None,
            duration_ms: None,
            created_at: "c".into(),
        };
        assert_eq!(db.get_turn_usage("m1").unwrap(), Some(expected));
    }

    #[test]
    fn inserts_stamp_created_at_in_the_db_format() {
        let db = seeded();
        let f = db.get_factory("f1").unwrap().unwrap();
        let t = db.get_factory_task("t1").unwrap().unwrap();
        let r = db.get_factory_run("run1").unwrap().unwrap();
        let e = db
            .insert_factory_event("f1", None, None, FactoryEventKind::Note, "", None)
            .unwrap();
        for stamp in [
            &f.created_at,
            &f.updated_at,
            &t.created_at,
            &t.updated_at,
            &r.created_at,
            &e.created_at,
        ] {
            assert_ne!(stamp, STAMP);
            assert!(
                chrono::DateTime::parse_from_rfc3339(stamp).is_ok(),
                "{stamp}"
            );
            assert_eq!(stamp.len(), e.created_at.len(), "{stamp}");
        }
        assert_eq!(f.created_at, f.updated_at);
        assert_eq!(t.created_at, t.updated_at);
    }

    #[test]
    fn factory_round_trips_and_updates_every_mutable_field() {
        let db = setup_db_with_workspace();
        let stored = db.insert_factory(&factory("f1", "w1")).unwrap();
        let expected = Factory {
            created_at: stored.created_at.clone(),
            updated_at: stored.updated_at.clone(),
            ..factory("f1", "w1")
        };
        assert_eq!(stored, expected);
        assert_eq!(db.get_factory("f1").unwrap(), Some(expected.clone()));
        assert_eq!(
            db.get_factory_by_lead_workspace("w1").unwrap(),
            Some(expected.clone())
        );
        assert_eq!(db.list_factories().unwrap(), vec![expected.clone()]);
        assert!(db.get_factory("nope").unwrap().is_none());

        let changed = Factory {
            // Not mutable through update: ignored.
            repository_id: "other-repo".into(),
            lead_workspace_id: "other-ws".into(),
            next_decision_seq: 99,
            created_at: "other-created".into(),
            updated_at: "other-updated".into(),
            // Mutable: every one changed.
            lead_session_id: Some("new-lead-session".into()),
            name: "Renamed".into(),
            goal: "New goal".into(),
            recipe: Recipe {
                roles: vec![],
                guidance: "New guidance".into(),
                workflow_lua: None,
            },
            permissions: FactoryPermissions {
                push_branches: false,
                open_prs: true,
                mark_ready: true,
                merge_after_approval: true,
                auto_approve_tasks: true,
            },
            max_workers: 7,
            budget_usd: Some(99.25),
            status: FactoryStatus::Paused,
            ..expected.clone()
        };
        let updated = db.update_factory(&changed).unwrap().unwrap();
        let want = Factory {
            repository_id: expected.repository_id.clone(),
            lead_workspace_id: expected.lead_workspace_id.clone(),
            next_decision_seq: expected.next_decision_seq,
            created_at: expected.created_at.clone(),
            updated_at: updated.updated_at.clone(),
            ..changed.clone()
        };
        assert_eq!(updated, want);
        assert!(updated.updated_at >= expected.updated_at);
        assert_eq!(db.get_factory("f1").unwrap(), Some(want.clone()));

        let cleared = Factory {
            lead_session_id: None,
            budget_usd: None,
            ..want.clone()
        };
        let updated = db.update_factory(&cleared).unwrap().unwrap();
        assert_eq!(
            updated,
            Factory {
                updated_at: updated.updated_at.clone(),
                ..cleared
            }
        );
        assert!(db.update_factory(&factory("nope", "w1")).unwrap().is_none());
    }

    #[test]
    fn one_factory_per_lead_workspace() {
        let db = setup_db_with_workspace();
        db.insert_factory(&factory("f1", "w1")).unwrap();
        assert!(db.insert_factory(&factory("f2", "w1")).is_err());
    }

    #[test]
    fn factory_task_round_trips_and_updates_every_mutable_field() {
        let db = seeded();
        let t1 = db.get_factory_task("t1").unwrap().unwrap();
        assert_eq!(
            t1,
            FactoryTask {
                created_at: t1.created_at.clone(),
                updated_at: t1.updated_at.clone(),
                ..task("t1", "f1", Some("w2"))
            }
        );
        let bare = db.insert_factory_task(&bare_task("t2", "f1")).unwrap();
        assert_eq!(
            bare,
            FactoryTask {
                created_at: bare.created_at.clone(),
                updated_at: bare.updated_at.clone(),
                ..bare_task("t2", "f1")
            }
        );
        assert_eq!(db.get_factory_task("t2").unwrap(), Some(bare.clone()));
        // Board order: sort_order first (bare is 0, t1 is 2).
        assert_eq!(db.list_factory_tasks("f1").unwrap(), vec![bare, t1.clone()]);

        let changed = FactoryTask {
            // Not mutable through update: ignored.
            factory_id: "other-factory".into(),
            created_at: "other-created".into(),
            updated_at: "other-updated".into(),
            // Mutable: every one changed.
            title: "New title".into(),
            spec: "new spec".into(),
            acceptance: vec!["c".into()],
            out_of_scope: "new out of scope".into(),
            stage: TaskStage::AwaitingApproval,
            blocked_reason: Some("new blocker".into()),
            risk: TaskRisk::Routine,
            depends_on: vec!["t7".into(), "t8".into()],
            hot_files: vec!["src/main.rs".into()],
            workspace_id: Some("w1".into()),
            issue_number: Some(56),
            issue_url: Some("https://example.test/issues/56".into()),
            pr_number: Some(78),
            pr_url: Some("https://example.test/pull/78".into()),
            implement_role: Some("implement-routine".into()),
            review_role: Some("review-panel".into()),
            sort_order: 9,
            ..t1.clone()
        };
        let updated = db.update_factory_task(&changed).unwrap().unwrap();
        let want = FactoryTask {
            factory_id: t1.factory_id.clone(),
            created_at: t1.created_at.clone(),
            updated_at: updated.updated_at.clone(),
            ..changed
        };
        assert_eq!(updated, want);
        assert_eq!(db.get_factory_task("t1").unwrap(), Some(want.clone()));

        let cleared = FactoryTask {
            updated_at: String::new(),
            ..bare_task("t1", "f1")
        };
        let updated = db.update_factory_task(&cleared).unwrap().unwrap();
        assert_eq!(
            updated,
            FactoryTask {
                created_at: t1.created_at.clone(),
                updated_at: updated.updated_at.clone(),
                ..bare_task("t1", "f1")
            }
        );
        assert!(
            db.update_factory_task(&task("nope", "f1", None))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn factory_run_round_trips_and_updates_every_mutable_field() {
        let db = seeded();
        let r1 = db.get_factory_run("run1").unwrap().unwrap();
        assert_eq!(
            r1,
            FactoryRun {
                created_at: r1.created_at.clone(),
                ..run("run1", "f1", Some("t1"), Some("w2"))
            }
        );
        assert_eq!(
            db.get_factory_run_for_session("session-run1").unwrap(),
            Some(r1.clone())
        );
        let bare = db.insert_factory_run(&bare_run("lead", "f1")).unwrap();
        assert_eq!(
            bare,
            FactoryRun {
                created_at: bare.created_at.clone(),
                ..bare_run("lead", "f1")
            }
        );
        assert_eq!(db.get_factory_run("lead").unwrap(), Some(bare.clone()));
        assert_eq!(db.list_factory_runs("f1").unwrap(), vec![r1.clone(), bare]);

        let changed = FactoryRun {
            // Not mutable through update: ignored.
            factory_id: "other-factory".into(),
            task_id: None,
            role: "other-role".into(),
            role_kind: RoleKind::Review,
            created_at: "other-created".into(),
            // Only moves forward through touch_factory_run_activity.
            last_activity_at: Some("2099-01-01T00:00:00.000000Z".into()),
            // Mutable: every one changed.
            parent_run_id: Some("new-parent".into()),
            workspace_id: Some("w9".into()),
            chat_session_id: Some("new-session".into()),
            backend_id: Some("codex_native".into()),
            model: Some("gpt".into()),
            effort: Some("low".into()),
            permission: Some("review".into()),
            status: RunStatus::TimedOut,
            choice_reason: Some("new reason".into()),
            deadline_at: Some("2026-11-26T00:00:00Z".into()),
            report: Some(serde_json::json!({"verdict": "approve"})),
            error: Some("new error".into()),
            started_at: Some("2026-11-26T00:00:01Z".into()),
            finished_at: Some("2026-11-26T00:00:02Z".into()),
            ..r1.clone()
        };
        let updated = db.update_factory_run(&changed).unwrap().unwrap();
        let want = FactoryRun {
            factory_id: r1.factory_id.clone(),
            task_id: r1.task_id.clone(),
            role: r1.role.clone(),
            role_kind: r1.role_kind,
            created_at: r1.created_at.clone(),
            last_activity_at: r1.last_activity_at.clone(),
            ..changed
        };
        assert_eq!(updated, want);
        assert_eq!(db.get_factory_run("run1").unwrap(), Some(want));

        let cleared = FactoryRun {
            id: "run1".into(),
            ..bare_run("x", "f1")
        };
        let updated = db.update_factory_run(&cleared).unwrap().unwrap();
        assert_eq!(
            updated,
            FactoryRun {
                factory_id: r1.factory_id.clone(),
                task_id: r1.task_id.clone(),
                role: r1.role.clone(),
                role_kind: r1.role_kind,
                created_at: r1.created_at.clone(),
                last_activity_at: r1.last_activity_at.clone(),
                ..cleared
            }
        );
        assert!(
            db.update_factory_run(&bare_run("nope", "f1"))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn factory_lease_round_trips_and_conflicts_on_kind_and_resource() {
        let db = seeded();
        db.insert_factory_run(&run("run2", "f1", Some("t1"), None))
            .unwrap();
        let held = lease(LeaseKind::HotFile, "r1:src/lib.rs", "run1");
        assert!(db.insert_factory_lease(&held).unwrap());
        assert!(
            !db.insert_factory_lease(&lease(LeaseKind::HotFile, "r1:src/lib.rs", "run2"))
                .unwrap()
        );
        assert!(
            db.insert_factory_lease(&lease(LeaseKind::Task, "r1:src/lib.rs", "run2"))
                .unwrap()
        );
        assert_eq!(db.list_factory_leases("f1").unwrap()[0], held);
        assert!(
            db.delete_factory_lease(LeaseKind::HotFile, "r1:src/lib.rs")
                .unwrap()
        );
        assert!(
            !db.delete_factory_lease(LeaseKind::HotFile, "r1:src/lib.rs")
                .unwrap()
        );
        assert_eq!(db.delete_factory_leases_for_run("run2").unwrap(), 1);
        assert!(db.list_factory_leases("f1").unwrap().is_empty());
    }

    #[test]
    fn factory_event_round_trips() {
        let db = seeded();
        let data = serde_json::json!({"from": "backlog", "to": "in_flight"});
        let e = db
            .insert_factory_event(
                "f1",
                Some("t1"),
                Some("run1"),
                FactoryEventKind::StageChanged,
                "moved",
                Some(&data),
            )
            .unwrap();
        assert_eq!(e.seq, None);
        assert_eq!(e.data.as_ref(), Some(&data));
        assert_eq!(db.list_factory_events("f1").unwrap(), vec![e]);
    }

    #[test]
    fn decisions_get_consecutive_numbers_and_other_events_none() {
        let db = seeded();
        let d1 = db
            .insert_factory_event("f1", None, None, FactoryEventKind::Decision, "D1", None)
            .unwrap();
        let note = db
            .insert_factory_event("f1", None, None, FactoryEventKind::Note, "n", None)
            .unwrap();
        let d2 = db
            .insert_factory_event("f1", None, None, FactoryEventKind::Decision, "D2", None)
            .unwrap();
        assert_eq!((d1.seq, note.seq, d2.seq), (Some(1), None, Some(2)));
        assert_eq!(db.get_factory("f1").unwrap().unwrap().next_decision_seq, 3);
    }

    #[test]
    fn a_decision_for_a_missing_factory_writes_nothing() {
        let db = seeded();
        assert!(
            db.insert_factory_event("nope", None, None, FactoryEventKind::Decision, "", None)
                .is_err()
        );
        assert_eq!(count(&db, "factory_events"), 0);
    }

    #[test]
    fn unknown_stored_enum_values_are_errors_not_coerced() {
        let db = seeded();
        db.conn
            .execute(
                "UPDATE factory_tasks SET stage = 'limbo' WHERE id = 't1'",
                [],
            )
            .unwrap();
        assert!(matches!(
            db.get_factory_task("t1"),
            Err(rusqlite::Error::FromSqlConversionFailure(6, _, _))
        ));
    }

    #[test]
    fn deleting_a_worker_workspace_unlinks_its_task_and_keeps_runs_and_usage() {
        let db = seeded();
        db.upsert_turn_usage(&TurnUsage {
            message_id: "m1".into(),
            chat_session_id: "session-run1".into(),
            workspace_id: "w2".into(),
            repository_id: Some("r1".into()),
            backend_id: None,
            backend_kind: None,
            harness: None,
            model: None,
            effort: None,
            input_tokens: Some(1),
            output_tokens: None,
            cache_read_tokens: None,
            cache_creation_tokens: None,
            subagent_tokens: None,
            cost_usd: None,
            cost_source: None,
            duration_ms: None,
            created_at: "2026-11-25T00:00:00Z".into(),
        })
        .unwrap();

        db.delete_workspace_with_summary("w2").unwrap();

        let t = db.get_factory_task("t1").unwrap().unwrap();
        assert_eq!(t.workspace_id, None);
        let r = db.get_factory_run("run1").unwrap().unwrap();
        assert_eq!(r.workspace_id.as_deref(), Some("w2"));
        assert_eq!(r.chat_session_id.as_deref(), Some("session-run1"));
        assert!(db.get_turn_usage("m1").unwrap().is_some());
        assert!(db.get_factory("f1").unwrap().is_some());
    }

    #[test]
    fn deleting_the_lead_workspace_removes_the_factory_and_everything_under_it() {
        let db = seeded();
        // The lead's own run has no task, so only the factory cascade reaches it.
        db.insert_factory_run(&run("lead", "f1", None, Some("w1")))
            .unwrap();
        db.insert_factory_lease(&lease(LeaseKind::Workspace, "w2", "run1"))
            .unwrap();
        db.insert_factory_event("f1", None, None, FactoryEventKind::Note, "n", None)
            .unwrap();
        // A second factory must be untouched.
        db.insert_workspace(&make_workspace("w3", "r1", "other-lead"))
            .unwrap();
        db.insert_factory(&factory("f2", "w3")).unwrap();
        db.insert_factory_task(&task("t9", "f2", None)).unwrap();

        // D27: a running factory's lead cannot be deleted at all; once the
        // factory has ended, deleting its lead cascades as before.
        assert!(db.delete_workspace_with_summary("w1").is_err());
        assert!(db.get_factory("f1").unwrap().is_some());
        db.conn()
            .execute(
                "UPDATE factories SET status = 'archived' WHERE id = 'f1'",
                [],
            )
            .unwrap();
        db.delete_workspace_with_summary("w1").unwrap();

        assert!(db.get_factory("f1").unwrap().is_none());
        assert!(db.list_factory_tasks("f1").unwrap().is_empty());
        assert!(db.list_factory_runs("f1").unwrap().is_empty());
        assert!(db.list_factory_leases("f1").unwrap().is_empty());
        assert!(db.list_factory_events("f1").unwrap().is_empty());
        assert_eq!(count(&db, "factory_leases"), 0);
        assert!(db.get_factory("f2").unwrap().is_some());
        assert_eq!(db.list_factory_tasks("f2").unwrap().len(), 1);
    }

    #[test]
    fn deleting_a_task_removes_its_runs_and_their_leases() {
        let db = seeded();
        db.insert_factory_run(&run("lead", "f1", None, Some("w1")))
            .unwrap();
        db.insert_factory_lease(&lease(LeaseKind::Task, "t1", "run1"))
            .unwrap();
        db.conn
            .execute("DELETE FROM factory_tasks WHERE id = 't1'", [])
            .unwrap();
        let ids: Vec<_> = db
            .list_factory_runs("f1")
            .unwrap()
            .into_iter()
            .map(|r| r.id)
            .collect();
        assert_eq!(ids, ["lead"]);
        assert!(db.list_factory_leases("f1").unwrap().is_empty());
    }

    #[test]
    fn concurrent_decisions_from_separate_connections_never_share_a_number() {
        const THREADS: i64 = 4;
        const EACH: i64 = 25;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("claudette.db");
        {
            let db = Database::open(&path).unwrap();
            db.insert_repository(&crate::db::test_support::make_repo("r1", "/tmp/r1", "r1"))
                .unwrap();
            db.insert_workspace(&make_workspace("w1", "r1", "lead"))
                .unwrap();
            db.insert_factory(&factory("f1", "w1")).unwrap();
        }
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(THREADS as usize));
        let handles: Vec<_> = (0..THREADS)
            .map(|_| {
                let path = path.clone();
                let barrier = barrier.clone();
                std::thread::spawn(move || {
                    let db = Database::open(&path).unwrap();
                    barrier.wait();
                    (0..EACH)
                        .map(|_| {
                            db.insert_factory_event(
                                "f1",
                                None,
                                None,
                                FactoryEventKind::Decision,
                                "",
                                None,
                            )
                            .unwrap()
                            .seq
                            .unwrap()
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        let mut seqs: Vec<i64> = handles
            .into_iter()
            .flat_map(|h| h.join().unwrap())
            .collect();
        seqs.sort_unstable();
        assert_eq!(seqs, (1..=THREADS * EACH).collect::<Vec<_>>());
        let db = Database::open(&path).unwrap();
        assert_eq!(
            db.get_factory("f1").unwrap().unwrap().next_decision_seq,
            THREADS * EACH + 1
        );
    }

    #[test]
    fn list_reads_skip_rows_a_newer_build_wrote_but_gets_still_fail() {
        let db = seeded();
        db.insert_factory_task(&task("t2", "f1", None)).unwrap();
        db.insert_factory_run(&run("run2", "f1", Some("t2"), None))
            .unwrap();
        db.insert_factory_lease(&lease(LeaseKind::Task, "t1", "run1"))
            .unwrap();
        db.insert_factory_lease(&lease(LeaseKind::Task, "t2", "run2"))
            .unwrap();
        let e1 = db
            .insert_factory_event("f1", None, None, FactoryEventKind::Note, "a", None)
            .unwrap();
        let e2 = db
            .insert_factory_event("f1", None, None, FactoryEventKind::Note, "b", None)
            .unwrap();
        db.insert_workspace(&make_workspace("w3", "r1", "lead-2"))
            .unwrap();
        db.insert_factory(&factory("f2", "w3")).unwrap();
        db.insert_workspace(&make_workspace("w4", "r1", "lead-3"))
            .unwrap();
        db.insert_factory(&factory("f3", "w4")).unwrap();
        db.insert_factory_task(&task("t3", "f1", None)).unwrap();
        // Rows a newer build wrote, with values this build does not know:
        // unknown enum strings in columns, and well-formed JSON that does
        // not fit this build's types (a recipe role kind, a typed list).
        for sql in [
            "UPDATE factories SET status = 'hibernating' WHERE id = 'f2'",
            r#"UPDATE factories SET recipe_json = '{"roles":[{"id":"q","kind":"qa"}]}' WHERE id = 'f3'"#,
            r#"UPDATE factory_tasks SET acceptance_json = '[{"text":"a"}]' WHERE id = 't3'"#,
            "UPDATE factory_tasks SET stage = 'limbo' WHERE id = 't2'",
            "UPDATE factory_runs SET role_kind = 'oracle' WHERE id = 'run2'",
            "UPDATE factory_leases SET kind = 'branch' WHERE resource = 't2'",
        ] {
            db.conn.execute(sql, []).unwrap();
        }
        db.conn
            .execute(
                "UPDATE factory_events SET kind = 'poll' WHERE id = ?1",
                [e2.id],
            )
            .unwrap();

        let ids = |v: Vec<String>| v;
        assert_eq!(
            ids(db
                .list_factories()
                .unwrap()
                .into_iter()
                .map(|f| f.id)
                .collect()),
            ["f1"]
        );
        assert_eq!(
            ids(db
                .list_factory_tasks("f1")
                .unwrap()
                .into_iter()
                .map(|t| t.id)
                .collect()),
            ["t1"]
        );
        assert_eq!(
            ids(db
                .list_factory_runs("f1")
                .unwrap()
                .into_iter()
                .map(|r| r.id)
                .collect()),
            ["run1"]
        );
        assert_eq!(db.list_factory_leases("f1").unwrap().len(), 1);
        let events: Vec<i64> = db
            .list_factory_events("f1")
            .unwrap()
            .into_iter()
            .map(|e| e.id)
            .collect();
        assert_eq!(events, [e1.id]);
        assert!(db.get_factory("f2").is_err());
        assert!(db.get_factory("f3").is_err());
        assert!(db.get_factory_task("t2").is_err());
        assert!(db.get_factory_task("t3").is_err());
        assert!(db.get_factory_run("run2").is_err());
        // Malformed JSON is corruption, not version skew: it still fails the
        // whole list.
        db.conn
            .execute(
                "UPDATE factory_tasks SET acceptance_json = 'oops' WHERE id = 't1'",
                [],
            )
            .unwrap();
        assert!(db.list_factory_tasks("f1").is_err());
    }

    #[test]
    fn events_page_by_cursor_and_default_to_the_most_recent() {
        let db = seeded();
        let ids: Vec<i64> = (0..7)
            .map(|i| {
                db.insert_factory_event(
                    "f1",
                    None,
                    None,
                    FactoryEventKind::Note,
                    &i.to_string(),
                    None,
                )
                .unwrap()
                .id
            })
            .collect();
        let page = |after: Option<i64>, limit: u32| -> Vec<i64> {
            db.list_factory_events_page("f1", after, limit)
                .unwrap()
                .into_iter()
                .map(|e| e.id)
                .collect()
        };
        assert_eq!(page(None, 3), ids[4..]);
        assert_eq!(page(Some(ids[1]), 3), ids[2..5]);
        assert_eq!(page(Some(ids[6]), 3), Vec::<i64>::new());
        assert_eq!(page(None, 100), ids);
        for _ in 0..DEFAULT_FACTORY_EVENT_LIMIT {
            db.insert_factory_event("f1", None, None, FactoryEventKind::Note, "", None)
                .unwrap();
        }
        let all = db.list_factory_events("f1").unwrap();
        assert_eq!(all.len(), DEFAULT_FACTORY_EVENT_LIMIT as usize);
        assert!(all.windows(2).all(|w| w[0].id < w[1].id));
        assert!(all.iter().all(|e| e.id > ids[6]));
    }
}
