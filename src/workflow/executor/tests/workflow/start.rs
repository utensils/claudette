//! Starting a workflow as the owner does: from the catalog, with the bots as
//! they are in Settings.

use std::collections::BTreeSet;

use super::super::super::preflight::{
    Preflight, PreflightWorkflow, StartProblem, StartWorkflow, code,
};
use super::super::super::start_workflow::StartWorkflowError;
use super::*;
use crate::bots::test_support::approve;
use crate::workflow::catalog::owner::{StartedFrom, create_typed};
use crate::workflow::catalog::{self, Expected};
use crate::workflow::check_commands::COMMAND_KEY_PREFIX;
use crate::workflow::format::Definition;

mod refused;
mod run;

/// Plan, approve, build and review. This version can carry out all of it.
pub(super) fn agents_only() -> Value {
    json!({
        "plan": {"type": "agents", "stage": "in_flight", "use": ["planner"], "report": "plan",
                 "on": {"ready": "approve_plan"}},
        "approve_plan": {"type": "gate", "stage": "in_flight",
                         "on": {"approve": "build", "revise": "plan"}},
        "build": {"type": "agents", "stage": "in_flight", "title": "Build", "use": ["Builder"],
                  "access": "write", "on": {"completed": "review"}},
        "review": {"type": "agents", "stage": "in_review", "use": ["critic"],
                   "report": "findings", "on": {"clean": "done", "blocking": "done"}},
        "done": {"type": "end", "stage": "done"},
    })
}

fn check_step(needs_approval: bool) -> Value {
    json!({"type": "command", "stage": "in_flight", "run": ["make", "check"],
           "needs_approval": needs_approval, "on": {"passed": "done", "failed": "done"}})
}

/// A source control step this version cannot carry out.
fn merge() -> Value {
    json!({"type": "scm", "stage": "in_flight", "action": "merge_pull_request",
           "needs_approval": false, "on": {"merged": "done"}})
}

/// [`agents_only`] and then a check.
fn with_check() -> Value {
    let mut steps = agents_only();
    steps["review"]["on"]["clean"] = json!("checks");
    steps["checks"] = check_step(false);
    steps
}

fn definition(id: &str, start: &str, steps: Value) -> Definition {
    serde_json::from_value(json!({
        "version": 1, "id": id, "title": "Ship it", "start": start, "steps": steps,
    }))
    .unwrap()
}

impl Fixture {
    /// A trusted workspace with a clean branch, and the bots of
    /// [`agents_only`].
    pub(super) fn ready() -> Self {
        let f = Self::with_git();
        for (handle, format, permission) in [
            ("planner", AnswerFormat::Plan, BotPermission::Readonly),
            ("builder", AnswerFormat::Worker, BotPermission::Standard),
            ("critic", AnswerFormat::Findings, BotPermission::Readonly),
        ] {
            let bot = Bot {
                permission,
                ..text_bot(handle, format)
            };
            // Some of them have a built-in of the same name.
            add_app_bot(&f.db(), bot);
        }
        f
    }

    /// What the owner sends to start the app workflow `id` as it is now.
    pub(super) fn to_start(&self, id: &str) -> StartWorkflow {
        self.to_start_from(WorkflowSource::App, id)
    }

    pub(super) fn to_start_builtin(&self, id: &str) -> StartWorkflow {
        self.to_start_from(WorkflowSource::Builtin, id)
    }

    fn to_start_from(&self, source: WorkflowSource, id: &str) -> StartWorkflow {
        let listed = catalog::get_from(&self.db(), None, source, id).unwrap();
        StartWorkflow {
            workspace_id: "w1".into(),
            chat_session_id: Some(self.chat.clone()),
            chat_message_id: None,
            source,
            workflow_id: id.into(),
            shown_revision: listed.shown_revision.unwrap(),
            request: Some("Add a dark mode".into()),
            quote: None,
            commands: Default::default(),
        }
    }

    /// Save a workflow the owner typed, to start it.
    pub(super) fn typed(&self, start: &str, steps: Value) -> StartWorkflow {
        let definition = definition("ship", start, steps);
        create_typed(&self.db(), definition, Some(&StartedFrom::Blank)).unwrap();
        self.to_start("ship")
    }

    fn write_workflow(&self, steps: Value) {
        let dir = self.worktree().join(catalog::REPO_WORKFLOWS_DIR);
        std::fs::create_dir_all(&dir).unwrap();
        let text = serde_json::to_string(&definition("theirs", "plan", steps)).unwrap();
        std::fs::write(dir.join("theirs.json"), text).unwrap();
        self.git(&["add", "."]);
        self.git(&["commit", "-m", "workflow"]);
    }

    /// Commit a workflow file, to start it.
    fn repository_start(&self, steps: Value) -> StartWorkflow {
        self.write_workflow(steps);
        let source = WorkflowSource::Repository;
        let listed = catalog::get_from(&self.db(), Some("r1"), source, "theirs").unwrap();
        StartWorkflow {
            source,
            workflow_id: "theirs".into(),
            shown_revision: listed.shown_revision.unwrap(),
            ..self.to_start("ship")
        }
    }

    /// Nothing holds the marker of an untrusted workspace then.
    fn without_git_directory(&self) {
        std::fs::remove_dir_all(self.worktree().join(".git")).unwrap();
    }

    fn without_commits(&self) {
        std::fs::remove_dir_all(self.worktree().join(".git")).unwrap();
        self.git(&["init", "-b", "main"]);
    }

    async fn checked(&self, start: &StartWorkflow) -> Vec<StartProblem> {
        self.executor
            .preflight(&start.into())
            .await
            .unwrap()
            .problems
    }

    pub(super) async fn started(&self, start: StartWorkflow) -> String {
        let run = self.executor.start_workflow(start).await.unwrap();
        self.step_on(&run).await;
        run
    }

    fn run_count(&self) -> usize {
        self.db().list_workflow_runs("w1").unwrap().len()
    }

    fn remembered(&self) -> Vec<(String, String)> {
        let db = self.db();
        db.list_app_settings_with_prefix(COMMAND_KEY_PREFIX)
            .unwrap()
    }
}

fn codes(problems: &[StartProblem]) -> BTreeSet<&'static str> {
    problems.iter().map(|p| p.code).collect()
}
