//! Every reason not to start: preflight names it, and a start is refused for
//! it with nothing saved.

use super::*;
use crate::model::CodeTrust;
use crate::workflow::pull_request::fake::SignIn;

type Setup = fn(&Fixture, &mut StartWorkflow);

fn set(start: &mut StartWorkflow, f: &Fixture, id: &str, first: &str, steps: Value) {
    let definition = definition(id, first, steps);
    create_typed(&f.db(), definition, Some(&StartedFrom::Blank)).unwrap();
    *start = StartWorkflow {
        commands: start.commands.clone(),
        ..f.to_start(id)
    };
}

/// A workflow with one step for `bot`.
fn one_bot(f: &Fixture, start: &mut StartWorkflow, bot: &str) {
    let steps = json!({
        "ask": {"type": "agents", "stage": "in_flight", "use": [bot], "on": {"answered": "done"}},
        "done": {"type": "end", "stage": "done"},
    });
    set(start, f, "one", "ask", steps);
}

/// A workflow with one step whose bot the plugin `judge` chooses.
fn chosen(f: &Fixture, start: &mut StartWorkflow) {
    let steps = json!({
        "ask": {"type": "agents", "stage": "in_flight", "choose": "lua:judge",
                "on": {"answered": "done"}},
        "done": {"type": "end", "stage": "done"},
    });
    set(start, f, "chosen", "ask", steps);
}

/// The repository's bots, as `.claudette.json` has them.
fn write_bots(f: &Fixture, bots: Value) {
    f.write_file(".claudette.json", &json!({ "bots": bots }).to_string());
}

fn repo_bot(handle: &str, text: &str) -> Value {
    json!({"handle": handle, "name": "Looker", "purpose": "Looks.",
           "instructions": {"inline": text}, "answer_format": "text"})
}

fn no_agent(f: &Fixture, found: BackendCheck) {
    f.host.backends.lock().unwrap().insert("".into(), found);
}

