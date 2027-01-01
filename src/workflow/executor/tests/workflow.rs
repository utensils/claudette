//! A run of a workflow, as opposed to bots called from a chat: the steps'
//! access, going on in a chat, and what the bots are told.

use super::super::super::Workflow;
use super::super::super::catalog::WorkflowSource;
use super::super::super::routing::tests::git;
use super::super::super::state::Why;
use super::super::super::store::{Bots, NewRun, WorkflowOrigin};
use super::*;
use crate::bots::BotSource;
use crate::workflow::command::{CommandOutput, CommandResult, Outcome};
use crate::workflow::pull_request::OPERATIONS;

mod access;
mod action;
mod answer;
#[cfg(unix)]
mod command;
mod commit;
#[cfg(unix)]
mod leftover;
mod progress;
mod prompt;
#[cfg(unix)]
mod pull_request;
mod session;
mod sleep;
mod start;

/// Plan, approve, build, check, review, and fix in the builder's chat.
pub(super) fn steps() -> Value {
    json!({
        "plan": {"type": "agents", "stage": "in_flight", "use": ["planner"], "report": "plan",
                 "on": {"ready": "approve_plan"}},
        "approve_plan": {"type": "gate", "stage": "in_flight",
                         "on": {"approve": "build", "revise": "plan"}},
        "build": {"type": "agents", "stage": "in_flight", "title": "Build", "use": ["builder"],
                  "access": "write", "on": {"completed": "checks"}},
        "checks": {"type": "command", "stage": "in_flight", "run": ["make", "check"],
                   "needs_approval": false, "on": {"passed": "review", "failed": "fix"}},
        "review": {"type": "agents", "stage": "in_review", "use": ["critic", "guard"],
                   "report": "findings", "on": {"clean": "done", "blocking": "fix"}},
        "fix": {"type": "agents", "stage": "in_flight", "use": ["builder"], "session": "build",
                "access": "write", "max_rounds": 9, "on": {"completed": "checks"}},
        "done": {"type": "end", "stage": "done"},
    })
}

pub(super) fn workflow(start: &str, steps: Value) -> Workflow {
    Workflow::from_value(json!({
        "version": 1, "id": "ship", "title": "Ship it", "start": start, "steps": steps,
    }))
    .unwrap()
}

/// `build`, and the run is over.
pub(super) fn only_build() -> Workflow {
    workflow(
        "build",
        json!({
            "build": {"type": "agents", "stage": "in_flight", "title": "Build", "use": ["builder"],
                      "access": "write", "on": {"completed": "done", "blocked": "done"}},
            "done": {"type": "end", "stage": "done"},
        }),
    )
}

/// The bots of [`steps`]. Both reviewers may do more than a review needs.
pub(super) fn cast() -> Bots {
    [
        ("planner", AnswerFormat::Plan, BotPermission::Readonly),
        ("builder", AnswerFormat::Worker, BotPermission::Standard),
        ("critic", AnswerFormat::Findings, BotPermission::Full),
        ("guard", AnswerFormat::Findings, BotPermission::Standard),
    ]
    .into_iter()
    .map(|(handle, format, permission)| (handle.into(), copy(handle, format, permission)))
    .collect()
}

pub(super) fn copy(handle: &str, format: AnswerFormat, permission: BotPermission) -> Value {
    let bot = Bot {
        permission,
        ..text_bot(handle, format)
    };
    let copy = BotCopy {
        agent: bot.agent.clone(),
        source: BotSource::App,
        instructions: format!("You are {handle}."),
        bot,
    };
    serde_json::to_value(copy).unwrap()
}

pub(super) fn worked(status: &str) -> Value {
    json!({"status": status, "prUrl": null, "branch": "claudette/ws", "checks": [],
           "decisions": [], "unverified": [], "summary": "did it"})
}

/// A command that ended with `exit_code` and printed `text`.
pub(super) fn ended(exit_code: i32, text: &str) -> CommandResult {
    CommandResult {
        outcome: match exit_code {
            0 => Outcome::Passed,
            exit_code => Outcome::Failed { exit_code },
        },
        output: CommandOutput {
            text: text.into(),
            dropped_bytes: 0,
        },
        duration_ms: 5,
        still_running: false,
        changed_files: None,
        changed_branch: None,
    }
}

