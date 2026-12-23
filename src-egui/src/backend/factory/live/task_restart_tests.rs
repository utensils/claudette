//! Starting a task over through the lead's tool and the CLI's method,
//! against [`FakeHost`] (a real database, no agents). Two factories.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use claudette::agent_mcp::tools::factory as t;
use claudette::factory::journal::{add_owner_action, complete_owner_action};
use claudette::factory::lead::{NewLeadRun, create_factory_with_lead};
use claudette::factory::recipe::default_recipe;
use claudette::factory::state::{self as fstate, NewFactory, NewTask};
use claudette::factory::task_restart::{TASK_RESTART_ARCHIVE_FAILED, TASK_RESTARTED};
use claudette::model::{
    AgentStatus, Factory, FactoryEvent, FactoryEventKind, FactoryTask, Repository, TaskStage,
    Workspace, WorkspaceStatus,
};

use super::*;
use crate::backend::factory::live::agent_tools::dispatch;
use crate::backend::factory::live::host::fake::{Call, FakeHost};
use crate::backend::factory::live::ipc::{CALLER_PARAM, handle};
use crate::backend::factory::live::manage::{CreateStep, CreatedLeadWorkspace};
use crate::backend::factory::live::orchestrator::{codes, stop_run_with};

/// The owner's side: archives a workspace the way the app does (the row
/// stays, archived), or fails when told to.
struct Owner {
    db_path: PathBuf,
    archived: Mutex<Vec<String>>,
    archive_fails: Mutex<bool>,
    announced: Mutex<Vec<String>>,
    /// Runs before every database open through this host.
    on_open: Mutex<Option<Box<dyn Fn() + Send + Sync>>>,
}

