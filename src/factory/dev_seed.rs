//! Debug-only seeding of believable factories into a dev instance's
//! database, for looking at every factory surface without running a model.
//!
//! Compiled only with `debug_assertions` (see the `mod` line in
//! `factory/mod.rs`), so a release build has none of it. The entry point is
//! `cargo run -p claudette --example factory_seed -- <db>`, which refuses any
//! database outside the dev launcher's sandboxes; no Tauri command, IPC
//! method or UI reaches it.
//!
//! Everything goes through the same core functions the app uses (create,
//! plan, start, settle, review groups, approvals), then timestamps are moved
//! back so the board, Tracks and the dashboard show a day's history.
//!
//! **No agent can start in a seeded workspace:** every workspace is written
//! with no worktree, and `send_chat_message` refuses such a workspace
//! ("Workspace has no worktree") before it resolves a backend, saves the
//! user message or spawns anything. That covers the lead wake that Approve,
//! Request changes and the supervisor trigger.

use chrono::{DateTime, Duration, SecondsFormat, Utc};

use crate::db::Database;
use crate::model::{
    AgentStatus, ChatMessage, ChatRole, CostSource, Factory, FactoryPermissions, FactoryRun,
    FactoryTask, RecipeAgent, Repository, RoleKind, RunStatus, TaskRisk, TaskStage, TurnUsage,
    Workspace, WorkspaceStatus,
};

use super::journal;
use super::lead::{
    NewLeadRun, archive_factory_with_lead, complete_factory_with_lead, create_factory_with_lead,
};
use super::orchestration as orch;
use super::owner_review::request_task_changes;
use super::recipe;
use super::review_merge::{self, MergeStart, ReviewGroup};
use super::runs::{self, PlanRun, RunOutcome};
use super::state::{self, NewFactory, NewTask};

/// The active factory's name. Seeding refuses a database that already has it.
pub const ACTIVE_NAME: &str = "Checkout revamp";
pub const COMPLETED_NAME: &str = "Release 2.4 notes";
pub const ARCHIVED_NAME: &str = "Docs cleanup";
/// Marker in `choice_reason` of the runs [`rearm`] puts back.
const REARM_MARK: &str = "[seed:rearm]";

pub type SeedResult<T> = std::result::Result<T, String>;

fn err<E: std::fmt::Display>(e: E) -> String {
    e.to_string()
}

/// What [`seed`] wrote.
#[derive(Debug, Clone)]
pub struct Seeded {
    pub repository_id: String,
    pub active: Factory,
    pub completed: Factory,
    pub archived: Factory,
}

fn stamp(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Micros, true)
}

fn anthropic(model: &str) -> RecipeAgent {
    RecipeAgent {
        backend_id: Some("anthropic".into()),
        model: Some(model.into()),
        effort: None,
        prompt: None,
    }
}

fn codex() -> RecipeAgent {
    RecipeAgent {
        backend_id: Some("codex".into()),
        model: Some("gpt-6-sol".into()),
        effort: Some("high".into()),
        prompt: None,
    }
}

fn antigravity() -> RecipeAgent {
    RecipeAgent {
        backend_id: Some("antigravity".into()),
        model: Some("gemini-4-neon".into()),
        effort: None,
        prompt: None,
    }
}

/// The default recipe, routed across three backends: two reviewers with a
/// merge agent and an Antigravity fallback.
fn seed_recipe() -> crate::model::Recipe {
    let mut r = recipe::default_recipe();
    for role in &mut r.roles {
        match role.id.as_str() {
            "lead" => role.agents = vec![anthropic("opus")],
            "implement-routine" => role.agents = vec![codex()],
            "implement-risky" | "fix" => role.agents = vec![anthropic("sonnet")],
            "review" => {
                role.agents = vec![anthropic("opus"), codex()];
                role.fallback = vec![antigravity()];
                if let Some(m) = role.merge.as_mut() {
                    m.agent = anthropic("sonnet");
                }
            }
            _ => {}
        }
    }
    r
}

fn worker_report(summary: &str, pr: Option<&str>) -> serde_json::Value {
    serde_json::json!({
        "status": "completed",
        "prUrl": pr,
        "branch": "seed/branch",
        "checks": [
            {"command": "make test", "passed": true, "summary": "412 passed"},
            {"command": "make lint", "passed": true, "summary": "clean"}
        ],
        "decisions": ["Kept the existing public API."],
        "unverified": ["Windows rendering"],
        "summary": summary,
        "acceptanceMet": [0],
    })
}

fn review_report(approve: bool, summary: &str) -> serde_json::Value {
    let blocking = if approve {
        serde_json::json!([])
    } else {
        serde_json::json!([{
            "path": "src/checkout/limiter.rs",
            "line": 88,
            "scenario": "Two requests in the same millisecond both pass the limit.",
            "fix": "Take the slot inside the transaction.",
            "priority": "P1",
            "category": "correctness"
        }])
    };
    serde_json::json!({
        "verdict": if approve { "approve" } else { "changes_requested" },
        "blocking": blocking,
        "nits": ["Name the constant."],
        "risksChecked": [{"risk": "concurrency", "status": "checked"}],
        "summary": summary,
        "acceptanceMet": if approve { serde_json::json!([0, 1]) } else { serde_json::json!([0]) },
    })
}

/// The second panel member's report: the same race, plus a finding the
/// merge drops.
fn second_review_report() -> serde_json::Value {
    serde_json::json!({
        "verdict": "changes_requested",
        "blocking": [
            {
                "path": "src/checkout/limiter.rs",
                "line": 90,
                "scenario": "Concurrent requests can both take the last slot.",
                "fix": "Lock before reading the count.",
                "priority": "P2",
                "category": "reliability"
            },
            {
                "path": "src/checkout/limiter.rs",
                "line": 12,
                "scenario": "The window constant might be too small.",
                "fix": "Consider raising it.",
                "priority": "P3",
                "category": "design"
            }
        ],
        "nits": ["Name the constant."],
        "risksChecked": [{"risk": "concurrency", "status": "checked"}],
        "summary": "The limiter can over-admit.",
    })
}