fn refusals() -> Vec<(&'static str, Setup)> {
    vec![
        (code::WORKSPACE_NOT_FOUND, |_, s| {
            s.workspace_id = "other".into()
        }),
        (code::WORKSPACE_UNAVAILABLE, |f, _| {
            let archive = "UPDATE workspaces SET status = 'archived'";
            f.db().execute_batch(archive).unwrap();
        }),
        (code::WORKSPACE_NOT_TRUSTED, |f, _| {
            let db = f.db();
            db.set_workspace_code_trust("w1", CodeTrust::Untrusted)
                .unwrap();
        }),
        // The database says trusted, so the app has nothing to allow.
        (code::WORKSPACE_TRUST_UNKNOWN, |f, _| {
            crate::code_trust::write_marker(&f.worktree()).unwrap();
        }),
        (code::WORKSPACE_TRUST_UNKNOWN, |f, _| {
            f.without_git_directory()
        }),
        // The app would offer it here and fail: there is no commit to show.
        (code::WORKSPACE_TRUST_UNKNOWN, |f, _| {
            let db = f.db();
            db.set_workspace_code_trust("w1", CodeTrust::Untrusted)
                .unwrap();
            f.without_git_directory();
        }),
        // Nor is there one here.
        (code::WORKSPACE_TRUST_UNKNOWN, |f, _| {
            let db = f.db();
            db.set_workspace_code_trust("w1", CodeTrust::Untrusted)
                .unwrap();
            f.without_commits();
        }),
        (code::WORKSPACE_TRUST_UNKNOWN, |f, _| {
            let db = f.db();
            db.set_workspace_code_trust("w1", CodeTrust::Untrusted)
                .unwrap();
            f.without_git_directory();
            f.write_file(".git", "gitdir: /nowhere/at/all");
        }),
        (code::REVIEW_WORKSPACE, |f, _| {
            link_to_pull_request(&f.db(), &f.chat)
        }),
        (code::UNCOMMITTED_CHANGES, |f, _| f.write_file("new", "x")),
        (code::UNCOMMITTED_CHANGES, |f, _| {
            f.write_file("app.txt", "two\n");
            f.git(&["add", "."]);
        }),
        (code::CHANGES_UNKNOWN, |f, _| {
            f.write_file(".git/index", "no index")
        }),
        // One step asks about a commit, the other chooses by it.
        (code::NO_COMMIT, |f, s| {
            let steps = json!({
                "ask": {"type": "gate", "stage": "awaiting_approval",
                        "on": {"approve": "done", "stop": "done"}},
                "done": {"type": "end", "stage": "done"},
            });
            set(s, f, "asks", "ask", steps);
            f.without_commits();
        }),
        (code::NO_COMMIT, |f, s| {
            f.plugin("judge", "return { use = { 'talker' }, reason = 'r' }");
            chosen(f, s);
            f.without_commits();
        }),
        (code::CHAT_NOT_FOUND, |_, s| {
            s.chat_session_id = Some("other".into())
        }),
        (code::CHAT_CLOSED, |f, _| {
            f.db().archive_chat_session_only(&f.chat).unwrap();
        }),
        (code::WORKFLOW_NOT_FOUND, |_, s| {
            s.workflow_id = "other".into()
        }),
        // The same id from elsewhere is another workflow.
        (code::WORKFLOW_NOT_FOUND, |_, s| {
            s.source = WorkflowSource::Builtin
        }),
        (code::WORKFLOW_ID_TWICE, |f, s| {
            *s = f.repository_start(agents_only());
            f.write_file(
                ".claudette/workflows/other.json",
                &json!({"version": 1, "id": "THEIRS", "start": "done",
                        "steps": {"done": {"type": "end", "stage": "done"}}})
                .to_string(),
            );
        }),
        // A file of the repository, changed on disk.
        (code::WORKFLOW_CHANGED, |f, s| {
            *s = f.repository_start(agents_only());
            let mut steps = agents_only();
            steps["plan"]["use"] = json!(["talker"]);
            f.write_workflow(steps);
        }),
        (code::COMMANDS_NEED_APPROVAL, |f, s| {
            *s = f.repository_start(with_check());
        }),
        (code::WORKFLOW_CHANGED, |f, _| {
            let mut now = definition("ship", "plan", agents_only());
            now.title = Some("Ship it now".into());
            catalog::save(&f.db(), "ship", Expected::Anything, &now).unwrap();
        }),
        (code::WORKFLOW_INVALID, |f, s| {
            let broken = json!([{"version": 1, "id": "broken", "start": "gone", "steps": {}}]);
            let key = catalog::APP_WORKFLOWS_SETTING_KEY;
            f.db().set_app_setting(key, &broken.to_string()).unwrap();
            *s = f.to_start("broken");
        }),
        (code::COMMANDS_NEED_APPROVAL, |f, s| {
            catalog::create(&f.db(), definition("theirs", "plan", with_check())).unwrap();
            *s = f.to_start("theirs");
        }),
        (code::COMMAND_NOT_REPLACEABLE, |_, s| {
            s.commands.insert("plan".into(), vec!["make".into()]);
        }),
        // One the run asks before is the workflow's own.
        (code::COMMAND_NOT_REPLACEABLE, |f, s| {
            s.commands.insert("checks".into(), vec!["make".into()]);
            let mut steps = with_check();
            steps["checks"] = check_step(true);
            steps["ask"] = json!({"type": "gate", "stage": "awaiting_approval",
                                  "on": {"approve": "checks", "stop": "done"}});
            steps["review"]["on"]["clean"] = json!("ask");
            set(s, f, "asks", "plan", steps);
        }),
        (code::COMMAND_EMPTY, |f, s| {
            s.commands.insert("checks".into(), vec![" ".into()]);
            set(s, f, "checked", "plan", with_check());
        }),
        (code::STEP_NOT_SUPPORTED, |f, s| {
            let mut steps = with_check();
            steps["checks"] = merge();
            set(s, f, "checked", "plan", steps);
        }),
        // Its command would run what somebody else's branch makes of it.
        (code::REVIEW_WORKSPACE, |f, s| {
            link_to_pull_request(&f.db(), &f.chat);
            only_check(s, f);
        }),
        // It would push to somebody else's pull request.
        (code::REVIEW_WORKSPACE, |f, s| {
            f.add_provider();
            link_to_pull_request(&f.db(), &f.chat);
            only_pull_request(s, f);
        }),
        (code::NO_REMOTE, |f, s| only_pull_request(s, f)),
        (code::BASE_ON_OTHER_REMOTE, |f, s| {
            f.add_provider();
            let other = f.dir.path().join("remote.git");
            f.git(&["remote", "add", "upstream", other.to_str().unwrap()]);
            f.git(&["fetch", "upstream"]);
            f.db()
                .execute_batch("UPDATE repositories SET base_branch = 'upstream/main'")
                .unwrap();
            only_pull_request(s, f);
        }),
        (code::SEVERAL_PUSH_URLS, |f, s| {
            f.add_provider();
            for url in ["one", "two"] {
                f.git(&["config", "--add", "remote.origin.pushurl", url]);
            }
            only_pull_request(s, f);
        }),
        (code::PROTECTED_BRANCH, |f, s| {
            f.add_provider();
            f.on_branch("main");
            only_pull_request(s, f);
        }),
        // The base is another, and this is the default of the remote.
        (code::PROTECTED_BRANCH, |f, s| {
            f.add_provider();
            f.git(&["push", "origin", "main:stable"]);
            f.git(&["fetch", "origin"]);
            f.git(&["remote", "set-head", "origin", "stable"]);
            f.db()
                .execute_batch("UPDATE repositories SET base_branch = 'origin/main'")
                .unwrap();
            f.on_branch("stable");
            only_pull_request(s, f);
        }),
        // Nobody picked one, and none is for a folder.
        (code::NO_PROVIDER, |f, s| {
            f.add_provider();
            f.pick_provider("");
            only_pull_request(s, f);
        }),
        (code::NO_PROVIDER, |f, s| {
            f.add_provider();
            f.env.plugins.lock().unwrap().set_disabled("fake", true);
            only_pull_request(s, f);
        }),
        // Each of the three is needed.
        (code::PROVIDER_CANNOT, |f, s| {
            f.add_provider();
            f.scm_plugin_with("fake", &[], &["list_pull_requests", "get_pull_request"]);
            only_pull_request(s, f);
        }),
        (code::PROVIDER_CANNOT, |f, s| {
            f.add_provider();
            let without = ["create_pull_request", "get_pull_request"];
            f.scm_plugin_with("fake", &[], &without);
            only_pull_request(s, f);
        }),
        (code::PROVIDER_CANNOT, |f, s| {
            f.add_provider();
            let without = ["create_pull_request", "list_pull_requests"];
            f.scm_plugin_with("fake", &[], &without);
            only_pull_request(s, f);
        }),
        (code::PROVIDER_TOOL_MISSING, |f, s| {
            f.add_provider();
            f.scm_plugin("fake", &["claudette-no-such-tool"]);
            only_pull_request(s, f);
        }),
        // Also when nobody picked it: the host is known to be its.
        (code::PROVIDER_TOOL_MISSING, |f, s| {
            f.add_provider();
            f.pick_provider("");
            f.scm_plugin("fake", &["claudette-no-such-tool"]);
            f.git(&[
                "remote",
                "set-url",
                "origin",
                "https://example.test/o/r.git",
            ]);
            only_pull_request(s, f);
        }),
        (code::PROVIDER_NOT_SIGNED_IN, |f, s| {
            *f.add_provider().sign_in.lock().unwrap() = SignIn::Missing;
            only_pull_request(s, f);
        }),
        (code::BOT_UNKNOWN, |f, s| one_bot(f, s, "nobody")),
        (code::BOT_INVALID, |f, s| {
            write_bots(f, json!([{"handle": "looker", "name": "Looker"}]));
            one_bot(f, s, "looker");
        }),
        (code::BOT_NEEDS_APPROVAL, |f, s| {
            write_bots(f, json!([repo_bot("looker", "Look.")]));
            one_bot(f, s, "looker");
        }),
        (code::BOT_APPROVAL_OUTDATED, |f, s| {
            write_bots(f, json!([repo_bot("looker", "Look.")]));
            approve(&f.db(), "r1", "looker", BotPermission::Readonly);
            write_bots(f, json!([repo_bot("looker", "Look again.")]));
            one_bot(f, s, "looker");
        }),
        (code::BOT_APPROVED_GONE, |f, s| {
            write_bots(f, json!([repo_bot("implementer", "Look.")]));
            approve(&f.db(), "r1", "implementer", BotPermission::Readonly);
            write_bots(f, json!([]));
            one_bot(f, s, "implementer");
        }),
        (code::BOTS_UNREADABLE, |f, s| {
            f.write_file(".claudette.json", "{");
            one_bot(f, s, "looker");
        }),
        (code::BOT_INSTRUCTIONS, |f, s| {
            let bot = Bot {
                instructions: PromptSource {
                    skill: Some("gone".into()),
                    ..PromptSource::default()
                },
                ..text_bot("skilled", AnswerFormat::Text)
            };
            add_app_bot(&f.db(), bot);
            one_bot(f, s, "skilled");
        }),
        (code::BOT_AGENT_UNAVAILABLE, |f, _| {
            no_agent(f, BackendCheck::Unavailable("signed out".into()));
        }),
        // Nobody knows whether it works, so it does not.
        (code::BOT_AGENT_UNAVAILABLE, |f, _| {
            no_agent(f, BackendCheck::Error("unknown backend".into()));
        }),
        (code::BOT_CANNOT_EDIT, |f, _| {
            let bot = text_bot("builder", AnswerFormat::Worker);
            crate::bots::store::update(&f.db(), "builder", bot, &|_| false).unwrap();
        }),
        (code::PLUGIN_MISSING, chosen),
        (code::PLUGIN_MISSING, |f, s| {
            f.plugin("judge", "return { use = { 'talker' }, reason = 'r' }");
            let registry = PluginRegistry::discover(&f.dir.path().join("plugins"));
            registry.set_disabled("judge", true);
            *f.env.plugins.lock().unwrap() = Arc::new(registry);
            chosen(f, s);
        }),
        (code::NO_BOT_TO_CHOOSE, |f, s| {
            f.plugin("judge", "return { use = { 'talker' }, reason = 'r' }");
            no_agent(f, BackendCheck::Unavailable("signed out".into()));
            chosen(f, s);
        }),
    ]
}