impl ManageHost for Owner {
    fn membership(&self) -> Option<&claudette::factory::membership::Membership> {
        None
    }
    fn db_path(&self) -> &Path {
        if let Some(hook) = self.on_open.lock().unwrap().as_ref() {
            hook();
        }
        &self.db_path
    }
    async fn create_lead_workspace(
        &self,
        _: &str,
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
        if *self.archive_fails.lock().unwrap() {
            return Err("the worktree is locked".into());
        }
        Database::open(&self.db_path)
            .unwrap()
            .update_workspace_status(id, &WorkspaceStatus::Archived, None)
            .unwrap();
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
    fn wake_lead(&self, _: &str) {
        unreachable!("a restart wakes nobody")
    }
    fn checkpoint(&self, _: CreateStep) -> Result<(), String> {
        Ok(())
    }
}

struct Fx {
    dir: tempfile::TempDir,
    path: PathBuf,
    fake: Arc<FakeHost>,
    host: Host,
    owner: Owner,
    a: Factory,
    b: Factory,
    lead_a: String,
    lead_b: String,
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
        vec![NewTask {
            title: format!("{name} one"),
            ..Default::default()
        }],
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
    db.insert_repository(&Repository {
        id: "r1".into(),
        path: dir.path().to_string_lossy().into(),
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
    let (a, lead_a) = factory(&db, "lead-a", "Alpha");
    let (b, lead_b) = factory(&db, "lead-b", "Beta");
    let fake = FakeHost::new(&path);
    Fx {
        owner: Owner {
            db_path: path.clone(),
            archived: Mutex::default(),
            archive_fails: Mutex::new(false),
            announced: Mutex::default(),
            on_open: Mutex::default(),
        },
        host: fake.host(),
        fake,
        dir,
        path,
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

    fn task(&self) -> FactoryTask {
        fstate::list_tasks(&self.db(), &self.a.id).unwrap()[0].clone()
    }

    async fn tool(&self, session: &str, tool: &str, args: Value) -> Result<Value, t::ToolError> {
        dispatch(&self.host, &self.owner, session, tool, args).await
    }

    /// The lead's `task_restart` on A's task.
    async fn restart(&self, session: &str) -> Result<Value, t::ToolError> {
        let args = json!({ "task_id": self.task().id, "reason": "the branch is gone" });
        self.tool(session, t::TASK_RESTART, args).await
    }

    /// `claudette factory task restart`, from the owner's terminal or
    /// (`agent`) from inside an agent session.
    async fn cli_restart(&self, agent: bool) -> CmdResult<Value> {
        let mut params = json!({
            "factory_id": self.a.id,
            "task_id": self.task().id,
            "reason": "start again",
        });
        if agent {
            params[CALLER_PARAM] = json!("some-agent-session");
        }
        handle(&self.owner, &self.host, "factory_task_restart", &params)
            .await
            .unwrap()
    }

    /// An implement run on A's task; returns (run id, workspace id).
    async fn spawn(&self) -> Result<(String, String), t::ToolError> {
        let args = json!({ "task_id": self.task().id, "role_id": "implement-routine" });
        let v = self.tool(&self.lead_a, t::RUN_SPAWN, args).await?;
        Ok((
            v["run_id"].as_str().unwrap().to_string(),
            v["workspace_id"].as_str().unwrap().to_string(),
        ))
    }

    /// A's task worked on once and left: in flight, workspace attached, no
    /// run unsettled. Returns the workspace id.
    async fn worked(&self) -> String {
        let (run, ws) = self.spawn().await.unwrap();
        stop_run_with(&self.host, &run, None).await.unwrap();
        ws
    }

    fn workspace(&self, id: &str) -> Workspace {
        self.db()
            .list_workspaces()
            .unwrap()
            .into_iter()
            .find(|w| w.id == id)
            .unwrap()
    }

    fn set_archived(&self, id: &str) {
        self.db()
            .update_workspace_status(id, &WorkspaceStatus::Archived, None)
            .unwrap();
    }

    fn events(&self, key: &str) -> Vec<FactoryEvent> {
        self.db()
            .list_factory_events(&self.a.id)
            .unwrap()
            .into_iter()
            .filter(|e| e.data.as_ref().and_then(|d| d["event"].as_str()) == Some(key))
            .collect()
    }

    fn archived(&self) -> Vec<String> {
        self.owner.archived.lock().unwrap().clone()
    }

    fn creates(&self) -> usize {
        self.fake
            .count(|c| matches!(c, Call::CreateWorkspace { .. }))
    }

    /// Everything a refused restart must leave alone: the task, the
    /// events on it, and the workspaces archived. (Events with no task are
    /// left out: a settled run's wake writes its cursor in the background.)
    fn snapshot(&self) -> (FactoryTask, usize, Vec<String>) {
        let on_tasks = self
            .db()
            .list_factory_events(&self.a.id)
            .unwrap()
            .iter()
            .filter(|e| e.task_id.is_some())
            .count();
        (self.task(), on_tasks, self.archived())
    }
}

async fn git(dir: &Path, args: &[&str]) {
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
}

/// The case the tool exists for, in a real repository: the task's
/// workspace is archived and its branch is gone, so no run can continue
/// it. The refusal names `task_restart`; the restart detaches the
/// workspace without touching it; the next implement run gets a fresh one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unrecoverable_task_is_started_over_and_implemented_in_a_fresh_workspace() {
    let f = fx();
    let repo = f.dir.path();
    git(repo, &["init", "-b", "main"]).await;
    git(repo, &["config", "user.email", "test@test.com"]).await;
    git(repo, &["config", "user.name", "Test"]).await;
    git(repo, &["config", "commit.gpgsign", "false"]).await;
    git(repo, &["commit", "--allow-empty", "-m", "initial"]).await;
    let base = tempfile::tempdir().unwrap();
    *f.fake.worktree_base.lock().unwrap() = Some(base.path().to_path_buf());

    // The worker's branch never existed in this repository: it is gone.
    let old = f.worked().await;
    f.set_archived(&old);
    let before = f.workspace(&old);
    let err = f.spawn().await.unwrap_err();
    assert_eq!(err.code, codes::WORKSPACE_UNRECOVERABLE);
    assert!(
        err.message.contains("call `task_restart` with the reason"),
        "{err}"
    );

    let done = f.restart(&f.lead_a).await.unwrap();
    assert_eq!(done["stage"], "backlog");
    assert_eq!(done["old_workspace"], "kept_archived");
    assert_eq!(done["detached_workspace"]["id"], old.as_str());
    assert_eq!(
        done["detached_workspace"]["branch_name"],
        before.branch_name.as_str()
    );
    assert!(done["decision"].as_str().unwrap().starts_with('D'));
    assert!(done["archive_error"].is_null());
    let task = f.task();
    assert_eq!((task.stage, task.workspace_id), (TaskStage::Backlog, None));
    // The old workspace was not touched: no archive, same row.
    assert!(f.archived().is_empty());
    let after = f.workspace(&old);
    assert_eq!(
        (after.status, after.name, after.branch_name),
        (WorkspaceStatus::Archived, before.name, before.branch_name)
    );
    assert_eq!(f.events(TASK_RESTARTED).len(), 1);
    assert_eq!(*f.owner.announced.lock().unwrap(), vec![f.a.id.clone()]);

    // A fresh workspace, not the old one restored.
    let creates = f.creates();
    let (_, fresh) = f.spawn().await.unwrap();
    assert_ne!(fresh, old);
    assert_eq!(f.creates(), creates + 1);
    assert_eq!(f.task().workspace_id.as_deref(), Some(fresh.as_str()));
    assert_eq!(f.task().stage, TaskStage::InFlight);
    assert_eq!(f.workspace(&old).status, WorkspaceStatus::Archived);
}

/// An old workspace that is still active is archived the owner's way, and
/// only that: its row and branch stay.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_active_old_workspace_is_archived_after_the_restart() {
    let f = fx();
    let old = f.worked().await;
    let branch = f.workspace(&old).branch_name;

    let done = f.restart(&f.lead_a).await.unwrap();
    assert_eq!(done["old_workspace"], "archived");
    assert_eq!(f.archived(), vec![old.clone()]);
    let row = f.workspace(&old);
    assert_eq!(
        (row.status, row.branch_name),
        (WorkspaceStatus::Archived, branch)
    );
    assert_eq!(f.task().workspace_id, None);
    assert!(f.events(TASK_RESTART_ARCHIVE_FAILED).is_empty());

    let (_, fresh) = f.spawn().await.unwrap();
    assert_ne!(fresh, old);
    assert_ne!(f.workspace(&fresh).name, row.name, "a name of its own");
}

/// The archive runs after the restart is committed. When it fails the
/// restart stands, the task says so, and the result reports it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_archive_leaves_the_restart_standing_and_is_recorded() {
    let f = fx();
    let old = f.worked().await;
    *f.owner.archive_fails.lock().unwrap() = true;

