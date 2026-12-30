//! Logical sessions: grace period, resume, replacement, ending. The
//! exactly-once rules are what keep a terminal from being closed twice or
//! leaked.

use std::sync::Arc;
use std::time::Duration;

use uuid::Uuid;

use super::timings;
use crate::relay::session::end_reason;
use crate::relay::session::registry::{
    AttachSignal, Cleanup, GRACE_EXPIRED, GuestIdentity, ResumeRefusal, SessionRegistry,
};
use crate::remote_access::Role;

fn acct(device: u8) -> Uuid {
    Uuid::from_u128(u128::from(device))
}

fn guest(device: u8, own: bool) -> GuestIdentity {
    GuestIdentity {
        device_id: [device; 32],
        account_id: Uuid::from_u128(u128::from(device)),
        own_account: own,
        device_name: format!("device {device}"),
        device_fingerprint: String::new(),
        account_fingerprint: String::new(),
        display_name: None,
    }
}

async fn next_cleanup(rx: &mut tokio::sync::mpsc::UnboundedReceiver<Cleanup>) -> Cleanup {
    tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("cleanup in time")
        .expect("channel open")
}

/// A session whose transport dropped is kept for the grace period, then
/// ended, and its terminals are handed back once.
#[tokio::test]
async fn grace_expiry_ends_the_session_and_returns_its_terminals() {
    let (reg, mut cleanup) = SessionRegistry::new(timings());
    let s = reg.create(
        guest(1, true),
        Role::Owner,
        crate::remote_access::scope::Scope::Machine,
    );
    let a = reg.attach(&s).unwrap();
    assert!(!a.resumed);
    assert!(s.track_pty(7, None, |_, _| true));
    reg.detach(&s, a.generation);
    assert!(reg.get(&s.id).is_some(), "held during the grace period");
    let c = next_cleanup(&mut cleanup).await;
    assert_eq!(c.session.id, s.id);
    assert_eq!(c.ptys, vec![7]);
    assert!(s.is_ended());
    assert!(reg.get(&s.id).is_none());
    assert_eq!(
        reg.reserve_resume(&s.id, &[1; 32], &acct(1)).err(),
        Some(ResumeRefusal::Ended(GRACE_EXPIRED))
    );
    assert!(cleanup.try_recv().is_err(), "handed back exactly once");
}

/// Reattaching within the grace period keeps the session and its
/// terminals; the new attachment is a resume.
#[tokio::test]
async fn resume_within_the_grace_period_keeps_the_terminals() {
    let (reg, mut cleanup) = SessionRegistry::new(timings());
    let s = reg.create(
        guest(1, true),
        Role::Owner,
        crate::remote_access::scope::Scope::Machine,
    );
    let first = reg.attach(&s).unwrap();
    s.track_pty(3, None, |_, _| true);
    reg.detach(&s, first.generation);
    let held = reg
        .reserve_resume(&s.id, &[1; 32], &acct(1))
        .expect("still held");
    let second = reg.attach(&held).unwrap();
    assert!(second.resumed);
    tokio::time::sleep(timings().grace * 3).await;
    assert!(!s.is_ended());
    assert_eq!(s.ptys(), vec![3]);
    assert!(cleanup.try_recv().is_err());
    // Another device cannot resume it.
    assert!(reg.reserve_resume(&s.id, &[2; 32], &acct(1)).is_err());
}

/// A resume that arrives while the old transport still looks attached
/// replaces it; the old transport's late detach changes nothing.
#[tokio::test]
async fn a_new_transport_replaces_the_attached_one() {
    let (reg, mut cleanup) = SessionRegistry::new(timings());
    let s = reg.create(
        guest(1, true),
        Role::Owner,
        crate::remote_access::scope::Scope::Machine,
    );
    let old = reg.attach(&s).unwrap();
    let new = reg.attach(&s).unwrap();
    assert_eq!(*old.signal.borrow(), AttachSignal::Replaced);
    reg.detach(&s, old.generation);
    tokio::time::sleep(timings().grace * 3).await;
    assert!(s.is_attached() && !s.is_ended());
    assert!(cleanup.try_recv().is_err());
    assert_eq!(*new.signal.borrow(), AttachSignal::Live);
}

