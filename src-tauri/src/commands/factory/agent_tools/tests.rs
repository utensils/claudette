//! The factory tools end to end below the bridge: authorization in core,
//! then the real factory functions against [`FakeHost`] (a real database,
//! no agents). Two factories, A and B.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use claudette::agent_mcp::tools::factory::{
    self as t, LEAD_TOOLS, REPORT_SUBMIT, codes, definitions, reviewer_report_submit_example,
};
use claudette::factory::lead::{NewLeadRun, create_factory_with_lead};
use claudette::factory::recipe::default_recipe;
use claudette::factory::runs;
use claudette::factory::state::{self as fstate, NewFactory, NewTask};
use claudette::model::{
    AgentStatus, Factory, FactoryEventKind, FactoryRun, FactoryTask, Repository, RunStatus,
    TaskStage, Workspace, WorkspaceStatus,
};

use super::*;
use crate::commands::factory::host::fake::{Call, FakeHost};
use crate::commands::factory::manage::{CmdResult, CreateStep, CreatedLeadWorkspace};

/// The management host: lead operations use only `db_path` and
/// `factory_updated`.
struct Manager {
    db_path: PathBuf,
    announced: Mutex<Vec<String>>,
    /// Factories whose lead a call woke. Only the owner's paths do (D37).
    woken: Mutex<Vec<String>>,
    /// Workspaces archived (`task_restart` archives an active old one).
    archived: Mutex<Vec<String>>,
}

impl ManageHost for Manager {
    fn membership(&self) -> Option<&claudette::factory::membership::Membership> {
        None
    }

    fn db_path(&self) -> &Path {
        &self.db_path
    }
    async fn create_lead_workspace(
        &self,
        _: &claudette::factory::workspace_hold::WorkspaceHold,
        _: &str,
        _: Option<&str>,
    ) -> CmdResult<CreatedLeadWorkspace> {
        unreachable!()
    }
    async fn discard_workspace(&self, _: &str) {
        unreachable!()
    }
    async fn send_prompt(
        &self,
        _: &str,
        _: String,
        _: &claudette::model::RecipeAgent,
        _: &str,
    ) -> Result<(), String> {
        unreachable!()
    }
    async fn archive_workspace(&self, id: &str) -> Result<(), String> {
        self.archived.lock().unwrap().push(id.to_string());
        Ok(())
    }
    async fn stop_session(&self, _: &str) -> Result<(), String> {
        unreachable!()
    }
    fn try_begin_create(&self, _: &str) -> bool {
        unreachable!()
    }
    fn end_create(&self, _: &str) {
        unreachable!()
    }
    fn factory_updated(&self, factory_id: &str) {
        self.announced.lock().unwrap().push(factory_id.to_string());
    }
    fn wake_lead(&self, factory_id: &str) {
        self.woken.lock().unwrap().push(factory_id.to_string());
    }
    fn checkpoint(&self, _: CreateStep) -> Result<(), String> {
        Ok(())
    }
}

struct Fx {
    _dir: tempfile::TempDir,
    path: PathBuf,
    fake: Arc<FakeHost>,
    host: Host,
    manager: Manager,
    a: Factory,
    b: Factory,
    lead_a: String,
    lead_b: String,
}

fn repo(path: &str) -> Repository {
    Repository {
        id: "r1".into(),
        path: path.into(),
        name: "r1".into(),
        path_slug: "r1".into(),
        icon: None,
        created_at: String::new(),
        setup_script: None,
        custom_instructions: None,
        sort_order: 0,
        branch_rename_preferences: None,
        setup_script_auto_run: false,
        archive_script: None,
        archive_script_auto_run: false,
        base_branch: Some("main".into()),
        default_remote: None,
        required_inputs: None,
        path_valid: true,
    }
}

fn workspace(id: &str) -> Workspace {
    Workspace {
        id: id.into(),
        repository_id: "r1".into(),
        name: id.into(),
        branch_name: format!("claudette/{id}"),
        worktree_path: Some(format!("/tmp/{id}")),
        status: WorkspaceStatus::Active,
        agent_status: AgentStatus::Idle,
        status_line: String::new(),
        created_at: String::new(),
        sort_order: 0,
        input_values: None,
        sleeping: false,
        code_trust: claudette::model::CodeTrust::Trusted,
    }
}

/// A factory led by `lead_ws`'s default session, as T6a creates it.
fn factory(db: &Database, lead_ws: &str, name: &str) -> (Factory, String) {
    db.insert_workspace(&workspace(lead_ws)).unwrap();
    let session = db
        .default_session_id_for_workspace(lead_ws)
        .unwrap()
        .unwrap();
    let (factory, _) = create_factory_with_lead(
        db,
        NewFactory {
            repository_id: "r1".into(),
            lead_workspace_id: lead_ws.into(),
            lead_session_id: None,
            name: name.into(),
            goal: "Ship".into(),
            recipe: default_recipe(),
            permissions: Default::default(),
            max_workers: 3,
            budget_usd: None,
            delivery_mode: None,
            integration_branch: None,
        },
        vec![
            NewTask {
                title: format!("{name} one"),
                hot_files: vec![format!("src/{name}1.rs")],
                ..Default::default()
            },
            NewTask {
                title: format!("{name} two"),
                hot_files: vec![format!("src/{name}2.rs")],
                ..Default::default()
            },
        ],
        NewLeadRun {
            role_id: "lead".into(),
            agent: Default::default(),
            permission: "full".into(),
            chat_session_id: session.clone(),
            choice_reason: None,
        },
    )
    .unwrap();
    (factory, session)
}

fn fx() -> Fx {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("claudette.db");
    let db = Database::open(&path).unwrap();
    db.insert_repository(&repo(&dir.path().to_string_lossy()))
        .unwrap();
    let (a, lead_a) = factory(&db, "lead-a", "Alpha");
    let (b, lead_b) = factory(&db, "lead-b", "Beta");
    let fake = FakeHost::new(&path);
    let host = fake.host();
    Fx {
        _dir: dir,
        manager: Manager {
            db_path: path.clone(),
            announced: Mutex::default(),
            woken: Mutex::default(),
            archived: Mutex::default(),
        },
        path,
        fake,
        host,
        a,
        b,
        lead_a,
        lead_b,
    }
}

impl Fx {
    fn db(&self) -> Database {
        Database::open(&self.path).unwrap()
    }

    async fn call(&self, session: &str, tool: &str, args: Value) -> Result<Value, ToolError> {
        dispatch(&self.host, &self.manager, session, tool, args).await
    }

