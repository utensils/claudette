//! The locks, the decisions, and a run driven through the interface by a
//! caller that is not a factory.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use serde_json::json;

use super::deadline::{DeadlineState, deadline_after, deadline_state};
use super::fake::{Call, FakeAgentHost, Op};
use super::turn::{
    RunPhase, TurnAction, TurnEnd, decide_turn_end, may_remind, newer_turn_running, report_reminder,
};
use super::*;
use crate::db::Database;
use crate::db::test_support::{make_repo, make_workspace};
use crate::model::SessionStatus;

fn spec() -> SendSpec {
    SendSpec {
        permission: "review".into(),
        backend_id: None,
        model: None,
        effort: None,
        quiet_completion: false,
        plan_mode: None,
        never_wakes: false,
    }
}

const BUSY: SessionLiveness = SessionLiveness {
    busy: true,
    needs_attention: false,
    background: false,
    steerable: false,
    remote_control: false,
};

const DONE: TurnEnd = TurnEnd {
    completed_ok: true,
    stopped_by_user: false,
    needs_attention: false,
};

/// A database with workspace `w`, and a host on it.
fn host() -> (tempfile::TempDir, Arc<FakeAgentHost>, Arc<dyn AgentHost>) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("claudette.db");
    let db = Database::open(&path).unwrap();
    db.insert_repository(&make_repo("r", "/tmp/r", "r"))
        .unwrap();
    db.insert_workspace(&make_workspace("w", "r", "w")).unwrap();
    let fake = FakeAgentHost::new(&path);
    (dir, fake.clone(), fake)
}

// ----- the boundary -----

#[test]
fn the_interface_names_no_factory_type_and_no_tauri() {
    for (file, source) in [
        ("mod.rs", include_str!("mod.rs")),
        ("types.rs", include_str!("types.rs")),
        ("locks.rs", include_str!("locks.rs")),
        ("branch.rs", include_str!("branch.rs")),
        ("turn.rs", include_str!("turn.rs")),
        ("deadline.rs", include_str!("deadline.rs")),
        ("fake.rs", include_str!("fake.rs")),
    ] {
        for banned in ["factory::", "Factory", "Recipe", "RoleKind", "tauri"] {
            assert!(!source.contains(banned), "{file} names {banned}");
        }
    }
}

// ----- locks -----

#[tokio::test]
async fn a_session_has_one_send_lock_and_one_turn_end_lock_of_its_own() {
    let locks = SessionLocks::default();
    assert!(Arc::ptr_eq(&locks.send_lock("a"), &locks.send_lock("a")));
    assert!(Arc::ptr_eq(
        &locks.turn_end_lock("a"),
        &locks.turn_end_lock("a")
    ));
    // Acting on a turn end sends the reminder, so one must not block the
    // other; nor may one session block another.
    let turn_end = locks.turn_end_lock("a");
    let _acting = turn_end.lock().await;
    assert!(locks.send_lock("a").try_lock().is_ok());
    assert!(locks.turn_end_lock("b").try_lock().is_ok());
    let send = locks.send_lock("a");
    let _sending = send.lock().await;
    assert!(locks.send_lock("b").try_lock().is_ok());
}

