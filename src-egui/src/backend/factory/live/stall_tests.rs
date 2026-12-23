//! Stall detection against [`FakeHost`]: a real database, no agents.

use std::path::PathBuf;
use std::sync::Arc;

use chrono::Duration as Span;

use claudette::agent::{AgentEvent, StreamEvent};
use claudette::factory::orchestration as orch;
use claudette::factory::recipe::default_recipe;
use claudette::factory::runs::{PlanRun, plan_run};
use claudette::factory::state::{self as fstate, NewFactory, NewTask};
use claudette::model::{
    AgentStatus, Factory, FactoryPermissions, Repository, SILENCE_THRESHOLD_SETTING, Workspace,
    WorkspaceStatus,
};

use super::*;
use crate::backend::factory::live::host::fake::{Call, FakeHost};
use crate::backend::factory::live::orchestrator::TurnObserver;
use crate::backend::factory::live::supervisor;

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

impl Fx {
    fn db(&self) -> Database {
        Database::open(&self.path).unwrap()
    }

    /// A running implement run on a new task, in session `s1` of `w1`.
    fn running(&self) -> FactoryRun {
        let db = self.db();
        let task = fstate::create_task(
            &db,
            NewTask {
                factory_id: self.factory.id.clone(),
                title: "Login form".into(),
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
                deadline_at: Some(stall::stamp(Utc::now() + Span::minutes(45))),
                choice_reason: None,
                parent_run_id: None,
                case_insensitive_paths: false,
            },
        )
        .unwrap();
        let run = runs::mark_running(&db, &run.id, "w1", "s1").unwrap();
        self.host.runtime().membership.bind("s1");
        // Its agent is live, so reconcile leaves it running.
        self.fake.set_live(
            "s1",
            SessionLiveness {
                busy: true,
                ..Default::default()
            },
        );
        run
    }

    fn run(&self, id: &str) -> FactoryRun {
        runs::get_run(&self.db(), id).unwrap()
    }

    fn steerable(&self, session: &str) {
        self.fake.set_live(
            session,
            SessionLiveness {
                busy: true,
                steerable: true,
                ..Default::default()
            },
        );
    }

    /// Judge nudges an hour after `run`'s last activity: past the default
    /// threshold, so the run is silent.
    fn silent(&self, run: &FactoryRun) -> DateTime<Utc> {
        let at = parse(self.run(&run.id).activity_at()) + Span::hours(1);
        *self.host.runtime().stall.clock.lock().unwrap() = Some(at);
        at
    }

    fn steers(&self) -> usize {
        self.fake
            .calls
            .lock()
            .unwrap()
            .iter()
            .filter(|c| matches!(c, Call::Steer { .. }))
            .count()
    }

    fn updates(&self) -> usize {
        self.fake
            .updated
            .lock()
            .unwrap()
            .iter()
            .filter(|f| **f == self.factory.id)
            .count()
    }

    fn silent_lines(&self) -> usize {
        orch::pending_wake(&self.db(), &self.factory.id)
            .unwrap()
            .map(|b| {
                b.items
                    .iter()
                    .filter(|i| i.outcome.starts_with("has had no output"))
                    .count()
            })
            .unwrap_or(0)
    }
}

fn text_event() -> AgentEvent {
    AgentEvent::ProcessExited(None)
}

// ----- activity -----

#[tokio::test]
async fn an_observed_event_reaches_the_run_at_the_next_tick() {
    let f = fx();
    let run = f.running();
    let started = parse(run.last_activity_at.as_deref().unwrap());
    let later = started + Span::seconds(90);
    let mut observer = TurnObserver::for_session("s1");
    observer.observe_in(f.host.runtime(), &text_event(), later);
    // Nothing is written on the stream path.
    assert_eq!(f.run(&run.id).last_activity_at, run.last_activity_at);
    flush_activity(&f.host).unwrap();
    assert_eq!(f.run(&run.id).last_activity_at, Some(stall::stamp(later)));
    // An observer with no session, or a session in no factory, records
    // nothing.
    let mut unbound = TurnObserver::default();
    unbound.observe_in(f.host.runtime(), &text_event(), later + Span::seconds(60));
    f.host.runtime().membership.load(&f.db()).unwrap();
    let mut stranger = TurnObserver::for_session("not-a-factory-session");
    stranger.observe_in(f.host.runtime(), &text_event(), later + Span::seconds(60));
    assert!(f.host.runtime().stall.unflushed().is_empty());
    // A settled run's session is forgotten at the next flush.
    runs::settle_run(&f.db(), &run.id, runs::RunOutcome::TimedOut).unwrap();
    f.host
        .runtime()
        .stall
        .note_activity("s1", later + Span::seconds(120));
    flush_activity(&f.host).unwrap();
    assert!(f.host.runtime().stall.unflushed().is_empty());
    assert_eq!(f.run(&run.id).last_activity_at, Some(stall::stamp(later)));
}

