//! Factory IPC methods against a file database: the management and
//! lead-ops layers through a recording [`ManageHost`], the orchestrator
//! through T6b's `FakeHost`. No Tauri runtime, no agents.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use claudette::factory::lead::{NewLeadRun, create_factory_with_lead};
use claudette::factory::recipe::default_recipe;
use claudette::factory::state::NewFactory;
use claudette::model::{
    AgentStatus, Factory, FactoryTask, RecipeAgent, Repository, Workspace, WorkspaceStatus,
};

use super::*;
use crate::commands::factory::host::fake::FakeHost;
use crate::commands::factory::manage::{CreateStep, CreatedLeadWorkspace};

mod starters;

/// The method names the spec binds, in its order.
const SPEC_METHODS: &[&str] = &[
    "factory_list",
    "factory_get",
    "factory_status",
    "factory_create",
    "factory_update_settings",
    "factory_pause",
    "factory_resume",
    "factory_complete",
    "factory_archive",
    "factory_task_create",
    "factory_task_update",
    "factory_task_move",
    "factory_task_block",
    "factory_task_restart",
    "factory_task_link",
    "factory_backlog_reorder",
    "factory_run_spawn",
    "factory_run_resume",
    "factory_run_stop",
    "factory_review_spawn",
    "factory_run_report",
    "factory_runs",
    "factory_roles",
    "factory_decision_record",
    "factory_owner_action_add",
    "factory_owner_action_complete",
    "factory_lesson_record",
    "factory_events",
    "factory_usage",
    "factory_task_request_changes",
    "factory_insights",
    "factory_overview",
    "factory_run_nudge",
    "factory_describe_review_loop",
    "factory_review_loop_answer",
    "factory_review_loop_override",
    "factory_task_review_rounds",
    "factory_get_overview",
    "factory_task_story",
    "factory_portfolio",
    "factory_link_pr",
];

// ----- hosts -----

/// A management host that records what it was asked to do.
#[derive(Default)]
struct Rec {
    db_path: PathBuf,
    calls: Mutex<Vec<String>>,
}

impl Rec {
    fn log(&self, what: String) {
        self.calls.lock().unwrap().push(what);
    }
    fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

impl ManageHost for Rec {
    fn membership(&self) -> Option<&claudette::factory::membership::Membership> {
        None
    }

    fn db_path(&self) -> &Path {
        &self.db_path
    }
    async fn create_lead_workspace(
        &self,
        hold: &claudette::factory::workspace_hold::WorkspaceHold,
        _: &str,
        _: Option<&str>,
    ) -> CmdResult<CreatedLeadWorkspace> {
        let repository_id = hold.repository_id();
        self.log(format!("create_lead_workspace {repository_id}"));
        Err(CommandError::new("workspace_create_failed", "test host"))
    }
    async fn discard_workspace(&self, id: &str) {
        self.log(format!("discard_workspace {id}"));
    }
    async fn send_prompt(
        &self,
        session_id: &str,
        _: String,
        _: &RecipeAgent,
        _: &str,
    ) -> Result<(), String> {
        self.log(format!("send_prompt {session_id}"));
        Ok(())
    }
    async fn archive_workspace(&self, id: &str) -> Result<(), String> {
        self.log(format!("archive_workspace {id}"));
        Ok(())
    }
    async fn stop_session(&self, id: &str) -> Result<(), String> {
        self.log(format!("stop_session {id}"));
        Ok(())
    }
    fn try_begin_create(&self, repository_id: &str) -> bool {
        self.log(format!("try_begin_create {repository_id}"));
        true
    }
    fn end_create(&self, repository_id: &str) {
        self.log(format!("end_create {repository_id}"));
    }
    fn factory_updated(&self, factory_id: &str) {
        self.log(format!("factory_updated {factory_id}"));
    }
    fn wake_lead(&self, factory_id: &str) {
        self.log(format!("wake_lead {factory_id}"));
    }
    fn checkpoint(&self, _: CreateStep) -> Result<(), String> {
        Ok(())
    }
}

// ----- fixture -----

struct Fx {
    _dir: tempfile::TempDir,
    rec: Rec,
    fake: Arc<FakeHost>,
    oh: Host,
    factory: Factory,
    t1: FactoryTask,
    t2: FactoryTask,
    lead_run_id: String,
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
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("claudette.db");
    let db = Database::open(&db_path).unwrap();
    db.insert_repository(&repo("r1", &dir.path().to_string_lossy()))
        .unwrap();
    db.insert_workspace(&workspace("lead")).unwrap();
    let lead_session = db
        .default_session_id_for_workspace("lead")
        .unwrap()
        .unwrap();
    let (factory, lead_run) = create_factory_with_lead(
        &db,
        NewFactory {
            repository_id: "r1".into(),
            lead_workspace_id: "lead".into(),
            lead_session_id: None,
            name: "Login Factory".into(),
            goal: "Ship login".into(),
            recipe: default_recipe(),
            permissions: Default::default(),
            max_workers: 3,
            budget_usd: None,
            delivery_mode: None,
            integration_branch: None,
        },
        ["t1", "t2"]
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
            chat_session_id: lead_session.clone(),
            choice_reason: None,
        },
    )
    .unwrap();
    let tasks = state::list_tasks(&db, &factory.id).unwrap();
    let fake = FakeHost::new(&db_path);
    fake.set_idle(&lead_session);
    Fx {
        rec: Rec {
            db_path,
            ..Default::default()
        },
        oh: fake.host(),
        fake,
        t1: tasks[0].clone(),
        t2: tasks[1].clone(),
        lead_run_id: lead_run.id,
        factory,
        _dir: dir,
    }
}

impl Fx {
    async fn call(&self, method: &str, params: Value) -> CmdResult<Value> {
        handle(&self.rec, &self.oh, method, &params)
            .await
            .unwrap_or_else(|| panic!("{method} is not a factory method"))
    }
    fn events(&self) -> usize {
        Database::open(&self.rec.db_path)
            .unwrap()
            .list_factory_events(&self.factory.id)
            .unwrap()
            .len()
    }
    fn runs(&self) -> usize {
        Database::open(&self.rec.db_path)
            .unwrap()
            .list_factory_runs(&self.factory.id)
            .unwrap()
            .len()
    }
}