/// The consolidated report of the seeded panel: one finding both reviewers
/// raised, one dropped. `ids` are the merging note's finding ids, in order.
fn merged_review_report(ids: &[String]) -> serde_json::Value {
    serde_json::json!({
        "verdict": "changes_requested",
        "blocking": [{
            "path": "src/checkout/limiter.rs",
            "line": 88,
            "scenario": "Two requests in the same millisecond both pass the limit.",
            "fix": "Take the slot inside the transaction.",
            "priority": "P1",
            "category": "correctness",
            "sources": [ids[0], ids[1]]
        }],
        "dropped": [{
            "source": ids[2],
            "reason": "Names no concrete failure."
        }],
        "nits": ["Name the constant."],
        "risksChecked": [{"risk": "concurrency", "status": "checked"}],
        "summary": "Changes requested: one race in the limiter. 2 of 2 reviewers reported.",
    })
}

/// How one seeded run ends.
enum End {
    /// Still running at the real "now" (deadline in an hour).
    Running,
    Attention,
    Done(i64, RunOutcome),
}

struct Seeder<'a> {
    db: &'a Database,
    base: DateTime<Utc>,
    now: DateTime<Utc>,
    event_cursor: i64,
    repo_id: String,
}

impl<'a> Seeder<'a> {
    fn at(&self, minutes: i64) -> DateTime<Utc> {
        self.base + Duration::minutes(minutes)
    }

    fn sql(&self, sql: &str, params: impl rusqlite::Params) -> SeedResult<()> {
        self.db.dev_seed_execute(sql, params).map(drop).map_err(err)
    }

    /// Move every event written since the last call to `minutes`.
    fn events_at(&mut self, minutes: i64) -> SeedResult<()> {
        let t = stamp(self.at(minutes));
        self.sql(
            "UPDATE factory_events SET created_at = ?1 WHERE id > ?2",
            rusqlite::params![t, self.event_cursor],
        )?;
        self.event_cursor = self.db.dev_seed_max_event_id().map_err(err)?;
        Ok(())
    }

    fn task_at(&self, task_id: &str, minutes: i64) -> SeedResult<()> {
        self.sql(
            "UPDATE factory_tasks SET updated_at = ?2 WHERE id = ?1",
            rusqlite::params![task_id, stamp(self.at(minutes))],
        )
    }

    /// A workspace with no worktree (so no agent can start in it) and its
    /// first chat session. Returns (workspace id, session id).
    fn workspace(&mut self, name: &str) -> SeedResult<(String, String)> {
        let id = uuid::Uuid::new_v4().to_string();
        self.db
            .insert_workspace(&Workspace {
                id: id.clone(),
                repository_id: self.repo_id.clone(),
                name: name.into(),
                branch_name: format!("seed/{name}"),
                worktree_path: None,
                status: WorkspaceStatus::Active,
                agent_status: AgentStatus::Idle,
                status_line: String::new(),
                created_at: String::new(),
                sort_order: 0,
                input_values: None,
                sleeping: false,
                code_trust: crate::model::CodeTrust::Trusted,
            })
            .map_err(err)?;
        let session = self
            .db
            .default_session_id_for_workspace(&id)
            .map_err(err)?
            .ok_or("insert_workspace made no session")?;
        Ok((id, session))
    }

    fn session(&self, workspace_id: &str, name: &str) -> SeedResult<String> {
        let s = self.db.create_chat_session(workspace_id).map_err(err)?;
        self.db.rename_chat_session(&s.id, name).map_err(err)?;
        Ok(s.id)
    }

    fn message(
        &mut self,
        workspace_id: &str,
        session: &str,
        role: ChatRole,
        content: &str,
        minutes: i64,
    ) -> SeedResult<String> {
        let id = uuid::Uuid::new_v4().to_string();
        self.db
            .insert_chat_message(&ChatMessage {
                id: id.clone(),
                workspace_id: workspace_id.into(),
                chat_session_id: session.into(),
                role,
                content: content.into(),
                cost_usd: None,
                duration_ms: None,
                created_at: String::new(),
                thinking: None,
                input_tokens: None,
                output_tokens: None,
                cache_read_tokens: None,
                cache_creation_tokens: None,
                scheduled_task_id: None,
                author: None,
            })
            .map_err(err)?;
        self.sql(
            "UPDATE chat_messages SET created_at = ?2 WHERE id = ?1",
            rusqlite::params![id, stamp(self.at(minutes))],
        )?;
        Ok(id)
    }

    /// `turns` usage rows for `session`, spread over [from, to] minutes.
    #[allow(clippy::too_many_arguments)]
    fn usage(
        &self,
        workspace_id: &str,
        session: &str,
        agent: &RecipeAgent,
        turns: i64,
        from: i64,
        to: i64,
        cost_per_turn: Option<f64>,
    ) -> SeedResult<()> {
        let backend = agent.backend_id.as_deref().unwrap_or("anthropic");
        let (kind, harness, source) = match backend {
            "codex" => ("codex_native", "codex_app_server", CostSource::Estimated),
            "antigravity" => ("antigravity", "antigravity_acp", CostSource::Estimated),
            _ => ("anthropic", "claude_code", CostSource::Reported),
        };
        for i in 0..turns {
            let minute = from + (to - from) * (i + 1) / (turns + 1);
            self.db
                .upsert_turn_usage(&TurnUsage {
                    message_id: uuid::Uuid::new_v4().to_string(),
                    chat_session_id: session.into(),
                    workspace_id: workspace_id.into(),
                    repository_id: Some(self.repo_id.clone()),
                    backend_id: Some(backend.into()),
                    backend_kind: Some(kind.into()),
                    harness: Some(harness.into()),
                    model: agent.model.clone(),
                    effort: agent.effort.clone(),
                    input_tokens: Some(4_000 + 700 * i),
                    output_tokens: Some(1_200 + 150 * i),
                    cache_read_tokens: Some(18_000 + 2_000 * i),
                    cache_creation_tokens: Some(900),
                    subagent_tokens: None,
                    cost_usd: cost_per_turn,
                    cost_source: cost_per_turn.map(|_| source),
                    duration_ms: Some(42_000),
                    created_at: stamp(self.at(minute)),
                })
                .map_err(err)?;
        }
        Ok(())
    }

