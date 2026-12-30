//! Orchestration tests against [`FakeHost`]: a real database, no agents.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use claudette::db::Database;
use claudette::factory::orchestration::{self as orch, TurnEnd};
use claudette::factory::recipe::default_recipe;
use claudette::factory::runs::{self, PlanRun, RunOutcome};
use claudette::factory::state::{self as fstate, NewFactory, NewTask};
use claudette::model::{
    AgentStatus, BlockingFinding, Factory, FactoryEventKind, FactoryPermissions, FactoryRun,
    FactoryTask, Repository, RoleKind, RunStatus, TaskStage, Workspace, WorkspaceStatus,
};

use super::*;
use crate::commands::factory::host::fake::{Call, FakeHost};
use crate::commands::factory::host::{FactoryHost, Host, SendSpec, SessionLiveness};
use crate::commands::factory::review::{SpawnReviewInput, spawn_review_with};
use crate::commands::factory::supervisor;
use crate::commands::factory::wake::{self, Delivery};

#[path = "removed_person_tests.rs"]
mod removed_person;
#[path = "waiting_sends_tests.rs"]
mod waiting_sends;

// ----- fixture -----

struct Fx {
    _dir: tempfile::TempDir,
    path: PathBuf,
    fake: Arc<FakeHost>,
    host: Host,
    factory: Factory,
    lead_session: String,
    lead_run: FactoryRun,
}

fn repo(id: &str, path: &str) -> Repository {
    Repository {
        id: id.into(),
        path: path.into(),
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

fn fx() -> Fx {
    fx_with_delivery(None, None)
}

fn fx_with_delivery(
    delivery_mode: Option<claudette::model::DeliveryMode>,
    integration_branch: Option<&str>,
) -> Fx {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("claudette.db");
    let db = Database::open(&path).unwrap();
    db.insert_repository(&repo("r1", &dir.path().to_string_lossy()))
        .unwrap();
    db.insert_workspace(&workspace("lead")).unwrap();
    let lead_session = db
        .default_session_id_for_workspace("lead")
        .unwrap()
        .unwrap();
    let factory = fstate::create_factory(
        &db,
        NewFactory {
            repository_id: "r1".into(),
            lead_workspace_id: "lead".into(),
            lead_session_id: Some(lead_session.clone()),
            name: "Login Factory".into(),
            goal: "Ship login".into(),
            recipe: default_recipe(),
            permissions: FactoryPermissions::default(),
            max_workers: 3,
            budget_usd: None,
            delivery_mode,
            integration_branch: integration_branch.map(str::to_string),
        },
    )
    .unwrap();
    // What T6a does at creation: a lead run in the lead session.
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
    let lead_run = runs::mark_running(&db, &lead_run.id, "lead", &lead_session).unwrap();
    let fake = FakeHost::new(&path);
    let host = fake.host();
    fake.set_idle(&lead_session);
    Fx {
        _dir: dir,
        path,
        fake,
        host,
        factory,
        lead_session,
        lead_run,
    }
}

impl Fx {
    fn db(&self) -> Database {
        Database::open(&self.path).unwrap()
    }

    fn task(&self, title: &str) -> FactoryTask {
        fstate::create_task(
            &self.db(),
            NewTask {
                factory_id: self.factory.id.clone(),
                title: title.into(),
                spec: format!("Spec for {title}"),
                hot_files: vec![format!("src/{}.rs", title.replace(' ', "_"))],
                ..Default::default()
            },
        )
        .unwrap()
    }

    fn run(&self, id: &str) -> FactoryRun {
        runs::get_run(&self.db(), id).unwrap()
    }

    fn task_now(&self, id: &str) -> FactoryTask {
        fstate::get_task(&self.db(), id).unwrap()
    }

    fn spawn_input(&self, task: &FactoryTask) -> SpawnRunInput {
        SpawnRunInput {
            factory_id: self.factory.id.clone(),
            task_id: task.id.clone(),
            role_id: "implement-routine".into(),
            choice_reason: Some("routine".into()),
            risks: vec!["session expiry".into()],
            decided: vec!["use cookies".into()],
        }
    }

    async fn spawned(&self, title: &str) -> (FactoryTask, SpawnedRun) {
        let task = self.task(title);
        let run = spawn_run_with(&self.host, self.spawn_input(&task))
            .await
            .unwrap();
        (task, run)
    }

    fn run_count(&self) -> usize {
        self.db().list_factory_runs(&self.factory.id).unwrap().len()
    }

    fn event_count(&self) -> usize {
        self.db()
            .list_factory_events(&self.factory.id)
            .unwrap()
            .len()
    }

    fn leases(&self) -> usize {
        self.db()
            .list_factory_leases(&self.factory.id)
            .unwrap()
            .len()
    }

    fn settles(&self, run_id: &str) -> usize {
        self.db()
            .list_factory_events(&self.factory.id)
            .unwrap()
            .iter()
            .filter(|e| {
                e.kind == FactoryEventKind::RunSettled && e.run_id.as_deref() == Some(run_id)
            })
            .count()
    }

    fn pending_items(&self) -> usize {
        orch::pending_wake(&self.db(), &self.factory.id)
            .unwrap()
            .map_or(0, |b| b.items.len())
    }

    /// Prompts and specs sent into `session`, oldest first. Lead wakes run
    /// in the background, so tests look at one session at a time.
    fn sends_to(&self, session: &str) -> Vec<(String, SendSpec)> {
        self.fake
            .sends()
            .into_iter()
            .filter(|(s, _, _)| s == session)
            .map(|(_, p, spec)| (p, spec))
            .collect()
    }

    fn lead_sends(&self) -> Vec<String> {
        self.fake
            .sends()
            .into_iter()
            .filter(|(s, _, _)| *s == self.lead_session)
            .map(|(_, p, _)| p)
            .collect()
    }
}

fn worker_report(summary: &str, pr_url: Option<&str>) -> serde_json::Value {
    serde_json::json!({
        "status": "completed",
        "prUrl": pr_url,
        "branch": "factory/login",
        "checks": [],
        "decisions": [],
        "unverified": [],
        "summary": summary,
    })
}

fn changes_requested() -> serde_json::Value {
    serde_json::json!({
        "verdict": "changes_requested",
        "blocking": [{
            "path": "src/login.rs",
            "line": 3,
            "scenario": "an expired cookie logs the user in",
            "fix": "check expiry"
        }],
        "nits": [],
        "risksChecked": [],
        "summary": "one blocking issue",
    })
}

const OK: TurnEnd = TurnEnd {
    completed_ok: true,
    stopped_by_user: false,
    needs_attention: false,
};

async fn wait_until(what: &str, mut cond: impl FnMut() -> bool) {
    for _ in 0..200 {
        if cond() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("timed out waiting for {what}");
}

/// Give scheduled wakes time to run (debounce is 20 ms in the fake).
async fn settle_wakes() {
    tokio::time::sleep(Duration::from_millis(120)).await;
}

// ----- spawn_run -----

#[tokio::test]
async fn spawn_run_creates_the_workspace_starts_the_run_and_sends_at_the_role_level() {
    let f = fx();
    let (task, spawned) = f.spawned("Add login").await;

    assert_eq!(
        f.fake.count(
            |c| matches!(c, Call::CreateWorkspace { name, .. } if name == "login-factory-add-login")
        ),
        1
    );
    let sends = f.fake.sends();
    assert_eq!(sends.len(), 1);
    let (session, prompt, spec) = &sends[0];
    assert_eq!(session, &spawned.chat_session_id);
    assert_eq!(spec.permission, "full");
    assert!(prompt.contains("Spec for Add login"), "{prompt}");
    assert!(prompt.contains("session expiry") && prompt.contains("use cookies"));
    assert!(prompt.contains(&format!("/tmp/wt/{}", spawned.workspace_id)));

    let run = f.run(&spawned.run.id);
    assert_eq!(run.status, RunStatus::Running);
    assert_eq!(run.role_kind, RoleKind::Implement);
    assert_eq!(run.permission.as_deref(), Some("full"));
    assert!(
        run.deadline_at.is_some(),
        "the role's timeout sets a deadline"
    );
    let task = f.task_now(&task.id);
    assert_eq!(task.stage, TaskStage::InFlight);
    assert_eq!(
        task.workspace_id.as_deref(),
        Some(spawned.workspace_id.as_str())
    );
    assert!(f.fake.runtime().spawning_snapshot().is_empty());
    assert!(f.fake.updated.lock().unwrap().contains(&f.factory.id));
}

#[tokio::test]
async fn spawn_run_refuses_a_non_implement_role_before_creating_anything() {
    let f = fx();
    let task = f.task("t");
    let mut input = f.spawn_input(&task);
    input.role_id = "review".into();
    let err = spawn_run_with(&f.host, input).await.unwrap_err();
    assert_eq!(err.code, codes::WRONG_ROLE_KIND);
    input = f.spawn_input(&task);
    input.role_id = "nope".into();
    assert_eq!(
        spawn_run_with(&f.host, input).await.unwrap_err().code,
        "unknown_role"
    );
    assert!(f.fake.calls().is_empty());
    assert_eq!(f.run_count(), 1, "only the lead run");
}

#[tokio::test]
async fn an_unknown_skill_in_the_prompt_is_an_error_before_anything_exists() {
    let f = fx();
    let db = f.db();
    let mut factory = f.factory.clone();
    let role = factory
        .recipe
        .roles
        .iter_mut()
        .find(|r| r.id == "implement-routine")
        .unwrap();
    role.prompt.skill = Some("no-such-skill".into());
    db.update_factory(&factory).unwrap();
    let task = f.task("t");
    let err = spawn_run_with(&f.host, f.spawn_input(&task))
        .await
        .unwrap_err();
    assert_eq!(err.code, codes::PROMPT_INVALID);
    assert!(f.fake.calls().is_empty());
    assert_eq!(f.run_count(), 1);
    assert_eq!(f.task_now(&task.id).stage, TaskStage::Backlog);
}

#[tokio::test]
async fn a_failure_after_planning_settles_the_run_failed_frees_its_leases_and_keeps_the_workspace()
{
    let f = fx();
    f.fake.fail.lock().unwrap().insert("send");
    let task = f.task("t");
    let err = spawn_run_with(&f.host, f.spawn_input(&task))
        .await
        .unwrap_err();
    assert_eq!(err.code, codes::SEND_FAILED);

    let runs = runs::list_runs_for_task(&f.db(), &task.id).unwrap();
    assert_eq!(runs.len(), 1);
    let run = &runs[0];
    assert_eq!(run.status, RunStatus::Failed);
    let error = run.error.as_deref().unwrap();
    assert!(
        error.contains("send_failed") && error.contains("left for inspection"),
        "{error}"
    );
    assert_eq!(
        f.leases(),
        0,
        "settling released the task and hot-file leases"
    );
    assert_eq!(
        f.fake.count(|c| matches!(c, Call::CreateWorkspace { .. })),
        1
    );
    assert!(f.fake.runtime().spawning_snapshot().is_empty());
    wait_until("the lead hears about the failed spawn", || {
        f.lead_sends().len() == 1
    })
    .await;
}

#[tokio::test]
async fn a_mark_running_refusal_settles_the_run_and_surfaces_the_code() {
    let f = fx();
    let factory_id = f.factory.id.clone();
    // The factory is paused while the workspace is being set up.
    *f.fake.on_create_workspace.lock().unwrap() = Some(Arc::new(move |host: Host| {
        let factory_id = factory_id.clone();
        Box::pin(async move {
            let db = Database::open(host.db_path()).unwrap();
            fstate::pause_factory(&db, &factory_id).unwrap();
        })
    }));
    let task = f.task("t");
    let err = spawn_run_with(&f.host, f.spawn_input(&task))
        .await
        .unwrap_err();
    assert_eq!(err.code, "factory_not_active");
    let run = runs::list_runs_for_task(&f.db(), &task.id)
        .unwrap()
        .remove(0);
    assert_eq!(run.status, RunStatus::Failed);
    assert_eq!(f.leases(), 0);
    assert!(
        f.fake.sends().is_empty(),
        "nothing is sent to a run that did not start"
    );
}

/// A fresh worker workspace's chat exists (while the setup script runs)
/// before the run names it. The factory holds the repository's new
/// workspaces as its own for that time, so a remote prompt from anyone but
/// the owner is refused (`remote_access::factory_sessions`); afterwards the
/// run names the chat and the hold is gone.
#[tokio::test]
async fn a_worker_workspace_is_held_as_the_factorys_while_it_is_set_up() {
    let f = fx();
    let repository_id = f.factory.repository_id.clone();
    let held = Arc::new(std::sync::Mutex::new(None));
    let seen = Arc::clone(&held);
    let repo = repository_id.clone();
    *f.fake.on_create_workspace.lock().unwrap() = Some(Arc::new(move |host: Host| {
        let (seen, repo) = (Arc::clone(&seen), repo.clone());
        Box::pin(async move {
            let db = Database::open(host.db_path()).unwrap();
            *seen.lock().unwrap() = Some(db.factory_is_creating_workspace_in(&repo).unwrap());
        })
    }));
    assert!(
        !f.db()
            .factory_is_creating_workspace_in(&repository_id)
            .unwrap()
    );
    let (_task, spawned) = f.spawned("t").await;
    assert_eq!(*held.lock().unwrap(), Some(true), "held during setup");
    assert!(
        !f.db()
            .factory_is_creating_workspace_in(&repository_id)
            .unwrap(),
        "released once the run names the chat"
    );
    let refused = claudette::remote_access::factory_sessions::check_factory_prompt(
        &claudette::remote_access::CallerContext::paired_session(
            "s",
            "phone",
            claudette::remote_access::Role::Collaborator,
        ),
        f.host.db_path(),
        "send_chat_message",
        &serde_json::json!({ "chat_session_id": spawned.chat_session_id }),
    );
    assert!(refused.is_err());

    // A failed setup releases the hold too.
    f.fake.fail.lock().unwrap().insert("create_workspace");
    let task = f.task("doomed");
    spawn_run_with(&f.host, f.spawn_input(&task))
        .await
        .unwrap_err();
    assert_eq!(*held.lock().unwrap(), Some(true));
    assert!(
        !f.db()
            .factory_is_creating_workspace_in(&repository_id)
            .unwrap()
    );
}

#[tokio::test]
async fn a_run_stopped_during_setup_is_never_sent_its_prompt() {
    let f = fx();
    let task = f.task("t");
    let task_id = task.id.clone();
    *f.fake.on_create_workspace.lock().unwrap() = Some(Arc::new(move |host: Host| {
        let task_id = task_id.clone();
        Box::pin(async move {
            let db = Database::open(host.db_path()).unwrap();
            let run = runs::list_runs_for_task(&db, &task_id).unwrap().remove(0);
            drop(db);
            stop_run_with(&host, &run.id, Some("changed my mind".into()))
                .await
                .unwrap();
        })
    }));
    let err = spawn_run_with(&f.host, f.spawn_input(&task))
        .await
        .unwrap_err();
    assert_eq!(err.code, "illegal_run_status");
    assert!(f.fake.sends().iter().all(|(s, _, _)| *s == f.lead_session));
    let run = runs::list_runs_for_task(&f.db(), &task.id)
        .unwrap()
        .remove(0);
    assert_eq!(run.status, RunStatus::Stopped, "the stop stands");
}

#[tokio::test]
async fn a_worker_workspace_is_linked_to_its_task_while_setup_runs() {
    let f = fx();
    let task = f.task("t");
    let task_id = task.id.clone();
    let seen: Arc<std::sync::Mutex<Option<String>>> = Arc::default();
    let slot = seen.clone();
    let fake = f.fake.clone();
    let factory_id = f.factory.id.clone();
    *f.fake.on_workspace_setup.lock().unwrap() = Some(Arc::new(move |host: Host| {
        let (task_id, slot) = (task_id.clone(), slot.clone());
        assert!(
            fake.updated.lock().unwrap().contains(&factory_id),
            "the board hears of the link before setup"
        );
        Box::pin(async move {
            let db = Database::open(host.db_path()).unwrap();
            *slot.lock().unwrap() = fstate::get_task(&db, &task_id).unwrap().workspace_id;
        })
    }));
    let spawned = spawn_run_with(&f.host, f.spawn_input(&task)).await.unwrap();
    assert_eq!(
        seen.lock().unwrap().as_deref(),
        Some(spawned.workspace_id.as_str())
    );
    assert_eq!(
        f.task_now(&task.id).workspace_id.as_deref(),
        Some(spawned.workspace_id.as_str())
    );
}

/// A worktree whose setup was cut short is not the task's: the retry gets a
/// fresh one.
#[tokio::test]
async fn a_run_stopped_during_setup_unlinks_its_workspace() {
    let f = fx();
    let task = f.task("t");
    let task_id = task.id.clone();
    *f.fake.on_workspace_setup.lock().unwrap() = Some(Arc::new(move |host: Host| {
        let task_id = task_id.clone();
        Box::pin(async move {
            let db = Database::open(host.db_path()).unwrap();
            let run = runs::list_runs_for_task(&db, &task_id).unwrap().remove(0);
            drop(db);
            stop_run_with(&host, &run.id, None).await.unwrap();
        })
    }));
    let err = spawn_run_with(&f.host, f.spawn_input(&task))
        .await
        .unwrap_err();
    assert_eq!(err.code, "illegal_run_status");
    assert_eq!(f.task_now(&task.id).workspace_id, None);
    *f.fake.on_workspace_setup.lock().unwrap() = None;
    spawn_run_with(&f.host, f.spawn_input(&task)).await.unwrap();
    assert_eq!(
        f.fake.count(|c| matches!(c, Call::CreateWorkspace { .. })),
        2
    );
}

/// A brief that meets a bot editing files waits for it, and goes out by
/// itself: the run neither fails nor gets the brief twice.
#[tokio::test]
async fn a_brief_waits_for_a_bot_that_edits_files() {
    let f = fx();
    *f.host.runtime().busy_retry.lock().unwrap() = Duration::from_millis(10);
    *f.fake.busy_sends.lock().unwrap() = 1;
    let task = f.task("t");
    let worker = spawn_run_with(&f.host, f.spawn_input(&task)).await.unwrap();
    wait_until("the brief is taken", || {
        f.sends_to(&worker.chat_session_id).len() == 2
    })
    .await;
    // The loop found nothing more to do, and stopped.
    let retrying = &f.host.runtime().retrying;
    wait_until("the retries end", || {
        !retrying.load(std::sync::atomic::Ordering::SeqCst)
    })
    .await;
    assert_eq!(*f.fake.busy_sends.lock().unwrap(), 0);
    let sends = f.sends_to(&worker.chat_session_id);
    assert_eq!(sends.len(), 2, "refused once, then taken");
    assert_eq!(sends[0].0, sends[1].0);
    assert_eq!(f.run(&worker.run.id).status, RunStatus::Running);
}

/// A stop that lands while the first send is starting the agent waits for
/// it and then stops the agent, instead of finding nothing to stop and
/// leaving an agent running for a settled run.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_during_the_first_send_waits_for_it_and_stops_the_agent() {
    let f = fx();
    *f.fake.send_delay.lock().unwrap() = Duration::from_millis(200);
    let task = f.task("t");
    let task_id = task.id.clone();
    let stopper: Arc<std::sync::Mutex<Option<tokio::task::JoinHandle<()>>>> = Arc::default();
    let slot = stopper.clone();
    *f.fake.on_send.lock().unwrap() = Some(Arc::new(move |host: Host| {
        let (task_id, slot) = (task_id.clone(), slot.clone());
        Box::pin(async move {
            let db = Database::open(host.db_path()).unwrap();
            let Some(run) = runs::list_runs_for_task(&db, &task_id).unwrap().pop() else {
                return;
            };
            drop(db);
            let mut slot = slot.lock().unwrap();
            if slot.is_none() {
                // From elsewhere: the send holds its lock until it returns.
                *slot = Some(tokio::spawn(async move {
                    stop_run_with(&host, &run.id, None).await.unwrap();
                }));
            }
        })
    }));
    let worker = spawn_run_with(&f.host, f.spawn_input(&task)).await.unwrap();
    let stop = stopper.lock().unwrap().take().expect("stopped mid-send");
    stop.await.unwrap();
    assert_eq!(f.run(&worker.run.id).status, RunStatus::Stopped);
    let live = f.fake.live.lock().unwrap()[&worker.chat_session_id];
    assert!(!live.busy, "the agent the send started was stopped");
}

/// A send that does not return in time does not hold the stop up for
/// longer than the limit: the run settles and the stop goes ahead.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stuck_send_holds_a_stop_up_only_until_the_limit() {
    let f = fx();
    *f.host.runtime().send_wait_limit.lock().unwrap() = Duration::from_millis(100);
    *f.fake.send_delay.lock().unwrap() = Duration::from_secs(3);
    let task = f.task("t");
    let task_id = task.id.clone();
    let stopped: Arc<std::sync::Mutex<Option<std::time::Duration>>> = Arc::default();
    let slot = stopped.clone();
    let once = Arc::new(std::sync::atomic::AtomicBool::new(false));
    *f.fake.on_send.lock().unwrap() = Some(Arc::new(move |host: Host| {
        let (task_id, slot, once) = (task_id.clone(), slot.clone(), once.clone());
        Box::pin(async move {
            let db = Database::open(host.db_path()).unwrap();
            let Some(run) = runs::list_runs_for_task(&db, &task_id).unwrap().pop() else {
                return;
            };
            drop(db);
            if once.swap(true, std::sync::atomic::Ordering::SeqCst) {
                return;
            }
            tokio::spawn(async move {
                let start = std::time::Instant::now();
                stop_run_with(&host, &run.id, None).await.unwrap();
                *slot.lock().unwrap() = Some(start.elapsed());
            });
        })
    }));
    let spawn = {
        let (host, input) = (f.host.clone(), f.spawn_input(&task));
        tokio::spawn(async move { spawn_run_with(&host, input).await })
    };
    wait_until("the stop", || stopped.lock().unwrap().is_some()).await;
    let took = stopped.lock().unwrap().unwrap();
    assert!(
        took < Duration::from_secs(2),
        "waited {took:?}, not the whole send"
    );
    assert!(!spawn.is_finished(), "the send is still going");
    let run = runs::list_runs_for_task(&f.db(), &task.id)
        .unwrap()
        .remove(0);
    assert_eq!(run.status, RunStatus::Stopped);
    spawn.await.unwrap().unwrap();
}

/// A reviewer's scheduling tool calls get a tool error; its report and a
/// worker's scheduling calls do not.
#[tokio::test]
async fn a_reviewer_cannot_schedule_wakeups_or_routines() {
    use claudette::agent_mcp::protocol::BridgePayload as P;
    let f = fx();
    let (task, worker) = ready_for_review(&f).await;
    let reviewer = review(&f, &task).await.unwrap().remove(0);
    let scheduling = [
        P::ScheduleWakeup {
            delay_seconds: Some(60),
            fire_at: None,
            prompt: "check again".into(),
            reason: None,
        },
        P::CronCreate {
            name: None,
            cron_expr: "* * * * *".into(),
            prompt: "poll".into(),
            recurring: true,
        },
        P::CronList,
        P::CronDelete { id: "x".into() },
    ];
    for payload in &scheduling {
        let refusal = scheduling_refusal(payload, &f.path, &reviewer.chat_session_id);
        assert_eq!(
            refusal.as_deref(),
            Some(orch::SCHEDULING_REFUSED),
            "{payload:?}"
        );
        assert_eq!(
            scheduling_refusal(payload, &f.path, &worker.chat_session_id),
            None
        );
    }
    let other = P::Monitor {
        task_id: "t".into(),
        until: None,
    };
    assert_eq!(
        scheduling_refusal(&other, &f.path, &reviewer.chat_session_id),
        None
    );
    // An unreadable database refuses.
    let bad = f.path.join("no-such-dir").join("claudette.db");
    assert!(scheduling_refusal(&scheduling[2], &bad, &worker.chat_session_id).is_some());
}

#[test]
fn the_bridge_refuses_scheduling_before_handling_any_payload() {
    let sink = include_str!("../../agent_mcp_sink.rs");
    let body = between(
        sink,
        "async fn handle_payload(",
        "BridgePayload::SendAttachment {",
    );
    let call: String = between(body, "if let Some(refusal) =", "{")
        .split_whitespace()
        .collect::<String>()
        .replace(",)", ")");
    assert_eq!(
        call,
        "if let Some(refusal) = crate::commands::factory::orchestrator::scheduling_refusal(\
         &payload, &db_path, &chat_session_id)"
            .split_whitespace()
            .collect::<String>()
    );
    assert!(body.contains("return BridgeResponse::err(refusal);"));
}

/// A reviewer's document writes get a tool error; its document reads, and
/// a worker's writes, do not. Same session read as the scheduling refusal.
#[tokio::test]
async fn a_reviewer_cannot_write_documents() {
    use crate::agent_mcp_documents::review_write_refusal;
    use claudette::agent_mcp::tools::documents::parse;
    let f = fx();
    let (task, worker) = ready_for_review(&f).await;
    let reviewer = review(&f, &task).await.unwrap().remove(0);
    let payload = |name: &str, args: serde_json::Value| parse(name, args).unwrap();
    let writes = [
        payload(
            "doc_create",
            serde_json::json!({"title": "t", "html": "<p>x</p>"}),
        ),
        payload(
            "doc_edit",
            serde_json::json!({"id": "d", "base_version": 1, "change_summary": "s",
                "edits": [{"old_string": "x", "new_string": "y"}]}),
        ),
        payload(
            "doc_replace",
            serde_json::json!({"id": "d", "base_version": 1, "html": "<p>y</p>",
                "change_summary": "s"}),
        ),
        payload(
            "doc_update_meta",
            serde_json::json!({"id": "d", "title": "u"}),
        ),
    ];
    for write in &writes {
        let refusal = review_write_refusal(write, &f.path, &reviewer.chat_session_id)
            .unwrap_or_else(|| panic!("{write:?} was not refused"));
        assert!(!refusal.ok);
        assert_eq!(
            refusal.error.as_deref(),
            Some(orch::DOCUMENT_WRITE_REFUSED),
            "{write:?}"
        );
        assert_eq!(
            refusal.data.as_ref().unwrap()["message"],
            orch::DOCUMENT_WRITE_REFUSED
        );
        assert!(review_write_refusal(write, &f.path, &worker.chat_session_id).is_none());
    }
    let reads = [
        payload("doc_search", serde_json::json!({})),
        payload("doc_guide", serde_json::json!({})),
        payload("doc_get", serde_json::json!({"id": "d"})),
        payload("doc_versions", serde_json::json!({"id": "d"})),
    ];
    for read in &reads {
        assert!(
            review_write_refusal(read, &f.path, &reviewer.chat_session_id).is_none(),
            "{read:?}"
        );
    }
    // An unreadable database refuses a write.
    let bad = f.path.join("no-such-dir").join("claudette.db");
    assert!(review_write_refusal(&writes[0], &bad, &worker.chat_session_id).is_some());
}

#[test]
fn the_bridge_refuses_reviewer_document_writes_before_handling_them() {
    let sink = include_str!("../../agent_mcp_sink.rs");
    let body: String = between(
        sink,
        "async fn handle_payload(",
        "BridgePayload::SendAttachment {",
    )
    .split_whitespace()
    .collect();
    let check: String = "if let Some(refusal) = crate::agent_mcp_documents::review_write_refusal(\
         &payload, &db_path, &chat_session_id) { return refusal; } match payload {"
        .split_whitespace()
        .collect();
    assert!(body.contains(&check), "{body}");
}

// ----- owner Stop in the lead tab -----

/// An owner Stop in the lead's session holds wakes: pending items do not
/// re-wake the lead, through the debounce, the tick or a restart, until the
/// owner messages the lead. One note records the hold.
#[tokio::test]
async fn an_owner_stop_in_the_lead_tab_holds_wakes_until_the_owner_writes() {
    use claudette::factory::lead_hold;
    let f = fx();
    f.fake.set_idle(&f.lead_session);
    on_user_stop_with(&f.host, &f.lead_session).await;
    assert_eq!(f.run(&f.lead_run.id).status, RunStatus::Running, "D23");
    let held = f
        .db()
        .list_factory_events(&f.factory.id)
        .unwrap()
        .into_iter()
        .filter(|e| e.body == lead_hold::HELD_BODY)
        .count();
    assert_eq!(held, 1);
    assert!(f.fake.updated.lock().unwrap().contains(&f.factory.id));

    // A worker settles: an item is pending, but the lead is not woken.
    let (_task, worker) = f.spawned("t").await;
    submit_report_with(
        &f.host,
        &worker.chat_session_id,
        worker_report("done", None),
    )
    .unwrap();
    settle_wakes().await;
    assert!(f.lead_sends().is_empty());
    assert_eq!(
        wake::deliver_with(&f.host, &f.factory.id).await.unwrap(),
        Delivery::Held
    );
    supervisor::tick(&f.host, chrono::Utc::now()).await;
    let restarted = FakeHost::new(&f.path);
    restarted.set_idle(&f.lead_session);
    supervisor::startup(&restarted.host(), chrono::Utc::now()).await;
    settle_wakes().await;
    assert!(f.lead_sends().is_empty());
    assert!(restarted.sends().is_empty());
    assert!(f.pending_items() > 0, "the items stay pending");

    // A scheduled prompt in the lead tab, or a message in another tab, does
    // not release; the owner's message in the lead tab does.
    let db = f.db();
    let lead_info = orch::session_info(&db, &f.lead_session).unwrap();
    let worker_info = orch::session_info(&db, &worker.chat_session_id).unwrap();
    assert_eq!(release_on_owner_send(&db, &lead_info, true).unwrap(), None);
    assert_eq!(
        release_on_owner_send(&db, &worker_info, false).unwrap(),
        None
    );
    assert!(lead_hold::wakes_held(&db, &f.factory.id).unwrap());
    assert_eq!(
        release_on_owner_send(&db, &lead_info, false).unwrap(),
        Some(f.factory.id.clone())
    );
    assert_eq!(
        wake::deliver_with(&f.host, &f.factory.id).await.unwrap(),
        Delivery::Sent
    );
}

/// Sends and stops that are not the owner's neither start nor release
/// the hold: an app-originated send (scheduler, Monitor, the factory's own
/// sends), an agent-shell IPC call (the caller hint), and the
/// orchestrator's stop. The owner's composer send (no scope) releases.
#[tokio::test]
async fn only_the_owners_own_send_or_stop_touches_the_hold() {
    use claudette::factory::lead_hold::wakes_held;
    let f = fx();
    let held = || wakes_held(&f.db(), &f.factory.id).unwrap();
    // Stops that are not the owner's hold nothing.
    not_the_owner(on_user_stop_with(&f.host, &f.lead_session)).await;
    as_ipc_caller(
        &serde_json::json!({ "caller_session_id": "agent-session" }),
        on_user_stop_with(&f.host, &f.lead_session),
    )
    .await;
    assert!(!held());
    // The owner's Stop (from the app, or their own terminal) holds.
    as_ipc_caller(
        &serde_json::json!({}),
        on_user_stop_with(&f.host, &f.lead_session),
    )
    .await;
    assert!(held());

    let info = orch::session_info(&f.db(), &f.lead_session).unwrap();
    let send = |db: Database| {
        let info = info.clone();
        async move { release_on_owner_send(&db, &info, false).unwrap() }
    };
    assert_eq!(not_the_owner(send(f.db())).await, None, "app-originated");
    assert_eq!(
        as_ipc_caller(
            &serde_json::json!({ "caller_session_id": "agent-session" }),
            send(f.db())
        )
        .await,
        None,
        "agent shell"
    );
    assert!(held());
    assert_eq!(
        send(f.db()).await,
        Some(f.factory.id.clone()),
        "the composer"
    );
    assert!(!held());
}

/// A paired or relayed call is the owner's only when it was authorized as
/// a whole-machine Owner's own request: a Collaborator's send does not
/// release a held lead, an Approver's stop does not hold one, and neither
/// does the relay's revoke cleanup (even of an Owner's session). An
/// Owner's paired device holds and releases as the composer does.
#[tokio::test]
async fn only_an_owners_remote_call_touches_the_hold() {
    use claudette::factory::lead_hold::wakes_held;
    use claudette::remote_access::{CallerContext, Role};
    let f = fx();
    let held = || wakes_held(&f.db(), &f.factory.id).unwrap();
    let paired = |role| CallerContext::paired_session("p", "phone", role);
    let mut cleanup = CallerContext::relay_session(
        "r",
        "laptop",
        Role::Owner,
        std::sync::Arc::new(claudette::remote_access::scope::Scope::Machine),
        "dev",
        "acct",
    );
    cleanup.host_cleanup = true;

    // Stops below Owner, and revoke cleanup, hold nothing.
    for caller in [
        paired(Role::Approver),
        paired(Role::Operator),
        cleanup.clone(),
    ] {
        as_remote_caller(&caller, on_user_stop_with(&f.host, &f.lead_session)).await;
        assert!(!held(), "{caller:?} held the lead");
    }
    // An Owner's paired stop holds, as on main.
    as_remote_caller(
        &paired(Role::Owner),
        on_user_stop_with(&f.host, &f.lead_session),
    )
    .await;
    assert!(held());

    let info = orch::session_info(&f.db(), &f.lead_session).unwrap();
    let send = |db: Database| {
        let info = info.clone();
        async move { release_on_owner_send(&db, &info, false).unwrap() }
    };
    for caller in [paired(Role::Collaborator), paired(Role::Approver), cleanup] {
        assert_eq!(
            as_remote_caller(&caller, send(f.db())).await,
            None,
            "{caller:?} released the lead"
        );
        assert!(held());
    }
    // An Owner's paired send releases, as on main.
    assert_eq!(
        as_remote_caller(&paired(Role::Owner), send(f.db())).await,
        Some(f.factory.id.clone())
    );
    assert!(!held());
}

/// The factory's own sends (spawn, wake) are never the owner's.
#[tokio::test]
async fn the_factorys_own_sends_are_not_the_owners() {
    let f = fx();
    let (_task, worker) = f.spawned("t").await;
    submit_report_with(
        &f.host,
        &worker.chat_session_id,
        worker_report("done", None),
    )
    .unwrap();
    wait_until("the wake", || !f.lead_sends().is_empty()).await;
    assert!(f.fake.sends().len() >= 2, "a spawn and a wake");
    assert_eq!(*f.fake.owner_sends.lock().unwrap(), 0);
}

/// A wake that passed its first check when the owner's Stop wrote the
/// hold is dropped back to pending, not sent.
#[tokio::test]
async fn a_wake_racing_an_owner_stop_stays_pending() {
    let f = fx();
    let (_task, worker) = f.spawned("t").await;
    // The item lands while the lead is busy; its own delivery stands down.
    f.fake.set_live(
        &f.lead_session,
        SessionLiveness {
            busy: true,
            ..Default::default()
        },
    );
    submit_report_with(
        &f.host,
        &worker.chat_session_id,
        worker_report("done", None),
    )
    .unwrap();
    settle_wakes().await;
    f.fake.set_idle(&f.lead_session);
    // The owner's Stop lands between the first check and the send.
    let fid = f.factory.id.clone();
    *f.fake.on_live_sessions.lock().unwrap() = Some(Arc::new(move |host: Host| {
        let fid = fid.clone();
        Box::pin(async move {
            let db = Database::open(host.db_path()).unwrap();
            let factory = fstate::get_factory(&db, &fid).unwrap();
            claudette::factory::lead_hold::hold_wakes(&db, &factory).unwrap();
        })
    }));
    assert!(!claudette::factory::lead_hold::wakes_held(&f.db(), &f.factory.id).unwrap());
    let d = wake::deliver_with(&f.host, &f.factory.id).await.unwrap();
    assert_eq!(d, Delivery::Held);
    assert!(f.lead_sends().is_empty());
    assert!(f.pending_items() > 0);
}

/// While held, a lead session that is gone still raises the usual owner
/// action once.
#[tokio::test]
async fn a_missing_lead_is_reported_even_while_held() {
    let f = fx();
    let (_task, worker) = f.spawned("t").await;
    on_user_stop_with(&f.host, &f.lead_session).await;
    f.db().archive_chat_session(&f.lead_session).unwrap();
    submit_report_with(
        &f.host,
        &worker.chat_session_id,
        worker_report("done", None),
    )
    .unwrap();
    assert_eq!(
        wake::deliver_with(&f.host, &f.factory.id).await.unwrap(),
        Delivery::LeadMissing
    );
}

/// `settle_and_stop` waits once: the Stop command it calls does not wait
/// for the same stuck send a second time.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_waits_for_a_stuck_send_once() {
    let f = fx();
    let limit = Duration::from_millis(400);
    *f.host.runtime().send_wait_limit.lock().unwrap() = limit;
    *f.fake.send_delay.lock().unwrap() = Duration::from_secs(5);
    let task = f.task("t");
    let spawn = {
        let (host, input) = (f.host.clone(), f.spawn_input(&task));
        tokio::spawn(async move { spawn_run_with(&host, input).await })
    };
    wait_until("the send", || !f.fake.sends().is_empty()).await;
    let run = runs::list_runs_for_task(&f.db(), &task.id)
        .unwrap()
        .remove(0);
    let session = run.chat_session_id.clone().expect("running");
    // The fake's stop does what the real Stop command does first.
    *f.fake.on_stop.lock().unwrap() = Some(Arc::new(move |host: Host| {
        let session = session.clone();
        Box::pin(async move { wait_for_send_with(&host, &session).await })
    }));
    let start = std::time::Instant::now();
    stop_run_with(&f.host, &run.id, None).await.unwrap();
    let took = start.elapsed();
    assert!(took >= limit, "it waited for the send: {took:?}");
    assert!(took < limit * 2, "waited {took:?}: twice the limit");
    spawn.abort();
}

