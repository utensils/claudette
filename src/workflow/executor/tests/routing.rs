//! A step whose agents a plugin chooses, with real plugins and a real change.

use super::super::super::Workflow;
use super::super::super::routing::Choice;
use super::super::super::routing::tests::git;
use super::super::super::state::Why;
use super::super::super::store::{Bots, NewRun};
use super::*;
use crate::bots::{self, RunnableBot, trust::of_workspace};
use crate::plugin_runtime::seed::seed_bundled_plugins;

const ROUTER: &str = "review-router";

fn review() -> Value {
    json!({"verdict": "approve", "blocking": [], "nits": [], "risksChecked": [], "summary": "s"})
}

/// The shape of a review step that a plugin fills.
fn routed(plugin: &str, step: Value) -> Workflow {
    let mut ask = json!({
        "type": "agents", "stage": "in_flight", "choose": format!("lua:{plugin}"),
        "report": "findings", "on": {"clean": "done", "blocking": "done"},
    });
    for (key, value) in step.as_object().unwrap() {
        ask[key] = value.clone();
    }
    Workflow::from_value(json!({
        "version": 1, "id": "routed", "start": "ask",
        "steps": {"ask": ask, "done": {"type": "end", "stage": "done"}},
    }))
    .unwrap()
}

impl Fixture {
    /// A repository whose branch changes `files`, with the bundled plugins.
    fn with_change(files: &[(&str, &str)]) -> Self {
        let f = Self::new();
        let repo = f.dir.path().join("repo");
        git(&repo, &["init", "-b", "main"]);
        git(&repo, &["commit", "--allow-empty", "-m", "base"]);
        git(&repo, &["checkout", "-b", "work"]);
        for (name, text) in files {
            f.write(name, text);
        }
        assert!(seed_bundled_plugins(&f.plugin_dir()).is_empty());
        f.load_plugins();
        f
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.dir.path().join("repo").join(name), text).unwrap();
    }

    pub(super) fn plugin_dir(&self) -> PathBuf {
        self.dir.path().join("plugins")
    }

    pub(super) fn load_plugins(&self) {
        let registry = PluginRegistry::discover(&self.plugin_dir());
        *self.env.plugins.lock().unwrap() = Arc::new(registry);
    }

    /// Install a plugin whose `M.agents(args)` is `body`.
    pub(super) fn plugin(&self, name: &str, body: &str) {
        let dir = self.plugin_dir().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let manifest = json!({
            "name": name, "display_name": name, "version": "2.1.0", "description": "d",
            "kind": "decision", "operations": ["agents"],
        });
        std::fs::write(dir.join("plugin.json"), manifest.to_string()).unwrap();
        let script = format!("local M = {{}}\nfunction M.agents(args)\n{body}\nend\nreturn M");
        std::fs::write(dir.join("init.lua"), script).unwrap();
        self.load_plugins();
    }

    /// Save a run of `workflow` with a copy of every bot that may run now.
    async fn save_routed(&self, workflow: &Workflow) -> String {
        let runnable: Vec<RunnableBot> = {
            let db = self.db();
            let w1 = db.list_workspaces().unwrap().remove(0);
            let trust = of_workspace(&db, "w1");
            let list = bots::effective::list(&db, Some("r1")).unwrap();
            let check = |bot: bots::ListedBot| {
                bots::check_run(&db, &w1.repository_id, &bot.entry.handle, trust).ok()
            };
            list.bots.into_iter().filter_map(check).collect()
        };
        let place = self.executor.place_of("w1");
        let mut copies = Bots::new();
        for bot in &runnable {
            let copy = self.executor.copy_bot(&place.repo_path, bot).await.unwrap();
            copies.insert(
                bot.bot().handle.clone(),
                serde_json::to_value(copy).unwrap(),
            );
        }
        self.save_with(workflow, &copies)
    }

    fn save_with(&self, workflow: &Workflow, bots: &Bots) -> String {
        let run = NewRun {
            workspace_id: "w1",
            chat_session_id: &self.chat,
            chat_message_id: None,
            message: Some("is this safe?"),
            quote: None,
            workflow,
            bots,
            commit: Some("c1"),
        };
        store::start_run(&self.db(), &run).unwrap()
    }

    async fn run_routed(&self, plugin: &str, step: Value) -> String {
        let run = self.save_routed(&routed(plugin, step)).await;
        self.executor.drive(Some(&run)).await;
        run
    }

    /// The bots at work, and the choice the card shows.
    fn chosen(&self, run: &str) -> (Vec<String>, Option<Choice>) {
        let agents = self.agents(run).into_iter();
        let at_work = agents.filter(|a| a.status == A::Running).map(|a| a.bot);
        let db = self.db();
        let detail = run_detail(&db, db.get_workflow_run(run).unwrap().unwrap()).unwrap();
        (at_work.collect(), detail.choice)
    }

    /// The run asks the owner, no agent began, and nothing says who was chosen.
    #[track_caller]
    fn assert_no_choice(&self, run: &str, why: &str) {
        let db = self.db();
        let detail = run_detail(&db, db.get_workflow_run(run).unwrap().unwrap()).unwrap();
        assert_eq!(detail.run.status, R::NeedsOwner, "{why}");
        assert_eq!(
            (&detail.agents[..], detail.choice),
            (&[][..], None),
            "{why}"
        );
        assert_eq!(self.host.calls(), [], "{why}");
        assert_eq!(*self.env.asked.lock().unwrap(), [run], "{why}");
        match detail.question.unwrap().problem.unwrap().why {
            Why::ChoiceFailed { reason } => assert!(reason.contains(why), "{why}: {reason}"),
            other => panic!("{why}: {other:?}"),
        }
    }

    fn choices(&self, run: &str) -> usize {
        let events = store::events(&self.db(), run).unwrap();
        let chosen = |e: &&Event| matches!(e, Event::AgentsChosen { .. });
        events.iter().filter(chosen).count()
    }
}

