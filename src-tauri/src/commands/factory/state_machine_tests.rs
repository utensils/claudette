//! End-to-end tests of the deterministic factory state machine (`advance_with`)
//! against [`FakeHost::new_auto`].

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use claudette::db::Database;
use claudette::factory::journal;
use claudette::factory::recipe::default_recipe;
use claudette::factory::runs::{self, PlanRun, RunOutcome};
use claudette::factory::state::{self as fstate, NewFactory, NewTask};
use claudette::model::factory_review_loop::{LoopThen, ReviewLoop};
use claudette::model::{
    AgentStatus, DeliveryMode, Factory, FactoryPermissions, FactoryRun, FactoryTask, Repository,
    RoleKind, RunStatus, TaskRisk, TaskStage, Workspace, WorkspaceStatus,
};

use super::*;
use crate::commands::factory::host::Host;
use crate::commands::factory::host::fake::{Call, FakeHost};
use crate::commands::factory::orchestrator::submit_report_with;
use crate::commands::factory::wake;

struct AutoFx {
    _dir: tempfile::TempDir,
    path: PathBuf,
    fake: Arc<FakeHost>,
    host: Host,
    factory: Factory,
    lead_session: String,
}

impl AutoFx {
    fn db(&self) -> Database {
        Database::open(&self.path).unwrap()
    }

    fn task_now(&self, id: &str) -> FactoryTask {
        fstate::get_task(&self.db(), id).unwrap()
    }

    fn runs(&self) -> Vec<FactoryRun> {
        runs::list_runs(&self.db(), &self.factory.id).unwrap()
    }

    /// The task's running run of `kind`, once its prompt was sent: an agent
    /// cannot report before that, and a round whose reviewer settles first
    /// is recorded as never started.
    fn active_run_of(&self, task_id: &str, kind: RoleKind) -> Option<FactoryRun> {
        let runs = self.runs();
        let run = runs.iter().find(|r| {
            r.task_id.as_deref() == Some(task_id)
                && r.role_kind == kind
                && r.status == RunStatus::Running
                && r.chat_session_id.is_some()
        })?;
        // A fix goes into its parent's session: one prompt per run there.
        let in_session = runs
            .iter()
            .filter(|r| r.chat_session_id == run.chat_session_id)
            .count();
        let sent = self
            .fake
            .count(|c| matches!(c, Call::Send { session, .. } if Some(session) == run.chat_session_id.as_ref()));
        (sent >= in_session).then(|| run.clone())
    }

    fn lead_sends(&self) -> Vec<String> {
        self.fake
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter_map(|c| match c {
                Call::Send {
                    session, prompt, ..
                } if session == &self.lead_session => Some(prompt.clone()),
                _ => None,
            })
            .collect()
    }

    fn add_task(&self, title: &str, depends_on: &[&str]) -> FactoryTask {
        fstate::create_task(
            &self.db(),
            NewTask {
                factory_id: self.factory.id.clone(),
                title: title.into(),
                spec: format!("Implement {title} with unit tests."),
                risk: Some(TaskRisk::Routine),
                depends_on: depends_on.iter().map(|s| (*s).into()).collect(),
                ..NewTask::default()
            },
        )
        .unwrap()
    }
}

