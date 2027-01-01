//! The phone's Factories tab over the remote path, against a seeded factory.
//!
//! `TauriRpcHost::dispatch_rpc` needs a running app, so each call here
//! takes the same steps its factory branch does, in order: the role check
//! every remote call passes (`authorize`), the owner-acting wrapper
//! (`as_remote_caller`), the factory IPC handler (`ipc::handle`, which
//! `ipc::dispatch` calls with the app's hosts) and the error mapping
//! (`ipc::rpc_error`). The management host is a recorder in place of the
//! app's, so each decision's side effects (`factory-updated`, waking the
//! lead) are asserted as calls.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Barrier, Mutex};

use claudette::db::Database;
use claudette::factory::journal::add_owner_action;
use claudette::factory::lead::{NewLeadRun, create_factory_with_lead};
use claudette::factory::recipe::default_recipe;
use claudette::factory::runs::{PlanRun, mark_running, plan_run};
use claudette::factory::state::{self, NewFactory, NewTask};
use claudette::model::capabilities::factories::CONTRACT_METHODS;
use claudette::model::{
    AgentStatus, Factory, FactoryEventKind, FactoryTask, RecipeAgent, Repository, RoleKind,
    TaskStage, Workspace, WorkspaceStatus,
};
use claudette::remote_access::{CallerContext, Role, authorize};
use claudette::rpc::RpcError;
use serde_json::{Value, json};

use crate::commands::factory::ipc;
use crate::commands::factory::manage::{
    CmdResult, CommandError, CreateStep, CreatedLeadWorkspace, FactoryHost as ManageHost,
};
use crate::commands::factory::orchestrator::as_remote_caller;
use crate::commands::factory::{FakeHost, TestRunHost};

// ----- hosts -----

/// The app's management host, recording what a call asked of it.
#[derive(Default)]
struct Rec {
    db_path: PathBuf,
    calls: Mutex<Vec<String>>,
}

