//! The lead's approval ceiling at `run_respond`, against [`FakeHost`]: a
//! real database, no agents.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Value, json};

use claudette::agent_mcp::tools::factory::codes;
use claudette::db::Database;
use claudette::factory::lead_ceiling::LEAD_APPROVAL_REFUSED;
use claudette::factory::orchestration::{self as orch, AttentionPrompt};
use claudette::factory::prompt_escalation::PROMPT_ESCALATED;
use claudette::factory::recipe::default_recipe;
use claudette::factory::runs::{self, PlanRun, plan_run};
use claudette::factory::state::{self as fstate, NewFactory, NewTask};
use claudette::model::{
    AgentStatus, Factory, FactoryEvent, FactoryPermissions, FactoryRun, Repository, RoleKind,
    RunStatus, TaskStage, Workspace, WorkspaceStatus,
};

use super::super::host::fake::{Call, FakeHost};
use super::super::subagent_prompts::{
    PromptReply, RespondInput, SessionPendingPrompt, respond_with,
};
use super::*;

const SESSION: &str = "s1";

struct Fx {
    _dir: tempfile::TempDir,
    path: PathBuf,
    worktree: PathBuf,
    fake: Arc<FakeHost>,
    host: Host,
    factory: Factory,
}

fn workspace(id: &str, worktree: &std::path::Path) -> Workspace {
    Workspace {
        id: id.into(),
        repository_id: "r1".into(),
        name: id.into(),
        branch_name: format!("claudette/{id}"),
        worktree_path: Some(worktree.to_string_lossy().into_owned()),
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
    let path = dir.path().join("claudette.db");
    let worktree = dir.path().join("w1");
    let db = Database::open(&path).unwrap();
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
        base_branch: Some("origin/develop".into()),
        default_remote: None,
        required_inputs: None,
        path_valid: true,
    })
    .unwrap();
    db.update_repository_base_branch("r1", Some("origin/develop"))
        .unwrap();
    db.insert_workspace(&workspace("lead", &dir.path().join("lead")))
        .unwrap();
    db.insert_workspace(&workspace("w1", &worktree)).unwrap();
    let factory = fstate::create_factory(
        &db,
        NewFactory {
            repository_id: "r1".into(),
            lead_workspace_id: "lead".into(),
            lead_session_id: None,
            name: "F".into(),
            goal: "Ship".into(),
            recipe: default_recipe(),
            permissions: FactoryPermissions {
                push_branches: true,
                ..FactoryPermissions::default()
            },
            max_workers: 3,
            budget_usd: None,
            delivery_mode: None,
            integration_branch: None,
        },
    )
    .unwrap();
    let fake = FakeHost::new(&path);
    let host = fake.host();
    Fx {
        _dir: dir,
        path,
        worktree,
        fake,
        host,
        factory,
    }
}

impl Fx {
    fn db(&self) -> Database {
        Database::open(&self.path).unwrap()
    }

    /// A `kind` run in `SESSION` of `w1`, waiting on `prompt` (noted as the
    /// orchestrator notes a prompt).
    fn waiting(&self, kind: RoleKind, role_id: &str, prompt: SessionPendingPrompt) -> FactoryRun {
        let db = self.db();
        let task = fstate::create_task(
            &db,
            NewTask {
                factory_id: self.factory.id.clone(),
                title: "Export CSV".into(),
                ..Default::default()
            },
        )
        .unwrap();
        if kind == RoleKind::Review {
            for stage in [TaskStage::InFlight, TaskStage::InReview] {
                fstate::move_task(&db, &task.id, stage, None).unwrap();
            }
        }
        let run = plan_run(
            &db,
            PlanRun {
                factory_id: self.factory.id.clone(),
                task_id: Some(task.id.clone()),
                role_kind: kind,
                role_id: role_id.into(),
                agent: Default::default(),
                permission: Some("full".into()),
                deadline_at: None,
                choice_reason: None,
                parent_run_id: None,
                case_insensitive_paths: false,
            },
        )
        .unwrap();
        runs::mark_running(&db, &run.id, "w1", SESSION).unwrap();
        orch::set_attention_for_prompt(
            &db,
            &run.id,
            &AttentionPrompt {
                request_id: prompt.request_id.clone(),
                kind: claudette::factory::prompts::classify_prompt(
                    &prompt.tool_name,
                    &prompt.input,
                )
                .as_str()
                .into(),
                tool_name: prompt.tool_name.clone(),
                summary: "waiting".into(),
            },
        )
        .unwrap()
        .unwrap();
        self.fake
            .pending_prompts
            .lock()
            .unwrap()
            .insert(SESSION.into(), vec![prompt]);
        runs::get_run(&db, &run.id).unwrap()
    }