fn auto_fx(
    delivery_mode: DeliveryMode,
    permissions: FactoryPermissions,
    with_review_loop: bool,
) -> AutoFx {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("claudette.db");
    let db = Database::open(&path).unwrap();
    db.insert_repository(&Repository {
        id: "r1".into(),
        path: dir.path().to_string_lossy().into_owned(),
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
    })
    .unwrap();
    db.insert_workspace(&Workspace {
        id: "lead".into(),
        repository_id: "r1".into(),
        name: "lead".into(),
        branch_name: "claudette/lead".into(),
        worktree_path: Some("/tmp/lead".into()),
        status: WorkspaceStatus::Active,
        agent_status: AgentStatus::Idle,
        status_line: String::new(),
        created_at: String::new(),
        sort_order: 0,
        input_values: None,
        sleeping: false,
        code_trust: claudette::model::CodeTrust::Trusted,
    })
    .unwrap();
    let lead_session = db
        .default_session_id_for_workspace("lead")
        .unwrap()
        .unwrap();
    let mut recipe = default_recipe();
    if with_review_loop
        && let Some(review_role) = recipe.roles.iter_mut().find(|r| r.kind == RoleKind::Review)
    {
        review_role.review_loop = Some(ReviewLoop {
            auto_rounds: 2,
            then: LoopThen::Ask,
            ..ReviewLoop::default()
        });
    }
    let factory = fstate::create_factory(
        &db,
        NewFactory {
            repository_id: "r1".into(),
            lead_workspace_id: "lead".into(),
            lead_session_id: Some(lead_session.clone()),
            name: "Auto Factory".into(),
            goal: "Ship autonomously".into(),
            recipe,
            permissions,
            max_workers: 2,
            budget_usd: None,
            delivery_mode: Some(delivery_mode),
            integration_branch: (delivery_mode == DeliveryMode::IntegrationBranch)
                .then(|| "factory/integ".into()),
        },
    )
    .unwrap();
    let lead_run = runs::plan_run(
        &db,
        PlanRun {
            factory_id: factory.id.clone(),
            task_id: None,
            role_kind: RoleKind::Lead,
            role_id: "lead".into(),
            agent: Default::default(),
            permission: Some("full".into()),
            deadline_at: None,
            choice_reason: None,
            parent_run_id: None,
            case_insensitive_paths: false,
        },
    )
    .unwrap();
    runs::mark_running(&db, &lead_run.id, "lead", &lead_session).unwrap();
    let fake = FakeHost::new_auto(&path);
    let host = fake.host();
    fake.set_idle(&lead_session);
    *fake.head.lock().unwrap() = Some("c1".into());
    AutoFx {
        _dir: dir,
        path,
        fake,
        host,
        factory,
        lead_session,
    }
}

fn worker_ok(summary: &str) -> serde_json::Value {
    serde_json::json!({
        "status": "completed",
        "prUrl": null,
        "branch": "b",
        "checks": [],
        "decisions": [],
        "unverified": [],
        "summary": summary,
    })
}

fn review_ok(summary: &str) -> serde_json::Value {
    serde_json::json!({
        "verdict": "approve",
        "blocking": [],
        "nits": [],
        "risksChecked": [],
        "summary": summary,
    })
}

fn review_blocking(summary: &str) -> serde_json::Value {
    serde_json::json!({
        "verdict": "changes_requested",
        "blocking": [{
            "path": "src/app.rs",
            "line": 12,
            "priority": "P1",
            "scenario": "empty input panics",
            "fix": "guard empty input"
        }],
        "nits": [],
        "risksChecked": [],
        "summary": summary,
    })
}

async fn wait_for(label: &str, pred: impl Fn() -> bool) {
    // Only a hang gets there: one step has taken over two seconds on a busy
    // machine.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    while !pred() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for: {label}"
        );
        tokio::time::sleep(Duration::from_millis(15)).await;
    }
}

async fn drain() {
    tokio::time::sleep(Duration::from_millis(80)).await;
}

#[tokio::test]
async fn per_task_pr_auto_approve_runs_full_chain_with_zero_lead_wakes() {
    let f = auto_fx(
        DeliveryMode::PerTaskPr,
        FactoryPermissions {
            auto_approve_tasks: true,
            ..Default::default()
        },
        false,
    );
    let t1 = f.add_task("Task 1", &[]);
    let t2 = f.add_task("Task 2", &[&t1.id]);

    // Trigger initial dispatch: T1 starts, T2 stays in backlog waiting on T1.
    advance_with(&f.host, &f.factory.id).await;
    let r1 = f
        .active_run_of(&t1.id, RoleKind::Implement)
        .expect("T1 implement auto-spawned");
    assert_eq!(f.task_now(&t2.id).stage, TaskStage::Backlog);
    assert!(
        f.lead_sends().is_empty(),
        "unexpected lead sends after fix round 1: {:?}",
        f.lead_sends()
    );

    // Worker completes T1 -> state machine automatically spawns Review.
    submit_report_with(
        &f.host,
        r1.chat_session_id.as_deref().unwrap(),
        worker_ok("built T1"),
    )
    .unwrap();
    wait_for("T1 review spawned", || {
        f.active_run_of(&t1.id, RoleKind::Review).is_some()
    })
    .await;
    assert!(f.lead_sends().is_empty(), "lead should not wake for review");

    // Reviewer requests changes -> state machine automatically spawns Fix.
    let rev1 = f.active_run_of(&t1.id, RoleKind::Review).unwrap();
    f.fake.set_idle(r1.chat_session_id.as_deref().unwrap());
    submit_report_with(
        &f.host,
        rev1.chat_session_id.as_deref().unwrap(),
        review_blocking("fix panic"),
    )
    .unwrap();
    wait_for("T1 fix spawned", || {
        f.active_run_of(&t1.id, RoleKind::Fix).is_some()
    })
    .await;
    assert!(f.lead_sends().is_empty(), "lead should not wake for fix");

    // Fix completes -> it is reviewed again: nobody else would look at it.
    let fix1 = f.active_run_of(&t1.id, RoleKind::Fix).unwrap();
    *f.fake.head.lock().unwrap() = Some("c2".into());
    submit_report_with(
        &f.host,
        fix1.chat_session_id.as_deref().unwrap(),
        worker_ok("fixed panic"),
    )
    .unwrap();
    wait_for("T1 fix reviewed", || {
        f.active_run_of(&t1.id, RoleKind::Review).is_some()
    })
    .await;
    assert_ne!(f.task_now(&t1.id).stage, TaskStage::Done);

    // The second review passes -> Done -> T2 auto-dispatches!
    let rev2 = f.active_run_of(&t1.id, RoleKind::Review).unwrap();
    submit_report_with(
        &f.host,
        rev2.chat_session_id.as_deref().unwrap(),
        review_ok("fixed"),
    )
    .unwrap();
    wait_for("T1 done and T2 spawned", || {
        f.task_now(&t1.id).stage == TaskStage::Done
            && f.active_run_of(&t2.id, RoleKind::Implement).is_some()
    })
    .await;
    drain().await;
    assert!(
        f.lead_sends().is_empty(),
        "entire happy path ran with zero lead wakes, got: {:?}",
        f.lead_sends()
    );
}