/// A Stop in a worker's tab holds nothing.
#[tokio::test]
async fn a_stop_in_a_worker_tab_does_not_hold_the_leads_wakes() {
    let f = fx();
    let (_task, worker) = f.spawned("t").await;
    on_user_stop_with(&f.host, &worker.chat_session_id).await;
    assert!(!claudette::factory::lead_hold::wakes_held(&f.db(), &f.factory.id).unwrap());
}

#[test]
fn owner_sends_and_resume_release_held_wakes() {
    let send = include_str!("../chat/send.rs");
    let body = between(
        send,
        "pub async fn send_chat_message(",
        "let allowed_tools = tools_for_level(level);",
    );
    let read = body
        .find("crate::commands::factory::orchestrator::factory_session(&db, &chat_session_id)?")
        .unwrap();
    let release = body
        .find("crate::commands::factory::orchestrator::on_owner_send(")
        .expect("send_chat_message tells the factory");
    assert!(read < release);
    assert!(
        release
            < body
                .find("persist_user_send(&db, &prepared_user_send)?")
                .unwrap()
    );
    assert!(
        between(&body[release..], "on_owner_send(", ");")
            .contains("prepared_user_send.user_msg.scheduled_task_id.is_some()")
    );

    let manage = include_str!("manage.rs");
    let resume = between(manage, "pub(crate) fn resume_factory_with<", "\n}\n");
    let released = resume
        .find("claudette::factory::lead_hold::release_wakes(&db, &factory, \"resume\")")
        .expect("resume releases held wakes");
    assert!(released < resume.find("host.wake_lead(factory_id);").unwrap());
}