    let done = f.restart(&f.lead_a).await.unwrap();
    assert_eq!(done["old_workspace"], "archive_failed");
    assert_eq!(done["archive_error"], "the worktree is locked");
    let task = f.task();
    assert_eq!((task.stage, task.workspace_id), (TaskStage::Backlog, None));
    assert_eq!(f.workspace(&old).status, WorkspaceStatus::Active);
    let notes = f.events(TASK_RESTART_ARCHIVE_FAILED);
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].task_id.as_deref(), Some(task.id.as_str()));
    assert!(
        notes[0].body.contains("the worktree is locked"),
        "{}",
        notes[0].body
    );
    assert_eq!(f.events(TASK_RESTARTED).len(), 1);
    let asks = claudette::factory::journal::list_open_owner_actions(&f.db(), &f.a.id).unwrap();
    assert_eq!(
        asks.len(),
        1,
        "the owner is asked to deal with the workspace"
    );
    assert!(
        asks[0].body.contains("could not be archived"),
        "{}",
        asks[0].body
    );

    // The task is free of it all the same.
    let (_, fresh) = f.spawn().await.unwrap();
    assert_ne!(fresh, old);
}

/// Another factory's lead cannot restart the task (it is not found, like a
/// missing one); nor can a worker; nor the lead while a run is unsettled.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_the_tasks_own_lead_restarts_it_and_not_under_a_running_worker() {
    let f = fx();
    let (run, _) = f.spawn().await.unwrap();
    let worker = f.db().get_factory_run(&run).unwrap().unwrap();
    let before = f.snapshot();

    let err = f.restart(&f.lead_b).await.unwrap_err();
    assert_eq!(err.code, "not_found", "{err}");
    let err = f
        .restart(worker.chat_session_id.as_deref().unwrap())
        .await
        .unwrap_err();
    assert_eq!(err.code, t::codes::NOT_A_FACTORY_LEAD);
    let err = f.restart(&f.lead_a).await.unwrap_err();
    assert_eq!(err.code, "task_has_active_run", "{err}");
    let err = f
        .tool(
            &f.lead_a,
            t::TASK_RESTART,
            json!({ "task_id": f.task().id, "reason": " " }),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, "invalid", "{err}");
    // The CLI names the factory itself: B with A's task is not found.
    let err = handle(
        &f.owner,
        &f.host,
        "factory_task_restart",
        &json!({ "factory_id": f.b.id, "task_id": f.task().id, "reason": "r" }),
    )
    .await
    .unwrap()
    .unwrap_err();
    assert_eq!(err.code, "not_found", "{err}");

    assert_eq!(f.snapshot(), before);
    assert!(f.owner.announced.lock().unwrap().is_empty());
}