/// Valid params for `method` on the fixture, and the params it requires.
fn sample(fx: &Fx, method: &str) -> (Value, &'static [&'static str]) {
    let f = &fx.factory.id;
    let t = &fx.t1.id;
    let r = &fx.lead_run_id;
    match method {
        "factory_list" => (json!({}), &[]),
        "factory_get" | "factory_status" | "factory_pause" | "factory_resume"
        | "factory_complete" | "factory_roles" | "factory_usage" => {
            (json!({ "factory_id": f }), &["factory_id"])
        }
        "factory_create" => (
            json!({ "repository_id": "r1", "name": "N", "goal": "G" }),
            &["repository_id", "name", "goal"],
        ),
        "factory_update_settings" => (
            json!({ "factory_id": f, "patch": { "goal": "G2" } }),
            &["factory_id", "patch"],
        ),
        "factory_archive" => (
            json!({ "factory_id": f, "archive_workers": false }),
            &["factory_id", "archive_workers"],
        ),
        "factory_task_create" => (
            json!({ "factory_id": f, "title": "t3" }),
            &["factory_id", "title"],
        ),
        "factory_task_update" => (
            json!({ "task_id": t, "patch": { "title": "t1b" } }),
            &["task_id", "patch"],
        ),
        "factory_task_move" => (
            json!({ "factory_id": f, "task_id": t, "to": "in_flight" }),
            &["factory_id", "task_id", "to"],
        ),
        "factory_task_block" | "factory_task_link" => (
            json!({ "factory_id": f, "task_id": t }),
            &["factory_id", "task_id"],
        ),
        "factory_task_restart" => (
            json!({ "factory_id": f, "task_id": t, "reason": "start again" }),
            &["factory_id", "task_id", "reason"],
        ),
        "factory_backlog_reorder" => (
            json!({ "factory_id": f, "task_ids": [t] }),
            &["factory_id", "task_ids"],
        ),
        "factory_run_spawn" => (
            json!({ "factory_id": f, "task_id": t, "role_id": "implement-routine" }),
            &["factory_id", "task_id", "role_id"],
        ),
        "factory_run_resume" | "factory_run_stop" | "factory_run_nudge" => {
            (json!({ "run_id": r }), &["run_id"])
        }
        "factory_review_spawn" => (
            json!({ "factory_id": f, "task_id": t }),
            &["factory_id", "task_id"],
        ),
        "factory_run_report" => (
            json!({ "factory_id": f, "run_id": r }),
            &["factory_id", "run_id"],
        ),
        "factory_runs" | "factory_events" => (json!({ "factory_id": f }), &["factory_id"]),
        "factory_decision_record" | "factory_owner_action_add" | "factory_lesson_record" => (
            json!({ "factory_id": f, "text": "x" }),
            &["factory_id", "text"],
        ),
        "factory_owner_action_complete" => (
            json!({ "factory_id": f, "action_id": 1 }),
            &["factory_id", "action_id"],
        ),
        "factory_task_request_changes" => (
            json!({ "factory_id": f, "task_id": t, "note": "add tests" }),
            &["factory_id", "task_id", "note"],
        ),
        "factory_insights" => (json!({ "factory_id": f }), &["factory_id"]),
        "factory_overview" => (json!({}), &[]),
        "factory_get_overview" => (json!({ "factory_id": f }), &["factory_id"]),
        "factory_task_story" => (json!({ "task_id": t }), &["task_id"]),
        "factory_portfolio" => (json!({}), &[]),
        "factory_describe_review_loop" => (json!({ "text": "Codex reviews twice." }), &["text"]),
        "factory_review_loop_answer" => (
            json!({ "factory_id": f, "task_id": t, "answer": "accept" }),
            &["factory_id", "task_id", "answer"],
        ),
        "factory_review_loop_override" => (
            json!({ "factory_id": f, "task_id": t, "review_loop": { "auto_rounds": 2 } }),
            &["factory_id", "task_id"],
        ),
        "factory_task_review_rounds" => (
            json!({ "factory_id": f, "task_id": t }),
            &["factory_id", "task_id"],
        ),
        "factory_link_pr" => (
            json!({ "factory_id": f, "pr_url": "https://github.com/org/repo/pull/1" }),
            &["factory_id"],
        ),
        other => panic!("no sample for {other}"),
    }
}

// ----- the method list -----

#[test]
fn the_method_list_is_the_spec_list() {
    assert_eq!(METHODS, SPEC_METHODS);
    let mut sorted = METHODS.to_vec();
    sorted.sort();
    sorted.dedup();
    assert_eq!(sorted.len(), METHODS.len(), "no duplicates");
}

#[test]
fn every_method_parses_to_its_own_call_and_others_are_not_ours() {
    let fx = fx();
    for &method in METHODS {
        let (params, _) = sample(&fx, method);
        let call = parse(method, &params)
            .unwrap_or_else(|| panic!("{method} not recognised"))
            .unwrap_or_else(|e| panic!("{method}: {e}"));
        assert_eq!(call.method(), method);
    }
    for other in ["list_workspaces", "factory", "factory_submit_report", ""] {
        assert!(parse(other, &json!({})).is_none(), "{other}");
    }
}

/// #1210: what the relay sends to stop a removed person's run is what this
/// module reads, for the run it read out of the spawn's own result.
#[tokio::test]
async fn the_relays_stop_for_a_removed_person_reaches_the_run() {
    use claudette::remote_access::{CallerContext, Role, scope::Scope};
    let fx = fx();
    let params = json!({ "factory_id": fx.factory.id, "task_id": fx.t1.id,
        "role_id": "implement-routine", "choice_reason": "routine" });
    let spawned = fx.call("factory_run_spawn", params).await.unwrap();
    let started = crate::remote_host::desktop_started_runs("factory_run_spawn", &spawned);
    let [run] = started.as_slice() else {
        panic!("{started:?}")
    };
    let mut cleanup = CallerContext::relay_session(
        "r",
        "laptop",
        Role::Owner,
        std::sync::Arc::new(Scope::Machine),
        "dev",
        "acct",
    );
    cleanup.host_cleanup = true;
    let stop = fx.call(
        "factory_run_stop",
        claudette_server::relay::run_stop_params(run),
    );
    let v = super::super::orchestrator::as_remote_caller(&cleanup, stop)
        .await
        .unwrap();
    assert_eq!(v["run"]["id"].as_str(), Some(run.as_str()));
    assert_eq!(v["run"]["status"], "stopped");
    assert_eq!(v["newly_settled"], true);
}

// ----- dispatch: every method reaches its layer -----

