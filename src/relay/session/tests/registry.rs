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
    assert!(s.track_pty(7, None));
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
    s.track_pty(3, None);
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
    s.track_pty(9, None);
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
        !s.track_pty(10, None),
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
        s.track_pty(i, None);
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