/// Ending a session (revocation) tells the transport, returns the
/// terminals at once, refuses resume and attaching, and refuses to track
/// a terminal that finished starting afterwards.
#[tokio::test]
async fn ending_a_session_is_immediate_and_final() {
    let (reg, mut cleanup) = SessionRegistry::new(timings());
    let s = reg.create(
        guest(1, true),
        Role::Owner,
        crate::remote_access::scope::Scope::Machine,
    );
    let a = reg.attach(&s).unwrap();
    s.track_pty(9, None, |_, _| true);
    assert!(reg.end(&s, end_reason::DEVICE_REVOKED));
    assert_eq!(
        *a.signal.borrow(),
        AttachSignal::Ended(end_reason::DEVICE_REVOKED)
    );
    let c = tokio::time::timeout(Duration::from_millis(50), cleanup.recv())
        .await
        .expect("no grace period")
        .unwrap();
    assert_eq!(c.ptys, vec![9]);
    assert_eq!(
        reg.reserve_resume(&s.id, &[1; 32], &acct(1)).err(),
        Some(ResumeRefusal::Ended(end_reason::DEVICE_REVOKED)),
        "a refused resume carries the real reason"
    );
    assert_eq!(
        reg.reserve_resume(&s.id, &[2; 32], &acct(1)).err(),
        Some(ResumeRefusal::Unknown),
        "only to the guest the session belonged to"
    );
    assert_eq!(s.end_reason(), Some(end_reason::DEVICE_REVOKED));
    assert!(reg.attach(&s).is_none());
    assert!(
        !s.track_pty(10, None, |_, _| true),
        "a terminal started after the end is not kept"
    );
    assert!(!reg.end(&s, end_reason::DEVICE_REVOKED), "ends once");
}

/// A role change applies to the caller built for the next request.
#[tokio::test]
async fn the_caller_carries_the_current_role_and_identity() {
    let (reg, _cleanup) = SessionRegistry::new(timings());
    let s = reg.create(
        guest(4, false),
        Role::Operator,
        crate::remote_access::scope::Scope::Machine,
    );
    let changes = s.subscribe_role();
    assert_eq!(s.caller().role, Role::Operator);
    s.set_role(Role::Viewer);
    assert!(changes.has_changed().unwrap());
    let c = s.caller();
    assert_eq!(c.role, Role::Viewer);
    assert_eq!(c.session_id, s.id.to_string());
    assert_eq!(
        c.device_id.as_deref(),
        Some(crate::relay::encoding::b64(&[4; 32]).as_str())
    );
    assert_eq!(c.account_id, Some(Uuid::from_u128(4).to_string()));
    assert_eq!(reg.other_account_sessions(&Uuid::from_u128(4)), 1);
}

/// Resume racing the grace timer: whichever wins, the session is either
/// still live with its terminal or ended with the terminal handed back
/// exactly once. Never both, never neither.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn resume_racing_the_grace_timer_has_one_winner() {
    let t = crate::relay::session::SessionTimings {
        grace: Duration::from_millis(20),
        ..timings()
    };
    let (reg, mut cleanup) = SessionRegistry::new(t);
    let mut resumed = 0;
    let mut expired = 0;
    for i in 0..60u64 {
        let s = reg.create(
            guest(1, true),
            Role::Owner,
            crate::remote_access::scope::Scope::Machine,
        );
        let a = reg.attach(&s).unwrap();
        s.track_pty(i, None, |_, _| true);
        reg.detach(&s, a.generation);
        tokio::time::sleep(Duration::from_micros(18_000 + (i % 5) * 1_000)).await;
        let reg2 = Arc::clone(&reg);
        let id = s.id;
        let won = tokio::spawn(async move {
            reg2.reserve_resume(&id, &[1; 32], &acct(1))
                .ok()
                .and_then(|held| reg2.attach(&held))
                .is_some()
        })
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(60)).await;
        let cleaned = cleanup.try_recv().ok();
        if won {
            resumed += 1;
            assert!(
                cleaned.is_none(),
                "a resumed session must not be cleaned up"
            );
            assert!(!s.is_ended());
            assert_eq!(s.ptys(), vec![i]);
            reg.end(&s, end_reason::ENDED_BY_HOST);
            assert_eq!(next_cleanup(&mut cleanup).await.ptys, vec![i]);
        } else {
            expired += 1;
            let c = cleaned.expect("an expired session is cleaned up");
            assert_eq!(c.ptys, vec![i]);
            assert!(s.is_ended());
        }
        assert!(cleanup.try_recv().is_err(), "exactly once");
    }
    eprintln!("resume race: {resumed} resumed, {expired} expired");
    assert_eq!(resumed + expired, 60);
}