/// Each method on the fixture, in an order where each step's state is the
/// one the next expects. A check reads something only that layer function
/// returns, so a call routed elsewhere fails.
#[tokio::test]
async fn every_method_dispatches_to_its_layer() {
    let fx = fx();
    let f = fx.factory.id.clone();
    let (t1, t2) = (fx.t1.id.clone(), fx.t2.id.clone());
    let mut seen = Vec::new();
    let mut ok = |m: &'static str| seen.push(m);

    let v = fx.call("factory_list", json!({})).await.unwrap();
    assert_eq!(v[0]["id"], f.as_str());
    ok("factory_list");

    let v = fx
        .call("factory_get", json!({ "factory_id": f }))
        .await
        .unwrap();
    assert_eq!(
        (v["id"].as_str(), v["goal"].as_str()),
        (Some(&*f), Some("Ship login"))
    );
    ok("factory_get");

    let v = fx
        .call("factory_status", json!({ "factory_id": f }))
        .await
        .unwrap();
    assert_eq!(v["factory_id"], f.as_str());
    assert!(v["stages"].is_array(), "a status snapshot");
    ok("factory_status");

    let v = fx
        .call(
            "factory_update_settings",
            json!({ "factory_id": f, "patch": { "goal": "G2", "budget_usd": 5.0 } }),
        )
        .await
        .unwrap();
    assert_eq!(
        (v["goal"].as_str(), v["budget_usd"].as_f64()),
        (Some("G2"), Some(5.0))
    );
    let v = fx
        .call(
            "factory_update_settings",
            json!({ "factory_id": f, "patch": { "budget_usd": null } }),
        )
        .await
        .unwrap();
    assert!(v["budget_usd"].is_null(), "null clears the budget");
    ok("factory_update_settings");

    let v = fx
        .call("factory_pause", json!({ "factory_id": f }))
        .await
        .unwrap();
    assert_eq!(v["status"], "paused");
    ok("factory_pause");
    let v = fx
        .call("factory_resume", json!({ "factory_id": f }))
        .await
        .unwrap();
    assert_eq!(v["status"], "active");
    assert!(
        fx.rec.calls().contains(&format!("wake_lead {f}")),
        "resume wakes the lead"
    );
    ok("factory_resume");

    let v = fx
        .call(
            "factory_task_create",
            json!({ "factory_id": f, "title": "t3", "risk": "risky" }),
        )
        .await
        .unwrap();
    assert_eq!(
        (v["title"].as_str(), v["risk"].as_str()),
        (Some("t3"), Some("risky"))
    );
    let t3 = v["id"].as_str().unwrap().to_string();
    ok("factory_task_create");

    let v = fx
        .call(
            "factory_task_update",
            json!({ "task_id": t3, "patch": { "spec": "S" } }),
        )
        .await
        .unwrap();
    assert_eq!(
        (v["title"].as_str(), v["spec"].as_str()),
        (Some("t3"), Some("S"))
    );
    ok("factory_task_update");

    let v = fx
        .call(
            "factory_task_block",
            json!({ "factory_id": f, "task_id": t3, "reason": "waiting" }),
        )
        .await
        .unwrap();
    assert_eq!(v["blocked_reason"], "waiting");
    let v = fx
        .call(
            "factory_task_block",
            json!({ "factory_id": f, "task_id": t3 }),
        )
        .await
        .unwrap();
    assert!(v["blocked_reason"].is_null(), "no reason unblocks");
    ok("factory_task_block");

    // Nothing to start over on a backlog task with no workspace: only the
    // restart layer answers this.
    let err = fx
        .call(
            "factory_task_restart",
            json!({ "factory_id": f, "task_id": t3, "reason": "again" }),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, "task_restart_refused", "{err}");
    ok("factory_task_restart");

    let v = fx
        .call("factory_task_link", json!({ "factory_id": f, "task_id": t3, "pr_number": 7, "issue_url": "https://x/issues/3" }))
        .await
        .unwrap();
    assert_eq!(
        (v["pr_number"].as_i64(), v["issue_url"].as_str()),
        (Some(7), Some("https://x/issues/3"))
    );
    ok("factory_task_link");

    fx.call(
        "factory_backlog_reorder",
        json!({ "factory_id": f, "task_ids": [t3, t2, t1] }),
    )
    .await
    .unwrap();
    let order: Vec<String> = state::list_tasks(&Database::open(&fx.rec.db_path).unwrap(), &f)
        .unwrap()
        .into_iter()
        .map(|t| t.id)
        .collect();
    assert_eq!(order, vec![t3.clone(), t2.clone(), t1.clone()]);
    ok("factory_backlog_reorder");

    let err = fx
        .call(
            "factory_task_move",
            json!({ "factory_id": f, "task_id": t3, "to": "done" }),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, "illegal_stage_move", "{err}");
    ok("factory_task_move");

    let v = fx
        .call("factory_run_spawn", json!({ "factory_id": f, "task_id": t1, "role_id": "implement-routine", "choice_reason": "routine" }))
        .await
        .unwrap();
    assert_eq!(
        (v["run"]["role"].as_str(), v["run"]["status"].as_str()),
        (Some("implement-routine"), Some("running"))
    );
    let run = v["run"]["id"].as_str().unwrap().to_string();
    let session = v["chat_session_id"].as_str().unwrap().to_string();
    assert!(v["workspace_id"].is_string() && v["chat_session_id"].is_string());
    ok("factory_run_spawn");

    // T22: a turn that cannot be steered refuses the nudge; one that can
    // still refuses until the run is silent, then takes it.
    let err = fx
        .call("factory_run_nudge", json!({ "run_id": run }))
        .await
        .unwrap_err();
    assert_eq!(err.code, "run_not_steerable", "{err}");
    fx.fake.set_live(
        &session,
        crate::commands::factory::host::SessionLiveness {
            busy: true,
            steerable: true,
            ..Default::default()
        },
    );
    let err = fx
        .call("factory_run_nudge", json!({ "run_id": run }))
        .await
        .unwrap_err();
    assert_eq!(err.code, "run_not_silent", "{err}");
    // An hour on, past the default threshold.
    *fx.oh.runtime().stall.clock.lock().unwrap() =
        Some(chrono::Utc::now() + chrono::Duration::hours(1));
    let v = fx
        .call("factory_run_nudge", json!({ "run_id": run }))
        .await
        .unwrap();
    assert_eq!(v["sent"].as_bool(), Some(true), "{v}");
    ok("factory_run_nudge");

    let err = fx
        .call(
            "factory_review_spawn",
            json!({ "factory_id": f, "task_id": t1 }),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, "task_has_active_run", "{err}");
    ok("factory_review_spawn");

    let v = fx
        .call(
            "factory_run_stop",
            json!({ "run_id": run, "reason": "enough" }),
        )
        .await
        .unwrap();
    assert_eq!(
        (v["run"]["status"].as_str(), v["newly_settled"].as_bool()),
        (Some("stopped"), Some(true))
    );
    let err = fx
        .call("factory_run_stop", json!({ "run_id": fx.lead_run_id }))
        .await
        .unwrap_err();
    assert_eq!(err.code, "invalid", "the lead's run is refused: {err}");
    ok("factory_run_stop");

    let v = fx
        .call(
            "factory_run_resume",
            json!({ "run_id": run, "note": "try again",
                    "blocking_findings": [{ "path": "src/a.rs", "line": 3,
                                            "scenario": "empty input", "fix": "guard it" }] }),
        )
        .await
        .unwrap();
    assert_eq!(
        (
            v["run"]["role_kind"].as_str(),
            v["run"]["parent_run_id"].as_str()
        ),
        (Some("fix"), Some(&*run))
    );
    let (_, prompt, _) = fx.fake.sends().pop().expect("the fix prompt was sent");
    assert!(
        prompt.contains("empty input") && prompt.contains("try again"),
        "{prompt}"
    );
    ok("factory_run_resume");

    let v = fx
        .call(
            "factory_run_report",
            json!({ "factory_id": f, "run_id": run }),
        )
        .await
        .unwrap();
    assert_eq!(
        (v["run_id"].as_str(), v["status"].as_str()),
        (Some(&*run), Some("stopped"))
    );
    ok("factory_run_report");

    let v = fx
        .call("factory_runs", json!({ "factory_id": f, "task_id": t1 }))
        .await
        .unwrap();
    assert_eq!(
        v.as_array().unwrap().len(),
        2,
        "the implement run and its fix round"
    );
    ok("factory_runs");

    let v = fx
        .call("factory_roles", json!({ "factory_id": f }))
        .await
        .unwrap();
    let ids: Vec<&str> = v
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|r| r["id"].as_str())
        .collect();
    assert!(
        ids.contains(&"implement-routine") && !ids.contains(&"lead"),
        "{ids:?}"
    );
    ok("factory_roles");

    let v = fx
        .call(
            "factory_decision_record",
            json!({ "factory_id": f, "text": "Use cookies", "reason": "simpler" }),
        )
        .await
        .unwrap();
    assert_eq!(
        (v["kind"].as_str(), v["seq"].as_i64()),
        (Some("decision"), Some(1))
    );
    assert!(v["body"].as_str().unwrap().ends_with("Reason: simpler"));
    ok("factory_decision_record");

    let v = fx
        .call(
            "factory_owner_action_add",
            json!({ "factory_id": f, "text": "Approve deploy" }),
        )
        .await
        .unwrap();
    assert_eq!(v["kind"], "owner_action");
    let action = v["id"].as_i64().unwrap();
    ok("factory_owner_action_add");

    let v = fx
        .call(
            "factory_owner_action_complete",
            json!({ "factory_id": f, "action_id": action, "note": "done" }),
        )
        .await
        .unwrap();
    assert_eq!(v["kind"], "owner_action_done");
    ok("factory_owner_action_complete");

    let v = fx
        .call(
            "factory_lesson_record",
            json!({ "factory_id": f, "text": "Run fmt first" }),
        )
        .await
        .unwrap();
    assert_eq!(
        (v["kind"].as_str(), v["body"].as_str()),
        (Some("lesson"), Some("Run fmt first"))
    );
    ok("factory_lesson_record");

    let v = fx
        .call("factory_events", json!({ "factory_id": f, "limit": 2 }))
        .await
        .unwrap();
    let page: Vec<i64> = v
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["id"].as_i64().unwrap())
        .collect();
    assert_eq!(page.len(), 2, "no cursor: the newest two, oldest first");
    assert!(page[0] < page[1]);
    let v = fx
        .call(
            "factory_events",
            json!({ "factory_id": f, "after_id": page[0] }),
        )
        .await
        .unwrap();
    assert_eq!(v.as_array().unwrap().len(), 1, "after the cursor");
    assert_eq!(v[0]["id"].as_i64(), Some(page[1]));
    ok("factory_events");

    let v = fx
        .call("factory_usage", json!({ "factory_id": f }))
        .await
        .unwrap();
    assert!(v["spent_usd"].is_number() && v["by_task"].is_array());
    ok("factory_usage");

    // T13's owner review layer answers: t1 is not awaiting approval.
    let err = fx
        .call(
            "factory_task_request_changes",
            json!({ "factory_id": f, "task_id": t1, "note": "add tests" }),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, "not_awaiting_approval", "{err}");
    ok("factory_task_request_changes");

    let v = fx
        .call("factory_insights", json!({ "factory_id": f }))
        .await
        .unwrap();
    assert!(v["by_run"].is_array(), "{v}");
    ok("factory_insights");

    let v = fx.call("factory_overview", json!({})).await.unwrap();
    assert_eq!(v[0]["factory_id"], f.as_str(), "{v}");
    let err = fx
        .call("factory_overview", json!({ "since": "yesterday" }))
        .await
        .unwrap_err();
    assert_eq!(err.code, "invalid");
    ok("factory_overview");

    // T26: the Overview, a task's story and the portfolio, through the
    // same core functions as the Tauri commands.
    let v = fx
        .call("factory_get_overview", json!({ "factory_id": f }))
        .await
        .unwrap();
    assert_eq!(v["factory_id"], f.as_str(), "{v}");
    assert!(
        v["health"]["kind"].is_string() && v["lanes"].is_array(),
        "{v}"
    );
    let direct =
        insights::get_factory_overview_in(&Database::open(&fx.rec.db_path).unwrap(), &f, None)
            .unwrap();
    assert_eq!(
        v["health"]["kind"],
        serde_json::to_value(direct.health.kind).unwrap()
    );
    assert_eq!(
        v["lanes"].as_array().map(Vec::len),
        Some(direct.lanes.len())
    );
    let err = fx
        .call(
            "factory_get_overview",
            json!({ "factory_id": f, "since": "yesterday" }),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, "invalid");
    ok("factory_get_overview");
    let v = fx
        .call("factory_task_story", json!({ "task_id": t1 }))
        .await
        .unwrap();
    assert_eq!(v["task_id"], t1.as_str(), "{v}");
    assert!(
        v["entries"].is_array() && v["loop_rounds"].is_array(),
        "{v}"
    );
    ok("factory_task_story");
    let v = fx.call("factory_portfolio", json!({})).await.unwrap();
    assert_eq!(v["rows"][0]["factory_id"], f.as_str(), "{v}");
    assert!(v["rows"][0]["health"]["kind"].is_string(), "{v}");
    assert!(v["needs_you_total"].is_number(), "{v}");
    ok("factory_portfolio");

    let v = fx
        .call(
            "factory_describe_review_loop",
            json!({ "text": "Use codex and claude to review 3 times, then ask me." }),
        )
        .await
        .unwrap();
    assert_eq!(v["patch"]["review_loop"]["auto_rounds"], 3, "{v}");
    assert_eq!(
        v["patch"]["agents"].as_array().map(Vec::len),
        Some(2),
        "{v}"
    );
    let v = fx
        .call(
            "factory_describe_review_loop",
            json!({ "text": "Use local llama to review.",
                    "catalog": { "backends": [{ "id": "ollama", "label": "Local Llama" }] } }),
        )
        .await
        .unwrap();
    assert_eq!(v["patch"]["agents"][0]["backend_id"], "ollama", "{v}");
    ok("factory_describe_review_loop");

    let v = fx
        .call(
            "factory_task_review_rounds",
            json!({ "factory_id": f, "task_id": fx.t1.id }),
        )
        .await
        .unwrap();
    assert!(v.is_array(), "{v}");
    ok("factory_task_review_rounds");
    let err = fx
        .call(
            "factory_review_loop_answer",
            json!({ "factory_id": f, "task_id": fx.t1.id, "answer": "run_round" }),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, "review_loop_not_waiting", "{err}");
    ok("factory_review_loop_answer");
    let v = fx
        .call(
            "factory_review_loop_override",
            json!({ "factory_id": f, "task_id": fx.t1.id, "review_loop": { "auto_rounds": 2 } }),
        )
        .await
        .unwrap();
    assert_eq!(v["data"]["review_loop"]["auto_rounds"], 2, "{v}");
    let err = fx
        .call(
            "factory_review_loop_override",
            json!({ "factory_id": f, "task_id": fx.t1.id, "review_loop": { "auto_rounds": 99 } }),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, "invalid", "{err}");
    ok("factory_review_loop_override");

    // The fix round is still running: complete and archive both refuse.
    for m in ["factory_complete", "factory_archive"] {
        let err = fx
            .call(m, json!({ "factory_id": f, "archive_workers": false }))
            .await
            .unwrap_err();
        assert_eq!(err.code, "factory_has_active_runs", "{m}: {err}");
    }
    ok("factory_complete");
    ok("factory_archive");

    let v = fx
        .call(
            "factory_link_pr",
            json!({ "factory_id": f, "pr_url": "https://github.com/org/repo/pull/42" }),
        )
        .await
        .unwrap();
    assert_eq!(v["pr_number"], 42);
    assert_eq!(v["pr_url"], "https://github.com/org/repo/pull/42");
    ok("factory_link_pr");

    let err = fx
        .call(
            "factory_create",
            json!({ "repository_id": "nope", "name": "N", "goal": "G" }),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, "not_found", "{err}");
    assert!(err.message.contains("repository"), "{err}");
    ok("factory_create");

    seen.sort();
    let mut all_methods = METHODS.to_vec();
    all_methods.sort();
    assert_eq!(seen, all_methods, "every method is exercised");
}

