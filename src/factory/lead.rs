//! The lead run lives as long as its factory (D22): it is created with the
//! factory (D26) and settled only by ending the factory. These are the
//! calls every entry point (Tauri, CLI, MCP) uses to create, complete or
//! archive a factory.

use crate::db::Database;
use crate::model::{
    Factory, FactoryRun, FactoryStatus, FactoryTask, RecipeAgent, RoleKind, RunStatus, TaskRisk,
    TaskStage,
};

use super::setup::check_dependency_indexes;
use super::starter::Starter;
use super::state::{
    NewFactory, NewTask, clean_hot_files, clean_title, factory_status_sources, map_create_outcome,
    map_status_outcome, new_factory_row,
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
/// Validated like `state::create_factory` and `state::create_task`.
/// Initial tasks cannot name dependencies by id (the ids do not exist
/// yet); they name them by position with `depends_on_index`, resolved to
/// the new ids here. On any error nothing is written.
pub fn create_factory_with_lead(
    db: &Database,
    new: NewFactory,
    tasks: Vec<NewTask>,
    lead: NewLeadRun,
) -> Result<(Factory, FactoryRun)> {
    create_factory_started_by(db, new, tasks, lead, None, &Starter::Local)
}

/// [`create_factory_with_lead`] for "Save as draft": the factory is
/// written `paused` with its plan and lead run, and marked a draft, so
/// nothing runs and no brief goes out until the first resume
/// ([`start_draft`]). The draft marker is written first, so a factory
/// that exists as a draft is never mistaken for an ordinary paused one;
/// a creation that fails removes the marker again.
pub fn create_draft_factory_with_lead(
    db: &Database,
    new: NewFactory,
    tasks: Vec<NewTask>,
    lead: NewLeadRun,
    source_chat_session_id: Option<&str>,
) -> Result<(Factory, FactoryRun)> {
    let draft = Some(source_chat_session_id);
    create_factory_started_by(db, new, tasks, lead, draft, &Starter::Local)
}

/// [`create_factory_with_lead`], or with `draft` (`Some(source chat)`)
/// [`create_draft_factory_with_lead`], on behalf of `starter`. Those two
/// create for the person at this machine. A person who no longer has the
/// whole machine is refused ([`super::starter`]).
pub fn create_factory_started_by(
    db: &Database,
    mut new: NewFactory,
    tasks: Vec<NewTask>,
    lead: NewLeadRun,
    draft: Option<Option<&str>>,
    starter: &Starter,
) -> Result<(Factory, FactoryRun)> {
    new.lead_session_id = Some(lead.chat_session_id.clone());
    let mut factory = new_factory_row(new.clone())?;
    if draft.is_some() {
        factory.status = FactoryStatus::Paused;
    }
    for t in &tasks {
        if !t.depends_on.is_empty() {
            return Err(FactoryError::Invalid(format!(
                "initial task {:?} has dependencies; add them after creation",
                t.title
            )));
        }
    }
    check_dependency_indexes(&tasks)?;
    let ids: Vec<String> = tasks
        .iter()
        .map(|_| uuid::Uuid::new_v4().to_string())
        .collect();
    let mut rows = Vec::with_capacity(tasks.len());
    for (i, t) in tasks.into_iter().enumerate() {
        let implement_role = super::state::clean_optional_role(
            &factory.recipe,
            t.implement_role.as_deref(),
            RoleKind::Implement,
        )?;
        let review_role = super::state::clean_optional_role(
            &factory.recipe,
            t.review_role.as_deref(),
            RoleKind::Review,
        )?;
        rows.push(FactoryTask {
            id: ids[i].clone(),
            factory_id: factory.id.clone(),
            title: clean_title(&t.title)?,
            spec: t.spec,
            acceptance: t.acceptance,
            out_of_scope: t.out_of_scope,
            stage: TaskStage::Backlog,
            blocked_reason: None,
            risk: t.risk.unwrap_or(TaskRisk::Routine),
            depends_on: t.depends_on_index.iter().map(|&d| ids[d].clone()).collect(),
            hot_files: clean_hot_files(&t.hot_files)?,
            workspace_id: None,
            issue_number: None,
            issue_url: None,
            pr_number: None,
            pr_url: None,
            implement_role,
            review_role,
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
        last_activity_at: None,
    };
    if let Some(source) = draft {
        db.insert_factory_draft(&factory.id, source)?;
    }
    let written = db
        .create_factory_with_lead_checked(&factory, &rows, &run, starter)
        .map_err(FactoryError::from)
        .and_then(|outcome| {
            map_create_outcome(
                outcome,
                new.lead_workspace_id.clone(),
                new.repository_id.clone(),
            )
        });
    let factory = match written {
        Ok(f) => f,
        Err(e) => {
            if draft.is_some()
                && let Err(cleanup) = db.delete_factory_draft(&factory.id)
            {
                tracing::warn!(
                    target: "claudette::factory",
                    factory_id = %factory.id,
                    error = %cleanup,
                    "could not remove the draft marker of a failed creation"
                );
            }
            return Err(e);
        }
    };
    let run = db
        .get_factory_run(&run.id)?
        .ok_or_else(|| FactoryError::not_found("run", &run.id))?;
    Ok((factory, run))
}

/// A draft factory, as [`draft_info`] reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftInfo {
    pub source_chat_session_id: Option<String>,
    /// The first resume has sent the brief.
    pub started: bool,
}

/// `Some` when `factory_id` was saved as a draft.
pub fn draft_info(db: &Database, factory_id: &str) -> Result<Option<DraftInfo>> {
    Ok(db.get_factory_draft(factory_id)?.map(|d| DraftInfo {
        source_chat_session_id: d.source_chat_session_id,
        started: d.started_at.is_some(),
    }))
}

/// Whether `factory_id` was saved as a draft and has never been started.
/// `false` for every factory created before drafts existed.
pub fn never_started(db: &Database, factory_id: &str) -> Result<bool> {
    Ok(draft_info(db, factory_id)?.is_some_and(|d| !d.started))
}

/// Whether the first brief of a just started factory may be sent now. If it
/// was paused meanwhile (its starter was removed, #1487), it is a draft that
/// never started again, and its next resume sends the brief.
pub fn first_brief_may_be_sent(
    db: &Database,
    factory_id: &str,
    source_chat_session_id: Option<&str>,
) -> Result<bool> {
    Ok(db.first_brief_may_be_sent(factory_id, source_chat_session_id)?)
}

/// What [`start_draft`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DraftStartOutcome {
    /// This call started the draft: the caller sends the first brief.
    Started,
    /// Not a draft, or already started: resume it the ordinary way.
    NotADraft,
}

/// Start a never-started draft: move it `paused` -> `active` and claim its
/// first start in one transaction, so of two concurrent resumes exactly
/// one is told to send the brief. The other (and any later resume) gets
/// [`DraftStartOutcome::NotADraft`]. A draft that is not paused (archived)
/// is refused, and so is a `starter` who no longer has the whole machine.
pub fn start_draft(
    db: &Database,
    factory_id: &str,
    starter: &Starter,
) -> Result<DraftStartOutcome> {
    use crate::db::DraftStart;
    match db.start_factory_draft(factory_id, starter)? {
        DraftStart::StarterWithoutAccess => Err(FactoryError::StarterWithoutAccess),
        DraftStart::Started => Ok(DraftStartOutcome::Started),
        DraftStart::AlreadyStarted | DraftStart::NotADraft => Ok(DraftStartOutcome::NotADraft),
        DraftStart::NotPaused => {
            let f = super::state::get_factory(db, factory_id)?;
            Err(FactoryError::IllegalFactoryStatus {
                factory_id: factory_id.to_string(),
                from: f.status,
                to: FactoryStatus::Active,
            })
        }
    }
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
    let sources = factory_status_sources(to);
    let outcome = db.end_factory_with_lead(factory_id, sources, to, lead_to, reason)?;
    map_status_outcome(outcome, factory_id, to)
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

    // ----- dependencies by position and drafts -----

    fn task_after(title: &str, deps: &[usize]) -> NewTask {
        NewTask {
            title: title.into(),
            depends_on_index: deps.to_vec(),
            ..Default::default()
        }
    }

    #[test]
    fn initial_dependencies_by_position_resolve_to_the_new_ids() {
        let db = Database::open_in_memory().unwrap();
        seed(&db);
        let (f, _) = create_factory_with_lead(
            &db,
            new_factory("lead"),
            vec![
                task_after("a", &[2]),
                task_after("b", &[0, 2]),
                task_after("c", &[]),
            ],
            lead_input(),
        )
        .unwrap();
        let tasks = crate::factory::state::list_tasks(&db, &f.id).unwrap();
        let id = |t: &str| tasks.iter().find(|x| x.title == t).unwrap().id.clone();
        let deps = |t: &str| {
            tasks
                .iter()
                .find(|x| x.title == t)
                .unwrap()
                .depends_on
                .clone()
        };
        assert_eq!(deps("a"), [id("c")]);
        assert_eq!(deps("b"), [id("a"), id("c")]);
        assert!(deps("c").is_empty());
    }

    #[test]
    fn bad_dependencies_by_position_write_nothing() {
        let db = Database::open_in_memory().unwrap();
        seed(&db);
        for tasks in [
            vec![task_after("a", &[0])],
            vec![task_after("a", &[1])],
            vec![task_after("a", &[1]), task_after("b", &[0])],
        ] {
            assert!(
                create_factory_with_lead(&db, new_factory("lead"), tasks, lead_input()).is_err()
            );
        }
        assert_eq!(count(&db, "factories"), 0);
        // Outside a new factory's plan positions mean nothing: refused.
        let (db, f) = db_with_factory();
        let mut t = task_after("x", &[0]);
        t.factory_id = f.id.clone();
        assert!(
            crate::factory::state::create_task(&db, t)
                .unwrap_err()
                .to_string()
                .contains("depends_on_index")
        );
    }

    fn draft(db: &Database) -> Factory {
        create_draft_factory_with_lead(
            db,
            new_factory("lead"),
            vec![new_task("a")],
            lead_input(),
            Some("chat-1"),
        )
        .unwrap()
        .0
    }

    #[test]
    fn a_draft_is_created_paused_and_never_started() {
        let db = Database::open_in_memory().unwrap();
        seed(&db);
        let f = draft(&db);
        assert_eq!(f.status, FactoryStatus::Paused);
        assert!(never_started(&db, &f.id).unwrap());
        assert_eq!(
            draft_info(&db, &f.id)
                .unwrap()
                .unwrap()
                .source_chat_session_id
                .as_deref(),
            Some("chat-1")
        );
        let snap = crate::factory::status::factory_status(&db, &f.id).unwrap();
        assert!(snap.never_started);
        // An ordinary factory, and every factory from before drafts, is not.
        let (db2, ordinary) = db_with_factory();
        assert!(!never_started(&db2, &ordinary.id).unwrap());
        assert!(
            !crate::factory::status::factory_status(&db2, &ordinary.id)
                .unwrap()
                .never_started
        );
        assert_eq!(
            start_draft(&db2, &ordinary.id, &Starter::Local).unwrap(),
            DraftStartOutcome::NotADraft
        );
    }

    #[test]
    fn a_failed_draft_creation_leaves_no_marker() {
        let db = Database::open_in_memory().unwrap();
        seed(&db);
        // "other" belongs to r2: refused after the marker was written.
        assert!(
            create_draft_factory_with_lead(&db, new_factory("other"), vec![], lead_input(), None)
                .is_err()
        );
        assert_eq!(count(&db, "factory_drafts"), 0);
        assert_eq!(count(&db, "factories"), 0);
    }

    #[test]
    fn a_draft_starts_exactly_once_under_concurrent_resumes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("claudette.db");
        let db = Database::open(&path).unwrap();
        seed(&db);
        let f = draft(&db);
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(4));
        let handles: Vec<_> = (0..4)
            .map(|_| {
                let (path, id, barrier) = (path.clone(), f.id.clone(), barrier.clone());
                std::thread::spawn(move || {
                    let db = Database::open(&path).unwrap();
                    barrier.wait();
                    start_draft(&db, &id, &Starter::Local).unwrap()
                })
            })
            .collect();
        let started = handles
            .into_iter()
            .map(|h| h.join().unwrap())
            .filter(|o| *o == DraftStartOutcome::Started)
            .count();
        assert_eq!(started, 1);
        assert_eq!(
            db.get_factory(&f.id).unwrap().unwrap().status,
            FactoryStatus::Active
        );
        assert!(!never_started(&db, &f.id).unwrap());
        // Pause and resume later: never a second first start.
        crate::factory::state::pause_factory(&db, &f.id).unwrap();
        assert_eq!(
            start_draft(&db, &f.id, &Starter::Local).unwrap(),
            DraftStartOutcome::NotADraft
        );
        let firsts = db
            .list_factory_events(&f.id)
            .unwrap()
            .into_iter()
            .filter(|e| e.data.as_ref().is_some_and(|d| d["first_start"] == true))
            .count();
        assert_eq!(firsts, 1);
    }

    #[test]
    fn an_archived_draft_cannot_start_and_archiving_cleans_up_its_marker_with_the_row() {
        let db = Database::open_in_memory().unwrap();
        seed(&db);
        let f = draft(&db);
        archive_factory_with_lead(&db, &f.id).unwrap();
        assert!(matches!(
            start_draft(&db, &f.id, &Starter::Local),
            Err(FactoryError::IllegalFactoryStatus { .. })
        ));
        assert!(
            never_started(&db, &f.id).unwrap(),
            "the refused start claimed nothing"
        );
        // The snapshot does not offer a start for a factory not paused.
        assert!(
            !super::super::status::factory_status(&db, &f.id)
                .unwrap()
                .never_started
        );
        // Deleting the factory (its lead workspace going) drops the marker.
        db.conn()
            .execute("DELETE FROM factories WHERE id = ?1", [&f.id])
            .unwrap();
        assert_eq!(count(&db, "factory_drafts"), 0);
    }
}
