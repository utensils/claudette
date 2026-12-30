//! Lead operations against a file database with two factories, A and B,
//! so every call can be tried on the other factory's task or run.

use std::path::PathBuf;
use std::sync::Mutex;

use claudette::factory::lead::{NewLeadRun, create_factory_with_lead};
use claudette::factory::recipe::default_recipe;
use claudette::factory::runs::{PlanRun, plan_run};
use claudette::factory::state::{NewFactory, NewTask};
use claudette::model::{AgentStatus, FactoryEventKind, Repository, Workspace, WorkspaceStatus};

use super::*;
use crate::commands::factory::manage::{CreateStep, CreatedLeadWorkspace};

/// Only `db_path` and `factory_updated` are used by lead operations.
struct Host {
    db_path: PathBuf,
    announced: Mutex<Vec<String>>,
}

impl Host {
    fn announced(&self) -> Vec<String> {
        self.announced.lock().unwrap().clone()
    }
}

impl FactoryHost for Host {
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
    async fn archive_workspace(&self, _: &str) -> Result<(), String> {
        unreachable!()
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
    fn wake_lead(&self, _: &str) {
        unreachable!()
    }
    fn membership(&self) -> Option<&claudette::factory::membership::Membership> {
        None
    }
    fn checkpoint(&self, _: CreateStep) -> Result<(), String> {
        Ok(())
    }
}

struct Fx {
    _dir: tempfile::TempDir,
    host: Host,
    a: Factory,
    b: Factory,
    /// Two tasks of A, one of B.
    a1: FactoryTask,
    a2: FactoryTask,
    b1: FactoryTask,
}

impl Fx {
    fn db(&self) -> Database {
        Database::open(&self.host.db_path).unwrap()
    }
    fn events(&self, f: &Factory) -> usize {
        self.db().list_factory_events(&f.id).unwrap().len()
    }
    fn task(&self, id: &str) -> FactoryTask {
        self.db().get_factory_task(id).unwrap().unwrap()
    }
}

fn repo(id: &str) -> Repository {
    Repository {
        id: id.into(),
        path: format!("/tmp/{id}"),
        name: id.into(),
        path_slug: id.into(),
        icon: None,
        created_at: String::new(),
        setup_script: None,
        custom_instructions: None,
        sort_order: 0,
        branch_rename_preferences: None,
        setup_script_auto_run: false,
        archive_script: None,
        archive_script_auto_run: false,
        base_branch: None,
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
        branch_name: id.into(),
        worktree_path: None,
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

fn make_factory(db: &Database, lead: &str, tasks: &[&str]) -> Factory {
    create_factory_with_lead(
        db,
        NewFactory {
            repository_id: "r1".into(),
            lead_workspace_id: lead.into(),
            lead_session_id: None,
            name: lead.into(),
            goal: String::new(),
            recipe: default_recipe(),
            permissions: Default::default(),
            max_workers: 2,
            budget_usd: None,
            delivery_mode: None,
            integration_branch: None,
        },
        tasks
            .iter()
            .map(|t| NewTask {
                title: t.to_string(),
                ..Default::default()
            })
            .collect(),
        NewLeadRun {
            role_id: "lead".into(),
            agent: Default::default(),
            permission: "full".into(),
            chat_session_id: format!("{lead}-session"),
            choice_reason: None,
        },
    )
    .unwrap()
    .0
}

fn fx() -> Fx {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("claudette.db");
    let db = Database::open(&db_path).unwrap();
    db.insert_repository(&repo("r1")).unwrap();
    for ws in ["lead-a", "lead-b", "w1"] {
        db.insert_workspace(&workspace(ws)).unwrap();
    }
    let a = make_factory(&db, "lead-a", &["a1", "a2"]);
    let b = make_factory(&db, "lead-b", &["b1"]);
    let ta = state::list_tasks(&db, &a.id).unwrap();
    let tb = state::list_tasks(&db, &b.id).unwrap();
    Fx {
        _dir: dir,
        host: Host {
            db_path,
            announced: Mutex::new(Vec::new()),
        },
        a1: ta[0].clone(),
        a2: ta[1].clone(),
        b1: tb[0].clone(),
        a,
        b,
    }
}

/// `result` is refused with `code`, A's log is unchanged, and nothing was
/// announced since `before`.
fn refused<T: std::fmt::Debug>(fx: &Fx, result: CmdResult<T>, code: &str, events_before: usize) {
    let announced_before = fx.host.announced().len();
    let err = result.unwrap_err();
    assert_eq!(err.code, code, "{err}");
    assert_eq!(fx.events(&fx.a), events_before, "nothing written");
    assert_eq!(fx.host.announced().len(), announced_before, "no announce");
}

fn implement_run(fx: &Fx, factory: &Factory, task: &FactoryTask) -> FactoryRun {
    let implement = factory
        .recipe
        .roles
        .iter()
        .find(|r| r.kind == RoleKind::Implement)
        .unwrap()
        .id
        .clone();
    plan_run(
        &fx.db(),
        PlanRun {
            factory_id: factory.id.clone(),
            task_id: Some(task.id.clone()),
            role_kind: RoleKind::Implement,
            role_id: implement,
            agent: Default::default(),
            permission: Some("full".into()),
            deadline_at: None,
            choice_reason: None,
            parent_run_id: None,
            case_insensitive_paths: false,
        },
    )
    .unwrap()
}

// ----- move_task -----

#[test]
fn move_task_moves_a_task_of_this_factory_only() {
    let fx = fx();
    let h = &fx.host;
    let moved = move_task_with(h, &fx.a.id, &fx.a1.id, TaskStage::InFlight, Some("start")).unwrap();
    assert_eq!(moved.stage, TaskStage::InFlight);
    assert_eq!(h.announced(), std::slice::from_ref(&fx.a.id));

    // B's task through A: not found, untouched.
    let before = fx.events(&fx.a);
    refused(
        &fx,
        move_task_with(h, &fx.a.id, &fx.b1.id, TaskStage::InFlight, None),
        "not_found",
        before,
    );
    assert_eq!(fx.task(&fx.b1.id).stage, TaskStage::Backlog);
    refused(
        &fx,
        move_task_with(h, "nope", &fx.a2.id, TaskStage::InFlight, None),
        "not_found",
        before,
    );

    // Core refusals keep their codes.
    refused(
        &fx,
        move_task_with(h, &fx.a.id, &fx.a2.id, TaskStage::Done, None),
        "illegal_stage_move",
        before,
    );
    implement_run(&fx, &fx.a, &fx.a2);
    let before = fx.events(&fx.a);
    refused(
        &fx,
        move_task_with(h, &fx.a.id, &fx.a2.id, TaskStage::Backlog, None),
        "task_has_active_run",
        before,
    );
}

// ----- set_task_blocked -----

#[test]
fn set_task_blocked_sets_and_clears_and_stays_in_its_factory() {
    let fx = fx();
    let h = &fx.host;
    let t = set_task_blocked_with(h, &fx.a.id, &fx.a1.id, Some("waiting on API key")).unwrap();
    assert_eq!(t.blocked_reason.as_deref(), Some("waiting on API key"));
    let t = set_task_blocked_with(h, &fx.a.id, &fx.a1.id, None).unwrap();
    assert_eq!(t.blocked_reason, None);
    assert_eq!(h.announced().len(), 2);

    let before = fx.events(&fx.a);
    refused(
        &fx,
        set_task_blocked_with(h, &fx.a.id, &fx.b1.id, Some("x")),
        "not_found",
        before,
    );
    assert_eq!(fx.task(&fx.b1.id).blocked_reason, None);
    refused(
        &fx,
        set_task_blocked_with(h, &fx.a.id, &fx.a1.id, Some("  ")),
        "invalid",
        before,
    );
}

// ----- link_task -----

#[test]
fn link_task_changes_only_the_given_fields() {
    let fx = fx();
    let h = &fx.host;
    let t = link_task_with(
        h,
        &fx.a.id,
        &fx.a1.id,
        LinkInput {
            issue_number: Some(7),
            issue_url: Some("https://x/issues/7".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!((t.issue_number, t.pr_number), (Some(7), None));
    // A PR number alone keeps the issue and adds the PR.
    let t: FactoryTask = link_task_with(
        h,
        &fx.a.id,
        &fx.a1.id,
        serde_json::from_value(serde_json::json!({"pr_number": 12})).unwrap(),
    )
    .unwrap();
    assert_eq!(
        (t.issue_number, t.issue_url.as_deref(), t.pr_number),
        (Some(7), Some("https://x/issues/7"), Some(12))
    );
    // A URL alone keeps the PR number.
    let t = link_task_with(
        h,
        &fx.a.id,
        &fx.a1.id,
        LinkInput {
            pr_url: Some("https://x/pull/12".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(
        (t.pr_number, t.pr_url.as_deref()),
        (Some(12), Some("https://x/pull/12"))
    );
    assert_eq!(h.announced().len(), 3);
    // An empty input changes nothing and announces nothing.
    link_task_with(h, &fx.a.id, &fx.a1.id, LinkInput::default()).unwrap();
    assert_eq!(h.announced().len(), 3);

    let before = fx.events(&fx.a);
    refused(
        &fx,
        link_task_with(
            h,
            &fx.a.id,
            &fx.b1.id,
            LinkInput {
                pr_number: Some(1),
                ..Default::default()
            },
        ),
        "not_found",
        before,
    );
    assert_eq!(fx.task(&fx.b1.id).pr_number, None);
}

// ----- journal -----

#[test]
fn record_decision_numbers_each_decision_and_keeps_the_reason() {
    let fx = fx();
    let h = &fx.host;
    let d1 = record_decision_with(h, &fx.a.id, "Use SQLite", Some("one file")).unwrap();
    let d2 = record_decision_with(h, &fx.a.id, "Ship weekly", None).unwrap();
    assert_eq!((d1.seq, d2.seq), (Some(1), Some(2)));
    assert_eq!(d1.kind, FactoryEventKind::Decision);
    assert_eq!(d1.body, "Use SQLite\n\nReason: one file");
    assert_eq!(d2.body, "Ship weekly");
    assert_eq!(h.announced().len(), 2);
    // B numbers its own decisions.
    assert_eq!(
        record_decision_with(h, &fx.b.id, "B's", None).unwrap().seq,
        Some(1)
    );

    let before = fx.events(&fx.a);
    refused(
        &fx,
        record_decision_with(h, "nope", "x", None),
        "not_found",
        before,
    );
    refused(
        &fx,
        record_decision_with(h, &fx.a.id, " ", None),
        "invalid",
        before,
    );
}

#[test]
fn add_owner_action_opens_an_action_on_this_factory() {
    let fx = fx();
    let h = &fx.host;
    let action = add_owner_action_with(h, &fx.a.id, "Approve the schema change").unwrap();
    assert_eq!(action.kind, FactoryEventKind::OwnerAction);
    let open = journal::list_open_owner_actions(&fx.db(), &fx.a.id).unwrap();
    assert_eq!(open.len(), 1);
    assert!(
        journal::list_open_owner_actions(&fx.db(), &fx.b.id)
            .unwrap()
            .is_empty()
    );
    assert_eq!(h.announced(), std::slice::from_ref(&fx.a.id));

    let before = fx.events(&fx.a);
    refused(
        &fx,
        add_owner_action_with(h, "nope", "x"),
        "not_found",
        before,
    );
    refused(
        &fx,
        add_owner_action_with(h, &fx.a.id, ""),
        "invalid",
        before,
    );
}

#[test]
fn record_lesson_writes_a_lesson_event() {
    let fx = fx();
    let h = &fx.host;
    let lesson = record_lesson_with(h, &fx.a.id, "Run the migration guard first").unwrap();
    assert_eq!(lesson.kind, FactoryEventKind::Lesson);
    assert_eq!(lesson.factory_id, fx.a.id);
    assert_eq!(h.announced().len(), 1);

    let before = fx.events(&fx.a);
    refused(&fx, record_lesson_with(h, "nope", "x"), "not_found", before);
    refused(
        &fx,
        record_lesson_with(h, &fx.a.id, "\n"),
        "invalid",
        before,
    );
}

// ----- reads -----

#[test]
fn run_report_returns_a_run_of_this_factory_only() {
    let fx = fx();
    let h = &fx.host;
    let run = implement_run(&fx, &fx.a, &fx.a1);
    let report = run_report_with(h, &fx.a.id, &run.id).unwrap();
    assert_eq!(report.run_id, run.id);
    assert_eq!(report.task_id.as_deref(), Some(fx.a1.id.as_str()));
    assert_eq!(report.role_kind, RoleKind::Implement);
    assert_eq!(report.status, RunStatus::Queued);
    assert_eq!(report.report, None);
    // It serializes without any transcript field.
    let json = serde_json::to_value(&report).unwrap();
    assert_eq!(json.as_object().unwrap().len(), 9);

    let b_run = implement_run(&fx, &fx.b, &fx.b1);
    let before = fx.events(&fx.a);
    refused(
        &fx,
        run_report_with(h, &fx.a.id, &b_run.id),
        "not_found",
        before,
    );
    refused(
        &fx,
        run_report_with(h, &fx.a.id, "nope"),
        "not_found",
        before,
    );
    assert!(h.announced().is_empty(), "reads never announce");
}

#[test]
fn role_options_come_from_the_factorys_recipe() {
    let fx = fx();
    let h = &fx.host;
    let options = role_options_with(h, &fx.a.id).unwrap();
    assert_eq!(options, list_role_options(&fx.a.recipe));
    assert!(!options.is_empty());
    assert!(options.iter().all(|o| o.kind != RoleKind::Lead));
    let before = fx.events(&fx.a);
    refused(&fx, role_options_with(h, "nope"), "not_found", before);
    assert!(h.announced().is_empty());
}

#[test]
fn list_runs_lists_the_factorys_or_one_tasks_runs() {
    let fx = fx();
    let h = &fx.host;
    let run = implement_run(&fx, &fx.a, &fx.a1);
    implement_run(&fx, &fx.b, &fx.b1);
    let all = list_runs_with(h, &fx.a.id, None).unwrap();
    assert_eq!(all.len(), 2, "lead + implement");
    assert!(all.iter().all(|r| r.factory_id == fx.a.id));
    let one = list_runs_with(h, &fx.a.id, Some(&fx.a1.id)).unwrap();
    assert_eq!(one.iter().map(|r| &r.id).collect::<Vec<_>>(), [&run.id]);
    assert!(
        list_runs_with(h, &fx.a.id, Some(&fx.a2.id))
            .unwrap()
            .is_empty()
    );

    let before = fx.events(&fx.a);
    refused(
        &fx,
        list_runs_with(h, &fx.a.id, Some(&fx.b1.id)),
        "not_found",
        before,
    );
    refused(&fx, list_runs_with(h, "nope", None), "not_found", before);
    assert!(h.announced().is_empty());
}