#[tokio::test]
async fn complete_and_archive_reach_their_layer_once_nothing_runs() {
    let fx = fx();
    let f = fx.factory.id.clone();
    let v = fx
        .call("factory_complete", json!({ "factory_id": f }))
        .await
        .unwrap();
    assert_eq!(v["status"], "completed");
    assert!(
        fx.rec.calls().iter().any(|c| c.starts_with("stop_session")),
        "D28 stops the lead"
    );
    let v = fx
        .call(
            "factory_archive",
            json!({ "factory_id": f, "archive_workers": false }),
        )
        .await
        .unwrap();
    assert_eq!(v["status"], "archived");
}

// ----- unknown ids -----

/// Every method that names a factory, task or run answers an unknown id
/// with `not_found`, and writes nothing.
#[tokio::test]
async fn an_unknown_id_is_not_found_for_every_method() {
    let fx = fx();
    let before = (fx.events(), fx.runs());
    let mut wrong = Vec::new();
    for &method in METHODS {
        // No id to get wrong.
        if matches!(
            method,
            "factory_list"
                | "factory_overview"
                | "factory_describe_review_loop"
                | "factory_portfolio"
        ) {
            continue;
        }
        let (mut params, _) = sample(&fx, method);
        for key in ["factory_id", "task_id", "run_id", "repository_id"] {
            if params.get(key).is_some() {
                params[key] = json!(format!("missing-{key}"));
            }
        }
        match fx.call(method, params).await {
            Err(e) if e.code == "not_found" => {}
            other => wrong.push(format!("{method}: {other:?}")),
        }
    }
    assert!(wrong.is_empty(), "not `not_found`: {wrong:#?}");
    assert_eq!((fx.events(), fx.runs()), before, "nothing written");
    assert!(fx.fake.calls().is_empty(), "no orchestrator host call");
    assert!(
        fx.rec
            .calls()
            .iter()
            .all(|c| c.starts_with("try_begin_create") || c.starts_with("end_create")),
        "only create's slot was touched: {:?}",
        fx.rec.calls()
    );
}