/// A review with one blocking finding, or a clean one.
pub(super) fn reviewed(blocking: Option<(&str, i64, &str)>) -> Value {
    let finding = |(path, line, scenario): (&str, i64, &str)| {
        json!({"path": path, "line": line, "scenario": scenario, "fix": "guard it",
               "priority": "P1", "category": "correctness"})
    };
    let verdict = if blocking.is_some() {
        "changes_requested"
    } else {
        "approve"
    };
    let blocking: Vec<_> = blocking.into_iter().map(finding).collect();
    json!({"verdict": verdict, "blocking": blocking, "nits": ["a nit"], "risksChecked": [],
           "summary": "s"})
}

/// Wait until `done`, but not for ever.
pub(super) async fn until(what: &str, done: impl Fn() -> bool) {
    for _ in 0..600 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("{what} never happened");
}

impl Fixture {
    /// The workspace is a real repository, on a branch without changes.
    pub(super) fn with_git() -> Self {
        let f = Self::new();
        f.host.real_shas.store(true, Ordering::SeqCst);
        let repo = f.worktree();
        git(&repo, &["init", "-b", "main"]);
        for (key, value) in [
            ("user.name", "Owner"),
            ("user.email", "owner@example.com"),
            ("commit.gpgsign", "false"),
            ("core.hooksPath", ".git/hooks"),
        ] {
            git(&repo, &["config", key, value]);
        }
        f.write_file(".gitignore", "ignored\n");
        f.write_file("app.txt", "one\n");
        git(&repo, &["add", "."]);
        git(&repo, &["commit", "-m", "base"]);
        git(&repo, &["checkout", "-b", "claudette/ws"]);
        f
    }

    pub(super) fn worktree(&self) -> PathBuf {
        self.dir.path().join("repo")
    }

    pub(super) fn write_file(&self, name: &str, text: &str) {
        std::fs::write(self.worktree().join(name), text).unwrap();
    }

    /// What git prints.
    pub(super) fn git(&self, args: &[&str]) -> String {
        let done = crate::process::std_command("git")
            .args(args)
            .current_dir(self.worktree())
            .output()
            .unwrap();
        assert!(done.status.success(), "{args:?}: {done:?}");
        String::from_utf8_lossy(&done.stdout).trim().to_string()
    }

    /// Give the repository a remote, and a provider for it that the owner
    /// picked. Nobody works on `main` but those who made the repository.
    pub(super) fn add_provider(&self) -> Arc<Fake> {
        let remote = self.dir.path().join("remote.git");
        self.git(&["init", "--bare", "-b", "main", remote.to_str().unwrap()]);
        self.git(&["remote", "add", "origin", remote.to_str().unwrap()]);
        self.git(&["push", "origin", "main"]);
        self.scm_plugin("fake", &[]);
        self.pick_provider("fake");
        let fake = Arc::new(Fake::new(&remote, "claudette/ws"));
        *self.env.scm.lock().unwrap() = Some(fake.clone());
        fake
    }

    pub(super) fn pick_provider(&self, name: &str) {
        let key = "repo:r1:scm_provider";
        self.db().set_app_setting(key, name).unwrap();
    }

    /// Only its manifest counts here. [`Fake`] answers.
    pub(super) fn scm_plugin(&self, name: &str, tools: &[&str]) {
        self.scm_plugin_with(name, tools, &OPERATIONS);
    }

    pub(super) fn scm_plugin_with(&self, name: &str, tools: &[&str], operations: &[&str]) {
        let dir = self.plugin_dir().join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let manifest = json!({
            "name": name, "display_name": name, "version": "1.0.0", "description": "d",
            "kind": "scm", "operations": operations, "required_clis": tools,
            "remote_patterns": ["example.test"],
        });
        std::fs::write(dir.join("plugin.json"), manifest.to_string()).unwrap();
        std::fs::write(dir.join("init.lua"), "return {}").unwrap();
        self.load_plugins();
    }

    /// The workspace is on `branch`, and always was.
    pub(super) fn on_branch(&self, branch: &str) {
        self.git(&["checkout", "-B", branch]);
        let sql = format!("UPDATE workspaces SET branch_name = '{branch}'");
        self.db().execute_batch(&sql).unwrap();
    }

