use clap::Parser;
use claudette::rpc::RpcError;
use serde_json::{Value, json};

use super::render::render;
use super::*;

#[derive(Parser)]
struct Cli {
    #[command(subcommand)]
    action: Action,
}

fn parse(args: &[&str]) -> Action {
    let mut argv = vec!["factory"];
    argv.extend_from_slice(args);
    Cli::try_parse_from(argv)
        .unwrap_or_else(|e| panic!("{args:?}: {e}"))
        .action
}

fn req(args: &[&str]) -> Request {
    request(parse(args)).unwrap_or_else(|e| panic!("{args:?}: {e}"))
}

/// `(method, params, factory arg, render)` for an argv.
fn shape(args: &[&str]) -> (&'static str, Value, Option<String>, Render) {
    let r = req(args);
    (r.method, r.params, r.factory, r.render)
}

fn f(name: &str) -> Option<String> {
    Some(name.to_string())
}

// ----- every subcommand parses into its call -----

#[test]
fn factory_level_commands() {
    assert_eq!(
        shape(&["list"]),
        ("factory_list", json!({}), None, Render::List)
    );
    assert_eq!(
        shape(&["get", "Login"]),
        ("factory_get", json!({}), f("Login"), Render::Json)
    );
    assert_eq!(
        shape(&["show", "Login"]),
        ("factory_status", json!({}), f("Login"), Render::Show)
    );
    for (cmd, method) in [
        ("pause", "factory_pause"),
        ("resume", "factory_resume"),
        ("complete", "factory_complete"),
        ("roles", "factory_roles"),
        ("usage", "factory_usage"),
        ("insights", "factory_insights"),
    ] {
        assert_eq!(
            shape(&[cmd, "f1"]),
            (method, json!({}), f("f1"), Render::Json),
            "{cmd}"
        );
    }
    assert_eq!(
        shape(&["archive", "f1"]),
        (
            "factory_archive",
            json!({ "archive_workers": false }),
            f("f1"),
            Render::Json
        )
    );
    assert_eq!(
        shape(&["archive", "f1", "--archive-workers"]).1,
        json!({ "archive_workers": true })
    );
    assert_eq!(
        shape(&["events", "f1", "--after", "40", "--limit", "10"]),
        (
            "factory_events",
            json!({ "after_id": 40, "limit": 10 }),
            f("f1"),
            Render::Events
        )
    );
    assert_eq!(shape(&["events", "f1"]).1, json!({}));
    assert_eq!(
        shape(&["overview"]),
        ("factory_overview", json!({}), None, Render::Json)
    );
    assert_eq!(
        shape(&["overview", "--since", "2026-11-27T00:00:00+01:00"]).1,
        json!({ "since": "2026-11-27T00:00:00+01:00" })
    );
}

#[test]
fn request_changes_sends_the_note_for_the_task() {
    assert_eq!(
        shape(&["task", "request-changes", "f1", "t1", "--note", "add tests"]),
        (
            "factory_task_request_changes",
            json!({ "task_id": "t1", "note": "add tests" }),
            f("f1"),
            Render::Json
        )
    );
    let dir = tempfile_dir();
    let path = dir.join("note.md");
    std::fs::write(&path, "from a file").unwrap();
    let arg = format!("@{}", path.display());
    assert_eq!(
        shape(&["task", "request-changes", "f1", "t1", "--note", &arg]).1["note"],
        "from a file"
    );
}