/// Resuming a run here makes its chat the owner's, whoever prompted it.
#[tokio::test]
async fn a_resumed_run_is_the_owners() {
    use crate::commands::remote_work::HOST;
    use claudette::{factory::starter::Starter, remote_work::Work};

    let fx = fx();
    let (mut params, _) = sample(&fx, "factory_run_spawn");
    params["role_id"] = json!("implement-routine");
    let v = fx.call("factory_run_spawn", params).await.unwrap();
    let run = json!({ "run_id": v["run"]["id"] });
    let chat = v["chat_session_id"].as_str().unwrap().to_string();
    fx.call("factory_run_stop", run.clone()).await.unwrap();
    fx.fake.set_idle(&chat);

    let db = Database::open(&fx.rec.db_path).unwrap();
    let phone = Starter::PairedDevice {
        session_id: "phone".into(),
    };
    assert!(db.begin_remote_chat(HOST, &chat, &phone).unwrap());
    db.confirm_remote_chat(HOST, &chat, &phone, false).unwrap();
    let mut resume = run;
    resume["blocking_findings"] = json!([{ "path": "a.rs", "line": 3,
                                           "scenario": "empty input", "fix": "guard it" }]);
    let v = fx.call("factory_run_resume", resume).await.unwrap();
    assert_eq!(v["chat_session_id"].as_str(), Some(&*chat));
    db.request_work_stop(HOST, &Work::Chat(chat), &phone)
        .unwrap();
    assert_eq!(db.requested_stops(HOST).unwrap(), vec![]);
}

// ----- params: one test per method -----

/// Removing any required param (or nulling it) is a clear `invalid` error
/// naming it, and nothing is called or written.
async fn check_required(method: &str) {
    let fx = fx();
    let (params, required) = sample(&fx, method);
    let before = (fx.events(), fx.runs());
    for key in required {
        for broken in [
            {
                let mut p = params.clone();
                p.as_object_mut().unwrap().remove(*key);
                p
            },
            {
                let mut p = params.clone();
                p[*key] = Value::Null;
                p
            },
        ] {
            let err = fx.call(method, broken).await.unwrap_err();
            assert_eq!(err.code, "invalid", "{method} without {key}");
            assert_eq!(err.message, format!("missing `{key}`"), "{method}");
        }
    }
    if !required.is_empty() {
        let err = fx.call(method, Value::Null).await.unwrap_err();
        assert_eq!(
            err.message,
            format!("missing `{}`", required[0]),
            "{method}: null params"
        );
    }
    assert_eq!(
        (fx.events(), fx.runs()),
        before,
        "{method}: nothing written"
    );
    assert!(fx.rec.calls().is_empty(), "{method}: {:?}", fx.rec.calls());
    assert!(fx.fake.calls().is_empty(), "{method}: no orchestrator call");
}

macro_rules! required_params {
    ($($name:ident => $method:literal),+ $(,)?) => {
        $(
            #[tokio::test]
            async fn $name() {
                check_required($method).await;
            }
        )+

        #[test]
        fn every_method_has_a_params_test() {
            let mut covered = vec![$($method),+];
            covered.sort();
            let mut all = METHODS.to_vec();
            all.sort();
            assert_eq!(covered, all);
        }
    };
}