/// The Stop command waits for an orchestrator send before it reads what to
/// stop (its snapshot would otherwise miss the agent being started).
#[test]
fn the_stop_command_waits_for_a_starting_send_before_its_snapshot() {
    let lifecycle = include_str!("../chat/lifecycle.rs");
    let stop = between(
        lifecycle,
        "pub async fn stop_agent(",
        "pub async fn reset_agent_session(",
    );
    let wait = stop
        .find(
            "crate::commands::factory::orchestrator::wait_for_send(&app, &chat_session_id).await;",
        )
        .expect("stop_agent waits for a factory send");
    assert!(wait < stop.find("take_stop_snapshot(session)").unwrap());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_concurrent_spawns_for_one_task_create_one_run_and_one_workspace() {
    let f = fx();
    *f.fake.create_workspace_delay.lock().unwrap() = Duration::from_millis(150);
    let task = f.task("t");
    let barrier = Arc::new(tokio::sync::Barrier::new(2));
    let handles: Vec<_> = (0..2)
        .map(|_| {
            let (host, input, barrier) = (f.host.clone(), f.spawn_input(&task), barrier.clone());
            tokio::spawn(async move {
                barrier.wait().await;
                spawn_run_with(&host, input).await
            })
        })
        .collect();
    let mut results = Vec::new();
    for h in handles {
        results.push(h.await.unwrap());
    }
    let ok = results.iter().filter(|r| r.is_ok()).count();
    assert_eq!(ok, 1, "{results:?}");
    let err = results.into_iter().find_map(Result::err).unwrap();
    assert_eq!(err.code, "lease_held");
    assert_eq!(
        f.fake.count(|c| matches!(c, Call::CreateWorkspace { .. })),
        1
    );
    assert_eq!(
        runs::list_runs_for_task(&f.db(), &task.id).unwrap().len(),
        1
    );
}

#[tokio::test]
async fn a_retry_reuses_the_tasks_workspace_with_a_fresh_session() {
    let f = fx();
    let (task, first) = f.spawned("Add login").await;
    stop_run_with(&f.host, &first.run.id, None).await.unwrap();
    let second = spawn_run_with(&f.host, f.spawn_input(&task)).await.unwrap();
    assert_eq!(second.workspace_id, first.workspace_id);
    assert_ne!(second.chat_session_id, first.chat_session_id);
    assert_eq!(
        f.fake.count(|c| matches!(c, Call::CreateWorkspace { .. })),
        1
    );
    assert_eq!(
        f.fake.count(
            |c| matches!(c, Call::CreateSession { name, .. } if name == "Implement · Add login")
        ),
        1
    );
}

#[tokio::test]
async fn a_spawn_in_progress_survives_a_reconcile() {
    let f = fx();
    // Reconcile an hour later while the workspace is still being set up:
    // the run is queued, past the grace, and its session is not live.
    *f.fake.on_create_workspace.lock().unwrap() = Some(Arc::new(|host: Host| {
        Box::pin(async move {
            let later = chrono::Utc::now() + chrono::Duration::hours(1);
            supervisor::reconcile_now(&host, later).await.unwrap();
        })
    }));
    let (_task, spawned) = f.spawned("t").await;
    assert_eq!(f.run(&spawned.run.id).status, RunStatus::Running);
}

#[tokio::test]
async fn a_started_run_whose_session_is_not_live_yet_survives_a_reconcile() {
    let f = fx();
    // Reconcile an hour later between `mark_running` and the send: the run
    // is `running`, started before the snapshot, and its session is not live.
    let fired = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let once = fired.clone();
    *f.fake.on_send.lock().unwrap() = Some(Arc::new(move |host: Host| {
        let once = once.clone();
        Box::pin(async move {
            if !once.swap(true, std::sync::atomic::Ordering::SeqCst) {
                let later = chrono::Utc::now() + chrono::Duration::hours(1);
                supervisor::reconcile_now(&host, later).await.unwrap();
            }
        })
    }));
    let (_task, spawned) = f.spawned("t").await;
    assert!(fired.load(std::sync::atomic::Ordering::SeqCst));
    assert_eq!(f.run(&spawned.run.id).status, RunStatus::Running);
}

// ----- spawn_review -----

#[tokio::test]
async fn a_review_gets_a_fresh_session_at_the_review_level() {
    let f = fx();
    let (task, worker) = f.spawned("Add login").await;
    let url = "https://github.com/o/r/pull/9";
    submit_report_with(
        &f.host,
        &worker.chat_session_id,
        worker_report("done", Some(url)),
    )
    .unwrap();

    let reviews = spawn_review_with(
        &f.host,
        SpawnReviewInput {
            factory_id: f.factory.id.clone(),
            task_id: task.id.clone(),
            risks: vec!["expiry".into()],
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(reviews.len(), 1);
    let review = &reviews[0];
    assert_eq!(review.workspace_id, worker.workspace_id);
    assert_ne!(
        review.chat_session_id, worker.chat_session_id,
        "never reuse a session"
    );
    assert_eq!(
        f.fake
            .count(|c| matches!(c, Call::CreateSession { name, .. } if name == "Review · Claude")),
        1
    );
    let sends = f.sends_to(&review.chat_session_id);
    assert_eq!(sends.len(), 1);
    let (prompt, spec) = &sends[0];
    assert_eq!(spec.permission, "review");
    assert!(prompt.contains(url) && prompt.contains("main"), "{prompt}");
    assert_eq!(f.run(&review.run.id).permission.as_deref(), Some("review"));
    assert_eq!(f.task_now(&task.id).stage, TaskStage::InReview);
}

#[tokio::test]
async fn a_review_waits_for_the_worker_and_needs_a_workspace() {
    let f = fx();
    let (task, _worker) = f.spawned("t").await;
    let input = SpawnReviewInput {
        factory_id: f.factory.id.clone(),
        task_id: task.id.clone(),
        ..Default::default()
    };
    let err = spawn_review_with(&f.host, input.clone()).await.unwrap_err();
    assert_eq!(err.code, "task_has_active_run");
    let bare = f.task("no workspace");
    let err = spawn_review_with(
        &f.host,
        SpawnReviewInput {
            task_id: bare.id,
            ..input
        },
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, codes::NO_WORKSPACE);
    assert_eq!(f.fake.count(|c| matches!(c, Call::CreateSession { .. })), 0);
}

// ----- resume_run -----

async fn reviewed(f: &Fx) -> (FactoryTask, SpawnedRun) {
    let (task, worker) = f.spawned("Add login").await;
    submit_report_with(
        &f.host,
        &worker.chat_session_id,
        worker_report("done", None),
    )
    .unwrap();
    f.fake.set_idle(&worker.chat_session_id);
    let review = spawn_review_with(
        &f.host,
        SpawnReviewInput {
            factory_id: f.factory.id.clone(),
            task_id: task.id.clone(),
            ..Default::default()
        },
    )
    .await
    .unwrap()
    .remove(0);
    submit_report_with(&f.host, &review.chat_session_id, changes_requested()).unwrap();
    (task, worker)
}

fn findings() -> Vec<BlockingFinding> {
    vec![BlockingFinding {
        path: "src/login.rs".into(),
        line: Some(3),
        scenario: "an expired cookie logs the user in".into(),
        fix: "check expiry".into(),
        ..Default::default()
    }]
}

#[tokio::test]
async fn a_fix_round_goes_into_the_idle_parent_session() {
    let f = fx();
    let (task, worker) = reviewed(&f).await;
    let fix = resume_run_with(
        &f.host,
        ResumeRunInput {
            run_id: worker.run.id.clone(),
            blocking_findings: findings(),
            note: Some("keep it small".into()),
        },
    )
    .await
    .unwrap();
    assert_eq!(fix.chat_session_id, worker.chat_session_id);
    let run = f.run(&fix.run.id);
    assert_eq!(run.role_kind, RoleKind::Fix);
    assert_eq!(run.parent_run_id.as_deref(), Some(worker.run.id.as_str()));
    let (prompt, spec) = f.sends_to(&worker.chat_session_id).pop().unwrap();
    assert_eq!(spec.permission, "full");
    assert!(
        prompt.contains("an expired cookie logs the user in"),
        "{prompt}"
    );
    assert!(prompt.contains("keep it small"));
    assert!(!prompt.contains("# Resume brief"));
    assert_eq!(f.task_now(&task.id).stage, TaskStage::InFlight);
    assert_eq!(
        f.fake.count(|c| matches!(c, Call::CreateSession { .. })),
        1,
        "only the review's"
    );
}

#[tokio::test]
async fn a_fix_round_takes_a_fresh_session_with_the_resume_brief_when_the_parent_is_busy() {
    let f = fx();
    let (_task, worker) = reviewed(&f).await;
    f.fake.set_live(
        &worker.chat_session_id,
        SessionLiveness {
            busy: true,
            needs_attention: false,
            background: false,
            steerable: false,
            remote_control: false,
        },
    );
    let fix = resume_run_with(
        &f.host,
        ResumeRunInput {
            run_id: worker.run.id.clone(),
            blocking_findings: findings(),
            note: None,
        },
    )
    .await
    .unwrap();
    assert_ne!(fix.chat_session_id, worker.chat_session_id);
    assert_eq!(fix.workspace_id, worker.workspace_id);
    let sends = f.sends_to(&fix.chat_session_id);
    assert_eq!(sends.len(), 1);
    let prompt = &sends[0].0;
    assert!(prompt.contains("# Resume brief"), "{prompt}");
    assert!(prompt.contains("an expired cookie logs the user in"));
}

#[tokio::test]
async fn a_fix_round_needs_a_settled_worker_parent() {
    let f = fx();
    let (_task, worker) = f.spawned("t").await;
    let input = ResumeRunInput {
        run_id: worker.run.id.clone(),
        ..Default::default()
    };
    let err = resume_run_with(&f.host, input.clone()).await.unwrap_err();
    assert_eq!(err.code, codes::PARENT_NOT_SETTLED);
    let err = resume_run_with(
        &f.host,
        ResumeRunInput {
            run_id: f.lead_run.id.clone(),
            ..input
        },
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, codes::WRONG_ROLE_KIND);
}

// ----- submit_report -----

#[tokio::test]
async fn an_invalid_report_is_refused_without_settling_and_a_valid_one_settles_and_wakes() {
    let f = fx();
    let (task, worker) = f.spawned("t").await;
    let err = submit_report_with(
        &f.host,
        &worker.chat_session_id,
        serde_json::json!({"summary": 1}),
    )
    .unwrap_err();
    assert_eq!(err.code, "invalid_report");
    assert_eq!(f.run(&worker.run.id).status, RunStatus::Running);

    let url = "https://github.com/o/r/pull/12";
    let settled = submit_report_with(
        &f.host,
        &worker.chat_session_id,
        worker_report("all done", Some(url)),
    )
    .unwrap();
    assert!(settled.newly_settled);
    assert_eq!(settled.run.status, RunStatus::Completed);
    assert_eq!(f.task_now(&task.id).pr_number, Some(12));
    let err =
        submit_report_with(&f.host, &worker.chat_session_id, worker_report("x", None)).unwrap_err();
    assert_eq!(err.code, codes::NO_ACTIVE_RUN);

    wait_until("the wake", || f.lead_sends().len() == 1).await;
    let sends = f.lead_sends();
    assert!(sends[0].contains("all done") && sends[0].contains(orch::WAKE_FOOTER));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_racing_report_submissions_settle_once_and_wake_once() {
    let f = fx();
    let (_task, worker) = f.spawned("t").await;
    // The lead is mid-turn, so nothing is delivered and the item stays.
    f.fake.set_live(
        &f.lead_session,
        SessionLiveness {
            busy: true,
            needs_attention: false,
            background: false,
            steerable: false,
            remote_control: false,
        },
    );
    let barrier = Arc::new(std::sync::Barrier::new(2));
    let handles: Vec<_> = (0..2)
        .map(|i| {
            let (host, session, barrier) = (
                f.host.clone(),
                worker.chat_session_id.clone(),
                barrier.clone(),
            );
            std::thread::spawn(move || {
                barrier.wait();
                submit_report_with(&host, &session, worker_report(&format!("r{i}"), None))
            })
        })
        .collect();
    let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    let wins = results
        .iter()
        .filter(|r| r.as_ref().is_ok_and(|s| s.newly_settled))
        .count();
    assert_eq!(wins, 1, "{results:?}");
    assert_eq!(f.settles(&worker.run.id), 1);
    assert_eq!(f.pending_items(), 1);
}

// ----- turn ends -----

#[tokio::test]
async fn a_turn_end_in_an_ordinary_session_writes_nothing() {
    let f = fx();
    let db = f.db();
    db.insert_workspace(&workspace("plain")).unwrap();
    let session = db
        .default_session_id_for_workspace("plain")
        .unwrap()
        .unwrap();
    let snapshot = || {
        (
            f.event_count(),
            f.db().list_factory_runs(&f.factory.id).unwrap(),
        )
    };
    let before = snapshot();
    for end in [
        OK,
        TurnEnd::default(),
        TurnEnd {
            stopped_by_user: true,
            ..OK
        },
    ] {
        on_turn_end_with(&f.host, &session, end).await;
    }
    on_attention_with(&f.host, &session).await;
    settle_wakes().await;
    assert_eq!(snapshot(), before);
    assert!(f.fake.calls().is_empty());
    assert!(f.fake.updated.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_turn_without_a_report_gets_one_reminder_at_the_runs_level_then_settles_missing_report() {
    let f = fx();
    let (task, worker) = f.spawned("t").await;
    submit_report_with(
        &f.host,
        &worker.chat_session_id,
        worker_report("done", None),
    )
    .unwrap();
    let review = spawn_review_with(
        &f.host,
        SpawnReviewInput {
            factory_id: f.factory.id.clone(),
            task_id: task.id.clone(),
            ..Default::default()
        },
    )
    .await
    .unwrap()
    .remove(0);
    let session = review.chat_session_id.clone();
    f.fake.set_idle(&session);
    on_turn_end_with(&f.host, &session, OK).await;
    let sends = f.sends_to(&session);
    assert_eq!(sends.len(), 2, "the review prompt, then the reminder");
    let (prompt, spec) = &sends[1];
    assert_eq!(
        spec.permission, "review",
        "a reviewer's reminder stays at review"
    );
    assert!(prompt.contains("report_submit"));
    assert_eq!(f.run(&review.run.id).status, RunStatus::Running);

    f.fake.set_idle(&session);
    on_turn_end_with(&f.host, &session, OK).await;
    let run = f.run(&review.run.id);
    assert_eq!(run.status, RunStatus::Failed);
    assert_eq!(run.error.as_deref(), Some(runs::MISSING_REPORT));
    assert_eq!(f.sends_to(&session).len(), 2, "one reminder only");
}

#[tokio::test]
async fn the_reminder_is_not_sent_again_after_a_restart() {
    let f = fx();
    let (_task, worker) = f.spawned("t").await;
    f.fake.set_idle(&worker.chat_session_id);
    on_turn_end_with(&f.host, &worker.chat_session_id, OK).await;
    assert_eq!(f.sends_to(&worker.chat_session_id).len(), 2);

    // A new process: fresh runtime, same database.
    let restarted = FakeHost::new(&f.path);
    restarted.set_idle(&worker.chat_session_id);
    on_turn_end_with(&restarted.host(), &worker.chat_session_id, OK).await;
    assert!(restarted.sends().is_empty());
    assert_eq!(
        f.run(&worker.run.id).error.as_deref(),
        Some(runs::MISSING_REPORT)
    );
}

#[tokio::test]
async fn a_result_then_an_exit_is_one_turn_end() {
    use claudette::agent::{AgentEvent, StreamEvent};
    let f = fx();
    let (_task, worker) = f.spawned("t").await;
    let mut observer = TurnObserver::default();
    observer.observe(&AgentEvent::Stream(StreamEvent::Result {
        subtype: "success".into(),
        is_error: None,
        result: None,
        total_cost_usd: None,
        duration_ms: None,
        usage: None,
        model_usage: None,
    }));
    observer.observe(&AgentEvent::ProcessExited(Some(1)));
    let end = observer.turn_end(false);
    assert_eq!(end, OK);
    f.fake.set_idle(&worker.chat_session_id);
    on_turn_end_with(&f.host, &worker.chat_session_id, end).await;
    assert_eq!(
        f.run(&worker.run.id).status,
        RunStatus::Running,
        "reminded, not settled"
    );

    let mut crashed = TurnObserver::default();
    crashed.observe(&AgentEvent::ProcessExited(Some(1)));
    assert_eq!(crashed.turn_end(false), TurnEnd::default());
}

#[tokio::test]
async fn turn_ends_settle_errors_and_stops_and_flag_attention() {
    let f = fx();
    let (_t1, a) = f.spawned("a").await;
    let (_t2, b) = f.spawned("b").await;
    let (_t3, c) = f.spawned("c").await;

    f.fake.set_idle(&a.chat_session_id);
    on_turn_end_with(&f.host, &a.chat_session_id, TurnEnd::default()).await;
    let run = f.run(&a.run.id);
    assert_eq!(
        (run.status, run.error.as_deref()),
        (RunStatus::Failed, Some(orch::TURN_ERROR))
    );

    on_user_stop_with(&f.host, &b.chat_session_id).await;
    assert_eq!(f.run(&b.run.id).status, RunStatus::Stopped);

    let waiting = TurnEnd {
        needs_attention: true,
        ..OK
    };
    on_turn_end_with(&f.host, &c.chat_session_id, waiting).await;
    assert_eq!(f.run(&c.run.id).status, RunStatus::NeedsAttention);
    // Answered, and the turn then ends normally: cleared, then reminded.
    f.fake.set_idle(&c.chat_session_id);
    on_turn_end_with(&f.host, &c.chat_session_id, OK).await;
    assert_eq!(f.run(&c.run.id).status, RunStatus::Running);
    let to_c = f.sends_to(&c.chat_session_id);
    assert_eq!(to_c.len(), 2, "the spawn prompt, then the reminder");
    assert!(to_c[1].0.contains("report_submit"));
}

#[tokio::test]
async fn a_turn_that_leaves_background_tasks_waits_for_their_completion_turn() {
    let f = fx();
    let (_task, worker) = f.spawned("t").await;
    let session = worker.chat_session_id.clone();
    // The turn ended, but a background build it started is still running.
    f.fake.set_live(
        &session,
        SessionLiveness {
            background: true,
            ..Default::default()
        },
    );
    on_turn_end_with(&f.host, &session, OK).await;
    assert_eq!(f.sends_to(&session).len(), 1, "no reminder yet");
    assert!(!orch::reminder_sent(&f.db(), &worker.run.id).unwrap());
    assert_eq!(f.run(&worker.run.id).status, RunStatus::Running);
    // The completion turn ends with no report and nothing left running.
    f.fake.set_idle(&session);
    on_turn_end_with(&f.host, &session, OK).await;
    assert_eq!(f.sends_to(&session).len(), 2, "now the reminder");
}

#[tokio::test]
async fn no_reminder_while_another_turn_runs() {
    let f = fx();
    let (_task, worker) = f.spawned("t").await;
    // The send left the session busy: a newer turn is running.
    on_turn_end_with(&f.host, &worker.chat_session_id, OK).await;
    assert_eq!(f.sends_to(&worker.chat_session_id).len(), 1);
    assert!(!orch::reminder_sent(&f.db(), &worker.run.id).unwrap());
    assert_eq!(f.run(&worker.run.id).status, RunStatus::Running);
}

#[tokio::test]
async fn the_leads_turn_end_never_settles_its_run_and_delivers_the_wake() {
    let f = fx();
    let (_task, worker) = f.spawned("t").await;
    f.fake.set_live(
        &f.lead_session,
        SessionLiveness {
            busy: true,
            needs_attention: false,
            background: false,
            steerable: false,
            remote_control: false,
        },
    );
    submit_report_with(
        &f.host,
        &worker.chat_session_id,
        worker_report("done", None),
    )
    .unwrap();
    settle_wakes().await;
    assert!(f.lead_sends().is_empty(), "the lead was mid-turn");

    // The lead stays busy until after the Stop, so no delivery the turn
    // ends enqueue can beat it.
    for end in [OK, TurnEnd::default()] {
        on_turn_end_with(&f.host, &f.lead_session, end).await;
    }
    // A Stop in the lead tab never settles its run; since T14a item 5 it
    // holds the wake until the owner writes to the lead.
    on_user_stop_with(&f.host, &f.lead_session).await;
    f.fake.set_idle(&f.lead_session);
    wake::enqueue_with(&f.host, &f.factory.id);
    settle_wakes().await;
    assert!(f.lead_sends().is_empty(), "held after the owner's Stop");
    let info = orch::session_info(&f.db(), &f.lead_session).unwrap();
    release_on_owner_send(&f.db(), &info, false).unwrap();
    wake::enqueue_with(&f.host, &f.factory.id);
    wait_until("the wake", || !f.lead_sends().is_empty()).await;
    settle_wakes().await;
    assert_eq!(f.lead_sends().len(), 1);
    let (_, _, spec) = f
        .fake
        .sends()
        .into_iter()
        .find(|(s, _, _)| *s == f.lead_session)
        .unwrap();
    assert_eq!(spec.permission, "full");
    assert_eq!(f.run(&f.lead_run.id).status, RunStatus::Running);
}

// ----- stop_run -----

#[tokio::test]
async fn stop_settles_before_the_stop_ends_the_turn() {
    let f = fx();
    let (_task, worker) = f.spawned("t").await;
    // Stopping the agent ends its turn in an error, as the real stop does.
    let session = worker.chat_session_id.clone();
    *f.fake.on_stop.lock().unwrap() = Some(Arc::new(move |host: Host| {
        let session = session.clone();
        Box::pin(async move {
            on_turn_end_with(&host, &session, TurnEnd::default()).await;
        })
    }));
    let settled = stop_run_with(&f.host, &worker.run.id, Some("lead said so".into()))
        .await
        .unwrap();
    assert!(settled.newly_settled);
    let run = f.run(&worker.run.id);
    assert_eq!(run.status, RunStatus::Stopped);
    assert_eq!(run.error.as_deref(), Some("lead said so"));
    assert_eq!(f.fake.count(|c| matches!(c, Call::Stop { .. })), 1);
    assert_eq!(f.leases(), 0);

    let err = stop_run_with(&f.host, &f.lead_run.id, None)
        .await
        .unwrap_err();
    assert_eq!(err.code, "invalid");
}

// ----- wake -----

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_deliveries_send_one_message() {
    let f = fx();
    let (_task, worker) = f.spawned("t").await;
    // Settle without enqueueing, so only the two deliveries below run.
    runs::settle_run(&f.db(), &worker.run.id, RunOutcome::TimedOut).unwrap();
    // A slow send: the second delivery starts while the first is sending.
    *f.fake.send_delay.lock().unwrap() = Duration::from_millis(50);
    let deliveries: Vec<_> = (0..2)
        .map(|_| {
            let (host, id) = (f.host.clone(), f.factory.id.clone());
            tokio::spawn(async move { wake::deliver_with(&host, &id).await })
        })
        .collect();
    let mut outcomes = Vec::new();
    for d in deliveries {
        outcomes.push(d.await.unwrap().unwrap());
    }
    outcomes.sort_by_key(|d| format!("{d:?}"));
    assert_eq!(outcomes, vec![Delivery::Nothing, Delivery::Sent]);
    assert_eq!(f.lead_sends().len(), 1);
}

/// T28: a run whose approval prompts come and go costs the lead one turn,
/// and a batch with no lines (a cleared flag) never starts one.
#[tokio::test]
async fn a_flapping_run_wakes_the_lead_once() {
    let f = fx();
    let (_task, worker) = f.spawned("t").await;
    let flip = |needs| {
        claudette::factory::orchestration::set_attention(&f.db(), &worker.run.id, needs)
            .unwrap()
            .unwrap();
    };
    let deliver = || wake::deliver_with(&f.host, &f.factory.id);
    flip(true);
    assert_eq!(deliver().await.unwrap(), Delivery::Sent);
    for needs in [false, true, false, true] {
        flip(needs);
        assert_eq!(deliver().await.unwrap(), Delivery::Nothing);
    }
    assert_eq!(f.lead_sends().len(), 1);
    assert!(f.lead_sends()[0].contains("needs attention"));
}

#[tokio::test]
async fn concurrent_triggers_send_one_message() {
    let f = fx();
    let (_task, worker) = f.spawned("t").await;
    runs::settle_run(&f.db(), &worker.run.id, RunOutcome::TimedOut).unwrap();
    for _ in 0..5 {
        wake::enqueue_with(&f.host, &f.factory.id);
    }
    wait_until("the wake", || !f.lead_sends().is_empty()).await;
    wake::enqueue_with(&f.host, &f.factory.id);
    settle_wakes().await;
    assert_eq!(f.lead_sends().len(), 1);
}

#[tokio::test]
async fn a_paused_factory_keeps_its_wake_until_it_resumes() {
    let f = fx();
    let (_task, worker) = f.spawned("t").await;
    fstate::pause_factory(&f.db(), &f.factory.id).unwrap();
    runs::settle_run(&f.db(), &worker.run.id, RunOutcome::TimedOut).unwrap();
    assert_eq!(
        wake::deliver_with(&f.host, &f.factory.id).await.unwrap(),
        Delivery::NotAllowed
    );
    fstate::resume_factory(&f.db(), &f.factory.id).unwrap();
    wake::enqueue_with(&f.host, &f.factory.id);
    wait_until("the wake after resume", || f.lead_sends().len() == 1).await;
}

#[tokio::test]
async fn a_lead_waiting_on_a_question_is_not_interrupted() {
    let f = fx();
    let (_task, worker) = f.spawned("t").await;
    runs::settle_run(&f.db(), &worker.run.id, RunOutcome::TimedOut).unwrap();
    f.fake.set_live(
        &f.lead_session,
        SessionLiveness {
            busy: false,
            needs_attention: true,
            background: false,
            steerable: false,
            remote_control: false,
        },
    );
    assert_eq!(
        wake::deliver_with(&f.host, &f.factory.id).await.unwrap(),
        Delivery::LeadBusy
    );
    assert_eq!(f.pending_items(), 1);
}

// ----- supervisor -----

#[tokio::test]
async fn after_a_restart_dead_runs_settle_session_gone_and_the_wake_is_delivered() {
    let f = fx();
    let (_task, worker) = f.spawned("t").await;

    // The app restarts: no agent is live, the runtime is new.
    let restarted = FakeHost::new(&f.path);
    supervisor::startup(
        &restarted.host(),
        chrono::Utc::now() + chrono::Duration::seconds(1),
    )
    .await;
    let run = f.run(&worker.run.id);
    assert_eq!(
        (run.status, run.error.as_deref()),
        (RunStatus::Failed, Some(runs::SESSION_GONE))
    );
    assert_eq!(f.run(&f.lead_run.id).status, RunStatus::Running, "D23");
    assert_eq!(f.leases(), 0);
    wait_until("the wake", || restarted.sends().len() == 1).await;
    let (session, prompt, _) = restarted.sends().remove(0);
    assert_eq!(session, f.lead_session);
    assert!(prompt.contains(runs::SESSION_GONE));
}

#[tokio::test]
async fn a_wake_pending_before_a_restart_is_delivered_after_it() {
    let f = fx();
    let (_task, worker) = f.spawned("t").await;
    // The lead is mid-turn when the run settles, then the app quits.
    f.fake.set_live(
        &f.lead_session,
        SessionLiveness {
            busy: true,
            needs_attention: false,
            background: false,
            steerable: false,
            remote_control: false,
        },
    );
    submit_report_with(
        &f.host,
        &worker.chat_session_id,
        worker_report("done", None),
    )
    .unwrap();
    settle_wakes().await;
    assert!(f.lead_sends().is_empty());
    assert_eq!(f.pending_items(), 1);

    let restarted = FakeHost::new(&f.path);
    supervisor::startup(&restarted.host(), chrono::Utc::now()).await;
    wait_until("the wake", || restarted.sends().len() == 1).await;
    assert!(restarted.sends()[0].1.contains("done"));
    // The cursor is written just after the send returns.
    wait_until("the cursor", || f.pending_items() == 0).await;
}

#[tokio::test]
async fn a_run_queued_by_a_spawner_that_died_is_settled_after_the_grace_period() {
    let f = fx();
    let task = f.task("t");
    // The app died between plan_run and creating the workspace.
    let queued = runs::plan_run(
        &f.db(),
        PlanRun {
            factory_id: f.factory.id.clone(),
            task_id: Some(task.id.clone()),
            role_kind: RoleKind::Implement,
            role_id: "implement-routine".into(),
            agent: Default::default(),
            permission: Some("full".into()),
            deadline_at: None,
            choice_reason: None,
            parent_run_id: None,
            case_insensitive_paths: false,
        },
    )
    .unwrap();
    assert!(f.leases() > 0);
    let restarted = FakeHost::new(&f.path);
    let host = restarted.host();
    supervisor::reconcile_now(&host, chrono::Utc::now())
        .await
        .unwrap();
    assert_eq!(
        f.run(&queued.id).status,
        RunStatus::Queued,
        "within the grace period"
    );
    let later = chrono::Utc::now() + runs::QUEUED_RUN_GRACE + chrono::Duration::minutes(1);
    supervisor::reconcile_now(&host, later).await.unwrap();
    let run = f.run(&queued.id);
    assert_eq!(
        (run.status, run.error.as_deref()),
        (RunStatus::Failed, Some(runs::SESSION_GONE))
    );
    assert_eq!(f.leases(), 0);
    // The task is free for a new spawn.
    spawn_run_with(&host, f.spawn_input(&task)).await.unwrap();
}

#[tokio::test]
async fn overdue_runs_time_out_and_their_agents_stop() {
    let f = fx();
    let (_task, worker) = f.spawned("t").await;
    let later = chrono::Utc::now() + chrono::Duration::hours(2);
    supervisor::tick(&f.host, later).await;
    let run = f.run(&worker.run.id);
    assert_eq!(run.status, RunStatus::TimedOut);
    assert_eq!(
        f.fake
            .count(|c| matches!(c, Call::Stop { session } if *session == worker.chat_session_id)),
        1
    );
    assert_eq!(f.run(&f.lead_run.id).status, RunStatus::Running);
}

#[tokio::test]
async fn the_tick_syncs_attention_from_the_live_sessions() {
    let f = fx();
    let (_task, worker) = f.spawned("t").await;
    f.fake.set_live(
        &worker.chat_session_id,
        SessionLiveness {
            busy: true,
            needs_attention: true,
            background: false,
            steerable: false,
            remote_control: false,
        },
    );
    supervisor::tick(&f.host, chrono::Utc::now()).await;
    assert_eq!(f.run(&worker.run.id).status, RunStatus::NeedsAttention);
    f.fake.set_live(
        &worker.chat_session_id,
        SessionLiveness {
            busy: true,
            needs_attention: false,
            background: false,
            steerable: false,
            remote_control: false,
        },
    );
    supervisor::tick(&f.host, chrono::Utc::now()).await;
    assert_eq!(f.run(&worker.run.id).status, RunStatus::Running);
}

#[tokio::test]
async fn the_supervisor_does_nothing_without_open_factories() {
    let f = fx();
    let (_task, worker) = f.spawned("t").await;
    runs::settle_run(&f.db(), &worker.run.id, RunOutcome::TimedOut).unwrap();
    // Completing settles the lead run with the factory (D22).
    claudette::factory::lead::complete_factory_with_lead(&f.db(), &f.factory.id).unwrap();
    let quiet = FakeHost::new(&f.path);
    supervisor::startup(&quiet.host(), chrono::Utc::now()).await;
    supervisor::tick(
        &quiet.host(),
        chrono::Utc::now() + chrono::Duration::hours(3),
    )
    .await;
    settle_wakes().await;
    assert!(quiet.calls().is_empty());
}

// ----- environment and names -----

#[tokio::test]
async fn factory_sessions_get_their_run_in_the_environment() {
    let f = fx();
    let (_task, worker) = f.spawned("t").await;
    let db = f.db();
    let vars = session_env_vars(
        &factory_session(&db, &worker.chat_session_id).unwrap(),
        &worker.chat_session_id,
    );
    let get = |k: &str| vars.iter().find(|(n, _)| *n == k).map(|(_, v)| v.as_str());
    assert_eq!(
        get("CLAUDETTE_SESSION_ID"),
        Some(worker.chat_session_id.as_str())
    );
    assert_eq!(get("CLAUDETTE_FACTORY_ID"), Some(f.factory.id.as_str()));
    assert_eq!(
        get("CLAUDETTE_FACTORY_RUN_ID"),
        Some(worker.run.id.as_str())
    );
    assert_eq!(get("CLAUDETTE_FACTORY_ROLE"), Some("implement-routine"));
    let plain = session_env_vars(
        &factory_session(&db, "some-session").unwrap(),
        "some-session",
    );
    assert_eq!(
        plain,
        vec![("CLAUDETTE_SESSION_ID", "some-session".to_string())]
    );
}

#[test]
fn worker_workspace_names_pass_the_name_validator() {
    for (factory, task, want) in [
        ("Login Factory", "Add login!", "login-factory-add-login"),
        ("", "", "factory-task"),
        ("Ünïcode", "Fix #12: crash", "n-code-fix-12-crash"),
    ] {
        let name = worker_workspace_name(factory, task);
        assert_eq!(name, want);
        assert!(
            claudette::workspace_alloc::is_valid_workspace_name(&name),
            "{name}"
        );
    }
}

#[test]
fn every_orchestrator_code_is_distinct_from_the_core_codes() {
    for code in codes::ALL {
        assert!(
            !claudette::factory::FactoryError::CODES.contains(code),
            "{code}"
        );
    }
}

// ----- wiring -----
//
// The hooks live in code that cannot run in a unit test (the chat stream
// loops, the Stop command, app setup), so pin each call and its position.

fn between<'a>(text: &'a str, start: &str, end: &str) -> &'a str {
    let from = text
        .find(start)
        .unwrap_or_else(|| panic!("missing {start:?}"));
    let rest = &text[from..];
    let to = rest
        .find(end)
        .unwrap_or_else(|| panic!("missing {end:?} after {start:?}"));
    &rest[..to]
}

#[test]
fn the_send_loop_observes_every_event_and_reports_the_turn_end_once() {
    let send = include_str!("../chat/send.rs");
    // One observer, bound to the turn's session (stall detection, T22).
    assert_eq!(send.matches("TurnObserver::for_session(").count(), 1);
    assert_eq!(send.matches("TurnObserver::default()").count(), 0);
    assert!(send.contains(
        "TurnObserver::for_session(\n            &chat_session_id_for_stream,\n        )"
    ));
    assert_eq!(send.matches("factory_turn.observe(&event);").count(), 1);
    assert_eq!(send.matches("factory_turn.finish(").count(), 1);
    let stream = between(
        send,
        "let mut rx = turn_handle.event_rx;",
        "factory_turn.finish(",
    );
    let declared = stream.find("TurnObserver::for_session(").unwrap();
    let loop_at = stream
        .find("while let Some(event) = rx.recv().await")
        .unwrap();
    assert!(declared < loop_at, "declared before the loop");
    let body = &stream[loop_at..];
    let observe = body.find("factory_turn.observe(&event);").unwrap();
    let forward = body
        .find("let _ = app.emit(\"agent-stream\", &payload);")
        .unwrap();
    assert!(observe < forward, "observed before the event is forwarded");
    // `finish` follows the loop's closing brace directly (T16: after the
    // forward, the loop's last statement is the deferred usage write).
    assert!(send.contains(
        "let _ = app.emit(\"agent-stream\", &payload);\n            turn_usage::write_after_forward(usage_write, &app, &db_path);\n        }\n        factory_turn.finish(&app, &chat_session_id_for_stream);"
    ));
}

/// The background wake's injected turn and the turns the CLI starts by itself
/// both run through `detached_turns::TurnRecorder`, which observes every event
/// before forwarding it. The wake reports its turn's end once its flags are
/// cleared (never for a wedged turn, nor when it sent no prompt); a
/// self-started turn reports after releasing `active_pid`, except on a
/// hand-off, where the sender's loop owns the rest of the turn.
#[test]
fn the_background_wake_turn_reports_its_end_after_clearing_the_wake_flags() {
    let rec = include_str!("../chat/send/detached_turns.rs");
    assert_eq!(rec.matches("factory_turn.observe(&event);").count(), 1);
    // Bound to the turn's session (stall detection, T22).
    assert_eq!(
        rec.matches("TurnObserver::for_session(&chat_session_id)")
            .count(),
        1
    );
    assert_eq!(rec.matches("TurnObserver::default()").count(), 0);
    let record = &rec[rec.find("pub(super) async fn record(").unwrap()..];
    let observe = record.find("self.factory_turn.observe(&event);").unwrap();
    let is_done = record.find("let is_done = matches!(").unwrap();
    let forward = record
        .find("let _ = self.app.emit(\"agent-stream\", &payload);")
        .unwrap();
    assert!(observe < is_done, "observed before the loop can break");
    assert!(observe < forward, "observed before the event is forwarded");

    let bg = include_str!("../chat/send/background_tasks.rs");
    assert_eq!(
        bg.matches("factory_turn.finish(&app, &chat_session_id);")
            .count(),
        1
    );
    assert!(bg.contains("Some(recorder.into_factory_turn()),"));
    let finish_fn = &bg[bg.find("async fn finish_background_wake(").unwrap()..];
    let cleared = finish_fn
        .find("session.background_wake_active = false;\n            if wake_turn.is_some() && session.active_pid == Some(ps.pid())")
        .unwrap();
    let finish = finish_fn
        .find("if !wake_turn_wedged && let Some(factory_turn) = factory_turn {\n        factory_turn.finish(&app, &chat_session_id);")
        .unwrap();
    assert!(cleared < finish);
    // The skip path (the CLI answered by itself) ran no wake turn.
    assert!(bg.contains(
        "finish_background_wake(app, db_path, workspace_id, chat_session_id, &ps, None, None)"
    ));

    let watch = &rec[rec.find("pub(crate) fn watch(").unwrap()..];
    assert_eq!(
        watch
            .matches("factory_turn.finish(&app, &chat_session_id);")
            .count(),
        1
    );
    let not_handed_off = watch
        .find("if end != DetachedTurnEnd::HandedOff {")
        .unwrap();
    let released = watch
        .find("release_turn(&app, &chat_session_id, pid).await;")
        .unwrap();
    let reported = watch
        .find("factory_turn.finish(&app, &chat_session_id);")
        .unwrap();
    assert!(not_handed_off < released && released < reported);
}

#[test]
fn remote_control_turns_report_their_end_to_the_factory() {
    let rc = include_str!("../chat/remote_control.rs");
    let monitor = between(
        rc,
        "async fn ensure_remote_control_monitor(",
        "enum RemoteMonitorTurnGate",
    );
    // One observer per remote turn, made when the remote turn starts, so a
    // local turn on the same process (reported by `send.rs`) is never
    // reported twice.
    let started = monitor.find("remote_turn_active = true;").unwrap();
    let made = monitor
        .find("factory_turn = Some(TurnObserver::for_session(&chat_session_id));")
        .unwrap();
    assert!(started < made);
    // Every event of the turn is observed before it is forwarded.
    let observe = monitor.find("turn.observe(&event);").unwrap();
    // The turn's forward is the one followed by its usage write (T16).
    let forward = monitor
        .find(
            "emit_agent_stream(&app, &workspace_id, &chat_session_id, event);\n            super::send::turn_usage::write_after_forward(",
        )
        .unwrap();
    assert!(observe < forward);
    // Each block takes the observer AND reports through it.
    let finish = "if let Some(turn) = factory_turn.take() {\n";
    let call = "turn.finish(&app, &chat_session_id);";
    assert_eq!(
        monitor.matches(finish).count(),
        3,
        "on Result, on exit, and when the stream closes"
    );
    let mut rest = monitor;
    while let Some(at) = rest.find(finish) {
        let block = &between(&rest[at..], finish, "}")[finish.len()..];
        assert_eq!(block.trim(), call, "the block finishes the turn: {block:?}");
        rest = &rest[at + finish.len()..];
    }
    let closed = between(monitor, "// The stream closed mid remote turn", "});");
    assert!(closed.contains(finish));
    // On Result: after `active_pid` is cleared, so the session reads idle.
    let done = between(monitor, "if is_done {", "remote_turn_active = false;");
    let cleared = done.find("session.active_pid = None;").unwrap();
    assert!(cleared < done.find(finish).expect("finished at the turn's end"));
    // A process that dies mid-turn ends the turn too.
    let exited = between(
        monitor,
        "if let AgentEvent::ProcessExited(_) = &event {",
        "break;",
    );
    assert!(exited.contains(finish));
    assert!(
        exited.find("clear_monitor_on_exit").unwrap() < exited.find(finish).unwrap(),
        "after the exit clears the session's pid"
    );
}

/// Sends and stops that are not the owner's run in the not-the-owner scope
/// at every entry: the dispatch path (scheduler, Monitor, factory sends),
/// agent-shell IPC sends and stops (caller hint), and the orchestrator's
/// own stops.
#[test]
fn every_non_owner_entry_is_scoped() {
    let flat = |s: &str| s.split_whitespace().collect::<String>();
    let sched = flat(include_str!("../scheduling.rs"));
    assert!(sched.contains(&flat(
        "let result = crate::commands::factory::orchestrator::not_the_owner(
            crate::commands::chat::send::send_chat_message("
    )));
    let ipc = flat(include_str!("../../ipc.rs"));
    assert!(ipc.contains(&flat(
        "crate::commands::factory::orchestrator::as_ipc_caller(
            params,
            crate::commands::chat::send::send_chat_message("
    )));
    assert!(ipc.contains(&flat(
        "crate::commands::factory::orchestrator::as_ipc_caller(
            params,
            crate::commands::chat::lifecycle::stop_agent(chat_session_id, app.clone(), state),"
    )));
    // A photo send is `send_chat_message` with attachments.
    let photos = flat(include_str!("../../mobile_rpc/usage.rs"));
    assert!(photos.contains(&flat(
        "crate::commands::factory::orchestrator::as_ipc_caller(
            params,
            crate::commands::chat::send::send_chat_message("
    )));
    let host = flat(include_str!("host.rs"));
    assert!(host.contains(&flat(
        "super::orchestrator::not_the_owner(crate::commands::chat::lifecycle::stop_agent("
    )));
}

/// A standalone `claudette-server` runs its own agents, outside this app:
/// a factory run whose turns run there has no live agent here, so the
/// supervisor settles it `session_gone` on its next tick (documented).
#[tokio::test]
async fn a_run_whose_agent_is_not_live_in_the_app_is_settled_by_the_tick() {
    let f = fx();
    let (_task, worker) = f.spawned("t").await;
    f.fake.live.lock().unwrap().remove(&worker.chat_session_id);
    supervisor::tick(&f.host, chrono::Utc::now() + chrono::Duration::seconds(1)).await;
    let run = f.run(&worker.run.id);
    assert_eq!(
        (run.status, run.error.as_deref()),
        (RunStatus::Failed, Some(runs::SESSION_GONE))
    );
    assert_eq!(f.leases(), 0);
}

#[test]
fn every_agent_spawn_gets_the_session_environment() {
    let send = include_str!("../chat/send.rs");
    let env = between(
        send,
        "let mut ws_env = WorkspaceEnv::from_workspace(",
        "let ws_env_for_persistent",
    );
    let call = between(env, "ws_env.session_vars =", ";");
    assert!(call.contains("crate::commands::factory::orchestrator::session_env_vars("));
    assert!(call.contains("&factory_session") && call.contains("&chat_session_id"));
}

#[test]
fn attention_prompts_reach_the_factory() {
    let send = include_str!("../chat/send.rs");
    let routed = between(send, "if let Some(kind) = kind {", "let payload");
    assert!(
        routed.contains("crate::commands::factory::orchestrator::on_attention_prompt("),
        "CLI control_request prompts must call on_attention_prompt"
    );
    let sink = include_str!("../../agent_mcp_sink.rs");
    let mcp_block = between(sink, "async fn block_on_interactive(", "match rx.await {");
    assert!(
        mcp_block.contains("crate::commands::factory::orchestrator::on_attention_prompt("),
        "MCP ask_user/request_review prompts must call on_attention_prompt (Bug #7)"
    );
}

#[test]
fn stop_settles_the_run_before_interrupting() {
    let lifecycle = include_str!("../chat/lifecycle.rs");
    let stop = between(
        lifecycle,
        "pub async fn stop_agent(",
        "pub async fn reset_agent_session(",
    );
    let hook = stop
        .find("crate::commands::factory::orchestrator::on_user_stop(&app, &chat_session_id).await;")
        .expect("stop_agent calls the factory hook");
    let interrupt = stop.find("ps.interrupt_turn()").unwrap();
    assert!(hook < interrupt);
    // Each way to kill, and each only once, so none comes earlier.
    for kill in ["agent::stop_agent(pid)", "::kill_trees("] {
        assert_eq!(stop.matches(kill).count(), 1, "{kill}");
        assert!(hook < stop.find(kill).unwrap(), "{kill}");
    }
}

#[test]
fn the_supervisor_starts_with_the_app() {
    let main = include_str!("../../main.rs");
    assert_eq!(
        main.matches("commands::factory::supervisor::start(app.handle());")
            .count(),
        1
    );
}

#[test]
fn every_send_resolves_its_level_through_the_reviewer_ceiling() {
    let send = include_str!("../chat/send.rs");
    let body = between(
        send,
        "pub async fn send_chat_message(",
        "let allowed_tools = tools_for_level(level);",
    );
    let read = body
        .find("crate::commands::factory::orchestrator::factory_session(&db, &chat_session_id)?")
        .expect("send_chat_message reads the factory session");
    let persist = body
        .find("persist_user_send(&db, &prepared_user_send)?")
        .unwrap();
    assert!(read < persist, "read before the user row is written");
    // A project-page review refuses an ACP harness before anything is stored.
    let harness = between(body, "if factory_session.project_review.is_some() {", "}");
    assert!(harness.contains("check_review_harness(backend_runtime.harness)"));
    assert!(body.find("project_review.is_some()").unwrap() < persist);
    let level = between(body, "let level =", ";");
    assert!(
        level.contains("crate::commands::factory::orchestrator::effective_level(")
            && level.contains("&factory_session")
            && level.contains("permission_level.as_deref()"),
        "{level}"
    );
    assert_eq!(
        body.matches("let level =").count(),
        1,
        "one place decides the level"
    );
}

// ----- fix round -----

fn archive_workspace(f: &Fx, ws: &str) {
    f.db()
        .update_workspace_status(ws, &WorkspaceStatus::Archived, None)
        .unwrap();
}

fn set_review_permission(f: &Fx, level: &str) {
    let mut factory = fstate::get_factory(&f.db(), &f.factory.id).unwrap();
    for role in &mut factory.recipe.roles {
        if role.kind == RoleKind::Review {
            role.permission = level.into();
        }
    }
    f.db().update_factory(&factory).unwrap();
}

#[tokio::test]
async fn a_recipe_cannot_give_a_reviewer_more_than_review() {
    let f = fx();
    set_review_permission(&f, "full");
    let (task, worker) = f.spawned("t").await;
    submit_report_with(
        &f.host,
        &worker.chat_session_id,
        worker_report("done", None),
    )
    .unwrap();
    let review = spawn_review_with(
        &f.host,
        SpawnReviewInput {
            factory_id: f.factory.id.clone(),
            task_id: task.id.clone(),
            ..Default::default()
        },
    )
    .await
    .unwrap()
    .remove(0);
    let sends = f.sends_to(&review.chat_session_id);
    assert_eq!(sends[0].1.permission, "review");
    let run = f.run(&review.run.id);
    assert_eq!(run.permission.as_deref(), Some("review"));
    // A run row that somehow says `full` is still sent at `review`.
    let mut forged = run.clone();
    forged.permission = Some("full".into());
    assert_eq!(send_spec_for_run(&forged).permission, "review");
    // And the session itself is capped for anyone who sends into it.
    let info = factory_session(&f.db(), &review.chat_session_id).unwrap();
    for requested in [None, Some("full"), Some("standard")] {
        assert_eq!(info.level_cap(requested), Some("review"));
    }
    let worker_info = factory_session(&f.db(), &worker.chat_session_id).unwrap();
    assert_eq!(worker_info.level_cap(Some("full")), None);
    // What send_chat_message resolves: reviewer capped, others unchanged.
    for requested in [None, Some("full"), Some("standard")] {
        assert_eq!(effective_level(&info, requested), "review", "{requested:?}");
    }
    assert_eq!(effective_level(&worker_info, None), "full");
    assert_eq!(effective_level(&worker_info, Some("standard")), "standard");
    let plain = factory_session(&f.db(), "plain-session").unwrap();
    assert_eq!(effective_level(&plain, Some("readonly")), "readonly");
    assert_eq!(effective_level(&plain, None), "full");
}

#[tokio::test]
async fn a_shared_result_ending_two_stream_loops_never_settles_a_working_run() {
    let f = fx();
    let (_task, worker) = f.spawned("t").await;
    let session = worker.chat_session_id.clone();
    f.fake.set_idle(&session);
    // First loop: reminder sent, and the session is busy with it.
    on_turn_end_with(&f.host, &session, OK).await;
    assert_eq!(f.sends_to(&session).len(), 2);
    // Second loop ended on the same result: the claim is lost but the
    // reminder turn is running, so the run stays open.
    on_turn_end_with(&f.host, &session, OK).await;
    assert_eq!(f.run(&worker.run.id).status, RunStatus::Running);
    // An error result shared the same way leaves it open too.
    on_turn_end_with(&f.host, &session, TurnEnd::default()).await;
    assert_eq!(f.run(&worker.run.id).status, RunStatus::Running);
    // Once that turn really ends with no report, the run settles.
    f.fake.set_idle(&session);
    on_turn_end_with(&f.host, &session, OK).await;
    assert_eq!(
        f.run(&worker.run.id).error.as_deref(),
        Some(runs::MISSING_REPORT)
    );
}

#[tokio::test]
async fn a_lead_with_a_never_ending_background_task_is_still_woken() {
    let f = fx();
    let (_task, worker) = f.spawned("t").await;
    f.fake.set_live(
        &f.lead_session,
        SessionLiveness {
            background: true,
            ..Default::default()
        },
    );
    runs::settle_run(&f.db(), &worker.run.id, RunOutcome::TimedOut).unwrap();
    assert_eq!(
        wake::deliver_with(&f.host, &f.factory.id).await.unwrap(),
        Delivery::Sent
    );
}

// D41, one rule for every spawn kind. This test used to pin a fresh
// workspace from the base branch for an implement retry.
#[tokio::test]
async fn an_implement_retry_restores_the_tasks_archived_workspace() {
    let f = fx();
    let (task, first) = f.spawned("Add login").await;
    stop_run_with(&f.host, &first.run.id, None).await.unwrap();
    archive_workspace(&f, &first.workspace_id);
    let second = spawn_run_with(&f.host, f.spawn_input(&task)).await.unwrap();
    assert_eq!(second.workspace_id, first.workspace_id);
    assert_ne!(second.chat_session_id, first.chat_session_id);
    assert_eq!(
        f.fake.count(|c| matches!(c, Call::CreateWorkspace { .. })),
        1
    );
    assert_eq!(
        f.fake.count(|c| matches!(c, Call::RestoreWorkspace { .. })),
        1
    );
    assert_eq!(
        workspace_row(&f, &first.workspace_id).status,
        WorkspaceStatus::Active
    );
}

#[tokio::test]
async fn an_archived_workspace_is_left_alone_while_a_run_is_unsettled() {
    let f = fx();
    let (task, first) = f.spawned("t").await;
    archive_workspace(&f, &first.workspace_id);
    let err = spawn_run_with(&f.host, f.spawn_input(&task))
        .await
        .unwrap_err();
    assert_eq!(err.code, "task_has_active_run");
    assert_eq!(
        f.task_now(&task.id).workspace_id.as_deref(),
        Some(first.workspace_id.as_str())
    );
    assert_eq!(
        f.fake.count(|c| matches!(c, Call::RestoreWorkspace { .. })),
        0
    );
}

// B1: a refused implement spawn used to detach the archived workspace
// before the plan refused it, and the next fix round called the work lost.
#[tokio::test]
async fn a_refused_implement_spawn_keeps_the_archived_workspace_for_the_fix_round() {
    let f = fx();
    let (task, worker) = reviewed(&f).await;
    assert_eq!(f.task_now(&task.id).stage, TaskStage::InReview);
    archive_workspace(&f, &worker.workspace_id);
    let err = spawn_run_with(&f.host, f.spawn_input(&task))
        .await
        .unwrap_err();
    assert_eq!(err.code, "task_stage_refused", "{err}");
    assert_eq!(
        f.task_now(&task.id).workspace_id.as_deref(),
        Some(worker.workspace_id.as_str())
    );
    assert_eq!(
        workspace_row(&f, &worker.workspace_id).status,
        WorkspaceStatus::Archived,
        "a run that cannot be planned restores nothing"
    );
    let fix = resume_run_with(&f.host, fix_input(&worker)).await.unwrap();
    assert_eq!(fix.workspace_id, worker.workspace_id);
}

// The way out of a workspace that cannot be restored: the owner deletes it,
// which clears the task's link, and the next implement run starts fresh.
#[tokio::test]
async fn deleting_an_unrecoverable_workspace_lets_an_implement_run_start_fresh() {
    let f = fx();
    let repo = f._dir.path();
    git(repo, &["init", "-b", "main"]).await;
    git(repo, &["config", "user.email", "test@test.com"]).await;
    git(repo, &["config", "user.name", "Test"]).await;
    git(repo, &["config", "commit.gpgsign", "false"]).await;
    git(repo, &["commit", "--allow-empty", "-m", "initial"]).await;
    let base = tempfile::tempdir().unwrap();
    *f.fake.worktree_base.lock().unwrap() = Some(base.path().to_path_buf());
    // The worker's branch never existed in this repository: it is gone.
    let (task, first) = f.spawned("Add login").await;
    stop_run_with(&f.host, &first.run.id, None).await.unwrap();
    archive_workspace(&f, &first.workspace_id);
    let name = workspace_row(&f, &first.workspace_id).name;

    let err = spawn_run_with(&f.host, f.spawn_input(&task))
        .await
        .unwrap_err();
    assert_eq!(err.code, codes::WORKSPACE_UNRECOVERABLE);
    assert!(
        err.message.contains("the implement run for task")
            && err.message.contains("no longer exists")
            && err
                .message
                .contains(&format!("ask the owner to delete its workspace `{name}`")),
        "{err}"
    );
    assert_eq!(
        f.task_now(&task.id).workspace_id.as_deref(),
        Some(first.workspace_id.as_str()),
        "refusing detaches nothing"
    );
    assert_eq!(
        f.fake.count(|c| matches!(c, Call::CreateWorkspace { .. })),
        1
    );

    // What the owner's Delete does to the row.
    f.db()
        .delete_workspace_with_summary(&first.workspace_id)
        .unwrap();
    assert_eq!(f.task_now(&task.id).workspace_id, None);
    let second = spawn_run_with(&f.host, f.spawn_input(&task)).await.unwrap();
    assert_ne!(second.workspace_id, first.workspace_id);
    assert_eq!(
        f.fake.count(|c| matches!(c, Call::CreateWorkspace { .. })),
        2
    );
    assert_eq!(
        f.task_now(&task.id).workspace_id.as_deref(),
        Some(second.workspace_id.as_str())
    );
}

#[tokio::test]
async fn a_failure_after_the_restore_says_the_workspace_was_restored() {
    let f = fx();
    let (_task, worker) = reviewed(&f).await;
    archive_workspace(&f, &worker.workspace_id);
    let name = workspace_row(&f, &worker.workspace_id).name;
    f.fake.fail.lock().unwrap().insert("send");
    let err = resume_run_with(&f.host, fix_input(&worker))
        .await
        .unwrap_err();
    assert_eq!(err.code, codes::SEND_FAILED);
    assert!(
        err.message.contains(&format!(
            "workspace `{name}` was restored first and stays active"
        )),
        "{err}"
    );
    assert_eq!(
        workspace_row(&f, &worker.workspace_id).status,
        WorkspaceStatus::Active
    );
    // A failure with no restore before it says nothing of the kind.
    let err = resume_run_with(&f.host, fix_input(&worker))
        .await
        .unwrap_err();
    assert!(!err.message.contains("restored"), "{err}");
}

fn fix_input(worker: &SpawnedRun) -> ResumeRunInput {
    ResumeRunInput {
        run_id: worker.run.id.clone(),
        blocking_findings: findings(),
        note: Some("mind the cookie".into()),
    }
}

fn workspace_row(f: &Fx, id: &str) -> Workspace {
    f.db()
        .list_workspaces()
        .unwrap()
        .into_iter()
        .find(|w| w.id == id)
        .unwrap()
}

// D41. This test used to pin the opposite: a fresh workspace from the base
// branch, whose tree did not contain the code the findings are about.
#[tokio::test]
async fn a_fix_round_after_the_workspace_was_archived_restores_it_on_its_branch() {
    let f = fx();
    let (task, worker) = reviewed(&f).await;
    let branch = workspace_row(&f, &worker.workspace_id).branch_name;
    archive_workspace(&f, &worker.workspace_id);
    let fix = resume_run_with(&f.host, fix_input(&worker)).await.unwrap();
    assert_eq!(fix.workspace_id, worker.workspace_id);
    let row = workspace_row(&f, &worker.workspace_id);
    assert_eq!(row.status, WorkspaceStatus::Active);
    assert_eq!(row.branch_name, branch);
    assert_eq!(
        f.fake.calls().iter().filter(|c| matches!(c, Call::RestoreWorkspace { workspace_id } if *workspace_id == worker.workspace_id)).count(),
        1
    );
    assert_eq!(
        f.fake.count(|c| matches!(c, Call::CreateWorkspace { .. })),
        1,
        "only the first worker's"
    );
    // The worktree was removed and re-created: a fresh session with the
    // resume brief, never the parent's.
    assert_ne!(fix.chat_session_id, worker.chat_session_id);
    let sends = f.sends_to(&fix.chat_session_id);
    assert_eq!(sends.len(), 1);
    let prompt = &sends[0].0;
    assert!(prompt.contains("# Resume brief") && prompt.contains("mind the cookie"));
    assert!(
        prompt.contains(&format!("/tmp/wt/{}", fix.workspace_id)) && prompt.contains(&branch),
        "{prompt}"
    );
    assert_eq!(
        f.task_now(&task.id).workspace_id.as_deref(),
        Some(worker.workspace_id.as_str())
    );
    assert_eq!(f.run(&fix.run.id).status, RunStatus::Running);
}

async fn git(dir: &std::path::Path, args: &[&str]) -> String {
    let out = claudette::process::command("git")
        .args(args)
        .current_dir(dir)
        .output()
        .await
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// A reviewed task whose workspace is archived, in a REAL repository: the
/// worker's branch holds one commit that changes `login.txt`, and `main`
/// does not have it. Restores run the app's own restore under the returned
/// worktree base.
async fn archived_with_a_real_branch(
    f: &Fx,
) -> (FactoryTask, SpawnedRun, String, tempfile::TempDir) {
    let repo = f._dir.path();
    git(repo, &["init", "-b", "main"]).await;
    git(repo, &["config", "user.email", "test@test.com"]).await;
    git(repo, &["config", "user.name", "Test"]).await;
    git(repo, &["config", "commit.gpgsign", "false"]).await;
    std::fs::write(repo.join("login.txt"), "from main\n").unwrap();
    git(repo, &["add", "login.txt"]).await;
    git(repo, &["commit", "-m", "initial"]).await;

    let (task, worker) = reviewed(f).await;
    let branch = workspace_row(f, &worker.workspace_id).branch_name;
    git(repo, &["checkout", "-b", &branch]).await;
    std::fs::write(repo.join("login.txt"), "from the worker\n").unwrap();
    git(repo, &["commit", "-am", "worker change"]).await;
    git(repo, &["checkout", "main"]).await;
    archive_workspace(f, &worker.workspace_id);

    let base = tempfile::tempdir().unwrap();
    *f.fake.worktree_base.lock().unwrap() = Some(base.path().to_path_buf());
    (task, worker, branch, base)
}

#[tokio::test]
async fn a_fix_round_on_an_archived_workspace_has_the_workers_commits_in_its_worktree() {
    let f = fx();
    let (_task, worker, branch, _base) = archived_with_a_real_branch(&f).await;
    let fix = resume_run_with(&f.host, fix_input(&worker)).await.unwrap();
    assert_eq!(fix.workspace_id, worker.workspace_id);
    let row = workspace_row(&f, &fix.workspace_id);
    assert_eq!(row.status, WorkspaceStatus::Active);
    let worktree = PathBuf::from(row.worktree_path.expect("a worktree"));
    assert_eq!(
        std::fs::read_to_string(worktree.join("login.txt")).unwrap(),
        "from the worker\n",
        "the fix worktree holds the worker's commit, not the base branch"
    );
    assert_eq!(git(&worktree, &["branch", "--show-current"]).await, branch);
    let prompt = &f.sends_to(&fix.chat_session_id)[0].0;
    assert!(
        prompt.contains(&*worktree.to_string_lossy()) && prompt.contains(&branch),
        "{prompt}"
    );
}

#[tokio::test]
async fn a_fix_round_whose_branch_was_deleted_is_refused_and_plans_nothing() {
    let f = fx();
    let (task, worker, branch, base) = archived_with_a_real_branch(&f).await;
    git(f._dir.path(), &["branch", "-D", &branch]).await;
    let (runs_before, events_before) = (f.run_count(), f.event_count());
    let err = resume_run_with(&f.host, fix_input(&worker))
        .await
        .unwrap_err();
    assert_eq!(err.code, codes::WORKSPACE_UNRECOVERABLE);
    assert!(
        err.message.contains(&task.id)
            && err
                .message
                .contains(&format!("branch `{branch}` no longer exists"))
            && err.message.contains("earlier work cannot be continued")
            && err
                .message
                .contains("ask the owner to delete its workspace"),
        "{err}"
    );
    assert_eq!(f.run_count(), runs_before, "no run was planned");
    assert_eq!(f.event_count(), events_before);
    assert_eq!(f.leases(), 0);
    // Nothing was started from the base branch, and nothing was released.
    assert_eq!(
        f.fake.count(|c| matches!(c, Call::CreateWorkspace { .. })),
        1
    );
    assert_eq!(
        f.task_now(&task.id).workspace_id.as_deref(),
        Some(worker.workspace_id.as_str())
    );
    let row = workspace_row(&f, &worker.workspace_id);
    assert_eq!(row.status, WorkspaceStatus::Archived);
    assert_eq!(row.worktree_path, None);
    assert_eq!(std::fs::read_dir(base.path()).unwrap().count(), 0);
}

#[tokio::test]
async fn a_restore_that_fails_leaves_the_workspace_archived_and_plans_nothing() {
    let f = fx();
    let (_task, worker, branch, base) = archived_with_a_real_branch(&f).await;
    // Something else is where the worktree goes: git refuses to add it.
    let name = workspace_row(&f, &worker.workspace_id).name;
    let taken = base.path().join("r1").join(&name);
    std::fs::create_dir_all(&taken).unwrap();
    std::fs::write(taken.join("in-the-way"), "x").unwrap();
    let runs_before = f.run_count();
    let err = resume_run_with(&f.host, fix_input(&worker))
        .await
        .unwrap_err();
    assert_eq!(err.code, codes::WORKSPACE_UNRECOVERABLE);
    assert!(
        err.message.contains(&branch)
            && err.message.contains("is not a worktree of this repository")
            && err.message.contains("try again"),
        "{err}"
    );
    assert!(!err.message.contains("cannot be continued"), "{err}");
    assert_eq!(f.run_count(), runs_before);
    assert_eq!(f.leases(), 0);
    let row = workspace_row(&f, &worker.workspace_id);
    assert_eq!(
        (row.status, row.worktree_path),
        (WorkspaceStatus::Archived, None),
        "the claim was rolled back, so a later fix round or the owner can restore it"
    );
}

#[tokio::test]
async fn a_fix_round_whose_workspace_is_gone_is_refused_not_started_from_the_base_branch() {
    let f = fx();
    let (task, worker) = reviewed(&f).await;
    let runs_before = f.run_count();
    // An active row with no worktree: a restore under way elsewhere.
    f.db()
        .update_workspace_status(&worker.workspace_id, &WorkspaceStatus::Active, None)
        .unwrap();
    let err = resume_run_with(&f.host, fix_input(&worker))
        .await
        .unwrap_err();
    assert_eq!(err.code, codes::WORKSPACE_UNRECOVERABLE);
    assert!(err.message.contains("no worktree"), "{err}");
    // The row was deleted, which also clears the task's link.
    f.db().delete_workspace(&worker.workspace_id).unwrap();
    let err = resume_run_with(&f.host, fix_input(&worker))
        .await
        .unwrap_err();
    assert_eq!(err.code, codes::WORKSPACE_UNRECOVERABLE);
    assert!(
        err.message.contains(&task.id)
            && err.message.contains("no longer has a workspace")
            && err
                .message
                .contains("An implement run for the task gets a fresh workspace"),
        "{err}"
    );
    assert_eq!(f.run_count(), runs_before);
    assert_eq!(f.leases(), 0);
    assert_eq!(
        f.fake.count(|c| matches!(
            c,
            Call::CreateWorkspace { .. } | Call::RestoreWorkspace { .. }
        )),
        1,
        "only the first worker's workspace"
    );
}

#[tokio::test]
async fn a_fix_round_the_factory_would_refuse_restores_nothing() {
    let f = fx();
    let (_task, worker) = reviewed(&f).await;
    archive_workspace(&f, &worker.workspace_id);
    let mut factory = fstate::get_factory(&f.db(), &f.factory.id).unwrap();
    factory.max_workers = 0;
    f.db().update_factory(&factory).unwrap();
    let err = resume_run_with(&f.host, fix_input(&worker))
        .await
        .unwrap_err();
    assert_eq!(err.code, "spawn_refused", "{err}");
    assert_eq!(
        f.fake.count(|c| matches!(c, Call::RestoreWorkspace { .. })),
        0
    );
    assert_eq!(
        workspace_row(&f, &worker.workspace_id).status,
        WorkspaceStatus::Archived
    );
}

#[tokio::test]
async fn a_fix_round_adopts_a_worktree_that_survived_the_archive() {
    let f = fx();
    let (_task, worker, branch, base) = archived_with_a_real_branch(&f).await;
    // What a real archive leaves when the worktree had an untracked file:
    // the row archived with no path, the worktree still on disk.
    let name = workspace_row(&f, &worker.workspace_id).name;
    let path = base.path().join("r1").join(&name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    git(
        f._dir.path(),
        &["worktree", "add", &path.to_string_lossy(), &branch],
    )
    .await;
    std::fs::write(path.join("scratch.txt"), "not committed").unwrap();
    f.db()
        .update_workspace_status(
            &worker.workspace_id,
            &WorkspaceStatus::Active,
            Some(&path.to_string_lossy()),
        )
        .unwrap();
    claudette::ops::workspace::archive(
        &mut f.db(),
        &claudette::ops::NoopHooks,
        claudette::ops::workspace::ArchiveParams {
            workspace_id: &worker.workspace_id,
            delete_branch: false,
        },
    )
    .await
    .unwrap();
    assert_eq!(
        workspace_row(&f, &worker.workspace_id).status,
        WorkspaceStatus::Archived
    );
    assert!(path.exists(), "the untracked file kept the worktree");

    let fix = resume_run_with(&f.host, fix_input(&worker)).await.unwrap();
    assert_eq!(fix.workspace_id, worker.workspace_id);
    let row = workspace_row(&f, &fix.workspace_id);
    assert_eq!(row.status, WorkspaceStatus::Active);
    let worktree = PathBuf::from(row.worktree_path.expect("a worktree"));
    assert_eq!(
        worktree.canonicalize().unwrap(),
        path.canonicalize().unwrap()
    );
    assert_eq!(
        std::fs::read_to_string(worktree.join("login.txt")).unwrap(),
        "from the worker\n"
    );
    assert_eq!(
        std::fs::read_to_string(worktree.join("scratch.txt")).unwrap(),
        "not committed"
    );
    let prompt = &f.sends_to(&fix.chat_session_id)[0].0;
    assert!(prompt.contains("# Resume brief"), "{prompt}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_implement_spawn_during_a_restore_does_not_release_the_workspace() {
    let f = fx();
    // A stopped worker: its task is still in flight, where an implement
    // spawn is allowed and would take a fresh workspace for a released one.
    let (task, worker) = f.spawned("t").await;
    stop_run_with(&f.host, &worker.run.id, None).await.unwrap();
    archive_workspace(&f, &worker.workspace_id);
    *f.fake.create_workspace_delay.lock().unwrap() = Duration::from_millis(300);
    let fixing = {
        let (host, input) = (f.host.clone(), fix_input(&worker));
        tokio::spawn(async move { resume_run_with(&host, input).await })
    };
    // The restore is under way: the row is active with no worktree.
    wait_until("the restore to start", || {
        let row = workspace_row(&f, &worker.workspace_id);
        row.status == WorkspaceStatus::Active && row.worktree_path.is_none()
    })
    .await;
    let spawned = spawn_run_with(&f.host, f.spawn_input(&task)).await;
    let fix = fixing.await.unwrap();
    assert_eq!(
        f.fake.count(|c| matches!(c, Call::CreateWorkspace { .. })),
        1,
        "no second workspace from the base branch: {spawned:?}"
    );
    assert_eq!(
        f.task_now(&task.id).workspace_id.as_deref(),
        Some(worker.workspace_id.as_str())
    );
    assert_eq!(
        [spawned.is_ok(), fix.is_ok()]
            .iter()
            .filter(|ok| **ok)
            .count(),
        1,
        "one of the two runs: {spawned:?} {fix:?}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_concurrent_fix_rounds_restore_an_archived_workspace_once() {
    let f = fx();
    let (task, worker) = reviewed(&f).await;
    archive_workspace(&f, &worker.workspace_id);
    *f.fake.create_workspace_delay.lock().unwrap() = Duration::from_millis(150);
    let barrier = Arc::new(tokio::sync::Barrier::new(2));
    let handles: Vec<_> = (0..2)
        .map(|_| {
            let (host, input, barrier) = (f.host.clone(), fix_input(&worker), barrier.clone());
            tokio::spawn(async move {
                barrier.wait().await;
                resume_run_with(&host, input).await
            })
        })
        .collect();
    let mut results = Vec::new();
    for h in handles {
        results.push(h.await.unwrap());
    }
    assert_eq!(
        results.iter().filter(|r| r.is_ok()).count(),
        1,
        "{results:?}"
    );
    // The second waited for the restore and was refused by the task's
    // lease, not told the workspace is lost.
    let err = results.into_iter().find_map(Result::err).unwrap();
    assert_eq!(err.code, "lease_held", "{err}");
    assert_eq!(
        f.fake.count(|c| matches!(c, Call::RestoreWorkspace { .. })),
        1
    );
    let fixes = runs::list_runs_for_task(&f.db(), &task.id)
        .unwrap()
        .into_iter()
        .filter(|r| r.role_kind == RoleKind::Fix)
        .count();
    assert_eq!(fixes, 1);
}

// D41. This test used to pin the opposite: the review was refused and the
// task released, so the next run started from the base branch.
#[tokio::test]
async fn a_review_of_an_archived_workspace_restores_it_and_a_later_fix_round_works() {
    let f = fx();
    let (task, worker) = f.spawned("t").await;
    submit_report_with(
        &f.host,
        &worker.chat_session_id,
        worker_report("done", None),
    )
    .unwrap();
    archive_workspace(&f, &worker.workspace_id);
    let review = spawn_review_with(
        &f.host,
        SpawnReviewInput {
            factory_id: f.factory.id.clone(),
            task_id: task.id.clone(),
            ..Default::default()
        },
    )
    .await
    .unwrap()
    .remove(0);
    assert_eq!(review.workspace_id, worker.workspace_id);
    assert_eq!(
        workspace_row(&f, &worker.workspace_id).status,
        WorkspaceStatus::Active
    );
    assert_eq!(
        f.task_now(&task.id).workspace_id.as_deref(),
        Some(worker.workspace_id.as_str())
    );
    let prompt = &f.sends_to(&review.chat_session_id)[0].0;
    assert!(
        prompt.contains(&format!("/tmp/wt/{}", worker.workspace_id)),
        "{prompt}"
    );
    submit_report_with(&f.host, &review.chat_session_id, changes_requested()).unwrap();
    let fix = resume_run_with(&f.host, fix_input(&worker)).await.unwrap();
    assert_eq!(fix.workspace_id, worker.workspace_id);
    assert_eq!(
        f.fake.count(|c| matches!(c, Call::RestoreWorkspace { .. })),
        1,
        "the review restored it; the fix round found it active"
    );
    assert_eq!(
        f.fake.count(|c| matches!(c, Call::CreateWorkspace { .. })),
        1
    );
}

#[tokio::test]
async fn a_review_whose_branch_was_deleted_is_refused_and_keeps_the_task_attached() {
    let f = fx();
    let (task, worker, branch, _base) = archived_with_a_real_branch(&f).await;
    git(f._dir.path(), &["branch", "-D", &branch]).await;
    let runs_before = f.run_count();
    let err = spawn_review_with(
        &f.host,
        SpawnReviewInput {
            factory_id: f.factory.id.clone(),
            task_id: task.id.clone(),
            ..Default::default()
        },
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, codes::WORKSPACE_UNRECOVERABLE);
    assert!(
        err.message.contains("the review for task") && err.message.contains(&branch),
        "{err}"
    );
    assert_eq!(f.run_count(), runs_before);
    assert_eq!(
        f.task_now(&task.id).workspace_id.as_deref(),
        Some(worker.workspace_id.as_str())
    );
    assert_eq!(
        workspace_row(&f, &worker.workspace_id).status,
        WorkspaceStatus::Archived
    );
}

#[tokio::test]
async fn a_review_that_cannot_start_restores_nothing() {
    let f = fx();
    let (task, worker) = f.spawned("t").await;
    // The worker has not reported: a review waits for it.
    archive_workspace(&f, &worker.workspace_id);
    spawn_review_with(
        &f.host,
        SpawnReviewInput {
            factory_id: f.factory.id.clone(),
            task_id: task.id.clone(),
            ..Default::default()
        },
    )
    .await
    .unwrap_err();
    assert_eq!(
        f.fake.count(|c| matches!(c, Call::RestoreWorkspace { .. })),
        0
    );
    assert_eq!(
        workspace_row(&f, &worker.workspace_id).status,
        WorkspaceStatus::Archived
    );
}

#[tokio::test]
async fn reviews_and_fix_rounds_survive_a_reconcile_before_their_session_is_live() {
    let f = fx();
    let (task, worker) = f.spawned("t").await;
    submit_report_with(
        &f.host,
        &worker.chat_session_id,
        worker_report("done", None),
    )
    .unwrap();
    f.fake.set_idle(&worker.chat_session_id);
    // Let the lead's wake go out first: the hook below reconciles on every
    // send, and a reconcile an hour ahead racing a plan from another task
    // would expire a run it never saw queued (real reconciles use now).
    wait_until("the worker's wake", || f.pending_items() == 0).await;
    f.fake.set_idle(&f.lead_session);
    // Every send from here on first reconciles an hour later.
    *f.fake.on_send.lock().unwrap() = Some(Arc::new(|host: Host| {
        Box::pin(async move {
            let later = chrono::Utc::now() + chrono::Duration::hours(1);
            supervisor::reconcile_now(&host, later).await.unwrap();
        })
    }));
    let review = spawn_review_with(
        &f.host,
        SpawnReviewInput {
            factory_id: f.factory.id.clone(),
            task_id: task.id.clone(),
            ..Default::default()
        },
    )
    .await
    .unwrap()
    .remove(0);
    assert_eq!(f.run(&review.run.id).status, RunStatus::Running);
    *f.fake.on_send.lock().unwrap() = None;
    submit_report_with(&f.host, &review.chat_session_id, changes_requested()).unwrap();
    wait_until("the review's wake", || f.pending_items() == 0).await;
    *f.fake.on_send.lock().unwrap() = Some(Arc::new(|host: Host| {
        Box::pin(async move {
            let later = chrono::Utc::now() + chrono::Duration::hours(1);
            supervisor::reconcile_now(&host, later).await.unwrap();
        })
    }));
    let fix = resume_run_with(
        &f.host,
        ResumeRunInput {
            run_id: worker.run.id.clone(),
            blocking_findings: findings(),
            note: None,
        },
    )
    .await
    .unwrap();
    assert_eq!(f.run(&fix.run.id).status, RunStatus::Running);
}

#[tokio::test]
async fn reconcile_takes_its_capture_time_before_reading_the_live_sessions() {
    let f = fx();
    let captured = chrono::Utc::now();
    // A run that starts after the capture, whose session is not live when
    // the live set is read, must be left alone.
    let (_task, worker) = f.spawned("t").await;
    f.fake.live.lock().unwrap().remove(&worker.chat_session_id);
    supervisor::reconcile_now(&f.host, captured).await.unwrap();
    assert_eq!(f.run(&worker.run.id).status, RunStatus::Running);
    // Captured after it started, the same dead session is reconciled.
    supervisor::reconcile_now(&f.host, chrono::Utc::now())
        .await
        .unwrap();
    assert_eq!(
        f.run(&worker.run.id).error.as_deref(),
        Some(runs::SESSION_GONE)
    );
}

#[tokio::test]
async fn one_failing_overdue_run_does_not_stop_the_others_timing_out() {
    let f = fx();
    let (_a, a) = f.spawned("a").await;
    let (_b, b) = f.spawned("b").await;
    // Open #1 lists the overdue runs; open #2 (the first settle) fails.
    f.fake.fail_db_open_in(2);
    let later = chrono::Utc::now() + chrono::Duration::hours(2);
    supervisor::time_out_overdue(&f.host, later).await.unwrap();
    let timed_out = [&a, &b]
        .iter()
        .filter(|r| f.run(&r.run.id).status == RunStatus::TimedOut)
        .count();
    assert_eq!(timed_out, 1);
}

#[tokio::test]
async fn one_failing_attention_sync_does_not_skip_the_others() {
    let f = fx();
    let (_a, a) = f.spawned("a").await;
    let (_b, b) = f.spawned("b").await;
    for r in [&a, &b] {
        f.fake.set_live(
            &r.chat_session_id,
            SessionLiveness {
                busy: true,
                needs_attention: true,
                background: false,
                steerable: false,
                remote_control: false,
            },
        );
    }
    // Open #1 lists the candidates; open #2 (the first update) fails.
    f.fake.fail_db_open_in(2);
    supervisor::sync_attention(&f.host).await.unwrap();
    let flagged = [&a, &b]
        .iter()
        .filter(|r| f.run(&r.run.id).status == RunStatus::NeedsAttention)
        .count();
    assert_eq!(flagged, 1);
}

#[tokio::test]
async fn a_deleted_lead_session_opens_one_owner_action_and_then_stays_quiet() {
    let f = fx();
    let (_task, worker) = f.spawned("t").await;
    runs::settle_run(&f.db(), &worker.run.id, RunOutcome::TimedOut).unwrap();
    f.db().archive_chat_session(&f.lead_session).unwrap();
    for _ in 0..3 {
        assert_eq!(
            wake::deliver_with(&f.host, &f.factory.id).await.unwrap(),
            Delivery::LeadMissing
        );
    }
    assert!(f.lead_sends().is_empty());
    let actions =
        claudette::factory::journal::list_open_owner_actions(&f.db(), &f.factory.id).unwrap();
    assert_eq!(actions.len(), 1);
    assert_eq!(f.pending_items(), 1, "the item stays pending");
}

#[tokio::test]
async fn finishing_a_turn_reads_the_sessions_attention_and_reports_once() {
    use claudette::agent::{AgentEvent, StreamEvent};
    let f = fx();
    let (_a, asking) = f.spawned("a").await;
    let (_b, done) = f.spawned("b").await;
    let result = AgentEvent::Stream(StreamEvent::Result {
        subtype: "success".into(),
        is_error: None,
        result: None,
        total_cost_usd: None,
        duration_ms: None,
        usage: None,
        model_usage: None,
    });
    // A turn that ended with a question pending flags the run.
    f.fake.set_live(
        &asking.chat_session_id,
        SessionLiveness {
            needs_attention: true,
            ..Default::default()
        },
    );
    let mut observer = TurnObserver::default();
    observer.observe(&result);
    observer.finish_with(&f.host, &asking.chat_session_id).await;
    assert_eq!(f.run(&asking.run.id).status, RunStatus::NeedsAttention);
    // A normal turn end gets the reminder.
    f.fake.set_idle(&done.chat_session_id);
    let mut observer = TurnObserver::default();
    observer.observe(&result);
    observer.observe(&AgentEvent::ProcessExited(Some(0)));
    observer.finish_with(&f.host, &done.chat_session_id).await;
    assert_eq!(f.sends_to(&done.chat_session_id).len(), 2);
}

// ----- re-review follow-ups -----

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_turn_ends_racing_on_one_result_send_one_reminder_and_settle_nothing() {
    let f = fx();
    let (_task, worker) = f.spawned("t").await;
    let session = worker.chat_session_id.clone();
    f.fake.set_idle(&session);
    // A slow send: the second turn end arrives while the reminder is going out.
    *f.fake.send_delay.lock().unwrap() = Duration::from_millis(200);
    tokio::join!(
        on_turn_end_with(&f.host, &session, OK),
        on_turn_end_with(&f.host, &session, OK)
    );
    assert_eq!(
        f.sends_to(&session).len(),
        2,
        "the spawn prompt and one reminder"
    );
    let run = f.run(&worker.run.id);
    assert_eq!((run.status, run.error), (RunStatus::Running, None));
}

#[tokio::test]
async fn a_remote_control_launch_in_a_review_session_is_capped() {
    let f = fx();
    let (task, worker) = f.spawned("t").await;
    submit_report_with(
        &f.host,
        &worker.chat_session_id,
        worker_report("done", None),
    )
    .unwrap();
    let review = spawn_review_with(
        &f.host,
        SpawnReviewInput {
            factory_id: f.factory.id.clone(),
            task_id: task.id.clone(),
            ..Default::default()
        },
    )
    .await
    .unwrap()
    .remove(0);
    for requested in [None, Some("full"), Some("standard")] {
        assert_eq!(
            session_level(&f.path, &review.chat_session_id, requested).unwrap(),
            "review"
        );
    }
    assert_eq!(
        session_level(&f.path, &worker.chat_session_id, None).unwrap(),
        "full"
    );
    assert_eq!(
        session_level(&f.path, "plain", Some("standard")).unwrap(),
        "standard"
    );
}

/// Every consumer of the level in `body` after `let level =` gets the
/// resolved level, and the raw request is not read again.
fn assert_level_flows(body: &str, raw: &str, consumers: &[&str]) {
    let at = body.find("let level =").expect("one let level");
    let decided = &body[at..];
    let decided_end = decided.find(";").unwrap();
    let after = &decided[decided_end..];
    // A rebinding `let level = level.as_str();` is fine; any other read of
    // the raw request after the decision is not.
    assert!(
        !after.contains(raw),
        "the raw level {raw} is read after the decision"
    );
    for consumer in consumers {
        assert!(after.contains(consumer), "missing {consumer}");
    }
}

#[test]
fn every_consumer_in_send_gets_the_capped_level() {
    let send = include_str!("../chat/send.rs");
    let body = between(
        send,
        "pub async fn send_chat_message(",
        "let ws_env_for_persistent",
    );
    assert_level_flows(
        body,
        "permission_level.as_deref()",
        &[
            "tools_for_level(level)",
            "CodexPermissionLevel::from_claudette_level(level)",
            "review_session: level == \"review\"",
        ],
    );
}

/// The Antigravity session's review flag comes from the capped level through
/// the core helper, so a reviewer's permission requests reach the review gate
/// (T27). Forcing the flag to a constant breaks this.
#[test]
fn antigravity_review_flag_comes_from_the_capped_level() {
    let send = include_str!("../chat/send.rs");
    let body = between(send, "AntigravityAcpOptions {", "probe_mode: false,");
    let compact: String = body.split_whitespace().collect();
    assert!(
        compact.contains(
            "review_session:claudette::agent::review_gate::is_review_session(codex_permission_level_for_persistent"
        ),
        "the Antigravity review flag is not derived from the level"
    );
    // Bug #5: Generic ACP reviewers must also derive review_session from the capped level.
    let acp_body = between(send, "AcpSessionOptions {", "probe_mode: false,");
    let acp_compact: String = acp_body.split_whitespace().collect();
    assert!(
        acp_compact.contains(
            "review_session:claudette::agent::review_gate::is_review_session(codex_permission_level_for_persistent"
        ),
        "the generic ACP review flag is not derived from the level"
    );
}

#[tokio::test]
async fn on_attention_cleared_immediately_returns_run_to_running() {
    use crate::commands::factory::subagent_prompts::SessionPendingPrompt;

    let f = fx();
    let (_task, worker) = f.spawned("t").await;
    f.fake.pending_prompts.lock().unwrap().insert(
        worker.chat_session_id.clone(),
        vec![SessionPendingPrompt {
            request_id: "req-1".into(),
            tool_name: "AskUserQuestion".into(),
            input: serde_json::json!({ "questions": [{ "question": "Which parser?" }] }),
        }],
    );
    let prompt = orch::AttentionPrompt {
        request_id: "req-1".into(),
        kind: "question".into(),
        tool_name: "AskUserQuestion".into(),
        summary: "Which parser?".into(),
    };
    on_attention_prompt_with(&f.host, &worker.chat_session_id, &prompt).await;
    assert_eq!(f.run(&worker.run.id).status, RunStatus::NeedsAttention);

    on_attention_cleared_with(&f.host, &worker.chat_session_id).await;
    assert_eq!(f.run(&worker.run.id).status, RunStatus::Running);
}

#[tokio::test]
async fn on_attention_prompt_ignores_already_resolved_prompt() {
    use crate::commands::factory::subagent_prompts::SessionPendingPrompt;

    let f = fx();
    let (_task, worker) = f.spawned("t").await;
    // Seed an unrelated pending id so we also prove matching is by request_id.
    f.fake.pending_prompts.lock().unwrap().insert(
        worker.chat_session_id.clone(),
        vec![SessionPendingPrompt {
            request_id: "req-other".into(),
            tool_name: "AskUserQuestion".into(),
            input: serde_json::json!({ "questions": [{ "question": "Other?" }] }),
        }],
    );
    let stale_prompt = orch::AttentionPrompt {
        request_id: "req-already-answered".into(),
        kind: "question".into(),
        tool_name: "AskUserQuestion".into(),
        summary: "Stale question".into(),
    };
    on_attention_prompt_with(&f.host, &worker.chat_session_id, &stale_prompt).await;
    assert_eq!(
        f.run(&worker.run.id).status,
        RunStatus::Running,
        "stale prompt must not flip Running back to NeedsAttention"
    );
    assert_eq!(f.pending_items(), 0, "stale prompt must not enqueue a wake");
    settle_wakes().await;
    assert!(f.lead_sends().is_empty());
}

#[test]
fn attention_clear_hooks_wire_drain_and_subagent_resolution() {
    let send = include_str!("../chat/send.rs");
    let drain_block = between(
        send,
        "let to_deny_new_turn = super::interaction::drain_parent_permissions(session);",
        "let session = agents.get_mut(&chat_session_id)",
    );
    assert!(
        drain_block.contains("crate::commands::factory::orchestrator::on_attention_cleared("),
        "drain_parent_permissions must notify factory when attention clears"
    );

    let subagents = include_str!("../chat/subagents.rs");
    let resolved_block = between(
        subagents,
        "AgentEvent::SubagentControlResolved { tool_use_id } => {",
        "AgentEvent::SubagentControl(request) => {",
    );
    assert!(
        resolved_block.contains("crate::commands::factory::orchestrator::on_attention_cleared("),
        "SubagentControlResolved must notify factory when attention clears"
    );
}

#[test]
fn remote_control_launches_resolve_their_level_through_the_ceiling() {
    let rc = include_str!("../chat/remote_control.rs");
    let body = between(
        rc,
        "async fn ensure_persistent_session_for_remote_control(",
        "\n}\n",
    );
    let decided = between(body, "let level =", ";");
    assert!(
        decided.contains("crate::commands::factory::orchestrator::session_level(")
            && decided.contains("&chat_session_id")
            && decided.contains("launch_options.permission_level.as_deref()"),
        "{decided}"
    );
    let rest = &body[body.find("let level = level.as_str();").expect("rebinding")..];
    assert!(!rest.contains("launch_options.permission_level"));
    for consumer in [
        "tools_for_level(level)",
        "review_session: level == \"review\"",
    ] {
        assert!(rest.contains(consumer), "missing {consumer}");
    }
}

// ----- review groups (T11) -----

/// Give the review role these agents (backend ids), a merge agent and
/// fallbacks, at `permission`.
fn set_reviewers(
    f: &Fx,
    agents: &[&str],
    merge: Option<&str>,
    fallback: &[&str],
    permission: &str,
) {
    let agent = |b: &str| claudette::model::RecipeAgent {
        backend_id: Some(b.into()),
        model: Some(format!("{b}-model")),
        effort: None,
        ..Default::default()
    };
    let mut factory = fstate::get_factory(&f.db(), &f.factory.id).unwrap();
    for role in &mut factory.recipe.roles {
        if role.kind == RoleKind::Review {
            role.agents = agents.iter().map(|b| agent(b)).collect();
            role.merge = merge.map(|b| claudette::model::RecipeMerge {
                agent: agent(b),
                prompt: Default::default(),
            });
            role.fallback = fallback.iter().map(|b| agent(b)).collect();
            role.permission = permission.into();
        }
    }
    f.db().update_factory(&factory).unwrap();
}

fn reviewer_report(verdict: &str, summary: &str) -> serde_json::Value {
    let blocking = if verdict == "approve" {
        serde_json::json!([])
    } else {
        serde_json::json!([{"path": "src/login.rs", "line": 3, "scenario": "s", "fix": "f"}])
    };
    serde_json::json!({
        "verdict": verdict, "blocking": blocking, "nits": [], "risksChecked": [], "summary": summary,
    })
}

/// A task whose worker reported, ready for review; the lead is idle and
/// any wake from the worker's settle is already delivered.
async fn ready_for_review(f: &Fx) -> (FactoryTask, SpawnedRun) {
    let (task, worker) = f.spawned("Add login").await;
    submit_report_with(
        &f.host,
        &worker.chat_session_id,
        worker_report("done", None),
    )
    .unwrap();
    wait_until("the worker's wake", || f.lead_sends().len() == 1).await;
    // The cursor is written after the send returned, so the fake has marked
    // the lead busy by then; its turn then ends.
    wait_until("the cursor", || f.pending_items() == 0).await;
    f.fake.set_idle(&f.lead_session);
    (task, worker)
}

async fn review(f: &Fx, task: &FactoryTask) -> OrchResult<Vec<SpawnedRun>> {
    spawn_review_with(
        &f.host,
        SpawnReviewInput {
            factory_id: f.factory.id.clone(),
            task_id: task.id.clone(),
            ..Default::default()
        },
    )
    .await
}

fn runs_of(f: &Fx, kind: RoleKind) -> Vec<FactoryRun> {
    runs::list_runs(&f.db(), &f.factory.id)
        .unwrap()
        .into_iter()
        .filter(|r| r.role_kind == kind)
        .collect()
}

#[tokio::test]
async fn two_reviewers_fan_out_then_one_merge_run_and_one_wake() {
    let f = fx();
    set_reviewers(&f, &["codex", "antigravity"], Some("claude"), &[], "full");
    let (task, _worker) = ready_for_review(&f).await;
    let reviews = review(&f, &task).await.unwrap();
    assert_eq!(reviews.len(), 2);
    assert_ne!(reviews[0].chat_session_id, reviews[1].chat_session_id);
    for (r, backend) in reviews.iter().zip(["codex", "antigravity"]) {
        let (_, spec) = f.sends_to(&r.chat_session_id).remove(0);
        assert_eq!(
            spec.permission, "review",
            "D30: a `full` recipe still reviews at review"
        );
        assert_eq!(spec.backend_id.as_deref(), Some(backend));
    }
    assert_eq!(
        f.fake.count(|c| matches!(c, Call::CreateSession { name, .. } if name == "Review · Codex (codex-model)" || name == "Review · Antigravity (antigravity-model)")),
        2
    );
    let groups = claudette::factory::review_merge::groups(&f.db(), &f.factory.id).unwrap();
    assert_eq!(groups.len(), 1);
    assert_eq!(groups[0].members.len(), 2);

    submit_report_with(
        &f.host,
        &reviews[0].chat_session_id,
        reviewer_report("approve", "A ok"),
    )
    .unwrap();
    settle_wakes().await;
    assert!(
        runs_of(&f, RoleKind::MergeReview).is_empty(),
        "waits for every member"
    );
    submit_report_with(
        &f.host,
        &reviews[1].chat_session_id,
        reviewer_report("changes_requested", "B found one"),
    )
    .unwrap();
    wait_until("the merge run", || {
        runs_of(&f, RoleKind::MergeReview).len() == 1
    })
    .await;
    let merge = runs_of(&f, RoleKind::MergeReview).remove(0);
    wait_until("the merge session", || {
        f.run(&merge.id).status == RunStatus::Running
    })
    .await;
    let merge = f.run(&merge.id);
    assert_eq!(merge.permission.as_deref(), Some("review"));
    assert_eq!(merge.backend_id.as_deref(), Some("claude"));
    let session = merge.chat_session_id.clone().unwrap();
    wait_until("the merge prompt", || !f.sends_to(&session).is_empty()).await;
    let (prompt, spec) = f.sends_to(&session).remove(0);
    assert_eq!(spec.permission, "review");
    // D36: reviewers are named by backend/model, so "Raised by:" names a model.
    assert!(
        prompt.contains("<reviewer_report label=\"codex/codex-model\">\n")
            && prompt.contains("<reviewer_report label=\"antigravity/antigravity-model\">\n"),
        "{prompt}"
    );
    assert!(!prompt.contains("label=\"reviewer-1\""));
    assert!(prompt.contains("A ok") && prompt.contains("B found one"));
    // The one finding is stamped with its id, and the panel is listed.
    let id = "antigravity/antigravity-model-1";
    assert!(prompt.contains(&format!(r#""id":"{id}""#)), "{prompt}");
    // It is the id the merging note recorded for the accounting check.
    let recorded =
        claudette::factory::review_merge::accounting::stamped_sources(&f.db(), &merge).unwrap();
    let recorded: Vec<String> = recorded.unwrap().into_iter().map(|s| s.id).collect();
    assert_eq!(recorded, [id]);
    assert!(
        prompt.contains("<review_panel>\n2 of 2 reviewers reported.")
            && prompt.contains("- `codex/codex-model`: reported, clean")
            && prompt.contains(&format!(
                "- `antigravity/antigravity-model`: reported 1 finding: `{id}`"
            )),
        "{prompt}"
    );
    // Neither reviewer's prompt (their transcript's first message) is in it.
    assert!(!prompt.contains(&f.sends_to(&reviews[0].chat_session_id)[0].0));
    // The members' settles did not wake the lead.
    settle_wakes().await;
    assert_eq!(f.lead_sends().len(), 1, "only the worker's wake so far");

    // A merge that loses the finding is refused and the run stays open.
    let lossy = submit_report_with(&f.host, &session, reviewer_report("approve", "merged"));
    assert!(
        lossy
            .unwrap_err()
            .to_string()
            .contains(&format!("Missing: {id}.")),
        "the lost finding is named"
    );
    assert_eq!(f.run(&merge.id).status, RunStatus::Running);
    let mut merged = reviewer_report("changes_requested", "merged");
    merged["blocking"][0]["sources"] = serde_json::json!([id]);
    submit_report_with(&f.host, &session, merged).unwrap();
    assert_eq!(
        f.run(&merge.id).report.unwrap()["blocking"][0]["raisedBy"],
        serde_json::json!(["antigravity/antigravity-model"])
    );
    wait_until("the group's wake", || f.lead_sends().len() == 2).await;
    let line = f.lead_sends().pop().unwrap();
    assert!(line.contains(&format!("run {}", merge.id)), "{line}");
    assert!(
        line.contains("merged review of 2 reviewers") && line.contains("1 blocking"),
        "{line}"
    );
    assert!(!line.contains(&reviews[0].run.id), "{line}");
    settle_wakes().await;
    assert_eq!(runs_of(&f, RoleKind::MergeReview).len(), 1);
}

#[tokio::test]
async fn one_valid_report_resolves_the_group_without_a_merge() {
    let f = fx();
    set_reviewers(&f, &["codex", "antigravity"], Some("claude"), &[], "review");
    let (task, _worker) = ready_for_review(&f).await;
    let reviews = review(&f, &task).await.unwrap();
    stop_run_with(&f.host, &reviews[1].run.id, Some("quota".into()))
        .await
        .unwrap();
    submit_report_with(
        &f.host,
        &reviews[0].chat_session_id,
        reviewer_report("approve", "fine"),
    )
    .unwrap();
    wait_until("the group's wake", || f.lead_sends().len() == 2).await;
    settle_wakes().await;
    assert!(runs_of(&f, RoleKind::MergeReview).is_empty());
    let line = f.lead_sends().pop().unwrap();
    assert!(line.contains("1 of 2 reviewers reported"), "{line}");
    assert!(
        line.contains(&reviews[1].run.id) && line.contains(&format!("run {}", reviews[0].run.id)),
        "{line}"
    );
    assert_eq!(f.lead_sends().len(), 2, "one message for the group");
}

#[tokio::test]
async fn no_valid_report_fails_the_group_once() {
    let f = fx();
    set_reviewers(&f, &["codex", "antigravity"], None, &[], "review");
    let (task, _worker) = ready_for_review(&f).await;
    let reviews = review(&f, &task).await.unwrap();
    for r in &reviews {
        stop_run_with(&f.host, &r.run.id, None).await.unwrap();
    }
    wait_until("the group's wake", || f.lead_sends().len() == 2).await;
    settle_wakes().await;
    assert_eq!(f.lead_sends().len(), 2);
    assert!(f.lead_sends()[1].contains("review produced no result: none of 2 reviewers reported"));
    assert!(runs_of(&f, RoleKind::MergeReview).is_empty());
}

#[tokio::test]
async fn an_unusable_backend_falls_back_or_fails_its_member_only() {
    let f = fx();
    f.fake.unavailable.lock().unwrap().insert("codex".into());
    set_reviewers(
        &f,
        &["codex", "antigravity"],
        Some("claude"),
        &["claude"],
        "full",
    );
    let (task, _worker) = ready_for_review(&f).await;
    let reviews = review(&f, &task).await.unwrap();
    assert_eq!(reviews.len(), 2);
    let first = f.run(&reviews[0].run.id);
    assert_eq!(first.backend_id.as_deref(), Some("claude"), "the fallback");
    // D30 holds for a fallback too: the recipe says `full`.
    assert_eq!(
        f.sends_to(&reviews[0].chat_session_id)[0].1.permission,
        "review"
    );
    let notes = f.db().list_factory_events(&f.factory.id).unwrap();
    let fallback = notes
        .iter()
        .find(|e| {
            e.run_id.as_deref() == Some(first.id.as_str())
                && e.data
                    .as_ref()
                    .and_then(|d| d.get("event"))
                    .and_then(|v| v.as_str())
                    == Some("fallback_used")
        })
        .expect("fallback_used recorded");
    assert_eq!(
        fallback.data.as_ref().unwrap()["from"]["backend_id"],
        "codex"
    );

    // No fallback: that member fails with a code the lead can act on; the
    // other runs.
    let f = fx();
    f.fake.unavailable.lock().unwrap().insert("codex".into());
    set_reviewers(&f, &["codex", "antigravity"], Some("claude"), &[], "review");
    let (task, _worker) = ready_for_review(&f).await;
    let reviews = review(&f, &task).await.unwrap();
    assert_eq!(reviews.len(), 1, "only the usable reviewer started");
    let failed = runs_of(&f, RoleKind::Review)
        .into_iter()
        .find(|r| r.status == RunStatus::Failed)
        .unwrap();
    assert!(
        failed
            .error
            .as_deref()
            .unwrap()
            .contains(codes::BACKEND_UNAVAILABLE),
        "{:?}",
        failed.error
    );
}

#[tokio::test]
async fn a_restart_between_the_last_settle_and_the_merge_starts_it_exactly_once() {
    let f = fx();
    set_reviewers(&f, &["codex", "antigravity"], Some("claude"), &[], "review");
    let (task, _worker) = ready_for_review(&f).await;
    let reviews = review(&f, &task).await.unwrap();
    // Both settle straight in the database: the app dies before any wake.
    for (r, v) in reviews.iter().zip(["approve", "changes_requested"]) {
        runs::settle_run(
            &f.db(),
            &r.run.id,
            RunOutcome::Completed {
                report: Some(reviewer_report(v, v)),
            },
        )
        .unwrap();
    }
    assert!(runs_of(&f, RoleKind::MergeReview).is_empty());
    let restarted = FakeHost::new(&f.path);
    restarted.set_idle(&f.lead_session);
    let host = restarted.host();
    supervisor::startup(&host, chrono::Utc::now()).await;
    assert_eq!(
        runs_of(&f, RoleKind::MergeReview).len(),
        1,
        "started at launch"
    );
    // Later passes, even two at once, start nothing more.
    tokio::join!(
        supervisor::tick(&host, chrono::Utc::now()),
        supervisor::tick(&host, chrono::Utc::now())
    );
    let merges = runs_of(&f, RoleKind::MergeReview);
    assert_eq!(merges.len(), 1);
    assert_eq!(f.run(&merges[0].id).status, RunStatus::Running);
}

#[tokio::test]
async fn a_reviewer_that_times_out_counts_as_failed_so_the_group_resolves() {
    let f = fx();
    set_reviewers(&f, &["codex", "antigravity"], Some("claude"), &[], "review");
    let (task, _worker) = ready_for_review(&f).await;
    let reviews = review(&f, &task).await.unwrap();
    submit_report_with(
        &f.host,
        &reviews[0].chat_session_id,
        reviewer_report("approve", "ok"),
    )
    .unwrap();
    // The other never reports: its deadline passes.
    supervisor::tick(&f.host, chrono::Utc::now() + chrono::Duration::hours(2)).await;
    assert_eq!(f.run(&reviews[1].run.id).status, RunStatus::TimedOut);
    wait_until("the group's wake", || {
        f.lead_sends()
            .last()
            .is_some_and(|l| l.contains("1 of 2 reviewers reported"))
    })
    .await;
}

#[tokio::test]
async fn a_merge_run_that_fails_to_start_tells_the_lead() {
    let f = fx();
    set_reviewers(&f, &["codex", "antigravity"], Some("claude"), &[], "review");
    let (task, _worker) = ready_for_review(&f).await;
    let reviews = review(&f, &task).await.unwrap();
    f.fake.fail.lock().unwrap().insert("create_session");
    for (r, v) in reviews.iter().zip(["approve", "approve"]) {
        submit_report_with(&f.host, &r.chat_session_id, reviewer_report(v, v)).unwrap();
    }
    wait_until("the merge run", || {
        runs_of(&f, RoleKind::MergeReview)
            .first()
            .is_some_and(|m| m.status == RunStatus::Failed)
    })
    .await;
    wait_until("the lead hears", || {
        f.lead_sends().last().is_some_and(|l| {
            l.contains("did not complete; read the reviewers' reports") && l.contains("failed")
        })
    })
    .await;
    // With the merge failed, the members speak for the group again.
    let summary = claudette::factory::status::factory_status(&f.db(), &f.factory.id)
        .unwrap()
        .stages
        .into_iter()
        .flat_map(|c| c.tasks.into_iter())
        .find(|t| t.id == task.id)
        .unwrap();
    assert_eq!(
        summary.latest_review_verdict,
        Some(claudette::model::ReviewVerdict::Approve)
    );
}

#[tokio::test]
async fn a_single_agent_review_makes_no_group() {
    let f = fx();
    let (task, _worker) = ready_for_review(&f).await;
    let reviews = review(&f, &task).await.unwrap();
    assert_eq!(reviews.len(), 1);
    assert!(
        claudette::factory::review_merge::groups(&f.db(), &f.factory.id)
            .unwrap()
            .is_empty()
    );
    submit_report_with(
        &f.host,
        &reviews[0].chat_session_id,
        reviewer_report("approve", "ok"),
    )
    .unwrap();
    wait_until("the reviewer's own wake", || f.lead_sends().len() == 2).await;
    assert!(f.lead_sends()[1].contains(&format!("run {}", reviews[0].run.id)));
    settle_wakes().await;
    assert!(runs_of(&f, RoleKind::MergeReview).is_empty());
}

#[tokio::test]
async fn each_reviewer_session_is_named_for_and_set_to_its_own_agent() {
    let f = fx();
    let mut factory = fstate::get_factory(&f.db(), &f.factory.id).unwrap();
    for role in &mut factory.recipe.roles {
        if role.kind == RoleKind::Review {
            let on = |b: &str| claudette::model::RecipeAgent {
                backend_id: Some(b.into()),
                ..Default::default()
            };
            role.agents = vec![on("codex"), on("antigravity"), on("anthropic")];
        }
    }
    f.db().update_factory(&factory).unwrap();
    let (task, _worker) = ready_for_review(&f).await;
    let reviews = review(&f, &task).await.unwrap();
    assert_eq!(reviews.len(), 3);
    let db = f.db();
    for (r, (backend, name)) in reviews.iter().zip([
        ("codex", "Review · Codex"),
        ("antigravity", "Review · Antigravity"),
        ("anthropic", "Review · Claude"),
    ]) {
        let session = db.get_chat_session(&r.chat_session_id).unwrap().unwrap();
        assert_eq!(session.name, name, "no doubled `Review · Review`");
        // A null model is the backend's default, never the app's.
        assert_eq!(
            claudette::factory::session_identity::read_selection(&db, &r.chat_session_id).unwrap(),
            Some((backend.to_string(), format!("{backend}-default"))),
            "the selection the chat UI reads is the run's backend"
        );
        assert_eq!(f.run(&r.run.id).backend_id.as_deref(), Some(backend));
    }
}

#[tokio::test]
async fn a_reviewer_session_with_an_explicit_model_is_set_to_that_model() {
    let f = fx();
    set_reviewers(&f, &["codex"], None, &[], "review");
    let (task, _worker) = ready_for_review(&f).await;
    let reviews = review(&f, &task).await.unwrap();
    let db = f.db();
    let session = db
        .get_chat_session(&reviews[0].chat_session_id)
        .unwrap()
        .unwrap();
    assert_eq!(session.name, "Review · Codex (codex-model)");
    assert_eq!(
        claudette::factory::session_identity::read_selection(&db, &reviews[0].chat_session_id)
            .unwrap(),
        Some(("codex".into(), "codex-model".into()))
    );
}

#[tokio::test]
async fn a_reviewer_that_fails_to_spawn_does_not_stop_the_others() {
    let f = fx();
    set_reviewers(&f, &["codex", "antigravity"], Some("claude"), &[], "review");
    *f.fake.fail_session_named.lock().unwrap() = Some("(codex-model)".into());
    let (task, _worker) = ready_for_review(&f).await;
    let reviews = review(&f, &task).await.unwrap();
    assert_eq!(reviews.len(), 1);
    assert_eq!(
        f.run(&reviews[0].run.id).backend_id.as_deref(),
        Some("antigravity")
    );
    let failed = runs_of(&f, RoleKind::Review)
        .into_iter()
        .find(|r| r.status == RunStatus::Failed)
        .unwrap();
    assert!(
        failed
            .error
            .as_deref()
            .unwrap()
            .contains(codes::SESSION_CREATE_FAILED)
    );
    // The group still resolves, on the one report.
    submit_report_with(
        &f.host,
        &reviews[0].chat_session_id,
        reviewer_report("approve", "ok"),
    )
    .unwrap();
    wait_until("the group's wake", || {
        f.lead_sends()
            .last()
            .is_some_and(|l| l.contains("1 of 2 reviewers reported"))
    })
    .await;
}

#[tokio::test]
async fn the_tick_resolves_a_group_no_wake_will_retrigger() {
    let f = fx();
    set_reviewers(&f, &["codex", "antigravity"], Some("claude"), &[], "review");
    let (task, _worker) = ready_for_review(&f).await;
    let reviews = review(&f, &task).await.unwrap();
    for r in &reviews {
        runs::settle_run(
            &f.db(),
            &r.run.id,
            RunOutcome::Completed {
                report: Some(reviewer_report("approve", "ok")),
            },
        )
        .unwrap();
    }
    // The wake already went past these settles (its batch had no lines).
    assert_eq!(
        wake::deliver_with(&f.host, &f.factory.id).await.unwrap(),
        Delivery::Nothing
    );
    assert!(runs_of(&f, RoleKind::MergeReview).is_empty());
    supervisor::tick(&f.host, chrono::Utc::now()).await;
    assert_eq!(runs_of(&f, RoleKind::MergeReview).len(), 1);
}

// ----- T11 fix round -----

async fn review_ready(
    f: &Fx,
    agents: &[&str],
    merge: Option<&str>,
    fallback: &[&str],
) -> FactoryTask {
    set_reviewers(f, agents, merge, fallback, "full");
    ready_for_review(f).await.0
}

#[tokio::test]
async fn the_group_is_sealed_at_full_size_before_any_member_spawns() {
    let f = fx();
    let task = review_ready(&f, &["codex", "antigravity"], Some("claude"), &[]).await;
    // Check the seal when the first member session is created.
    let seen = Arc::new(std::sync::Mutex::new(None));
    let (record, factory_id) = (seen.clone(), f.factory.id.clone());
    *f.fake.on_send.lock().unwrap() = Some(Arc::new(move |host: Host| {
        let (record, factory_id) = (record.clone(), factory_id.clone());
        Box::pin(async move {
            let db = Database::open(host.db_path()).unwrap();
            let groups = claudette::factory::review_merge::groups(&db, &factory_id).unwrap();
            let sealed = groups.first().map_or(0, |g| g.members.len());
            record.lock().unwrap().get_or_insert(sealed);
        })
    }));
    review(&f, &task).await.unwrap();
    assert_eq!(
        *seen.lock().unwrap(),
        Some(2),
        "sealed with both members before the first send"
    );
}

/// D35 for a single-agent review role: a second round while the first
/// reviewer's run is unsettled is refused; once it settles, allowed.
#[tokio::test]
async fn a_second_single_agent_review_while_one_runs_is_refused() {
    let f = fx();
    let (task, _worker) = ready_for_review(&f).await;
    let first = review(&f, &task).await.unwrap();
    assert_eq!(first.len(), 1, "the default recipe reviews with one agent");
    assert_eq!(
        review(&f, &task).await.unwrap_err().code,
        codes::REVIEW_IN_PROGRESS
    );
    assert_eq!(runs_of(&f, RoleKind::Review).len(), 1, "nothing planned");
    submit_report_with(&f.host, &first[0].chat_session_id, changes_requested()).unwrap();
    // A fix round would follow; a new review after the first settled is not
    // refused for being in progress.
    let again = review(&f, &task).await;
    assert!(
        again
            .as_ref()
            .err()
            .is_none_or(|e| e.code != codes::REVIEW_IN_PROGRESS),
        "{again:?}"
    );
}

/// Two single-agent rounds racing past the first check plan one run.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn racing_single_agent_reviews_start_one_round() {
    let f = fx();
    let (task, _worker) = ready_for_review(&f).await;
    let barrier = Arc::new(tokio::sync::Barrier::new(2));
    let handles: Vec<_> = (0..2)
        .map(|_| {
            let (host, barrier) = (f.host.clone(), barrier.clone());
            let input = SpawnReviewInput {
                factory_id: f.factory.id.clone(),
                task_id: task.id.clone(),
                ..Default::default()
            };
            tokio::spawn(async move {
                barrier.wait().await;
                spawn_review_with(&host, input).await
            })
        })
        .collect();
    let mut ok = 0;
    for h in handles {
        match h.await.unwrap() {
            Ok(_) => ok += 1,
            Err(e) => assert_eq!(e.code, codes::REVIEW_IN_PROGRESS),
        }
    }
    assert_eq!(ok, 1);
    assert_eq!(runs_of(&f, RoleKind::Review).len(), 1);
}

#[tokio::test]
async fn a_second_review_while_one_is_open_is_refused() {
    let f = fx();
    let task = review_ready(&f, &["codex", "antigravity"], Some("claude"), &[]).await;
    let reviews = review(&f, &task).await.unwrap();
    assert_eq!(
        review(&f, &task).await.unwrap_err().code,
        codes::REVIEW_IN_PROGRESS
    );
    // Still open while the merge runs.
    for r in &reviews {
        submit_report_with(
            &f.host,
            &r.chat_session_id,
            reviewer_report("approve", "ok"),
        )
        .unwrap();
    }
    wait_until("the merge run", || {
        runs_of(&f, RoleKind::MergeReview).len() == 1
    })
    .await;
    assert_eq!(
        review(&f, &task).await.unwrap_err().code,
        codes::REVIEW_IN_PROGRESS
    );
    let merge = runs_of(&f, RoleKind::MergeReview).remove(0);
    wait_until("the merge started", || {
        f.run(&merge.id).status == RunStatus::Running
    })
    .await;
    submit_report_with(
        &f.host,
        f.run(&merge.id).chat_session_id.as_deref().unwrap(),
        reviewer_report("approve", "merged"),
    )
    .unwrap();
    // Resolved and merged: a new round may start.
    assert_eq!(review(&f, &task).await.unwrap().len(), 2);
}

#[tokio::test]
async fn a_transient_backend_error_fails_the_member_and_never_switches_model() {
    let f = fx();
    f.fake.backend_errors.lock().unwrap().insert("codex".into());
    let task = review_ready(&f, &["codex", "antigravity"], Some("claude"), &["claude"]).await;
    let reviews = review(&f, &task).await.unwrap();
    assert_eq!(reviews.len(), 1);
    assert_eq!(
        f.run(&reviews[0].run.id).backend_id.as_deref(),
        Some("antigravity")
    );
    let failed = runs_of(&f, RoleKind::Review)
        .into_iter()
        .find(|r| r.status == RunStatus::Failed)
        .unwrap();
    assert_eq!(failed.backend_id.as_deref(), Some("codex"), "not switched");
    assert!(
        failed.error.as_deref().unwrap().contains("timed out"),
        "{:?}",
        failed.error
    );
}

#[tokio::test]
async fn two_members_never_fall_back_to_the_same_model() {
    let f = fx();
    for b in ["codex", "antigravity"] {
        f.fake.unavailable.lock().unwrap().insert(b.into());
    }
    let task = review_ready(&f, &["codex", "antigravity"], Some("claude"), &["claude"]).await;
    let reviews = review(&f, &task).await.unwrap();
    assert_eq!(reviews.len(), 1);
    assert_eq!(
        f.run(&reviews[0].run.id).backend_id.as_deref(),
        Some("claude")
    );
    assert_eq!(
        runs_of(&f, RoleKind::Review).len(),
        1,
        "the other was skipped, not run"
    );
    // The group keeps its size; the skipped member counts as failed.
    submit_report_with(
        &f.host,
        &reviews[0].chat_session_id,
        reviewer_report("approve", "ok"),
    )
    .unwrap();
    wait_until("the group's wake", || {
        f.lead_sends()
            .last()
            .is_some_and(|l| l.contains("1 of 2 reviewers reported"))
    })
    .await;
    let line = f.lead_sends().pop().unwrap();
    assert!(
        line.contains("(fallback for codex/codex-model)") && line.contains("antigravity/antigravity-model skipped: fallback already used by claude/claude-model"),
        "{line}"
    );
}

#[tokio::test]
async fn a_failed_send_retries_once_on_the_fallback_in_a_fresh_session() {
    let f = fx();
    f.fake.send_fails_for.lock().unwrap().insert("codex".into());
    let task = review_ready(&f, &["codex", "antigravity"], Some("claude"), &["claude"]).await;
    let reviews = review(&f, &task).await.unwrap();
    assert_eq!(reviews.len(), 2);
    let retried = f.run(&reviews[0].run.id);
    assert_eq!(retried.backend_id.as_deref(), Some("claude"));
    assert_eq!(
        retried.chat_session_id.as_deref(),
        Some(reviews[0].chat_session_id.as_str())
    );
    let sends = f.sends_to(&reviews[0].chat_session_id);
    assert_eq!(sends.len(), 1);
    assert_eq!(sends[0].1.permission, "review");
    assert_eq!(sends[0].1.backend_id.as_deref(), Some("claude"));
    let fallback = f
        .db()
        .list_factory_events(&f.factory.id)
        .unwrap()
        .into_iter()
        .any(|e| {
            e.run_id.as_deref() == Some(retried.id.as_str())
                && e.data
                    .as_ref()
                    .and_then(|d| d.get("event"))
                    .and_then(|v| v.as_str())
                    == Some("fallback_used")
        });
    assert!(fallback);

    // The first tab, sent the review prompt before its send failed, is
    // archived and stays capped at `review` for any later sender (D31).
    let abandoned = f
        .fake
        .calls()
        .into_iter()
        .find_map(|c| match c {
            Call::Archive { session } => Some(session),
            _ => None,
        })
        .expect("the abandoned tab is archived");
    assert_ne!(abandoned, reviews[0].chat_session_id);
    let info = factory_session(&f.db(), &abandoned).unwrap();
    assert!(info.reviewer);
    assert_eq!(effective_level(&info, Some("full")), "review");
    assert_eq!(effective_level(&info, None), "review");

    // Both members' sends fail and there is one fallback: only one member
    // takes it; the other fails (no two reviewers on one model).
    let f = fx();
    for b in ["codex", "antigravity"] {
        f.fake.send_fails_for.lock().unwrap().insert(b.into());
    }
    let task = review_ready(&f, &["codex", "antigravity"], Some("claude"), &["claude"]).await;
    let reviews = review(&f, &task).await.unwrap();
    assert_eq!(reviews.len(), 1);
    let on_claude = runs_of(&f, RoleKind::Review)
        .into_iter()
        .filter(|r| r.backend_id.as_deref() == Some("claude"))
        .count();
    assert_eq!(on_claude, 1);
    assert!(
        runs_of(&f, RoleKind::Review)
            .iter()
            .any(|r| r.status == RunStatus::Failed)
    );

    // With no fallback the member settles failed.
    let f = fx();
    f.fake.send_fails_for.lock().unwrap().insert("codex".into());
    let task = review_ready(&f, &["codex", "antigravity"], Some("claude"), &[]).await;
    assert_eq!(review(&f, &task).await.unwrap().len(), 1);
    assert!(
        runs_of(&f, RoleKind::Review)
            .iter()
            .any(|r| r.status == RunStatus::Failed)
    );
}

#[tokio::test]
async fn an_unusable_merge_agent_falls_back_or_fails_the_merge() {
    let f = fx();
    f.fake.unavailable.lock().unwrap().insert("claude".into());
    let task = review_ready(&f, &["codex", "antigravity"], Some("claude"), &["gemini"]).await;
    let reviews = review(&f, &task).await.unwrap();
    for r in &reviews {
        submit_report_with(
            &f.host,
            &r.chat_session_id,
            reviewer_report("approve", "ok"),
        )
        .unwrap();
    }
    wait_until("the merge run", || {
        runs_of(&f, RoleKind::MergeReview).len() == 1
    })
    .await;
    let merge = runs_of(&f, RoleKind::MergeReview).remove(0);
    assert_eq!(merge.backend_id.as_deref(), Some("gemini"));
    assert_eq!(merge.permission.as_deref(), Some("review"));

    let f = fx();
    f.fake.unavailable.lock().unwrap().insert("claude".into());
    let task = review_ready(&f, &["codex", "antigravity"], Some("claude"), &[]).await;
    let reviews = review(&f, &task).await.unwrap();
    for r in &reviews {
        submit_report_with(
            &f.host,
            &r.chat_session_id,
            reviewer_report("approve", "ok"),
        )
        .unwrap();
    }
    wait_until("the failed merge", || {
        runs_of(&f, RoleKind::MergeReview)
            .first()
            .is_some_and(|m| m.status == RunStatus::Failed)
    })
    .await;
    let merge = runs_of(&f, RoleKind::MergeReview).remove(0);
    assert!(
        merge
            .error
            .as_deref()
            .unwrap()
            .contains(codes::BACKEND_UNAVAILABLE)
    );
}

#[tokio::test]
async fn a_group_left_open_when_its_factory_completed_resolves_at_launch_without_a_merge() {
    let f = fx();
    let task = review_ready(&f, &["codex", "antigravity"], Some("claude"), &[]).await;
    let reviews = review(&f, &task).await.unwrap();
    for (r, v) in reviews.iter().zip(["changes_requested", "approve"]) {
        runs::settle_run(
            &f.db(),
            &r.run.id,
            RunOutcome::Completed {
                report: Some(reviewer_report(v, v)),
            },
        )
        .unwrap();
    }
    claudette::factory::lead::complete_factory_with_lead(&f.db(), &f.factory.id).unwrap();
    let restarted = FakeHost::new(&f.path);
    supervisor::startup(&restarted.host(), chrono::Utc::now()).await;
    assert!(runs_of(&f, RoleKind::MergeReview).is_empty());
    let resolved = f
        .db()
        .list_factory_events(&f.factory.id)
        .unwrap()
        .into_iter()
        .filter(|e| {
            e.data
                .as_ref()
                .and_then(|d| d.get("event"))
                .and_then(|v| v.as_str())
                == Some("review_group_resolved")
        })
        .collect::<Vec<_>>();
    assert_eq!(resolved.len(), 1);
    assert_eq!(
        resolved[0].data.as_ref().unwrap()["outcome"],
        "merge_refused"
    );
    // Rule 1: the worst member verdict is the task's.
    let summary = claudette::factory::status::factory_status(&f.db(), &f.factory.id)
        .unwrap()
        .stages
        .into_iter()
        .flat_map(|c| c.tasks.into_iter())
        .find(|t| t.id == task.id)
        .unwrap();
    assert_eq!(
        summary.latest_review_verdict,
        Some(claudette::model::ReviewVerdict::ChangesRequested)
    );
}

#[tokio::test]
async fn a_round_refused_by_its_gates_leaves_no_group_behind() {
    // An implement run still active on the task.
    let f = fx();
    set_reviewers(&f, &["codex", "antigravity"], Some("claude"), &[], "review");
    let (task, worker) = f.spawned("t").await;
    let err = review(&f, &task).await.unwrap_err();
    assert_eq!(err.code, "task_has_active_run");
    assert!(
        claudette::factory::review_merge::groups(&f.db(), &f.factory.id)
            .unwrap()
            .is_empty()
    );
    submit_report_with(
        &f.host,
        &worker.chat_session_id,
        worker_report("done", None),
    )
    .unwrap();
    assert_eq!(
        review(&f, &task).await.unwrap().len(),
        2,
        "a later review works"
    );

    // Paused, then over budget.
    for gate in ["paused", "budget"] {
        let f = fx();
        set_reviewers(&f, &["codex", "antigravity"], Some("claude"), &[], "review");
        let (task, _worker) = ready_for_review(&f).await;
        let mut factory = fstate::get_factory(&f.db(), &f.factory.id).unwrap();
        if gate == "paused" {
            fstate::pause_factory(&f.db(), &f.factory.id).unwrap();
        } else {
            factory.budget_usd = Some(0.0);
            f.db().update_factory(&factory).unwrap();
        }
        let err = review(&f, &task).await.unwrap_err();
        assert_eq!(err.code, "spawn_refused", "{gate}");
        assert!(
            claudette::factory::review_merge::groups(&f.db(), &f.factory.id)
                .unwrap()
                .is_empty(),
            "{gate}"
        );
        settle_wakes().await;
        assert_eq!(
            f.lead_sends().len(),
            1,
            "{gate}: no line about a review that never started"
        );
        if gate == "paused" {
            fstate::resume_factory(&f.db(), &f.factory.id).unwrap();
        } else {
            factory.budget_usd = None;
            f.db().update_factory(&factory).unwrap();
        }
        assert_eq!(
            review(&f, &task).await.unwrap().len(),
            2,
            "{gate}: a later review works"
        );
    }
}

// ----- in-memory membership (T16) -----

fn load_membership(f: &Fx) {
    f.host.runtime().membership.load(&f.db()).unwrap();
}

/// A run written straight to the database, bound to `session` without the
/// orchestrator: what a hook that skipped the database would never see.
fn unbound_running_run(f: &Fx, session: &str) -> FactoryRun {
    let task = f.task("unbound");
    let planned = runs::plan_run(
        &f.db(),
        PlanRun {
            factory_id: f.factory.id.clone(),
            task_id: Some(task.id.clone()),
            role_kind: RoleKind::Implement,
            role_id: "implement-routine".into(),
            agent: Default::default(),
            permission: Some("full".into()),
            deadline_at: None,
            choice_reason: None,
            parent_run_id: None,
            case_insensitive_paths: false,
        },
    )
    .unwrap();
    f.db().insert_workspace(&workspace("w-unbound")).unwrap();
    runs::mark_running(&f.db(), &planned.id, "w-unbound", session).unwrap()
}

/// A run written outside this process (a second instance, the server, the
/// debug seed) after the membership loaded: its session's hooks are skipped,
/// with no database read, until a send into it or a refresh binds it.
#[tokio::test]
async fn an_outside_run_is_skipped_until_a_send_into_its_session_binds_it() {
    let f = fx();
    load_membership(&f);
    let run = unbound_running_run(&f, "outside");
    assert!(!is_member(f.host.runtime(), "outside"));
    f.fake.set_idle("outside");
    on_user_stop_with(&f.host, "outside").await;
    on_turn_end_with(&f.host, "outside", TurnEnd::default()).await;
    on_attention_with(&f.host, "outside").await;
    TurnObserver::default()
        .finish_with(&f.host, "outside")
        .await;
    settle_wakes().await;
    assert_eq!(f.run(&run.id).status, RunStatus::Running, "skipped so far");
    assert!(f.fake.calls().is_empty(), "no reminder, no stop");

    // A send's own factory read (`send_chat_message`) binds it; the turn
    // that send starts then ends in an error and settles the run.
    let info = factory_session(&f.db(), "outside").unwrap();
    note_factory_session_in(&f.host.runtime().membership, &info, "outside");
    on_turn_end_with(&f.host, "outside", TurnEnd::default()).await;
    assert_eq!(f.run(&run.id).status, RunStatus::Failed);
}

#[tokio::test]
async fn a_refresh_picks_up_an_outside_run_for_the_next_stop() {
    let f = fx();
    load_membership(&f);
    let run = unbound_running_run(&f, "outside");
    on_user_stop_with(&f.host, "outside").await;
    assert_eq!(f.run(&run.id).status, RunStatus::Running, "skipped so far");
    f.host.runtime().membership.refresh(&f.db()).unwrap();
    on_user_stop_with(&f.host, "outside").await;
    assert_eq!(f.run(&run.id).status, RunStatus::Stopped);
}

#[test]
fn every_send_binds_a_session_its_factory_read_finds_a_run_in() {
    let send = include_str!("../chat/send.rs");
    let code: String = send.split_whitespace().collect();
    assert!(code.contains(
        "letfactory_session=crate::commands::factory::orchestrator::factory_session(&db,&chat_session_id)?;crate::commands::factory::orchestrator::note_factory_session(&factory_session,&chat_session_id,);"
    ));
    let m = claudette::factory::membership::Membership::default();
    m.load_with(|| Ok(Default::default())).unwrap();
    note_factory_session_in(&m, &Default::default(), "plain");
    assert!(!m.may_have_run("plain"), "a session with no run stays out");
}

#[tokio::test]
async fn a_stop_in_a_session_outside_the_membership_holds_nothing() {
    let f = fx();
    // Loaded with the factory open but without the lead's session: a Stop
    // that read the database would hold the lead's wakes.
    f.host
        .runtime()
        .membership
        .load_with(|| {
            Ok(claudette::factory::membership::MembershipSnapshot {
                open_factory: true,
                any_run: true,
                run_sessions: Vec::new(),
            })
        })
        .unwrap();
    on_user_stop_with(&f.host, &f.lead_session).await;
    assert!(!claudette::factory::lead_hold::wakes_held(&f.db(), &f.factory.id).unwrap());
    // As a member, the same Stop holds them.
    // Skipped only until the next refresh: then the same Stop holds them.
    f.host.runtime().membership.refresh(&f.db()).unwrap();
    on_user_stop_with(&f.host, &f.lead_session).await;
    assert!(claudette::factory::lead_hold::wakes_held(&f.db(), &f.factory.id).unwrap());
}

#[tokio::test]
async fn before_the_membership_loads_every_session_takes_the_database_path() {
    let f = fx();
    let run = unbound_running_run(&f, "ordinary");
    on_user_stop_with(&f.host, "ordinary").await;
    assert_eq!(f.run(&run.id).status, RunStatus::Stopped);
}

#[tokio::test]
async fn sessions_the_orchestrator_binds_keep_their_hooks_once_loaded() {
    let f = fx();
    load_membership(&f);
    assert!(is_member(f.host.runtime(), &f.lead_session), "loaded");
    let (_task, worker) = f.spawned("t").await;
    let session = worker.chat_session_id.clone();
    assert!(is_member(f.host.runtime(), &session), "bound at start");
    f.fake.set_idle(&session);
    on_turn_end_with(&f.host, &session, OK).await;
    assert_eq!(
        f.sends_to(&session).len(),
        2,
        "the brief, then the reminder"
    );
    on_user_stop_with(&f.host, &session).await;
    assert_eq!(f.run(&worker.run.id).status, RunStatus::Stopped);
}

#[tokio::test]
async fn a_reviewer_retried_on_its_fallback_is_a_member_in_its_new_tab() {
    let f = fx();
    load_membership(&f);
    f.fake.send_fails_for.lock().unwrap().insert("codex".into());
    let task = review_ready(&f, &["codex", "antigravity"], Some("claude"), &["claude"]).await;
    let reviews = review(&f, &task).await.unwrap();
    let retried = f.run(&reviews[0].run.id);
    assert_eq!(retried.backend_id.as_deref(), Some("claude"));
    for r in &reviews {
        assert!(is_member(f.host.runtime(), &r.chat_session_id));
    }
}

#[tokio::test]
async fn the_tick_returns_at_once_while_closed_and_refreshes_within_its_interval() {
    let f = fx();
    let (_task, worker) = f.spawned("t").await;
    // Overdue: a tick that read the database would time it out.
    let mut overdue = f.run(&worker.run.id);
    overdue.deadline_at = Some("2000-01-01T00:00:00Z".into());
    f.db().update_factory_run(&overdue).unwrap();
    f.host
        .runtime()
        .membership
        .load_with(|| Ok(Default::default()))
        .unwrap();
    // Believed closed (the factory came from elsewhere): the ticks return
    // at once until the periodic refresh finds it open.
    for _ in 1..supervisor::MEMBERSHIP_REFRESH_TICKS {
        supervisor::tick(&f.host, chrono::Utc::now()).await;
        assert_eq!(f.run(&worker.run.id).status, RunStatus::Running);
    }
    supervisor::tick(&f.host, chrono::Utc::now()).await;
    assert_eq!(f.run(&worker.run.id).status, RunStatus::TimedOut);
}

#[tokio::test]
async fn a_creation_reopens_the_tick_at_once() {
    let f = fx();
    let (_task, worker) = f.spawned("t").await;
    let mut overdue = f.run(&worker.run.id);
    overdue.deadline_at = Some("2000-01-01T00:00:00Z".into());
    f.db().update_factory_run(&overdue).unwrap();
    f.host
        .runtime()
        .membership
        .load_with(|| Ok(Default::default()))
        .unwrap();
    drop(f.host.runtime().membership.begin_create());
    supervisor::tick(&f.host, chrono::Utc::now()).await;
    assert_eq!(f.run(&worker.run.id).status, RunStatus::TimedOut);
}

#[test]
fn tools_list_opens_no_database_until_a_factory_run_exists() {
    use claudette::factory::membership::Membership;
    let missing = std::path::Path::new("/nonexistent/claudette-t16/claudette.db");
    let empty = Membership::default();
    empty.load_with(|| Ok(Default::default())).unwrap();
    let r = crate::commands::factory::agent_tools::list_with(&empty, missing, "s");
    assert!(r.ok, "{:?}", r.error);
    assert_eq!(r.data, Some(serde_json::json!([])));
    // Unloaded, or once a run exists, it reads (and here fails to open).
    let unloaded = Membership::default();
    assert!(!crate::commands::factory::agent_tools::list_with(&unloaded, missing, "s").ok);
    empty.bind("s");
    assert!(!crate::commands::factory::agent_tools::list_with(&empty, missing, "s").ok);
}

#[tokio::test]
async fn integration_branch_workers_reviewers_and_restarts_target_integration_branch() {
    let f = fx_with_delivery(
        Some(claudette::model::DeliveryMode::IntegrationBranch),
        Some("feat/release"),
    );
    let task = f.task("Implement endpoint");

    // 1. Initial implement run cuts its workspace from `feat/release` and tells the worker not to open a PR.
    let worker = spawn_run_with(
        &f.host,
        SpawnRunInput {
            factory_id: f.factory.id.clone(),
            task_id: task.id.clone(),
            role_id: "implement-routine".into(),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert!(
        f.fake.calls().iter().any(|c| matches!(
            c,
            Call::CreateWorkspace {
                base_branch_override: Some(b),
                ..
            } if b == "feat/release"
        )),
        "expected worker workspace cut from feat/release: {:?}",
        f.fake.calls()
    );
    let worker_prompt = f
        .fake
        .sends()
        .into_iter()
        .find(|(s, _, _)| s == &worker.chat_session_id)
        .unwrap()
        .1;
    assert!(
        worker_prompt.contains("- Base branch: `feat/release`"),
        "{worker_prompt}"
    );
    assert!(
        worker_prompt.contains("leave prUrl null"),
        "{worker_prompt}"
    );

    // Settle worker so we can review and then resume a fix round.
    submit_report_with(
        &f.host,
        &worker.chat_session_id,
        worker_report("implemented", None),
    )
    .unwrap();
    f.fake.set_idle(&worker.chat_session_id);

    // 2. Review run targets `feat/release` and instructs three-dot diff.
    let reviews = spawn_review_with(
        &f.host,
        SpawnReviewInput {
            factory_id: f.factory.id.clone(),
            task_id: task.id.clone(),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let review_prompt = f
        .fake
        .sends()
        .into_iter()
        .find(|(s, _, _)| s == &reviews[0].chat_session_id)
        .unwrap()
        .1;
    assert!(
        review_prompt.contains("- Base branch: `feat/release`"),
        "{review_prompt}"
    );
    assert!(
        review_prompt.contains("git diff feat/release...HEAD"),
        "{review_prompt}"
    );

    // Settle review with changes_requested and run a fix round.
    submit_report_with(
        &f.host,
        &reviews[0].chat_session_id,
        serde_json::json!({
            "verdict": "changes_requested",
            "blocking": [{ "path": "src/a.rs", "line": 1, "scenario": "s", "fix": "f" }],
            "nits": [],
            "risksChecked": [],
            "summary": "fix"
        }),
    )
    .unwrap();
    let fix = resume_run_with(
        &f.host,
        ResumeRunInput {
            run_id: worker.run.id.clone(),
            blocking_findings: vec![BlockingFinding {
                path: "src/a.rs".into(),
                line: Some(1),
                scenario: "s".into(),
                fix: "f".into(),
                ..Default::default()
            }],
            note: None,
        },
    )
    .await
    .unwrap();
    let fix_prompt = f.fake.sends().last().unwrap().1.clone();
    assert!(
        fix_prompt.contains("- Base branch: `feat/release`"),
        "{fix_prompt}"
    );
    assert!(fix_prompt.contains("leave prUrl null"), "{fix_prompt}");

    // 3. After detaching workspace (as `task_restart` does) and returning to backlog,
    //    the next implement run STILL cuts its fresh workspace from `feat/release`.
    submit_report_with(&f.host, &fix.chat_session_id, worker_report("fixed", None)).unwrap();
    fstate::detach_workspace(&f.db(), &task.id).unwrap();
    fstate::move_task(&f.db(), &task.id, TaskStage::Backlog, Some("restarted")).unwrap();
    let before = f.fake.calls().len();
    spawn_run_with(
        &f.host,
        SpawnRunInput {
            factory_id: f.factory.id.clone(),
            task_id: task.id.clone(),
            role_id: "implement-routine".into(),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert!(
        f.fake.calls()[before..].iter().any(|c| matches!(
            c,
            Call::CreateWorkspace {
                base_branch_override: Some(b),
                ..
            } if b == "feat/release"
        )),
        "restarted task must still branch from feat/release"
    );
}

#[path = "review_loop_tests.rs"]
mod review_loop;