#[tokio::test]
async fn integration_branch_auto_approve_runs_review_loop_and_wakes_lead_once_to_merge() {
    let f = auto_fx(
        DeliveryMode::IntegrationBranch,
        FactoryPermissions {
            auto_approve_tasks: true,
            ..Default::default()
        },
        true,
    );
    let t1 = f.add_task("Auth module", &[]);
    let t2 = f.add_task("Auth UI", &[&t1.id]);

    advance_with(&f.host, &f.factory.id).await;
    let impl1 = f.active_run_of(&t1.id, RoleKind::Implement).unwrap();

    // Implement completes -> Review round 1 auto-spawned.
    submit_report_with(
        &f.host,
        impl1.chat_session_id.as_deref().unwrap(),
        worker_ok("implemented auth"),
    )
    .unwrap();
    wait_for("review round 1", || {
        f.active_run_of(&t1.id, RoleKind::Review).is_some()
    })
    .await;
    assert!(
        f.lead_sends().is_empty(),
        "unexpected lead sends after fix round 1: {:?}",
        f.lead_sends()
    );

    // Round 1 finds blocking issue -> Fix round auto-spawned.
    let rev1 = f.active_run_of(&t1.id, RoleKind::Review).unwrap();
    f.fake.set_idle(impl1.chat_session_id.as_deref().unwrap());
    submit_report_with(
        &f.host,
        rev1.chat_session_id.as_deref().unwrap(),
        review_blocking("missing expiry check"),
    )
    .unwrap();
    wait_for("fix round 1", || {
        f.active_run_of(&t1.id, RoleKind::Fix).is_some()
    })
    .await;
    assert!(
        f.lead_sends().is_empty(),
        "unexpected lead sends after fix round 1: {:?}",
        f.lead_sends()
    );

    // Fix completes -> Review round 2 auto-spawned.
    let fix1 = f.active_run_of(&t1.id, RoleKind::Fix).unwrap();
    submit_report_with(
        &f.host,
        fix1.chat_session_id.as_deref().unwrap(),
        worker_ok("checked expiry"),
    )
    .unwrap();
    wait_for("review round 2", || {
        f.active_run_of(&t1.id, RoleKind::Review).is_some()
    })
    .await;
    assert!(
        f.lead_sends().is_empty(),
        "unexpected lead sends after fix round 1: {:?}",
        f.lead_sends()
    );

    // Round 2 converges -> task moves to AwaitingApproval, NO owner click required,
    // Lead wakes ONCE with ready-to-integrate message.
    let rev2 = f.active_run_of(&t1.id, RoleKind::Review).unwrap();
    submit_report_with(
        &f.host,
        rev2.chat_session_id.as_deref().unwrap(),
        review_ok("looks great"),
    )
    .unwrap();
    wait_for("lead woken to integrate", || !f.lead_sends().is_empty()).await;
    drain().await;

    assert_eq!(f.task_now(&t1.id).stage, TaskStage::AwaitingApproval);
    assert!(
        journal::list_open_owner_actions(&f.db(), &f.factory.id)
            .unwrap()
            .is_empty(),
        "auto-approve opens no owner approval click"
    );
    let wakes = f.lead_sends();
    assert_eq!(wakes.len(), 1, "expected 1 lead wake, got: {wakes:?}");
    assert!(wakes[0].contains("factory/integ"), "{}", wakes[0]);
    assert_eq!(
        f.task_now(&t2.id).stage,
        TaskStage::Backlog,
        "T2 waits until T1 is merged & marked done"
    );

    // Lead merges & marks T1 done without needing owner click. While the lead
    // is still mid-turn, T2 waits; once the lead's turn finishes, T2
    // auto-dispatches.
    fstate::move_task_for_agent(&f.db(), &t1.id, TaskStage::Done, Some("merged"), Some("c1"))
        .unwrap();
    advance_with(&f.host, &f.factory.id).await;
    assert_eq!(f.task_now(&t2.id).stage, TaskStage::Backlog);

    f.fake.set_idle(&f.lead_session);
    advance_with(&f.host, &f.factory.id).await;
    assert!(f.active_run_of(&t2.id, RoleKind::Implement).is_some());
}