required_params! {
    params_list => "factory_list",
    params_get => "factory_get",
    params_status => "factory_status",
    params_create => "factory_create",
    params_update_settings => "factory_update_settings",
    params_pause => "factory_pause",
    params_resume => "factory_resume",
    params_complete => "factory_complete",
    params_archive => "factory_archive",
    params_task_create => "factory_task_create",
    params_task_update => "factory_task_update",
    params_task_move => "factory_task_move",
    params_task_block => "factory_task_block",
    params_task_restart => "factory_task_restart",
    params_task_link => "factory_task_link",
    params_backlog_reorder => "factory_backlog_reorder",
    params_run_spawn => "factory_run_spawn",
    params_run_resume => "factory_run_resume",
    params_run_stop => "factory_run_stop",
    params_review_spawn => "factory_review_spawn",
    params_run_report => "factory_run_report",
    params_runs => "factory_runs",
    params_roles => "factory_roles",
    params_decision_record => "factory_decision_record",
    params_owner_action_add => "factory_owner_action_add",
    params_owner_action_complete => "factory_owner_action_complete",
    params_lesson_record => "factory_lesson_record",
    params_events => "factory_events",
    params_usage => "factory_usage",
    params_task_request_changes => "factory_task_request_changes",
    params_insights => "factory_insights",
    params_overview => "factory_overview",
    params_run_nudge => "factory_run_nudge",
    params_describe_review_loop => "factory_describe_review_loop",
    params_review_loop_answer => "factory_review_loop_answer",
    params_review_loop_override => "factory_review_loop_override",
    params_task_review_rounds => "factory_task_review_rounds",
    params_get_overview => "factory_get_overview",
    params_task_story => "factory_task_story",
    params_portfolio => "factory_portfolio",
    params_link_pr => "factory_link_pr",
}

#[tokio::test]
async fn a_param_of_the_wrong_type_is_refused_before_any_call() {
    let fx = fx();
    let f = fx.factory.id.clone();
    for (method, params, key) in [
        ("factory_get", json!({ "factory_id": 3 }), "factory_id"),
        (
            "factory_archive",
            json!({ "factory_id": f, "archive_workers": "yes" }),
            "archive_workers",
        ),
        (
            "factory_task_move",
            json!({ "factory_id": f, "task_id": "t", "to": "sideways" }),
            "to",
        ),
        (
            "factory_events",
            json!({ "factory_id": f, "limit": "ten" }),
            "limit",
        ),
        (
            "factory_owner_action_complete",
            json!({ "factory_id": f, "action_id": "one" }),
            "action_id",
        ),
        (
            "factory_task_block",
            json!({ "factory_id": f, "task_id": "t", "reason": 5 }),
            "reason",
        ),
    ] {
        let err = fx.call(method, params).await.unwrap_err();
        assert_eq!(err.code, "invalid", "{method}");
        assert!(
            err.message.starts_with(&format!("invalid `{key}`")),
            "{method}: {err}"
        );
    }
    let err = fx
        .call(
            "factory_run_spawn",
            json!({ "factory_id": f, "task_id": "t", "role_id": "r", "risks": "one" }),
        )
        .await
        .unwrap_err();
    assert!(err.message.starts_with("invalid params"), "{err}");
    assert!(fx.rec.calls().is_empty() && fx.fake.calls().is_empty());
}

#[test]
fn an_error_response_carries_the_code_and_keeps_the_message() {
    let resp = rpc_response(
        json!(7),
        Err(CommandError::new("not_found", "factory f not found")),
    );
    let wire = serde_json::to_value(&resp).unwrap();
    assert_eq!(
        wire,
        json!({ "id": 7, "error": { "code": -1, "message": "factory f not found",
                "data": { "code": "not_found", "message": "factory f not found" } } })
    );
    let ok = serde_json::to_value(rpc_response(json!(8), Ok(json!([1])))).unwrap();
    assert_eq!(ok, json!({ "id": 8, "result": [1] }));
}

// ----- wiring in `ipc.rs` -----

/// The code lines (comment lines dropped) of `fn <name>` in `src`, up to
/// the next top-level item, so a commented-out call does not count.
fn body(src: &str, signature: &str) -> String {
    let code: String = src
        .lines()
        .filter(|l| !l.trim_start().starts_with("//"))
        .map(|l| format!("{l}\n"))
        .collect();
    let start = code
        .find(signature)
        .unwrap_or_else(|| panic!("{signature}"));
    let rest = &code[start..];
    rest[..rest[1..].find("\n}\n").map_or(rest.len(), |i| i + 2)].to_string()
}

#[test]
fn the_body_helper_ignores_commented_out_lines() {
    let src = "fn f() {\n    // call_me();\n    other();\n}\n";
    let b = body(src, "fn f()");
    assert!(!b.contains("call_me") && b.contains("other()"));
}

#[test]
fn the_cli_socket_sends_factory_methods_here_first_and_keeps_their_code() {
    let ipc = include_str!("../../../ipc.rs");
    let dispatch = body(ipc, "async fn dispatch(app: &AppHandle, req: RpcRequest)");
    let ours = dispatch
        .find("factory_ipc::dispatch(app, &req.method, &req.params)")
        .expect("ipc::dispatch routes factory methods here");
    let theirs = dispatch.find("dispatch_method(").expect("then the rest");
    assert!(ours < theirs, "before the string-error path");
    assert!(
        dispatch[ours..theirs].contains("return factory_ipc::rpc_response(id, result)"),
        "with `error.data`"
    );
}

#[test]
fn paired_clients_reach_factory_methods_through_dispatch_method() {
    let ipc = include_str!("../../../ipc.rs");
    let method = body(ipc, "async fn dispatch_method(");
    let ours = method
        .find("factory_ipc::dispatch(app, method, params)")
        .expect("dispatch_method routes factory methods here");
    let matched = method.find("match method").expect("the method match");
    assert!(
        ours < matched,
        "before the method match and its Unknown method arm"
    );
    let remote = body(
        include_str!("../../../remote_host.rs"),
        "async fn dispatch(&self, call: AuthorizedCall)",
    );
    // Paired clients enter through `dispatch_remote`, which fixes the caller
    // (documents, D14) and hands every method to `dispatch_method`.
    assert!(remote.contains("crate::ipc::dispatch_remote(app, method, &params)"));
    let entry = body(ipc, "pub(crate) async fn dispatch_remote(");
    assert!(entry.contains("dispatch_method(app, Caller::PairedRemote, method, params)"));
}

#[test]
fn a_result_that_cannot_be_encoded_is_an_error_not_null() {
    struct Unencodable;
    impl serde::Serialize for Unencodable {
        fn serialize<S: serde::Serializer>(&self, _: S) -> Result<S::Ok, S::Error> {
            Err(serde::ser::Error::custom("nope"))
        }
    }
    let err = to_json(Ok(Unencodable)).unwrap_err();
    assert_eq!(err.code, "internal", "{err}");
    assert_eq!(to_json(Ok(json!([1]))).unwrap(), json!([1]));
    let refused: CmdResult<Value> = Err(CommandError::new("not_found", "x"));
    assert_eq!(to_json(refused).unwrap_err().code, "not_found");
}