impl Executor {
    fn place_of(&self, workspace: &str) -> Place {
        let db = self.open().unwrap();
        let mut all = db.list_workspaces().unwrap().into_iter();
        let workspace = all.find(|w| w.id == workspace).unwrap();
        Place::of(&db, workspace).unwrap().unwrap()
    }
}

// ----- an approval gate -----

#[tokio::test]
async fn a_run_at_a_gate_shows_its_question() {
    let f = Fixture::new();
    let workflow = json!({
        "version": 1, "id": "gated", "start": "approve",
        "steps": {
            "approve": {"type": "gate", "stage": "in_review",
                "on": {"approve": "done", "drop_it": "dropped"}},
            "done": {"type": "end", "stage": "done"},
            "dropped": {"type": "end", "stage": "backlog"},
        },
    });
    let run = f.save_with(&Workflow::from_value(workflow).unwrap(), &Bots::new());
    let detail = || {
        let db = f.db();
        run_detail(&db, db.get_workflow_run(&run).unwrap().unwrap()).unwrap()
    };
    let asked = detail();
    assert_eq!(asked.run.status, R::NeedsOwner);
    let question = asked.question.unwrap();
    assert_eq!(question.answers, ["approve", "drop_it"]);
    assert_eq!(question.problem, None);

    // Its answer is taken, and then there is no question.
    let answer = |answer| {
        let action = &question.action_id;
        f.executor
            .answer_run_question(&run, action, answer)
            .unwrap()
    };
    answer("drop_it");
    let answered = detail();
    assert_eq!((answered.run.status, answered.question), (R::Done, None));
}

// ----- choosing -----