/// A resume must come from the same guest device *and* account as the
/// session (a device id reused under another account gets nothing).
#[tokio::test]
async fn resume_requires_the_same_guest_account() {
    let (reg, _cleanup) = SessionRegistry::new(timings());
    let s = reg.create(
        guest(1, true),
        Role::Owner,
        crate::remote_access::scope::Scope::Machine,
    );
    let a = reg.attach(&s).unwrap();
    reg.detach(&s, a.generation);
    assert_eq!(
        reg.reserve_resume(&s.id, &[1; 32], &acct(2)).err(),
        Some(ResumeRefusal::Unknown)
    );
    assert!(reg.reserve_resume(&s.id, &[1; 32], &acct(1)).is_ok());
}

fn granted(workspaces: &[&str]) -> crate::remote_access::scope::Scope {
    crate::remote_access::scope::Scope::Granted {
        workspaces: workspaces.iter().map(|w| w.to_string()).collect(),
        repositories: Default::default(),
    }
}

/// `ws` is in scope when the scope grants it by id (no lookups here).
fn by_id(scope: &crate::remote_access::scope::Scope, ws: &str) -> bool {
    scope.allows_workspace_of(ws, "no-repo")
}

/// #1126: narrowing a scope gives back the terminals outside it, keeps
/// the ones inside, and, once the whole machine is gone, the chats whose
/// agents the session started.
#[tokio::test]
async fn narrowing_a_scope_releases_terminals_outside_it_and_started_agents() {
    use crate::remote_access::scope::Scope;
    let (reg, _cleanup) = SessionRegistry::new(timings());
    let s = reg.create(guest(2, false), Role::Collaborator, Scope::Machine);
    assert!(s.track_pty(1, Some("wa".into()), by_id));
    assert!(s.track_pty(2, Some("wb".into()), by_id));
    assert!(s.track_pty(3, None, by_id));
    assert!(s.track_prompt("chat-a", &Scope::Machine));
    assert!(s.track_run("run-a", &Scope::Machine));
    // Still the whole machine: nothing released.
    let kept = s.set_access(Role::Viewer, Arc::new(Scope::Machine), by_id);
    assert_eq!(kept, Default::default());
    let released = s.set_access(Role::Viewer, Arc::new(granted(&["wa"])), by_id);
    assert_eq!(released.ptys, vec![2, 3]);
    assert_eq!(released.chats, vec!["chat-a".to_string()]);
    assert_eq!(released.runs, vec!["run-a".to_string()]);
    assert!(s.started_runs().is_empty());
    assert_eq!(s.ptys(), vec![1]);
    assert!(s.prompted_chats().is_empty());
    assert_eq!(s.role(), Role::Viewer);
}

/// #1126 finding 7: a terminal that finished starting after the scope
/// narrowed past its workspace is not kept, and a prompt authorized with
/// the whole machine that lands after it was taken away is not either.
#[tokio::test]
async fn tracking_rechecks_the_scope_as_it_is_now() {
    use crate::remote_access::scope::Scope;
    let (reg, _cleanup) = SessionRegistry::new(timings());
    let s = reg.create(guest(2, false), Role::Operator, granted(&["wa", "wb"]));
    s.set_access(Role::Operator, Arc::new(granted(&["wa"])), by_id);
    assert!(!s.track_pty(5, Some("wb".into()), by_id), "narrowed away");
    assert!(!s.track_pty(6, None, by_id), "no workspace");
    assert!(s.track_pty(7, Some("wa".into()), by_id));
    assert_eq!(s.ptys(), vec![7]);

    let m = reg.create(guest(3, false), Role::Collaborator, Scope::Machine);
    m.set_access(Role::Viewer, Arc::new(granted(&["wa"])), by_id);
    assert!(!m.track_prompt("chat-a", &Scope::Machine));
    assert!(m.prompted_chats().is_empty());
    assert!(!m.track_run("run-a", &Scope::Machine));
    assert!(m.started_runs().is_empty());
}