    /// Plan, start and (maybe) settle one run, at the given minutes. Turns
    /// of usage are written inside its window.
    #[allow(clippy::too_many_arguments)]
    fn run(
        &mut self,
        factory: &Factory,
        task: &FactoryTask,
        kind: RoleKind,
        role: &str,
        agent: RecipeAgent,
        ws: (&str, &str),
        start: i64,
        end: End,
        id: Option<String>,
    ) -> SeedResult<FactoryRun> {
        let live = matches!(end, End::Running | End::Attention);
        let req = PlanRun {
            factory_id: factory.id.clone(),
            task_id: Some(task.id.clone()),
            role_kind: kind,
            role_id: role.into(),
            agent: agent.clone(),
            permission: Some(
                if kind == RoleKind::Review {
                    "review"
                } else {
                    "full"
                }
                .into(),
            ),
            deadline_at: live.then(|| stamp(self.now + Duration::hours(1))),
            choice_reason: Some(if live {
                format!("{REARM_MARK} picked by the seed")
            } else {
                "Picked by the seed for a believable board".into()
            }),
            parent_run_id: None,
            case_insensitive_paths: false,
        };
        let planned = match id {
            Some(id) => runs::plan_run_as(self.db, req, id),
            None => runs::plan_run(self.db, req),
        }
        .map_err(err)?;
        self.started(&planned, ws, start, end, &agent)
    }

    /// Start an already-planned run and settle it per `end`.
    fn started(
        &mut self,
        planned: &FactoryRun,
        (ws, session): (&str, &str),
        start: i64,
        end: End,
        agent: &RecipeAgent,
    ) -> SeedResult<FactoryRun> {
        self.sql(
            "UPDATE factory_runs SET created_at = ?2 WHERE id = ?1",
            rusqlite::params![planned.id, stamp(self.at(start - 1))],
        )?;
        if let Some(t) = &planned.task_id {
            self.task_at(t, start - 1)?;
        }
        self.events_at(start - 1)?;
        runs::mark_running(self.db, &planned.id, ws, session).map_err(err)?;
        self.sql(
            "UPDATE factory_runs SET started_at = ?2 WHERE id = ?1",
            rusqlite::params![planned.id, stamp(self.at(start))],
        )?;
        // Attaching the workspace stamps the task; keep the seeded time.
        if let Some(t) = &planned.task_id {
            self.task_at(t, start - 1)?;
        }
        self.events_at(start)?;
        let reported = agent.backend_id.as_deref() == Some("anthropic");
        let cost = match agent.backend_id.as_deref() {
            Some("antigravity") => None,
            _ if reported => Some(0.42),
            _ => Some(0.31),
        };
        let now_min = (self.now - self.base).num_minutes();
        match end {
            End::Running => {
                self.usage(ws, session, agent, 3, start, now_min, cost)?;
            }
            End::Attention => {
                self.usage(ws, session, agent, 2, start, now_min, cost)?;
                orch::set_attention(self.db, &planned.id, true).map_err(err)?;
                self.events_at(now_min - 6)?;
            }
            End::Done(finish, outcome) => {
                self.usage(ws, session, agent, 3, start, finish, cost)?;
                runs::settle_run(self.db, &planned.id, outcome).map_err(err)?;
                self.sql(
                    "UPDATE factory_runs SET finished_at = ?2 WHERE id = ?1",
                    rusqlite::params![planned.id, stamp(self.at(finish))],
                )?;
                self.events_at(finish)?;
            }
        }
        runs::get_run(self.db, &planned.id).map_err(err)
    }

    fn move_task(&mut self, task: &FactoryTask, to: TaskStage, minutes: i64) -> SeedResult<()> {
        state::move_task(self.db, &task.id, to, Some("Moved by the seed")).map_err(err)?;
        self.task_at(&task.id, minutes)?;
        self.events_at(minutes)
    }
}

fn completed(report: serde_json::Value) -> RunOutcome {
    RunOutcome::Completed {
        report: Some(report),
    }
}

/// Seed three factories into `db`: an active one with a lead, six live
/// worker workspaces and fourteen tasks across every stage and run status,
/// a completed one and an archived one. `repo_path` should be a throwaway
/// git repository (it may be removed from the app while testing).
pub fn seed(db: &Database, repo_path: &str) -> SeedResult<Seeded> {
    if db
        .list_factories()
        .map_err(err)?
        .iter()
        .any(|f| f.name == ACTIVE_NAME)
    {
        return Err(format!("{ACTIVE_NAME:?} already exists; use rearm instead"));
    }
    let now = Utc::now();
    let repo_id = uuid::Uuid::new_v4().to_string();
    db.insert_repository(&Repository {
        id: repo_id.clone(),
        path: repo_path.into(),
        name: "seed-shop".into(),
        path_slug: format!("seed-shop-{}", &repo_id[..8]),
        icon: None,
        created_at: String::new(),
        setup_script: None,
        custom_instructions: None,
        sort_order: 0,
        branch_rename_preferences: None,
        setup_script_auto_run: false,
        archive_script: None,
        archive_script_auto_run: false,
        base_branch: None,
        default_remote: None,
        required_inputs: None,
        path_valid: true,
    })
    .map_err(err)?;
    let mut s = Seeder {
        db,
        base: now - Duration::hours(10),
        now,
        event_cursor: 0,
        repo_id,
    };
    s.events_at(0)?;
    let completed_factory = seed_ended(&mut s, COMPLETED_NAME, true)?;
    let archived = seed_ended(&mut s, ARCHIVED_NAME, false)?;
    let active = seed_active(&mut s)?;
    Ok(Seeded {
        repository_id: s.repo_id.clone(),
        active,
        completed: completed_factory,
        archived,
    })
}