#[tokio::test]
async fn docs_and_risky_changes_get_different_reviewers() {
    let mut seen = Vec::new();
    for (name, bots, why) in [
        ("README.md", &["docs-reviewer"][..], "Only documentation"),
        ("list.rs", &["reviewer"], "Ordinary"),
        (
            "auth.rs",
            &["reviewer", "security-reviewer"],
            "auth.rs touches",
        ),
    ] {
        let f = Fixture::with_change(&[(name, "text\n")]);
        let run = f.run_routed(ROUTER, json!({})).await;
        let (at_work, choice) = f.chosen(&run);
        assert_eq!(at_work, bots);
        let choice = choice.unwrap();
        assert_eq!(choice.bots, bots);
        assert!(choice.reason.contains(why), "{}", choice.reason);
        assert_eq!(choice.chooser.plugin, ROUTER);
        assert_eq!(choice.chooser.version.as_deref(), Some("1.0.1"));
        assert_eq!(choice.commit.as_deref(), Some("c1"));
        for agent in f.agents(&run) {
            f.executor
                .submit_report(session(&agent), &review())
                .await
                .unwrap();
        }
        assert_eq!(f.status(&run), R::Done);
        // The run keeps saying who was chosen, and why.
        assert_eq!(f.chosen(&run), (vec![], Some(choice)));
        seen.push(at_work);
    }
    assert_eq!(
        seen,
        [
            vec!["docs-reviewer"],
            vec!["reviewer"],
            vec!["reviewer", "security-reviewer"],
        ]
    );
}

/// The reviewed branch decides what its files hold and how git sees them.
#[tokio::test]
async fn a_change_cannot_look_smaller_than_it_is() {
    let large = "text\n".repeat(5000);
    let hidden = format!("\0{large}");
    let uncounted = "list.rs cannot be counted";
    let utf16 = "*.rs working-tree-encoding=UTF-16LE";
    let returns = large.replace('\n', "\r");
    let one_line = "f();".repeat(25_000);
    for (files, why) in [
        (&[("list.rs", hidden.as_str())][..], uncounted),
        // 25,000 bytes, a whole number of UTF-16 units.
        (&[("list.rs", &large), (".gitattributes", utf16)], uncounted),
        (&[("list.rs", &returns)], uncounted),
        (&[("list.rs", &one_line)], uncounted),
        (
            &[("README.md", hidden.as_str())],
            "README.md cannot be counted",
        ),
        (
            &[("list.rs", &large), (".gitattributes", "*.rs -diff")],
            "the change is large (5001 lines)",
        ),
    ] {
        let f = Fixture::with_change(files);
        // Attributes apply to files git tracks.
        git(&f.dir.path().join("repo"), &["add", "."]);
        let run = f.run_routed(ROUTER, json!({})).await;
        let (at_work, choice) = f.chosen(&run);
        assert_eq!(at_work, ["reviewer", "security-reviewer"], "{why}");
        let reason = choice.unwrap().reason;
        assert!(reason.contains(why), "{reason}");
    }

    // Ordinary text keeps its count, whatever its line ends.
    for end in ["\n", "\r\n"] {
        for (lines, bots, why) in [
            (499, &["reviewer"][..], "Ordinary"),
            (500, &["reviewer", "security-reviewer"], "(500 lines)"),
        ] {
            let f = Fixture::with_change(&[("list.rs", &format!("text{end}").repeat(lines))]);
            let repo = f.dir.path().join("repo");
            git(&repo, &["config", "core.autocrlf", "false"]);
            git(&repo, &["add", "."]);
            let run = f.run_routed(ROUTER, json!({})).await;
            let (at_work, choice) = f.chosen(&run);
            assert_eq!(at_work, bots, "{end:?}");
            let reason = choice.unwrap().reason;
            assert!(reason.contains(why), "{reason}");
        }
    }
}

/// Every reviewer by name, from a change that tries to name another.
#[cfg(unix)]
#[tokio::test]
async fn a_file_name_cannot_choose_reviewers() {
    let name = "auth.rs\0".trim_end_matches('\0').to_string() + "\"], use = {\"talker\"} --\n";
    let f = Fixture::with_change(&[(&name, "x\n")]);
    let run = f.run_routed(ROUTER, json!({})).await;
    assert_eq!(f.chosen(&run).0, ["reviewer", "security-reviewer"]);
}

// ----- no choice -----