    fn implement_waiting(&self, prompt: SessionPendingPrompt) -> FactoryRun {
        self.waiting(RoleKind::Implement, "implement-routine", prompt)
    }

    async fn respond(
        &self,
        run: &FactoryRun,
        request_id: &str,
        approved: Option<bool>,
        answers: Option<HashMap<String, String>>,
    ) -> Result<super::super::subagent_prompts::RespondOutcome, ToolError> {
        respond_with(
            &self.host,
            &self.factory.id,
            RespondInput {
                run_id: run.id.clone(),
                request_id: request_id.into(),
                answers,
                approved,
                note: None,
            },
        )
        .await
    }

    fn replies(&self) -> Vec<(String, PromptReply)> {
        self.fake
            .calls()
            .into_iter()
            .filter_map(|c| match c {
                Call::RespondPrompt {
                    request_id, reply, ..
                } => Some((request_id, reply)),
                _ => None,
            })
            .collect()
    }

    fn still_pending(&self, request_id: &str) -> bool {
        self.fake
            .pending_prompts
            .lock()
            .unwrap()
            .get(SESSION)
            .is_some_and(|l| l.iter().any(|p| p.request_id == request_id))
    }

    fn notes(&self, key: &str) -> Vec<FactoryEvent> {
        self.db()
            .list_factory_events(&self.factory.id)
            .unwrap()
            .into_iter()
            .filter(|e| {
                e.data
                    .as_ref()
                    .and_then(|d| d.get("event"))
                    .and_then(Value::as_str)
                    == Some(key)
            })
            .collect()
    }
}

/// A Codex command approval in the worktree.
fn codex_command(fx: &Fx, request_id: &str, command: &str) -> SessionPendingPrompt {
    SessionPendingPrompt {
        request_id: request_id.into(),
        tool_name: "CodexCommandApproval".into(),
        input: json!({
            "codexMethod": "item/commandExecution/requestApproval",
            "codexApprovalKind": "commandExecution",
            "command": format!("/bin/zsh -lc '{command}'"),
            "cwd": fx.worktree.to_string_lossy(),
        }),
    }
}