#[test]
fn a_turn_records_its_activity_at_most_every_few_seconds() {
    let f = fx();
    let _run = f.running();
    let mut observer = TurnObserver::for_session("s1");
    let t = Utc::now();
    observer.observe_in(f.host.runtime(), &text_event(), t);
    observer.observe_in(f.host.runtime(), &text_event(), t + Span::seconds(1));
    assert_eq!(f.host.runtime().stall.unflushed(), [("s1".into(), t)]);
    // The result still counts for the turn end.
    observer.observe_in(
        f.host.runtime(),
        &AgentEvent::Stream(StreamEvent::Result {
            subtype: "success".into(),
            is_error: None,
            result: None,
            total_cost_usd: None,
            duration_ms: None,
            usage: None,
            model_usage: None,
        }),
        t + Span::seconds(2),
    );
    assert!(observer.turn_end(false).completed_ok);
}

fn parse(text: &str) -> DateTime<Utc> {
    DateTime::parse_from_rfc3339(text)
        .unwrap()
        .with_timezone(&Utc)
}

// ----- silence -----

#[tokio::test]
async fn a_run_crossing_the_threshold_wakes_the_lead_once_and_updates_once() {
    let f = fx();
    let run = f.running();
    f.db()
        .set_app_setting(SILENCE_THRESHOLD_SETTING, "600")
        .unwrap();
    let started = parse(run.last_activity_at.as_deref().unwrap());
    let mut observer = TurnObserver::for_session("s1");
    observer.observe_in(f.host.runtime(), &text_event(), started + Span::seconds(30));
    // Observe -> tick: the timestamp is in the database.
    supervisor::tick(&f.host, started + Span::seconds(60)).await;
    let at = f.run(&run.id).last_activity_at.unwrap();
    assert_eq!(at, stall::stamp(started + Span::seconds(30)));
    let before = f.updates();
    assert_eq!(f.silent_lines(), 0);

    // Just under the threshold: nothing.
    watch_silence(&f.host, started + Span::seconds(629))
        .await
        .unwrap();
    assert_eq!((f.updates() - before, f.silent_lines()), (0, 0));
    // Crossing it: one line, one update.
    watch_silence(&f.host, started + Span::seconds(630))
        .await
        .unwrap();
    assert_eq!((f.updates() - before, f.silent_lines()), (1, 1));
    // Still silent: no second line, no second update.
    watch_silence(&f.host, started + Span::seconds(700))
        .await
        .unwrap();
    assert_eq!((f.updates() - before, f.silent_lines()), (1, 1));
    // Output again: the flag flips back (one update), no new line.
    f.host
        .runtime()
        .stall
        .note_activity("s1", started + Span::seconds(710));
    flush_activity(&f.host).unwrap();
    watch_silence(&f.host, started + Span::seconds(720))
        .await
        .unwrap();
    assert_eq!((f.updates() - before, f.silent_lines()), (2, 1));
}

// ----- nudge -----

#[tokio::test]
async fn a_nudge_is_refused_for_a_session_that_cannot_be_steered_and_keeps_the_claim() {
    let f = fx();
    let run = f.running();
    f.silent(&run);
    f.fake.set_live(
        "s1",
        SessionLiveness {
            busy: true,
            ..Default::default()
        },
    );
    let err = nudge_run_with(&f.host, &run.id).await.unwrap_err();
    assert_eq!(err.code, "run_not_steerable", "{err}");
    assert_eq!(f.steers(), 0);
    // Once it can be steered, the episode's nudge is still there.
    f.steerable("s1");
    let sent = nudge_run_with(&f.host, &run.id).await.unwrap();
    assert!(sent.sent);
    assert_eq!(f.steers(), 1);
    let Call::Steer { session, prompt } = f.fake.calls.lock().unwrap().last().cloned().unwrap()
    else {
        panic!("not a steer")
    };
    assert_eq!(session, "s1");
    assert!(prompt.contains("report_submit"), "{prompt}");
}

