//! `propose_factory` against a database holding a factory and every kind
//! of session, all of them real chat sessions.

use super::*;
use crate::agent_mcp::tools::factory::{self as member_tools, LEAD_TOOLS, RUN_TOOLS};
use crate::db::test_support::make_workspace;
use crate::factory::lead::{NewLeadRun, complete_factory_with_lead, create_factory_with_lead};
use crate::factory::runs::{RunOutcome, mark_running, settle_run};
use crate::factory::test_support::{add_task, count, new_factory, plan_ok, seed};
use crate::model::{Factory, RoleKind};

struct Fx {
    db: Database,
    lead: String,
    lead_tab: String,
    worker: String,
    ex_worker: String,
    ex_lead: String,
    ex_lead_tab: String,
    ordinary: String,
    other_ordinary: String,
}

fn session_of(db: &Database, ws: &str) -> String {
    db.default_session_id_for_workspace(ws).unwrap().unwrap()
}

fn lead_factory(db: &Database, ws: &str, name: &str) -> Factory {
    let mut new = new_factory(ws);
    new.name = name.into();
    create_factory_with_lead(
        db,
        new,
        Vec::new(),
        NewLeadRun {
            role_id: "lead".into(),
            agent: Default::default(),
            permission: "full".into(),
            chat_session_id: session_of(db, ws),
            choice_reason: None,
        },
    )
    .unwrap()
    .0
}

fn fx() -> Fx {
    let db = Database::open_in_memory().unwrap();
    seed(&db);
    for ws in ["done-lead", "plain", "plain2"] {
        db.insert_workspace(&make_workspace(ws, "r1", ws)).unwrap();
    }
    let a = lead_factory(&db, "lead", "A");
    let c = lead_factory(&db, "done-lead", "C");
    complete_factory_with_lead(&db, &c.id).unwrap();

    let t1 = add_task(&db, &a, "t1");
    let t2 = add_task(&db, &a, "t2");
    let worker = session_of(&db, "w1");
    let run = plan_ok(&db, &a, Some(&t1), RoleKind::Implement);
    mark_running(&db, &run.id, "w1", &worker).unwrap();
    let ex_worker = session_of(&db, "w2");
    let done = plan_ok(&db, &a, Some(&t2), RoleKind::Implement);
    mark_running(&db, &done.id, "w2", &ex_worker).unwrap();
    settle_run(&db, &done.id, RunOutcome::Stopped { reason: None }).unwrap();

    Fx {
        lead: session_of(&db, "lead"),
        lead_tab: db.create_chat_session("lead").unwrap().id,
        worker,
        ex_worker,
        ex_lead: session_of(&db, "done-lead"),
        ex_lead_tab: db.create_chat_session("done-lead").unwrap().id,
        ordinary: session_of(&db, "plain"),
        other_ordinary: session_of(&db, "plain2"),
        db,
    }
}

fn args() -> Value {
    json!({
        "goal": "Revamp checkout",
        "tasks": [
            { "title": "Saved payments", "risk": "risky", "hot_files": ["src/pay.rs"] },
            { "title": "Retry captures", "depends_on": [0] }
        ],
        "reason": "The tasks touch separate files and would take a day one after another.",
        "max_workers": 4
    })
}

fn names(entries: &[Value]) -> Vec<String> {
    entries
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_string())
        .collect()
}

/// Factory, workspace, task and run rows: none may change through a
/// proposal.
fn factory_rows(db: &Database) -> [i64; 5] {
    [
        count(db, "factories"),
        count(db, "workspaces"),
        count(db, "factory_tasks"),
        count(db, "factory_runs"),
        count(db, "factory_events"),
    ]
}

#[test]
fn it_is_not_a_member_tool() {
    assert!(!member_tools::is_factory_tool(NAME));
    assert!(!LEAD_TOOLS.contains(&NAME));
    assert!(!RUN_TOOLS.contains(&NAME));
    assert_eq!(definition()["name"], NAME);
    assert_eq!(PROPOSAL_TOOLS, [NAME]);
}