/// An agent may not start over a task the owner approved, by the tool or
/// by the CLI from its session. The owner, from their own terminal, may.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_approved_task_is_started_over_by_the_owner_only() {
    let f = fx();
    let old = f.worked().await;
    let task = f.task();
    let db = f.db();
    fstate::move_task(&db, &task.id, TaskStage::InReview, None).unwrap();
    fstate::move_task(&db, &task.id, TaskStage::AwaitingApproval, None).unwrap();
    let ask = add_owner_action(&db, &f.a.id, Some(&task.id), "Approve").unwrap();
    complete_owner_action(&db, &f.a.id, ask.id, "ok").unwrap();
    let before = f.snapshot();

    let err = f.restart(&f.lead_a).await.unwrap_err();
    assert_eq!(err.code, "task_restart_refused", "{err}");
    assert!(err.message.contains("the owner approved it"), "{err}");
    let err = f.cli_restart(true).await.unwrap_err();
    assert_eq!(err.code, "task_restart_refused", "{err}");
    assert_eq!(f.snapshot(), before);

    let done = f.cli_restart(false).await.unwrap();
    assert_eq!(done["task"]["stage"], "backlog");
    assert_eq!(done["from"], "awaiting_approval");
    assert_eq!(done["old_workspace"], "archived");
    assert_eq!(done["workspace"]["id"], old.as_str());
    assert_eq!(done["event"]["kind"], "decision");
    assert_eq!(
        f.events(TASK_RESTARTED)[0].data.as_ref().unwrap()["by"],
        "owner"
    );
    assert_eq!(f.events(TASK_RESTARTED)[0].kind, FactoryEventKind::Decision);
}