#[tokio::test]
async fn two_simultaneous_nudges_send_one() {
    let f = fx();
    let run = f.running();
    let now = f.silent(&run);
    f.steerable("s1");
    // Widen the window: each steer takes a while.
    *f.fake.send_delay.lock().unwrap() = std::time::Duration::from_millis(50);
    let (a, b) = tokio::join!(
        nudge_run_with(&f.host, &run.id),
        nudge_run_with(&f.host, &run.id)
    );
    let sent = [a.unwrap().sent, b.unwrap().sent];
    assert_eq!(sent.iter().filter(|s| **s).count(), 1, "{sent:?}");
    assert_eq!(f.steers(), 1);
    // A new silence episode can be nudged again.
    f.host
        .runtime()
        .stall
        .note_activity("s1", now + Span::seconds(5));
    flush_activity(&f.host).unwrap();
    f.silent(&run);
    assert!(nudge_run_with(&f.host, &run.id).await.unwrap().sent);
    assert_eq!(f.steers(), 2);
}

#[tokio::test]
async fn a_run_that_is_not_silent_is_not_nudged() {
    let f = fx();
    let run = f.running();
    f.steerable("s1");
    // Just started: not silent.
    let err = nudge_run_with(&f.host, &run.id).await.unwrap_err();
    assert_eq!(err.code, "run_not_silent", "{err}");
    // Output still in memory counts: the nudge flushes it first.
    let now = f.silent(&run);
    f.host
        .runtime()
        .stall
        .note_activity("s1", now - Span::seconds(10));
    let err = nudge_run_with(&f.host, &run.id).await.unwrap_err();
    assert_eq!(err.code, "run_not_silent", "{err}");
    // A run waiting on its own background task is not silent either.
    f.silent(&run);
    f.fake.set_live(
        "s1",
        SessionLiveness {
            busy: true,
            steerable: true,
            background: true,
            ..Default::default()
        },
    );
    let err = nudge_run_with(&f.host, &run.id).await.unwrap_err();
    assert_eq!(err.code, "run_not_silent", "{err}");
    assert_eq!(f.steers(), 0);
    // None of the refusals spent the episode's nudge.
    f.steerable("s1");
    assert!(nudge_run_with(&f.host, &run.id).await.unwrap().sent);
}

#[tokio::test]
async fn a_run_waiting_on_its_background_task_wakes_nobody() {
    let f = fx();
    let run = f.running();
    f.fake.set_live(
        "s1",
        SessionLiveness {
            busy: true,
            background: true,
            ..Default::default()
        },
    );
    let started = parse(run.last_activity_at.as_deref().unwrap());
    let before = f.updates();
    watch_silence(&f.host, started + Span::hours(2))
        .await
        .unwrap();
    assert_eq!((f.updates() - before, f.silent_lines()), (0, 0));
    // When the background task ends, the same silence wakes the lead.
    f.steerable("s1");
    watch_silence(&f.host, started + Span::hours(2))
        .await
        .unwrap();
    assert_eq!((f.updates() - before, f.silent_lines()), (1, 1));
}

#[tokio::test]
async fn a_settled_runs_activity_is_dropped_at_the_next_tick() {
    let f = fx();
    let run = f.running();
    let started = parse(run.last_activity_at.as_deref().unwrap());
    f.host
        .runtime()
        .stall
        .note_activity("s1", started + Span::seconds(5));
    flush_activity(&f.host).unwrap();
    assert!(
        f.host
            .runtime()
            .stall
            .activity
            .lock()
            .unwrap()
            .contains_key("s1")
    );
    runs::settle_run(&f.db(), &run.id, runs::RunOutcome::TimedOut).unwrap();
    watch_silence(&f.host, started + Span::seconds(10))
        .await
        .unwrap();
    assert!(f.host.runtime().stall.activity.lock().unwrap().is_empty());
}