#[tokio::test]
async fn without_a_usable_choice_the_owner_is_asked() {
    let valid = "return { use = { 'reviewer' }, reason = 'r' }";
    for (body, why) in [
        ("error('broken on purpose')", "broken on purpose"),
        ("while true do end", "took too long"),
        ("return nil", "Malformed"),
        ("return { use = {}, reason = 'r' }", "names no bots"),
        (
            "return { use = { 'ghost' }, reason = 'r' }",
            "unknown bot 'ghost'",
        ),
        ("return { use = { 'reviewer' } }", "reason"),
    ] {
        let f = Fixture::with_change(&[("a.rs", "x\n")]);
        f.plugin("judge", body);
        let run = f.run_routed("judge", json!({})).await;
        f.assert_no_choice(&run, why);
    }

    let f = Fixture::with_change(&[("a.rs", "x\n")]);
    let run = f.run_routed("nowhere", json!({})).await;
    f.assert_no_choice(&run, "'nowhere' not found");

    let f = Fixture::with_change(&[("a.rs", "x\n")]);
    f.plugin("judge", valid);
    f.env.plugins.lock().unwrap().set_disabled("judge", true);
    let run = f.run_routed("judge", json!({})).await;
    f.assert_no_choice(&run, "'judge' is disabled");

    // The router has nothing to go by.
    let f = Fixture::with_change(&[]);
    let run = f.run_routed(ROUTER, json!({})).await;
    f.assert_no_choice(&run, "no changed files");

    // The question waits. Asked again, a repaired plugin answers.
    let f = Fixture::with_change(&[("a.rs", "x\n")]);
    f.plugin("judge", "error('broken')");
    let run = f.run_routed("judge", json!({})).await;
    f.executor.drive(None).await;
    f.assert_no_choice(&run, "broken");
    f.plugin("judge", valid);
    let db = f.db();
    let detail = run_detail(&db, db.get_workflow_run(&run).unwrap().unwrap()).unwrap();
    f.executor
        .answer_run_question(&run, &detail.question.unwrap().action_id, "retry")
        .unwrap();
    f.executor.drive(Some(&run)).await;
    assert_eq!(f.chosen(&run).0, ["reviewer"]);
}

#[tokio::test]
async fn a_change_too_large_for_the_plugin_is_not_cut() {
    let f = Fixture::with_change(&[]);
    for n in 0..=super::super::super::routing::change::MAX_FILES {
        f.write(&n.to_string(), "");
    }
    let run = f.run_routed(ROUTER, json!({})).await;
    f.assert_no_choice(&run, "at most 10000");
}

// ----- what a choice may not do -----

#[tokio::test]
async fn a_chosen_bot_gets_no_more_than_the_step_and_the_bot_allow() {
    let pick = |bot: &str| format!("return {{ use = {{ '{bot}' }}, reason = 'r' }}");
    let text =
        |access: &str| json!({"access": access, "report": "text", "on": {"answered": "done"}});
    let fixture = |bot: &str| {
        let f = Fixture::with_change(&[("a.rs", "x\n")]);
        add_writer(&f.db(), "fixer");
        f.plugin("judge", &pick(bot));
        f
    };

    // A step that reads, and a bot that edits files.
    let f = fixture("fixer");
    let run = f.run_routed("judge", text("read")).await;
    f.assert_no_choice(&run, "this step only reads");

    // Each may have its own level where the step allows it, and no more.
    let f = fixture("fixer");
    let run = f.run_routed("judge", text("write")).await;
    assert_eq!(f.chosen(&run).0, ["fixer"]);
    assert_eq!(f.sends()[0].2.permission, "standard");
    let f = fixture("talker");
    let run = f.run_routed("judge", text("write")).await;
    assert_eq!(f.chosen(&run).0, ["talker"]);
    assert_eq!(f.sends()[0].2.permission, "readonly");

    // The owner lowered the bot after the run was saved.
    let f = fixture("fixer");
    let run = f.save_routed(&routed("judge", text("write"))).await;
    f.db()
        .execute_batch(
            "UPDATE app_settings SET value = replace(value, '\"standard\"', '\"readonly\"')",
        )
        .unwrap();
    f.executor.drive(Some(&run)).await;
    f.assert_no_choice(&run, "changed since the run began");

    // One bot alone edits files.
    let f = fixture("x");
    f.plugin(
        "judge",
        "return { use = { 'fixer', 'talker' }, reason = 'r' }",
    );
    let run = f.run_routed("judge", text("write")).await;
    f.assert_no_choice(&run, "only one agent");

    // Its answer has another form than the step can use.
    let f = fixture("talker");
    let run = f.run_routed("judge", json!({})).await;
    f.assert_no_choice(&run, "does not answer in the form");
}

