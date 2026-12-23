//! Prompt escalation against [`FakeHost`]: a real database, no agents.

use std::path::PathBuf;
use std::sync::Arc;

use chrono::Duration as Span;

use claudette::db::Database;
use claudette::factory::orchestration as orch;
use claudette::factory::prompt_escalation::{
    DEFAULT_PROMPT_ESCALATION_SECONDS, PROMPT_ESCALATED, PROMPT_ESCALATION_SETTING,
};
use claudette::factory::recipe::default_recipe;
use claudette::factory::runs::{self, PlanRun, plan_run};
use claudette::factory::state::{self as fstate, NewFactory, NewTask};
use claudette::model::{
    AgentStatus, Factory, FactoryEvent, FactoryPermissions, FactoryRun, Repository, RoleKind,
    RunStatus, Workspace, WorkspaceStatus,
};

use super::*;
use crate::backend::factory::live::host::SessionLiveness;
use crate::backend::factory::live::host::fake::FakeHost;
use crate::backend::factory::live::notifications::FACTORY_SUBAGENT_NOTIFICATIONS_KEY;
use crate::backend::factory::live::subagent_prompts::SessionPendingPrompt;
use crate::backend::factory::live::supervisor;

const SESSION: &str = "s1";

struct Fx {
    _dir: tempfile::TempDir,
    path: PathBuf,
    fake: Arc<FakeHost>,
    host: Host,
    factory: Factory,
}

fn workspace(id: &str) -> Workspace {
    Workspace {
        id: id.into(),
        repository_id: "r1".into(),
        name: id.into(),
        branch_name: format!("claudette/{id}"),
        worktree_path: Some(format!("/tmp/{id}")),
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
        base_branch: Some("main".into()),
        default_remote: None,
        required_inputs: None,
        path_valid: true,
    })
    .unwrap();
    for ws in ["lead", "w1"] {
        db.insert_workspace(&workspace(ws)).unwrap();
    }
    let factory = fstate::create_factory(
        &db,
        NewFactory {
            repository_id: "r1".into(),
            lead_workspace_id: "lead".into(),
            lead_session_id: None,
            name: "F".into(),
            goal: "Ship".into(),
            recipe: default_recipe(),
            permissions: FactoryPermissions::default(),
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
        fake,
        host,
        factory,
    }
}

/// The session `SESSION` is live and waiting on `request_id` in `fake`.
fn session_waits(fake: &FakeHost, request_id: &str) {
    fake.set_live(
        SESSION,
        SessionLiveness {
            needs_attention: true,
            ..Default::default()
        },
    );
    fake.pending_prompts.lock().unwrap().insert(
        SESSION.into(),
        vec![SessionPendingPrompt {
            request_id: request_id.into(),
            tool_name: "AskUserQuestion".into(),
            input: serde_json::json!({ "questions": [{ "question": "Commas?" }] }),
        }],
    );
}

impl Fx {
    fn db(&self) -> Database {
        Database::open(&self.path).unwrap()
    }

    /// An implement run in `SESSION` of `w1`, asking `req-1` through the
    /// orchestrator's own prompt hook.
    async fn asking(&self) -> FactoryRun {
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
        let run = plan_run(
            &db,
            PlanRun {
                factory_id: self.factory.id.clone(),
                task_id: Some(task.id.clone()),
                role_kind: RoleKind::Implement,
                role_id: "implement-routine".into(),
                agent: Default::default(),
                permission: Some("full".into()),
                deadline_at: Some(claudette::factory::stall::stamp(
                    Utc::now() + Span::hours(3),
                )),
                choice_reason: None,
                parent_run_id: None,
                case_insensitive_paths: false,
            },
        )
        .unwrap();
        let run = runs::mark_running(&db, &run.id, "w1", SESSION).unwrap();
        self.host.runtime().membership.bind(SESSION);
        session_waits(&self.fake, "req-1");
        super::super::orchestrator::on_attention_prompt_with(
            &self.host,
            SESSION,
            &orch::AttentionPrompt {
                request_id: "req-1".into(),
                kind: "question".into(),
                tool_name: "AskUserQuestion".into(),
                summary: "Commas or semicolons?".into(),
            },
        )
        .await;
        let run = runs::get_run(&db, &run.id).unwrap();
        assert_eq!(run.status, RunStatus::NeedsAttention);
        run
    }

    fn escalations(&self) -> Vec<FactoryEvent> {
        self.db()
            .list_factory_events(&self.factory.id)
            .unwrap()
            .into_iter()
            .filter(|e| {
                e.data
                    .as_ref()
                    .and_then(|d| d.get("event"))
                    .and_then(|v| v.as_str())
                    == Some(PROMPT_ESCALATED)
            })
            .collect()
    }
}

fn notified(fake: &FakeHost) -> Vec<(String, String)> {
    fake.escalation_notifications.lock().unwrap().clone()
}

fn late() -> DateTime<Utc> {
    Utc::now() + Span::seconds(DEFAULT_PROMPT_ESCALATION_SECONDS + 1)
}