#[tokio::test]
async fn the_ipc_method_nudges_and_the_owner_stop_records_its_reason() {
    use crate::backend::factory::live::ipc::parse;
    let f = fx();
    let run = f.running();
    let call = parse(
        "factory_run_nudge",
        &serde_json::json!({ "run_id": run.id }),
    )
    .unwrap()
    .unwrap();
    assert!(matches!(
        call,
        crate::backend::factory::live::ipc::Call::RunNudge { .. }
    ));
    assert!(
        parse("factory_run_nudge", &serde_json::json!({}))
            .unwrap()
            .is_err()
    );
    // The owner's stop reason, when none is given.
    let stopped = stop_run_by_owner_with(&f.host, &run.id, None)
        .await
        .unwrap();
    assert!(stopped.newly_settled);
    assert_eq!(stopped.run.error.as_deref(), Some(OWNER_STOP_REASON));
    // A blank reason is no reason; a given one is recorded.
    assert_eq!(owner_stop_reason(Some("  ".into())), OWNER_STOP_REASON);
    assert_eq!(owner_stop_reason(Some("wrong task".into())), "wrong task");
}

#[test]
fn the_snapshot_reads_steerability_from_the_last_tick() {
    let memory = StallMemory::default();
    memory.set_live(HashMap::from([
        (
            "a".to_string(),
            SessionLiveness {
                busy: true,
                steerable: true,
                ..Default::default()
            },
        ),
        (
            "b".to_string(),
            SessionLiveness {
                busy: true,
                ..Default::default()
            },
        ),
    ]));
    let inputs = memory.inputs(120);
    assert_eq!(inputs.silence_threshold_seconds, 120);
    assert_eq!(inputs.steerable_sessions, HashSet::from(["a".to_string()]));
    assert_eq!(
        inputs.busy_sessions,
        HashSet::from(["a".to_string(), "b".to_string()])
    );
}

#[tokio::test]
async fn a_lead_turn_that_just_started_is_not_silent() {
    use claudette::factory::status::factory_status_with;
    let f = fx();
    let db = f.db();
    let lead = plan_run(
        &db,
        PlanRun {
            factory_id: f.factory.id.clone(),
            task_id: None,
            role_kind: RoleKind::Lead,
            role_id: "lead".into(),
            agent: Default::default(),
            permission: Some("full".into()),
            deadline_at: None,
            choice_reason: None,
            parent_run_id: None,
            case_insensitive_paths: false,
        },
    )
    .unwrap();
    let lead = runs::mark_running(&db, &lead.id, "lead", "sl").unwrap();
    f.host.runtime().membership.bind("sl");
    // Idle for two hours between wakes, then a wake starts a turn whose
    // first event has not arrived by the tick.
    let now = parse(lead.last_activity_at.as_deref().unwrap()) + Span::hours(2);
    f.fake.set_live(
        "sl",
        SessionLiveness {
            busy: true,
            ..Default::default()
        },
    );
    let _turn = TurnObserver::for_session_in(f.host.runtime(), "sl", now);
    supervisor::tick(&f.host, now).await;
    let inputs = f.host.runtime().stall.inputs(600);
    let snap = factory_status_with(&f.db(), &f.factory.id, now, &inputs).unwrap();
    assert_eq!(snap.lead_stall, None);
    // The same turn with no output past the threshold is silent; the lead
    // is never offered Stop.
    let later = now + Span::seconds(700);
    supervisor::tick(&f.host, later).await;
    let snap = factory_status_with(&f.db(), &f.factory.id, later, &inputs).unwrap();
    let stall = snap.lead_stall.unwrap();
    assert_eq!(stall.actions, [claudette::model::StallAction::OpenSession]);
}