/// A small factory with one done task, then completed or archived.
fn seed_ended(s: &mut Seeder, name: &str, complete: bool) -> SeedResult<Factory> {
    let slug = name.to_lowercase().replace(' ', "-").replace('.', "");
    let (lead_ws, lead_session) = s.workspace(&format!("{slug}-lead"))?;
    let (factory, _) = create_factory_with_lead(
        s.db,
        new_factory(&s.repo_id, &lead_ws, name, "Tidy up before the release.", 2),
        vec![NewTask {
            title: format!("{name}: the one task"),
            spec: "Small and done.".into(),
            ..Default::default()
        }],
        lead_run(&lead_session),
    )
    .map_err(err)?;
    s.events_at(-60)?;
    let task = &state::list_tasks(s.db, &factory.id).map_err(err)?[0];
    let (ws, session) = s.workspace(&format!("{slug}-worker"))?;
    s.run(
        &factory,
        task,
        RoleKind::Implement,
        "implement-routine",
        codex(),
        (&ws, &session),
        -50,
        End::Done(-30, completed(worker_report("Done.", None))),
        None,
    )?;
    s.move_task(task, TaskStage::InReview, -29)?;
    s.move_task(task, TaskStage::AwaitingApproval, -28)?;
    s.move_task(task, TaskStage::Done, -20)?;
    s.usage(
        &lead_ws,
        &lead_session,
        &anthropic("opus"),
        2,
        -60,
        -20,
        Some(0.2),
    )?;
    state::detach_workspace(s.db, &task.id).map_err(err)?;
    s.task_at(&task.id, -20)?;
    s.db.delete_workspace(&ws).map_err(err)?;
    let ended = if complete {
        complete_factory_with_lead(s.db, &factory.id)
    } else {
        archive_factory_with_lead(s.db, &factory.id)
    }
    .map_err(err)?;
    s.events_at(-15)?;
    s.sql(
        "UPDATE factories SET created_at = ?2, updated_at = ?3 WHERE id = ?1",
        rusqlite::params![ended.id, stamp(s.at(-61)), stamp(s.at(-15))],
    )?;
    state::get_factory(s.db, &ended.id).map_err(err)
}

fn new_factory(repo: &str, lead_ws: &str, name: &str, goal: &str, max: i64) -> NewFactory {
    NewFactory {
        repository_id: repo.into(),
        lead_workspace_id: lead_ws.into(),
        lead_session_id: None,
        name: name.into(),
        goal: goal.into(),
        recipe: seed_recipe(),
        permissions: FactoryPermissions {
            push_branches: true,
            open_prs: true,
            ..Default::default()
        },
        max_workers: max,
        budget_usd: Some(40.0),
        delivery_mode: None,
        integration_branch: None,
    }
}

fn lead_run(session: &str) -> NewLeadRun {
    NewLeadRun {
        role_id: "lead".into(),
        agent: anthropic("opus"),
        permission: "full".into(),
        chat_session_id: session.into(),
        choice_reason: Some("The recipe's lead".into()),
    }
}

const TITLES: [&str; 14] = [
    "Rate-limit the checkout API",
    "Retry failed card captures",
    "Show tax lines per region",
    "Move sessions to the new store",
    "Address autocomplete",
    "Gift card balance check",
    "Order history pagination",
    "Webhook signature check",
    "Cart badge count",
    "Saved payment methods",
    "Refund reason codes",
    "Currency formatting",
    "Empty-cart state",
    "Checkout copy pass",
];

