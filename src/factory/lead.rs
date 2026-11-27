//! The lead run lives as long as its factory (D22): it is created with the
//! factory (D26) and settled only by ending the factory. These are the
//! calls every entry point (Tauri, CLI, MCP) uses to create, complete or
//! archive a factory.

use crate::db::Database;
use crate::model::{
    Factory, FactoryRun, FactoryStatus, FactoryTask, RecipeAgent, RoleKind, RunStatus, TaskRisk,
    TaskStage,
};

use super::outcome::FactoryStatusOutcome;
use super::state::{
    NewFactory, NewTask, clean_hot_files, clean_title, factory_status_sources, map_create_outcome,
    new_factory_row,
};
use super::{FactoryError, Result};

/// The lead's run, started in its session as the factory is created.
#[derive(Debug, Clone, PartialEq)]
pub struct NewLeadRun {
    /// The recipe's lead role id.
    pub role_id: String,
    pub agent: RecipeAgent,
    pub permission: String,
    /// The lead workspace's session; also stored as `lead_session_id`.
    pub chat_session_id: String,
    pub choice_reason: Option<String>,
}

/// Create an `active` factory led by `new.lead_workspace_id`, its initial
/// backlog (in order) and its `running` lead run, all in one transaction.
/// Validated like `state::create_factory` and `state::create_task`;
/// initial tasks cannot have dependencies (the ids do not exist yet). On
/// any error nothing is written.
pub fn create_factory_with_lead(
    db: &Database,
    mut new: NewFactory,
    tasks: Vec<NewTask>,
    lead: NewLeadRun,
) -> Result<(Factory, FactoryRun)> {
    new.lead_session_id = Some(lead.chat_session_id.clone());
    let factory = new_factory_row(new.clone())?;
    let mut rows = Vec::with_capacity(tasks.len());
    for (i, t) in tasks.into_iter().enumerate() {
        if !t.depends_on.is_empty() {
            return Err(FactoryError::Invalid(format!(
                "initial task {:?} has dependencies; add them after creation",
                t.title
            )));
        }
        rows.push(FactoryTask {
            id: uuid::Uuid::new_v4().to_string(),
            factory_id: factory.id.clone(),
            title: clean_title(&t.title)?,
            spec: t.spec,
            acceptance: t.acceptance,
            out_of_scope: t.out_of_scope,
            stage: TaskStage::Backlog,
            blocked_reason: None,
            risk: t.risk.unwrap_or(TaskRisk::Routine),
            depends_on: Vec::new(),
            hot_files: clean_hot_files(&t.hot_files)?,
            workspace_id: None,
            issue_number: None,
            issue_url: None,
            pr_number: None,
            pr_url: None,
            sort_order: i as i64,
            created_at: String::new(),
            updated_at: String::new(),
        });
    }
    if lead.role_id.trim().is_empty() {
        return Err(FactoryError::Invalid("role_id is empty".into()));
    }
    let run = FactoryRun {
        id: uuid::Uuid::new_v4().to_string(),
        factory_id: factory.id.clone(),
        task_id: None,
        role: lead.role_id,
        role_kind: RoleKind::Lead,
        parent_run_id: None,
        workspace_id: Some(new.lead_workspace_id.clone()),
        chat_session_id: Some(lead.chat_session_id),
        backend_id: lead.agent.backend_id,
        model: lead.agent.model,
        effort: lead.agent.effort,
        permission: Some(lead.permission),
        status: RunStatus::Running,
        choice_reason: lead.choice_reason,
        deadline_at: None,
        report: None,
        error: None,
        started_at: Some(chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Micros, true)),
        finished_at: None,
        created_at: String::new(),
    };
    let outcome = db.create_factory_with_lead_checked(&factory, &rows, &run)?;
    let factory = map_create_outcome(outcome, new.lead_workspace_id, new.repository_id)?;
    let run = db
        .get_factory_run(&run.id)?
        .ok_or_else(|| FactoryError::not_found("run", &run.id))?;
    Ok((factory, run))
}