// ----- D34: owner-only calls from an agent -----

#[tokio::test]
async fn an_agent_caller_cannot_make_owner_only_calls() {
    let fx = fx();
    let f = fx.factory.id.clone();
    let t = fx.t1.id.clone();
    let before = (fx.events(), fx.runs());
    let owner_only_calls = [
        (
            "factory_owner_action_complete",
            json!({ "factory_id": f, "action_id": 1 }),
        ),
        ("factory_complete", json!({ "factory_id": f })),
        (
            "factory_archive",
            json!({ "factory_id": f, "archive_workers": false }),
        ),
        (
            "factory_task_request_changes",
            json!({ "factory_id": f, "task_id": t, "note": "x" }),
        ),
        (
            "factory_review_loop_answer",
            json!({ "factory_id": f, "task_id": t, "answer": "run_round" }),
        ),
        (
            "factory_review_loop_override",
            json!({ "factory_id": f, "task_id": t, "review_loop": null }),
        ),
        (
            "factory_task_move",
            json!({ "factory_id": f, "task_id": t, "to": "done" }),
        ),
        (
            "factory_update_settings",
            json!({ "factory_id": f, "patch": { "budget_usd": null } }),
        ),
        (
            "factory_update_settings",
            json!({ "factory_id": f, "patch": { "max_workers": 9 } }),
        ),
        (
            "factory_update_settings",
            json!({ "factory_id": f, "patch": { "permissions": {} } }),
        ),
        (
            "factory_update_settings",
            json!({ "factory_id": f, "patch": { "recipe": {} } }),
        ),
    ];
    for (method, mut params) in owner_only_calls {
        params[CALLER_PARAM] = json!("agent-session");
        let err = fx.call(method, params.clone()).await.unwrap_err();
        assert_eq!(
            (err.code.as_str(), err.message.as_str()),
            (OWNER_ONLY, OWNER_ONLY_MESSAGE),
            "{method} {params}"
        );
        // Without the hint (the owner's own terminal) it parses.
        params.as_object_mut().unwrap().remove(CALLER_PARAM);
        assert!(parse(method, &params).unwrap().is_ok(), "{method}");
    }
    assert_eq!((fx.events(), fx.runs()), before, "nothing written");
    assert!(fx.rec.calls().is_empty() && fx.fake.calls().is_empty());
}

#[tokio::test]
async fn an_agent_caller_keeps_everything_else() {
    let fx = fx();
    let f = fx.factory.id.clone();
    let t = fx.t1.id.clone();
    let agent = json!("agent-session");
    for (method, mut params) in [
        ("factory_status", json!({ "factory_id": f })),
        (
            "factory_task_create",
            json!({ "factory_id": f, "title": "t9" }),
        ),
        (
            "factory_task_move",
            json!({ "factory_id": f, "task_id": t, "to": "awaiting_approval" }),
        ),
        (
            "factory_update_settings",
            json!({ "factory_id": f, "patch": { "goal": "G3" } }),
        ),
        (
            "factory_decision_record",
            json!({ "factory_id": f, "text": "d" }),
        ),
        (
            "factory_owner_action_add",
            json!({ "factory_id": f, "text": "approve" }),
        ),
        (
            "factory_task_restart",
            json!({ "factory_id": f, "task_id": t, "reason": "again" }),
        ),
        ("factory_list", json!({})),
    ] {
        params[CALLER_PARAM] = agent.clone();
        match fx.call(method, params).await {
            Err(e) if e.code == OWNER_ONLY => panic!("{method} refused to an agent"),
            _ => {}
        }
    }
    // A blank hint is no hint.
    let p = json!({ "factory_id": f, CALLER_PARAM: " " });
    assert!(parse("factory_complete", &p).unwrap().is_ok());
}

/// The owner's "Request changes" over IPC: the round's ask is closed, the
/// note recorded, the board told and the lead woken (D37, D38).
#[tokio::test]
async fn the_owner_can_request_changes_over_ipc() {
    let fx = fx();
    let f = fx.factory.id.clone();
    let t = fx.t1.id.clone();
    let db = Database::open(&fx.rec.db_path).unwrap();
    for stage in [
        TaskStage::InFlight,
        TaskStage::InReview,
        TaskStage::AwaitingApproval,
    ] {
        state::move_task(&db, &t, stage, None).unwrap();
    }
    let ask = claudette::factory::journal::add_owner_action(&db, &f, Some(&t), "approve").unwrap();
    let v = fx
        .call(
            "factory_task_request_changes",
            json!({ "factory_id": f, "task_id": t, "note": "add tests" }),
        )
        .await
        .unwrap();
    assert_eq!(v["kind"], "note");
    assert_eq!(v["data"]["note"], "add tests");
    assert!(
        claudette::factory::journal::list_open_owner_actions(&db, &f)
            .unwrap()
            .iter()
            .all(|a| a.id != ask.id),
        "the ask is closed"
    );
    let calls = fx.rec.calls();
    assert!(calls.contains(&format!("factory_updated {f}")), "{calls:?}");
    assert!(calls.contains(&format!("wake_lead {f}")), "{calls:?}");
}

// ----- T17 -----

/// D42: `factory task add` from the owner's shell wakes the lead; the same
/// command inside an agent session (the lead's own shell) does not.
#[tokio::test]
async fn a_task_added_over_ipc_wakes_the_lead_unless_an_agent_added_it() {
    let fx = fx();
    let f = fx.factory.id.clone();
    let wakes = |fx: &Fx| {
        fx.rec
            .calls()
            .iter()
            .filter(|c| c.starts_with("wake_lead"))
            .count()
    };
    let pending = |fx: &Fx| {
        claudette::factory::orchestration::pending_wake(
            &Database::open(&fx.rec.db_path).unwrap(),
            &fx.factory.id,
        )
        .unwrap()
        .map_or(0, |b| b.items.len())
    };

    fx.call(
        "factory_task_create",
        json!({ "factory_id": f, "title": "by the lead", CALLER_PARAM: "lead-session" }),
    )
    .await
    .unwrap();
    assert_eq!((wakes(&fx), pending(&fx)), (0, 0));

    let v = fx
        .call(
            "factory_task_create",
            json!({ "factory_id": f, "title": "by the owner" }),
        )
        .await
        .unwrap();
    assert_eq!(v["title"], "by the owner");
    assert_eq!((wakes(&fx), pending(&fx)), (1, 1));
}