#[tokio::test]
async fn manual_approval_opens_owner_action_and_owner_click_finishes_per_task_pr() {
    let f = auto_fx(
        DeliveryMode::PerTaskPr,
        FactoryPermissions {
            auto_approve_tasks: false,
            ..Default::default()
        },
        false,
    );
    let t1 = f.add_task("Settings page", &[]);

    advance_with(&f.host, &f.factory.id).await;
    let impl1 = f.active_run_of(&t1.id, RoleKind::Implement).unwrap();
    submit_report_with(
        &f.host,
        impl1.chat_session_id.as_deref().unwrap(),
        worker_ok("built settings"),
    )
    .unwrap();
    wait_for("review spawned", || {
        f.active_run_of(&t1.id, RoleKind::Review).is_some()
    })
    .await;
    let rev = f.active_run_of(&t1.id, RoleKind::Review).unwrap();
    submit_report_with(
        &f.host,
        rev.chat_session_id.as_deref().unwrap(),
        review_ok("clean"),
    )
    .unwrap();
    wait_for("awaiting approval", || {
        f.task_now(&t1.id).stage == TaskStage::AwaitingApproval
    })
    .await;
    drain().await;

    assert!(
        f.lead_sends().is_empty(),
        "lead stays asleep waiting on owner"
    );
    let open = journal::list_open_owner_actions(&f.db(), &f.factory.id).unwrap();
    assert_eq!(open.len(), 1);
    assert_eq!(open[0].task_id.as_deref(), Some(t1.id.as_str()));

    // Owner clicks approve -> state machine moves task straight to Done without waking lead.
    journal::complete_owner_action(&f.db(), &f.factory.id, open[0].id, "ship it").unwrap();
    wake::enqueue_with(&f.host, &f.factory.id);
    wait_for("task done", || f.task_now(&t1.id).stage == TaskStage::Done).await;
    drain().await;
    assert!(
        f.lead_sends().is_empty(),
        "unexpected lead sends after fix round 1: {:?}",
        f.lead_sends()
    );
}

#[tokio::test]
async fn blocked_worker_falls_back_to_waking_lead() {
    let f = auto_fx(
        DeliveryMode::IntegrationBranch,
        FactoryPermissions {
            auto_approve_tasks: true,
            ..Default::default()
        },
        false,
    );
    let t1 = f.add_task("Stripe webhook", &[]);

    advance_with(&f.host, &f.factory.id).await;
    let impl1 = f.active_run_of(&t1.id, RoleKind::Implement).unwrap();
    submit_report_with(
        &f.host,
        impl1.chat_session_id.as_deref().unwrap(),
        serde_json::json!({
            "status": "blocked",
            "prUrl": null,
            "branch": "b",
            "checks": [],
            "decisions": [],
            "unverified": [],
            "summary": "missing STRIPE_WEBHOOK_SECRET",
        }),
    )
    .unwrap();
    wait_for("lead woken for blocked worker", || {
        !f.lead_sends().is_empty()
    })
    .await;
    assert_eq!(f.task_now(&t1.id).stage, TaskStage::InFlight);
    assert!(f.active_run_of(&t1.id, RoleKind::Review).is_none());
}

