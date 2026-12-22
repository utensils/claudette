//! Authorization of the factory tools against a database holding several
//! factories and every kind of caller.

use super::*;
use crate::db::test_support::make_workspace;
use crate::factory::lead::{NewLeadRun, complete_factory_with_lead, create_factory_with_lead};
use crate::factory::runs::{RunOutcome, mark_running, settle_run};
use crate::factory::test_support::{add_task, new_factory, plan_ok, seed};

const LEAD_A: &str = "lead-a";
const LEAD_B: &str = "lead-b";
const WORKER: &str = "worker-a";
const REVIEWER: &str = "reviewer-a";
const SETTLED_WORKER: &str = "worker-done";
const ORDINARY: &str = "plain";
const COMPLETED_LEAD: &str = "lead-c";
const LEAD_TAB: &str = "lead-a-tab2";
const STATUS_COMPLETED_LEAD: &str = "lead-d";
const STATUS_ARCHIVED_LEAD: &str = "lead-e";

/// Every caller kind the spec names, plus two lead look-alikes.
const CALLERS: &[&str] = &[
    LEAD_A,
    LEAD_B,
    WORKER,
    REVIEWER,
    SETTLED_WORKER,
    ORDINARY,
    COMPLETED_LEAD,
    LEAD_TAB,
    STATUS_COMPLETED_LEAD,
    STATUS_ARCHIVED_LEAD,
];

struct Fx {
    db: Database,
    a: Factory,
    b: Factory,
    a1: FactoryTask,
    a2: FactoryTask,
    b1: FactoryTask,
    worker_run: FactoryRun,
    reviewer_run: FactoryRun,
    b_run: FactoryRun,
}

fn factory(db: &Database, lead_ws: &str, session: &str, name: &str) -> Factory {
    let mut new = new_factory(lead_ws);
    new.name = name.into();
    create_factory_with_lead(
        db,
        new,
        Vec::new(),
        NewLeadRun {
            role_id: "lead".into(),
            agent: Default::default(),
            permission: "full".into(),
            chat_session_id: session.into(),
            choice_reason: None,
        },
    )
    .unwrap()
    .0
}

fn worker_report() -> Value {
    worker_report_example()
}

fn fx() -> Fx {
    let db = Database::open_in_memory().unwrap();
    seed(&db);
    for ws in ["lead-b-ws", "lead-c-ws", "lead-d-ws", "lead-e-ws", "wb"] {
        db.insert_workspace(&make_workspace(ws, "r1", ws)).unwrap();
    }
    let a = factory(&db, "lead", LEAD_A, "A");
    let b = factory(&db, "lead-b-ws", LEAD_B, "B");
    let c = factory(&db, "lead-c-ws", COMPLETED_LEAD, "C");
    complete_factory_with_lead(&db, &c.id).unwrap();
    // A factory marked completed while its lead run stays unsettled: only
    // the status check refuses its lead.
    let d = factory(&db, "lead-d-ws", STATUS_COMPLETED_LEAD, "D");
    let e = factory(&db, "lead-e-ws", STATUS_ARCHIVED_LEAD, "E");
    for (f, status) in [(&d, "completed"), (&e, "archived")] {
        db.conn()
            .execute(
                "UPDATE factories SET status = ?2 WHERE id = ?1",
                [f.id.as_str(), status],
            )
            .unwrap();
    }

    let a1 = add_task(&db, &a, "a1");
    let a2 = add_task(&db, &a, "a2");
    let b1 = add_task(&db, &b, "b1");

    // a2: a settled implement run, then a running review of it.
    let done = plan_ok(&db, &a, Some(&a2), RoleKind::Implement);
    mark_running(&db, &done.id, "w2", SETTLED_WORKER).unwrap();
    settle_run(
        &db,
        &done.id,
        RunOutcome::Completed {
            report: Some(worker_report()),
        },
    )
    .unwrap();
    let review = plan_ok(&db, &a, Some(&a2), RoleKind::Review);
    let reviewer_run = mark_running(&db, &review.id, "w2", REVIEWER).unwrap();

    // a1: a running implement run.
    let work = plan_ok(&db, &a, Some(&a1), RoleKind::Implement);
    let worker_run = mark_running(&db, &work.id, "w1", WORKER).unwrap();

    // B: a running implement run of its own.
    let b_work = plan_ok(&db, &b, Some(&b1), RoleKind::Implement);
    let b_run = mark_running(&db, &b_work.id, "wb", "worker-b").unwrap();

    Fx {
        db,
        a,
        b,
        a1,
        a2,
        b1,
        worker_run,
        reviewer_run,
        b_run,
    }
}

