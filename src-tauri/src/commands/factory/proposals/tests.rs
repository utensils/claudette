//! The app side of proposals: the `tools/list` entry, the tool call, and
//! the owner-only IPC answers. The policy itself is tested in core.

use std::cell::RefCell;

use claudette::factory::membership::Membership;
use claudette::model::{AgentStatus, Repository, Workspace, WorkspaceStatus};

use super::*;
use crate::commands::factory::ipc::{CALLER_PARAM, OWNER_ONLY};

struct Fx {
    _dir: tempfile::TempDir,
    db_path: std::path::PathBuf,
    chat: String,
}

fn fx() -> Fx {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("claudette.db");
    let db = Database::open(&db_path).unwrap();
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
    db.insert_workspace(&Workspace {
        id: "w1".into(),
        repository_id: "r1".into(),
        name: "w1".into(),
        branch_name: "claudette/w1".into(),
        worktree_path: Some("/tmp/w1".into()),
        status: WorkspaceStatus::Active,
        agent_status: AgentStatus::Idle,
        status_line: String::new(),
        created_at: String::new(),
        sort_order: 0,
        input_values: None,
        sleeping: false,
        sleep_reason: Default::default(),
        woken_for_run_at: None,
    })
    .unwrap();
    let chat = db.default_session_id_for_workspace("w1").unwrap().unwrap();
    Fx {
        _dir: dir,
        db_path,
        chat,
    }
}

fn args() -> Value {
    json!({
        "goal": "Revamp checkout",
        "reason": "Nine separate jobs.",
        "tasks": [{ "title": "a" }, { "title": "b", "depends_on": [0] }]
    })
}

fn names(r: &BridgeResponse) -> Vec<String> {
    r.data
        .as_ref()
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .map(|t| t["name"].as_str().unwrap_or_default().to_string())
                .collect()
        })
        .unwrap_or_default()
}

fn listed() -> BridgeResponse {
    BridgeResponse::data("tools", json!([{ "name": "existing" }]))
}

#[test]
fn before_any_run_every_chat_is_offered_the_tool_without_a_database() {
    let fx = fx();
    let unloaded = Membership::default();
    let bogus = fx.db_path.join("no/such/dir/db");
    let r = with_proposal_tool(listed(), &unloaded, &bogus, &fx.chat);
    // Unloaded means "maybe": it reads the database, which fails here, and
    // the factory tools' reply is kept as it was.
    assert_eq!(names(&r), ["existing"]);

    let none_ever = Membership::default();
    none_ever.load_with(|| Ok(Default::default())).unwrap();
    let r = with_proposal_tool(listed(), &none_ever, &bogus, &fx.chat);
    assert_eq!(
        names(&r),
        ["existing", tool::NAME],
        "fast path, no database"
    );
}

#[test]
fn once_runs_exist_the_database_decides() {
    let fx = fx();
    let m = Membership::default();
    m.load_with(|| Ok(Default::default())).unwrap();
    m.bind("someone-else");
    let r = with_proposal_tool(listed(), &m, &fx.db_path, &fx.chat);
    assert_eq!(names(&r), ["existing", tool::NAME]);
    let r = with_proposal_tool(listed(), &m, &fx.db_path, "no-such-session");
    assert_eq!(names(&r), ["existing"]);
    // An error reply is passed through untouched.
    let r = with_proposal_tool(BridgeResponse::err("x"), &m, &fx.db_path, &fx.chat);
    assert!(!r.ok && r.data.is_none());
}