fn seed_active(s: &mut Seeder) -> SeedResult<Factory> {
    let (lead_ws, lead_session) = s.workspace("checkout-lead")?;
    let tasks: Vec<NewTask> = TITLES
        .iter()
        .map(|t| NewTask {
            title: (*t).into(),
            spec: format!("{t}. Keep the change small and covered by tests."),
            acceptance: vec!["Tests cover the new path.".into(), "Docs updated.".into()],
            out_of_scope: "Mobile.".into(),
            ..Default::default()
        })
        .collect();
    let (factory, _) = create_factory_with_lead(
        s.db,
        new_factory(
            &s.repo_id,
            &lead_ws,
            ACTIVE_NAME,
            "Make checkout faster and safer to change, one reviewed task at a time.",
            4,
        ),
        tasks,
        lead_run(&lead_session),
    )
    .map_err(err)?;
    s.sql(
        "UPDATE factories SET created_at = ?2 WHERE id = ?1",
        rusqlite::params![factory.id, stamp(s.at(0))],
    )?;
    s.sql(
        "UPDATE factory_tasks SET created_at = ?2, updated_at = ?2 WHERE factory_id = ?1",
        rusqlite::params![factory.id, stamp(s.at(0))],
    )?;
    s.events_at(0)?;
    let t = state::list_tasks(s.db, &factory.id).map_err(err)?;
    let id = |i: usize| t[i].id.clone();
    let f = &factory;

    // Backlog: a dependency, a blocked card, a risky card.
    state::update_task(
        s.db,
        &id(1),
        state::TaskPatch {
            depends_on: Some(vec![id(0)]),
            ..Default::default()
        },
    )
    .map_err(err)?;
    state::set_blocked(s.db, &id(2), "Waiting on tax-table access from finance.").map_err(err)?;
    state::update_task(
        s.db,
        &id(3),
        state::TaskPatch {
            risk: Some(TaskRisk::Risky),
            hot_files: Some(vec!["src/session/store.rs".into()]),
            ..Default::default()
        },
    )
    .map_err(err)?;
    journal::record_decision(s.db, &f.id, None, "Reviews use a different model family.")
        .map_err(err)?;
    journal::record_decision(
        s.db,
        &f.id,
        Some(&id(3)),
        "Sessions move behind a flag first.",
    )
    .map_err(err)?;
    journal::record_lesson(s.db, &f.id, None, "Run the tax fixtures before review.")
        .map_err(err)?;
    s.events_at(5)?;
    for task in &t[..4] {
        s.task_at(&task.id, 5)?;
    }

    // Six live worker workspaces.
    let mut w = Vec::new();
    for slug in [
        "autocomplete",
        "gift-card",
        "webhooks",
        "cart-badge",
        "saved-cards",
        "refunds",
    ] {
        w.push(s.workspace(&format!("checkout-{slug}"))?);
    }
    let ws = |i: usize| (w[i].0.as_str(), w[i].1.as_str());

    // 4: running (Claude).
    let t4 = &t[4];
    s.run(
        f,
        t4,
        RoleKind::Implement,
        "implement-risky",
        anthropic("sonnet"),
        ws(0),
        520,
        End::Running,
        None,
    )?;
    // 5: needs attention (Codex).
    s.run(
        f,
        &t[5],
        RoleKind::Implement,
        "implement-routine",
        codex(),
        ws(1),
        480,
        End::Attention,
        None,
    )?;

    // 6: failed in a workspace that no longer exists: stalled in flight.
    let (gone_ws, gone_session) = s.workspace("checkout-order-history")?;
    s.run(
        f,
        &t[6],
        RoleKind::Implement,
        "implement-routine",
        antigravity(),
        (&gone_ws, &gone_session),
        300,
        End::Done(
            340,
            RunOutcome::Failed {
                error: "The agent exited before reporting.".into(),
            },
        ),
        None,
    )?;
    state::detach_workspace(s.db, &t[6].id).map_err(err)?;
    s.task_at(&t[6].id, 340)?;
    s.db.delete_workspace(&gone_ws).map_err(err)?;

    // 7: review group of two (one on its fallback), merge, fix, then a
    // second review that timed out: stalled in review with a fix round.
    let (w7, s7) = ws(2);
    let t7 = &t[7];
    s.run(
        f,
        t7,
        RoleKind::Implement,
        "implement-routine",
        codex(),
        (w7, s7),
        60,
        End::Done(
            150,
            completed(worker_report(
                "Signature check added.",
                Some("https://github.com/example/shop/pull/123"),
            )),
        ),
        None,
    )?;
    state::link_pr(
        s.db,
        &t7.id,
        Some(123),
        Some("https://github.com/example/shop/pull/123"),
    )
    .map_err(err)?;
    let members = vec![
        uuid::Uuid::new_v4().to_string(),
        uuid::Uuid::new_v4().to_string(),
    ];
    let group = ReviewGroup {
        group_id: review_merge::new_group_id(),
        factory_id: f.id.clone(),
        task_id: Some(t7.id.clone()),
        role_id: "review".into(),
        members: members.clone(),
        sealed_at: String::new(),
    };
    review_merge::seal_group(s.db, &group).map_err(err)?;
    let r1 = s.session(w7, "Review · Claude (opus)")?;
    let r2 = s.session(w7, "Review · Antigravity (gemini-4-neon)")?;
    s.run(
        f,
        t7,
        RoleKind::Review,
        "review",
        anthropic("opus"),
        (w7, &r1),
        155,
        End::Done(
            185,
            completed(review_report(false, "One race in the limiter.")),
        ),
        Some(members[0].clone()),
    )?;
    let fb = s.run(
        f,
        t7,
        RoleKind::Review,
        "review",
        antigravity(),
        (w7, &r2),
        156,
        End::Done(190, completed(second_review_report())),
        Some(members[1].clone()),
    )?;
    review_merge::record_fallback(s.db, &fb, &codex(), "Codex is signed out", None).map_err(err)?;
    s.events_at(156)?;
    let role = recipe::resolve_role(&f.recipe, "review").map_err(err)?;
    let merge =
        match review_merge::start_group_merge(s.db, &group, &role, anthropic("sonnet"), None)
            .map_err(err)?
        {
            MergeStart::Started(run) => *run,
            _ => return Err("the review group did not start its merge".into()),
        };
    let merge_ids: Vec<String> = review_merge::planned_merge_inputs(s.db, &merge)
        .map_err(err)?
        .0
        .sources
        .iter()
        .map(|source| source.id.clone())
        .collect();
    if merge_ids.len() != 3 {
        return Err(format!(
            "the seeded panel has {} findings, not 3",
            merge_ids.len()
        ));
    }
    let rm = s.session(w7, "Review · merge")?;
    s.started(
        &merge,
        (w7, &rm),
        192,
        End::Done(200, completed(merged_review_report(&merge_ids))),
        &anthropic("sonnet"),
    )?;
    s.run(
        f,
        t7,
        RoleKind::Fix,
        "fix",
        anthropic("sonnet"),
        (w7, s7),
        205,
        End::Done(
            240,
            completed(worker_report(
                "Slot taken in the transaction.",
                Some("https://github.com/example/shop/pull/123"),
            )),
        ),
        None,
    )?;
    let r3 = s.session(w7, "Review · Claude (opus)")?;
    s.run(
        f,
        t7,
        RoleKind::Review,
        "review",
        anthropic("opus"),
        (w7, &r3),
        245,
        End::Done(305, RunOutcome::TimedOut),
        None,
    )?;

    // 8: implement done, one review stopped by the owner, one queued now.
    let (w8, s8) = ws(3);
    let t8 = &t[8];
    s.run(
        f,
        t8,
        RoleKind::Implement,
        "implement-routine",
        codex(),
        (w8, s8),
        200,
        End::Done(
            260,
            completed(worker_report(
                "Badge follows the cart.",
                Some("https://github.com/example/shop/pull/124"),
            )),
        ),
        None,
    )?;
    state::link_pr(
        s.db,
        &t8.id,
        Some(124),
        Some("https://github.com/example/shop/pull/124"),
    )
    .map_err(err)?;
    let r8 = s.session(w8, "Review · Claude (opus)")?;
    s.run(
        f,
        t8,
        RoleKind::Review,
        "review",
        anthropic("opus"),
        (w8, &r8),
        270,
        End::Done(
            290,
            RunOutcome::Stopped {
                reason: Some("Stopped by the owner".into()),
            },
        ),
        None,
    )?;
    let queued = runs::plan_run(
        s.db,
        PlanRun {
            factory_id: f.id.clone(),
            task_id: Some(t8.id.clone()),
            role_kind: RoleKind::Review,
            role_id: "review".into(),
            agent: anthropic("opus"),
            permission: Some("review".into()),
            deadline_at: None,
            choice_reason: Some(format!("{REARM_MARK} queued by the seed")),
            parent_run_id: None,
            case_insensitive_paths: false,
        },
    )
    .map_err(err)?;
    let now_min = (s.now - s.base).num_minutes();
    s.sql(
        "UPDATE factory_runs SET created_at = ?2 WHERE id = ?1",
        rusqlite::params![queued.id, stamp(s.now)],
    )?;
    s.events_at(now_min)?;

    // 9: awaiting approval, approval pending. Risky, PR linked.
    let (w9, s9) = ws(4);
    let t9 = &t[9];
    state::update_task(
        s.db,
        &t9.id,
        state::TaskPatch {
            risk: Some(TaskRisk::Risky),
            ..Default::default()
        },
    )
    .map_err(err)?;
    s.run(
        f,
        t9,
        RoleKind::Implement,
        "implement-risky",
        anthropic("sonnet"),
        (w9, s9),
        120,
        End::Done(
            230,
            completed(worker_report(
                "Cards saved with the vault token.",
                Some("https://github.com/example/shop/pull/125"),
            )),
        ),
        None,
    )?;
    state::link_pr(
        s.db,
        &t9.id,
        Some(125),
        Some("https://github.com/example/shop/pull/125"),
    )
    .map_err(err)?;
    let r9 = s.session(w9, "Review · Claude (opus)")?;
    s.run(
        f,
        t9,
        RoleKind::Review,
        "review",
        anthropic("opus"),
        (w9, &r9),
        235,
        End::Done(270, completed(review_report(true, "Approve."))),
        None,
    )?;
    s.move_task(t9, TaskStage::AwaitingApproval, 275)?;
    journal::add_owner_action(
        s.db,
        &f.id,
        Some(&t9.id),
        "Approve Saved payment methods (PR #125)",
    )
    .map_err(err)?;
    s.events_at(276)?;

    // 10: awaiting approval, the owner requested changes.
    let (w10, s10) = ws(5);
    let t10 = &t[10];
    s.run(
        f,
        t10,
        RoleKind::Implement,
        "implement-routine",
        codex(),
        (w10, s10),
        140,
        End::Done(
            250,
            completed(worker_report(
                "Reason codes added.",
                Some("https://github.com/example/shop/pull/126"),
            )),
        ),
        None,
    )?;
    state::link_pr(
        s.db,
        &t10.id,
        Some(126),
        Some("https://github.com/example/shop/pull/126"),
    )
    .map_err(err)?;
    let r10 = s.session(w10, "Review · Claude (opus)")?;
    s.run(
        f,
        t10,
        RoleKind::Review,
        "review",
        anthropic("opus"),
        (w10, &r10),
        255,
        End::Done(285, completed(review_report(true, "Approve."))),
        None,
    )?;
    s.move_task(t10, TaskStage::AwaitingApproval, 290)?;
    journal::add_owner_action(
        s.db,
        &f.id,
        Some(&t10.id),
        "Approve Refund reason codes (PR #126)",
    )
    .map_err(err)?;
    s.events_at(291)?;
    request_task_changes(
        s.db,
        &f.id,
        &t10.id,
        "Use the finance team's code list, not ours.\nThe list is in the shared drive.",
    )
    .map_err(err)?;
    s.events_at(320)?;

    // 11-13: done, workspaces gone. 11 had two fix rounds.
    for (i, start) in [(11usize, 20i64), (12, 40), (13, 90)] {
        let task = &t[i];
        let (dw, ds) = s.workspace(&format!("checkout-done-{i}"))?;
        let pr = format!("https://github.com/example/shop/pull/{}", 100 + i);
        s.run(
            f,
            task,
            RoleKind::Implement,
            "implement-routine",
            codex(),
            (&dw, &ds),
            start,
            End::Done(start + 40, completed(worker_report("Done.", Some(&pr)))),
            None,
        )?;
        state::link_pr(s.db, &task.id, Some(100 + i as i64), Some(&pr)).map_err(err)?;
        let mut at = start + 45;
        let rounds = if i == 11 { 2 } else { 0 };
        for round in 0..=rounds {
            let rs = s.session(&dw, "Review · Claude (opus)")?;
            let approve = round == rounds;
            s.run(
                f,
                task,
                RoleKind::Review,
                "review",
                anthropic("opus"),
                (&dw, &rs),
                at,
                End::Done(at + 15, completed(review_report(approve, "Round done."))),
                None,
            )?;
            at += 20;
            if !approve {
                s.run(
                    f,
                    task,
                    RoleKind::Fix,
                    "fix",
                    anthropic("sonnet"),
                    (&dw, &ds),
                    at,
                    End::Done(at + 20, completed(worker_report("Fixed.", Some(&pr)))),
                    None,
                )?;
                at += 25;
            }
        }
        s.move_task(task, TaskStage::AwaitingApproval, at)?;
        let action = journal::add_owner_action(s.db, &f.id, Some(&task.id), "Approve and merge")
            .map_err(err)?;
        s.events_at(at + 1)?;
        journal::complete_owner_action(s.db, &f.id, action.id, "Merged").map_err(err)?;
        s.events_at(at + 10)?;
        s.move_task(task, TaskStage::Done, at + 12)?;
        state::detach_workspace(s.db, &task.id).map_err(err)?;
        s.task_at(&task.id, at + 12)?;
        s.db.delete_workspace(&dw).map_err(err)?;
    }

    // An untagged owner action, open, and one done.
    journal::add_owner_action(s.db, &f.id, None, "Add the STRIPE_TEST_KEY secret to CI")
        .map_err(err)?;
    s.events_at(330)?;
    let done = journal::add_owner_action(s.db, &f.id, None, "Grant the bot access to the repo")
        .map_err(err)?;
    s.events_at(10)?;
    journal::complete_owner_action(s.db, &f.id, done.id, "Done").map_err(err)?;
    s.events_at(now_min - 1)?;

    // The lead's chat: enough to scroll, with its usage.
    let lead = anthropic("opus");
    for i in 0..24 {
        let minute = 5 + i * 24;
        let (role, text) = if i % 2 == 0 {
            (
                ChatRole::User,
                format!("Status check {}: anything for me?", i / 2 + 1),
            )
        } else {
            (
                ChatRole::Assistant,
                format!(
                    "Board update {}: two workers running, one review waiting, \
                     nothing needs you right now. I moved the next backlog card \
                     forward and recorded the reason as a decision.",
                    i / 2 + 1
                ),
            )
        };
        s.message(&lead_ws, &lead_session, role, &text, minute)?;
    }
    s.usage(&lead_ws, &lead_session, &lead, 12, 5, now_min, Some(0.18))?;

    // The lead has heard about everything so far.
    while let Some(batch) = orch::pending_wake(s.db, &f.id).map_err(err)? {
        if !orch::advance_wake(s.db, &batch).map_err(err)? {
            break;
        }
    }
    s.sql(
        "UPDATE factories SET updated_at = ?2 WHERE id = ?1",
        rusqlite::params![f.id, stamp(s.now)],
    )?;
    state::get_factory(s.db, &f.id).map_err(err)
}