async fn assert_refused(f: &Fixture, start: StartWorkflow, code: &'static str) {
    let before = (f.run_count(), f.remembered());
    let found = f.checked(&start).await;
    assert!(codes(&found).contains(code), "{code}: {found:?}");
    let refused = f.executor.start_workflow(start).await;
    let Err(StartWorkflowError::Refused(refused)) = refused else {
        panic!("{code}: {refused:?}");
    };
    assert_eq!(refused.problems, found, "{code}");
    assert_eq!((f.run_count(), f.remembered()), before, "{code}: saved");
}

#[tokio::test]
async fn preflight_and_start_agree_on_every_problem() {
    // Two need a run and one a preflight without a workspace. They have tests
    // of their own.
    let mut met = BTreeSet::from([
        code::RUN_ACTIVE,
        code::CHAT_OF_BOT,
        code::REPOSITORY_NOT_FOUND,
    ]);
    for (code, setup) in refusals() {
        let f = Fixture::ready();
        let mut start = f.typed("plan", agents_only());
        assert_eq!(f.checked(&start).await, [], "{code}");
        setup(&f, &mut start);
        assert_refused(&f, start, code).await;
        met.insert(code);
    }
    assert_eq!(met, BTreeSet::from(code::ALL));
    assert_eq!(met.len(), code::ALL.len(), "a code is listed twice");
}