/// The restart and a run on the same workspace take turns on its restore
/// lock. A restart that finds the lock held waits; the run that held it
/// was planned by then, so the restart is refused and the workspace it
/// would have archived is the one the run is working in.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_waits_for_a_run_that_is_taking_up_the_workspace() {
    let f = Arc::new(fx());
    let old = f.worked().await;
    let held = f.host.runtime().restore_lock(&old).lock_owned().await;
    let restart = {
        let f = f.clone();
        tokio::spawn(async move { f.restart(&f.lead_a).await })
    };
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(!restart.is_finished(), "the restart waits for the lock");
    assert!(f.events(TASK_RESTARTED).is_empty());
    // What a spawn does under the lock: plan its run on the task.
    let planned = claudette::factory::runs::plan_run(
        &f.db(),
        claudette::factory::runs::PlanRun {
            factory_id: f.a.id.clone(),
            task_id: Some(f.task().id),
            role_kind: claudette::model::RoleKind::Implement,
            role_id: "implement-routine".into(),
            agent: Default::default(),
            permission: None,
            deadline_at: None,
            choice_reason: None,
            parent_run_id: None,
            case_insensitive_paths: false,
        },
    )
    .unwrap();
    drop(held);
    let err = restart.await.unwrap().unwrap_err();
    assert_eq!(err.code, "task_has_active_run", "{err}");
    assert!(err.message.contains(&planned.id), "{err}");
    assert_eq!(f.task().workspace_id.as_deref(), Some(old.as_str()));
    assert!(f.archived().is_empty());
}

/// The other order: an implement run that read the task before a restart
/// and waited for the lock must not take the old workspace up again.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_that_waited_out_a_restart_does_not_reuse_the_old_workspace() {
    let f = Arc::new(fx());
    let old = f.worked().await;
    let held = f.host.runtime().restore_lock(&old).lock_owned().await;
    let spawn = {
        let f = f.clone();
        tokio::spawn(async move { f.spawn().await })
    };
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(!spawn.is_finished(), "the spawn waits for the lock");
    // The restart, as it runs while holding the lock.
    claudette::factory::task_restart::restart_task(
        &f.db(),
        &f.a.id,
        &f.task().id,
        "gone",
        claudette::factory::task_restart::RestartBy::Agent,
        Some(&old),
    )
    .unwrap();
    f.set_archived(&old);
    let runs = f.db().list_factory_runs(&f.a.id).unwrap().len();
    drop(held);

    let err = spawn.await.unwrap().unwrap_err();
    assert_eq!(err.code, "stage_conflict", "{err}");
    assert_eq!(f.db().list_factory_runs(&f.a.id).unwrap().len(), runs);
    assert_eq!(f.task().workspace_id, None);
    assert_eq!(
        f.workspace(&old).status,
        WorkspaceStatus::Archived,
        "not restored"
    );
    // Asked again, the run starts in a fresh workspace.
    let (_, fresh) = f.spawn().await.unwrap();
    assert_ne!(fresh, old);
}

/// A fix round or a review that read the task before a restart and waited
/// for the lock must not restore the old workspace it was detached from.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_fix_round_that_waited_out_a_restart_restores_nothing() {
    let f = Arc::new(fx());
    let (run, old) = f.spawn().await.unwrap();
    stop_run_with(&f.host, &run, None).await.unwrap();
    f.set_archived(&old);
    let held = f.host.runtime().restore_lock(&old).lock_owned().await;
    let fix = {
        let (f, run) = (f.clone(), run.clone());
        tokio::spawn(async move {
            f.tool(&f.lead_a, t::RUN_RESUME, json!({ "run_id": run }))
                .await
        })
    };
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(!fix.is_finished(), "the fix round waits for the lock");
    claudette::factory::task_restart::restart_task(
        &f.db(),
        &f.a.id,
        &f.task().id,
        "gone",
        claudette::factory::task_restart::RestartBy::Agent,
        Some(&old),
    )
    .unwrap();
    drop(held);

    let err = fix.await.unwrap().unwrap_err();
    assert_eq!(err.code, "stage_conflict", "{err}");
    assert_eq!(
        f.fake.count(|c| matches!(c, Call::RestoreWorkspace { .. })),
        0
    );
    assert_eq!(f.workspace(&old).status, WorkspaceStatus::Archived);
}