/// #1126 finding 4: losing access stops the agents a session started;
/// merely disconnecting does not.
#[tokio::test]
async fn revoking_access_stops_started_agents_but_disconnecting_does_not() {
    use crate::remote_access::scope::Scope;
    let (reg, mut cleanup) = SessionRegistry::new(timings());
    let s = reg.create(guest(2, false), Role::Collaborator, Scope::Machine);
    assert!(s.track_prompt("chat-a", &Scope::Machine));
    assert!(reg.end(&s, end_reason::ACCESS_REVOKED));
    let c = next_cleanup(&mut cleanup).await;
    assert_eq!(c.chats, vec!["chat-a".to_string()]);
    // A prompt landing after the revocation is stopped by its caller.
    assert!(!s.track_prompt("chat-late", &Scope::Machine));

    let d = reg.create(guest(3, false), Role::Collaborator, Scope::Machine);
    let a = reg.attach(&d).unwrap();
    assert!(d.track_prompt("chat-b", &Scope::Machine));
    reg.detach(&d, a.generation);
    let c = next_cleanup(&mut cleanup).await;
    assert_eq!(c.session.id, d.id);
    assert!(c.chats.is_empty(), "a grace expiry leaves agents running");
}

/// #1210: a revoked session hands over the factory runs it started, and
/// only its own; a session that merely disconnected hands over none.
#[tokio::test]
async fn revoking_access_hands_over_only_that_sessions_factory_runs() {
    use crate::remote_access::scope::Scope;
    let (reg, mut cleanup) = SessionRegistry::new(timings());
    let s = reg.create(guest(2, false), Role::Owner, Scope::Machine);
    let other = reg.create(guest(3, false), Role::Owner, Scope::Machine);
    assert!(s.track_run("run-b", &Scope::Machine));
    assert!(s.track_run("run-a", &Scope::Machine));
    assert!(other.track_run("run-other", &Scope::Machine));
    assert!(reg.end(&s, end_reason::ACCESS_REVOKED));
    let c = next_cleanup(&mut cleanup).await;
    assert_eq!(c.runs, vec!["run-a".to_string(), "run-b".to_string()]);
    assert_eq!(other.started_runs(), vec!["run-other".to_string()]);
    // A run that finished starting after the revocation is stopped by its
    // caller.
    assert!(!s.track_run("run-late", &Scope::Machine));

    let a = reg.attach(&other).unwrap();
    reg.detach(&other, a.generation);
    let c = next_cleanup(&mut cleanup).await;
    assert_eq!(c.session.id, other.id);
    assert!(c.runs.is_empty(), "a grace expiry leaves runs going");
}

/// Removing one of the host user's own devices never stops agents it
/// prompted: they are the host user's own work.
#[tokio::test]
async fn an_own_device_ended_as_revoked_stops_no_agents() {
    use crate::remote_access::scope::Scope;
    let (reg, mut cleanup) = SessionRegistry::new(timings());
    let s = reg.create(guest(1, true), Role::Owner, Scope::Machine);
    assert!(s.track_prompt("chat-a", &Scope::Machine));
    assert!(s.prompted_chats().is_empty(), "own devices are not tracked");
    assert!(s.track_run("run-a", &Scope::Machine));
    assert!(s.started_runs().is_empty(), "own devices are not tracked");
    assert!(reg.end(&s, end_reason::DEVICE_REVOKED));
    let c = next_cleanup(&mut cleanup).await;
    assert!(c.chats.is_empty(), "{:?}", c.chats);

    // Even a chat recorded some other way is not handed to cleanup.
    let o = reg.create(guest(1, true), Role::Owner, Scope::Machine);
    o.record_prompt_unchecked("chat-b");
    o.record_run_unchecked("run-b");
    assert!(reg.end(&o, end_reason::DEVICE_REVOKED));
    let c = next_cleanup(&mut cleanup).await;
    assert!(c.chats.is_empty(), "{:?}", c.chats);
    assert!(c.runs.is_empty(), "{:?}", c.runs);
}

/// The caller revoke cleanup stops agents as never acts as the factory
/// owner, even for an Owner's session; the session's own requests still do.
#[tokio::test]
async fn revoke_cleanup_never_acts_as_the_owner() {
    let (reg, _cleanup) = SessionRegistry::new(timings());
    let s = reg.create(
        guest(1, true),
        Role::Owner,
        crate::remote_access::scope::Scope::Machine,
    );
    assert!(s.caller().is_owner_acting());
    let cleanup = s.cleanup_caller(Role::Approver);
    assert_eq!(cleanup.role, Role::Owner);
    assert!(cleanup.host_cleanup);
    assert!(!cleanup.is_owner_acting());
    assert!(!s.caller().host_cleanup);
}