    fn tasks(&self, f: &Factory) -> Vec<FactoryTask> {
        fstate::list_tasks(&self.db(), &f.id).unwrap()
    }

    fn run(&self, id: &str) -> FactoryRun {
        runs::get_run(&self.db(), id).unwrap()
    }

    fn woken(&self) -> usize {
        self.manager.woken.lock().unwrap().len()
    }

    fn events(&self, f: &Factory) -> usize {
        self.db().list_factory_events(&f.id).unwrap().len()
    }

    fn runs(&self, f: &Factory) -> Vec<FactoryRun> {
        self.db().list_factory_runs(&f.id).unwrap()
    }

    /// A's and B's runs and event counts, to compare before and after.
    fn snapshot(&self) -> (Vec<FactoryRun>, Vec<FactoryRun>, usize, usize, usize) {
        (
            self.runs(&self.a),
            self.runs(&self.b),
            self.events(&self.a),
            self.events(&self.b),
            self.fake.calls().len(),
        )
    }
}

fn example(name: &str) -> Value {
    definitions()
        .into_iter()
        .find(|d| d.name == name)
        .unwrap()
        .example
}

/// `example` with its id placeholders replaced.
fn filled(name: &str, task_id: &str, run_id: &str) -> Value {
    let text = example(name)
        .to_string()
        .replace("<task_id>", task_id)
        .replace("<run_id>", run_id);
    serde_json::from_str(&text).unwrap()
}

fn str_of<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or_else(|| panic!("{key} in {v}"))
}

// ----- every tool, from its documented example -----

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_lead_tool_runs_its_documented_example_on_the_callers_factory() {
    let fx = fx();
    let lead = fx.lead_a.as_str();
    let [a1, a2] = [fx.tasks(&fx.a)[0].clone(), fx.tasks(&fx.a)[1].clone()];

    let status = fx
        .call(lead, t::FACTORY_STATUS, example(t::FACTORY_STATUS))
        .await
        .unwrap();
    assert_eq!(str_of(&status, "factory_id"), fx.a.id);

    let roles = fx.call(lead, t::ROLES, example(t::ROLES)).await.unwrap();
    let ids: Vec<&str> = roles["roles"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| str_of(r, "id"))
        .collect();
    assert!(
        ids.contains(&"implement-routine") && !ids.contains(&"lead"),
        "{ids:?}"
    );
    // The tool also carries the recipe's guidance, as it stands now.
    assert_eq!(str_of(&roles, "guidance"), default_recipe().guidance);
    let mut recipe = fx.a.recipe.clone();
    recipe.guidance = "Send auth work to implement-risky.".into();
    manage::update_factory_settings_with(
        &fx.manager,
        &fx.a.id,
        fstate::FactorySettingsPatch {
            recipe: Some(recipe),
            ..Default::default()
        },
    )
    .unwrap();
    let roles = fx.call(lead, t::ROLES, example(t::ROLES)).await.unwrap();
    assert_eq!(
        str_of(&roles, "guidance"),
        "Send auth work to implement-risky."
    );

    let created = fx
        .call(lead, t::TASK_CREATE, example(t::TASK_CREATE))
        .await
        .unwrap();
    let new_task = fstate::get_task(&fx.db(), str_of(&created, "task_id")).unwrap();
    assert_eq!(new_task.factory_id, fx.a.id);
    assert_eq!(new_task.title, "Add CSV export");

    let updated = fx
        .call(lead, t::TASK_UPDATE, filled(t::TASK_UPDATE, &a2.id, ""))
        .await
        .unwrap();
    assert_eq!(str_of(&updated, "task_id"), a2.id);
    let a2_now = fstate::get_task(&fx.db(), &a2.id).unwrap();
    assert!(a2_now.blocked_reason.is_some());
    assert_eq!(
        a2_now.acceptance,
        vec!["The file has one row per visible order"]
    );

    // run_spawn returns at once with the run; the brief went to its session.
    let spawned = fx
        .call(lead, t::RUN_SPAWN, filled(t::RUN_SPAWN, &a1.id, ""))
        .await
        .unwrap();
    let run_id = str_of(&spawned, "run_id").to_string();
    let worker = str_of(&spawned, "chat_session_id").to_string();
    assert_eq!(fx.run(&run_id).status, RunStatus::Running);
    assert_eq!(fx.fake.sends().len(), 1);
    assert_eq!(fx.fake.sends()[0].0, worker);

    let report = fx
        .call(lead, t::RUN_REPORT, filled(t::RUN_REPORT, "", &run_id))
        .await
        .unwrap();
    assert_eq!(str_of(&report, "run_id"), run_id);
    assert!(report["report"].is_null());

    let stopped = fx
        .call(lead, t::RUN_STOP, filled(t::RUN_STOP, "", &run_id))
        .await
        .unwrap();
    assert_eq!(stopped["status"], "stopped");
    assert!(fx.fake.calls().contains(&Call::Stop {
        session: worker.clone()
    }));

    let resumed = fx
        .call(lead, t::RUN_RESUME, filled(t::RUN_RESUME, "", &run_id))
        .await
        .unwrap();
    let fix = fx.run(str_of(&resumed, "run_id"));
    assert_eq!(fix.parent_run_id.as_deref(), Some(run_id.as_str()));
    assert_eq!(fix.status, RunStatus::Running);

    // The fix round reports; then the task can be reviewed.
    let fix_session = str_of(&resumed, "chat_session_id").to_string();
    fx.call(&fix_session, REPORT_SUBMIT, example(REPORT_SUBMIT))
        .await
        .unwrap();
    let review = fx
        .call(lead, t::REVIEW_SPAWN, filled(t::REVIEW_SPAWN, &a1.id, ""))
        .await
        .unwrap();
    let reviewers = review["runs"].as_array().unwrap();
    assert_eq!(reviewers.len(), 1);
    let reviewer_run = fx.run(str_of(&reviewers[0], "run_id"));
    assert_eq!(reviewer_run.permission.as_deref(), Some("review"));

    let decision = fx
        .call(lead, t::DECISION_RECORD, example(t::DECISION_RECORD))
        .await
        .unwrap();
    assert_eq!(decision["decision"], "D1");
    let action = fx
        .call(
            lead,
            t::OWNER_ACTION_ADD,
            filled(t::OWNER_ACTION_ADD, &a2.id, ""),
        )
        .await
        .unwrap();
    let lesson = fx
        .call(lead, t::LESSON_RECORD, example(t::LESSON_RECORD))
        .await
        .unwrap();
    let kinds: Vec<(i64, FactoryEventKind)> = fx
        .db()
        .list_factory_events(&fx.a.id)
        .unwrap()
        .into_iter()
        .map(|e| (e.id, e.kind))
        .collect();
    assert!(kinds.contains(&(
        action["action_id"].as_i64().unwrap(),
        FactoryEventKind::OwnerAction
    )));
    assert!(kinds.contains(&(
        lesson["event_id"].as_i64().unwrap(),
        FactoryEventKind::Lesson
    )));

    // The review is still running: the task cannot be started over yet.
    let err = fx
        .call(lead, t::TASK_RESTART, filled(t::TASK_RESTART, &a1.id, ""))
        .await
        .unwrap_err();
    assert_eq!(err.code, "task_has_active_run", "{err}");
    fx.call(
        lead,
        t::RUN_STOP,
        json!({ "run_id": str_of(&reviewers[0], "run_id") }),
    )
    .await
    .unwrap();
    let restarted = fx
        .call(lead, t::TASK_RESTART, filled(t::TASK_RESTART, &a1.id, ""))
        .await
        .unwrap();
    assert_eq!(restarted["stage"], "backlog");
    assert_eq!(restarted["old_workspace"], "archived");
    assert_eq!(
        *fx.manager.archived.lock().unwrap(),
        vec![str_of(&spawned, "workspace_id").to_string()]
    );

    // Nothing of B was touched.
    assert_eq!(fx.runs(&fx.b).len(), 1, "only B's lead run");
    assert!(
        fx.manager
            .announced
            .lock()
            .unwrap()
            .iter()
            .all(|f| f == &fx.a.id)
    );
    // Every lead tool ran once above: none of them wakes the lead (D37).
    assert_eq!(fx.woken(), 0);
}