/// The implement spawn releases the restore lock only after its run is
/// planned. The lock is fair, so a waiter queued behind the spawn gets it
/// the moment the spawn lets go: it must find the planned run then. (A
/// `task_restart` is such a waiter; finding the run is what refuses it.)
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_implement_spawn_holds_the_restore_lock_until_its_run_is_planned() {
    use claudette::model::RunStatus;
    let f = Arc::new(fx());
    let old = f.worked().await;
    let held = f.host.runtime().restore_lock(&old).lock_owned().await;
    let spawn = {
        let f = f.clone();
        tokio::spawn(async move { f.spawn().await })
    };
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(!spawn.is_finished(), "the spawn waits for the lock");
    let waiter = {
        let (f, old) = (f.clone(), old.clone());
        tokio::spawn(async move {
            let _lock = f.host.runtime().restore_lock(&old).lock_owned().await;
            f.db()
                .list_factory_runs(&f.a.id)
                .unwrap()
                .into_iter()
                .filter(|r| {
                    r.task_id.is_some()
                        && matches!(
                            r.status,
                            RunStatus::Queued | RunStatus::Running | RunStatus::NeedsAttention
                        )
                })
                .count()
        })
    };
    // The waiter is queued behind the spawn. Every step of the spawn now
    // takes a while, so an early release would leave the waiter plenty of
    // time before the plan.
    tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    *f.fake.db_open_delay.lock().unwrap() = std::time::Duration::from_millis(50);
    drop(held);
    let unsettled = waiter.await.unwrap();
    *f.fake.db_open_delay.lock().unwrap() = std::time::Duration::ZERO;
    let (_, ws) = spawn.await.unwrap().unwrap();
    assert_eq!(unsettled, 1, "the lock was free before the run was planned");
    assert_eq!(ws, old, "the run continues in the task's workspace");
}

/// Between the restart's commit and the archive, something else took the
/// old workspace up (here: another task's run started in it). It is then
/// left alone: archiving it would stop that run's agent.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_old_workspace_taken_up_again_is_not_archived() {
    let f = fx();
    let old = f.worked().await;
    let first = f.task();
    let second = fstate::create_task(
        &f.db(),
        NewTask {
            factory_id: f.a.id.clone(),
            title: "Alpha two".into(),
            ..Default::default()
        },
    )
    .unwrap();
    let run = claudette::factory::runs::plan_run(
        &f.db(),
        claudette::factory::runs::PlanRun {
            factory_id: f.a.id.clone(),
            task_id: Some(second.id.clone()),
            role_kind: claudette::model::RoleKind::Implement,
            role_id: "implement-routine".into(),
            agent: Default::default(),
            permission: None,
            deadline_at: None,
            choice_reason: None,
            parent_run_id: None,
            case_insensitive_paths: false,
        },
    )
    .unwrap();
    // As soon as the restart has detached the workspace, the other task's
    // run starts in it.
    let (path, first_id, ws, run_id) = (f.path.clone(), first.id.clone(), old.clone(), run.id);
    let taken = std::sync::atomic::AtomicBool::new(false);
    *f.owner.on_open.lock().unwrap() = Some(Box::new(move || {
        let db = Database::open(&path).unwrap();
        let detached = fstate::get_task(&db, &first_id)
            .unwrap()
            .workspace_id
            .is_none();
        if detached && !taken.swap(true, std::sync::atomic::Ordering::SeqCst) {
            claudette::factory::runs::mark_running(&db, &run_id, &ws, "other-session").unwrap();
        }
    }));

    let done = f.restart(&f.lead_a).await.unwrap();
    *f.owner.on_open.lock().unwrap() = None;
    assert_eq!(done["old_workspace"], "in_use");
    assert!(done["archive_error"].is_null());
    assert!(f.archived().is_empty(), "no archive was asked for");
    assert_eq!(f.workspace(&old).status, WorkspaceStatus::Active);
    // The restart itself stands.
    assert_eq!(f.events(TASK_RESTARTED).len(), 1);
    assert_eq!(
        fstate::get_task(&f.db(), &first.id).unwrap().workspace_id,
        None
    );
    assert_eq!(
        fstate::get_task(&f.db(), &second.id)
            .unwrap()
            .workspace_id
            .as_deref(),
        Some(old.as_str())
    );
}