#[tokio::test]
async fn a_never_started_draft_reports_no_stall_and_wakes_nobody() {
    use claudette::factory::lead::{NewLeadRun, create_draft_factory_with_lead};
    use claudette::factory::status::factory_status_with;
    let f = fx();
    let db = f.db();
    db.insert_workspace(&workspace("draft-lead")).unwrap();
    let session = db
        .default_session_id_for_workspace("draft-lead")
        .unwrap()
        .unwrap();
    let (draft, lead) = create_draft_factory_with_lead(
        &db,
        NewFactory {
            repository_id: "r1".into(),
            lead_workspace_id: "draft-lead".into(),
            lead_session_id: None,
            name: "Draft".into(),
            goal: "Later".into(),
            recipe: default_recipe(),
            permissions: Default::default(),
            max_workers: 2,
            budget_usd: None,
            delivery_mode: None,
            integration_branch: None,
        },
        vec![NewTask {
            title: "Login form".into(),
            ..Default::default()
        }],
        NewLeadRun {
            role_id: "lead".into(),
            agent: Default::default(),
            permission: "full".into(),
            chat_session_id: session.clone(),
            choice_reason: None,
        },
        None,
    )
    .unwrap();
    f.host.runtime().membership.bind(&session);
    // Its lead session looks busy and steerable, hours after its last
    // activity: an active factory's lead would be silent.
    f.steerable(&session);
    let now = parse(lead.activity_at()) + Span::hours(3);
    supervisor::tick(&f.host, now).await;
    let inputs = f.host.runtime().stall.inputs(600);
    let snap = factory_status_with(&f.db(), &draft.id, now, &inputs).unwrap();
    assert!(snap.never_started);
    assert!(snap.lead_stall.is_none());
    let tasks: Vec<_> = snap.stages.iter().flat_map(|c| &c.tasks).collect();
    assert_eq!(tasks.len(), 1);
    assert!(tasks.iter().all(|t| t.stall.is_none() && !t.stalled));
    assert!(snap.active_runs.iter().all(|r| !r.silent));
    assert!(orch::pending_wake(&f.db(), &draft.id).unwrap().is_none());
    assert!(
        f.fake
            .updated
            .lock()
            .unwrap()
            .iter()
            .all(|id| *id != draft.id)
    );
}

#[tokio::test]
async fn unflushed_stream_activity_keeps_snapshot_from_reporting_stalled() {
    use claudette::factory::status::factory_status_with;
    let f = fx();
    let run = f.running();
    let started = parse(run.last_activity_at.as_deref().unwrap());
    // Stream events arrive in memory while the supervisor tick has not flushed
    // them to SQLite yet (e.g. between ticks or while another task is busy).
    let recent = started + Span::seconds(650);
    let mut observer = TurnObserver::for_session("s1");
    observer.observe_in(f.host.runtime(), &text_event(), recent);
    assert_eq!(f.run(&run.id).last_activity_at, run.last_activity_at);

    let now = started + Span::seconds(700);
    let inputs = f.host.runtime().stall.inputs(600);
    let snap = factory_status_with(&f.db(), &f.factory.id, now, &inputs).unwrap();
    let task_id = run.task_id.as_deref().unwrap();
    let task = snap
        .stages
        .iter()
        .flat_map(|c| &c.tasks)
        .find(|t| t.id == task_id)
        .unwrap();
    assert_eq!(task.stall, None);
    assert!(!task.stalled);
    let active = snap.active_runs.iter().find(|r| r.id == run.id).unwrap();
    assert!(!active.silent);
    assert_eq!(active.silent_seconds, Some(50));
    assert_eq!(active.last_activity_at, Some(stall::stamp(recent)));

    // Once silent past the threshold from the in-memory timestamp, it reports
    // silence measured from that timestamp, not the older persisted one.
    let later = recent + Span::seconds(650);
    let snap = factory_status_with(&f.db(), &f.factory.id, later, &inputs).unwrap();
    let task = snap
        .stages
        .iter()
        .flat_map(|c| &c.tasks)
        .find(|t| t.id == task_id)
        .unwrap();
    let stall = task.stall.as_ref().unwrap();
    assert_eq!(stall.cause, claudette::model::StallCause::RunSilent);
    assert_eq!(stall.since, stall::stamp(recent));
    assert_eq!(stall.detail.silent_seconds, Some(650));
}

#[test]
fn done_worker_sweeper_does_not_block_supervisor_tick_loop() {
    let src = include_str!("supervisor.rs");
    let start = &src[src.find("pub(crate) fn start").unwrap()..];
    let start = &start[..start.find("\n}\n").unwrap()];
    assert!(
        !start.contains("done_workers::sweep"),
        "done_workers::sweep must run in its own task, not inline in supervisor::start's tick loop"
    );
    assert!(
        src.contains("done_workers::sweep"),
        "supervisor.rs must still run done_workers::sweep"
    );
}