// ----- report_submit -----

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn report_submit_settles_the_callers_run_once_and_keeps_it_open_on_an_invalid_report() {
    let fx = fx();
    let lead = fx.lead_a.as_str();
    let a1 = fx.tasks(&fx.a)[0].clone();
    let spawned = fx
        .call(lead, t::RUN_SPAWN, filled(t::RUN_SPAWN, &a1.id, ""))
        .await
        .unwrap();
    let run_id = str_of(&spawned, "run_id").to_string();
    let worker = str_of(&spawned, "chat_session_id").to_string();

    // A reviewer-shaped report from a worker: refused, run stays open.
    let err = fx
        .call(&worker, REPORT_SUBMIT, reviewer_report_submit_example())
        .await
        .unwrap_err();
    assert_eq!(err.code, "invalid_report", "{err}");
    assert_eq!(fx.run(&run_id).status, RunStatus::Running);

    // Corrected: settles, once.
    let ok = fx
        .call(&worker, REPORT_SUBMIT, example(REPORT_SUBMIT))
        .await
        .unwrap();
    assert_eq!(ok["status"], "completed");
    assert_eq!(ok["newly_settled"], true);
    assert_eq!(fx.run(&run_id).status, RunStatus::Completed);
    let err = fx
        .call(&worker, REPORT_SUBMIT, example(REPORT_SUBMIT))
        .await
        .unwrap_err();
    assert_eq!(err.code, codes::NO_ACTIVE_RUN);
    let settles = fx
        .db()
        .list_factory_events(&fx.a.id)
        .unwrap()
        .iter()
        .filter(|e| e.kind == FactoryEventKind::RunSettled && e.run_id.as_deref() == Some(&run_id))
        .count();
    assert_eq!(settles, 1);

    // A reviewer cannot submit a worker report.
    let review = fx
        .call(lead, t::REVIEW_SPAWN, filled(t::REVIEW_SPAWN, &a1.id, ""))
        .await
        .unwrap();
    let reviewer = str_of(&review["runs"][0], "chat_session_id").to_string();
    let reviewer_run = str_of(&review["runs"][0], "run_id").to_string();
    let err = fx
        .call(&reviewer, REPORT_SUBMIT, example(REPORT_SUBMIT))
        .await
        .unwrap_err();
    assert_eq!(err.code, "invalid_report", "{err}");
    assert_eq!(fx.run(&reviewer_run).status, RunStatus::Running);
    fx.call(&reviewer, REPORT_SUBMIT, reviewer_report_submit_example())
        .await
        .unwrap();
    assert_eq!(fx.run(&reviewer_run).status, RunStatus::Completed);
    // The worker's settled run was not touched by the reviewer's report.
    assert!(fx.run(&run_id).report.unwrap().get("status").is_some());
}

