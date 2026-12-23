//! The firing loop against a throwaway SQLite database, with a fake
//! [`Fire`] standing in for workspaces and agent turns.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use chrono::Duration as ChronoDuration;
use claudette::model::{AgentStatus, Repository, Workspace, WorkspaceStatus};
use claudette::scheduling::{ScheduleTarget, next_cron_run_utc};

use super::*;

struct Fixture {
    _dir: tempfile::TempDir,
    path: PathBuf,
    session: String,
}

impl Fixture {
    fn db(&self) -> Database {
        Database::open(&self.path).unwrap()
    }

    fn task(&self, id: &str) -> ScheduledTask {
        self.db().get_agent_scheduled_task(id).unwrap().unwrap()
    }
}

fn repo(id: &str) -> Repository {
    Repository {
        id: id.into(),
        name: format!("{id}-name"),
        path: format!("/tmp/{id}"),
        path_slug: id.into(),
        icon: None,
        created_at: "2026-12-19T00:00:00Z".into(),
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
    }
}

fn workspace(id: &str) -> Workspace {
    Workspace {
        id: id.into(),
        repository_id: "r1".into(),
        name: format!("{id}-name"),
        branch_name: format!("claudette/{id}"),
        worktree_path: Some(format!("/tmp/r1-{id}")),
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

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("claudette.db");
    let db = Database::open(&path).unwrap();
    db.insert_repository(&repo("r1")).unwrap();
    db.insert_workspace(&workspace("w1")).unwrap();
    let session = db.default_session_id_for_workspace("w1").unwrap().unwrap();
    Fixture {
        _dir: dir,
        path,
        session,
    }
}

/// Records every side effect; `busy` sessions and `fail` turns are set by
/// the test.
#[derive(Default)]
struct FakeFire {
    db_path: PathBuf,
    busy: Mutex<HashSet<String>>,
    fail: Mutex<Option<String>>,
    turns: Mutex<Vec<ScheduledTurn>>,
    created: Mutex<Vec<String>>,
    discarded: Mutex<Vec<String>>,
    added: Mutex<Vec<String>>,
    changed: AtomicUsize,
}

impl FakeFire {
    fn new(f: &Fixture) -> Self {
        Self {
            db_path: f.path.clone(),
            ..Self::default()
        }
    }

    fn turns(&self) -> Vec<ScheduledTurn> {
        self.turns.lock().unwrap().clone()
    }

    fn set_busy(&self, sid: &str, on: bool) {
        let mut b = self.busy.lock().unwrap();
        if on {
            b.insert(sid.to_string());
        } else {
            b.remove(sid);
        }
    }

    fn fail_with(&self, e: Option<&str>) {
        *self.fail.lock().unwrap() = e.map(String::from);
    }
}

impl Fire for FakeFire {
    fn session_busy(&self, chat_session_id: &str) -> bool {
        self.busy.lock().unwrap().contains(chat_session_id)
    }

    async fn create_workspace(
        &self,
        _repo_id: &str,
        _inputs: Option<HashMap<String, String>>,
    ) -> Result<(String, String), String> {
        let id = format!("auto-{}", self.created.lock().unwrap().len());
        let db = Database::open(&self.db_path).unwrap();
        db.insert_workspace(&workspace(&id)).unwrap();
        let sid = db.default_session_id_for_workspace(&id).unwrap().unwrap();
        self.created.lock().unwrap().push(id.clone());
        Ok((id, sid))
    }

    async fn discard_workspace(&self, workspace_id: &str) {
        self.discarded
            .lock()
            .unwrap()
            .push(workspace_id.to_string());
    }

    async fn start_turn(&self, turn: ScheduledTurn) -> Result<(), String> {
        if let Some(e) = self.fail.lock().unwrap().clone() {
            return Err(e);
        }
        self.turns.lock().unwrap().push(turn);
        Ok(())
    }

    fn session_added(&self, session: ChatSession) {
        self.added.lock().unwrap().push(session.id);
    }

    fn changed(&self) {
        self.changed.fetch_add(1, Ordering::SeqCst);
    }
}

fn cron(f: &Fixture, target: ScheduleTarget, name: &str, expr: &str) -> ScheduledTask {
    f.db()
        .create_agent_cron_task(&target, Some(name), expr, "Check CI", true, None, None)
        .unwrap()
}

fn every_minute(f: &Fixture) -> ScheduledTask {
    cron(
        f,
        ScheduleTarget::Session(f.session.clone()),
        "minutely",
        "* * * * *",
    )
}

/// A moment after which every-minute crons are due.
fn later() -> DateTime<Utc> {
    Utc::now() + ChronoDuration::minutes(3)
}

fn outcome(outcomes: &[(String, Outcome)], id: &str) -> Outcome {
    outcomes
        .iter()
        .find(|(t, _)| t == id)
        .map(|(_, o)| o.clone())
        .expect("task was due")
}

#[tokio::test]
async fn fires_only_due_enabled_tasks_into_the_target_session() {
    let f = fixture();
    let fire = FakeFire::new(&f);
    let runner = Runner::default();
    let due = every_minute(&f);
    let paused = cron(
        &f,
        ScheduleTarget::Session(f.session.clone()),
        "paused",
        "* * * * *",
    );
    f.db()
        .pause_agent_scheduled_task(&paused.id, Utc::now())
        .unwrap();
    // Nothing is due yet.
    let (none, _) = run_due_once(&f.path, &runner, &fire, Utc::now()).await;
    assert!(none.is_empty());

    let (outcomes, _) = run_due_once(&f.path, &runner, &fire, later()).await;
    assert_eq!(outcomes, vec![(due.id.clone(), Outcome::Fired)]);
    let turns = fire.turns();
    assert_eq!(turns.len(), 1);
    let turn = &turns[0];
    assert_eq!(turn.chat_session_id, f.session);
    assert_eq!(turn.workspace_id, "w1");
    assert_eq!(turn.task_id, due.id);
    assert!(
        turn.prompt
            .starts_with("Scheduled routine fired (scheduled).")
    );
    assert!(turn.prompt.contains("Name: minutely"));
    assert!(turn.prompt.ends_with("\n\nCheck CI"));
    assert_eq!(turn.options.permission_level, "full");
    assert!(!turn.options.plan_mode);
    assert!(fire.changed.load(Ordering::SeqCst) >= 1);
}

#[tokio::test]
async fn a_fire_advances_the_next_run_and_records_the_run() {
    let f = fixture();
    let fire = FakeFire::new(&f);
    let task = every_minute(&f);
    let now = later();
    run_due_once(&f.path, &Runner::default(), &fire, now).await;
    let after = f.task(&task.id);
    assert!(after.enabled);
    assert_eq!(
        after.last_fired_at.as_deref(),
        Some(now.to_rfc3339().as_str())
    );
    let want = next_cron_run_utc("* * * * *", now).unwrap().to_rfc3339();
    assert_eq!(after.next_fire_at.as_deref(), Some(want.as_str()));
    assert_eq!(after.failure_count, 0);
    let runs = f
        .db()
        .list_agent_scheduled_task_runs(Some(&task.id), 10)
        .unwrap();
    assert_eq!(runs.len(), 1);
    assert_eq!(runs[0].source, "scheduled");
    assert_eq!(runs[0].error, None);
    assert_eq!(runs[0].chat_session_id.as_deref(), Some(f.session.as_str()));
    assert_eq!(runs[0].workspace_id.as_deref(), Some("w1"));
    // The same slot never fires twice.
    let (again, _) = run_due_once(&f.path, &Runner::default(), &fire, now).await;
    assert!(again.is_empty());
    assert_eq!(fire.turns().len(), 1);
}

#[tokio::test]
async fn a_busy_session_skips_a_recurring_fire() {
    let f = fixture();
    let fire = FakeFire::new(&f);
    fire.set_busy(&f.session, true);
    let task = every_minute(&f);
    let now = later();
    let (outcomes, _) = run_due_once(&f.path, &Runner::default(), &fire, now).await;
    assert_eq!(outcome(&outcomes, &task.id), Outcome::Skipped);
    assert!(fire.turns().is_empty());
    let after = f.task(&task.id);
    let want = next_cron_run_utc("* * * * *", now).unwrap().to_rfc3339();
    assert_eq!(after.next_fire_at.as_deref(), Some(want.as_str()));
    assert_eq!(after.failure_count, 0, "a skip is not a failure");
    let runs = f
        .db()
        .list_agent_scheduled_task_runs(Some(&task.id), 10)
        .unwrap();
    assert_eq!(runs[0].error.as_deref(), Some(SKIPPED_BUSY));
}

#[tokio::test]
async fn an_in_flight_dispatch_blocks_an_overlapping_fire() {
    let f = fixture();
    let fire = FakeFire::new(&f);
    let runner = Runner::default();
    let task = every_minute(&f);
    let _held = runner.claim(&task.id).unwrap();
    assert!(runner.claim(&task.id).is_none());
    let (outcomes, _) = run_due_once(&f.path, &runner, &fire, later()).await;
    assert_eq!(outcome(&outcomes, &task.id), Outcome::Skipped);
    assert!(fire.turns().is_empty());
}

#[tokio::test]
async fn a_wakeup_waits_for_a_busy_session_then_fires_once() {
    let f = fixture();
    let fire = FakeFire::new(&f);
    let runner = Runner::default();
    let at = Utc::now() + ChronoDuration::seconds(10);
    let task = f
        .db()
        .create_agent_wakeup(
            &ScheduleTarget::Session(f.session.clone()),
            at,
            "Ping",
            Some("check back"),
            None,
            None,
        )
        .unwrap();
    let now = at + ChronoDuration::seconds(5);
    fire.set_busy(&f.session, true);
    let (outcomes, wait) = run_due_once(&f.path, &runner, &fire, now).await;
    assert_eq!(outcome(&outcomes, &task.id), Outcome::Deferred);
    assert!(wait >= DEFER_RETRY, "a deferred one-shot doesn't spin");
    let still = f.task(&task.id);
    assert!(still.enabled);
    assert!(still.next_fire_at.is_some(), "the wakeup is kept");

    fire.set_busy(&f.session, false);
    let (outcomes, _) = run_due_once(&f.path, &runner, &fire, now).await;
    assert_eq!(outcome(&outcomes, &task.id), Outcome::Fired);
    let turns = fire.turns();
    assert!(
        turns[0]
            .prompt
            .starts_with("Scheduled wakeup fired (scheduled).")
    );
    assert!(turns[0].prompt.contains("Reason: check back"));
    let done = f.task(&task.id);
    assert!(!done.enabled, "a one-shot completes");
    assert_eq!(done.next_fire_at, None);
    assert!(done.last_fired_at.is_some());
    let (again, _) = run_due_once(&f.path, &runner, &fire, now).await;
    assert!(again.is_empty());
}

#[tokio::test]
async fn dispatch_failures_grow_the_streak_or_disable_the_task() {
    let f = fixture();
    let fire = FakeFire::new(&f);
    let runner = Runner::default();
    let task = every_minute(&f);
    fire.fail_with(Some("network timeout"));
    let (outcomes, _) = run_due_once(&f.path, &runner, &fire, later()).await;
    assert_eq!(
        outcome(&outcomes, &task.id),
        Outcome::Failed("network timeout".into())
    );
    let after = f.task(&task.id);
    assert!(after.enabled);
    assert_eq!(after.failure_count, 1);
    assert_eq!(after.last_error.as_deref(), Some("network timeout"));
    let runs = f
        .db()
        .list_agent_scheduled_task_runs(Some(&task.id), 10)
        .unwrap();
    assert_eq!(runs[0].error.as_deref(), Some("network timeout"));

    fire.fail_with(Some("Chat session not found"));
    let next = later() + ChronoDuration::minutes(2);
    run_due_once(&f.path, &runner, &fire, next).await;
    let off = f.task(&task.id);
    assert!(!off.enabled);
    assert_eq!(
        off.disabled_reason.as_deref(),
        Some("terminal_dispatch_error")
    );
    assert_eq!(off.next_fire_at, None);
}

#[tokio::test]
async fn run_now_fires_manually_by_id_or_name() {
    let f = fixture();
    let fire = FakeFire::new(&f);
    let runner = Runner::default();
    let task = every_minute(&f);
    run_now(&f.path, &runner, &fire, "minutely").await.unwrap();
    run_now(&f.path, &runner, &fire, &task.id).await.unwrap();
    let turns = fire.turns();
    assert_eq!(turns.len(), 2);
    assert!(
        turns[0]
            .prompt
            .starts_with("Scheduled routine fired (manual).")
    );
    let runs = f
        .db()
        .list_agent_scheduled_task_runs(Some(&task.id), 10)
        .unwrap();
    assert!(runs.iter().all(|r| r.source == "manual"));
    // Run now leaves the schedule alone.
    assert_eq!(f.task(&task.id).next_fire_at, task.next_fire_at);

    fire.set_busy(&f.session, true);
    assert_eq!(
        run_now(&f.path, &runner, &fire, &task.id).await,
        Err(RUN_NOW_BUSY.to_string())
    );
    let missing = run_now(&f.path, &runner, &fire, "nope").await.unwrap_err();
    assert!(missing.contains("scheduled routine not found"));
}

#[tokio::test]
async fn run_now_records_a_failed_manual_run() {
    let f = fixture();
    let fire = FakeFire::new(&f);
    let task = every_minute(&f);
    fire.fail_with(Some("boom"));
    let err = run_now(&f.path, &Runner::default(), &fire, &task.id).await;
    assert_eq!(err, Err("boom".to_string()));
    let runs = f
        .db()
        .list_agent_scheduled_task_runs(Some(&task.id), 10)
        .unwrap();
    assert_eq!(runs[0].source, "manual");
    assert_eq!(runs[0].error.as_deref(), Some("boom"));
    assert_eq!(f.task(&task.id).failure_count, 0);
}

#[tokio::test]
async fn new_session_fires_open_a_fresh_tab_and_roll_back_on_failure() {
    let f = fixture();
    let fire = FakeFire::new(&f);
    let runner = Runner::default();
    let task = cron(
        &f,
        ScheduleTarget::NewSessionInWorkspace("w1".into()),
        "fresh",
        "* * * * *",
    );
    let now = later();
    run_due_once(&f.path, &runner, &fire, now).await;
    let turns = fire.turns();
    assert_eq!(turns.len(), 1);
    assert_ne!(turns[0].chat_session_id, f.session);
    assert_eq!(
        *fire.added.lock().unwrap(),
        vec![turns[0].chat_session_id.clone()]
    );

    // The previous run's session is still busy: even after >10 consecutive
    // skipped occurrences (which record `chat_session_id = NULL`), overlap is
    // still prevented.
    fire.set_busy(&turns[0].chat_session_id, true);
    for skip_i in 2..=16 {
        let (outcomes, _) = run_due_once(
            &f.path,
            &runner,
            &fire,
            now + ChronoDuration::minutes(skip_i),
        )
        .await;
        assert_eq!(
            outcome(&outcomes, &task.id),
            Outcome::Skipped,
            "skip #{skip_i} must not overlap the still-running session"
        );
    }
    assert_eq!(fire.turns().len(), 1);
    fire.set_busy(&turns[0].chat_session_id, false);

    let before = f
        .db()
        .list_chat_sessions_for_workspace("w1", false)
        .unwrap()
        .len();
    fire.fail_with(Some("network timeout"));
    run_due_once(&f.path, &runner, &fire, now + ChronoDuration::minutes(4)).await;
    let after = f
        .db()
        .list_chat_sessions_for_workspace("w1", false)
        .unwrap()
        .len();
    assert_eq!(before, after, "the failed fire's empty session is archived");
    assert_eq!(fire.added.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn new_workspace_fires_create_one_and_discard_it_on_failure() {
    let f = fixture();
    let fire = FakeFire::new(&f);
    let runner = Runner::default();
    let task = cron(
        &f,
        ScheduleTarget::NewWorkspaceInRepository("r1".into()),
        "nightly",
        "* * * * *",
    );
    let now = later();
    run_due_once(&f.path, &runner, &fire, now).await;
    let turns = fire.turns();
    assert_eq!(turns[0].workspace_id, "auto-0");
    let runs = f
        .db()
        .list_agent_scheduled_task_runs(Some(&task.id), 1)
        .unwrap();
    assert_eq!(runs[0].workspace_id.as_deref(), Some("auto-0"));

    fire.fail_with(Some("network timeout"));
    run_due_once(&f.path, &runner, &fire, now + ChronoDuration::minutes(2)).await;
    assert_eq!(*fire.discarded.lock().unwrap(), vec!["auto-1".to_string()]);
    let runs = f
        .db()
        .list_agent_scheduled_task_runs(Some(&task.id), 1)
        .unwrap();
    assert_eq!(runs[0].workspace_id, None);
}

#[tokio::test]
async fn tasks_for_archived_workspaces_are_paused_not_fired() {
    let f = fixture();
    let fire = FakeFire::new(&f);
    let task = every_minute(&f);
    f.db()
        .update_workspace_status("w1", &WorkspaceStatus::Archived, None)
        .unwrap();
    let (outcomes, _) = run_due_once(&f.path, &Runner::default(), &fire, later()).await;
    assert!(outcomes.is_empty());
    let off = f.task(&task.id);
    assert!(!off.enabled);
    assert_eq!(
        off.disabled_reason.as_deref(),
        Some("workspace_unavailable")
    );
    assert!(fire.changed.load(Ordering::SeqCst) >= 1);
}

#[test]
fn next_wait_clamps_and_respects_deferral() {
    let now = Utc::now();
    let soon = (now + ChronoDuration::seconds(5)).to_rfc3339();
    let w = next_wait(Some(&soon), now, false);
    assert!(w <= Duration::from_secs(5) && w >= Duration::from_secs(4));
    let past = (now - ChronoDuration::seconds(5)).to_rfc3339();
    assert_eq!(
        next_wait(Some(&past), now, false),
        Duration::from_millis(250)
    );
    assert_eq!(next_wait(Some(&past), now, true), DEFER_RETRY);
    let far = (now + ChronoDuration::hours(5)).to_rfc3339();
    assert_eq!(next_wait(Some(&far), now, false), Duration::from_secs(60));
    assert_eq!(next_wait(None, now, false), Duration::from_secs(60));
}

#[test]
fn terminal_errors_are_classified() {
    assert!(is_terminal_error("Workspace has no worktree"));
    assert!(is_terminal_error("chat session not found"));
    assert!(is_terminal_error(
        "Missing value for required input \"TICKET\"."
    ));
    assert!(!is_terminal_error("network timeout"));
}

fn backend(id: &str, kind: AgentBackendKind, default_model: Option<&str>) -> AgentBackendConfig {
    let mut b = claudette::agent_backend::AgentBackendConfig::builtin_anthropic();
    b.id = id.into();
    b.kind = kind;
    b.default_model = default_model.map(String::from);
    b
}

#[test]
fn request_defaults_follow_the_rules() {
    let gates = BackendGates {
        alternative: true,
        codex: true,
        antigravity: true,
    };
    let list = vec![
        backend("anthropic", AgentBackendKind::Anthropic, None),
        backend("ollama", AgentBackendKind::Ollama, Some("qwen3")),
    ];
    // A pinned model passes straight through.
    assert_eq!(
        request_defaults(&list, gates, None, None, Some("ollama"), Some("llama")),
        Ok((Some("ollama".into()), Some("llama".into())))
    );
    // A pinned backend runs on its own default model.
    assert_eq!(
        request_defaults(&list, gates, None, None, Some("ollama"), None),
        Ok((Some("ollama".into()), Some("qwen3".into())))
    );
    assert!(request_defaults(&list, gates, None, None, Some("ghost"), None).is_err());
    // Nothing pinned: the default backend and model.
    assert_eq!(
        request_defaults(&list, gates, None, Some("sonnet"), None, None),
        Ok((Some("anthropic".into()), Some("sonnet".into())))
    );
    assert_eq!(
        request_defaults(&list, gates, Some("ollama"), Some("sonnet"), None, None),
        Ok((Some("ollama".into()), Some("qwen3".into())))
    );
    // Alternative backends off: the default falls back to Claude Code.
    let off = BackendGates {
        alternative: false,
        ..gates
    };
    assert_eq!(
        request_defaults(&list, off, Some("ollama"), Some("sonnet"), None, None),
        Ok((None, Some("sonnet".into())))
    );
}

#[test]
fn scheduled_options_use_pinned_backend_and_full_permissions() {
    let f = fixture();
    let db = f.db();
    db.set_app_setting("default_model", "haiku").unwrap();
    let mut task = every_minute(&f);
    let o = scheduled_options(&db, &task).unwrap();
    assert_eq!(o.model.as_deref(), Some("haiku"));
    assert_eq!(o.permission_level, "full");
    assert!(!o.plan_mode && !o.thinking && !o.fast);
    task.model = Some("opus".into());
    assert_eq!(
        scheduled_options(&db, &task).unwrap().model.as_deref(),
        Some("opus")
    );
}