#[test]
fn only_ordinary_chats_list_it_and_members_keep_their_own_tools() {
    let fx = fx();
    let proposal = |s: &str| names(&listing(&fx.db, s).unwrap());
    let member = |s: &str| names(&member_tools::listing(&fx.db, s).unwrap());

    // An ordinary chat sees propose_factory and no member tool.
    assert_eq!(proposal(&fx.ordinary), [NAME]);
    assert!(member(&fx.ordinary).is_empty());
    // A completed factory's workspace is ordinary again for a new tab.
    assert_eq!(proposal(&fx.ex_lead_tab), [NAME]);

    // Members see their tools only, never propose_factory.
    assert_eq!(member(&fx.lead), LEAD_TOOLS);
    assert!(proposal(&fx.lead).is_empty());
    assert_eq!(member(&fx.worker), RUN_TOOLS);
    assert!(proposal(&fx.worker).is_empty());
    // Ex-members: an ex-worker keeps report_submit listed (unchanged), an
    // ex-lead lists nothing; neither gets propose_factory.
    assert_eq!(member(&fx.ex_worker), RUN_TOOLS);
    assert!(proposal(&fx.ex_worker).is_empty());
    assert!(member(&fx.ex_lead).is_empty());
    assert!(proposal(&fx.ex_lead).is_empty());
    // A second tab in a running factory's lead workspace: no member tool
    // (unchanged) and no proposal either.
    assert!(member(&fx.lead_tab).is_empty());
    assert!(proposal(&fx.lead_tab).is_empty());
    // A session that does not exist is not ordinary.
    assert!(proposal("missing").is_empty());
}

#[test]
fn members_are_refused_and_nothing_is_written() {
    let fx = fx();
    let before = factory_rows(&fx.db);
    for s in [
        &fx.lead,
        &fx.lead_tab,
        &fx.worker,
        &fx.ex_worker,
        &fx.ex_lead,
    ] {
        let e = propose(&fx.db, s, args()).unwrap_err();
        assert_eq!(e.code, codes::NOT_AN_ORDINARY_CHAT, "{s}");
    }
    assert_eq!(count(&fx.db, "factory_proposals"), 0);
    assert_eq!(factory_rows(&fx.db), before);
}

#[test]
fn a_proposal_is_only_a_record_no_factory_rows() {
    let fx = fx();
    let before = factory_rows(&fx.db);
    let p = propose(&fx.db, &fx.ordinary, args()).unwrap();
    assert_eq!(
        factory_rows(&fx.db),
        before,
        "no factory, workspace, task or run"
    );
    assert_eq!(count(&fx.db, "factory_proposals"), 1);
    assert_eq!(
        p.status,
        crate::model::factory_proposal::ProposalStatus::Open
    );
    assert_eq!(p.repository_id, "r1");
    assert_eq!(p.workspace_id, "plain");
    assert_eq!(p.payload.tasks[1].depends_on, [0]);
    assert_eq!(p.payload.max_workers, Some(4));
    let r = result(&p);
    assert_eq!(r["message"], SHOWN_MESSAGE);
    assert_eq!(r["proposal_id"], p.id.as_str());
}

#[test]
fn the_owner_sets_budget_and_permissions_not_the_agent() {
    let fx = fx();
    for (key, value) in [
        ("budget_usd", json!(50)),
        ("permissions", json!({ "open_prs": true })),
        ("start", json!(true)),
    ] {
        let mut a = args();
        a[key] = value;
        let e = propose(&fx.db, &fx.ordinary, a).unwrap_err();
        assert_eq!(e.code, "invalid", "{key}");
        assert!(e.message.contains(key), "{key}: {}", e.message);
    }
    assert_eq!(count(&fx.db, "factory_proposals"), 0);
}

#[test]
fn proposals_are_validated_like_a_setup() {
    let fx = fx();
    let refused = |patch: Value| {
        let mut a = args();
        for (k, v) in patch.as_object().unwrap() {
            a[k] = v.clone();
        }
        propose(&fx.db, &fx.ordinary, a).unwrap_err().message
    };
    assert!(refused(json!({ "tasks": [] })).contains("1 to 50"));
    assert!(refused(json!({ "goal": " " })).contains("goal"));
    assert!(refused(json!({ "reason": "" })).contains("reason"));
    assert!(refused(json!({ "max_workers": 0 })).contains("max_workers"));
    assert!(
        refused(json!({ "tasks": [{ "title": "a", "depends_on": [1] }, { "title": "b", "depends_on": [0] }] }))
            .contains("cycle")
    );
    assert!(refused(json!({ "tasks": [{ "title": "a", "depends_on": [0] }] })).contains("itself"));
    assert!(refused(json!({ "tasks": [{ "title": "a", "depends_on": [3] }] })).contains("only 1"));
    assert!(
        refused(json!({ "tasks": [{ "title": "a", "hot_files": ["../etc"] }] }))
            .contains("tasks[0]")
    );
    let fifty_one: Vec<Value> = (0..51).map(|i| json!({ "title": i.to_string() })).collect();
    assert!(refused(json!({ "tasks": fifty_one })).contains("1 to 50"));
    assert_eq!(count(&fx.db, "factory_proposals"), 0);
}