// ----- refusals reach nothing -----

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refused_calls_reach_no_function_and_change_nothing() {
    let fx = fx();
    let a1 = fx.tasks(&fx.a)[0].clone();
    let spawned = fx
        .call(&fx.lead_a, t::RUN_SPAWN, filled(t::RUN_SPAWN, &a1.id, ""))
        .await
        .unwrap();
    let a_run = str_of(&spawned, "run_id").to_string();
    let worker = str_of(&spawned, "chat_session_id").to_string();
    let before = fx.snapshot();

    // B's lead names A's run, task or lead run: not found.
    let a_lead_run = runs::run_for_session(&fx.db(), &fx.lead_a)
        .unwrap()
        .unwrap();
    for (tool, args) in [
        (t::RUN_STOP, json!({ "run_id": a_run })),
        (t::RUN_STOP, json!({ "run_id": a_lead_run.id })),
        (t::RUN_RESUME, json!({ "run_id": a_run })),
        (t::RUN_REPORT, json!({ "run_id": a_run })),
        (
            t::RUN_SPAWN,
            json!({ "task_id": a1.id, "role_id": "implement-routine" }),
        ),
        (t::REVIEW_SPAWN, json!({ "task_id": a1.id })),
        (
            t::TASK_UPDATE,
            json!({ "task_id": a1.id, "stage": "backlog" }),
        ),
        (
            t::TASK_RESTART,
            json!({ "task_id": a1.id, "reason": "again" }),
        ),
    ] {
        let err = fx.call(&fx.lead_b, tool, args.clone()).await.unwrap_err();
        assert_eq!(err.code, "not_found", "{tool} {args}: {err}");
    }
    // A worker, or an ordinary session, is not a lead.
    for session in [worker.as_str(), "ordinary-session"] {
        for tool in LEAD_TOOLS {
            let err = fx
                .call(session, tool, json!({ "run_id": a_run }))
                .await
                .unwrap_err();
            assert_eq!(err.code, codes::NOT_A_FACTORY_LEAD, "{tool} as {session}");
        }
    }
    // A lead has no run to report for.
    let err = fx
        .call(&fx.lead_a, REPORT_SUBMIT, example(REPORT_SUBMIT))
        .await
        .unwrap_err();
    assert_eq!(err.code, codes::NO_ACTIVE_RUN);
    assert_eq!(fx.snapshot(), before);
    assert_eq!(fx.run(&a_run).status, RunStatus::Running);
    assert_eq!(
        fstate::get_task(&fx.db(), &a1.id).unwrap().stage,
        TaskStage::InFlight
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_partial_task_update_says_what_was_applied() {
    let fx = fx();
    let a2 = fx.tasks(&fx.a)[1].clone();
    // The spec applies; the move from backlog to in_review is illegal.
    let err = fx
        .call(
            &fx.lead_a,
            t::TASK_UPDATE,
            json!({ "task_id": a2.id, "spec": "new spec", "stage": "in_review" }),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, "illegal_stage_move", "{err}");
    assert!(
        err.message.ends_with("(already applied: definition)"),
        "{err}"
    );
    assert_eq!(fstate::get_task(&fx.db(), &a2.id).unwrap().spec, "new spec");
}

// ----- D32: the owner approves done -----

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_lead_moves_a_task_to_done_only_after_the_owner_approves_it() {
    let fx = fx();
    let lead = fx.lead_a.as_str();
    let [a1, a2] = [fx.tasks(&fx.a)[0].clone(), fx.tasks(&fx.a)[1].clone()];
    let to = |task: &FactoryTask, stage: &str| json!({ "task_id": task.id, "stage": stage });
    // Other moves are not gated.
    for stage in ["in_flight", "in_review", "awaiting_approval"] {
        fx.call(lead, t::TASK_UPDATE, to(&a1, stage)).await.unwrap();
    }
    let stage_of = |id: &str| fstate::get_task(&fx.db(), id).unwrap().stage;
    let refused = |r: Result<Value, ToolError>| {
        let err = r.unwrap_err();
        assert_eq!(err.code, codes::APPROVAL_REQUIRED, "{err}");
        err
    };

    // No approval asked: refused, and nothing else in the call applies.
    let err = refused(
        fx.call(
            lead,
            t::TASK_UPDATE,
            json!({ "task_id": a1.id, "spec": "changed", "stage": "done" }),
        )
        .await,
    );
    assert!(err.message.contains("owner_action_add"), "{err}");
    assert_eq!(stage_of(&a1.id), TaskStage::AwaitingApproval);
    assert_ne!(fstate::get_task(&fx.db(), &a1.id).unwrap().spec, "changed");

    // An approval completed for a different task does not count.
    let other = fx
        .call(
            lead,
            t::OWNER_ACTION_ADD,
            json!({ "text": "approve a2", "task_id": a2.id }),
        )
        .await
        .unwrap();
    manage::complete_factory_owner_action_with(
        &fx.manager,
        &fx.a.id,
        other["action_id"].as_i64().unwrap(),
        None,
    )
    .unwrap();
    refused(fx.call(lead, t::TASK_UPDATE, to(&a1, "done")).await);

    // Asked and still open: refused.
    let ask = fx
        .call(
            lead,
            t::OWNER_ACTION_ADD,
            json!({ "text": "approve a1", "task_id": a1.id }),
        )
        .await
        .unwrap();
    let err = refused(fx.call(lead, t::TASK_UPDATE, to(&a1, "done")).await);
    let open = format!("owner action {} is still open", ask["action_id"]);
    assert!(err.message.contains(&open), "{err}");
    assert_eq!(stage_of(&a1.id), TaskStage::AwaitingApproval);
    // No agent tool wakes the lead; the owner's completion above did, once.
    assert_eq!(fx.woken(), 1);

    // The owner asks for changes (D38): the ask closes and done stays refused.
    crate::commands::factory::insights::request_factory_task_changes_with(
        &fx.manager,
        &fx.a.id,
        &a1.id,
        "add tests",
    )
    .unwrap();
    assert_eq!(fx.woken(), 2);
    let err = refused(fx.call(lead, t::TASK_UPDATE, to(&a1, "done")).await);
    assert!(err.message.contains("requested changes"), "{err}");
    let ask = fx
        .call(
            lead,
            t::OWNER_ACTION_ADD,
            json!({ "text": "approve a1 again", "task_id": a1.id }),
        )
        .await
        .unwrap();
    assert_eq!(fx.woken(), 2, "owner_action_add does not wake");

    // The owner completes the new ask: done is allowed.
    manage::complete_factory_owner_action_with(
        &fx.manager,
        &fx.a.id,
        ask["action_id"].as_i64().unwrap(),
        Some("approved"),
    )
    .unwrap();
    assert_eq!(fx.woken(), 3);
    fx.call(lead, t::TASK_UPDATE, to(&a1, "done"))
        .await
        .unwrap();
    assert_eq!(stage_of(&a1.id), TaskStage::Done);
    assert_eq!(fx.woken(), 3, "moving to done wakes nobody");

    // The owner's own surface is not gated (same core move the UI/CLI use).
    let b1 = fx.tasks(&fx.b)[0].clone();
    for stage in [
        TaskStage::InFlight,
        TaskStage::InReview,
        TaskStage::AwaitingApproval,
        TaskStage::Done,
    ] {
        fstate::move_task(&fx.db(), &b1.id, stage, None).unwrap();
    }
}

// ----- a paused factory -----

/// Paused: the lead keeps its tools. Reads, task edits, stops, decisions
/// and owner actions work; starting a run is refused by the core.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_paused_factory_lets_its_lead_read_and_edit_but_not_start_runs() {
    let fx = fx();
    let lead = fx.lead_a.as_str();
    let [a1, a2] = [fx.tasks(&fx.a)[0].clone(), fx.tasks(&fx.a)[1].clone()];
    let spawned = fx
        .call(lead, t::RUN_SPAWN, filled(t::RUN_SPAWN, &a1.id, ""))
        .await
        .unwrap();
    let run_id = str_of(&spawned, "run_id").to_string();
    fstate::pause_factory(&fx.db(), &fx.a.id).unwrap();

    let mut outcomes = Vec::new();
    for (tool, args) in [
        (t::FACTORY_STATUS, example(t::FACTORY_STATUS)),
        (t::ROLES, example(t::ROLES)),
        (t::TASK_CREATE, example(t::TASK_CREATE)),
        (t::TASK_UPDATE, filled(t::TASK_UPDATE, &a2.id, "")),
        (t::RUN_REPORT, filled(t::RUN_REPORT, "", &run_id)),
        (t::DECISION_RECORD, example(t::DECISION_RECORD)),
        (t::OWNER_ACTION_ADD, filled(t::OWNER_ACTION_ADD, &a2.id, "")),
        (t::LESSON_RECORD, example(t::LESSON_RECORD)),
        (t::RUN_SPAWN, filled(t::RUN_SPAWN, &a2.id, "")),
        (t::RUN_STOP, filled(t::RUN_STOP, "", &run_id)),
        (t::TASK_RESTART, filled(t::TASK_RESTART, &a1.id, "")),
        (t::RUN_RESUME, filled(t::RUN_RESUME, "", &run_id)),
        (t::REVIEW_SPAWN, filled(t::REVIEW_SPAWN, &a1.id, "")),
    ] {
        let got = match fx.call(lead, tool, args).await {
            Ok(_) => "ok".to_string(),
            Err(e) => e.code,
        };
        outcomes.push((tool, got));
    }
    let want = [
        (t::FACTORY_STATUS, "ok"),
        (t::ROLES, "ok"),
        (t::TASK_CREATE, "ok"),
        (t::TASK_UPDATE, "ok"),
        (t::RUN_REPORT, "ok"),
        (t::DECISION_RECORD, "ok"),
        (t::OWNER_ACTION_ADD, "ok"),
        (t::LESSON_RECORD, "ok"),
        (t::RUN_SPAWN, "spawn_refused"),
        (t::RUN_STOP, "ok"),
        (t::TASK_RESTART, "factory_not_active"),
        (t::RUN_RESUME, "spawn_refused"),
        (t::REVIEW_SPAWN, "spawn_refused"),
    ];
    let got: Vec<(&str, &str)> = outcomes.iter().map(|(t, c)| (*t, c.as_str())).collect();
    assert_eq!(got, want);
    // Nothing new started while paused: only the run spawned before the
    // pause (now stopped) and the lead's.
    assert_eq!(fx.runs(&fx.a).len(), 2);
}

// ----- listing -----

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_session_that_had_a_run_keeps_report_submit_listed() {
    let fx = fx();
    let a1 = fx.tasks(&fx.a)[0].clone();
    let spawned = fx
        .call(&fx.lead_a, t::RUN_SPAWN, filled(t::RUN_SPAWN, &a1.id, ""))
        .await
        .unwrap();
    let worker = str_of(&spawned, "chat_session_id").to_string();
    fx.call(&worker, REPORT_SUBMIT, example(REPORT_SUBMIT))
        .await
        .unwrap();
    // Settled: still listed (a fix round may reuse this process), but a
    // call has nothing to settle.
    let listed = list(&fx.path, &worker).data.unwrap();
    assert_eq!(listed.as_array().unwrap().len(), 1);
    assert_eq!(listed[0]["name"], REPORT_SUBMIT);
    let err = fx
        .call(&worker, REPORT_SUBMIT, example(REPORT_SUBMIT))
        .await
        .unwrap_err();
    assert_eq!(err.code, codes::NO_ACTIVE_RUN);
}

#[test]
fn listing_follows_the_session() {
    let fx = fx();
    let names = |session: &str| -> Vec<String> {
        let resp = list(&fx.path, session);
        assert!(resp.ok, "{resp:?}");
        resp.data
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(names(&fx.lead_a), LEAD_TOOLS);
    assert_eq!(names(&fx.lead_b), LEAD_TOOLS);
    assert!(names("ordinary-session").is_empty());
}

/// The sink hands this module the bridge's own session: the caller can
/// never come from the agent.
#[test]
fn the_sink_passes_its_bridge_session_as_the_caller() {
    let sink = include_str!("../../../agent_mcp_sink.rs");
    assert!(
        sink.contains("crate::commands::factory::agent_tools::list(&db_path, &chat_session_id)")
    );
    assert!(sink.contains(
        "crate::commands::factory::agent_tools::call(&app, &chat_session_id, &name, arguments)"
    ));
    // `chat_session_id` there is the sink's own field, bound once per bridge.
    assert!(sink.contains("let chat_session_id = self.chat_session_id.clone();"));
}

// ----- review rounds (T11) -----

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_second_review_round_surfaces_review_in_progress_to_the_lead() {
    let fx = fx();
    let lead = fx.lead_a.as_str();
    // Two reviewers on A's review role.
    let mut factory = fstate::get_factory(&fx.db(), &fx.a.id).unwrap();
    for role in &mut factory.recipe.roles {
        if role.kind == claudette::model::RoleKind::Review {
            let agent = |b: &str| claudette::model::RecipeAgent {
                backend_id: Some(b.into()),
                model: Some(format!("{b}-model")),
                effort: None,
                ..Default::default()
            };
            role.agents = vec![agent("codex"), agent("antigravity")];
        }
    }
    fx.db().update_factory(&factory).unwrap();
    let a1 = fx.tasks(&fx.a)[0].clone();
    let spawned = fx
        .call(lead, t::RUN_SPAWN, filled(t::RUN_SPAWN, &a1.id, ""))
        .await
        .unwrap();
    let worker = str_of(&spawned, "chat_session_id").to_string();
    fx.call(&worker, REPORT_SUBMIT, example(REPORT_SUBMIT))
        .await
        .unwrap();
    let review = fx
        .call(lead, t::REVIEW_SPAWN, filled(t::REVIEW_SPAWN, &a1.id, ""))
        .await
        .unwrap();
    assert_eq!(review["runs"].as_array().unwrap().len(), 2);
    let err = fx
        .call(lead, t::REVIEW_SPAWN, filled(t::REVIEW_SPAWN, &a1.id, ""))
        .await
        .unwrap_err();
    assert_eq!(err.code, "review_in_progress", "{}", err.message);
}

// ----- T17: approval withdrawn between authorization and the move -----

/// The reported race, step by step: the call is authorized while the round
/// stands approved, the owner's "Request changes" commits, then the call
/// runs. The move reads the round again inside its own transaction, so it
/// is refused and nothing the call carried is written.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn done_authorized_before_a_change_request_is_refused_and_writes_nothing() {
    let fx = fx();
    let lead = fx.lead_a.as_str();
    let a1 = fx.tasks(&fx.a)[0].clone();
    for stage in ["in_flight", "in_review", "awaiting_approval"] {
        let args = json!({ "task_id": a1.id, "stage": stage });
        fx.call(lead, t::TASK_UPDATE, args).await.unwrap();
    }
    let ask = fx
        .call(
            lead,
            t::OWNER_ACTION_ADD,
            json!({ "text": "approve a1", "task_id": a1.id }),
        )
        .await
        .unwrap();
    manage::complete_factory_owner_action_with(
        &fx.manager,
        &fx.a.id,
        ask["action_id"].as_i64().unwrap(),
        Some("approved"),
    )
    .unwrap();

    let args = json!({
        "task_id": a1.id,
        "stage": "done",
        "spec": "changed",
        "pr_number": 7,
        "blocked_reason": "waiting",
    });
    let call = t::authorize(&fx.db(), lead, t::TASK_UPDATE, args).unwrap();
    crate::commands::factory::insights::request_factory_task_changes_with(
        &fx.manager,
        &fx.a.id,
        &a1.id,
        "add tests",
    )
    .unwrap();
    let before = (fx.events(&fx.a), fx.tasks(&fx.a)[0].clone());
    let err = execute(&fx.host, &fx.manager, call).await.unwrap_err();
    assert_eq!(err.code, codes::APPROVAL_REQUIRED, "{err}");
    assert!(err.message.contains("requested changes"), "{err}");
    assert!(!err.message.contains("already applied"), "{err}");
    let after = fx.tasks(&fx.a)[0].clone();
    assert_eq!(after.stage, TaskStage::AwaitingApproval);
    assert_eq!(
        (fx.events(&fx.a), after),
        before,
        "the spec, link and blocked flag of a refused done are not written"
    );
}

// ----- T17: decisions on a task -----

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_decision_is_stored_on_the_task_it_names_and_never_on_another_factorys() {
    let fx = fx();
    let lead = fx.lead_a.as_str();
    let a1 = fx.tasks(&fx.a)[0].clone();
    let b1 = fx.tasks(&fx.b)[0].clone();
    let recorded = fx
        .call(
            lead,
            t::DECISION_RECORD,
            json!({ "text": "Use commas", "reason": "default", "task_id": a1.id }),
        )
        .await
        .unwrap();
    let event = fx
        .db()
        .list_factory_events(&fx.a.id)
        .unwrap()
        .into_iter()
        .find(|e| Some(e.id) == recorded["event_id"].as_i64())
        .unwrap();
    assert_eq!(event.kind, FactoryEventKind::Decision);
    assert_eq!(event.task_id.as_deref(), Some(a1.id.as_str()));

    let before = fx.snapshot();
    let err = fx
        .call(
            lead,
            t::DECISION_RECORD,
            json!({ "text": "x", "task_id": b1.id }),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, "not_found", "{err}");
    assert_eq!(fx.snapshot(), before);
}

// ----- T17: an owner-added task wakes the lead (D42) -----

fn owner_task(fx: &Fx, f: &Factory, title: &str) -> FactoryTask {
    manage::create_owner_factory_task_with(
        &fx.manager,
        NewTask {
            factory_id: f.id.clone(),
            title: title.into(),
            ..Default::default()
        },
    )
    .unwrap()
}

fn lead_sends(fx: &Fx, lead: &str) -> Vec<String> {
    fx.fake
        .sends()
        .into_iter()
        .filter(|(session, _, _)| session == lead)
        .map(|(_, prompt, _)| prompt)
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn tasks_the_owner_adds_reach_the_lead_in_one_message_and_its_own_do_not() {
    use crate::commands::factory::wake::{self, Delivery};
    let fx = fx();
    let lead = fx.lead_a.as_str();
    // The lead's own task_create: no wake, nothing pending.
    fx.call(lead, t::TASK_CREATE, example(t::TASK_CREATE))
        .await
        .unwrap();
    assert_eq!(fx.woken(), 0);
    assert_eq!(
        wake::deliver_with(&fx.host, &fx.a.id).await.unwrap(),
        Delivery::Nothing
    );

    // Two tasks added close together: two wake requests (which the
    // debounce in `enqueue` folds into one delivery) and one message.
    let one = owner_task(&fx, &fx.a, "Export CSV");
    let two = owner_task(&fx, &fx.a, "Import CSV");
    assert_eq!(fx.woken(), 2);
    assert_eq!(
        wake::deliver_with(&fx.host, &fx.a.id).await.unwrap(),
        Delivery::Sent
    );
    let sends = lead_sends(&fx, lead);
    assert_eq!(sends.len(), 1, "{sends:?}");
    assert!(
        sends[0].contains(&one.id) && sends[0].contains(&two.id),
        "{}",
        sends[0]
    );
    assert_eq!(
        wake::deliver_with(&fx.host, &fx.a.id).await.unwrap(),
        Delivery::Nothing
    );
    assert!(lead_sends(&fx, &fx.lead_b).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_owner_task_on_a_paused_or_held_factory_is_not_sent_until_it_may_be() {
    use crate::commands::factory::wake::{self, Delivery};
    let fx = fx();
    let lead = fx.lead_a.as_str();
    fstate::pause_factory(&fx.db(), &fx.a.id).unwrap();
    let task = owner_task(&fx, &fx.a, "Export CSV");
    assert_eq!(
        wake::deliver_with(&fx.host, &fx.a.id).await.unwrap(),
        Delivery::NotAllowed
    );
    assert!(lead_sends(&fx, lead).is_empty());

    // Resumed, but the owner had stopped the lead: still held.
    fstate::resume_factory(&fx.db(), &fx.a.id).unwrap();
    claudette::factory::lead_hold::hold_wakes(&fx.db(), &fx.a).unwrap();
    assert_eq!(
        wake::deliver_with(&fx.host, &fx.a.id).await.unwrap(),
        Delivery::Held
    );
    assert!(lead_sends(&fx, lead).is_empty());

    claudette::factory::lead_hold::release_wakes(&fx.db(), &fx.a, "resume").unwrap();
    assert_eq!(
        wake::deliver_with(&fx.host, &fx.a.id).await.unwrap(),
        Delivery::Sent
    );
    assert!(lead_sends(&fx, lead)[0].contains(&task.id));
}

/// An approved done carrying other fields: the move goes first, and the
/// rest of the call still lands on the finished task.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_approved_done_applies_everything_else_the_call_carries() {
    let fx = fx();
    let lead = fx.lead_a.as_str();
    let a1 = fx.tasks(&fx.a)[0].clone();
    for stage in ["in_flight", "in_review", "awaiting_approval"] {
        let args = json!({ "task_id": a1.id, "stage": stage });
        fx.call(lead, t::TASK_UPDATE, args).await.unwrap();
    }
    let ask = fx
        .call(
            lead,
            t::OWNER_ACTION_ADD,
            json!({ "text": "approve a1", "task_id": a1.id }),
        )
        .await
        .unwrap();
    manage::complete_factory_owner_action_with(
        &fx.manager,
        &fx.a.id,
        ask["action_id"].as_i64().unwrap(),
        None,
    )
    .unwrap();
    let args = json!({
        "task_id": a1.id,
        "stage": "done",
        "spec": "final spec",
        "pr_number": 7,
        "blocked_reason": "note",
    });
    let line = fx.call(lead, t::TASK_UPDATE, args).await.unwrap();
    assert_eq!(line["stage"], "done");
    let now = fx.tasks(&fx.a)[0].clone();
    assert_eq!(
        (now.stage, now.spec.as_str(), now.pr_number),
        (TaskStage::Done, "final spec", Some(7))
    );
    assert_eq!(now.blocked_reason.as_deref(), Some("note"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn lead_inspects_and_answers_subagent_prompts_and_respects_review_ceiling() {
    use crate::commands::factory::subagent_prompts::{PromptReply, SessionPendingPrompt};

    let fx = fx();
    let lead = fx.lead_a.as_str();
    let a1 = fx.tasks(&fx.a)[0].clone();

    // Spawn a worker run and queue two pending prompts on its session.
    let spawned = fx
        .call(
            lead,
            t::RUN_SPAWN,
            json!({ "task_id": a1.id, "role_id": "implement-routine" }),
        )
        .await
        .unwrap();
    let run_id = spawned["run_id"].as_str().unwrap().to_string();
    let worker_session = spawned["chat_session_id"].as_str().unwrap().to_string();

    claudette::factory::orchestration::set_attention_for_prompt(
        &fx.db(),
        &run_id,
        &claudette::factory::orchestration::AttentionPrompt {
            request_id: "req-q1".into(),
            kind: "question".into(),
            tool_name: "AskUserQuestion".into(),
            summary: "Use JSON or YAML?".into(),
        },
    )
    .unwrap();
    fx.fake.pending_prompts.lock().unwrap().insert(
        worker_session.clone(),
        vec![
            SessionPendingPrompt {
                request_id: "req-q1".into(),
                tool_name: "AskUserQuestion".into(),
                input: json!({ "questions": [{ "question": "Use JSON or YAML?" }] }),
            },
            SessionPendingPrompt {
                request_id: "req-p1".into(),
                tool_name: "ExitPlanMode".into(),
                input: json!({ "codexPlanContent": "Refactor parser" }),
            },
        ],
    );

    // factory_status surfaces compact pending_requests summaries when non-empty.
    let status = fx.call(lead, t::FACTORY_STATUS, json!({})).await.unwrap();
    assert_eq!(status["pending_requests"].as_array().unwrap().len(), 2);

    // run_pending_requests returns full structured payloads.
    let listed = fx
        .call(lead, t::RUN_PENDING_REQUESTS, json!({}))
        .await
        .unwrap();
    let reqs = listed["requests"].as_array().unwrap();
    assert_eq!(reqs.len(), 2);
    assert_eq!(reqs[0]["request_id"], "req-p1");
    assert_eq!(reqs[0]["kind"], "plan");
    assert_eq!(reqs[1]["request_id"], "req-q1");
    assert_eq!(reqs[1]["kind"], "question");

    // Answering the first prompt leaves 1 remaining, so run stays NeedsAttention.
    let r1 = fx
        .call(
            lead,
            t::RUN_RESPOND,
            json!({
                "run_id": run_id,
                "request_id": "req-q1",
                "answers": { "Use JSON or YAML?": "JSON" },
                "note": "Standard across the repo."
            }),
        )
        .await
        .unwrap();
    assert_eq!(r1["remaining_pending"], 1);
    assert_eq!(r1["attention_cleared"], false);
    assert_eq!(
        runs::get_run(&fx.db(), &run_id).unwrap().status,
        RunStatus::NeedsAttention
    );

    // Answering the second prompt clears NeedsAttention -> Running immediately!
    let r2 = fx
        .call(
            lead,
            t::RUN_RESPOND,
            json!({
                "run_id": run_id,
                "request_id": "req-p1",
                "approved": true,
                "note": "Plan looks solid."
            }),
        )
        .await
        .unwrap();
    assert_eq!(r2["remaining_pending"], 0);
    assert_eq!(r2["attention_cleared"], true);
    assert_eq!(
        runs::get_run(&fx.db(), &run_id).unwrap().status,
        RunStatus::Running
    );

    // factory_status omits pending_requests once empty.
    let status = fx.call(lead, t::FACTORY_STATUS, json!({})).await.unwrap();
    assert!(status.get("pending_requests").is_none());

    // Verify audit events ("lead_responded") were logged.
    let responded_events: Vec<_> = fx
        .db()
        .list_factory_events(&fx.a.id)
        .unwrap()
        .into_iter()
        .filter(|e| {
            e.kind == FactoryEventKind::Note
                && e.data
                    .as_ref()
                    .and_then(|d| d.get("event"))
                    .and_then(|v| v.as_str())
                    == Some(claudette::factory::orchestration::LEAD_RESPONDED)
        })
        .collect();
    assert_eq!(responded_events.len(), 2);

    // Verify FakeHost received both replies.
    let replies: Vec<_> = fx
        .fake
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            Call::RespondPrompt {
                request_id, reply, ..
            } => Some((request_id, reply)),
            _ => None,
        })
        .collect();
    assert_eq!(replies.len(), 2);
    assert_eq!(replies[0].0, "req-q1");
    assert!(matches!(replies[0].1, PromptReply::Answer { .. }));
    assert_eq!(replies[1].0, "req-p1");
    assert!(matches!(
        replies[1].1,
        PromptReply::Approval { approved: true, .. }
    ));

    // Settle worker and spawn a reviewer run to verify review permission ceiling end-to-end.
    fx.call(
        &worker_session,
        t::REPORT_SUBMIT,
        json!({ "report": claudette::agent_mcp::tools::factory::definitions()
            .into_iter()
            .find(|d| d.name == t::REPORT_SUBMIT)
            .unwrap()
            .example["report"] }),
    )
    .await
    .unwrap();
    let review = fx
        .call(lead, t::REVIEW_SPAWN, json!({ "task_id": a1.id }))
        .await
        .unwrap();
    let rev_run_id = review["runs"][0]["run_id"].as_str().unwrap().to_string();
    let rev_session = review["runs"][0]["chat_session_id"]
        .as_str()
        .unwrap()
        .to_string();
    fx.fake.pending_prompts.lock().unwrap().insert(
        rev_session.clone(),
        vec![SessionPendingPrompt {
            request_id: "rev-cmd-1".into(),
            tool_name: "CodexCommandApproval".into(),
            input: json!({ "command": "rm -rf /tmp/foo" }),
        }],
    );

    // Approving a reviewer command is refused with review_permission_ceiling.
    let err = fx
        .call(
            lead,
            t::RUN_RESPOND,
            json!({ "run_id": rev_run_id, "request_id": "rev-cmd-1", "approved": true }),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, codes::REVIEW_PERMISSION_CEILING);

    // Denying with guidance IS allowed and resolves the prompt.
    let denied = fx
        .call(
            lead,
            t::RUN_RESPOND,
            json!({
                "run_id": rev_run_id,
                "request_id": "rev-cmd-1",
                "approved": false,
                "note": "Reviewers stay read-only; inspect files instead."
            }),
        )
        .await
        .unwrap();
    assert_eq!(denied["remaining_pending"], 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn run_respond_on_codex_synthetic_plan_dispatches_continuation_for_approve_and_deny() {
    use crate::commands::factory::subagent_prompts::SessionPendingPrompt;

    let fx = fx();
    let lead = fx.lead_a.as_str();
    let a1 = fx.tasks(&fx.a)[0].clone();

    let spawned = fx
        .call(
            lead,
            t::RUN_SPAWN,
            json!({ "task_id": a1.id, "role_id": "implement-routine" }),
        )
        .await
        .unwrap();
    let run_id = spawned["run_id"].as_str().unwrap().to_string();
    let worker_session = spawned["chat_session_id"].as_str().unwrap().to_string();
    let initial_sends = fx.fake.sends().len();

    let seed_synthetic_plan = |request_id: &str| {
        claudette::factory::orchestration::set_attention_for_prompt(
            &fx.db(),
            &run_id,
            &claudette::factory::orchestration::AttentionPrompt {
                request_id: request_id.into(),
                kind: "plan".into(),
                tool_name: "ExitPlanMode".into(),
                summary: "Refactor parser".into(),
            },
        )
        .unwrap();
        fx.fake.pending_prompts.lock().unwrap().insert(
            worker_session.clone(),
            vec![SessionPendingPrompt {
                request_id: request_id.into(),
                tool_name: "ExitPlanMode".into(),
                input: json!({
                    "codexSyntheticPlan": true,
                    "codexPlanContent": "Step 1: refactor parser",
                    "allowedPrompts": [],
                }),
            }],
        );
    };

    // 1. Deny with feedback: keeps plan_mode active and sends revision prompt.
    seed_synthetic_plan("codex-plan-1");
    let denied = fx
        .call(
            lead,
            t::RUN_RESPOND,
            json!({
                "run_id": run_id,
                "request_id": "codex-plan-1",
                "approved": false,
                "note": "Cover empty-input edge cases."
            }),
        )
        .await
        .unwrap();
    assert_eq!(denied["remaining_pending"], 0);
    assert_eq!(denied["attention_cleared"], true);
    assert_eq!(
        runs::get_run(&fx.db(), &run_id).unwrap().status,
        RunStatus::Running
    );
    let sends = fx.fake.sends();
    assert_eq!(sends.len(), initial_sends + 1);
    let (session, prompt, spec) = &sends[initial_sends];
    assert_eq!(session, &worker_session);
    assert_eq!(
        prompt,
        "Cover empty-input edge cases.\n\nRevise the plan to address this feedback. Do not begin implementation."
    );
    assert_eq!(spec.plan_mode, Some(true));
    assert_eq!(
        fx.db()
            .get_app_setting(&format!("plan_mode:{worker_session}"))
            .unwrap()
            .as_deref(),
        Some("true")
    );

    // 2. Deny without a note: uses default fallback feedback and keeps plan_mode active.
    seed_synthetic_plan("codex-plan-2");
    fx.call(
        lead,
        t::RUN_RESPOND,
        json!({
            "run_id": run_id,
            "request_id": "codex-plan-2",
            "approved": false,
        }),
    )
    .await
    .unwrap();
    let sends = fx.fake.sends();
    assert_eq!(sends.len(), initial_sends + 2);
    let (session, prompt, spec) = &sends[initial_sends + 1];
    assert_eq!(session, &worker_session);
    assert_eq!(
        prompt,
        "Plan denied. Please revise the approach.\n\nRevise the plan to address this feedback. Do not begin implementation."
    );
    assert_eq!(spec.plan_mode, Some(true));

    // 3. Approve: clears plan_mode and dispatches "Implement the plan."
    seed_synthetic_plan("codex-plan-3");
    let approved = fx
        .call(
            lead,
            t::RUN_RESPOND,
            json!({
                "run_id": run_id,
                "request_id": "codex-plan-3",
                "approved": true,
                "note": "Ship it."
            }),
        )
        .await
        .unwrap();
    assert_eq!(approved["remaining_pending"], 0);
    assert_eq!(approved["attention_cleared"], true);
    assert_eq!(
        runs::get_run(&fx.db(), &run_id).unwrap().status,
        RunStatus::Running
    );
    let sends = fx.fake.sends();
    assert_eq!(sends.len(), initial_sends + 3);
    let (session, prompt, spec) = &sends[initial_sends + 2];
    assert_eq!(session, &worker_session);
    assert_eq!(prompt, "Implement the plan.");
    assert_eq!(spec.plan_mode, Some(false));
    assert_eq!(
        fx.db()
            .get_app_setting(&format!("plan_mode:{worker_session}"))
            .unwrap()
            .as_deref(),
        Some("false")
    );
}

#[tokio::test]
async fn factory_link_pr_links_pr_and_announces_factory_updated() {
    let fx = fx();
    let res = fx
        .call(
            &fx.lead_a,
            t::FACTORY_LINK_PR,
            json!({ "pr_url": "https://github.com/org/repo/pull/77" }),
        )
        .await
        .unwrap();
    assert_eq!(res["factory_id"], fx.a.id);
    assert_eq!(res["pr_number"], 77);
    assert_eq!(res["pr_url"], "https://github.com/org/repo/pull/77");
    let stored = Database::open(&fx.path)
        .unwrap()
        .get_factory(&fx.a.id)
        .unwrap()
        .unwrap();
    assert_eq!(stored.pr_number, Some(77));
    assert_eq!(
        stored.pr_url.as_deref(),
        Some("https://github.com/org/repo/pull/77")
    );
    assert!(fx.manager.announced.lock().unwrap().contains(&fx.a.id));
}