#[test]
fn create_parses_every_flag() {
    let dir = tempfile_dir();
    let recipe = dir.join("recipe.json");
    std::fs::write(&recipe, r#"{"roles":[]}"#).unwrap();
    let r = req(&[
        "create",
        "--repo",
        "my-repo",
        "--name",
        "Login",
        "--goal",
        "Ship login",
        "--recipe-file",
        recipe.to_str().unwrap(),
        "--max-workers",
        "2",
        "--budget",
        "12.5",
        "--task",
        "First",
        "--task",
        "Second",
    ]);
    assert_eq!(r.method, "factory_create");
    assert_eq!(r.repo.as_deref(), Some("my-repo"));
    assert_eq!(r.factory, None);
    assert_eq!(
        r.params,
        json!({
            "name": "Login", "goal": "Ship login", "recipe": { "roles": [] },
            "max_workers": 2, "budget_usd": 12.5,
            "tasks": [{ "title": "First" }, { "title": "Second" }],
        })
    );
    let minimal = req(&["create", "--repo", "r", "--name", "N", "--goal", "G"]);
    assert_eq!(minimal.params, json!({ "name": "N", "goal": "G" }));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn create_can_make_a_draft_and_grant_permissions() {
    let r = req(&[
        "create",
        "--repo",
        "r",
        "--name",
        "N",
        "--goal",
        "G",
        "--draft",
        "--permission",
        "push_branches",
        "--permission",
        "open_prs",
    ]);
    assert_eq!(
        r.params,
        json!({
            "name": "N", "goal": "G", "start": false,
            "permissions": { "push_branches": true, "open_prs": true },
        })
    );
    for name in ["mark_ready", "merge_after_approval"] {
        let r = req(&[
            "create",
            "--repo",
            "r",
            "--name",
            "N",
            "--goal",
            "G",
            "--permission",
            name,
        ]);
        let granted = r.params["permissions"].as_object().unwrap();
        assert_eq!((granted.len(), &granted[name]), (1, &json!(true)), "{name}");
    }
    let bad = Cli::try_parse_from([
        "factory",
        "create",
        "--repo",
        "r",
        "--name",
        "N",
        "--goal",
        "G",
        "--permission",
        "merge",
    ]);
    assert!(bad.is_err());
}

#[test]
fn settings_sends_only_the_given_fields_and_can_clear_the_budget() {
    assert_eq!(
        shape(&["settings", "f1", "--max-workers", "4", "--budget", "9"]),
        (
            "factory_update_settings",
            json!({ "patch": { "max_workers": 4, "budget_usd": 9.0 } }),
            f("f1"),
            Render::Json
        )
    );
    assert_eq!(
        shape(&[
            "settings",
            "f1",
            "--clear-budget",
            "--name",
            "N",
            "--goal",
            "G"
        ])
        .1,
        json!({ "patch": { "budget_usd": null, "name": "N", "goal": "G" } })
    );
    let err = request(parse(&["settings", "f1"])).unwrap_err();
    assert!(err.to_string().starts_with("nothing to change"), "{err}");
    assert!(
        Cli::try_parse_from([
            "factory",
            "settings",
            "f1",
            "--budget",
            "1",
            "--clear-budget"
        ])
        .is_err(),
        "--budget and --clear-budget conflict"
    );
}

#[test]
fn task_commands() {
    assert_eq!(
        shape(&[
            "task",
            "add",
            "f1",
            "Add login",
            "--spec",
            "Do it",
            "--acceptance",
            "a",
            "--acceptance",
            "b",
            "--out-of-scope",
            "SSO",
            "--risk",
            "risky",
            "--depends-on",
            "t0",
            "--hot-file",
            "src/a.rs",
        ]),
        (
            "factory_task_create",
            json!({
                "title": "Add login", "spec": "Do it", "acceptance": ["a", "b"],
                "out_of_scope": "SSO", "risk": "risky", "depends_on": ["t0"],
                "hot_files": ["src/a.rs"],
            }),
            f("f1"),
            Render::Json
        )
    );
    assert_eq!(
        shape(&["task", "add", "f1", "Plain"]).1,
        json!({ "title": "Plain" })
    );
    assert_eq!(
        shape(&["task", "update", "t1", "--title", "New", "--hot-file", "x"]),
        (
            "factory_task_update",
            json!({ "task_id": "t1", "patch": { "title": "New", "hot_files": ["x"] } }),
            None,
            Render::Json
        )
    );
    assert!(request(parse(&["task", "update", "t1"])).is_err());
    assert_eq!(
        shape(&[
            "task",
            "update",
            "t1",
            "--clear-acceptance",
            "--clear-depends-on",
            "--clear-hot-files",
        ])
        .1,
        json!({ "task_id": "t1", "patch": { "acceptance": [], "depends_on": [], "hot_files": [] } })
    );
    assert!(
        Cli::try_parse_from([
            "factory",
            "task",
            "update",
            "t1",
            "--acceptance",
            "a",
            "--clear-acceptance"
        ])
        .is_err(),
        "a list flag and its clear flag conflict"
    );
    assert_eq!(
        shape(&["task", "move", "f1", "t1", "in_review", "--reason", "PR up"]),
        (
            "factory_task_move",
            json!({ "task_id": "t1", "to": "in_review", "reason": "PR up" }),
            f("f1"),
            Render::Json
        )
    );
    assert_eq!(
        shape(&["task", "block", "f1", "t1", "needs keys"]),
        (
            "factory_task_block",
            json!({ "task_id": "t1", "reason": "needs keys" }),
            f("f1"),
            Render::Json
        )
    );
    assert_eq!(
        shape(&["task", "restart", "f1", "t1", "--reason", "branch gone"]),
        (
            "factory_task_restart",
            json!({ "task_id": "t1", "reason": "branch gone" }),
            f("f1"),
            Render::Json
        )
    );
    assert!(
        Cli::try_parse_from(["factory", "task", "restart", "f1", "t1"]).is_err(),
        "a restart needs its reason"
    );
    assert_eq!(
        shape(&["task", "unblock", "f1", "t1"]),
        (
            "factory_task_block",
            json!({ "task_id": "t1" }),
            f("f1"),
            Render::Json
        )
    );
    assert_eq!(
        shape(&[
            "task",
            "link",
            "f1",
            "t1",
            "--issue",
            "3",
            "--pr",
            "7",
            "--pr-url",
            "https://x/pull/7",
        ])
        .1,
        json!({ "task_id": "t1", "issue_number": 3, "pr_number": 7, "pr_url": "https://x/pull/7" })
    );
    assert_eq!(
        shape(&["task", "link", "f1", "t1", "--issue-url", "u"]).1,
        json!({ "task_id": "t1", "issue_url": "u" })
    );
    assert!(request(parse(&["task", "link", "f1", "t1"])).is_err());
    assert_eq!(
        shape(&["backlog", "reorder", "f1", "t2", "t1"]),
        (
            "factory_backlog_reorder",
            json!({ "task_ids": ["t2", "t1"] }),
            f("f1"),
            Render::Json
        )
    );
    assert!(Cli::try_parse_from(["factory", "backlog", "reorder", "f1"]).is_err());
}

#[test]
fn run_and_review_commands() {
    assert_eq!(
        shape(&[
            "run",
            "spawn",
            "f1",
            "t1",
            "implement-routine",
            "--reason",
            "small",
            "--risk",
            "r1",
            "--decided",
            "d1",
        ]),
        (
            "factory_run_spawn",
            json!({ "task_id": "t1", "role_id": "implement-routine",
                    "choice_reason": "small", "risks": ["r1"], "decided": ["d1"] }),
            f("f1"),
            Render::Json
        )
    );
    let dir = tempfile_dir();
    let findings = dir.join("findings.json");
    std::fs::write(
        &findings,
        r#"[{"path":"src/a.rs","line":3,"scenario":"empty input","fix":"guard it"}]"#,
    )
    .unwrap();
    assert_eq!(
        shape(&[
            "run",
            "resume",
            "run1",
            "--note",
            "again",
            "--findings-file",
            findings.to_str().unwrap(),
        ]),
        (
            "factory_run_resume",
            json!({ "run_id": "run1", "note": "again",
                    "blocking_findings": [{ "path": "src/a.rs", "line": 3,
                        "scenario": "empty input", "fix": "guard it" }] }),
            None,
            Render::Json
        )
    );
    let _ = std::fs::remove_dir_all(dir);
    assert_eq!(
        shape(&["run", "stop", "run1", "--reason", "wrong"]),
        (
            "factory_run_stop",
            json!({ "run_id": "run1", "reason": "wrong" }),
            None,
            Render::Json
        )
    );
    assert_eq!(
        shape(&["run", "nudge", "run1"]),
        (
            "factory_run_nudge",
            json!({ "run_id": "run1" }),
            None,
            Render::Json
        )
    );
    assert_eq!(
        shape(&["run", "report", "f1", "run1"]),
        (
            "factory_run_report",
            json!({ "run_id": "run1" }),
            f("f1"),
            Render::Json
        )
    );
    assert_eq!(
        shape(&["run", "list", "f1", "--task", "t1"]),
        (
            "factory_runs",
            json!({ "task_id": "t1" }),
            f("f1"),
            Render::Runs
        )
    );
    assert_eq!(
        shape(&[
            "review", "spawn", "f1", "t1", "--role", "review", "--risk", "auth"
        ]),
        (
            "factory_review_spawn",
            json!({ "task_id": "t1", "role_id": "review", "risks": ["auth"] }),
            f("f1"),
            Render::Json
        )
    );
}

#[test]
fn journal_commands() {
    assert_eq!(
        shape(&[
            "decision",
            "add",
            "f1",
            "Use cookies",
            "--reason",
            "simpler"
        ]),
        (
            "factory_decision_record",
            json!({ "text": "Use cookies", "reason": "simpler" }),
            f("f1"),
            Render::Json
        )
    );
    assert_eq!(
        shape(&["decision", "add", "f1", "Use cookies", "--task", "t1"]),
        (
            "factory_decision_record",
            json!({ "text": "Use cookies", "task_id": "t1" }),
            f("f1"),
            Render::Json
        )
    );
    assert_eq!(
        shape(&["owner-action", "add", "f1", "Approve deploy"]),
        (
            "factory_owner_action_add",
            json!({ "text": "Approve deploy" }),
            f("f1"),
            Render::Json
        )
    );
    assert_eq!(
        shape(&["owner-action", "done", "f1", "12", "--note", "ok"]),
        (
            "factory_owner_action_complete",
            json!({ "action_id": 12, "note": "ok" }),
            f("f1"),
            Render::Json
        )
    );
    assert_eq!(
        shape(&["owner-action", "list", "f1"]),
        ("factory_status", json!({}), f("f1"), Render::OwnerActions)
    );
    assert_eq!(
        shape(&["lesson", "add", "f1", "Run fmt first"]),
        (
            "factory_lesson_record",
            json!({ "text": "Run fmt first" }),
            f("f1"),
            Render::Json
        )
    );
}

fn tempfile_dir() -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "claudette-cli-factory-test-{}-{:?}",
        std::process::id(),
        std::thread::current().id()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

// ----- resolving names -----

#[test]
fn a_factory_resolves_by_id_then_by_unique_name() {
    let list = json!([
        { "id": "f1", "name": "Login" },
        { "id": "f2", "name": "Dup" },
        { "id": "f3", "name": "Dup" },
        { "id": "f4", "name": "f1" },
    ]);
    assert_eq!(resolve_id(&list, "f1", "factory").unwrap(), "f1", "id wins");
    assert_eq!(resolve_id(&list, "Login", "factory").unwrap(), "f1");
    assert_eq!(
        resolve_id(&list, "Dup", "factory").unwrap_err(),
        Refusal {
            code: "invalid",
            message: "2 factories are named \"Dup\"; use an id: f2, f3".into()
        }
    );
    assert_eq!(
        resolve_id(&list, "nope", "factory").unwrap_err(),
        Refusal {
            code: "not_found",
            message: "no factory with id or name \"nope\"".into()
        }
    );
    assert_eq!(
        resolve_id(&json!(null), "x", "repository")
            .unwrap_err()
            .message,
        "no repository with id or name \"x\""
    );
}

#[test]
fn a_cli_refusal_gives_an_object_with_json_too() {
    let err: Box<dyn Error> = Box::new(resolve_id(&json!([]), "nope", "factory").unwrap_err());
    assert_eq!(
        explain(err.as_ref(), true),
        (
            Some(json!({ "code": "not_found", "message": "no factory with id or name \"nope\"" })),
            "no factory with id or name \"nope\"".to_string()
        )
    );
    assert_eq!(explain(err.as_ref(), false).0, None);
}

// ----- errors -----

fn server(message: &str, data: Option<Value>) -> Box<dyn Error> {
    Box::new(CallError::Server(RpcError {
        code: -1,
        message: message.into(),
        data,
    }))
}

#[test]
fn an_app_error_prints_its_message_and_with_json_its_object() {
    let body = json!({ "code": "not_found", "message": "factory f9 not found" });
    let err = server("factory f9 not found", Some(body.clone()));
    assert_eq!(
        explain(err.as_ref(), false),
        (None, "factory f9 not found".to_string())
    );
    assert_eq!(
        explain(err.as_ref(), true),
        (Some(body), "factory f9 not found".to_string())
    );
    let plain: Box<dyn Error> = "nothing to change".into();
    assert_eq!(
        explain(plain.as_ref(), false),
        (None, "nothing to change".to_string())
    );
}

#[test]
fn cli_local_errors_give_an_object_with_json_too() {
    let obj = |e: Box<dyn Error>| explain(e.as_ref(), true).0.unwrap();
    // "Nothing to change", bad files, @file failures: the errors `request` raises.
    let nothing = request(parse(&["settings", "f1"])).unwrap_err();
    assert_eq!(obj(nothing)["code"], "invalid");
    let missing = request(parse(&[
        "settings",
        "f1",
        "--recipe-file",
        "/no/such/recipe.json",
    ]))
    .unwrap_err();
    let o = obj(missing);
    assert_eq!(o["code"], "invalid");
    assert!(
        o["message"]
            .as_str()
            .unwrap()
            .starts_with("read /no/such/recipe.json")
    );
    let dir = tempfile_dir();
    let bad = dir.join("bad.json");
    std::fs::write(&bad, "not json").unwrap();
    let not_json = request(parse(&[
        "run",
        "resume",
        "r1",
        "--findings-file",
        bad.to_str().unwrap(),
    ]))
    .unwrap_err();
    assert_eq!(obj(not_json)["code"], "invalid");
    let at_file = request(parse(&[
        "task",
        "add",
        "f1",
        "T",
        "--spec",
        "@/no/such/spec.md",
    ]))
    .unwrap_err();
    assert_eq!(obj(at_file)["code"], "invalid");
    let _ = std::fs::remove_dir_all(dir);
    // The app is not running.
    let down: Box<dyn Error> = Box::new(crate::discovery::DiscoveryError::NotRunning);
    let (data, message) = explain(down.as_ref(), true);
    assert_eq!(
        data.unwrap(),
        json!({ "code": "app_not_running", "message": message })
    );
    // The socket broke.
    let broken: Box<dyn Error> = Box::new(CallError::Connect("refused".into()));
    assert_eq!(obj(broken)["code"], "unavailable");
}

#[test]
fn budget_must_be_a_finite_amount_zero_or_more() {
    for bad in [
        "nan", "NaN", "inf", "-inf", "infinity", "1e999", "-1", "-0.5", "ten",
    ] {
        // `--budget=<v>` so clap hands `-1` to the parser instead of
        // reading it as a flag.
        let flag = format!("--budget={bad}");
        let create = [
            "factory", "create", "--repo", "r", "--name", "N", "--goal", "G", &flag,
        ];
        let settings = ["factory", "settings", "f1", &flag];
        assert!(Cli::try_parse_from(create).is_err(), "create {flag}");
        assert!(Cli::try_parse_from(settings).is_err(), "settings {flag}");
    }
    assert_eq!(
        parse_budget("-1"),
        Err("the budget cannot be negative".into())
    );
    assert_eq!(parse_budget("0"), Ok(0.0));
    assert_eq!(parse_budget("12.5"), Ok(12.5));
    assert_eq!(
        shape(&["settings", "f1", "--budget", "0"]).1,
        json!({ "patch": { "budget_usd": 0.0 } }),
        "zero is a limit, not a clear"
    );
}

#[test]
fn an_app_without_factories_gets_a_clear_message() {
    // What an app built before the factory methods answers.
    let err = server("Unknown method: factory_status", None);
    let (data, message) = explain(err.as_ref(), true);
    assert_eq!(
        message,
        "the running Claudette app has no factory support; update the desktop app to use `claudette factory`"
    );
    assert_eq!(data.unwrap()["code"], "unsupported");
    assert_eq!(explain(err.as_ref(), false).0, None);
    // Other unknown methods are not about factories.
    let other = server("Unknown method: list_things", None);
    assert_eq!(
        explain(other.as_ref(), false).1,
        "Unknown method: list_things"
    );
}

// ----- output -----

fn snapshot() -> Value {
    json!({
        "factory_id": "f1",
        "name": "Login Factory",
        "status": "active",
        "lead_workspace_id": "ws-lead",
        "lead_session_id": "s-lead",
        "stages": [
            { "stage": "backlog", "total": 2, "tasks": [
                { "id": "t1", "title": "Add form", "risk": "risky", "blocked": true,
                  "blocked_reason": "needs design\nmore", "waiting_on": ["t0"], "fix_rounds": 0,
                  "stalled": false, "pr_number": null },
                { "id": "t2", "title": "Add API", "risk": "routine", "blocked": false,
                  "waiting_on": [], "fix_rounds": 0, "stalled": false }
            ]},
            { "stage": "in_flight", "total": 1, "tasks": [
                { "id": "t3", "title": "Cookies", "risk": "routine", "blocked": false,
                  "waiting_on": [], "fix_rounds": 2, "stalled": true, "pr_number": 7,
                  "latest_review_verdict": "changes_requested" }
            ]},
            { "stage": "in_review", "total": 0, "tasks": [] },
            { "stage": "awaiting_approval", "total": 0, "tasks": [] },
            { "stage": "done", "total": 52, "tasks": [
                { "id": "t9", "title": "Old", "risk": "routine", "blocked": false,
                  "waiting_on": [], "fix_rounds": 0, "stalled": false }
            ]}
        ],
        "active_runs": [
            { "id": "r1", "task_id": "t3", "role": "implement-routine", "role_kind": "implement",
              "status": "running", "age_seconds": 3720, "overdue": true }
        ],
        "open_owner_actions": [
            { "event_id": 12, "seq": null, "summary": "Approve deploy\ndetails", "created_at": "x" }
        ],
        "open_owner_actions_total": 1,
        "recent_decisions": [
            { "event_id": 5, "seq": 1, "summary": "Use cookies", "created_at": "x" }
        ],
        "spend": { "allowed": false, "blocked_by": "at_capacity", "status": "active",
                   "active_workers": 3, "max_workers": 3, "capacity_left": 0,
                   "spent_usd": 1.5, "budget_usd": 10.0 }
    })
}

#[test]
fn show_renders_the_board() {
    let expected = "\
Login Factory  (f1)
Status: active   Workers: 3/3   Spent: $1.50 of $10.00
Lead workspace: ws-lead
New runs: blocked (at_capacity)

Backlog (2)
  t1  Add form  [risky]  [blocked: needs design]  [waiting on 1]
  t2  Add API

In flight (1)
  t3  Cookies  [stalled]  [PR #7]  [fix rounds: 2]  [review: changes_requested]

In review (0)

Awaiting approval (0)

Done (52)
  t9  Old
  … 51 more

Active runs (1)
  r1  implement-routine   running           task t3  1h 2m  [overdue]

Open owner actions (1)
  #12  Approve deploy

Recent decisions
  D1  Use cookies
";
    assert_eq!(render(Render::Show, &snapshot(), false), expected);
}

#[test]
fn show_says_why_a_task_is_stalled_and_what_to_do() {
    let mut snap = snapshot();
    snap["lead_stall"] = json!({
        "cause": "run_silent", "since": "x", "seconds": 900,
        "detail": { "run_id": "lead1" }, "actions": ["nudge", "open_session"]
    });
    let tasks = &mut snap["stages"][1]["tasks"];
    tasks[0]["stall"] = json!({
        "cause": "no_run", "since": "x", "seconds": 720,
        "detail": { "last_run_end": "timed_out", "last_run_id": "r0",
                    "resume_run_id": "r0", "workspace_gone": false },
        "actions": ["resume", "reassign", "restart"]
    });
    let backlog = &mut snap["stages"][0]["tasks"];
    backlog[1]["stall"] = json!({
        "cause": "waiting_on_lease", "since": "x", "seconds": 60,
        "detail": { "lease_kind": "hot_file", "lease_resource": "src/lib.rs",
                    "holder_run_id": "r1", "holder_task_id": "t3" },
        "actions": ["wait_for_lease", "open_session"]
    });
    backlog[0]["stall"] = json!({
        "cause": "waiting_on_owner", "since": "x", "seconds": 30,
        "detail": { "owner_action_ids": [12], "approval": false },
        "actions": ["answer_owner_action"]
    });
    snap["active_runs"][0]["silent"] = json!(true);
    snap["active_runs"][0]["silent_seconds"] = json!(660);
    snap["active_runs"][0]["deadline_at"] = json!(null);
    let out = render(Render::Show, &snap, false);
    for line in [
        "Lead: run lead1 has had no output for 15m; suggested: nudge (or open session)\n",
        "  t1  Add form  [risky]  [blocked: needs design]  [waiting on 1]\n      waiting 30s on your answer (#12); suggested: answer owner action\n",
        "  t2  Add API\n      waiting 1m on the hot file lease src/lib.rs held by run r1 (task t3); suggested: wait for lease (or open session)\n",
        "  t3  Cookies  [stalled]  [PR #7]  [fix rounds: 2]  [review: changes_requested]\n      no run for 12m (last run r0 timed out); suggested: resume (or reassign, restart)\n",
        "  r1  implement-routine   running           task t3  1h 2m  [overdue]  [silent 11m]\n",
    ] {
        assert!(out.contains(line), "missing {line:?} in:\n{out}");
    }
    // Every line of the old output is still there, in order.
    let old = render(Render::Show, &snapshot(), false);
    let mut rest = out.as_str();
    for line in old.lines() {
        let at = rest.find(line).unwrap_or_else(|| panic!("lost {line:?}"));
        rest = &rest[at + line.len()..];
    }
    // `--json` passes the new fields through unchanged.
    let json_out: Value = serde_json::from_str(&render(Render::Show, &snap, true)).unwrap();
    assert_eq!(json_out, snap);
}

#[test]
fn owner_action_list_renders_open_actions() {
    assert_eq!(
        render(Render::OwnerActions, &snapshot(), false),
        "  #12  Approve deploy\n"
    );
    let mut more = snapshot();
    more["open_owner_actions_total"] = json!(140);
    assert_eq!(
        render(Render::OwnerActions, &more, false),
        "  #12  Approve deploy\n(showing 1 of 140, newest first)\n"
    );
    let none = json!({ "open_owner_actions": [], "open_owner_actions_total": 0 });
    assert_eq!(
        render(Render::OwnerActions, &none, false),
        "no open owner actions\n"
    );
    assert_eq!(
        render(Render::OwnerActions, &snapshot(), true),
        format!(
            "{}\n",
            serde_json::to_string_pretty(&snapshot()["open_owner_actions"]).unwrap()
        )
    );
}

#[test]
fn list_renders_a_table() {
    let list = json!([
        { "id": "f1", "name": "Login", "status": "active", "max_workers": 3, "budget_usd": 25.0 },
        { "id": "f2", "name": "Search", "status": "paused", "max_workers": 1, "budget_usd": null },
    ]);
    let expected = format!(
        "{:<36}  {:<24}  {:<10}  {:<11}  BUDGET\n{:<36}  {:<24}  {:<10}  {:<11}  $25.00\n{:<36}  {:<24}  {:<10}  {:<11}  -\n",
        "ID",
        "NAME",
        "STATUS",
        "MAX WORKERS",
        "f1",
        "Login",
        "active",
        "3",
        "f2",
        "Search",
        "paused",
        "1"
    );
    assert_eq!(render(Render::List, &list, false), expected);
    assert_eq!(render(Render::List, &json!([]), false), "no factories\n");
}

#[test]
fn run_list_renders_a_table() {
    let runs = json!([
        { "id": "r0", "task_id": null, "role": "lead", "role_kind": "lead", "status": "running" },
        { "id": "r1", "task_id": "t3", "role": "implement-routine", "role_kind": "implement", "status": "failed" },
    ]);
    let expected = format!(
        "{:<36}  {:<18}  {:<12}  {:<16}  TASK\n{:<36}  {:<18}  {:<12}  {:<16}  -\n{:<36}  {:<18}  {:<12}  {:<16}  t3\n",
        "ID",
        "ROLE",
        "KIND",
        "STATUS",
        "r0",
        "lead",
        "lead",
        "running",
        "r1",
        "implement-routine",
        "implement",
        "failed"
    );
    assert_eq!(render(Render::Runs, &runs, false), expected);
    assert_eq!(render(Render::Runs, &json!([]), false), "no runs\n");
}

#[test]
fn events_render_one_line_each() {
    let events = json!([
        { "id": 3, "kind": "decision", "seq": 1, "body": "Use cookies\n\nReason: simpler",
          "created_at": "2026-11-27 10:00:00" },
        { "id": 14, "kind": "run_settled", "seq": null, "body": "Run r1 failed",
          "created_at": "2026-11-27 10:05:00" },
    ]);
    let expected = "     3  2026-11-27 10:00:00  decision            D1 Use cookies\n    14  2026-11-27 10:05:00  run_settled         Run r1 failed\n";
    assert_eq!(render(Render::Events, &events, false), expected);
    assert_eq!(render(Render::Events, &json!([]), false), "no events\n");
}

#[test]
fn json_passes_the_payload_through_unchanged() {
    let runs = json!([{ "id": "r1", "extra": { "nested": [1, 2] } }]);
    for (kind, value) in [
        (Render::List, json!([{ "id": "f1", "unknown_field": true }])),
        (Render::Show, snapshot()),
        (Render::Runs, runs),
        (Render::Events, json!([{ "id": 1, "data": null }])),
        (Render::Json, json!({ "anything": [1, "two"] })),
    ] {
        let text = render(kind, &value, true);
        assert_eq!(
            text,
            format!("{}\n", serde_json::to_string_pretty(&value).unwrap())
        );
        let back: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(back, value, "{kind:?}");
    }
}

// ----- D34: owner-only commands from an agent session -----

const OWNER_ONLY_ARGV: &[&[&str]] = &[
    &["owner-action", "done", "f1", "12"],
    &["task", "request-changes", "f1", "t1", "--note", "x"],
    &["task", "move", "f1", "t1", "done"],
    &["complete", "f1"],
    &["archive", "f1", "--archive-workers"],
    &["settings", "f1", "--budget", "5"],
    &["settings", "f1", "--clear-budget"],
    &["settings", "f1", "--max-workers", "9"],
    &["settings", "f1", "--recipe-file", "r.json"],
];

#[test]
fn owner_only_commands_are_refused_in_an_agent_session_and_allowed_outside() {
    for argv in OWNER_ONLY_ARGV {
        let err = owner_guard(&parse(argv), Some("agent-session")).unwrap_err();
        assert_eq!(
            err,
            Refusal {
                code: "owner_only",
                message: "this action is the owner's; ask them in the factory's owner actions"
                    .into()
            },
            "{argv:?}"
        );
        assert!(
            owner_guard(&parse(argv), None).is_ok(),
            "{argv:?} for the owner"
        );
    }
    for argv in [
        &["show", "f1"][..],
        &["task", "add", "f1", "T"],
        &["task", "update", "t1", "--title", "T"],
        &["task", "move", "f1", "t1", "awaiting_approval"],
        &["task", "restart", "f1", "t1", "--reason", "r"],
        &["run", "spawn", "f1", "t1", "implement-routine"],
        &["review", "spawn", "f1", "t1"],
        &["decision", "add", "f1", "D"],
        &["owner-action", "add", "f1", "Approve"],
        &["settings", "f1", "--goal", "G"],
    ] {
        assert!(
            owner_guard(&parse(argv), Some("agent-session")).is_ok(),
            "{argv:?}"
        );
    }
}

#[tokio::test]
async fn a_refused_command_makes_no_ipc_call() {
    // If the guard ran after discovery, this would fail as
    // `app_not_running` (or reach a real app), not `owner_only`.
    for argv in OWNER_ONLY_ARGV {
        let err = run_inner(parse(argv), true, Some("agent-session"))
            .await
            .unwrap_err();
        let (data, _) = explain(err.as_ref(), true);
        assert_eq!(data.unwrap()["code"], "owner_only", "{argv:?}");
    }
}

#[test]
fn factory_calls_carry_the_agent_session_and_others_do_not() {
    assert_eq!(
        with_caller("factory_status", json!({ "factory_id": "f1" }), Some("s1")),
        json!({ "factory_id": "f1", "caller_session_id": "s1" })
    );
    assert_eq!(
        with_caller("factory_status", json!({ "factory_id": "f1" }), None),
        json!({ "factory_id": "f1" })
    );
    assert_eq!(
        with_caller("list_workspaces", json!({}), Some("s1")),
        json!({}),
        "only factory methods"
    );
}

#[test]
fn chat_send_and_stop_carry_the_agent_hint_in_an_agent_shell() {
    let p = json!({ "session_id": "s1" });
    assert_eq!(
        with_agent_hint(p.clone(), Some("agent-session")),
        json!({ "session_id": "s1", "caller_session_id": "agent-session" })
    );
    assert_eq!(with_agent_hint(p.clone(), None), p);
    let chat = include_str!("../chat.rs");
    assert!(chat.contains("agent_hint(serde_json::json!({ \"session_id\": session }))"));
    assert!(chat.contains("\"send_chat_message\", agent_hint(params)"));
    let batch = include_str!("../../batch.rs");
    assert!(batch.contains("crate::commands::chat::agent_hint(send_params)"));
}

// ----- --draft needs an app that knows drafts -----

/// A running app that answers from `methods` and records every call.
struct FakeApp {
    methods: Vec<&'static str>,
    calls: std::sync::Mutex<Vec<(String, Value)>>,
}

impl FakeApp {
    fn new(methods: &[&'static str]) -> Self {
        Self {
            methods: methods.to_vec(),
            calls: Default::default(),
        }
    }
    fn methods_called(&self) -> Vec<String> {
        self.calls
            .lock()
            .unwrap()
            .iter()
            .map(|(m, _)| m.clone())
            .collect()
    }
}

impl AppCall for FakeApp {
    async fn call(&self, method: &str, params: Value) -> Result<Value, Box<dyn Error>> {
        self.calls
            .lock()
            .unwrap()
            .push((method.to_string(), params.clone()));
        Ok(match method {
            "capabilities" => json!({ "methods": self.methods }),
            "list_repositories" => json!([{ "id": "r1", "name": "repo" }]),
            _ => json!({ "id": "f1" }),
        })
    }
}

const DRAFT_ARGV: &[&str] = &[
    "create", "--repo", "repo", "--name", "N", "--goal", "G", "--draft",
];

#[tokio::test]
async fn draft_is_refused_by_an_app_that_does_not_know_drafts() {
    let old = FakeApp::new(&["factory_create", "factory_list", "list_repositories"]);
    let err = send(&old, req(DRAFT_ARGV), None).await.unwrap_err();
    let refusal = err.downcast_ref::<Refusal>().expect("a CLI refusal");
    assert_eq!(refusal.code, "app_too_old");
    assert!(refusal.message.contains("too old for --draft"), "{refusal}");
    assert_eq!(
        old.methods_called(),
        ["capabilities"],
        "no factory_create sent"
    );
    let (data, _) = explain(err.as_ref(), true);
    assert_eq!(data.unwrap()["code"], "app_too_old");
}

#[tokio::test]
async fn draft_is_sent_with_start_false_to_an_app_that_knows_drafts() {
    let new = FakeApp::new(&["factory_create", "factory_validate_setup"]);
    send(&new, req(DRAFT_ARGV), None).await.unwrap();
    assert_eq!(
        new.methods_called(),
        ["capabilities", "list_repositories", "factory_create"]
    );
    let (_, params) = new.calls.lock().unwrap()[2].clone();
    assert_eq!(params["start"], false);
    assert_eq!(params["repository_id"], "r1");
}

#[tokio::test]
async fn a_create_without_draft_does_not_ask_for_capabilities() {
    // `--permission` needs no check: `permissions` predates drafts, and an
    // app ignoring it would only grant less.
    let old = FakeApp::new(&[]);
    let argv = [
        "create",
        "--repo",
        "repo",
        "--name",
        "N",
        "--goal",
        "G",
        "--permission",
        "open_prs",
    ];
    send(&old, req(&argv), None).await.unwrap();
    assert_eq!(
        old.methods_called(),
        ["list_repositories", "factory_create"]
    );
}