/// Run eight tasks through `lock`, and the most that were inside at once.
async fn most_at_once(
    lock: impl Fn(&SessionLocks) -> Arc<tokio::sync::Mutex<()>> + Copy + Send + 'static,
) -> usize {
    let locks = Arc::new(SessionLocks::default());
    let (inside, most) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let tasks: Vec<_> = (0..8)
        .map(|_| {
            let (locks, inside, most) = (locks.clone(), inside.clone(), most.clone());
            tokio::spawn(async move {
                let lock = lock(&locks);
                let _held = lock.lock().await;
                most.fetch_max(inside.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(5)).await;
                inside.fetch_sub(1, Ordering::SeqCst);
            })
        })
        .collect();
    for task in tasks {
        task.await.unwrap();
    }
    most.load(Ordering::SeqCst)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn sends_into_one_session_go_one_at_a_time() {
    assert_eq!(most_at_once(|l| l.send_lock("s")).await, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn turn_ends_of_one_session_are_acted_on_one_at_a_time() {
    assert_eq!(most_at_once(|l| l.turn_end_lock("s")).await, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stop_waits_until_the_send_in_flight_returns() {
    let locks = Arc::new(SessionLocks::default());
    let sending = locks.send_lock("s").lock_owned().await;
    let returned = Arc::new(AtomicBool::new(false));
    let send = {
        let returned = returned.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(50)).await;
            returned.store(true, Ordering::SeqCst);
            drop(sending);
        })
    };
    locks.wait_for_send("s").await;
    assert!(returned.load(Ordering::SeqCst), "the stop did not wait");
    // The wait took the lock only to wait: the next send is not held up.
    assert!(locks.send_lock("s").try_lock().is_ok());
    send.await.unwrap();
}

#[tokio::test]
async fn a_stuck_send_holds_a_stop_up_only_until_the_limit() {
    let locks = SessionLocks::default();
    assert_eq!(*locks.send_wait_limit.lock().unwrap(), SEND_WAIT_LIMIT);
    let limit = Duration::from_millis(50);
    *locks.send_wait_limit.lock().unwrap() = limit;
    let _stuck = locks.send_lock("s").lock_owned().await;
    let start = Instant::now();
    tokio::time::timeout(Duration::from_secs(10), locks.wait_for_send("s"))
        .await
        .expect("the wait is bounded");
    assert!(start.elapsed() >= limit);
    // A session never sent into does not wait, whatever others do.
    *locks.send_wait_limit.lock().unwrap() = SEND_WAIT_LIMIT;
    tokio::time::timeout(Duration::from_secs(10), locks.wait_for_send("other"))
        .await
        .expect("nothing to wait for");
}

// ----- decisions -----

#[test]
fn a_turn_end_means_one_thing_per_phase() {
    let failed = TurnEnd::default();
    let stopped = TurnEnd {
        stopped_by_user: true,
        needs_attention: true,
        ..DONE
    };
    let asking = TurnEnd {
        needs_attention: true,
        ..DONE
    };
    use RunPhase::*;
    use TurnAction::*;
    for (phase, end, action, clear) in [
        (NotRunning, DONE, Ignore, false),
        (NotRunning, stopped, Ignore, false),
        (Running, DONE, RemindOrSettle, false),
        (Running, failed, SettleFailed, false),
        (Running, stopped, SettleStopped, false),
        (Running, asking, MarkAttention, false),
        (RunPhase::NeedsAttention, DONE, RemindOrSettle, true),
        (RunPhase::NeedsAttention, failed, SettleFailed, true),
        (RunPhase::NeedsAttention, stopped, SettleStopped, false),
        (RunPhase::NeedsAttention, asking, Ignore, false),
    ] {
        let plan = decide_turn_end(phase, end);
        assert_eq!(
            (plan.action, plan.clear_attention),
            (action, clear),
            "{phase:?} {end:?}"
        );
    }
}

#[test]
fn a_reminder_needs_an_idle_session_and_only_a_running_turn_holds_a_settle() {
    let asking = SessionLiveness {
        needs_attention: true,
        ..Default::default()
    };
    let background = SessionLiveness {
        background: true,
        ..Default::default()
    };
    for (session, remind, running) in [
        (None, true, false),
        (Some(SessionLiveness::default()), true, false),
        (Some(BUSY), false, true),
        (Some(asking), false, false),
        (Some(background), false, false),
    ] {
        assert_eq!(may_remind(session), remind, "{session:?}");
        assert_eq!(newer_turn_running(session), running, "{session:?}");
    }
}

#[test]
fn a_deadline_passes_after_its_instant_and_an_unreadable_one_never_does() {
    let now: DateTime<Utc> = "2026-11-25T10:00:00Z".parse().unwrap();
    for (deadline, state) in [
        (None, DeadlineState::None),
        (Some("2026-11-25T10:00:00.000000Z"), DeadlineState::Ahead),
        (Some("2026-11-25T09:59:59Z"), DeadlineState::Passed),
        // Compared as times, not text: 09:30 UTC, and SQLite's own format.
        (Some("2026-11-25T10:30:00+01:00"), DeadlineState::Passed),
        (Some("2026-11-25 10:00:01"), DeadlineState::Ahead),
        (Some("soon"), DeadlineState::Unreadable),
    ] {
        assert_eq!(deadline_state(deadline, now), state, "{deadline:?}");
    }
    assert_eq!(deadline_after(None, now), None);
    let set = deadline_after(Some(5), now).unwrap();
    let at = |s: &str| s.parse::<DateTime<Utc>>().unwrap();
    assert_eq!(
        deadline_state(Some(&set), at("2026-11-25T10:05:00Z")),
        DeadlineState::Ahead
    );
    assert_eq!(
        deadline_state(Some(&set), at("2026-11-25T10:05:01Z")),
        DeadlineState::Passed
    );
}

// ----- the interface, driven without a factory -----

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Status {
    Open,
    MissingReport,
}

/// The smallest caller: one run, kept in memory, on one session.
struct Runner {
    host: Arc<dyn AgentHost>,
    session: String,
    status: Mutex<Status>,
    reminded: AtomicBool,
}

impl Runner {
    async fn start(host: Arc<dyn AgentHost>) -> Arc<Self> {
        let session = host.create_session("w", "Bot").await.unwrap();
        let run = Arc::new(Self {
            host,
            session,
            status: Mutex::new(Status::Open),
            reminded: AtomicBool::new(false),
        });
        run.send("go").await;
        run
    }

    async fn send(&self, prompt: &str) {
        let lock = self.host.session_locks().send_lock(&self.session);
        let _sending = lock.lock().await;
        self.host
            .send_prompt(&self.session, prompt, &spec())
            .await
            .unwrap();
    }

    async fn turn_ended(&self) {
        let lock = self.host.session_locks().turn_end_lock(&self.session);
        let _turn_end = lock.lock().await;
        let phase = match *self.status.lock().unwrap() {
            Status::Open => RunPhase::Running,
            Status::MissingReport => RunPhase::NotRunning,
        };
        if decide_turn_end(phase, DONE).action != TurnAction::RemindOrSettle
            || !may_remind(self.host.session(&self.session).await)
        {
            return;
        }
        if !self.reminded.swap(true, Ordering::SeqCst) {
            self.send(&report_reminder("Reply with the report.")).await;
        } else {
            *self.status.lock().unwrap() = Status::MissingReport;
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_with_no_factory_is_reminded_once_then_settles() {
    let (_dir, fake, host) = host();
    let run = Runner::start(host).await;
    fake.set_idle(&run.session);
    *fake.send_delay.lock().unwrap() = Duration::from_millis(20);
    // Two stream loops end on one result: one reminder, and the run stays
    // open because the reminder's turn is running by then.
    tokio::join!(run.turn_ended(), run.turn_ended());
    let sends = || {
        fake.calls()
            .into_iter()
            .filter_map(|c| match c {
                Call::Send { prompt, .. } => Some(prompt),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(sends().len(), 2);
    assert!(sends()[1].ends_with("Reply with the report."));
    assert_eq!(*run.status.lock().unwrap(), Status::Open);

    fake.set_idle(&run.session);
    run.turn_ended().await;
    assert_eq!(sends().len(), 2);
    assert_eq!(*run.status.lock().unwrap(), Status::MissingReport);
}

#[tokio::test]
async fn the_fake_keeps_sessions_prompts_and_failures_like_the_app() {
    let (_dir, fake, host) = host();
    let session = host.create_session("w", "Bot").await.unwrap();
    let row = Database::open(host.db_path())
        .unwrap()
        .get_chat_session(&session)
        .unwrap()
        .unwrap();
    assert_eq!((row.workspace_id.as_str(), row.name.as_str()), ("w", "Bot"));

    // Steering needs a steerable turn.
    assert_eq!(host.session(&session).await, None);
    host.send_prompt(&session, "go", &spec()).await.unwrap();
    assert_eq!(host.session(&session).await, Some(BUSY));
    assert!(host.steer_prompt(&session, "hurry").await.is_err());
    fake.set_live(
        &session,
        SessionLiveness {
            steerable: true,
            ..BUSY
        },
    );
    host.steer_prompt(&session, "hurry").await.unwrap();

    // A prompt holds the session until every one is answered.
    for id in ["p1", "p2"] {
        fake.ask(
            &session,
            SessionPendingPrompt {
                request_id: id.into(),
                tool_name: "AskUserQuestion".into(),
                input: json!({}),
            },
        );
    }
    assert!(host.has_pending_request(&session, "p2").await);
    let answer = || PromptReply::Answer {
        answers: Default::default(),
    };
    let left = host.respond_to_request(&session, "p1", answer()).await;
    assert_eq!(left, Ok(1));
    assert!(host.session(&session).await.unwrap().needs_attention);
    let left = host.respond_to_request(&session, "p2", answer()).await;
    assert_eq!(left, Ok(0));
    assert!(!host.session(&session).await.unwrap().needs_attention);
    assert!(
        host.respond_to_request(&session, "p2", answer())
            .await
            .is_err()
    );

    host.stop_agent(&session).await.unwrap();
    assert!(host.session(&session).await.unwrap().idle());
    host.archive_session(&session).await.unwrap();
    assert_eq!(host.session(&session).await, None);

    let down = BackendCheck::Unavailable("not configured".into());
    fake.backends
        .lock()
        .unwrap()
        .insert("codex".into(), down.clone());
    assert_eq!(host.check_agent(Some("codex"), None).await, down);
    assert_eq!(host.check_agent(None, None).await, BackendCheck::Usable);
    fake.fail
        .lock()
        .unwrap()
        .extend([Op::Send, Op::CreateSession]);
    assert!(host.send_prompt(&session, "go", &spec()).await.is_err());
    assert!(host.create_session("w", "Bot").await.is_err());
}

/// The app's Stop drains a session's prompts, and archiving drops its agent
/// and archives the row: a reply that comes later has nowhere to go.
#[tokio::test]
async fn a_stopped_or_archived_session_takes_no_reply() {
    let (_dir, fake, host) = host();
    let stopped = host.create_session("w", "Stopped").await.unwrap();
    let archived = host.create_session("w", "Archived").await.unwrap();
    let other = host.create_session("w", "Other").await.unwrap();
    for session in [&stopped, &archived, &other] {
        fake.ask(
            session,
            SessionPendingPrompt {
                request_id: "p1".into(),
                tool_name: "AskUserQuestion".into(),
                input: json!({}),
            },
        );
    }
    let answer = || PromptReply::Answer {
        answers: Default::default(),
    };

    host.stop_agent(&stopped).await.unwrap();
    host.archive_session(&archived).await.unwrap();
    for session in [&stopped, &archived] {
        assert!(host.pending_requests(session).await.is_empty());
        assert!(!host.has_pending_request(session, "p1").await);
        let reply = host.respond_to_request(session, "p1", answer()).await;
        assert!(reply.is_err(), "{reply:?}");
    }
    assert!(
        !fake
            .calls()
            .iter()
            .any(|c| matches!(c, Call::Respond { .. })),
        "no reply was delivered"
    );

    let db = Database::open(host.db_path()).unwrap();
    let status = |id: &str| db.get_chat_session(id).unwrap().unwrap().status;
    assert_eq!(status(&archived), SessionStatus::Archived);
    assert_eq!(status(&stopped), SessionStatus::Active);
    // Another session's prompt is untouched.
    let reply = host.respond_to_request(&other, "p1", answer()).await;
    assert_eq!(reply, Ok(0));
}

#[tokio::test]
async fn a_send_is_in_flight_while_its_lock_is_held() {
    let locks = SessionLocks::default();
    assert!(!locks.is_sending("chat"));
    let lock = locks.send_lock("chat");
    let sending = lock.lock().await;
    assert!(locks.is_sending("chat") && !locks.is_sending("other"));
    drop(sending);
    assert!(!locks.is_sending("chat"));
}