/// Refuse to archive or delete `workspace_id` while it leads a factory
/// that is active or paused (D27): removing it would delete the factory
/// (`lead_workspace_id` cascades) and orphan its running workers. Leads of
/// completed or archived factories, workers and ordinary workspaces pass.
/// Every workspace archive and delete path calls this.
pub fn check_workspace_removable(db: &Database, workspace_id: &str) -> Result<()> {
    if let Some(f) = db.get_factory_by_lead_workspace(workspace_id)?
        && matches!(f.status, FactoryStatus::Active | FactoryStatus::Paused)
    {
        return Err(FactoryError::LeadWorkspaceInUse {
            workspace_id: workspace_id.to_string(),
            factory_id: f.id,
            factory_name: f.name,
            status: f.status,
        });
    }
    Ok(())
}

/// Refuse to remove repository `repository_id` while it has an active or
/// paused factory (D27): removing it deletes every workspace, the lead's
/// included. The error names that factory's lead workspace.
pub fn check_repository_removable(db: &Database, repository_id: &str) -> Result<()> {
    if let Some(f) = db.list_factories()?.into_iter().find(|f| {
        f.repository_id == repository_id
            && matches!(f.status, FactoryStatus::Active | FactoryStatus::Paused)
    }) {
        return Err(FactoryError::LeadWorkspaceInUse {
            workspace_id: f.lead_workspace_id,
            factory_id: f.id,
            factory_name: f.name,
            status: f.status,
        });
    }
    Ok(())
}

/// Undo a creation that failed before the factory was handed over: delete
/// the factory and everything under it, so its lead workspace can be
/// removed. Refused (`invalid`) once any worker or reviewer run exists.
pub fn discard_new_factory(db: &Database, factory_id: &str) -> Result<()> {
    if db.discard_new_factory(factory_id)? {
        return Ok(());
    }
    match db.get_factory(factory_id)? {
        None => Err(FactoryError::not_found("factory", factory_id)),
        Some(_) => Err(FactoryError::Invalid(format!(
            "factory {factory_id} has worker runs and cannot be discarded"
        ))),
    }
}

/// `data.reason` on the lead's `run_settled` event.
pub const LEAD_ENDED_BY_COMPLETE: &str = "factory_completed";
pub const LEAD_ENDED_BY_ARCHIVE: &str = "factory_archived";

fn end(
    db: &Database,
    factory_id: &str,
    to: FactoryStatus,
    lead_to: RunStatus,
    reason: &str,
) -> Result<Factory> {
    match db.end_factory_with_lead(factory_id, factory_status_sources(to), to, lead_to, reason)? {
        FactoryStatusOutcome::Changed(f) => Ok(f),
        FactoryStatusOutcome::Unchanged(f) => Err(FactoryError::IllegalFactoryStatus {
            factory_id: factory_id.to_string(),
            from: f.status,
            to,
        }),
        FactoryStatusOutcome::ActiveRuns(count) => Err(FactoryError::FactoryHasActiveRuns {
            factory_id: factory_id.to_string(),
            count,
        }),
        FactoryStatusOutcome::NotFound => Err(FactoryError::not_found("factory", factory_id)),
    }
}

/// `active | paused` -> `completed`, settling the lead run `completed` in
/// the same transaction. Refused, with the lead run left as it was, while
/// any non-lead run is unsettled.
pub fn complete_factory_with_lead(db: &Database, factory_id: &str) -> Result<Factory> {
    end(
        db,
        factory_id,
        FactoryStatus::Completed,
        RunStatus::Completed,
        LEAD_ENDED_BY_COMPLETE,
    )
}