/// The screens word every code, so they must know all of them.
#[test]
fn the_ui_knows_every_code() {
    let types = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ui/src/types/workflowRuns.ts");
    let types = std::fs::read_to_string(types).unwrap();
    let (_, after) = types.split_once("type WorkflowStartProblemCode =").unwrap();
    let (known, _) = after.split_once(';').unwrap();
    let known: BTreeSet<&str> = known.split('"').skip(1).step_by(2).collect();
    assert_eq!(known, BTreeSet::from(code::ALL));
}

#[tokio::test]
async fn a_bots_own_chat_starts_no_workflow() {
    let f = Fixture::ready();
    let mut start = f.typed("plan", agents_only());
    let (_, agents) = f.running(&["talker"]).await;
    start.chat_session_id = Some(session(&agents[0]).into());
    assert_refused(&f, start, code::CHAT_OF_BOT).await;
}

#[tokio::test]
async fn a_second_workflow_in_the_workspace_is_refused_until_the_first_is_over() {
    let f = Fixture::ready();
    let start = f.typed("plan", agents_only());
    // Bots called from a chat are no workflow.
    f.saved(&["talker"]).await;
    let first = f.started(start.clone()).await;
    assert_refused(&f, start.clone(), code::RUN_ACTIVE).await;
    let found = f.checked(&start).await;
    assert_eq!(found[0].run.as_deref(), Some(first.as_str()));
    f.executor.stop_run(&first).await.unwrap();
    assert_eq!(f.checked(&start).await, []);
    f.started(start).await;
}