/// The branch moved while the reviewer was reading: the owner is asked, once,
/// and nothing finishes on the stale review.
#[tokio::test]
async fn a_commit_after_the_review_started_asks_the_owner_instead() {
    let f = auto_fx(
        DeliveryMode::PerTaskPr,
        FactoryPermissions {
            auto_approve_tasks: true,
            ..Default::default()
        },
        false,
    );
    let t = f.add_task("Moving target", &[]);
    advance_with(&f.host, &f.factory.id).await;
    let run = f.active_run_of(&t.id, RoleKind::Implement).unwrap();
    submit_report_with(
        &f.host,
        run.chat_session_id.as_deref().unwrap(),
        worker_ok("built"),
    )
    .unwrap();
    wait_for("review spawned", || {
        f.active_run_of(&t.id, RoleKind::Review).is_some()
    })
    .await;
    *f.fake.head.lock().unwrap() = Some("c2".into());
    let review = f.active_run_of(&t.id, RoleKind::Review).unwrap();
    submit_report_with(
        &f.host,
        review.chat_session_id.as_deref().unwrap(),
        review_ok("clean"),
    )
    .unwrap();
    let asks = || journal::list_open_owner_actions(&f.db(), &f.factory.id).unwrap();
    wait_for("owner asked", || !asks().is_empty()).await;
    advance_with(&f.host, &f.factory.id).await;
    drain().await;
    assert_eq!(f.task_now(&t.id).stage, TaskStage::AwaitingApproval);
    let asks = asks();
    assert_eq!(asks.len(), 1, "{asks:?}");
    assert!(
        asks[0]
            .body
            .contains("moved from the reviewed commit c1 to c2"),
        "{}",
        asks[0].body
    );
}

/// What this thread logs until the guard is dropped, as lines of JSON.
fn logged() -> (tracing::subscriber::DefaultGuard, Arc<Mutex<Vec<u8>>>) {
    struct Lines(Arc<Mutex<Vec<u8>>>);
    impl std::io::Write for Lines {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let lines = Arc::new(Mutex::new(Vec::new()));
    let writer = lines.clone();
    let subscriber = tracing_subscriber::fmt()
        .json()
        .with_writer(move || Lines(writer.clone()))
        .finish();
    (tracing::subscriber::set_default(subscriber), lines)
}

/// The workflow engine is compared with what the factory really does: a
/// routine fix goes to the owner, where the engine wants it reviewed.
#[tokio::test]
async fn a_plan_is_compared_with_the_workflow_engine() {
    let (_guard, lines) = logged();
    let f = auto_fx(
        DeliveryMode::PerTaskPr,
        FactoryPermissions::default(),
        false,
    );
    let t = f.add_task("Compared", &[]);
    advance_with(&f.host, &f.factory.id).await;
    // Settled behind the app's back: a report would wake it on another
    // thread, whose log is not read here.
    let settle = |run: &str, summary: &str| {
        let report = Some(worker_ok(summary));
        runs::settle_run(&f.db(), run, RunOutcome::Completed { report }).unwrap();
    };
    let first = f.active_run_of(&t.id, RoleKind::Implement).unwrap();
    settle(&first.id, "built");
    let fix = PlanRun {
        factory_id: f.factory.id.clone(),
        task_id: Some(t.id.clone()),
        role_kind: RoleKind::Fix,
        role_id: "fix".into(),
        agent: Default::default(),
        permission: Some("full".into()),
        deadline_at: None,
        choice_reason: None,
        parent_run_id: Some(first.id.clone()),
        case_insensitive_paths: false,
    };
    let fix = runs::plan_run(&f.db(), fix).unwrap();
    let workspace = first.workspace_id.as_deref().unwrap();
    let session = first.chat_session_id.as_deref().unwrap();
    runs::mark_running(&f.db(), &fix.id, workspace, session).unwrap();
    settle(&fix.id, "fixed");
    advance_with(&f.host, &f.factory.id).await;
    // The factory did as planned all the same.
    assert_eq!(f.task_now(&t.id).stage, TaskStage::AwaitingApproval);
    let log = String::from_utf8(lines.lock().unwrap().clone()).unwrap();
    let compared: Vec<&str> = log
        .lines()
        .filter(|line| line.contains("claudette::workflow") && line.contains(&t.id))
        .collect();
    assert!(
        compared.iter().any(|line| {
            line.contains(r#""factory":"advance""#) && line.contains(r#""engine":"start_review""#)
        }),
        "{compared:?}"
    );
}