/// `active | paused | completed` -> `archived`, settling the lead run
/// `stopped` in the same transaction. Refused, with the lead run left as
/// it was, while any non-lead run is unsettled.
pub fn archive_factory_with_lead(db: &Database, factory_id: &str) -> Result<Factory> {
    end(
        db,
        factory_id,
        FactoryStatus::Archived,
        RunStatus::Stopped,
        LEAD_ENDED_BY_ARCHIVE,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::factory::runs::{RunOutcome, get_run, mark_running, settle_run};
    use crate::factory::test_support::*;
    use crate::model::FactoryEventKind;

    fn running_lead(db: &Database, f: &Factory) -> crate::model::FactoryRun {
        let run = plan_ok(db, f, None, RoleKind::Lead);
        mark_running(db, &run.id, "lead", "lead-session").unwrap()
    }

    fn settled_events(db: &Database, f: &Factory) -> Vec<serde_json::Value> {
        db.list_factory_events(&f.id)
            .unwrap()
            .into_iter()
            .filter(|e| e.kind == FactoryEventKind::RunSettled)
            .map(|e| e.data.unwrap())
            .collect()
    }

    #[test]
    fn complete_settles_the_lead_run_completed() {
        let (db, f) = db_with_factory();
        let lead = running_lead(&db, &f);
        let done = complete_factory_with_lead(&db, &f.id).unwrap();
        assert_eq!(done.status, FactoryStatus::Completed);
        let lead = get_run(&db, &lead.id).unwrap();
        assert_eq!(lead.status, RunStatus::Completed);
        assert!(lead.finished_at.is_some());
        assert_eq!(settled_events(&db, &f)[0]["reason"], LEAD_ENDED_BY_COMPLETE);
        assert_eq!(count(&db, "factory_leases"), 0);
    }

    #[test]
    fn archive_settles_the_lead_run_stopped() {
        let (db, f) = db_with_factory();
        let lead = running_lead(&db, &f);
        let done = archive_factory_with_lead(&db, &f.id).unwrap();
        assert_eq!(done.status, FactoryStatus::Archived);
        assert_eq!(get_run(&db, &lead.id).unwrap().status, RunStatus::Stopped);
        assert_eq!(settled_events(&db, &f)[0]["reason"], LEAD_ENDED_BY_ARCHIVE);
    }

    #[test]
    fn a_refused_end_leaves_the_lead_run_running_and_writes_nothing() {
        let (db, f) = db_with_factory();
        let lead = running_lead(&db, &f);
        let t = add_task(&db, &f, "t");
        let worker = plan_ok(&db, &f, Some(&t), RoleKind::Implement);
        let events = db.list_factory_events(&f.id).unwrap().len();
        for result in [
            complete_factory_with_lead(&db, &f.id),
            archive_factory_with_lead(&db, &f.id),
        ] {
            assert!(matches!(
                result,
                Err(FactoryError::FactoryHasActiveRuns { count: 1, .. })
            ));
            assert_eq!(get_run(&db, &lead.id).unwrap().status, RunStatus::Running);
            assert_eq!(db.get_factory(&f.id).unwrap().unwrap().status, f.status);
            assert_eq!(db.list_factory_events(&f.id).unwrap().len(), events);
        }
        // An illegal move also leaves the lead alone.
        settle_run(&db, &worker.id, RunOutcome::Stopped { reason: None }).unwrap();
        complete_factory_with_lead(&db, &f.id).unwrap();
        assert!(matches!(
            complete_factory_with_lead(&db, &f.id),
            Err(FactoryError::IllegalFactoryStatus { .. })
        ));
        assert!(matches!(
            archive_factory_with_lead(&db, "missing"),
            Err(FactoryError::NotFound { .. })
        ));
    }

    fn lead_input() -> NewLeadRun {
        NewLeadRun {
            role_id: "lead".into(),
            agent: RecipeAgent {
                model: Some("m".into()),
                ..Default::default()
            },
            permission: "full".into(),
            chat_session_id: "lead-session".into(),
            choice_reason: Some("factory created".into()),
        }
    }

    fn new_task(title: &str) -> NewTask {
        NewTask {
            title: title.into(),
            ..Default::default()
        }
    }

    #[test]
    fn create_writes_the_factory_its_backlog_and_a_running_lead_run() {
        let db = Database::open_in_memory().unwrap();
        seed(&db);
        let (f, run) = create_factory_with_lead(
            &db,
            new_factory("lead"),
            vec![new_task("a"), new_task("b")],
            lead_input(),
        )
        .unwrap();
        assert_eq!(f.lead_session_id.as_deref(), Some("lead-session"));
        assert_eq!(
            (run.status, run.role_kind, run.workspace_id.as_deref()),
            (RunStatus::Running, RoleKind::Lead, Some("lead"))
        );
        assert_eq!(run.chat_session_id.as_deref(), Some("lead-session"));
        assert_eq!(run.model.as_deref(), Some("m"));
        assert!(run.started_at.is_some());
        let tasks = crate::factory::state::list_tasks(&db, &f.id).unwrap();
        assert_eq!(
            tasks.iter().map(|t| t.title.as_str()).collect::<Vec<_>>(),
            ["a", "b"]
        );
        let kinds: Vec<_> = db
            .list_factory_events(&f.id)
            .unwrap()
            .into_iter()
            .map(|e| e.kind)
            .collect();
        assert_eq!(
            kinds,
            [FactoryEventKind::Note, FactoryEventKind::RunSpawned]
        );
    }

    #[test]
    fn create_is_all_or_none() {
        let db = Database::open_in_memory().unwrap();
        seed(&db);
        // The lead run's insert fails inside the transaction.
        db.conn()
            .execute_batch(
                "CREATE TRIGGER no_runs BEFORE INSERT ON factory_runs
                 BEGIN SELECT RAISE(ABORT, 'injected'); END;",
            )
            .unwrap();
        let err =
            create_factory_with_lead(&db, new_factory("lead"), vec![new_task("a")], lead_input())
                .unwrap_err();
        assert!(err.to_string().contains("injected"), "{err}");
        for table in [
            "factories",
            "factory_tasks",
            "factory_runs",
            "factory_events",
        ] {
            assert_eq!(count(&db, table), 0, "{table}");
        }
        db.conn().execute_batch("DROP TRIGGER no_runs").unwrap();

        // Refusals write nothing either.
        let mut deps = new_task("b");
        deps.depends_on = vec!["x".into()];
        for (new, tasks) in [
            (new_factory("lead"), vec![deps]),
            (new_factory("lead"), vec![new_task(" ")]),
            (new_factory("nope"), vec![]),
        ] {
            assert!(create_factory_with_lead(&db, new, tasks, lead_input()).is_err());
        }
        assert_eq!(count(&db, "factories"), 0);
    }

    #[test]
    fn discarding_a_new_factory_removes_it_but_not_one_with_workers() {
        let db = Database::open_in_memory().unwrap();
        seed(&db);
        let (f, _) =
            create_factory_with_lead(&db, new_factory("lead"), vec![new_task("a")], lead_input())
                .unwrap();
        discard_new_factory(&db, &f.id).unwrap();
        for table in [
            "factories",
            "factory_tasks",
            "factory_runs",
            "factory_events",
        ] {
            assert_eq!(count(&db, table), 0, "{table}");
        }
        let (f, _) =
            create_factory_with_lead(&db, new_factory("lead"), vec![new_task("a")], lead_input())
                .unwrap();
        let t = &crate::factory::state::list_tasks(&db, &f.id).unwrap()[0];
        let f = db.get_factory(&f.id).unwrap().unwrap();
        plan_ok(&db, &f, Some(t), RoleKind::Implement);
        assert!(matches!(
            discard_new_factory(&db, &f.id),
            Err(FactoryError::Invalid(_))
        ));
        assert_eq!(count(&db, "factories"), 1);
    }

    #[test]
    fn a_running_factorys_lead_workspace_cannot_be_removed() {
        let (db, f) = db_with_factory();
        let t = add_task(&db, &f, "t");
        crate::factory::state::attach_workspace(&db, &t.id, "w1").unwrap();
        let refused = |db: &Database| {
            matches!(
                check_workspace_removable(db, "lead"),
                Err(FactoryError::LeadWorkspaceInUse { ref factory_id, .. }) if *factory_id == f.id
            )
        };
        assert!(refused(&db), "active");
        let err = check_workspace_removable(&db, "lead").unwrap_err();
        assert_eq!(err.code(), "lead_workspace_in_use");
        let text = err.to_string();
        assert!(text.contains("complete or archive the factory first"));
        assert!(text.contains(&format!("\"{}\"", f.name)), "{text}");
        assert!(
            !text.contains(&f.id),
            "names the factory, not its id: {text}"
        );
        crate::factory::state::pause_factory(&db, &f.id).unwrap();
        assert!(refused(&db), "paused");
        // Workers and ordinary workspaces are not guarded.
        check_workspace_removable(&db, "w1").unwrap();
        check_workspace_removable(&db, "w2").unwrap();
        complete_factory_with_lead(&db, &f.id).unwrap();
        check_workspace_removable(&db, "lead").unwrap();
        archive_factory_with_lead(&db, &f.id).unwrap();
        check_workspace_removable(&db, "lead").unwrap();
    }

    #[test]
    fn a_repository_with_a_running_factory_cannot_be_removed() {
        let (db, f) = db_with_factory();
        let err = check_repository_removable(&db, "r1").unwrap_err();
        assert_eq!(err.code(), "lead_workspace_in_use");
        let text = err.to_string();
        assert!(text.contains("complete or archive the factory first"));
        assert!(text.contains(&format!("\"{}\"", f.name)), "{text}");
        assert!(
            !text.contains(&f.id),
            "names the factory, not its id: {text}"
        );
        check_repository_removable(&db, "r2").unwrap();
        crate::factory::state::pause_factory(&db, &f.id).unwrap();
        assert!(check_repository_removable(&db, "r1").is_err(), "paused");
        complete_factory_with_lead(&db, &f.id).unwrap();
        check_repository_removable(&db, "r1").unwrap();
    }

    /// The row deletes refuse on their own, so a call site that forgets
    /// the guard cannot cascade a running factory away.
    #[test]
    fn row_deletes_refuse_a_running_factorys_lead_and_repository() {
        let (db, f) = db_with_factory();
        let refused = |r: rusqlite::Result<()>, what: &str| {
            let e = r.expect_err(what);
            assert!(
                e.to_string()
                    .contains("complete or archive the factory first"),
                "{what}: {e}"
            );
        };
        refused(db.delete_workspace_with_summary("lead"), "with summary");
        refused(db.delete_workspace("lead"), "plain");
        refused(
            db.delete_repository_with_summaries("r1"),
            "repo with summaries",
        );
        refused(db.delete_repository("r1"), "repo");
        // Even an archived lead row (legacy state) is not bulk-deleted.
        db.conn()
            .execute(
                "UPDATE workspaces SET status = 'archived' WHERE id = 'lead'",
                [],
            )
            .unwrap();
        refused(
            db.try_delete_archived_workspace_with_summary("lead")
                .map(|_| ()),
            "bulk",
        );
        assert_eq!(count(&db, "factories"), 1);
        // Other workspaces and repositories delete as before.
        db.delete_workspace_with_summary("w1").unwrap();
        db.delete_repository_with_summaries("r2").unwrap();
        // Once the factory ends, its lead can go.
        complete_factory_with_lead(&db, &f.id).unwrap();
        assert!(
            db.try_delete_archived_workspace_with_summary("lead")
                .unwrap()
        );
    }

    #[test]
    fn a_factory_whose_lead_already_settled_still_ends() {
        let (db, f) = db_with_factory();
        let lead = running_lead(&db, &f);
        settle_run(
            &db,
            &lead.id,
            RunOutcome::Failed {
                error: "brief not sent".into(),
            },
        )
        .unwrap();
        archive_factory_with_lead(&db, &f.id).unwrap();
        // The earlier outcome is kept, not overwritten.
        assert_eq!(get_run(&db, &lead.id).unwrap().status, RunStatus::Failed);
    }
}