/// Put the seed's running, needs-attention and queued runs back after the
/// app's supervisor settled them (it fails runs whose session has no live
/// agent within 30 s, and queued runs after 5 minutes). Returns how many
/// runs it changed.
pub fn rearm(db: &Database) -> SeedResult<usize> {
    let now = stamp(Utc::now());
    let pattern = format!("{REARM_MARK}%");
    let mut changed = 0;
    for (status, like) in [
        (RunStatus::Running, format!("{REARM_MARK} picked%")),
        (RunStatus::Queued, format!("{REARM_MARK} queued%")),
    ] {
        changed += db
            .dev_seed_execute(
                "UPDATE factory_runs SET status = ?1, finished_at = NULL, error = NULL,
                        deadline_at = CASE WHEN ?1 = 'running' THEN ?3 ELSE deadline_at END,
                        created_at = CASE WHEN ?1 = 'queued' THEN ?4 ELSE created_at END
                 WHERE choice_reason LIKE ?2",
                rusqlite::params![
                    status.as_str(),
                    like,
                    stamp(Utc::now() + Duration::hours(1)),
                    now
                ],
            )
            .map_err(err)?;
    }
    // The one that was waiting on a person goes back to needs_attention.
    db.dev_seed_execute(
        "UPDATE factory_runs SET status = 'needs_attention'
             WHERE choice_reason LIKE ?1 AND backend_id = 'codex' AND role_kind = 'implement'",
        [pattern],
    )
    .map_err(err)?;
    Ok(changed)
}