#[test]
fn tasks_accept_null_optionals_and_json_string_fallback_and_hint_on_null_elements() {
    let fx = fx();

    // Explicit `null` for optional task fields should default cleanly.
    let p_null_opts = propose(
        &fx.db,
        &fx.ordinary,
        json!({
            "goal": "Revamp checkout",
            "name": null,
            "max_workers": null,
            "tasks": [{
                "title": "Saved payments",
                "spec": null,
                "acceptance": null,
                "risk": null,
                "depends_on": null,
                "hot_files": null
            }],
            "reason": "Independent changes."
        }),
    )
    .unwrap();
    assert_eq!(p_null_opts.payload.tasks.len(), 1);
    assert_eq!(p_null_opts.payload.tasks[0].title, "Saved payments");
    assert_eq!(p_null_opts.payload.tasks[0].spec, "");
    assert!(p_null_opts.payload.tasks[0].acceptance.is_empty());

    // A JSON-encoded array string in `tasks` succeeds (fallback for lazy MCP bridges).
    let tasks_json = serde_json::to_string(&json!([
        { "title": "First", "risk": "routine", "hot_files": ["src/a.rs"] },
        { "title": "Second", "depends_on": [0] }
    ]))
    .unwrap();
    let p_str = propose(
        &fx.db,
        &fx.other_ordinary,
        json!({
            "goal": "Revamp checkout",
            "tasks": tasks_json,
            "reason": "Independent changes."
        }),
    )
    .unwrap();
    assert_eq!(p_str.payload.tasks.len(), 2);
    assert_eq!(p_str.payload.tasks[1].depends_on, [0]);

    // A malformed JSON string is refused with `invalid`.
    let bad_str = propose(
        &fx.db,
        &fx.ordinary,
        json!({
            "goal": "Revamp checkout",
            "tasks": "not json",
            "reason": "Independent changes."
        }),
    )
    .unwrap_err();
    assert_eq!(bad_str.code, "invalid");

    // When a lazy bridge coerces objects in `tasks` to `null`, the error hints at the string fallback.
    let null_elem = propose(
        &fx.db,
        &fx.ordinary,
        json!({
            "goal": "Revamp checkout",
            "tasks": [null],
            "reason": "Independent changes."
        }),
    )
    .unwrap_err();
    assert_eq!(null_elem.code, "invalid");
    assert!(
        null_elem.message.contains("invalid type: null")
            && null_elem.message.contains("JSON string"),
        "{}",
        null_elem.message
    );
}

#[test]
fn after_a_dismissal_the_chat_refuses_until_the_owner_asks_again() {
    let fx = fx();
    let p = propose(&fx.db, &fx.ordinary, args()).unwrap();
    crate::factory::proposal::dismiss(&fx.db, &p.id).unwrap();
    let e = propose(&fx.db, &fx.ordinary, args()).unwrap_err();
    assert_eq!(e.code, codes::PROPOSAL_DECLINED);
    assert!(e.message.contains("unless the owner asks"), "{}", e.message);
    // Another chat is not affected.
    propose(&fx.db, &fx.other_ordinary, args()).unwrap();
    // The owner's `/factory` clears it.
    assert_eq!(
        crate::factory::proposal::clear_refusal(&fx.db, &fx.ordinary).unwrap(),
        1
    );
    propose(&fx.db, &fx.ordinary, args()).unwrap();
}

/// The proposal path cannot create a factory: neither module refers to
/// the code that does.
#[test]
fn the_proposal_modules_have_no_path_to_creating_a_factory() {
    for (file, text) in [
        (
            "tools/factory_proposal.rs",
            include_str!("../factory_proposal.rs"),
        ),
        (
            "factory/proposal.rs",
            include_str!("../../../factory/proposal.rs"),
        ),
    ] {
        let code: String = text
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        for forbidden in [
            "factory::lead",
            "lead::",
            "manage",
            "create_factory",
            "create_draft",
            "start_draft",
            "resume_factory",
        ] {
            assert!(!code.contains(forbidden), "{file} mentions {forbidden}");
        }
    }
}