#[tokio::test]
async fn two_ticks_and_a_restart_notify_the_owner_once() {
    let f = fx();
    // Subagent notifications off (the default). That the real notifier
    // ignores the setting is pinned in `notifications.rs`.
    f.db()
        .set_app_setting(FACTORY_SUBAGENT_NOTIFICATIONS_KEY, "false")
        .unwrap();
    let run = f.asking().await;

    // Not due yet: nothing.
    supervisor::tick(&f.host, Utc::now() + Span::seconds(60)).await;
    assert!(notified(&f.fake).is_empty());
    assert!(f.escalations().is_empty());

    // Due: one note, one notification, one refresh; the run keeps waiting.
    let now = late();
    let refreshes = f.fake.updated.lock().unwrap().len();
    supervisor::tick(&f.host, now).await;
    assert_eq!(
        notified(&f.fake),
        [("w1".to_string(), "question".to_string())]
    );
    assert!(f.fake.updated.lock().unwrap().len() > refreshes);
    let notes = f.escalations();
    assert_eq!(notes.len(), 1);
    let data = notes[0].data.as_ref().unwrap();
    assert_eq!(notes[0].run_id.as_deref(), Some(run.id.as_str()));
    assert_eq!(data["request_id"], "req-1");
    assert!(data["waited_seconds"].as_i64().unwrap() >= DEFAULT_PROMPT_ESCALATION_SECONDS);
    assert_eq!(
        runs::get_run(&f.db(), &run.id).unwrap().status,
        RunStatus::NeedsAttention
    );

    // The next tick: nothing more.
    supervisor::tick(&f.host, now + Span::seconds(30)).await;
    assert_eq!(notified(&f.fake).len(), 1);

    // A restart: fresh in-memory state, the same database, `req-1` still
    // pending on a live session, and a second prompt `req-2` that is due
    // too. Only `req-2` notifies, so the restarted tick did run.
    let fake2 = FakeHost::new(&f.path);
    let host2 = fake2.host();
    supervisor::load_membership(&host2);
    session_waits(&fake2, "req-1");
    fake2
        .pending_prompts
        .lock()
        .unwrap()
        .get_mut(SESSION)
        .unwrap()
        .push(SessionPendingPrompt {
            request_id: "req-2".into(),
            tool_name: "ExitPlanMode".into(),
            input: serde_json::json!({ "plan": "Split the parser" }),
        });
    super::super::orchestrator::on_attention_prompt_with(
        &host2,
        SESSION,
        &orch::AttentionPrompt {
            request_id: "req-2".into(),
            kind: "plan".into(),
            tool_name: "ExitPlanMode".into(),
            summary: "Split the parser".into(),
        },
    )
    .await;
    supervisor::tick(&host2, late() + Span::seconds(60)).await;
    assert_eq!(
        runs::get_run(&f.db(), &run.id).unwrap().status,
        RunStatus::NeedsAttention,
        "the restarted tick must see the run still waiting"
    );
    assert_eq!(notified(&fake2), [("w1".to_string(), "plan".to_string())]);
    let keys: Vec<String> = f
        .escalations()
        .iter()
        .map(|e| {
            e.data.as_ref().unwrap()["request_id"]
                .as_str()
                .unwrap()
                .to_string()
        })
        .collect();
    assert_eq!(keys, ["req-1", "req-2"]);
}

#[tokio::test]
async fn a_prompt_no_longer_pending_on_its_session_is_not_escalated() {
    let f = fx();
    let _run = f.asking().await;
    // The owner answered it in the run's chat; the log has no record yet.
    f.fake.pending_prompts.lock().unwrap().clear();
    supervisor::tick(&f.host, late()).await;
    assert!(notified(&f.fake).is_empty());
    assert!(f.escalations().is_empty());
}

#[tokio::test]
async fn a_prompt_the_lead_answered_is_not_escalated() {
    let f = fx();
    let run = f.asking().await;
    f.db()
        .insert_factory_event(
            &f.factory.id,
            run.task_id.as_deref(),
            Some(&run.id),
            claudette::model::FactoryEventKind::Note,
            "Lead answered question",
            Some(&serde_json::json!({
                "event": orch::LEAD_RESPONDED, "run_id": run.id, "request_id": "req-1",
            })),
        )
        .unwrap();
    watch(&f.host, late()).await.unwrap();
    assert!(notified(&f.fake).is_empty());
    assert!(f.escalations().is_empty());
}

#[tokio::test]
async fn threshold_zero_turns_escalation_off() {
    let f = fx();
    let _run = f.asking().await;
    f.db()
        .set_app_setting(PROMPT_ESCALATION_SETTING, "0")
        .unwrap();
    watch(&f.host, Utc::now() + Span::days(1)).await.unwrap();
    assert!(notified(&f.fake).is_empty());
    assert!(f.escalations().is_empty());
}

#[test]
fn the_supervisor_tick_runs_the_escalation_pass() {
    let src = include_str!("supervisor.rs");
    let tick = &src[src.find("pub(crate) async fn tick").unwrap()..];
    let tick = &tick[..tick.find("\n}\n").unwrap()];
    assert!(tick.contains("super::prompt_escalation::watch(host, now)"));
}