/// A chat may still be made for the run, but a start needs it.
#[tokio::test]
async fn only_a_preflight_may_come_without_a_chat() {
    let f = Fixture::ready();
    let mut start = f.typed("plan", agents_only());
    start.chat_session_id = None;
    assert_eq!(f.checked(&start).await, []);
    let refused = f.executor.start_workflow(start).await.unwrap_err();
    let StartWorkflowError::Refused(refused) = refused else {
        panic!("{refused:?}");
    };
    assert_eq!(
        codes(&refused.problems),
        BTreeSet::from([code::CHAT_NOT_FOUND])
    );
    assert_eq!(f.run_count(), 0);
}

fn only_check(start: &mut StartWorkflow, f: &Fixture) {
    let done = json!({"type": "end", "stage": "done"});
    let steps = json!({"checks": check_step(false), "done": done});
    set(start, f, "check", "checks", steps);
}

fn only_pull_request(start: &mut StartWorkflow, f: &Fixture) {
    let steps = json!({
        "ask": {"type": "gate", "stage": "awaiting_approval",
                "on": {"approve": "propose", "stop": "done"}},
        "propose": {"type": "scm", "stage": "awaiting_approval",
                    "action": "create_pull_request", "on": {"created": "done"}},
        "done": {"type": "end", "stage": "done"},
    });
    set(start, f, "propose", "ask", steps);
}

/// The provider not answering, or failing, says nothing about the owner. The
/// step itself will ask it again.
#[tokio::test]
async fn a_provider_that_cannot_tell_is_in_nobodys_way() {
    for answer in [
        SignIn::Done,
        SignIn::Fails,
        SignIn::NeverAnswers,
        // The runtime takes each for a matter of signing in.
        SignIn::SaysAuth("x509: certificate signed by unknown authority"),
        SignIn::SaysAuth("dial tcp: lookup gitlab.auth.corp: no such host"),
        SignIn::SaysAuth("dial tcp login.corp:40123: i/o timeout"),
    ] {
        let f = Fixture::ready();
        let mut start = f.typed("plan", agents_only());
        *f.add_provider().sign_in.lock().unwrap() = answer;
        only_pull_request(&mut start, &f);
        let began = std::time::Instant::now();
        assert_eq!(f.checked(&start).await, []);
        assert!(began.elapsed() < Duration::from_secs(10));
        f.started(start).await;
    }
}

/// A command is no reason to refuse changes that are not committed: only a
/// step that writes would commit them.
#[tokio::test]
async fn a_workflow_with_only_a_command_may_start_beside_changes() {
    let f = Fixture::ready();
    let mut start = f.typed("plan", agents_only());
    only_check(&mut start, &f);
    f.write_file("new", "x");
    assert_eq!(f.checked(&start).await, []);
}