#[tokio::test]
async fn a_bot_that_edits_files_is_not_chosen_where_a_pull_request_is_reviewed() {
    let f = Fixture::with_change(&[("a.rs", "x\n")]);
    add_writer(&f.db(), "fixer");
    f.plugin("judge", "return { use = { 'fixer' }, reason = 'r' }");
    f.db()
        .execute_batch(
            "INSERT INTO workspace_scm_links
                 (workspace_id, repo_id, kind, number, url, title, created_at, purpose)
             VALUES ('w1', 'r1', 'pr', 7, 'https://example.test/pull/7', 't', '', 'review')",
        )
        .unwrap();
    let step = json!({"access": "write", "report": "text", "on": {"answered": "done"}});
    let run = f.save_routed(&routed("judge", step)).await;
    // Only the workspace says so: a run need not come from a chat.
    // The trigger ends the runs of a chat that is deleted, which this is not.
    f.db()
        .execute_batch(
            "DROP TRIGGER workflow_run_origin_session_deleted;
             UPDATE workflow_runs SET origin_session_id = NULL",
        )
        .unwrap();
    f.executor.drive(Some(&run)).await;
    f.assert_no_choice(&run, "reviewing a pull request");
}

/// `config` is the repository's `.claudette.json`, with the bot `looker`.
async fn repository_bot(
    prepare: impl FnOnce(&Fixture),
    then: impl FnOnce(&Fixture),
) -> (Fixture, String) {
    let f = Fixture::with_change(&[("a.rs", "x\n")]);
    let config = json!({"bots": [{"handle": "looker", "name": "Looker", "purpose": "Looks.",
        "instructions": {"inline": "Look."}, "answer_format": "findings"}]});
    f.write(".claudette.json", &config.to_string());
    f.plugin("judge", "return { use = { 'looker' }, reason = 'r' }");
    prepare(&f);
    let run = f.save_routed(&routed("judge", json!({}))).await;
    then(&f);
    f.executor.drive(Some(&run)).await;
    (f, run)
}

fn approve_looker(f: &Fixture) {
    approve(&f.db(), "r1", "looker", BotPermission::Readonly);
}

#[tokio::test]
async fn an_unapproved_repository_bot_is_not_chosen() {
    let (f, run) = repository_bot(approve_looker, |_| ()).await;
    assert_eq!(f.chosen(&run).0, ["looker"]);
    assert_eq!(f.sends()[0].2.permission, "readonly");

    let (f, run) = repository_bot(|_| (), |_| ()).await;
    f.assert_no_choice(&run, "looker");
    // Approval that ends while the run is saved.
    let edit = |f: &Fixture| {
        let path = f.dir.path().join("repo/.claudette.json");
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, text.replace("Look.", "Look away.")).unwrap();
    };
    let (f, run) = repository_bot(approve_looker, edit).await;
    f.assert_no_choice(&run, "looker");
    // Approved anew, but not the text the run has.
    let (f, run) = repository_bot(approve_looker, |f| {
        edit(f);
        approve_looker(f);
    })
    .await;
    f.assert_no_choice(&run, "changed since the run began");
    // The same for the text of a file it names, which is not in the bot itself.
    let name = |f: &Fixture, instructions: Value| {
        let path = f.dir.path().join("repo/.claudette.json");
        let mut config: Value =
            serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        config["bots"][0]["instructions"] = instructions;
        std::fs::write(&path, config.to_string()).unwrap();
    };
    for (instructions, file) in [
        (
            json!({"command": "look", "append": "Be brief."}),
            "commands/look.md",
        ),
        (json!({"skill": "look"}), "skills/look/SKILL.md"),
    ] {
        let prepare = |f: &Fixture| {
            let path = f.dir.path().join("repo/.claude").join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "Look closely.").unwrap();
            name(f, instructions.clone());
            approve_looker(f);
        };
        let (f, run) = repository_bot(prepare, |_| ()).await;
        assert_eq!(f.chosen(&run).0, ["looker"], "{file}");
        assert!(f.sends()[0].1.contains("Look closely."));
        let (f, run) = repository_bot(prepare, |f| {
            f.write(&format!(".claude/{file}"), "Look away.");
            approve_looker(f);
        })
        .await;
        f.assert_no_choice(&run, "changed since the run began");
    }
    // The workspace is no longer trusted.
    let (f, run) = repository_bot(approve_looker, |f| {
        let untrusted = crate::model::CodeTrust::Untrusted;
        f.db().set_workspace_code_trust("w1", untrusted).unwrap();
    })
    .await;
    f.assert_no_choice(&run, "looker");
    // Your own bot took the name: approval of one is not approval of the other.
    let (f, run) = repository_bot(approve_looker, |f| {
        add_app_bot(&f.db(), text_bot("looker", AnswerFormat::Findings));
    })
    .await;
    f.assert_no_choice(&run, "changed since the run began");
}

