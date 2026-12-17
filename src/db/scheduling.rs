use chrono::{DateTime, Utc};
use rusqlite::{OptionalExtension, params};

use crate::scheduling::{
    PAUSED_BY_USER_REASON, ScheduleTarget, ScheduledTask, ScheduledTaskKind, ScheduledTaskRun,
    ScheduledTaskUpdate, next_cron_run_utc, utc_now_rfc3339,
};

/// Runs kept per task; older history is pruned on insert.
const MAX_RUNS_PER_TASK: i64 = 50;

use super::Database;

struct ResolvedScheduleTarget {
    chat_session_id: Option<String>,
    workspace_id: Option<String>,
    repository_id: String,
    create_new_session: bool,
    create_new_workspace: bool,
}

impl Database {
    /// Resolve a [`ScheduleTarget`] into its stored columns. Reuse-mode
    /// derives workspace and repository from the session; new-session-mode
    /// derives repository from the workspace; new-workspace-mode stores the
    /// repository directly and leaves workspace and session NULL until fire
    /// time.
    fn resolve_schedule_target(
        &self,
        target: &ScheduleTarget,
    ) -> Result<ResolvedScheduleTarget, rusqlite::Error> {
        match target {
            ScheduleTarget::Session(session_id) => {
                let (workspace_id, repository_id) =
                    self.workspace_and_repo_for_chat_session(session_id)?;
                Ok(ResolvedScheduleTarget {
                    chat_session_id: Some(session_id.clone()),
                    workspace_id: Some(workspace_id),
                    repository_id,
                    create_new_session: false,
                    create_new_workspace: false,
                })
            }
            ScheduleTarget::NewSessionInWorkspace(workspace_id) => {
                // Mirror the implicit existence check the `Session` arm gets
                // from `workspace_and_repo_for_chat_session`: refuse to persist
                // a row whose workspace doesn't exist.
                let repository_id: String = self.conn.query_row(
                    "SELECT repository_id FROM workspaces WHERE id = ?1",
                    params![workspace_id],
                    |row| row.get(0),
                )?;
                Ok(ResolvedScheduleTarget {
                    chat_session_id: None,
                    workspace_id: Some(workspace_id.clone()),
                    repository_id,
                    create_new_session: true,
                    create_new_workspace: false,
                })
            }
            ScheduleTarget::NewWorkspaceInRepository(repository_id) => {
                let exists: bool = self.conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM repositories WHERE id = ?1)",
                    params![repository_id],
                    |row| row.get(0),
                )?;
                if !exists {
                    return Err(rusqlite::Error::QueryReturnedNoRows);
                }
                Ok(ResolvedScheduleTarget {
                    chat_session_id: None,
                    workspace_id: None,
                    repository_id: repository_id.clone(),
                    create_new_session: true,
                    create_new_workspace: true,
                })
            }
        }
    }

    pub fn create_agent_wakeup(
        &self,
        target: &ScheduleTarget,
        fire_at: DateTime<Utc>,
        prompt: &str,
        reason: Option<&str>,
        backend_id: Option<&str>,
        model: Option<&str>,
    ) -> Result<ScheduledTask, rusqlite::Error> {
        let resolved = self.resolve_schedule_target(target)?;
        let id = uuid::Uuid::new_v4().to_string();
        let now = utc_now_rfc3339();
        let fire_at = fire_at.to_rfc3339();
        self.conn.execute(
            "INSERT INTO agent_scheduled_tasks
                (id, chat_session_id, workspace_id, repository_id, create_new_session,
                 create_new_workspace, kind, prompt, reason, fire_at, recurring, enabled,
                 created_at, updated_at, next_fire_at, backend_id, model)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'wakeup', ?7, ?8, ?9, 0, 1, ?10, ?10, ?9, ?11, ?12)",
            params![
                id,
                resolved.chat_session_id,
                resolved.workspace_id,
                resolved.repository_id,
                resolved.create_new_session as i64,
                resolved.create_new_workspace as i64,
                prompt,
                reason,
                fire_at,
                now,
                backend_id.map(str::trim).filter(|s| !s.is_empty()),
                model.map(str::trim).filter(|s| !s.is_empty()),
            ],
        )?;
        self.get_agent_scheduled_task(&id)?
            .ok_or(rusqlite::Error::QueryReturnedNoRows)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create_agent_cron_task(
        &self,
        target: &ScheduleTarget,
        name: Option<&str>,
        cron_expr: &str,
        prompt: &str,
        recurring: bool,
        backend_id: Option<&str>,
        model: Option<&str>,
    ) -> Result<ScheduledTask, rusqlite::Error> {
        let resolved = self.resolve_schedule_target(target)?;
        let id = uuid::Uuid::new_v4().to_string();
        let now_dt = Utc::now();
        let next = next_cron_run_utc(cron_expr, now_dt).ok_or_else(|| {
            rusqlite::Error::InvalidParameterName(format!(
                "invalid cron expression or no fire time in next year: {cron_expr}"
            ))
        })?;
        let now = now_dt.to_rfc3339();
        let next = next.to_rfc3339();
        self.conn.execute(
            "INSERT INTO agent_scheduled_tasks
                (id, chat_session_id, workspace_id, repository_id, create_new_session,
                 create_new_workspace, kind, name, prompt, cron_expr, recurring, enabled,
                 created_at, updated_at, next_fire_at, backend_id, model)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'cron', ?7, ?8, ?9, ?10, 1, ?11, ?11, ?12, ?13, ?14)",
            params![
                id,
                resolved.chat_session_id,
                resolved.workspace_id,
                resolved.repository_id,
                resolved.create_new_session as i64,
                resolved.create_new_workspace as i64,
                name.filter(|s| !s.trim().is_empty()),
                prompt,
                cron_expr,
                if recurring { 1 } else { 0 },
                now,
                next,
                backend_id.map(str::trim).filter(|s| !s.is_empty()),
                model.map(str::trim).filter(|s| !s.is_empty()),
            ],
        )?;
        self.get_agent_scheduled_task(&id)?
            .ok_or(rusqlite::Error::QueryReturnedNoRows)
    }

    pub fn has_agent_scheduled_task_runs(&self, task_id: &str) -> Result<bool, rusqlite::Error> {
        self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM agent_scheduled_task_runs WHERE task_id = ?1)",
            params![task_id],
            |row| row.get(0),
        )
    }

    /// Edit a scheduled task that has not run yet (no `last_fired_at` and no
    /// recorded rows in `agent_scheduled_task_runs`). Recomputes `next_fire_at`
    /// when the task is armed; preserves `enabled = 0` / `next_fire_at = NULL`
    /// when paused.
    pub fn update_agent_scheduled_task(
        &self,
        id: &str,
        update: &ScheduledTaskUpdate<'_>,
    ) -> Result<ScheduledTask, String> {
        let existing = self
            .get_agent_scheduled_task(id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("scheduled routine not found: {id}"))?;
        if existing.last_fired_at.is_some()
            || self
                .has_agent_scheduled_task_runs(&existing.id)
                .map_err(|e| e.to_string())?
        {
            return Err("cannot edit a scheduled task that has already run".to_string());
        }

        let resolved = self
            .resolve_schedule_target(update.target)
            .map_err(|e| e.to_string())?;
        let now_dt = Utc::now();
        let now = now_dt.to_rfc3339();
        let (name, fire_at_str, cron_expr_str, recurring, next_fire_at) = match update.kind {
            ScheduledTaskKind::Wakeup => {
                let fire_at = update
                    .fire_at
                    .ok_or_else(|| "delay_seconds or fire_at is required".to_string())?;
                let fire_at_str = fire_at.to_rfc3339();
                let next = if existing.enabled {
                    Some(fire_at_str.clone())
                } else {
                    None
                };
                (None, Some(fire_at_str), None, false, next)
            }
            ScheduledTaskKind::Cron => {
                let expr = update
                    .cron_expr
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .ok_or_else(|| "cron_expr is required".to_string())?;
                let next_dt = next_cron_run_utc(expr, now_dt).ok_or_else(|| {
                    format!("invalid cron expression or no fire time in next year: {expr}")
                })?;
                let next = if existing.enabled {
                    Some(next_dt.to_rfc3339())
                } else {
                    None
                };
                (
                    update.name.map(str::trim).filter(|s| !s.is_empty()),
                    None,
                    Some(expr),
                    update.recurring,
                    next,
                )
            }
        };

        let updated = self
            .conn
            .execute(
                "UPDATE agent_scheduled_tasks
                 SET chat_session_id = ?2,
                     workspace_id = ?3,
                     repository_id = ?4,
                     create_new_session = ?5,
                     create_new_workspace = ?6,
                     kind = ?7,
                     name = ?8,
                     prompt = ?9,
                     fire_at = ?10,
                     cron_expr = ?11,
                     recurring = ?12,
                     next_fire_at = ?13,
                     backend_id = ?14,
                     model = ?15,
                     updated_at = ?16
                 WHERE id = ?1
                   AND last_fired_at IS NULL
                   AND NOT EXISTS (
                       SELECT 1 FROM agent_scheduled_task_runs WHERE task_id = ?1
                   )",
                params![
                    existing.id,
                    resolved.chat_session_id,
                    resolved.workspace_id,
                    resolved.repository_id,
                    resolved.create_new_session as i64,
                    resolved.create_new_workspace as i64,
                    update.kind.as_str(),
                    name,
                    update.prompt,
                    fire_at_str,
                    cron_expr_str,
                    if recurring { 1 } else { 0 },
                    next_fire_at,
                    update.backend_id.map(str::trim).filter(|s| !s.is_empty()),
                    update.model.map(str::trim).filter(|s| !s.is_empty()),
                    now,
                ],
            )
            .map_err(|e| e.to_string())?;
        if updated == 0 {
            return Err("cannot edit a scheduled task that has already run".to_string());
        }
        self.get_agent_scheduled_task(&existing.id)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("scheduled routine not found: {}", existing.id))
    }

    pub fn get_agent_scheduled_task(
        &self,
        id: &str,
    ) -> Result<Option<ScheduledTask>, rusqlite::Error> {
        self.conn
            .query_row(
                "SELECT id, chat_session_id, workspace_id, repository_id, create_new_session,
                        create_new_workspace, kind, name, prompt, reason, fire_at, cron_expr,
                        recurring, enabled, created_at, updated_at, last_fired_at, next_fire_at,
                        failure_count, last_failed_at, last_error, disabled_reason, backend_id,
                        model
                 FROM agent_scheduled_tasks
                 WHERE id = ?1",
                params![id],
                parse_scheduled_task_row,
            )
            .optional()
    }

    pub fn list_agent_scheduled_tasks(&self) -> Result<Vec<ScheduledTask>, rusqlite::Error> {
        let mut stmt = self.conn.prepare(
            "SELECT id, chat_session_id, workspace_id, repository_id, create_new_session,
                    create_new_workspace, kind, name, prompt, reason, fire_at, cron_expr,
                    recurring, enabled, created_at, updated_at, last_fired_at, next_fire_at,
                    failure_count, last_failed_at, last_error, disabled_reason, backend_id,
                    model
             FROM agent_scheduled_tasks
             ORDER BY enabled DESC, next_fire_at IS NULL, next_fire_at, created_at",
        )?;
        stmt.query_map([], parse_scheduled_task_row)?.collect()
    }

    pub fn list_agent_scheduled_tasks_for_chat_session(
        &self,
        chat_session_id: &str,
    ) -> Result<Vec<ScheduledTask>, rusqlite::Error> {
        let mut stmt = self.conn.prepare(
            "SELECT id, chat_session_id, workspace_id, repository_id, create_new_session,
                    create_new_workspace, kind, name, prompt, reason, fire_at, cron_expr,
                    recurring, enabled, created_at, updated_at, last_fired_at, next_fire_at,
                    failure_count, last_failed_at, last_error, disabled_reason, backend_id,
                    model
             FROM agent_scheduled_tasks
             WHERE chat_session_id = ?1
             ORDER BY enabled DESC, next_fire_at IS NULL, next_fire_at, created_at",
        )?;
        stmt.query_map(params![chat_session_id], parse_scheduled_task_row)?
            .collect()
    }

    /// Enabled tasks whose next fire is at or before `now`, on an active
    /// workspace with a worktree (or creating a new one). A sleeping
    /// workspace's task is due like any other: the fire wakes the workspace
    /// for the run (`claudette::ops::scheduled_wake`). Pausing the task is
    /// how to stop it.
    pub fn due_agent_scheduled_tasks(
        &self,
        now: DateTime<Utc>,
    ) -> Result<Vec<ScheduledTask>, rusqlite::Error> {
        let now = now.to_rfc3339();
        let mut stmt = self.conn.prepare(
            "SELECT t.id, t.chat_session_id, t.workspace_id, t.repository_id,
                    t.create_new_session, t.create_new_workspace, t.kind, t.name, t.prompt,
                    t.reason, t.fire_at, t.cron_expr, t.recurring, t.enabled, t.created_at,
                    t.updated_at, t.last_fired_at, t.next_fire_at, t.failure_count,
                    t.last_failed_at, t.last_error, t.disabled_reason, t.backend_id, t.model
             FROM agent_scheduled_tasks t
             JOIN repositories r ON r.id = t.repository_id
             LEFT JOIN workspaces w ON w.id = t.workspace_id
             WHERE t.enabled = 1
               AND t.next_fire_at IS NOT NULL
               AND t.next_fire_at <= ?1
               AND (
                   t.create_new_workspace = 1
                   OR (
                       w.id IS NOT NULL
                       AND w.status = 'active'
                       AND w.worktree_path IS NOT NULL
                       AND TRIM(w.worktree_path) <> ''
                   )
               )
             ORDER BY t.next_fire_at, t.created_at",
        )?;
        stmt.query_map(params![now], parse_scheduled_task_row)?
            .collect()
    }

    pub fn next_agent_schedule_fire_at(&self) -> Result<Option<String>, rusqlite::Error> {
        self.conn
            .query_row(
                "SELECT t.next_fire_at
                 FROM agent_scheduled_tasks t
                 JOIN repositories r ON r.id = t.repository_id
                 LEFT JOIN workspaces w ON w.id = t.workspace_id
                 WHERE t.enabled = 1
                   AND t.next_fire_at IS NOT NULL
                   AND (
                       t.create_new_workspace = 1
                       OR (
                           w.id IS NOT NULL
                           AND w.status = 'active'
                           AND w.worktree_path IS NOT NULL
                           AND TRIM(w.worktree_path) <> ''
                       )
                   )
                 ORDER BY t.next_fire_at
                 LIMIT 1",
                [],
                |row| row.get(0),
            )
            .optional()
    }

    /// Workspaces slept by the idle sweep (`sleep_reason = 'auto'`) with an
    /// enabled task targeting them that fires at or before `until`. These
    /// are woken early, ahead of the fire (`claudette::ops::scheduled_wake`).
    /// Tasks that create a new workspace don't target an existing one, so
    /// they don't count.
    pub fn auto_slept_workspaces_firing_by(
        &self,
        until: DateTime<Utc>,
    ) -> Result<Vec<String>, rusqlite::Error> {
        let mut stmt = self.conn.prepare(
            "SELECT DISTINCT w.id
             FROM agent_scheduled_tasks t
             JOIN repositories r ON r.id = t.repository_id
             JOIN workspaces w ON w.id = t.workspace_id
             WHERE t.enabled = 1
               AND t.create_new_workspace = 0
               AND t.next_fire_at IS NOT NULL
               AND t.next_fire_at <= ?1
               AND w.status = 'active'
               AND w.sleeping = 1
               AND w.sleep_reason = 'auto'
               AND w.worktree_path IS NOT NULL
               AND TRIM(w.worktree_path) <> ''
             ORDER BY w.id",
        )?;
        stmt.query_map(params![until.to_rfc3339()], |row| row.get(0))?
            .collect()
    }

    /// The soonest fire after `after` of an enabled task targeting a
    /// workspace slept by the idle sweep: when the scheduler loop next has
    /// an early wake to do (minus the wake-early window). Fires at or
    /// before `after` are left out on purpose, so a wake that failed can't
    /// pin the loop to its 250ms floor; it is retried on the next tick.
    pub fn next_auto_slept_workspace_fire_after(
        &self,
        after: DateTime<Utc>,
    ) -> Result<Option<String>, rusqlite::Error> {
        self.conn
            .query_row(
                "SELECT t.next_fire_at
                 FROM agent_scheduled_tasks t
                 JOIN repositories r ON r.id = t.repository_id
                 JOIN workspaces w ON w.id = t.workspace_id
                 WHERE t.enabled = 1
                   AND t.create_new_workspace = 0
                   AND t.next_fire_at IS NOT NULL
                   AND t.next_fire_at > ?1
                   AND w.status = 'active'
                   AND w.sleeping = 1
                   AND w.sleep_reason = 'auto'
                   AND w.worktree_path IS NOT NULL
                   AND TRIM(w.worktree_path) <> ''
                 ORDER BY t.next_fire_at
                 LIMIT 1",
                params![after.to_rfc3339()],
                |row| row.get(0),
            )
            .optional()
    }

    pub fn mark_agent_scheduled_task_fired(
        &self,
        task: &ScheduledTask,
        fired_at: DateTime<Utc>,
    ) -> Result<usize, rusqlite::Error> {
        let fired = fired_at.to_rfc3339();
        match task.kind {
            ScheduledTaskKind::Wakeup => self.conn.execute(
                "UPDATE agent_scheduled_tasks
                     SET enabled = 0, last_fired_at = ?2, next_fire_at = NULL, updated_at = ?2
                     WHERE id = ?1
                       AND enabled = 1
                       AND next_fire_at IS NOT NULL
                       AND next_fire_at <= ?2",
                params![task.id, fired],
            ),
            ScheduledTaskKind::Cron => {
                if task.recurring {
                    let next = task
                        .cron_expr
                        .as_deref()
                        .and_then(|expr| next_cron_run_utc(expr, fired_at))
                        .map(|dt| dt.to_rfc3339());
                    self.conn.execute(
                        "UPDATE agent_scheduled_tasks
                         SET last_fired_at = ?2, next_fire_at = ?3, updated_at = ?2
                         WHERE id = ?1
                           AND enabled = 1
                           AND next_fire_at IS NOT NULL
                           AND next_fire_at <= ?2",
                        params![task.id, fired, next],
                    )
                } else {
                    self.conn.execute(
                        "UPDATE agent_scheduled_tasks
                         SET enabled = 0, last_fired_at = ?2, next_fire_at = NULL, updated_at = ?2
                         WHERE id = ?1
                           AND enabled = 1
                           AND next_fire_at IS NOT NULL
                           AND next_fire_at <= ?2",
                        params![task.id, fired],
                    )
                }
            }
        }
    }

    pub fn delete_agent_scheduled_task(&self, id_or_name: &str) -> Result<usize, rusqlite::Error> {
        self.conn.execute(
            "DELETE FROM agent_scheduled_tasks WHERE id = ?1 OR name = ?1",
            params![id_or_name],
        )
    }

    pub fn delete_agent_scheduled_task_for_chat_session(
        &self,
        chat_session_id: &str,
        id_or_name: &str,
    ) -> Result<usize, rusqlite::Error> {
        self.conn.execute(
            "DELETE FROM agent_scheduled_tasks
             WHERE chat_session_id = ?1 AND (id = ?2 OR name = ?2)",
            params![chat_session_id, id_or_name],
        )
    }

    pub fn record_agent_scheduled_task_failure(
        &self,
        id: &str,
        failed_at: DateTime<Utc>,
        error: &str,
    ) -> Result<usize, rusqlite::Error> {
        let failed = failed_at.to_rfc3339();
        self.conn.execute(
            "UPDATE agent_scheduled_tasks
             SET failure_count = failure_count + 1,
                 last_failed_at = ?2,
                 last_error = ?3,
                 updated_at = ?2
             WHERE id = ?1",
            params![id, failed, error],
        )
    }

    pub fn disable_agent_scheduled_task_after_failure(
        &self,
        id: &str,
        failed_at: DateTime<Utc>,
        disabled_reason: &str,
        error: &str,
    ) -> Result<usize, rusqlite::Error> {
        let failed = failed_at.to_rfc3339();
        self.conn.execute(
            "UPDATE agent_scheduled_tasks
             SET enabled = 0,
                 next_fire_at = NULL,
                 failure_count = failure_count + 1,
                 last_failed_at = ?2,
                 last_error = ?4,
                 disabled_reason = ?3,
                 updated_at = ?2
             WHERE id = ?1",
            params![id, failed, disabled_reason, error],
        )
    }

    pub fn disable_due_agent_scheduled_tasks_without_worktrees(
        &self,
        now: DateTime<Utc>,
        disabled_reason: &str,
        error: &str,
    ) -> Result<usize, rusqlite::Error> {
        let now = now.to_rfc3339();
        self.conn.execute(
            "UPDATE agent_scheduled_tasks
             SET enabled = 0,
                 next_fire_at = NULL,
                 failure_count = failure_count + 1,
                 last_failed_at = ?1,
                 last_error = ?3,
                 disabled_reason = ?2,
                 updated_at = ?1
             WHERE enabled = 1
               AND create_new_workspace = 0
               AND next_fire_at IS NOT NULL
               AND next_fire_at <= ?1
               AND EXISTS (
                   SELECT 1
                   FROM workspaces w
                   WHERE w.id = agent_scheduled_tasks.workspace_id
                     AND (
                         w.status <> 'active'
                         OR w.worktree_path IS NULL
                         OR TRIM(w.worktree_path) = ''
                     )
               )",
            params![now, disabled_reason, error],
        )
    }

    pub fn disable_agent_scheduled_tasks_for_workspace(
        &self,
        workspace_id: &str,
        disabled_at: DateTime<Utc>,
        disabled_reason: &str,
        error: &str,
    ) -> Result<usize, rusqlite::Error> {
        let disabled_at = disabled_at.to_rfc3339();
        self.conn.execute(
            "UPDATE agent_scheduled_tasks
             SET enabled = 0,
                 next_fire_at = NULL,
                 last_failed_at = ?2,
                 last_error = ?4,
                 disabled_reason = ?3,
                 updated_at = ?2
             WHERE workspace_id = ?1
               AND enabled = 1",
            params![workspace_id, disabled_at, disabled_reason, error],
        )
    }

    /// Look a task up by id, falling back to its unique name — the same
    /// lookup `delete_agent_scheduled_task` and `routine run` accept.
    pub fn find_agent_scheduled_task(
        &self,
        id_or_name: &str,
    ) -> Result<Option<ScheduledTask>, rusqlite::Error> {
        if let Some(task) = self.get_agent_scheduled_task(id_or_name)? {
            return Ok(Some(task));
        }
        let id: Option<String> = self
            .conn
            .query_row(
                "SELECT id FROM agent_scheduled_tasks WHERE name = ?1",
                params![id_or_name],
                |row| row.get(0),
            )
            .optional()?;
        match id {
            Some(id) => self.get_agent_scheduled_task(&id),
            None => Ok(None),
        }
    }

    /// Pause a task: it stops firing until resumed. Marked with
    /// [`PAUSED_BY_USER_REASON`] so it reads differently from an automatic
    /// disable. Returns the updated row, or `None` if no task matched.
    pub fn pause_agent_scheduled_task(
        &self,
        id_or_name: &str,
        now: DateTime<Utc>,
    ) -> Result<Option<ScheduledTask>, rusqlite::Error> {
        let Some(task) = self.find_agent_scheduled_task(id_or_name)? else {
            return Ok(None);
        };
        self.conn.execute(
            "UPDATE agent_scheduled_tasks
             SET enabled = 0, next_fire_at = NULL, disabled_reason = ?2, updated_at = ?3
             WHERE id = ?1",
            params![task.id, PAUSED_BY_USER_REASON, now.to_rfc3339()],
        )?;
        self.get_agent_scheduled_task(&task.id)
    }

    /// Re-arm a paused or auto-disabled task at `next_fire_at` (see
    /// [`crate::scheduling::resume_fire_time`]) and clear its failure streak.
    pub fn resume_agent_scheduled_task(
        &self,
        id: &str,
        next_fire_at: DateTime<Utc>,
        now: DateTime<Utc>,
    ) -> Result<Option<ScheduledTask>, rusqlite::Error> {
        self.conn.execute(
            "UPDATE agent_scheduled_tasks
             SET enabled = 1,
                 next_fire_at = ?2,
                 disabled_reason = NULL,
                 last_error = NULL,
                 failure_count = 0,
                 updated_at = ?3
             WHERE id = ?1",
            params![id, next_fire_at.to_rfc3339(), now.to_rfc3339()],
        )?;
        self.get_agent_scheduled_task(id)
    }

    /// Record one fire of a task and prune its history to the newest
    /// [`MAX_RUNS_PER_TASK`] rows.
    pub fn record_agent_scheduled_task_run(
        &self,
        task_id: &str,
        workspace_id: Option<&str>,
        chat_session_id: Option<&str>,
        source: &str,
        fired_at: DateTime<Utc>,
        error: Option<&str>,
    ) -> Result<ScheduledTaskRun, rusqlite::Error> {
        let run = ScheduledTaskRun {
            id: uuid::Uuid::new_v4().to_string(),
            task_id: task_id.to_string(),
            workspace_id: workspace_id.map(str::to_string),
            chat_session_id: chat_session_id.map(str::to_string),
            source: source.to_string(),
            fired_at: fired_at.to_rfc3339(),
            error: error.map(str::to_string),
        };
        self.conn.execute(
            "INSERT INTO agent_scheduled_task_runs
                (id, task_id, workspace_id, chat_session_id, source, fired_at, error)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                run.id,
                run.task_id,
                run.workspace_id,
                run.chat_session_id,
                run.source,
                run.fired_at,
                run.error
            ],
        )?;
        self.conn.execute(
            "DELETE FROM agent_scheduled_task_runs
             WHERE task_id = ?1
               AND id NOT IN (
                   SELECT id FROM agent_scheduled_task_runs
                   WHERE task_id = ?1
                   ORDER BY fired_at DESC
                   LIMIT ?2
               )",
            params![task_id, MAX_RUNS_PER_TASK],
        )?;
        Ok(run)
    }

    /// Newest-first fire history, for one task or (with `None`) across all.
    pub fn list_agent_scheduled_task_runs(
        &self,
        task_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<ScheduledTaskRun>, rusqlite::Error> {
        let mut stmt = self.conn.prepare(
            "SELECT id, task_id, workspace_id, chat_session_id, source, fired_at, error
             FROM agent_scheduled_task_runs
             WHERE ?1 IS NULL OR task_id = ?1
             ORDER BY fired_at DESC
             LIMIT ?2",
        )?;
        stmt.query_map(params![task_id, limit as i64], |row| {
            Ok(ScheduledTaskRun {
                id: row.get(0)?,
                task_id: row.get(1)?,
                workspace_id: row.get(2)?,
                chat_session_id: row.get(3)?,
                source: row.get(4)?,
                fired_at: row.get(5)?,
                error: row.get(6)?,
            })
        })?
        .collect()
    }

    /// Runs fired in `[from, to)` across every task, oldest first. History
    /// is pruned per task, so a busy loop's older runs may be gone.
    pub fn list_agent_scheduled_task_runs_between(
        &self,
        from: DateTime<Utc>,
        to: DateTime<Utc>,
        limit: usize,
    ) -> Result<Vec<ScheduledTaskRun>, rusqlite::Error> {
        let mut stmt = self.conn.prepare(
            "SELECT id, task_id, workspace_id, chat_session_id, source, fired_at, error
             FROM agent_scheduled_task_runs
             WHERE fired_at >= ?1 AND fired_at < ?2
             ORDER BY fired_at
             LIMIT ?3",
        )?;
        stmt.query_map(
            params![from.to_rfc3339(), to.to_rfc3339(), limit as i64],
            |row| {
                Ok(ScheduledTaskRun {
                    id: row.get(0)?,
                    task_id: row.get(1)?,
                    workspace_id: row.get(2)?,
                    chat_session_id: row.get(3)?,
                    source: row.get(4)?,
                    fired_at: row.get(5)?,
                    error: row.get(6)?,
                })
            },
        )?
        .collect()
    }

    fn workspace_and_repo_for_chat_session(
        &self,
        chat_session_id: &str,
    ) -> Result<(String, String), rusqlite::Error> {
        self.conn.query_row(
            "SELECT cs.workspace_id, w.repository_id
             FROM chat_sessions cs
             JOIN workspaces w ON w.id = cs.workspace_id
             WHERE cs.id = ?1",
            params![chat_session_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
    }
}

fn parse_scheduled_task_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ScheduledTask> {
    let kind_raw: String = row.get(6)?;
    let kind = kind_raw.parse().map_err(|e: String| {
        rusqlite::Error::FromSqlConversionFailure(6, rusqlite::types::Type::Text, e.into())
    })?;
    Ok(ScheduledTask {
        id: row.get(0)?,
        chat_session_id: row.get(1)?,
        workspace_id: row.get(2)?,
        repository_id: row.get(3)?,
        create_new_session: row.get::<_, i64>(4)? != 0,
        create_new_workspace: row.get::<_, i64>(5)? != 0,
        kind,
        name: row.get(7)?,
        prompt: row.get(8)?,
        reason: row.get(9)?,
        fire_at: row.get(10)?,
        cron_expr: row.get(11)?,
        recurring: row.get::<_, i64>(12)? != 0,
        enabled: row.get::<_, i64>(13)? != 0,
        created_at: row.get(14)?,
        updated_at: row.get(15)?,
        last_fired_at: row.get(16)?,
        next_fire_at: row.get(17)?,
        failure_count: row.get(18)?,
        last_failed_at: row.get(19)?,
        last_error: row.get(20)?,
        disabled_reason: row.get(21)?,
        backend_id: row.get(22)?,
        model: row.get(23)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::test_support::{make_repo, make_workspace};
    use crate::model::ChatSession;
    use crate::scheduling::resume_fire_time;

    fn db_with_session() -> (Database, ChatSession) {
        let db = Database::open_in_memory().unwrap();
        let repo = make_repo("repo", "/tmp/repo", "repo");
        db.insert_repository(&repo).unwrap();
        let ws = make_workspace("ws", &repo.id, "work");
        db.insert_workspace(&ws).unwrap();
        let session = db.create_chat_session(&ws.id).unwrap();
        (db, session)
    }

    #[test]
    fn pause_and_resume_cron_by_name() {
        let (db, session) = db_with_session();
        db.create_agent_cron_task(
            &ScheduleTarget::Session(session.id.clone()),
            Some("hourly"),
            "0 * * * *",
            "check",
            true,
            None,
            None,
        )
        .unwrap();
        db.record_agent_scheduled_task_failure(
            &db.find_agent_scheduled_task("hourly").unwrap().unwrap().id,
            Utc::now(),
            "boom",
        )
        .unwrap();

        let paused = db
            .pause_agent_scheduled_task("hourly", Utc::now())
            .unwrap()
            .unwrap();
        assert!(!paused.enabled);
        assert!(paused.next_fire_at.is_none());
        assert_eq!(
            paused.disabled_reason.as_deref(),
            Some(PAUSED_BY_USER_REASON)
        );

        let now = Utc::now();
        let next = resume_fire_time(&paused, now).unwrap();
        let resumed = db
            .resume_agent_scheduled_task(&paused.id, next, now)
            .unwrap()
            .unwrap();
        assert!(resumed.enabled);
        assert!(resumed.next_fire_at.is_some());
        assert!(resumed.disabled_reason.is_none());
        assert!(resumed.last_error.is_none());
        assert_eq!(resumed.failure_count, 0);

        assert!(
            db.pause_agent_scheduled_task("missing", Utc::now())
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn resume_wakeup_keeps_future_fire_time_and_refuses_after_fire() {
        let (db, session) = db_with_session();
        let fire_at = Utc::now() + chrono::Duration::hours(2);
        let task = db
            .create_agent_wakeup(
                &ScheduleTarget::Session(session.id.clone()),
                fire_at,
                "later",
                None,
                None,
                None,
            )
            .unwrap();
        let paused = db
            .pause_agent_scheduled_task(&task.id, Utc::now())
            .unwrap()
            .unwrap();
        let now = Utc::now();
        let next = resume_fire_time(&paused, now).unwrap();
        let resumed = db
            .resume_agent_scheduled_task(&task.id, next, now)
            .unwrap()
            .unwrap();
        assert_eq!(resumed.next_fire_at, task.next_fire_at);

        // Fire it, then resuming must be refused.
        db.mark_agent_scheduled_task_fired(&resumed, fire_at + chrono::Duration::seconds(1))
            .unwrap();
        let fired = db.get_agent_scheduled_task(&task.id).unwrap().unwrap();
        assert!(resume_fire_time(&fired, Utc::now()).is_err());
    }

    #[test]
    fn records_runs_newest_first_and_prunes() {
        let (db, session) = db_with_session();
        let task = db
            .create_agent_cron_task(
                &ScheduleTarget::Session(session.id.clone()),
                None,
                "0 * * * *",
                "check",
                true,
                None,
                None,
            )
            .unwrap();
        let start = Utc::now();
        for i in 0..(MAX_RUNS_PER_TASK + 5) {
            db.record_agent_scheduled_task_run(
                &task.id,
                Some(&session.workspace_id),
                Some(&session.id),
                "scheduled",
                start + chrono::Duration::seconds(i),
                None,
            )
            .unwrap();
        }
        db.record_agent_scheduled_task_run(
            &task.id,
            None,
            None,
            "manual",
            start + chrono::Duration::hours(1),
            Some("nope"),
        )
        .unwrap();

        let runs = db
            .list_agent_scheduled_task_runs(Some(&task.id), 500)
            .unwrap();
        assert_eq!(runs.len() as i64, MAX_RUNS_PER_TASK);
        assert_eq!(runs[0].source, "manual");
        assert_eq!(runs[0].error.as_deref(), Some("nope"));
        assert!(runs[0].workspace_id.is_none());
        assert!(runs[0].chat_session_id.is_none());
        assert_eq!(
            runs[1].workspace_id.as_deref(),
            Some(session.workspace_id.as_str())
        );
        assert_eq!(db.list_agent_scheduled_task_runs(None, 3).unwrap().len(), 3);

        // Runs go with their task.
        db.delete_agent_scheduled_task(&task.id).unwrap();
        assert!(
            db.list_agent_scheduled_task_runs(None, 10)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn lists_runs_in_a_range() {
        use chrono::TimeZone;
        let (db, session) = db_with_session();
        let task = db
            .create_agent_cron_task(
                &ScheduleTarget::Session(session.id.clone()),
                Some("ranged"),
                "0 * * * *",
                "check",
                true,
                None,
                None,
            )
            .unwrap();
        let base = Utc.with_ymd_and_hms(2027, 1, 11, 10, 0, 0).unwrap();
        // Fractional seconds, as Utc::now() records them.
        for mins in [-30, 0, 59, 60, 90] {
            let at = base + chrono::Duration::minutes(mins) + chrono::Duration::milliseconds(250);
            db.record_agent_scheduled_task_run(&task.id, None, None, "scheduled", at, None)
                .unwrap();
        }
        let runs = db
            .list_agent_scheduled_task_runs_between(base, base + chrono::Duration::hours(1), 100)
            .unwrap();
        let mins: Vec<_> = runs
            .iter()
            .map(|r| {
                let at = chrono::DateTime::parse_from_rfc3339(&r.fired_at).unwrap();
                (at.with_timezone(&Utc) - base).num_minutes()
            })
            .collect();
        assert_eq!(mins, vec![0, 59]);
    }

    #[test]
    fn creates_and_lists_wakeup() {
        let db = Database::open_in_memory().unwrap();
        let repo = make_repo("repo", "/tmp/repo", "repo");
        db.insert_repository(&repo).unwrap();
        let ws = make_workspace("ws", &repo.id, "work");
        db.insert_workspace(&ws).unwrap();
        let session = db.create_chat_session(&ws.id).unwrap();
        let fire_at = Utc::now() + chrono::Duration::minutes(5);

        let task = db
            .create_agent_wakeup(
                &ScheduleTarget::Session(session.id.clone()),
                fire_at,
                "check the build",
                Some("build"),
                None,
                None,
            )
            .unwrap();
        assert_eq!(task.kind, ScheduledTaskKind::Wakeup);
        assert_eq!(task.chat_session_id.as_deref(), Some(session.id.as_str()));
        assert!(!task.create_new_session);
        assert!(task.enabled);

        let rows = db.list_agent_scheduled_tasks().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].prompt, "check the build");
    }

    #[test]
    fn creates_cron_with_next_fire() {
        let db = Database::open_in_memory().unwrap();
        let repo = make_repo("repo", "/tmp/repo", "repo");
        db.insert_repository(&repo).unwrap();
        let ws = make_workspace("ws", &repo.id, "work");
        db.insert_workspace(&ws).unwrap();
        let session: ChatSession = db.create_chat_session(&ws.id).unwrap();

        let task = db
            .create_agent_cron_task(
                &ScheduleTarget::Session(session.id.clone()),
                Some("hourly"),
                "0 * * * *",
                "check",
                true,
                None,
                None,
            )
            .unwrap();
        assert_eq!(task.kind, ScheduledTaskKind::Cron);
        assert_eq!(task.name.as_deref(), Some("hourly"));
        assert!(task.next_fire_at.is_some());
    }

    #[test]
    fn scoped_list_and_delete_stay_within_chat_session() {
        let db = Database::open_in_memory().unwrap();
        let repo = make_repo("repo", "/tmp/repo", "repo");
        db.insert_repository(&repo).unwrap();
        let ws = make_workspace("ws", &repo.id, "work");
        db.insert_workspace(&ws).unwrap();
        let session_a = db.create_chat_session(&ws.id).unwrap();
        let session_b = db.create_chat_session(&ws.id).unwrap();

        let task_a = db
            .create_agent_cron_task(
                &ScheduleTarget::Session(session_a.id.clone()),
                Some("same-name"),
                "0 * * * *",
                "a",
                true,
                None,
                None,
            )
            .unwrap();
        let task_b = db
            .create_agent_cron_task(
                &ScheduleTarget::Session(session_b.id.clone()),
                None,
                "0 * * * *",
                "b",
                true,
                None,
                None,
            )
            .unwrap();

        let rows = db
            .list_agent_scheduled_tasks_for_chat_session(&session_a.id)
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, task_a.id);

        assert_eq!(
            db.delete_agent_scheduled_task_for_chat_session(&session_a.id, &task_b.id)
                .unwrap(),
            0
        );
        assert_eq!(
            db.delete_agent_scheduled_task_for_chat_session(&session_a.id, "same-name")
                .unwrap(),
            1
        );
        assert!(db.get_agent_scheduled_task(&task_b.id).unwrap().is_some());
    }

    #[test]
    fn mark_fired_skips_deleted_or_no_longer_due_rows() {
        let db = Database::open_in_memory().unwrap();
        let repo = make_repo("repo", "/tmp/repo", "repo");
        db.insert_repository(&repo).unwrap();
        let ws = make_workspace("ws", &repo.id, "work");
        db.insert_workspace(&ws).unwrap();
        let session = db.create_chat_session(&ws.id).unwrap();
        let now = Utc::now();
        let task = db
            .create_agent_wakeup(
                &ScheduleTarget::Session(session.id.clone()),
                now - chrono::Duration::minutes(1),
                "check",
                None,
                None,
                None,
            )
            .unwrap();

        assert_eq!(
            db.mark_agent_scheduled_task_fired(&task, now - chrono::Duration::minutes(2))
                .unwrap(),
            0
        );
        db.delete_agent_scheduled_task(&task.id).unwrap();
        assert_eq!(db.mark_agent_scheduled_task_fired(&task, now).unwrap(), 0);
    }

    /// Intentional change (#1318): sleep no longer holds a task. A due task
    /// on a sleeping workspace is due, and it is the scheduler's next
    /// deadline; the fire wakes the workspace for the run.
    #[test]
    fn due_tasks_include_sleeping_workspace_rows() {
        let db = Database::open_in_memory().unwrap();
        let repo = make_repo("repo", "/tmp/repo", "repo");
        db.insert_repository(&repo).unwrap();
        let mut ws = make_workspace("ws", &repo.id, "work");
        ws.worktree_path = Some("/tmp/repo-ws".into());
        db.insert_workspace(&ws).unwrap();
        let session = db.create_chat_session(&ws.id).unwrap();
        let now = Utc::now();
        let wakeup = db
            .create_agent_wakeup(
                &ScheduleTarget::Session(session.id.clone()),
                now - chrono::Duration::minutes(1),
                "check",
                None,
                None,
                None,
            )
            .unwrap();
        assert!(db.set_workspace_sleeping("ws", true).unwrap());

        let due = db.due_agent_scheduled_tasks(now).unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].id, wakeup.id);
        assert_eq!(
            db.next_agent_schedule_fire_at().unwrap(),
            wakeup.next_fire_at
        );
        // Sleep is not "unavailable": the task is not disabled.
        let disabled = db
            .disable_due_agent_scheduled_tasks_without_worktrees(now, "workspace_unavailable", "x")
            .unwrap();
        assert_eq!(disabled, 0);
        let task = db.get_agent_scheduled_task(&wakeup.id).unwrap().unwrap();
        assert!(task.enabled);

        // A paused task on a sleeping workspace still doesn't fire.
        db.pause_agent_scheduled_task(&wakeup.id, now).unwrap();
        assert!(db.due_agent_scheduled_tasks(now).unwrap().is_empty());
        assert!(db.next_agent_schedule_fire_at().unwrap().is_none());
    }

    /// Seed a repo, a workspace with a worktree, and a session in it.
    fn seed_wake_early(db: &Database, ws_id: &str) -> String {
        if db.get_repository("repo").unwrap().is_none() {
            db.insert_repository(&make_repo("repo", "/tmp/repo", "repo"))
                .unwrap();
        }
        let mut ws = make_workspace(ws_id, "repo", ws_id);
        ws.worktree_path = Some(format!("/tmp/repo-{ws_id}"));
        db.insert_workspace(&ws).unwrap();
        db.create_chat_session(ws_id).unwrap().id
    }

    #[test]
    fn wake_early_queries_pick_auto_slept_workspaces_with_an_active_fire() {
        use crate::model::SleepReason;
        let db = Database::open_in_memory().unwrap();
        let now = Utc::now();
        let in_3 = now + chrono::Duration::minutes(3);
        let window_end = now + chrono::Duration::minutes(5);

        let auto = seed_wake_early(&db, "auto");
        let user = seed_wake_early(&db, "user");
        let awake = seed_wake_early(&db, "awake");
        let paused = seed_wake_early(&db, "paused");
        let later = seed_wake_early(&db, "later");
        for (sid, at) in [
            (&auto, in_3),
            (&user, in_3),
            (&awake, in_3),
            (&paused, in_3),
            (&later, now + chrono::Duration::minutes(30)),
        ] {
            db.create_agent_wakeup(
                &ScheduleTarget::Session(sid.clone()),
                at,
                "p",
                None,
                None,
                None,
            )
            .unwrap();
        }
        for id in ["auto", "paused", "later"] {
            assert!(db.sleep_workspace(id, SleepReason::Auto).unwrap());
        }
        assert!(db.sleep_workspace("user", SleepReason::User).unwrap());
        let paused_task = db
            .list_agent_scheduled_tasks_for_chat_session(&paused)
            .unwrap()
            .remove(0);
        db.pause_agent_scheduled_task(&paused_task.id, now).unwrap();

        // Only the auto-slept workspace whose active fire is in the window.
        assert_eq!(
            db.auto_slept_workspaces_firing_by(window_end).unwrap(),
            vec!["auto".to_string()]
        );
        // The next early-wake deadline skips fires already in the window
        // (so a failed wake can't spin the loop) and finds the later one.
        let next = db
            .next_auto_slept_workspace_fire_after(window_end)
            .unwrap()
            .unwrap();
        let next = DateTime::parse_from_rfc3339(&next).unwrap();
        assert!(next > window_end);
        // A new-workspace task in the repo targets no existing workspace.
        db.create_agent_wakeup(
            &ScheduleTarget::NewWorkspaceInRepository("repo".into()),
            in_3,
            "p",
            None,
            None,
            None,
        )
        .unwrap();
        assert_eq!(
            db.auto_slept_workspaces_firing_by(window_end)
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn due_tasks_exclude_and_disable_archived_workspace_rows() {
        let db = Database::open_in_memory().unwrap();
        let repo = make_repo("repo", "/tmp/repo", "repo");
        db.insert_repository(&repo).unwrap();
        let mut ws = make_workspace("ws", &repo.id, "work");
        ws.worktree_path = None;
        ws.status = crate::model::WorkspaceStatus::Archived;
        db.insert_workspace(&ws).unwrap();
        let session = db.create_chat_session(&ws.id).unwrap();
        let now = Utc::now();
        let wakeup = db
            .create_agent_wakeup(
                &ScheduleTarget::Session(session.id.clone()),
                now - chrono::Duration::minutes(1),
                "check",
                None,
                None,
                None,
            )
            .unwrap();
        let cron = db
            .create_agent_cron_task(
                &ScheduleTarget::Session(session.id.clone()),
                Some("hourly"),
                "0 * * * *",
                "cron",
                true,
                None,
                None,
            )
            .unwrap();
        db.conn
            .execute(
                "UPDATE agent_scheduled_tasks SET next_fire_at = ?2 WHERE id IN (?1, ?3)",
                params![
                    wakeup.id,
                    (now - chrono::Duration::minutes(1)).to_rfc3339(),
                    cron.id
                ],
            )
            .unwrap();

        let disabled = db
            .disable_due_agent_scheduled_tasks_without_worktrees(
                now,
                "workspace_unavailable",
                "Workspace has no worktree",
            )
            .unwrap();
        assert_eq!(disabled, 2);
        assert!(
            db.due_agent_scheduled_tasks(now).unwrap().is_empty(),
            "invalid scheduled tasks must not keep returning as due",
        );
        assert!(
            db.next_agent_schedule_fire_at().unwrap().is_none(),
            "invalid scheduled tasks must not keep the scheduler deadline in the past",
        );

        let rows = db.list_agent_scheduled_tasks().unwrap();
        assert!(rows.iter().all(|task| !task.enabled));
        assert!(rows.iter().all(|task| task.next_fire_at.is_none()));
        assert!(
            rows.iter()
                .all(|task| task.disabled_reason.as_deref() == Some("workspace_unavailable"))
        );
        assert!(rows.iter().all(|task| task.failure_count == 1));
    }

    #[test]
    fn archive_disables_workspace_scheduled_tasks_without_counting_failure() {
        let db = Database::open_in_memory().unwrap();
        let repo = make_repo("repo", "/tmp/repo", "repo");
        db.insert_repository(&repo).unwrap();
        let ws = make_workspace("ws", &repo.id, "work");
        db.insert_workspace(&ws).unwrap();
        let session = db.create_chat_session(&ws.id).unwrap();
        let task = db
            .create_agent_cron_task(
                &ScheduleTarget::Session(session.id.clone()),
                Some("daily"),
                "0 9 * * *",
                "check",
                true,
                None,
                None,
            )
            .unwrap();

        assert_eq!(
            db.disable_agent_scheduled_tasks_for_workspace(
                &ws.id,
                Utc::now(),
                "workspace_archived",
                "Workspace was archived",
            )
            .unwrap(),
            1
        );

        let updated = db.get_agent_scheduled_task(&task.id).unwrap().unwrap();
        assert!(!updated.enabled);
        assert!(updated.next_fire_at.is_none());
        assert_eq!(updated.failure_count, 0);
        assert_eq!(
            updated.disabled_reason.as_deref(),
            Some("workspace_archived")
        );
    }

    #[test]
    fn new_session_target_stores_workspace_without_session() {
        let db = Database::open_in_memory().unwrap();
        let repo = make_repo("repo", "/tmp/repo", "repo");
        db.insert_repository(&repo).unwrap();
        let mut ws = make_workspace("ws", &repo.id, "work");
        // The due-query gates on an active workspace with a worktree.
        ws.worktree_path = Some("/tmp/work".into());
        db.insert_workspace(&ws).unwrap();

        // No chat session exists; the task targets the workspace and the
        // scheduler will create a session per fire.
        let task = db
            .create_agent_cron_task(
                &ScheduleTarget::NewSessionInWorkspace(ws.id.clone()),
                Some("nightly"),
                "0 9 * * *",
                "review open PRs",
                true,
                None,
                None,
            )
            .unwrap();
        assert!(task.chat_session_id.is_none());
        assert!(task.create_new_session);
        assert!(!task.create_new_workspace);
        assert_eq!(task.workspace_id.as_deref(), Some(ws.id.as_str()));
        assert_eq!(task.repository_id, repo.id);

        // Round-trips through the row parser.
        let listed = db.get_agent_scheduled_task(&task.id).unwrap().unwrap();
        assert!(listed.chat_session_id.is_none());
        assert!(listed.create_new_session);
        assert!(!listed.create_new_workspace);
        assert_eq!(listed.workspace_id.as_deref(), Some(ws.id.as_str()));
        assert_eq!(listed.repository_id, repo.id);

        // A new-session task in an active workspace with a worktree is due.
        db.conn
            .execute(
                "UPDATE agent_scheduled_tasks SET next_fire_at = ?2 WHERE id = ?1",
                params![
                    task.id,
                    (Utc::now() - chrono::Duration::minutes(1)).to_rfc3339()
                ],
            )
            .unwrap();
        let due = db.due_agent_scheduled_tasks(Utc::now()).unwrap();
        assert_eq!(due.len(), 1);
        assert!(due[0].create_new_session);
    }

    #[test]
    fn new_session_target_rejects_unknown_workspace() {
        let db = Database::open_in_memory().unwrap();
        // No workspace inserted; a new-session task that could never fire must
        // be refused rather than persisted as a dangling row.
        let err = db.create_agent_wakeup(
            &ScheduleTarget::NewSessionInWorkspace("ghost-ws".into()),
            Utc::now() + chrono::Duration::minutes(5),
            "hi",
            None,
            None,
            None,
        );
        assert!(err.is_err());
        assert!(db.list_agent_scheduled_tasks().unwrap().is_empty());
    }

    #[test]
    fn new_workspace_target_fires_without_any_existing_workspace() {
        let db = Database::open_in_memory().unwrap();
        let repo = make_repo("repo", "/tmp/repo", "repo");
        db.insert_repository(&repo).unwrap();

        let now = Utc::now();
        let wakeup = db
            .create_agent_wakeup(
                &ScheduleTarget::NewWorkspaceInRepository(repo.id.clone()),
                now - chrono::Duration::minutes(1),
                "triage issues in a fresh worktree",
                None,
                None,
                None,
            )
            .unwrap();
        assert!(wakeup.chat_session_id.is_none());
        assert!(wakeup.workspace_id.is_none());
        assert_eq!(wakeup.repository_id, repo.id);
        assert!(wakeup.create_new_session);
        assert!(wakeup.create_new_workspace);

        let cron = db
            .create_agent_cron_task(
                &ScheduleTarget::NewWorkspaceInRepository(repo.id.clone()),
                Some("daily-fresh"),
                "0 9 * * *",
                "daily fresh check",
                true,
                None,
                None,
            )
            .unwrap();
        assert!(cron.workspace_id.is_none());
        assert_eq!(cron.repository_id, repo.id);
        assert!(cron.create_new_workspace);

        // Must be returned by due + next_fire_at even with 0 workspaces in the repo.
        let due = db.due_agent_scheduled_tasks(now).unwrap();
        assert_eq!(due.len(), 1);
        assert_eq!(due[0].id, wakeup.id);
        assert!(db.next_agent_schedule_fire_at().unwrap().is_some());

        // Must NOT be disabled by the missing-worktree sweep.
        let disabled = db
            .disable_due_agent_scheduled_tasks_without_worktrees(
                now,
                "workspace_unavailable",
                "Workspace has no worktree",
            )
            .unwrap();
        assert_eq!(disabled, 0);
        assert!(
            db.get_agent_scheduled_task(&wakeup.id)
                .unwrap()
                .unwrap()
                .enabled
        );

        // Recording a run stores the workspace_id created for that fire.
        let run = db
            .record_agent_scheduled_task_run(
                &wakeup.id,
                Some("ws-created-at-fire"),
                Some("sess-created-at-fire"),
                "scheduled",
                now,
                None,
            )
            .unwrap();
        assert_eq!(run.workspace_id.as_deref(), Some("ws-created-at-fire"));
        assert_eq!(run.chat_session_id.as_deref(), Some("sess-created-at-fire"));

        // Deleting the repository cascades to delete the task and its runs.
        db.delete_repository(&repo.id).unwrap();
        assert!(db.list_agent_scheduled_tasks().unwrap().is_empty());
        assert!(
            db.list_agent_scheduled_task_runs(None, 10)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn new_workspace_target_rejects_unknown_repository() {
        let db = Database::open_in_memory().unwrap();
        let err = db.create_agent_cron_task(
            &ScheduleTarget::NewWorkspaceInRepository("ghost-repo".into()),
            None,
            "0 9 * * *",
            "hi",
            true,
            None,
            None,
        );
        assert!(err.is_err());
        assert!(db.list_agent_scheduled_tasks().unwrap().is_empty());
    }

    #[test]
    fn new_workspace_migration_preserves_tasks_and_runs_with_foreign_keys_on() {
        let db = Database::open_in_memory().unwrap();
        let repo = make_repo("repo-1", "/tmp/repo-1", "repo-1");
        db.insert_repository(&repo).unwrap();
        let ws = make_workspace("ws-1", &repo.id, "work");
        db.insert_workspace(&ws).unwrap();
        let session = db.create_chat_session(&ws.id).unwrap();

        // Rewind to the exact pre-migration schema for `agent_scheduled_tasks`
        // and `agent_scheduled_task_runs`, seed an existing task + run, then
        // re-run the migration with PRAGMA foreign_keys = ON.
        db.execute_batch(
            "DROP TABLE agent_scheduled_task_runs;
             DROP TABLE agent_scheduled_tasks;
             CREATE TABLE agent_scheduled_tasks (
                 id                 TEXT PRIMARY KEY,
                 chat_session_id    TEXT REFERENCES chat_sessions(id) ON DELETE CASCADE,
                 workspace_id       TEXT NOT NULL REFERENCES workspaces(id) ON DELETE CASCADE,
                 create_new_session INTEGER NOT NULL DEFAULT 0,
                 kind               TEXT NOT NULL CHECK (kind IN ('wakeup', 'cron')),
                 name               TEXT,
                 prompt             TEXT NOT NULL,
                 reason             TEXT,
                 fire_at            TEXT,
                 cron_expr          TEXT,
                 recurring          INTEGER NOT NULL DEFAULT 0,
                 enabled            INTEGER NOT NULL DEFAULT 1,
                 created_at         TEXT NOT NULL DEFAULT (datetime('now')),
                 updated_at         TEXT NOT NULL DEFAULT (datetime('now')),
                 last_fired_at      TEXT,
                 next_fire_at       TEXT,
                 backend_id         TEXT,
                 model              TEXT,
                 failure_count      INTEGER NOT NULL DEFAULT 0,
                 last_failed_at     TEXT,
                 last_error         TEXT,
                 disabled_reason    TEXT
             );
             CREATE TABLE agent_scheduled_task_runs (
                 id              TEXT PRIMARY KEY,
                 task_id         TEXT NOT NULL REFERENCES agent_scheduled_tasks(id) ON DELETE CASCADE,
                 chat_session_id TEXT,
                 source          TEXT NOT NULL,
                 fired_at        TEXT NOT NULL,
                 error           TEXT
             );
             DELETE FROM schema_migrations
             WHERE id = '20261209023826_agent_scheduled_tasks_new_workspace';",
        )
        .unwrap();

        db.conn
            .execute(
                "INSERT INTO agent_scheduled_tasks
                    (id, chat_session_id, workspace_id, create_new_session, kind, name, prompt,
                     cron_expr, recurring, enabled, next_fire_at)
                 VALUES ('legacy-task', ?1, ?2, 0, 'cron', 'morning', 'check CI', '0 9 * * *', 1, 1, '2027-01-01T09:00:00Z')",
                params![session.id, ws.id],
            )
            .unwrap();
        db.conn
            .execute(
                "INSERT INTO agent_scheduled_task_runs
                    (id, task_id, chat_session_id, source, fired_at, error)
                 VALUES ('legacy-run', 'legacy-task', ?1, 'scheduled', '2026-12-01T09:00:00Z', NULL)",
                params![session.id],
            )
            .unwrap();

        db.run_migrations_for_test().unwrap();

        let task = db
            .get_agent_scheduled_task("legacy-task")
            .unwrap()
            .expect("legacy task should survive migration");
        assert_eq!(task.repository_id, repo.id);
        assert_eq!(task.workspace_id.as_deref(), Some(ws.id.as_str()));
        assert!(!task.create_new_workspace);

        let runs = db
            .list_agent_scheduled_task_runs(Some("legacy-task"), 10)
            .unwrap();
        assert_eq!(runs.len(), 1);
        assert_eq!(runs[0].id, "legacy-run");
        assert_eq!(runs[0].workspace_id.as_deref(), Some(ws.id.as_str()));
        assert_eq!(
            runs[0].chat_session_id.as_deref(),
            Some(session.id.as_str())
        );

        // ON DELETE CASCADE from tasks -> runs still holds after table rebuild.
        db.delete_agent_scheduled_task("legacy-task").unwrap();
        assert!(
            db.list_agent_scheduled_task_runs(None, 10)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn updates_unrun_task_across_targets_kinds_and_models() {
        let db = Database::open_in_memory().unwrap();
        let repo = make_repo("repo", "/tmp/repo", "repo");
        db.insert_repository(&repo).unwrap();
        let ws = make_workspace("ws", &repo.id, "work");
        db.insert_workspace(&ws).unwrap();
        let session = db.create_chat_session(&ws.id).unwrap();

        let fire_at = Utc::now() + chrono::Duration::hours(1);
        let task = db
            .create_agent_wakeup(
                &ScheduleTarget::Session(session.id.clone()),
                fire_at,
                "initial prompt",
                None,
                None,
                None,
            )
            .unwrap();

        // Switch from existing session wakeup -> new-workspace cron with model pinned.
        let edited = db
            .update_agent_scheduled_task(
                &task.id,
                &ScheduledTaskUpdate {
                    target: &ScheduleTarget::NewWorkspaceInRepository(repo.id.clone()),
                    kind: ScheduledTaskKind::Cron,
                    name: Some("nightly-check"),
                    prompt: "updated prompt",
                    fire_at: None,
                    cron_expr: Some("0 9 * * *"),
                    recurring: true,
                    backend_id: Some("anthropic"),
                    model: Some("sonnet"),
                },
            )
            .unwrap();
        assert_eq!(edited.kind, ScheduledTaskKind::Cron);
        assert!(edited.create_new_workspace);
        assert!(edited.create_new_session);
        assert!(edited.workspace_id.is_none());
        assert!(edited.chat_session_id.is_none());
        assert_eq!(edited.repository_id, repo.id);
        assert_eq!(edited.name.as_deref(), Some("nightly-check"));
        assert_eq!(edited.prompt, "updated prompt");
        assert_eq!(edited.cron_expr.as_deref(), Some("0 9 * * *"));
        assert!(edited.fire_at.is_none());
        assert!(edited.next_fire_at.is_some());
        assert_eq!(edited.backend_id.as_deref(), Some("anthropic"));
        assert_eq!(edited.model.as_deref(), Some("sonnet"));

        // Pausing keeps it editable while un-run, and leaves next_fire_at None.
        db.pause_agent_scheduled_task(&edited.id, Utc::now())
            .unwrap();
        let new_fire = Utc::now() + chrono::Duration::hours(3);
        let edited_paused = db
            .update_agent_scheduled_task(
                &edited.id,
                &ScheduledTaskUpdate {
                    target: &ScheduleTarget::NewSessionInWorkspace(ws.id.clone()),
                    kind: ScheduledTaskKind::Wakeup,
                    name: None,
                    prompt: "paused wakeup",
                    fire_at: Some(new_fire),
                    cron_expr: None,
                    recurring: false,
                    backend_id: None,
                    model: None,
                },
            )
            .unwrap();
        assert!(!edited_paused.enabled);
        assert!(edited_paused.next_fire_at.is_none());
        assert_eq!(
            edited_paused.fire_at.as_deref(),
            Some(new_fire.to_rfc3339().as_str())
        );
        assert!(!edited_paused.create_new_workspace);
        assert!(edited_paused.create_new_session);
        assert_eq!(edited_paused.workspace_id.as_deref(), Some(ws.id.as_str()));
        assert!(edited_paused.backend_id.is_none());
        assert!(edited_paused.model.is_none());
    }

    #[test]
    fn refuses_editing_task_that_has_already_run() {
        let (db, session) = db_with_session();
        let task = db
            .create_agent_cron_task(
                &ScheduleTarget::Session(session.id.clone()),
                Some("hourly"),
                "0 * * * *",
                "check",
                true,
                None,
                None,
            )
            .unwrap();
        // Even a manual run (no last_fired_at change) locks the task from edits.
        db.record_agent_scheduled_task_run(
            &task.id,
            Some(&session.workspace_id),
            Some(&session.id),
            "manual",
            Utc::now(),
            None,
        )
        .unwrap();

        let err = db
            .update_agent_scheduled_task(
                &task.id,
                &ScheduledTaskUpdate {
                    target: &ScheduleTarget::Session(session.id.clone()),
                    kind: ScheduledTaskKind::Cron,
                    name: Some("hourly"),
                    prompt: "changed",
                    fire_at: None,
                    cron_expr: Some("0 * * * *"),
                    recurring: true,
                    backend_id: None,
                    model: None,
                },
            )
            .unwrap_err();
        assert!(err.contains("already run"));
    }
}