/// Everything at once, each with its step and bot.
#[tokio::test]
async fn all_problems_come_in_one_list() {
    let f = Fixture::ready();
    let mut steps = with_check();
    steps["plan"]["use"] = json!(["nobody"]);
    f.typed("plan", steps);
    let changed = definition("ship", "plan", {
        let mut steps = with_check();
        steps["plan"]["use"] = json!(["nobody"]);
        steps["checks"]["run"] = json!(["curl", "evil"]);
        steps["checks"]["on"]["passed"] = json!("propose");
        steps["propose"] = merge();
        steps
    });
    catalog::save(&f.db(), "ship", Expected::Anything, &changed).unwrap();
    f.write_file("new", "x");
    let asked = PreflightWorkflow::from(&f.to_start("ship"));
    let found = f.executor.preflight(&asked).await.unwrap();
    let about: Vec<_> = (found.problems.iter())
        .map(|p| (p.code, p.step.as_deref(), p.bot.as_deref()))
        .collect();
    assert_eq!(
        about,
        [
            (code::COMMANDS_NEED_APPROVAL, None, None),
            (code::UNCOMMITTED_CHANGES, Some("build"), None),
            (code::STEP_NOT_SUPPORTED, Some("propose"), None),
            (code::BOT_UNKNOWN, Some("plan"), Some("nobody")),
        ]
    );
    // What the owner is shown to approve is the command itself.
    let shown = found.approval.unwrap().commands;
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].run, ["curl", "evil"]);
}

/// Only what would be committed by the run is in the way.
#[tokio::test]
async fn a_workflow_that_only_reads_may_start_beside_changes() {
    let f = Fixture::ready();
    let mut start = f.typed("plan", agents_only());
    f.write_file("ignored", "x");
    assert_eq!(f.checked(&start).await, []);
    f.write_file("new", "x");
    one_bot(&f, &mut start, "talker");
    assert_eq!(f.checked(&start).await, []);
}

/// What the owner asks before the workspace is made.
fn in_new_workspace(start: &StartWorkflow) -> PreflightWorkflow {
    PreflightWorkflow {
        workspace_id: None,
        repository_id: Some("r1".into()),
        chat_session_id: None,
        ..start.into()
    }
}

async fn checked_new(f: &Fixture, asked: &PreflightWorkflow) -> BTreeSet<&'static str> {
    codes(&f.executor.preflight(asked).await.unwrap().problems)
}

/// Each problem either depends on the workspace and is left out, or is found
/// without one too. None is forgotten.
#[tokio::test]
async fn a_preflight_for_a_new_workspace_leaves_out_only_what_needs_one() {
    let needs_one = BTreeSet::from([
        code::WORKSPACE_NOT_FOUND,
        code::WORKSPACE_UNAVAILABLE,
        code::WORKSPACE_NOT_TRUSTED,
        code::WORKSPACE_TRUST_UNKNOWN,
        code::REVIEW_WORKSPACE,
        code::UNCOMMITTED_CHANGES,
        code::CHANGES_UNKNOWN,
        code::NO_COMMIT,
        code::CHAT_NOT_FOUND,
        code::CHAT_CLOSED,
        code::PROTECTED_BRANCH,
    ]);
    for (code, setup) in refusals() {
        let f = Fixture::ready();
        let mut start = f.typed("plan", agents_only());
        setup(&f, &mut start);
        let found = checked_new(&f, &in_new_workspace(&start)).await;
        match needs_one.contains(code) {
            true => assert_eq!(found, BTreeSet::new(), "{code}"),
            false => assert!(found.contains(code), "{code}: {found:?}"),
        }
    }
}

/// Another run or an untrusted workspace of the repository is no obstacle, and
/// a start in that workspace still is refused.
#[tokio::test]
async fn a_preflight_for_a_new_workspace_ignores_the_others() {
    let f = Fixture::ready();
    let start = f.typed("plan", agents_only());
    f.started(start.clone()).await;
    let asked = in_new_workspace(&start);
    assert_eq!(checked_new(&f, &asked).await, BTreeSet::new());
    assert_refused(&f, start.clone(), code::RUN_ACTIVE).await;
    // With a workspace, the repository does not count.
    let both = PreflightWorkflow {
        workspace_id: Some("w1".into()),
        ..asked
    };
    assert_eq!(
        checked_new(&f, &both).await,
        BTreeSet::from([code::RUN_ACTIVE])
    );
}

#[tokio::test]
async fn a_preflight_needs_a_repository_that_exists() {
    let f = Fixture::ready();
    let asked = in_new_workspace(&f.typed("plan", agents_only()));
    for repository_id in [None, Some("other".to_string())] {
        let asked = PreflightWorkflow {
            repository_id,
            ..asked.clone()
        };
        let found = checked_new(&f, &asked).await;
        assert_eq!(found, BTreeSet::from([code::REPOSITORY_NOT_FOUND]));
    }
}