#[tokio::test]
async fn a_decision_over_ipc_may_name_a_task_of_its_factory() {
    let fx = fx();
    let f = fx.factory.id.clone();
    let v = fx
        .call(
            "factory_decision_record",
            json!({ "factory_id": f, "text": "Use cookies", "task_id": fx.t1.id }),
        )
        .await
        .unwrap();
    assert_eq!(v["task_id"], json!(fx.t1.id));
    assert_eq!(v["seq"], 1);
    let before = fx.events();
    let err = fx
        .call(
            "factory_decision_record",
            json!({ "factory_id": f, "text": "x", "task_id": "nope" }),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, "not_found", "{err}");
    assert_eq!(fx.events(), before);

    // A real task of ANOTHER factory is refused the same way, and nothing
    // is written to either factory.
    let db = Database::open(&fx.rec.db_path).unwrap();
    db.insert_workspace(&workspace("lead-2")).unwrap();
    let other = state::create_factory(
        &db,
        NewFactory {
            repository_id: "r1".into(),
            lead_workspace_id: "lead-2".into(),
            lead_session_id: None,
            name: "Other".into(),
            goal: "Ship".into(),
            recipe: default_recipe(),
            permissions: Default::default(),
            max_workers: 3,
            budget_usd: None,
            delivery_mode: None,
            integration_branch: None,
        },
    )
    .unwrap();
    let foreign = state::create_task(
        &db,
        NewTask {
            factory_id: other.id.clone(),
            title: "theirs".into(),
            ..Default::default()
        },
    )
    .unwrap();
    let other_events = db.list_factory_events(&other.id).unwrap().len();
    let err = fx
        .call(
            "factory_decision_record",
            json!({ "factory_id": f, "text": "x", "task_id": foreign.id }),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, "not_found", "{err}");
    assert_eq!(fx.events(), before);
    assert_eq!(
        db.list_factory_events(&other.id).unwrap().len(),
        other_events
    );
    // Without a task it is a factory-level decision, as before.
    let v = fx
        .call(
            "factory_decision_record",
            json!({ "factory_id": f, "text": "Another" }),
        )
        .await
        .unwrap();
    assert!(v["task_id"].is_null());
}

// ----- T25: agents propose, the owner creates and first-starts -----

#[tokio::test]
async fn an_agent_caller_cannot_create_a_factory_but_the_owner_can_parse_one() {
    let fx = fx();
    let before = Database::open(&fx.rec.db_path)
        .unwrap()
        .list_factories()
        .unwrap()
        .len();
    let mut params = json!({ "repository_id": "r1", "name": "N", "goal": "G" });
    params[CALLER_PARAM] = json!("agent-session");
    let err = fx.call("factory_create", params.clone()).await.unwrap_err();
    assert_eq!(
        err.code,
        crate::commands::factory::start::AGENT_CANNOT_START
    );
    assert!(err.message.contains("propose_factory"), "{}", err.message);
    assert!(fx.rec.calls().is_empty(), "no workspace, no send");
    let after = Database::open(&fx.rec.db_path)
        .unwrap()
        .list_factories()
        .unwrap()
        .len();
    assert_eq!(before, after);
    // The owner's terminal: unchanged.
    params.as_object_mut().unwrap().remove(CALLER_PARAM);
    assert!(matches!(
        parse("factory_create", &params).unwrap(),
        Ok(Call::Create(_))
    ));
}

#[tokio::test]
async fn an_agent_caller_cannot_first_start_a_draft_but_may_resume_a_paused_factory() {
    let fx = fx();
    let db = Database::open(&fx.rec.db_path).unwrap();
    db.insert_workspace(&workspace("draft-lead")).unwrap();
    let draft_session = db
        .default_session_id_for_workspace("draft-lead")
        .unwrap()
        .unwrap();
    let (draft, _) = claudette::factory::lead::create_draft_factory_with_lead(
        &db,
        NewFactory {
            repository_id: "r1".into(),
            lead_workspace_id: "draft-lead".into(),
            lead_session_id: None,
            name: "Draft".into(),
            goal: "Later".into(),
            recipe: default_recipe(),
            permissions: Default::default(),
            max_workers: 2,
            budget_usd: None,
            delivery_mode: None,
            integration_branch: None,
        },
        vec![],
        NewLeadRun {
            role_id: "lead".into(),
            agent: Default::default(),
            permission: "full".into(),
            chat_session_id: draft_session.clone(),
            choice_reason: None,
        },
        None,
    )
    .unwrap();
    assert!(matches!(
        parse(
            "factory_resume",
            &json!({ "factory_id": draft.id, CALLER_PARAM: "a" })
        )
        .unwrap(),
        Ok(Call::Resume {
            from_agent: true,
            ..
        })
    ));

    let err = fx
        .call(
            "factory_resume",
            json!({ "factory_id": draft.id, CALLER_PARAM: "agent-session" }),
        )
        .await
        .unwrap_err();
    assert_eq!(
        err.code,
        crate::commands::factory::start::AGENT_CANNOT_START
    );
    assert!(fx.rec.calls().is_empty(), "no brief sent");
    assert!(claudette::factory::lead::never_started(&db, &draft.id).unwrap());

    // The owner's terminal starts it: one brief.
    fx.call("factory_resume", json!({ "factory_id": draft.id }))
        .await
        .unwrap();
    let sends: Vec<_> = fx
        .rec
        .calls()
        .into_iter()
        .filter(|c| c.starts_with("send"))
        .collect();
    assert_eq!(sends.len(), 1, "{sends:?}");
    assert!(!claudette::factory::lead::never_started(&db, &draft.id).unwrap());

    // A started factory, paused, may still be resumed by an agent.
    let f = fx.factory.id.clone();
    fx.call("factory_pause", json!({ "factory_id": f }))
        .await
        .unwrap();
    fx.call(
        "factory_resume",
        json!({ "factory_id": f, CALLER_PARAM: "agent-session" }),
    )
    .await
    .unwrap();
    assert_eq!(
        state::get_factory(&db, &f).unwrap().status,
        claudette::model::FactoryStatus::Active
    );
}

#[test]
fn the_setup_and_proposal_methods_are_dispatched_and_advertised() {
    let here = include_str!("../ipc.rs");
    let dispatch = body(here, "pub(crate) async fn dispatch(");
    assert!(
        dispatch.contains("super::start::dispatch(app, &state.db_path, method, params)"),
        "factory dispatch falls through to start::dispatch"
    );
    let caps = body(include_str!("../../../ipc.rs"), "fn capability_methods()");
    assert!(caps.contains(".chain(crate::commands::factory::start::ipc_methods())"));

    // And every advertised method is handled there.
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("claudette.db");
    Database::open(&db_path).unwrap();
    for m in crate::commands::factory::start::ipc_methods() {
        let handled = crate::commands::factory::start::ipc_with(&db_path, m, &json!({}), &|_| {});
        assert!(handled.is_some(), "{m}");
    }
}

#[tokio::test]
async fn factory_link_pr_ipc_method_links_pr_and_extracts_number() {
    let fx = fx();
    let before = fx.events();
    let v = fx
        .call(
            "factory_link_pr",
            json!({
                "factory_id": fx.factory.id,
                "pr_url": "https://github.com/org/repo/pull/91"
            }),
        )
        .await
        .unwrap();
    assert_eq!(v["pr_number"], 91);
    assert_eq!(v["pr_url"], "https://github.com/org/repo/pull/91");
    assert_eq!(fx.events(), before + 1);
}