#[test]
fn proposing_records_and_dismissing_from_an_agent_is_refused() {
    let fx = fx();
    let p = propose_in(&fx.db_path, &fx.chat, args()).unwrap();
    assert_eq!(p.status, ProposalStatus::Open);

    let told = RefCell::new(Vec::new());
    let on = |p: &FactoryProposal| told.borrow_mut().push(p.id.clone());
    let call = |method: &str, params: Value| ipc(&fx.db_path, method, &params, &on).unwrap();

    // The agent can read, but not answer for the owner.
    let got = call(
        "factory_proposal_get",
        json!({ "id": p.id, CALLER_PARAM: "agent" }),
    )
    .unwrap();
    assert_eq!(got["id"], p.id.as_str());
    for (method, params) in [
        ("factory_proposal_dismiss", json!({ "id": p.id })),
        (
            "factory_proposal_clear_refusal",
            json!({ "chat_session_id": fx.chat }),
        ),
    ] {
        let mut params = params;
        params[CALLER_PARAM] = json!(fx.chat);
        assert_eq!(
            call(method, params).unwrap_err().code,
            OWNER_ONLY,
            "{method}"
        );
    }
    assert!(told.borrow().is_empty());
    let db = Database::open(&fx.db_path).unwrap();
    assert_eq!(
        proposal::get(&db, &p.id).unwrap().status,
        ProposalStatus::Open
    );

    // The owner's terminal (no caller) behaves as it always would.
    let d = call("factory_proposal_dismiss", json!({ "id": p.id })).unwrap();
    assert_eq!(d["status"], "dismissed");
    assert_eq!(*told.borrow(), std::slice::from_ref(&p.id));
    assert_eq!(
        propose_in(&fx.db_path, &fx.chat, args()).unwrap_err().code,
        tool::codes::PROPOSAL_DECLINED
    );
    let c = call(
        "factory_proposal_clear_refusal",
        json!({ "chat_session_id": fx.chat }),
    )
    .unwrap();
    assert_eq!(c["cleared"], 1);
    propose_in(&fx.db_path, &fx.chat, args()).unwrap();
    let list = call(
        "factory_proposal_list",
        json!({ "chat_session_id": fx.chat }),
    )
    .unwrap();
    assert_eq!(list.as_array().unwrap().len(), 2);

    assert!(ipc(&fx.db_path, "factory_list", &json!({}), &on).is_none());
    assert_eq!(
        call("factory_proposal_get", json!({})).unwrap_err().code,
        "invalid"
    );
}

/// The real `tools/list` path: the factory tools' own reply, then this
/// module's addition. An ordinary chat gets `propose_factory` alone; a
/// lead gets its tools and not `propose_factory`.
#[test]
fn the_real_factory_listing_gains_the_tool_only_for_an_ordinary_chat() {
    use claudette::agent_mcp::tools::factory::LEAD_TOOLS;
    use claudette::factory::lead::{NewLeadRun, create_factory_with_lead};
    use claudette::factory::recipe::default_recipe;
    use claudette::factory::state::NewFactory;

    let fx = fx();
    let db = Database::open(&fx.db_path).unwrap();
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
        sleep_reason: Default::default(),
        woken_for_run_at: None,
    })
    .unwrap();
    let lead = db
        .default_session_id_for_workspace("lead")
        .unwrap()
        .unwrap();
    create_factory_with_lead(
        &db,
        NewFactory {
            repository_id: "r1".into(),
            lead_workspace_id: "lead".into(),
            lead_session_id: None,
            name: "F".into(),
            goal: "G".into(),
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
            chat_session_id: lead.clone(),
            choice_reason: None,
        },
    )
    .unwrap();
    let m = Membership::default();
    m.load(&db).unwrap();
    let list = |session: &str| {
        names(&with_proposal_tool(
            super::super::agent_tools::list_with(&m, &fx.db_path, session),
            &m,
            &fx.db_path,
            session,
        ))
    };
    assert_eq!(list(&fx.chat), [tool::NAME]);
    let mut lead_tools = list(&lead);
    lead_tools.sort();
    let mut want: Vec<_> = LEAD_TOOLS.iter().map(|s| s.to_string()).collect();
    want.sort();
    assert_eq!(lead_tools, want);

    // Before any run: the factory tools add nothing and the tool is listed.
    let none = Membership::default();
    none.load_with(|| Ok(Default::default())).unwrap();
    let r = with_proposal_tool(
        super::super::agent_tools::list_with(&none, &fx.db_path, &fx.chat),
        &none,
        &fx.db_path,
        &fx.chat,
    );
    assert_eq!(names(&r), [tool::NAME]);
}