impl Fx {
    /// The caller's own task and run, for the example placeholders.
    fn own_ids(&self, caller: &str) -> (String, String) {
        match caller {
            LEAD_B => (self.b1.id.clone(), self.b_run.id.clone()),
            _ => (self.a1.id.clone(), self.worker_run.id.clone()),
        }
    }

    fn rows(&self) -> (i64, i64, i64, i64) {
        let n = |t: &str| crate::factory::test_support::count(&self.db, t);
        (
            n("factories"),
            n("factory_tasks"),
            n("factory_runs"),
            n("factory_events"),
        )
    }
}

/// `example` with `<task_id>` / `<run_id>` replaced.
fn fill(example: &Value, task_id: &str, run_id: &str) -> Value {
    match example {
        Value::String(s) if s == "<task_id>" => json!(task_id),
        Value::String(s) if s == "<run_id>" => json!(run_id),
        Value::Array(items) => {
            Value::Array(items.iter().map(|v| fill(v, task_id, run_id)).collect())
        }
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| (k.clone(), fill(v, task_id, run_id)))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn example(name: &str) -> Value {
    definitions()
        .into_iter()
        .find(|d| d.name == name)
        .unwrap()
        .example
}

fn code(result: ToolResult<FactoryCall>) -> String {
    match result {
        Ok(_) => "ok".into(),
        Err(e) => e.code,
    }
}

// ----- the matrix -----

#[test]
fn every_tool_is_allowed_or_denied_for_every_caller_exactly_as_specified() {
    let fx = fx();
    let before = fx.rows();
    let mut failures = Vec::new();
    for def in definitions() {
        for &caller in CALLERS {
            let (task, run) = fx.own_ids(caller);
            let args = fill(&def.example, &task, &run);
            let want = if def.name == REPORT_SUBMIT {
                if matches!(caller, WORKER | REVIEWER) {
                    "ok"
                } else {
                    codes::NO_ACTIVE_RUN
                }
            } else if matches!(caller, LEAD_A | LEAD_B) {
                "ok"
            } else {
                codes::NOT_A_FACTORY_LEAD
            };
            let got = code(authorize(&fx.db, caller, def.name, args));
            if got != want {
                failures.push(format!("{} as {caller}: want {want}, got {got}", def.name));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert_eq!(fx.rows(), before, "authorization writes nothing");
}

#[test]
fn a_lead_gets_its_own_factory_whatever_the_arguments_say() {
    let fx = fx();
    for (session, factory) in [(LEAD_A, &fx.a), (LEAD_B, &fx.b)] {
        let call = authorize(&fx.db, session, FACTORY_STATUS, json!({})).unwrap();
        assert_eq!(
            call,
            FactoryCall::Status {
                factory_id: factory.id.clone()
            }
        );
    }
    // A factory id argument is refused, not ignored.
    for tool in [FACTORY_STATUS, TASK_CREATE, ROLES, DECISION_RECORD] {
        let mut args = example(tool);
        args["factory_id"] = json!(fx.b.id);
        let err = authorize(&fx.db, LEAD_A, tool, args).unwrap_err();
        assert_eq!(err.code, "invalid", "{tool}: {err}");
        assert!(err.message.contains("factory_id"), "{err}");
    }
    let call = authorize(&fx.db, LEAD_A, TASK_CREATE, example(TASK_CREATE)).unwrap();
    let FactoryCall::TaskCreate { task } = call else {
        panic!("{call:?}")
    };
    assert_eq!(task.factory_id, fx.a.id);
}

#[test]
fn a_lead_of_a_never_reaches_anything_of_b() {
    let fx = fx();
    let before = fx.rows();
    let b_task = fx.b1.id.as_str();
    let b_run = fx.b_run.id.as_str();
    let a_task = fx.a1.id.as_str();
    let cases: Vec<(&str, Value, &str)> = vec![
        (
            TASK_UPDATE,
            json!({ "task_id": b_task, "spec": "x" }),
            b_task,
        ),
        (
            TASK_UPDATE,
            json!({ "task_id": a_task, "depends_on": [b_task] }),
            b_task,
        ),
        (
            TASK_CREATE,
            json!({ "title": "t", "depends_on": [b_task] }),
            b_task,
        ),
        (
            RUN_SPAWN,
            json!({ "task_id": b_task, "role_id": "implement" }),
            b_task,
        ),
        (REVIEW_SPAWN, json!({ "task_id": b_task }), b_task),
        (RUN_RESUME, json!({ "run_id": b_run }), b_run),
        (RUN_STOP, json!({ "run_id": b_run }), b_run),
        (
            OWNER_ACTION_ADD,
            json!({ "text": "approve", "task_id": b_task }),
            b_task,
        ),
        (RUN_REPORT, json!({ "run_id": b_run }), b_run),
        (
            TASK_RESTART,
            json!({ "task_id": b_task, "reason": "again" }),
            b_task,
        ),
        // B's lead run is a run of B too.
        (RUN_STOP, json!({ "run_id": b_lead_run(&fx).id }), ""),
    ];
    for (tool, args, foreign) in cases {
        let err = authorize(&fx.db, LEAD_A, tool, args.clone()).unwrap_err();
        assert_eq!(err.code, "not_found", "{tool} {args}: {err}");
        // Indistinguishable from an id that does not exist.
        if !foreign.is_empty() {
            let missing = args.to_string().replace(foreign, "no-such-id");
            let missing: Value = serde_json::from_str(&missing).unwrap();
            let err_missing = authorize(&fx.db, LEAD_A, tool, missing).unwrap_err();
            assert_eq!(
                err.message.replace(foreign, "ID"),
                err_missing.message.replace("no-such-id", "ID"),
                "{tool}"
            );
        }
    }
    assert_eq!(fx.rows(), before);
}

fn b_lead_run(fx: &Fx) -> FactoryRun {
    runs::run_for_session(&fx.db, LEAD_B).unwrap().unwrap()
}

/// While paused the lead keeps every tool: reads, task edits, decisions
/// and owner actions work, and the core refuses new runs when they are
/// executed (pinned in the app tests), not authorization.
#[test]
fn the_lead_of_a_paused_factory_keeps_every_tool() {
    let fx = fx();
    state::pause_factory(&fx.db, &fx.a.id).unwrap();
    assert!(matches!(caller(&fx.db, LEAD_A).unwrap(), Caller::Lead(_)));
    let (task, run) = fx.own_ids(LEAD_A);
    for tool in LEAD_TOOLS {
        let args = fill(&example(tool), &task, &run);
        assert!(
            authorize(&fx.db, LEAD_A, tool, args).is_ok(),
            "{tool} while paused"
        );
    }
    let listed: Vec<Value> = listing(&fx.db, LEAD_A).unwrap();
    assert_eq!(listed.len(), LEAD_TOOLS.len());
}

#[test]
fn the_caller_is_the_session_not_its_workspace() {
    let fx = fx();
    // Another tab in the lead's workspace, and the lead workspace's id used
    // as a session id, are ordinary sessions.
    for session in [LEAD_TAB, "lead", fx.a.lead_workspace_id.as_str()] {
        assert_eq!(caller(&fx.db, session).unwrap(), Caller::Other, "{session}");
    }
    assert!(matches!(caller(&fx.db, LEAD_A).unwrap(), Caller::Lead(f) if f.id == fx.a.id));
    assert!(matches!(caller(&fx.db, WORKER).unwrap(), Caller::Run(r) if r.id == fx.worker_run.id));
    assert!(
        matches!(caller(&fx.db, REVIEWER).unwrap(), Caller::Run(r) if r.id == fx.reviewer_run.id)
    );
}

// ----- report_submit -----

#[test]
fn report_submit_is_bound_to_the_calling_session() {
    let fx = fx();
    for session in [WORKER, REVIEWER] {
        let call = authorize(&fx.db, session, REPORT_SUBMIT, example(REPORT_SUBMIT)).unwrap();
        assert_eq!(
            call,
            FactoryCall::ReportSubmit {
                chat_session_id: session.into(),
                report: worker_report(),
            }
        );
    }
    // A run id or session id argument is refused.
    for extra in ["run_id", "chat_session_id"] {
        let mut args = example(REPORT_SUBMIT);
        args[extra] = json!(fx.reviewer_run.id);
        let err = authorize(&fx.db, WORKER, REPORT_SUBMIT, args).unwrap_err();
        assert_eq!(err.code, "invalid", "{err}");
    }
    // A lead has no report to submit.
    let err = authorize(&fx.db, LEAD_A, REPORT_SUBMIT, example(REPORT_SUBMIT)).unwrap_err();
    assert_eq!(err.code, codes::NO_ACTIVE_RUN);
}

#[test]
fn report_submit_accepts_the_report_as_a_json_string() {
    let fx = fx();
    let text = worker_report().to_string();
    let call = authorize(&fx.db, WORKER, REPORT_SUBMIT, json!({ "report": text })).unwrap();
    assert_eq!(
        call,
        FactoryCall::ReportSubmit {
            chat_session_id: WORKER.into(),
            report: worker_report(),
        }
    );
    let err = authorize(
        &fx.db,
        WORKER,
        REPORT_SUBMIT,
        json!({ "report": "not json" }),
    )
    .unwrap_err();
    assert_eq!(err.code, "invalid");
}

// ----- task_update -----

#[test]
fn task_update_splits_its_fields_into_the_calls_they_need() {
    let fx = fx();
    let call = authorize(
        &fx.db,
        LEAD_A,
        TASK_UPDATE,
        json!({
            "task_id": fx.a2.id,
            "spec": "s",
            "pr_url": "https://example.test/pull/3",
            "blocked_reason": "waiting",
            "stage": "awaiting_approval",
            "stage_reason": "checked"
        }),
    )
    .unwrap();
    assert_eq!(
        call,
        FactoryCall::TaskUpdate {
            factory_id: fx.a.id.clone(),
            task_id: fx.a2.id.clone(),
            patch: Some(TaskPatch {
                spec: Some("s".into()),
                ..Default::default()
            }),
            link: Some(TaskLink {
                pr_url: Some("https://example.test/pull/3".into()),
                ..Default::default()
            }),
            blocked: Some(Some("waiting".into())),
            stage: Some((TaskStage::AwaitingApproval, Some("checked".into()))),
        }
    );
    let call = authorize(
        &fx.db,
        LEAD_A,
        TASK_UPDATE,
        json!({ "task_id": fx.a2.id, "unblock": true }),
    )
    .unwrap();
    assert!(matches!(
        call,
        FactoryCall::TaskUpdate {
            blocked: Some(None),
            patch: None,
            link: None,
            stage: None,
            ..
        }
    ));
    for bad in [
        json!({ "task_id": fx.a2.id }),
        json!({ "task_id": fx.a2.id, "blocked_reason": "x", "unblock": true }),
        json!({ "task_id": fx.a2.id, "stage_reason": "why" }),
        json!({ "task_id": fx.a2.id, "stage": "shipped" }),
    ] {
        let err = authorize(&fx.db, LEAD_A, TASK_UPDATE, bad.clone()).unwrap_err();
        assert_eq!(err.code, "invalid", "{bad}: {err}");
    }
}

// ----- listing -----

#[test]
fn each_caller_lists_only_the_tools_it_can_use() {
    let fx = fx();
    let names = |session: &str| -> Vec<String> {
        listing(&fx.db, session)
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(names(LEAD_A), LEAD_TOOLS);
    assert_eq!(names(WORKER), RUN_TOOLS);
    assert_eq!(names(REVIEWER), RUN_TOOLS);
    // A session that had a run keeps report_submit listed: its process may
    // be reused for a fix round. Calling it still needs an unsettled run.
    assert_eq!(names(SETTLED_WORKER), RUN_TOOLS);
    assert_eq!(
        code(authorize(
            &fx.db,
            SETTLED_WORKER,
            REPORT_SUBMIT,
            example(REPORT_SUBMIT)
        )),
        codes::NO_ACTIVE_RUN
    );
    for session in [
        ORDINARY,
        COMPLETED_LEAD,
        LEAD_TAB,
        STATUS_COMPLETED_LEAD,
        STATUS_ARCHIVED_LEAD,
    ] {
        assert!(names(session).is_empty(), "{session}");
    }
    // `tools_for` is what a caller may use right now.
    assert!(tools_for(&caller(&fx.db, SETTLED_WORKER).unwrap()).is_empty());
}

// ----- D32: done needs the owner's approval of the current round -----

fn awaiting(fx: &Fx, title: &str) -> FactoryTask {
    let t = add_task(&fx.db, &fx.a, title);
    for stage in [
        TaskStage::InFlight,
        TaskStage::InReview,
        TaskStage::AwaitingApproval,
    ] {
        state::move_task(&fx.db, &t.id, stage, None).unwrap();
    }
    t
}

fn done_args(t: &FactoryTask) -> Value {
    json!({ "task_id": t.id, "stage": "done" })
}

#[test]
fn done_is_refused_until_the_owner_approves_the_current_round() {
    use crate::factory::journal::{add_owner_action, complete_owner_action};
    let fx = fx();
    let t = awaiting(&fx, "t");
    let refusal = |fx: &Fx| authorize(&fx.db, LEAD_A, TASK_UPDATE, done_args(&t)).unwrap_err();

    let err = refusal(&fx);
    assert_eq!(err.code, codes::APPROVAL_REQUIRED);
    assert!(err.message.contains("owner_action_add"), "{err}");

    // A completed approval of another task does not count.
    let other = add_owner_action(&fx.db, &fx.a.id, Some(&fx.a1.id), "approve a1").unwrap();
    complete_owner_action(&fx.db, &fx.a.id, other.id, "ok").unwrap();
    assert_eq!(refusal(&fx).code, codes::APPROVAL_REQUIRED);

    // Open: refused, naming the open action.
    let ask = add_owner_action(&fx.db, &fx.a.id, Some(&t.id), "approve t").unwrap();
    let err = refusal(&fx);
    assert_eq!(err.code, codes::APPROVAL_REQUIRED);
    let open = format!("owner action {} is still open", ask.id);
    assert!(err.message.contains(&open), "{err}");

    complete_owner_action(&fx.db, &fx.a.id, ask.id, "ok").unwrap();
    assert!(authorize(&fx.db, LEAD_A, TASK_UPDATE, done_args(&t)).is_ok());

    // D38: the owner then asks for changes, which withdraws the approval.
    crate::factory::owner_review::request_task_changes(&fx.db, &fx.a.id, &t.id, "add tests")
        .unwrap();
    let err = refusal(&fx);
    assert_eq!(err.code, codes::APPROVAL_REQUIRED);
    assert!(err.message.contains("requested changes"), "{err}");
    // A new ask, completed: approved again.
    let again = add_owner_action(&fx.db, &fx.a.id, Some(&t.id), "approve t again").unwrap();
    complete_owner_action(&fx.db, &fx.a.id, again.id, "ok").unwrap();
    assert!(authorize(&fx.db, LEAD_A, TASK_UPDATE, done_args(&t)).is_ok());

    // Reopened and brought back: the old approval no longer counts.
    for stage in ["in_flight", "in_review", "awaiting_approval"] {
        let call = authorize(
            &fx.db,
            LEAD_A,
            TASK_UPDATE,
            json!({ "task_id": t.id, "stage": stage }),
        )
        .unwrap();
        assert!(
            matches!(call, FactoryCall::TaskUpdate { .. }),
            "{stage}: not gated"
        );
        state::move_task(&fx.db, &t.id, stage.parse().unwrap(), None).unwrap();
    }
    assert_eq!(refusal(&fx).code, codes::APPROVAL_REQUIRED);
}

#[test]
fn an_approval_given_before_the_task_awaits_approval_does_not_count() {
    use crate::factory::journal::{add_owner_action, complete_owner_action};
    let fx = fx();
    let t = add_task(&fx.db, &fx.a, "early");
    let early = add_owner_action(&fx.db, &fx.a.id, Some(&t.id), "approve early").unwrap();
    complete_owner_action(&fx.db, &fx.a.id, early.id, "ok").unwrap();
    for stage in [
        TaskStage::InFlight,
        TaskStage::InReview,
        TaskStage::AwaitingApproval,
    ] {
        state::move_task(&fx.db, &t.id, stage, None).unwrap();
    }
    let err = authorize(&fx.db, LEAD_A, TASK_UPDATE, done_args(&t)).unwrap_err();
    assert_eq!(err.code, codes::APPROVAL_REQUIRED);
}

/// `auto_approve_tasks` is the owner's standing approval of a round the
/// state machine saw pass review (its `auto_approved` note), not of
/// whatever the lead walks to `awaiting_approval` itself.
#[test]
fn auto_approve_finishes_only_a_round_the_state_machine_approved() {
    use crate::factory::state_machine::record_auto_approved;
    let fx = fx();
    let mut a = fx.a.clone();
    a.permissions.auto_approve_tasks = true;
    fx.db.update_factory(&a).unwrap();
    let t = awaiting(&fx, "walked by the lead");

    let err = authorize(&fx.db, LEAD_A, TASK_UPDATE, done_args(&t)).unwrap_err();
    assert_eq!(err.code, codes::APPROVAL_REQUIRED);
    assert!(err.message.contains("owner_action_add"), "{err}");

    record_auto_approved(&fx.db, &a.id, &t.id, "round-1").unwrap();
    assert!(authorize(&fx.db, LEAD_A, TASK_UPDATE, done_args(&t)).is_ok());
}

#[test]
fn unknown_tools_are_refused_before_anything_is_read() {
    let db = Database::open_in_memory().unwrap();
    // No tables are needed to refuse an unknown name.
    let err = authorize(&db, "s", "send_to_user", json!({})).unwrap_err();
    assert_eq!(err.code, codes::UNKNOWN_TOOL);
}

// ----- schemas and names -----

#[test]
fn every_documented_example_matches_its_schema() {
    let mut examples: Vec<(&str, Value)> = definitions()
        .into_iter()
        .map(|d| (d.name, d.example.clone()))
        .collect();
    examples.push((REPORT_SUBMIT, reviewer_report_submit_example()));
    for (name, example) in examples {
        let def = definitions().into_iter().find(|d| d.name == name).unwrap();
        let schema = &def.input_schema;
        assert_eq!(schema["type"], "object", "{name}");
        assert!(schema.get("additionalProperties").is_none(), "{name}");
        let props = schema["properties"].as_object().unwrap();
        let args = example.as_object().unwrap();
        for key in args.keys() {
            assert!(
                props.contains_key(key),
                "{name}: example key {key} not in schema"
            );
        }
        for req in schema["required"].as_array().unwrap() {
            assert!(
                args.contains_key(req.as_str().unwrap()),
                "{name}: missing {req}"
            );
        }
        for (key, prop) in props {
            assert!(
                prop["type"].is_string(),
                "{name}.{key}: one plain type per field"
            );
        }
        assert!(
            def.description.len() > 40,
            "{name}: describe it for an agent"
        );
    }
    let names: Vec<&str> = definitions().iter().map(|d| d.name).collect();
    let expected: Vec<&str> = LEAD_TOOLS.iter().chain(RUN_TOOLS).copied().collect();
    assert_eq!(names, expected);
    let unique: std::collections::HashSet<&str> = names.iter().copied().collect();
    assert_eq!(unique.len(), names.len(), "names are unique");
}

#[test]
fn the_reviewer_example_reaches_a_reviewer() {
    let fx = fx();
    let call = authorize(
        &fx.db,
        REVIEWER,
        REPORT_SUBMIT,
        reviewer_report_submit_example(),
    )
    .unwrap();
    assert!(matches!(call, FactoryCall::ReportSubmit { .. }));
}

#[test]
fn tool_names_match_the_review_allow_list_and_the_briefs() {
    let qualified = format!(
        "mcp__{}__{}",
        crate::agent_mcp::server::SERVER_NAME,
        REPORT_SUBMIT
    );
    let review = crate::permissions::tools_for_level("review");
    assert!(review.contains(&qualified), "{review:?}");
    for tool in LEAD_TOOLS {
        let lead_tool = format!("mcp__claudette__{tool}");
        assert!(
            !review.contains(&lead_tool),
            "{tool} is not a reviewer tool"
        );
    }

    let lead = crate::factory::briefs::LEAD;
    for tool in LEAD_TOOLS {
        assert!(
            lead.contains(&format!("`{tool}`")),
            "lead.md does not name `{tool}`"
        );
    }
    assert!(!lead.contains(&format!("`{REPORT_SUBMIT}`")));
    // The built-in briefs as agents receive them (report instructions
    // appended).
    for brief in ["worker", "reviewer", "resume", "merge-reviews"] {
        let text = crate::factory::briefs::builtin_brief(brief).unwrap();
        assert!(text.contains(&format!("`{REPORT_SUBMIT}`")), "{brief}");
        assert!(text.contains("`report` argument"), "{brief}");
    }
}

#[test]
fn error_codes_do_not_collide_with_core_codes() {
    for code in codes::ALL {
        assert!(!FactoryError::CODES.contains(code), "{code}");
    }
    let err = ToolError::new(codes::NO_ACTIVE_RUN, "m");
    let v: Value = serde_json::from_str(&err.to_json_string()).unwrap();
    assert_eq!(v, json!({ "code": "no_active_run", "message": "m" }));
}

#[test]
fn a_decision_may_name_a_task_of_the_callers_factory_only() {
    let fx = fx();
    let args = |task: &FactoryTask| json!({ "text": "Use commas", "task_id": task.id });
    assert_eq!(
        authorize(&fx.db, LEAD_A, DECISION_RECORD, args(&fx.a1)).unwrap(),
        FactoryCall::DecisionRecord {
            factory_id: fx.a.id.clone(),
            task_id: Some(fx.a1.id.clone()),
            text: "Use commas".into(),
            reason: None,
        }
    );
    // Another factory's task reads exactly like a missing one.
    for (args, id) in [
        (args(&fx.b1), fx.b1.id.as_str()),
        (json!({ "text": "x", "task_id": "nope" }), "nope"),
    ] {
        let err = authorize(&fx.db, LEAD_A, DECISION_RECORD, args).unwrap_err();
        assert_eq!(err.code, "not_found", "{err}");
        assert!(err.message.contains(id), "{err}");
    }
    assert!(matches!(
        authorize(&fx.db, LEAD_A, DECISION_RECORD, json!({ "text": "x" })).unwrap(),
        FactoryCall::DecisionRecord { task_id: None, .. }
    ));
}

#[test]
fn run_pending_requests_and_run_respond_authorization_and_review_ceiling() {
    let fx = fx();
    let lead_run = crate::factory::runs::run_for_session(&fx.db, LEAD_A)
        .unwrap()
        .unwrap();

    // Omitting run_id lists across all subagent runs in the lead's factory.
    assert_eq!(
        authorize(&fx.db, LEAD_A, RUN_PENDING_REQUESTS, json!({})).unwrap(),
        FactoryCall::RunPendingRequests {
            factory_id: fx.a.id.clone(),
            run_id: None,
        }
    );
    // Passing own subagent run_id works.
    assert_eq!(
        authorize(
            &fx.db,
            LEAD_A,
            RUN_PENDING_REQUESTS,
            json!({ "run_id": fx.worker_run.id })
        )
        .unwrap(),
        FactoryCall::RunPendingRequests {
            factory_id: fx.a.id.clone(),
            run_id: Some(fx.worker_run.id.clone()),
        }
    );
    // Lead's own run_id is refused; another factory's run_id is not_found.
    assert_eq!(
        authorize(
            &fx.db,
            LEAD_A,
            RUN_PENDING_REQUESTS,
            json!({ "run_id": lead_run.id })
        )
        .unwrap_err()
        .code,
        "invalid"
    );
    assert_eq!(
        authorize(
            &fx.db,
            LEAD_A,
            RUN_PENDING_REQUESTS,
            json!({ "run_id": fx.b_run.id })
        )
        .unwrap_err()
        .code,
        "not_found"
    );

    // Subagent callers cannot call either tool.
    for caller in [WORKER, REVIEWER, ORDINARY] {
        assert_eq!(
            authorize(&fx.db, caller, RUN_PENDING_REQUESTS, json!({}))
                .unwrap_err()
                .code,
            codes::NOT_A_FACTORY_LEAD
        );
        assert_eq!(
            authorize(
                &fx.db,
                caller,
                RUN_RESPOND,
                json!({ "run_id": fx.worker_run.id, "request_id": "r1", "approved": true })
            )
            .unwrap_err()
            .code,
            codes::NOT_A_FACTORY_LEAD
        );
    }

    // run_respond validates lead's own run, cross-factory run, answers xor approved.
    assert_eq!(
        authorize(
            &fx.db,
            LEAD_A,
            RUN_RESPOND,
            json!({ "run_id": lead_run.id, "request_id": "r1", "approved": true })
        )
        .unwrap_err()
        .code,
        "invalid"
    );
    assert_eq!(
        authorize(
            &fx.db,
            LEAD_A,
            RUN_RESPOND,
            json!({ "run_id": fx.b_run.id, "request_id": "r1", "approved": true })
        )
        .unwrap_err()
        .code,
        "not_found"
    );
    assert_eq!(
        authorize(
            &fx.db,
            LEAD_A,
            RUN_RESPOND,
            json!({ "run_id": fx.worker_run.id, "request_id": "r1" })
        )
        .unwrap_err()
        .code,
        "invalid"
    );
    assert_eq!(
        authorize(
            &fx.db,
            LEAD_A,
            RUN_RESPOND,
            json!({
                "run_id": fx.worker_run.id,
                "request_id": "r1",
                "approved": true,
                "answers": { "q": "a" }
            })
        )
        .unwrap_err()
        .code,
        "invalid"
    );

    // Review ceiling: approving a Review run is ALWAYS refused.
    assert_eq!(
        authorize(
            &fx.db,
            LEAD_A,
            RUN_RESPOND,
            json!({ "run_id": fx.reviewer_run.id, "request_id": "r1", "approved": true })
        )
        .unwrap_err()
        .code,
        codes::REVIEW_PERMISSION_CEILING
    );
    // Denying or answering a question for a Review run IS allowed.
    assert!(
        authorize(
            &fx.db,
            LEAD_A,
            RUN_RESPOND,
            json!({
                "run_id": fx.reviewer_run.id,
                "request_id": "r1",
                "approved": false,
                "note": "Stay read-only."
            })
        )
        .is_ok()
    );
    assert!(
        authorize(
            &fx.db,
            LEAD_A,
            RUN_RESPOND,
            json!({
                "run_id": fx.reviewer_run.id,
                "request_id": "r1",
                "answers": { "Focus on auth?": "Yes" }
            })
        )
        .is_ok()
    );

    // Worker run allows approved: true as well.
    assert!(
        authorize(
            &fx.db,
            LEAD_A,
            RUN_RESPOND,
            json!({ "run_id": fx.worker_run.id, "request_id": "r1", "approved": true })
        )
        .is_ok()
    );
}

#[test]
fn factory_link_pr_authorization_and_validation() {
    let fx = fx();
    // Non-lead callers are refused.
    assert_eq!(
        authorize(
            &fx.db,
            WORKER,
            FACTORY_LINK_PR,
            json!({ "pr_url": "https://github.com/org/repo/pull/10" })
        )
        .unwrap_err()
        .code,
        codes::NOT_A_FACTORY_LEAD
    );
    // Lead can link by URL alone, number alone, or both.
    assert_eq!(
        authorize(
            &fx.db,
            LEAD_A,
            FACTORY_LINK_PR,
            json!({ "pr_url": "https://github.com/org/repo/pull/10" })
        )
        .unwrap(),
        FactoryCall::FactoryLinkPr {
            factory_id: fx.a.id.clone(),
            pr_number: None,
            pr_url: Some("https://github.com/org/repo/pull/10".into()),
        }
    );
    assert_eq!(
        authorize(&fx.db, LEAD_A, FACTORY_LINK_PR, json!({ "pr_number": 10 })).unwrap(),
        FactoryCall::FactoryLinkPr {
            factory_id: fx.a.id.clone(),
            pr_number: Some(10),
            pr_url: None,
        }
    );
    // Empty args, unknown fields, bad URL, and non-positive PR number are refused.
    for bad in [
        json!({}),
        json!({ "pr_url": "https://github.com/org/repo/pull/10", "factory_id": fx.b.id }),
        json!({ "pr_url": "http://github.com/org/repo/pull/10" }),
        json!({ "pr_url": "   " }),
        json!({ "pr_number": 0 }),
    ] {
        assert_eq!(
            authorize(&fx.db, LEAD_A, FACTORY_LINK_PR, bad.clone())
                .unwrap_err()
                .code,
            "invalid",
            "{bad}"
        );
    }
}

#[test]
fn factory_tools_tolerate_null_optionals_and_stringified_blocking_findings() {
    let fx = fx();

    // Explicit `null` for optional fields on `task_create`, `run_spawn`, `review_spawn`.
    let created = authorize(
        &fx.db,
        LEAD_A,
        TASK_CREATE,
        json!({
            "title": "Clean up logs",
            "spec": null,
            "acceptance": null,
            "out_of_scope": null,
            "risk": null,
            "depends_on": null,
            "hot_files": null
        }),
    )
    .unwrap();
    assert!(matches!(created, FactoryCall::TaskCreate { .. }));

    let spawned = authorize(
        &fx.db,
        LEAD_A,
        RUN_SPAWN,
        json!({
            "task_id": fx.a1.id,
            "role_id": "implement-routine",
            "choice_reason": null,
            "risks": null,
            "decided": null
        }),
    )
    .unwrap();
    assert!(matches!(spawned, FactoryCall::RunSpawn { .. }));

    let reviewed = authorize(
        &fx.db,
        LEAD_A,
        REVIEW_SPAWN,
        json!({
            "task_id": fx.a1.id,
            "role_id": null,
            "risks": null,
            "decided": null
        }),
    )
    .unwrap();
    assert!(matches!(reviewed, FactoryCall::ReviewSpawn { .. }));

    // `run_resume` accepts `blocking_findings` as `null` or as a JSON-encoded array string.
    let resumed_null = authorize(
        &fx.db,
        LEAD_A,
        RUN_RESUME,
        json!({
            "run_id": fx.worker_run.id,
            "blocking_findings": null,
            "note": null
        }),
    )
    .unwrap();
    assert!(matches!(
        resumed_null,
        FactoryCall::RunResume { ref blocking_findings, .. } if blocking_findings.is_empty()
    ));

    let findings_json = serde_json::to_string(&json!([{
        "path": "src/lib.rs",
        "line": 12,
        "scenario": "Null panics",
        "fix": "Handle None"
    }]))
    .unwrap();
    let resumed_str = authorize(
        &fx.db,
        LEAD_A,
        RUN_RESUME,
        json!({
            "run_id": fx.worker_run.id,
            "blocking_findings": findings_json
        }),
    )
    .unwrap();
    assert!(matches!(
        resumed_str,
        FactoryCall::RunResume { ref blocking_findings, .. } if blocking_findings.len() == 1
    ));

    // A null element inside `blocking_findings` hints at the JSON-string fallback.
    let null_elem = authorize(
        &fx.db,
        LEAD_A,
        RUN_RESUME,
        json!({
            "run_id": fx.worker_run.id,
            "blocking_findings": [null]
        }),
    )
    .unwrap_err();
    assert_eq!(null_elem.code, "invalid");
    assert!(
        null_elem.message.contains("JSON string"),
        "{}",
        null_elem.message
    );
}