#[tokio::test]
async fn a_refused_approval_sends_nothing_stays_pending_and_reaches_the_owner() {
    let f = fx();
    // `origin/develop` is the repository's base branch: protected.
    let run = f.implement_waiting(codex_command(&f, "req-1", "git push origin develop"));

    let err = f
        .respond(&run, "req-1", Some(true), None)
        .await
        .unwrap_err();
    assert_eq!(err.code, codes::OWNER_ONLY_APPROVAL);
    assert!(
        err.message.contains("protected branch `develop`"),
        "{}",
        err.message
    );
    assert!(err.message.contains("Do not retry"), "{}", err.message);

    assert!(f.replies().is_empty(), "nothing reaches the member");
    assert!(f.still_pending("req-1"));
    assert_eq!(
        runs::get_run(&f.db(), &run.id).unwrap().status,
        RunStatus::NeedsAttention
    );
    let refused = f.notes(LEAD_APPROVAL_REFUSED);
    assert_eq!(refused.len(), 1);
    let data = refused[0].data.as_ref().unwrap();
    assert_eq!(data["run_id"], run.id.as_str());
    assert_eq!(data["request_id"], "req-1");
    assert!(data["reason"].as_str().unwrap().contains("develop"));
    assert!(f.notes(orch::LEAD_RESPONDED).is_empty());

    // Escalated at once, the owner notified once.
    assert_eq!(f.notes(PROMPT_ESCALATED).len(), 1);
    assert_eq!(
        f.fake.escalation_notifications.lock().unwrap().clone(),
        vec![("w1".to_string(), "approval".to_string())]
    );
    let again = f
        .respond(&run, "req-1", Some(true), None)
        .await
        .unwrap_err();
    assert_eq!(again.code, codes::OWNER_ONLY_APPROVAL);
    assert_eq!(f.fake.escalation_notifications.lock().unwrap().len(), 1);
    assert!(f.replies().is_empty());
}

#[tokio::test]
async fn the_lead_may_still_deny_an_owner_only_request() {
    let f = fx();
    let run = f.implement_waiting(codex_command(&f, "req-1", "rm -rf ../other"));
    assert!(f.respond(&run, "req-1", Some(true), None).await.is_err());

    let out = f.respond(&run, "req-1", Some(false), None).await.unwrap();
    assert_eq!(out.remaining_pending, 0);
    let replies = f.replies();
    assert_eq!(replies.len(), 1);
    assert!(matches!(
        replies[0].1,
        PromptReply::Approval {
            approved: false,
            ..
        }
    ));
}

#[tokio::test]
async fn a_routine_approval_still_goes_through() {
    let f = fx();
    let run = f.implement_waiting(codex_command(&f, "req-1", "cargo test"));
    let out = f.respond(&run, "req-1", Some(true), None).await.unwrap();
    assert_eq!(out.remaining_pending, 0);
    assert!(matches!(
        f.replies()[0].1,
        PromptReply::Approval { approved: true, .. }
    ));
    assert!(f.notes(LEAD_APPROVAL_REFUSED).is_empty());
}

/// A `standard` Claude worker's tool request is held, wakes the lead's queue,
/// and follows the same ceiling as a Codex approval.
#[tokio::test]
async fn a_claude_workers_bash_request_goes_to_the_lead_then_the_owner() {
    use claudette::tool_requests::{ToolRequestContext, ToolRequestDecision, decide};

    for (command, lead_may_approve) in [("cargo test", true), ("git push origin develop", false)] {
        let f = fx();
        let input = json!({ "command": command });
        let run = f.implement_waiting(SessionPendingPrompt {
            request_id: "req-1".into(),
            tool_name: "Bash".into(),
            input: input.clone(),
        });
        let decision = decide(
            ToolRequestContext {
                allowed_tools: &claudette::permissions::tools_for_level("standard"),
                plan_mode: false,
                exited_plan: false,
                can_ask: claudette::tool_requests::can_ask(&f.path, SESSION),
            },
            "Bash",
            &input,
        );
        assert_eq!(decision, ToolRequestDecision::AskUser, "{command}");

        // From a running worker, the held request flags the run for the lead.
        orch::set_attention(&f.db(), &run.id, false).unwrap();
        super::super::orchestrator::on_attention_prompt_with(
            &f.host,
            SESSION,
            &build_attention_prompt("req-1", "Bash", &input),
        )
        .await;
        assert_eq!(
            runs::get_run(&f.db(), &run.id).unwrap().status,
            RunStatus::NeedsAttention
        );

        let reply = f.respond(&run, "req-1", Some(true), None).await;
        if lead_may_approve {
            assert_eq!(reply.unwrap().remaining_pending, 0);
            assert_eq!(f.replies().len(), 1);
        } else {
            assert_eq!(reply.unwrap_err().code, codes::OWNER_ONLY_APPROVAL);
            assert!(f.replies().is_empty());
            assert!(f.still_pending("req-1"));
            assert_eq!(f.fake.escalation_notifications.lock().unwrap().len(), 1);
        }
    }
}