/// The run has a copy of your own bot, and the name is now the built-in one's.
#[tokio::test]
async fn a_name_that_means_another_bot_now_is_refused() {
    let f = Fixture::with_change(&[("a.rs", "x\n")]);
    add_app_bot(&f.db(), text_bot("reviewer", AnswerFormat::Findings));
    let run = f.save_routed(&routed(ROUTER, json!({}))).await;
    bots::store::delete(&f.db(), "reviewer").unwrap();
    f.executor.drive(Some(&run)).await;
    f.assert_no_choice(&run, "changed since the run began");
}

// ----- one commit, one choice -----

#[tokio::test]
async fn a_restart_and_a_retry_keep_the_choice_and_a_new_commit_asks_again() {
    let mut f = Fixture::with_change(&[("auth.rs", "x\n")]);
    let run = f.run_routed(ROUTER, json!({})).await;
    let first = f.chosen(&run);
    assert_eq!(first.0, ["reviewer", "security-reviewer"]);

    // From here on the plugin would choose otherwise.
    f.plugin(
        ROUTER,
        "return { use = { 'docs-reviewer' }, reason = 'changed' }",
    );
    f.restart();
    f.open_app().await;
    assert_eq!(f.chosen(&run), first);
    assert_eq!(f.sends().len(), 2);

    let agent = f.agents(&run).remove(0);
    f.host.set_idle(session(&agent));
    let broken = TurnEnd {
        completed_ok: false,
        ..OK
    };
    f.executor.on_turn_end(session(&agent), broken).await;
    let retried = f.agents(&run).pop().unwrap();
    assert_eq!((retried.bot.as_str(), retried.attempt), ("reviewer", 2));
    assert_eq!(f.chosen(&run).1, first.1);
    assert_eq!(f.choices(&run), 1);

    f.host.shas.lock().unwrap().0 = Some("c2".into());
    f.executor
        .submit_report(session(&retried), &review())
        .await
        .unwrap();
    f.executor.drive(Some(&run)).await;
    let (at_work, choice) = f.chosen(&run);
    assert_eq!(at_work, ["docs-reviewer"]);
    let choice = choice.unwrap();
    assert_eq!(choice.reason, "changed");
    assert_eq!(choice.chooser.version.as_deref(), Some("2.1.0"));
    assert_eq!(choice.commit.as_deref(), Some("c2"));
    assert_eq!(f.choices(&run), 2);
}

/// Also when the choice is one bot, which called by its owner may answer for
/// an older commit.
#[tokio::test]
async fn one_chosen_bot_is_chosen_again_for_a_new_commit() {
    let f = Fixture::with_change(&[("README.md", "x\n")]);
    let run = f.run_routed(ROUTER, json!({})).await;
    let agent = f.agent(&run);
    f.write("auth.rs", "x\n");
    f.host.shas.lock().unwrap().0 = Some("c2".into());
    f.executor
        .submit_report(session(&agent), &review())
        .await
        .unwrap();
    f.executor.drive(Some(&run)).await;
    assert_eq!(f.chosen(&run).0, ["reviewer", "security-reviewer"]);
}