/// Hold the active seeded factory's lead wakes, as an owner Stop in the
/// lead tab does, so the header's "wakes held" line can be looked at.
pub fn hold(db: &Database) -> SeedResult<bool> {
    let factory = db
        .list_factories()
        .map_err(err)?
        .into_iter()
        .find(|f| f.name == ACTIVE_NAME)
        .ok_or_else(|| format!("no {ACTIVE_NAME:?}; seed first"))?;
    super::lead_hold::hold_wakes(db, &factory).map_err(err)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::factory::status;
    use crate::factory::usage::factory_usage;
    use crate::model::FactoryStatus;
    use std::collections::HashSet;

    #[test]
    fn seed_writes_a_factory_the_snapshot_reads() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("claudette.db");
        seed(&Database::open(&path).unwrap(), "/tmp/seed-shop").unwrap();

        // Read back through a fresh open, as the app does.
        let db = Database::open(&path).unwrap();
        let all = db.list_factories().unwrap();
        let by = |n: &str| all.iter().find(|f| f.name == n).unwrap();
        assert_eq!(by(COMPLETED_NAME).status, FactoryStatus::Completed);
        assert_eq!(by(ARCHIVED_NAME).status, FactoryStatus::Archived);
        let f = by(ACTIVE_NAME);
        assert_eq!(f.status, FactoryStatus::Active);

        let snap = status::factory_status(&db, &f.id).unwrap();
        let totals: Vec<(TaskStage, usize)> =
            snap.stages.iter().map(|c| (c.stage, c.total)).collect();
        assert_eq!(
            totals,
            vec![
                (TaskStage::Backlog, 4),
                (TaskStage::InFlight, 3),
                (TaskStage::InReview, 2),
                (TaskStage::AwaitingApproval, 2),
                (TaskStage::Done, 3),
            ]
        );
        let cards: Vec<_> = snap.stages.iter().flat_map(|c| c.tasks.iter()).collect();
        assert!(cards.iter().any(|t| t.blocked));
        assert!(cards.iter().any(|t| t.risk == TaskRisk::Risky));
        assert!(cards.iter().any(|t| t.stalled));
        assert!(cards.iter().any(|t| !t.waiting_on.is_empty()));
        assert!(cards.iter().any(|t| t.fix_rounds > 0));
        assert!(cards.iter().any(|t| t.pr_url.is_some()));
        assert_eq!(
            cards
                .iter()
                .filter(|t| t.pending_approval_action_id.is_some())
                .count(),
            1
        );
        assert!(cards.iter().any(|t| t.changes_requested.is_some()));
        let timeline = crate::factory::insights::factory_insights(&db, &f.id)
            .unwrap()
            .timeline;
        assert!(
            serde_json::to_string(&timeline)
                .unwrap()
                .contains("needs_attention"),
            "the attention band needs its note"
        );

        let runs = db.list_factory_runs(&f.id).unwrap();
        let statuses: HashSet<_> = runs.iter().map(|r| r.status).collect();
        for st in RunStatus::ALL {
            assert!(statuses.contains(st), "no run is {st}");
        }
        let backends: HashSet<_> = runs.iter().filter_map(|r| r.backend_id.clone()).collect();
        assert_eq!(backends.len(), 3, "{backends:?}");
        // The merged report passes the accounting check: it settles
        // completed with its sourced finding and its dropped one.
        let merge = runs
            .iter()
            .find(|r| r.role_kind == RoleKind::MergeReview)
            .expect("a merge run");
        assert_eq!(merge.status, RunStatus::Completed, "{:?}", merge.error);
        let report = merge.report.as_ref().expect("a merged report");
        assert_eq!(
            report["blocking"][0]["raisedBy"].as_array().unwrap().len(),
            2
        );
        assert_eq!(report["dropped"].as_array().unwrap().len(), 1);
        assert_eq!(review_merge::groups(&db, &f.id).unwrap().len(), 1);
        assert!(
            review_merge::unresolved_groups(&db, &f.id)
                .unwrap()
                .is_empty()
        );

        let usage = factory_usage(&db, &f.id).unwrap();
        assert!(usage.spent_usd > usage.estimated_usd && usage.estimated_usd > 0.0);

        // Every workspace has a session (or every open fails) and no worktree.
        for w in db.list_workspaces().unwrap() {
            assert!(w.worktree_path.is_none());
            assert!(
                db.default_session_id_for_workspace(&w.id)
                    .unwrap()
                    .is_some()
            );
        }
        // Nothing left for a lead wake.
        assert!(orch::pending_wake(&db, &f.id).unwrap().is_none());
        // A second seed is refused.
        assert!(seed(&db, "/tmp/seed-shop").is_err());
    }

    #[test]
    fn the_seeded_factory_has_a_sensible_overview() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("claudette.db");
        seed(&Database::open(&path).unwrap(), "/tmp/seed-shop").unwrap();
        let db = Database::open(&path).unwrap();
        let all = db.list_factories().unwrap();
        let f = all.iter().find(|f| f.name == ACTIVE_NAME).unwrap();
        let now = Utc::now();
        let o =
            crate::factory::overview::factory_overview(&db, &f.id, now - Duration::hours(6), now)
                .unwrap();
        // The approval ask and the run asking a question wait on the owner.
        assert_eq!(
            o.health.kind,
            crate::model::factory_overview::HealthKind::WaitingOnYou
        );
        assert!(o.needs_you.len() >= 2, "{:?}", o.needs_you);
        // Four worker slots, every live run in one (a review round is one
        // lane), past max_workers if need be.
        assert_eq!(o.max_workers, 4);
        assert_eq!(o.lanes.len(), 4, "{:#?}", o.lanes);
        // Two implement runs (running, asking) hold worker slots; a queued
        // review round is a third lane but takes no slot.
        assert_eq!((o.workers_busy, o.lanes_busy), (2, 3));
        assert_eq!(o.capacity_left, 2);
        // An empty slot's cost is +0.0, never -0.0.
        assert!(
            o.lanes
                .iter()
                .filter_map(|l| l.run.as_ref())
                .all(|r| r.cost_usd.is_sign_positive())
        );
        assert_eq!((o.done, o.total), (3, 14));
        assert!(o.acceptance.values().any(|a| a.met > 0));
        assert!(!o.up_next.is_empty() && !o.finished.is_empty());
        // At the same `now`: the health counts seconds.
        let rows = crate::factory::insights::factories_overview_with(
            &db,
            now - Duration::hours(6),
            now,
            &crate::factory::stall::StallInputs::from_settings(&db).unwrap(),
        )
        .unwrap();
        let row = rows.iter().find(|r| r.factory_id == f.id).unwrap();
        assert_eq!(row.health.as_ref(), Some(&o.health));
        assert_eq!(
            (row.workers_busy, row.lanes_busy, row.capacity_left),
            (o.workers_busy, o.lanes_busy, o.capacity_left)
        );
        assert_eq!(row.repository_id, f.repository_id);
    }

    #[test]
    fn rearm_restores_what_the_supervisor_settles() {
        let db = Database::open_in_memory().unwrap();
        let seeded = seed(&db, "/tmp/seed-shop").unwrap();
        let live = runs::LiveSessions {
            session_ids: Default::default(),
            captured_at: Utc::now() + Duration::seconds(1),
            spawning_run_ids: Default::default(),
        };
        assert!(hold(&db).unwrap());
        assert!(super::super::lead_hold::wakes_held(&db, &seeded.active.id).unwrap());
        let settled = runs::reconcile(&db, &live, Utc::now() + Duration::minutes(10)).unwrap();
        assert_eq!(settled.len(), 3);
        assert_eq!(rearm(&db).unwrap(), 3);
        let statuses: HashSet<_> = db
            .list_factory_runs(&seeded.active.id)
            .unwrap()
            .into_iter()
            .map(|r| r.status)
            .collect();
        for st in [
            RunStatus::Running,
            RunStatus::NeedsAttention,
            RunStatus::Queued,
        ] {
            assert!(statuses.contains(&st), "no run is {st}");
        }
    }
}