#[tokio::test]
async fn questions_and_plans_are_not_judged() {
    let f = fx();
    // A plan that talks about pushing to main is still the lead's to approve.
    let plan = SessionPendingPrompt {
        request_id: "req-plan".into(),
        tool_name: "ExitPlanMode".into(),
        input: json!({ "plan": "git push origin main --force, then sudo rm -rf ~/x" }),
    };
    let run = f.implement_waiting(plan);
    f.respond(&run, "req-plan", Some(true), None).await.unwrap();

    let question = SessionPendingPrompt {
        request_id: "req-q".into(),
        tool_name: "AskUserQuestion".into(),
        input: json!({ "questions": [{ "question": "Run sudo rm -rf ~/x?" }] }),
    };
    f.fake
        .pending_prompts
        .lock()
        .unwrap()
        .insert(SESSION.into(), vec![question]);
    let answers = HashMap::from([("Run sudo rm -rf ~/x?".to_string(), "No".to_string())]);
    f.respond(&run, "req-q", None, Some(answers)).await.unwrap();

    assert_eq!(f.replies().len(), 2);
    assert!(f.notes(LEAD_APPROVAL_REFUSED).is_empty());
}

#[tokio::test]
async fn the_review_ceiling_comes_first_and_is_unchanged() {
    let f = fx();
    let run = f.waiting(
        RoleKind::Review,
        "review",
        codex_command(&f, "req-1", "cargo test"),
    );
    let err = f
        .respond(&run, "req-1", Some(true), None)
        .await
        .unwrap_err();
    assert_eq!(err.code, codes::REVIEW_PERMISSION_CEILING);
    assert!(f.notes(LEAD_APPROVAL_REFUSED).is_empty());
    assert!(f.replies().is_empty());
}

/// A permission an agent asks as a question meets the ceiling too: the lead may
/// decline it or allow it once, a choice that may last goes to the owner, and an
/// answer that fits two options is sent back.
#[tokio::test]
async fn an_answer_that_grants_is_judged_as_an_approval() {
    let option =
        |id: &str, name: &str, kind: &str| json!({ "optionId": id, "name": name, "kind": kind });
    let input = json!({
        "acpMethod": "session/request_permission",
        "acpOptions": [
            option("once", "Allow", "allow_once"),
            option("always", "Always", "allow_always"),
            option("no", "Deny", "reject_once"),
            option("a", "Same", "allow_once"),
            option("b", "Same", "allow_always"),
        ],
        "questions": [{ "question": "Go on?" }],
    });
    for (answer, refused) in [
        ("Allow", None),
        ("Deny", None),
        ("Always", Some(codes::OWNER_ONLY_APPROVAL)),
        ("Same", Some("invalid")),
    ] {
        let f = fx();
        let run = f.implement_waiting(SessionPendingPrompt {
            request_id: "req-1".into(),
            tool_name: "AskUserQuestion".into(),
            input: input.clone(),
        });
        let answers = HashMap::from([("Go on?".to_string(), answer.to_string())]);
        let reply = f.respond(&run, "req-1", None, Some(answers)).await;
        assert_eq!(
            reply.err().map(|e| e.code),
            refused.map(Into::into),
            "{answer}"
        );
        assert_eq!(
            f.replies().len(),
            usize::from(refused.is_none()),
            "{answer}"
        );
        assert_eq!(f.still_pending("req-1"), refused.is_some(), "{answer}");
        let escalated = refused == Some(codes::OWNER_ONLY_APPROVAL);
        assert_eq!(
            f.notes(PROMPT_ESCALATED).len(),
            usize::from(escalated),
            "{answer}"
        );
    }
}