const WRITES: &str = r#"{"access": "write", "report": "text", "on": {"answered": "done"}}"#;

/// Chooses `fixer`, which edits files, until the change has an `auth.rs`.
const FIX_OR_LOOK: &str = "for _, file in args.files do if file.path == 'auth.rs' then\n\
    return { use = { 'talker' }, reason = 'look' } end end\n\
    return { use = { 'fixer' }, reason = 'fix' }";

impl Fixture {
    /// In a step that writes, with `fixer` chosen for c1.
    async fn with_fixer(chat_works: bool) -> (Self, String) {
        let f = Self::with_change(&[("a.rs", "x\n")]);
        add_writer(&f.db(), "fixer");
        f.plugin("judge", FIX_OR_LOOK);
        if chat_works {
            let busy = crate::agent_host::SessionLiveness {
                busy: true,
                ..Default::default()
            };
            f.host.set_live(&f.chat, busy);
        }
        let run = f
            .run_routed("judge", serde_json::from_str(WRITES).unwrap())
            .await;
        assert_eq!(f.chosen(&run).1.unwrap().bots, ["fixer"]);
        (f, run)
    }

    fn commit_auth(&self) {
        self.write("auth.rs", "x\n");
        self.host.shas.lock().unwrap().0 = Some("c2".into());
    }

    fn waits(&self, run: &str) -> bool {
        let run = self.db().get_workflow_run(run).unwrap().unwrap();
        run.waiting_for.is_some()
    }
}

/// The chat's agent commits while the chosen bot waits for it.
#[tokio::test]
async fn a_bot_that_waited_while_the_commit_moved_is_chosen_again() {
    for restart in [false, true] {
        let (mut f, run) = Fixture::with_fixer(true).await;
        assert!(f.waits(&run));
        assert_eq!(f.sends(), []);
        f.commit_auth();
        if restart {
            f.restart();
            f.open_app().await;
        } else {
            f.host.set_idle(&f.chat);
            f.executor.settle_turns(Utc::now()).await;
        }
        let (at_work, choice) = f.chosen(&run);
        assert_eq!(at_work, ["talker"]);
        assert_eq!(choice.unwrap().commit.as_deref(), Some("c2"));
        assert!(!f.waits(&run), "the new bot has nothing to wait for");
        let sends = f.sends();
        assert_eq!(sends.len(), 1);
        assert!(sends[0].1.contains("`c2`"));
        f.executor
            .submit_report(&sends[0].0, &answer())
            .await
            .unwrap();
        assert_eq!(f.status(&run), R::Done);
    }

    // Without a new commit the choice stands.
    let (f, run) = Fixture::with_fixer(true).await;
    f.host.set_idle(&f.chat);
    f.executor.settle_turns(Utc::now()).await;
    assert_eq!(
        (f.chosen(&run).0, f.choices(&run)),
        (vec!["fixer".into()], 1)
    );
}

/// Once it works, the commits of a bot that edits files are its own, also for
/// its second try and after a restart.
#[tokio::test]
async fn a_chosen_bot_that_edits_files_may_commit() {
    let (mut f, run) = Fixture::with_fixer(false).await;
    f.commit_auth();
    let agent = f.agent(&run);
    f.host.set_idle(session(&agent));
    let broken = TurnEnd {
        completed_ok: false,
        ..OK
    };
    f.executor.on_turn_end(session(&agent), broken).await;
    let retried = f.agents(&run).pop().unwrap();
    assert_eq!((retried.bot.as_str(), retried.attempt), ("fixer", 2));
    assert_eq!(retried.status, A::Running);

    // The fake host keeps no messages, and the real one does.
    let mut sent = make_chat_msg(&f.db(), "sent", "w1", ChatRole::User, "the task");
    sent.chat_session_id = session(&retried).into();
    f.db().insert_chat_message(&sent).unwrap();
    f.host.shas.lock().unwrap().0 = Some("c3".into());
    f.restart();
    f.open_app().await;
    assert_eq!(f.sends().len(), 1);
    f.executor
        .submit_report(session(&retried), &answer())
        .await
        .unwrap();
    assert_eq!((f.status(&run), f.choices(&run)), (R::Done, 1));
}