    pub(super) fn head_sha(&self) -> String {
        self.git(&["rev-parse", "HEAD"])
    }

    pub(super) fn new_run<'a>(
        &'a self,
        workflow: &'a Workflow,
        bots: &'a Bots,
        commit: &'a str,
    ) -> NewRun<'a> {
        NewRun {
            workspace_id: "w1",
            chat_session_id: &self.chat,
            chat_message_id: None,
            message: Some("Add a dark mode"),
            quote: None,
            workflow,
            bots,
            commit: Some(commit),
        }
    }

    /// Start a workflow, and let its first agents begin.
    pub(super) async fn start(&self, workflow: &Workflow, bots: &Bots) -> String {
        let head = self.head_sha();
        let origin = WorkflowOrigin {
            source: WorkflowSource::App,
        };
        let run = self.new_run(workflow, bots, &head);
        let run = store::start_workflow_run(&self.db(), &run, &origin).unwrap();
        self.step_on(&run).await;
        run
    }

    /// Carry out what is open once, agents only, so that a test can say how a
    /// command ended.
    pub(super) async fn step_on(&self, run: &str) {
        for open in store::open_actions(&self.db()).unwrap() {
            let kind = &open.action.as_ref().unwrap().kind;
            let agents = matches!(kind, ActionKind::RunAgent { .. });
            if open.run_id == run && agents {
                self.executor.carry_out(open, None).await;
            }
        }
    }

    pub(super) fn latest(&self, run: &str, bot: &str) -> WorkflowRunAgent {
        let agents = self.agents(run).into_iter();
        agents.rev().find(|a| a.bot == bot).unwrap()
    }

    /// `bot` gives its report, and its turn ends.
    pub(super) async fn reports(&self, run: &str, bot: &str, report: &Value) {
        let agent = self.latest(run, bot);
        assert_eq!(agent.status, A::Running, "{agent:?}");
        let session = session(&agent).to_string();
        let taken = self.executor.submit_report(&session, report).await;
        assert_eq!(taken, Ok(()));
        self.host.set_idle(&session);
        // Twice: to commit, and for what comes next.
        self.step_on(run).await;
        self.step_on(run).await;
    }

    pub(super) fn position(&self, run: &str) -> Position {
        store::load(&self.db(), run).unwrap().state.position
    }

    pub(super) fn why(&self, run: &str) -> Why {
        let state = store::load(&self.db(), run).unwrap().state;
        assert!(matches!(state.position, Position::AskOwner { .. }));
        state.problem.unwrap().why
    }

    pub(super) async fn owner_says(&self, run: &str, answer: &str, comment: Option<&str>) {
        let question = self.question(run);
        let answered = self
            .executor
            .answer_run_question_with(run, &question.action_id, answer, comment)
            .unwrap();
        assert!(matches!(answered, Applied::Changed(_)), "{answered:?}");
        self.step_on(run).await;
    }

    pub(super) fn shown(&self, run: &str) -> RunDetail {
        let db = self.db();
        run_detail(&db, db.get_workflow_run(run).unwrap().unwrap()).unwrap()
    }

    fn question(&self, run: &str) -> Question {
        self.shown(run).question.expect("a question")
    }

    /// The open command ends.
    pub(super) async fn command_ends(&self, run: &str, outcome: &str, result: &CommandResult) {
        let Position::Working { work, .. } = self.position(run) else {
            panic!("nothing runs");
        };
        let event = Event::Finished {
            action: work[0].action.clone(),
            outcome: outcome.into(),
            commit: Some(self.head_sha()),
        };
        let result = serde_json::to_value(result).unwrap();
        self.executor.apply(run, &event, Some(&result)).unwrap();
        self.step_on(run).await;
    }

    pub(super) fn last_send(&self) -> (String, String, SendSpec) {
        self.sends().pop().unwrap()
    }

    /// Up to where the builder is at work with an approved plan.
    pub(super) async fn building(&self) -> String {
        let run = self.start(&workflow("plan", steps()), &cast()).await;
        self.reports(&run, "planner", &json!({"plan": "1. Add a switch."}))
            .await;
        self.owner_says(&run, "approve", None).await;
        run
    }
}