impl Rec {
    fn log(&self, what: String) {
        self.calls.lock().unwrap().push(what);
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
        _: &claudette::factory::workspace_hold::WorkspaceHold,
        _: &str,
        _: Option<&str>,
    ) -> CmdResult<CreatedLeadWorkspace> {
        Err(CommandError::new("workspace_create_failed", "test host"))
    }
    async fn discard_workspace(&self, _: &str) {}
    async fn send_prompt(
        &self,
        id: &str,
        _: String,
        _: &RecipeAgent,
        _: &str,
    ) -> Result<(), String> {
        self.log(format!("send_prompt {id}"));
        Ok(())
    }
    async fn archive_workspace(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
    async fn stop_session(&self, _: &str) -> Result<(), String> {
        Ok(())
    }
    fn try_begin_create(&self, _: &str) -> bool {
        true
    }
    fn end_create(&self, _: &str) {}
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

// ----- the seeded factory -----

/// The board's "Checkout revamp": five stages, $28.52 of a $60 budget, an
/// approval and a lead's ask waiting on the owner, two runs in flight.
struct Fx {
    dir: tempfile::TempDir,
    rec: Rec,
    oh: TestRunHost,
    _fake: Arc<FakeHost>,
    factory: Factory,
    /// Awaiting approval, with PR #418.
    approve_task: FactoryTask,
    /// The open approval on `approve_task`.
    approval_id: i64,
    /// The lead's question, on no task.
    ask_id: i64,
    /// In review, under the review role's loop: see [`Fx::waiting_round`].
    loop_task: FactoryTask,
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

fn workspace(id: &str, root: &Path) -> Workspace {
    Workspace {
        id: id.into(),
        repository_id: "r1".into(),
        name: id.into(),
        branch_name: format!("claudette/{id}"),
        worktree_path: Some(root.join(id).to_string_lossy().into_owned()),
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

fn turn(message_id: &str, session: &str, cost: f64) -> claudette::model::TurnUsage {
    serde_json::from_value(json!({
        "message_id": message_id,
        "chat_session_id": session,
        "workspace_id": "w1",
        "repository_id": "r1",
        "cost_usd": cost,
        "created_at": chrono::Utc::now().to_rfc3339(),
    }))
    .unwrap()
}

fn fx() -> Fx {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("claudette.db");
    let db = Database::open(&db_path).unwrap();
    db.insert_repository(&repo("r1", &dir.path().to_string_lossy()))
        .unwrap();
    for ws in ["lead", "w1", "w2"] {
        db.insert_workspace(&workspace(ws, dir.path())).unwrap();
    }
    let lead_session = db
        .default_session_id_for_workspace("lead")
        .unwrap()
        .unwrap();
    let titles = [
        "Saved payment methods",
        "Webhook signature check",
        "Address autocomplete",
        "Order history pagination",
        "Receipts",
        "Refunds",
        "Coupons",
    ];
    let (factory, _lead) = create_factory_with_lead(
        &db,
        NewFactory {
            repository_id: "r1".into(),
            lead_workspace_id: "lead".into(),
            lead_session_id: None,
            name: "Checkout revamp".into(),
            goal: "Ship the new checkout".into(),
            recipe: default_recipe(),
            permissions: Default::default(),
            max_workers: 3,
            budget_usd: Some(60.0),
            delivery_mode: None,
            integration_branch: None,
        },
        titles
            .iter()
            .map(|t| NewTask {
                title: t.to_string(),
                ..Default::default()
            })
            .collect(),
        NewLeadRun {
            role_id: "lead".into(),
            agent: RecipeAgent::default(),
            permission: "full".into(),
            chat_session_id: lead_session,
            choice_reason: None,
        },
    )
    .unwrap();
    let task = |title: &str| {
        state::list_tasks(&db, &factory.id)
            .unwrap()
            .into_iter()
            .find(|t| t.title == title)
            .unwrap()
    };

    // Two implement runs in flight, with their role and model.
    for (title, role, model, ws, cost) in [
        (
            "Webhook signature check",
            "implement-risky",
            "claude-opus-5-5",
            "w1",
            20.0,
        ),
        (
            "Address autocomplete",
            "implement-routine",
            "gpt-6.2-sol",
            "w2",
            8.52,
        ),
    ] {
        let run = plan_run(
            &db,
            PlanRun {
                factory_id: factory.id.clone(),
                task_id: Some(task(title).id),
                role_kind: RoleKind::Implement,
                role_id: role.into(),
                agent: RecipeAgent {
                    backend_id: Some("anthropic".into()),
                    model: Some(model.into()),
                    ..Default::default()
                },
                permission: None,
                deadline_at: None,
                choice_reason: None,
                parent_run_id: None,
                case_insensitive_paths: false,
            },
        )
        .unwrap();
        let session = format!("s-{}", run.id);
        mark_running(&db, &run.id, ws, &session).unwrap();
        db.upsert_turn_usage(&turn(&format!("m-{}", run.id), &session, cost))
            .unwrap();
    }
    use TaskStage::{AwaitingApproval, Done, InFlight, InReview};
    for (title, path) in [
        (
            "Saved payment methods",
            &[InFlight, InReview, AwaitingApproval][..],
        ),
        ("Order history pagination", &[InFlight, InReview][..]),
        (
            "Receipts",
            &[InFlight, InReview, AwaitingApproval, Done][..],
        ),
    ] {
        for stage in path {
            state::move_task(&db, &task(title).id, *stage, None).unwrap();
        }
    }
    let approve_task = task("Saved payment methods");
    let loop_task = task("Order history pagination");

    let approval_id = add_owner_action(
        &db,
        &factory.id,
        Some(&approve_task.id),
        "Approve: Saved payment methods",
    )
    .unwrap()
    .id;
    let ask_id = add_owner_action(
        &db,
        &factory.id,
        None,
        "Order history pagination failed review twice. Move to implement-risky (+$1.05)?",
    )
    .unwrap()
    .id;
    let rec = Rec {
        db_path: db_path.clone(),
        ..Default::default()
    };
    crate::commands::factory::lead_ops::link_task_with(
        &rec,
        &factory.id,
        &approve_task.id,
        serde_json::from_value(
            json!({"pr_number": 418, "pr_url": "https://example.invalid/pr/418"}),
        )
        .unwrap(),
    )
    .unwrap();
    rec.calls.lock().unwrap().clear();
    let fake = FakeHost::new(&db_path);
    Fx {
        rec,
        oh: fake.host(),
        _fake: fake,
        factory,
        approve_task,
        approval_id,
        ask_id,
        loop_task,
        dir,
    }
}

impl Fx {
    fn db(&self) -> Database {
        Database::open(&self.rec.db_path).unwrap()
    }

    /// `method` from a paired phone of `role`, as `dispatch_rpc` runs it.
    async fn remote(&self, role: Role, method: &str, params: Value) -> Result<Value, RpcError> {
        remote_with(&self.rec, &self.oh, role, method, params).await
    }

    fn calls(&self) -> Vec<String> {
        self.rec.calls.lock().unwrap().clone()
    }

    fn done_events(&self) -> usize {
        self.db()
            .list_factory_events(&self.factory.id)
            .unwrap()
            .iter()
            .filter(|e| e.kind == FactoryEventKind::OwnerActionDone)
            .count()
    }

    /// Round 1 of `loop_task` resolved at the loop's cap with its ask
    /// open, as the review loop engine writes it. Returns the ask's id.
    fn waiting_round(&self) -> i64 {
        use claudette::factory::review_rounds::{
            self as rounds, REVIEW_LOOP_ASK, REVIEW_ROUND_RESOLVED, RoundOpened,
        };
        let db = self.db();
        let mut factory = db.get_factory(&self.factory.id).unwrap().unwrap();
        for role in &mut factory.recipe.roles {
            if role.kind == RoleKind::Review {
                role.review_loop = Some(Default::default());
            }
        }
        db.update_factory(&factory).unwrap();
        let opened = RoundOpened {
            round: 1,
            role_id: "review".into(),
            loop_on: true,
            ..Default::default()
        };
        let task = &self.loop_task.id;
        let key = rounds::claim_round(&db, &factory.id, task, &opened)
            .unwrap()
            .unwrap();
        db.insert_factory_event(
            &factory.id,
            Some(task),
            Some(&key),
            FactoryEventKind::Note,
            "resolved",
            Some(&json!({
                "event": REVIEW_ROUND_RESOLVED,
                "record": {"round": 1, "counts": true,
                           "step": {"step": "ask_owner", "reason": {"kind": "round_cap", "rounds": 1}}},
                "loop_on": true, "open_blocking": 1,
                // A finding, so the leak test walks the ledger and the
                // finding details too.
                "ledger": [{
                    "id": "F1", "round_raised": 1, "priority": "P1",
                    "category": "correctness", "path": "src/orders/history.rs", "line": 42,
                    "scenario": "page two repeats the last order of page one",
                    "raised_by": ["review"], "outcome": "open",
                }],
            })),
        )
        .unwrap();
        db.insert_factory_event(
            &factory.id,
            Some(task),
            Some(&key),
            FactoryEventKind::OwnerAction,
            "Review loop: 1 round done, 1 blocking finding left",
            Some(&json!({"event": REVIEW_LOOP_ASK, "round": 1})),
        )
        .unwrap()
        .id
    }

    async fn overview(&self) -> Value {
        self.remote(
            Role::Viewer,
            "factory_get_overview",
            json!({"factory_id": self.factory.id}),
        )
        .await
        .unwrap()
    }
}

async fn remote_with(
    rec: &Rec,
    oh: &TestRunHost,
    role: Role,
    method: &str,
    params: Value,
) -> Result<Value, RpcError> {
    let caller = CallerContext::paired_session("s", "phone", role);
    remote_as(rec, oh, caller, method, params).await
}

async fn remote_as(
    rec: &Rec,
    oh: &TestRunHost,
    caller: CallerContext,
    method: &str,
    params: Value,
) -> Result<Value, RpcError> {
    let call = authorize(&caller, method, params).map_err(|e| RpcError {
        code: -1,
        message: e.to_string(),
        data: Some(e.rpc_error()),
    })?;
    as_remote_caller(
        call.caller(),
        ipc::handle(rec, oh, call.method(), call.params()),
    )
    .await
    .unwrap_or_else(|| panic!("{method} is not a factory method"))
    .map_err(ipc::rpc_error)
}

fn code(e: &RpcError) -> &str {
    e.data
        .as_ref()
        .and_then(|d| d["code"].as_str())
        .unwrap_or("")
}

// ----- the board -----

#[tokio::test]
async fn the_list_has_a_row_per_factory_with_its_budget_and_waiting_count() {
    let f = fx();
    let v = f
        .remote(Role::Viewer, "factory_portfolio", json!({}))
        .await
        .unwrap();
    let row = &v["rows"][0];
    assert_eq!(v["rows"].as_array().unwrap().len(), 1, "{v}");
    assert_eq!(row["factory_id"], json!(f.factory.id));
    assert_eq!(row["name"], "Checkout revamp");
    assert_eq!(row["status"], "active");
    assert_eq!(row["budget_usd"], 60.0);
    assert!(
        (row["spent_usd"].as_f64().unwrap() - 28.52).abs() < 1e-9,
        "{row}"
    );
    assert_eq!(row["needs_you"], 2);
    assert_eq!(v["needs_you_total"], 2);
}

#[tokio::test]
async fn lane_counts_come_from_the_overview() {
    let f = fx();
    let v = f.overview().await;
    assert_eq!(
        v["stage_counts"],
        json!({"backlog": 2, "in_flight": 2, "in_review": 1, "awaiting_approval": 1, "done": 1}),
        "{v}"
    );
    assert_eq!(
        (v["done"].as_u64(), v["total"].as_u64()),
        (Some(1), Some(7))
    );
}

#[tokio::test]
async fn the_budget_meter_reads_spent_and_limit() {
    let f = fx();
    let v = f.overview().await;
    assert!(
        (v["spend"]["spent_usd"].as_f64().unwrap() - 28.52).abs() < 1e-9,
        "{v}"
    );
    assert_eq!(v["spend"]["budget_usd"], 60.0);
    assert_eq!(v["spend"]["over_budget"], false);
}

#[tokio::test]
async fn runs_in_flight_carry_their_role_and_model() {
    let f = fx();
    let v = f.overview().await;
    let mut runs: Vec<[&str; 4]> = v["lanes"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|l| l["run"].as_object())
        .map(|r| ["task_title", "role", "role_label", "model"].map(|k| r[k].as_str().unwrap()))
        .collect();
    runs.sort();
    assert_eq!(
        runs,
        [
            [
                "Address autocomplete",
                "implement-routine",
                "Implement (routine)",
                "gpt-6.2-sol"
            ],
            [
                "Webhook signature check",
                "implement-risky",
                "Implement (risky)",
                "claude-opus-5-5"
            ],
        ],
        "{v}"
    );
    for lane in v["lanes"].as_array().unwrap() {
        if let Some(run) = lane["run"].as_object() {
            assert_eq!(run["role_kind"], "implement");
            assert_eq!(run["status"], "running");
            assert!(run["age_seconds"].is_i64());
        }
    }
}

#[tokio::test]
async fn the_owners_decisions_are_listed_with_what_each_button_needs() {
    let f = fx();
    let v = f.overview().await;
    let needs = v["needs_you"].as_array().unwrap();
    let approval = needs.iter().find(|n| n["kind"] == "approval").unwrap();
    assert_eq!(approval["event_id"], json!(f.approval_id));
    assert_eq!(approval["task_id"], json!(f.approve_task.id));
    assert_eq!(approval["pr_number"], 418);
    assert!(approval.get("merge_after_approval").is_some());
    let ask = needs.iter().find(|n| n["kind"] == "action").unwrap();
    assert_eq!(ask["event_id"], json!(f.ask_id));
    assert!(
        ask["summary"]
            .as_str()
            .unwrap()
            .starts_with("Order history pagination failed review twice"),
        "{ask}"
    );
}

// ----- decisions -----

/// "Approve merge": the same call, state change and events as the
/// desktop's button (`complete_factory_owner_action`, which runs
/// `complete_factory_owner_action_with` on the app's host).
#[tokio::test]
async fn approving_completes_the_approval_as_the_desktop_does() {
    let f = fx();
    let v = f
        .remote(
            Role::Owner,
            "factory_owner_action_complete",
            json!({"factory_id": f.factory.id, "action_id": f.approval_id}),
        )
        .await
        .unwrap();
    assert_eq!(v["kind"], "owner_action_done");
    assert_eq!(v["data"]["action_id"], json!(f.approval_id));
    assert_eq!(v["task_id"], json!(f.approve_task.id));
    // The board refreshes, and the lead wakes to merge it (D37).
    let id = &f.factory.id;
    assert_eq!(
        f.calls(),
        [format!("factory_updated {id}"), format!("wake_lead {id}")]
    );
    let o = f.overview().await;
    assert!(
        o["needs_you"]
            .as_array()
            .unwrap()
            .iter()
            .all(|n| n["event_id"] != json!(f.approval_id)),
        "{o}"
    );
}

/// Every answer stores the caller who gave them (`factory::decided_by`), and
/// one given at this machine stores nobody.
#[tokio::test]
async fn an_answer_stores_the_caller_who_gave_it() {
    let f = fx();
    let ask = f.waiting_round();
    let (factory, task) = (&f.factory.id, &f.loop_task.id);
    let scope = Arc::new(claudette::remote_access::scope::Scope::Machine);
    let kim = CallerContext::relay_session("k", "laptop", Role::Owner, scope, "dev", "acct")
        .with_account_identity("FP-KIM", None, false);
    let approve = json!({"factory_id": factory, "action_id": f.approval_id});
    let accept = json!({"factory_id": factory, "task_id": task,
                        "answer": "accept", "ask_action_id": ask});
    for (method, params) in [
        ("factory_owner_action_complete", approve),
        ("factory_review_loop_answer", accept),
    ] {
        remote_as(&f.rec, &f.oh, kim.clone(), method, params)
            .await
            .unwrap();
    }
    let change = json!({"factory_id": factory, "task_id": f.approve_task.id, "note": "tests"});
    let add = json!({"factory_id": factory, "title": "More"});
    for (method, params) in [
        ("factory_task_request_changes", change),
        ("factory_task_create", add),
    ] {
        remote_as(&f.rec, &f.oh, kim.clone(), method, params)
            .await
            .unwrap();
        let last = f.db().list_factory_events(factory).unwrap().pop().unwrap();
        let by = &last.data.as_ref().unwrap()["decided_by"]["author"];
        assert_eq!(by["account_fingerprint"], "FP-KIM", "{method}: {last:?}");
    }
    let here = json!({"factory_id": factory, "action_id": f.ask_id});
    ipc::handle(&f.rec, &f.oh, "factory_owner_action_complete", &here)
        .await
        .unwrap()
        .unwrap();
    let events = f.db().list_factory_events(factory).unwrap();
    let done = events
        .iter()
        .filter(|e| e.kind == FactoryEventKind::OwnerActionDone);
    let by: Vec<Value> = done
        .map(|e| e.data.as_ref().unwrap()["decided_by"]["author"]["account_fingerprint"].clone())
        .collect();
    assert_eq!(by, [json!("FP-KIM"), json!("FP-KIM"), Value::Null]);
}

/// "Escalate" or "No" on a lead's ask: completing the action with the
/// owner's answer as its note, as the desktop's "Add note" does. An ask
/// on no task refreshes the board and wakes nobody.
#[tokio::test]
async fn answering_a_lead_ask_completes_it_with_the_note() {
    let f = fx();
    let v = f
        .remote(
            Role::Owner,
            "factory_owner_action_complete",
            json!({"factory_id": f.factory.id, "action_id": f.ask_id, "note": "Escalate"}),
        )
        .await
        .unwrap();
    assert_eq!(v["kind"], "owner_action_done");
    assert!(v["body"].as_str().unwrap().contains("Escalate"), "{v}");
    assert_eq!(f.calls(), [format!("factory_updated {}", f.factory.id)]);
}

/// A decision from a phone below Owner is refused before the factory is
/// touched: no event, no refresh, no wake.
#[tokio::test]
async fn a_decision_from_below_owner_changes_nothing() {
    let f = fx();
    let before = f.done_events();
    let e = f
        .remote(
            Role::Operator,
            "factory_owner_action_complete",
            json!({"factory_id": f.factory.id, "action_id": f.approval_id}),
        )
        .await
        .unwrap_err();
    assert_eq!(
        e.message,
        "Forbidden: factory_owner_action_complete needs the Owner role; this device is a Operator"
    );
    assert_eq!(f.done_events(), before);
    assert!(f.calls().is_empty());
}

/// A double tap, or a retry after a reconnect, applies the decision once.
/// The second call fails with the pinned "already done" text (the phone
/// sees only the message; `data.code` is `owner_action_already_done`) and
/// writes, refreshes and wakes nothing.
#[tokio::test]
async fn a_second_completion_is_already_decided_and_changes_nothing() {
    let f = fx();
    let params = json!({"factory_id": f.factory.id, "action_id": f.approval_id});
    f.remote(Role::Owner, "factory_owner_action_complete", params.clone())
        .await
        .unwrap();
    let calls = f.calls().len();
    let e = f
        .remote(Role::Owner, "factory_owner_action_complete", params)
        .await
        .unwrap_err();
    assert_eq!(
        e.message,
        format!("owner action {} is already done", f.approval_id)
    );
    assert_eq!(code(&e), "owner_action_already_done");
    assert_eq!(f.done_events(), 1);
    assert_eq!(f.calls().len(), calls);
}

/// Two phones approve at the same moment: one decision is written.
#[test]
fn concurrent_approvals_from_two_phones_apply_once() {
    for _ in 0..5 {
        let f = fx();
        let barrier = Arc::new(Barrier::new(2));
        let results: Vec<Result<Value, RpcError>> = std::thread::scope(|s| {
            let handles: Vec<_> = (0..2)
                .map(|_| {
                    let (f, barrier) = (&f, barrier.clone());
                    s.spawn(move || {
                        let rt = tokio::runtime::Builder::new_current_thread()
                            .build()
                            .unwrap();
                        barrier.wait();
                        rt.block_on(f.remote(
                            Role::Owner,
                            "factory_owner_action_complete",
                            json!({"factory_id": f.factory.id, "action_id": f.approval_id}),
                        ))
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        assert_eq!(
            results.iter().filter(|r| r.is_ok()).count(),
            1,
            "{results:?}"
        );
        let refused = results.iter().find_map(|r| r.as_ref().err()).unwrap();
        assert_eq!(code(refused), "owner_action_already_done", "{refused:?}");
        assert_eq!(f.done_events(), 1);
    }
}

/// A review loop's ask is answered through `factory_review_loop_answer`
/// only: completing it as a plain action is refused and closes nothing,
/// so the phone routes an ask whose `event_id` is the waiting round's
/// `ask_action_id` to the loop's answer.
#[tokio::test]
async fn a_review_loop_ask_is_not_completed_as_a_plain_action() {
    let f = fx();
    use claudette::factory::review_rounds::REVIEW_LOOP_ASK;
    let ask = f
        .db()
        .insert_factory_event(
            &f.factory.id,
            Some(&f.approve_task.id),
            None,
            FactoryEventKind::OwnerAction,
            "Review loop: three rounds",
            Some(
                &json!({"event": REVIEW_LOOP_ASK, "round": 1, "options": ["accept", "take_over"]}),
            ),
        )
        .unwrap()
        .id;
    let e = f
        .remote(
            Role::Owner,
            "factory_owner_action_complete",
            json!({"factory_id": f.factory.id, "action_id": ask}),
        )
        .await
        .unwrap_err();
    assert_eq!(code(&e), "review_loop_ask_needs_answer", "{e:?}");
    assert_eq!(f.done_events(), 0);
}

/// A review loop's ask: the rounds name it, an Owner's answer closes it
/// with the desktop's side effects (`answer_factory_review_loop` runs the
/// same `answer_review_loop_with`), and a second answer is the pinned
/// "not waiting" refusal that writes and announces nothing. Concurrent
/// answers are pinned in core (`concurrent_answers_grant_exactly_one_round`).
#[tokio::test]
async fn answering_a_review_loop_ask_answers_it_once_as_the_desktop_does() {
    let f = fx();
    let ask = f.waiting_round();
    let rounds = f
        .remote(
            Role::Viewer,
            "factory_task_review_rounds",
            json!({"factory_id": f.factory.id, "task_id": f.loop_task.id}),
        )
        .await
        .unwrap();
    let waiting = rounds
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["waiting"] == true)
        .unwrap_or_else(|| panic!("no waiting round: {rounds}"));
    assert_eq!(waiting["ask_action_id"], json!(ask), "{waiting}");
    assert!(
        waiting["options"]
            .as_array()
            .unwrap()
            .contains(&json!("accept")),
        "{waiting}"
    );
    let o = f.overview().await;
    assert!(
        o["needs_you"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["event_id"] == json!(ask) && n["task_id"] == json!(f.loop_task.id)),
        "{o}"
    );

    let params = json!({"factory_id": f.factory.id, "task_id": f.loop_task.id,
                        "answer": "accept", "ask_action_id": ask});
    let v = f
        .remote(Role::Owner, "factory_review_loop_answer", params.clone())
        .await
        .unwrap();
    assert_eq!(v["closed_action_id"], json!(ask), "{v}");
    assert_eq!(
        (v["answer"].as_str(), v["round"].as_u64()),
        (Some("accept"), Some(1))
    );
    let id = &f.factory.id;
    assert_eq!(
        f.calls(),
        [format!("factory_updated {id}"), format!("wake_lead {id}")]
    );

    let e = f
        .remote(Role::Owner, "factory_review_loop_answer", params)
        .await
        .unwrap_err();
    assert_eq!(code(&e), "review_loop_not_waiting");
    assert!(
        e.message
            .ends_with("is not waiting on you: no review round is waiting on an answer"),
        "{e:?}"
    );
    assert_eq!(f.calls().len(), 2);
}

/// A stale card (the round was answered elsewhere and a later one asks
/// now), or a retry after a reconnect, names the ask it saw: the host
/// refuses it with the already-decided text, writes nothing and announces
/// nothing. The later-round case itself is pinned in core
/// (`an_answer_naming_an_earlier_round_is_already_answered_and_writes_nothing`).
#[tokio::test]
async fn an_answer_naming_an_ask_that_is_not_waiting_changes_nothing() {
    let f = fx();
    let ask = f.waiting_round();
    let events = f.db().list_factory_events(&f.factory.id).unwrap().len();
    let stale = f.ask_id;
    for answer in ["run_round", "accept", "take_over"] {
        let e = f
            .remote(
                Role::Owner,
                "factory_review_loop_answer",
                json!({"factory_id": f.factory.id, "task_id": f.loop_task.id,
                       "answer": answer, "ask_action_id": stale}),
            )
            .await
            .unwrap_err();
        assert_eq!(code(&e), "review_loop_not_waiting", "{e:?}");
        assert_eq!(
            e.message,
            format!(
                "the review loop of task {} is not waiting on you: that round was answered already",
                f.loop_task.id
            )
        );
    }
    assert_eq!(
        f.db().list_factory_events(&f.factory.id).unwrap().len(),
        events
    );
    assert!(f.calls().is_empty());
    let o = f.overview().await;
    assert!(
        o["needs_you"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n["event_id"] == json!(ask)),
        "the ask is still open: {o}"
    );
}

/// An answer to a loop with no round waiting (answered from the desktop,
/// or a second tap) is the pinned "not waiting" refusal, never a second
/// answer.
#[tokio::test]
async fn a_review_loop_answer_with_nothing_waiting_is_already_decided() {
    let f = fx();
    let e = f
        .remote(
            Role::Owner,
            "factory_review_loop_answer",
            json!({"factory_id": f.factory.id, "task_id": f.approve_task.id, "answer": "accept"}),
        )
        .await
        .unwrap_err();
    assert_eq!(code(&e), "review_loop_not_waiting");
    assert_eq!(
        e.message,
        format!(
            "the review loop of task {} is not waiting on you: no review round is waiting on an answer",
            f.approve_task.id
        )
    );
    assert!(f.calls().is_empty());
}

/// The other "not waiting" texts the phone reads, pinned at their source:
/// a lost race on one round is already decided; `then: stop` refusing
/// another round is a real failure. Rewording either changes the phone's
/// `isAlreadyDecidedMessage`.
#[test]
fn the_review_loop_refusal_texts_are_pinned() {
    let source = include_str!("../../../../src/factory/review_rounds.rs");
    for text in [
        "no review round is waiting on an answer",
        "that round was answered already",
        "the loop stops after one extra round (then: stop); accept or take it over",
    ] {
        assert!(source.contains(text), "{text}");
    }
    let error = include_str!("../../../../src/factory/error.rs");
    assert!(error.contains("\"the review loop of task {task_id} is not waiting on you: {why}\""));
    assert!(error.contains("\"owner action {action_id} is already done\""));
}

// ----- what the phone may see -----

/// No contract reply carries an absolute host path, a token or the
/// captured environment: the seeded worktrees and repository live under
/// the temp dir, and no string in any reply starts with `/` or a drive.
#[tokio::test]
async fn no_contract_reply_carries_a_host_path() {
    let f = fx();
    f.waiting_round();
    let id = f.factory.id.clone();
    let replies = [
        f.remote(Role::Viewer, "factory_portfolio", json!({}))
            .await
            .unwrap(),
        f.overview().await,
        f.remote(
            Role::Viewer,
            "factory_task_review_rounds",
            json!({"factory_id": id, "task_id": f.loop_task.id}),
        )
        .await
        .unwrap(),
    ];
    assert!(
        !replies[2].as_array().unwrap().is_empty(),
        "no round to check"
    );
    let round = &replies[2][0];
    assert!(
        !round["ledger"].as_array().unwrap().is_empty()
            && !round["finding_details"].as_array().unwrap().is_empty(),
        "no finding to check: {round}"
    );
    let root = f.dir.path().to_string_lossy().into_owned();
    fn strings<'a>(v: &'a Value, out: &mut Vec<&'a str>) {
        match v {
            Value::String(s) => out.push(s),
            Value::Array(a) => a.iter().for_each(|v| strings(v, out)),
            Value::Object(o) => o.values().for_each(|v| strings(v, out)),
            _ => {}
        }
    }
    for reply in &replies {
        let text = reply.to_string();
        assert!(!text.contains(&root), "{text}");
        assert!(!text.contains("worktree_path"), "{text}");
        let mut all = Vec::new();
        strings(reply, &mut all);
        for s in all {
            let drive = s.len() > 2 && s.as_bytes()[1] == b':' && s.as_bytes()[2] == b'\\';
            assert!(
                !s.starts_with('/') && !drive,
                "a path reached the phone: {s}"
            );
            assert!(!s.contains("PATH="), "{s}");
        }
    }
    assert_eq!(
        CONTRACT_METHODS.len(),
        5,
        "a method was added: check its reply here"
    );
}