/// A bot that only reads has no commits of its own, whatever the step allows.
#[tokio::test]
async fn a_reading_bot_in_a_step_that_writes_is_chosen_again() {
    let f = Fixture::with_change(&[("a.rs", "x\n")]);
    f.plugin("judge", "return { use = { 'talker' }, reason = 'r' }");
    let run = f
        .run_routed("judge", serde_json::from_str(WRITES).unwrap())
        .await;
    let first = f.agent(&run);
    f.commit_auth();
    f.executor
        .submit_report(session(&first), &answer())
        .await
        .unwrap();
    f.executor.drive(Some(&run)).await;
    assert_eq!((f.status(&run), f.choices(&run)), (R::Running, 2));
    let agents = f.agents(&run);
    // Its answer is kept as one about the earlier commit.
    assert_eq!(agents[0].status, A::Finished);
    assert_eq!(agents[0].report, Some(answer()));
    assert_eq!(agents[0].commit.as_deref(), Some("c1"));
    assert_eq!(agents[0].result_commit.as_deref(), Some("c2"));
    let second = agents.last().unwrap();
    assert_eq!(second.commit.as_deref(), Some("c2"));
    f.executor
        .submit_report(session(second), &answer())
        .await
        .unwrap();
    assert_eq!(f.status(&run), R::Done);
}

/// The app quit after the action was claimed and before the answer was saved.
#[tokio::test]
async fn a_question_a_quit_interrupted_is_asked_again() {
    let mut f = Fixture::with_change(&[("README.md", "x\n")]);
    let run = f.save_routed(&routed(ROUTER, json!({}))).await;
    f.env.closing.store(true, Ordering::SeqCst);
    f.executor.drive(Some(&run)).await;
    assert_eq!((f.status(&run), f.choices(&run)), (R::Running, 0));
    f.restart();
    f.open_app().await;
    assert_eq!(f.chosen(&run).0, ["docs-reviewer"]);
}

#[tokio::test]
async fn a_choice_for_a_commit_that_moved_is_dropped() {
    let f = Fixture::with_change(&[("README.md", "x\n")]);
    let run = f.save_routed(&routed(ROUTER, json!({}))).await;
    f.host.shas.lock().unwrap().0 = Some("c2".into());
    f.executor.drive(Some(&run)).await;
    assert_eq!(f.choices(&run), 1);
    assert_eq!(f.chosen(&run).1.unwrap().commit.as_deref(), Some("c2"));
    assert!(f.sends().iter().all(|s| s.1.contains("`c2`")));

    let f = Fixture::with_change(&[("README.md", "x\n")]);
    let run = f.save_routed(&routed(ROUTER, json!({}))).await;
    f.host.shas.lock().unwrap().0 = None;
    f.executor.drive(Some(&run)).await;
    f.assert_no_choice(&run, "commit could not be read");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_question_two_tasks_find_is_asked_once() {
    for _ in 0..10 {
        let f = Fixture::with_change(&[("auth.rs", "x\n")]);
        let run = f.save_routed(&routed(ROUTER, json!({}))).await;
        let barrier = Arc::new(tokio::sync::Barrier::new(3));
        let tasks = (0..3).map(|_| {
            let (e, run, barrier) = (f.executor.clone(), run.clone(), barrier.clone());
            tokio::spawn(async move {
                barrier.wait().await;
                e.drive(Some(&run)).await;
            })
        });
        for task in futures::future::join_all(tasks).await {
            task.unwrap();
        }
        f.executor.drive(Some(&run)).await;
        assert_eq!(f.choices(&run), 1);
        assert_eq!((f.agents(&run).len(), f.sends().len()), (2, 2));
    }
}
