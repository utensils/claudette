//! The host's path counters follow its logical sessions (#1130): the
//! registry records each attach, move, detach and end, and a session
//! that resumes on the pipe after running direct counts a fallback.

use std::sync::Arc;

use uuid::Uuid;

use super::timings;
use crate::db::RelayPathDelta;
use crate::relay::path_stats::{PathStatsRecorder, RelayPathKind, RelaySessionSide};
use crate::relay::session::end_reason;
use crate::relay::session::registry::{GuestIdentity, LogicalSession, SessionRegistry};
use crate::remote_access::Role;
use crate::remote_access::scope::Scope;

fn guest() -> GuestIdentity {
    GuestIdentity {
        device_id: [9; 32],
        account_id: Uuid::from_u128(9),
        own_account: true,
        device_name: "device 9".into(),
        device_fingerprint: String::new(),
        account_fingerprint: String::new(),
        display_name: None,
    }
}

fn recorded() -> (
    Arc<SessionRegistry>,
    Arc<LogicalSession>,
    PathStatsRecorder,
    tempfile::TempDir,
) {
    let dir = tempfile::tempdir().unwrap();
    let rec = PathStatsRecorder::unstarted(&dir.path().join("claudette.db"));
    let (reg, _cleanup) = SessionRegistry::new(timings());
    reg.record_paths(rec.clone());
    let s = reg.create(guest(), Role::Owner, Scope::Machine);
    (reg, s, rec, dir)
}

fn sum(deltas: &[RelayPathDelta]) -> (u64, u64, u64, [u64; 3], bool, RelayPathKind) {
    let mut bytes = [0u64; 3];
    let (mut succeeded, mut fallbacks, mut offers) = (0, 0, 0);
    for d in deltas {
        for k in RelayPathKind::ALL {
            bytes[k.index()] += d.paths[k.index()].bytes_in + d.paths[k.index()].bytes_out;
        }
        succeeded += d.upgrade_successes;
        fallbacks += d.fallbacks;
        offers += d.upgrade_offers;
    }
    let last = deltas.last().unwrap();
    (
        succeeded,
        fallbacks,
        offers,
        bytes,
        last.ended,
        last.last_path,
    )
}

#[tokio::test]
async fn a_pipe_session_is_recorded_as_the_host_and_ends_with_the_session() {
    let (reg, s, rec, _dir) = recorded();
    let a = reg.attach(&s).unwrap();
    s.path_meter().bytes(RelayPathKind::Pipe).add_in(12);
    reg.detach(&s, a.generation);
    reg.end(&s, end_reason::ENDED_BY_HOST);
    let deltas = rec.take_pending();
    assert!(deltas.iter().all(|d| d.side == RelaySessionSide::Host));
    // Privacy: the row is keyed by the meter's own id, never the logical
    // session id (which sits next to the device and address elsewhere).
    assert_ne!(s.path_meter().record_id(), s.id.to_string());
    assert!(
        deltas
            .iter()
            .all(|d| d.session_id == s.path_meter().record_id())
    );
    assert!(deltas.iter().all(|d| d.session_id != s.id.to_string()));
    let (succeeded, fallbacks, _, bytes, ended, last) = sum(&deltas);
    assert_eq!((succeeded, fallbacks), (0, 0));
    assert_eq!(bytes, [12, 0, 0]);
    assert!(ended);
    assert_eq!(last, RelayPathKind::Pipe);
}

/// Pipe, a move to direct, the direct socket drops, a resume on the
/// pipe, then the end: one success and one fallback.
#[tokio::test]
async fn pipe_then_direct_then_back_to_the_pipe() {
    let (reg, s, rec, _dir) = recorded();
    let pipe = reg.attach(&s).unwrap();
    s.path_meter().upgrade_offered();
    let (direct, _handoff) = reg.attach_direct(&s).unwrap();
    // The moved pipe's late detach changes nothing.
    reg.detach(&s, pipe.generation);
    s.path_meter().bytes(RelayPathKind::Direct).add_out(300);
    reg.detach(&s, direct.generation);
    let held = reg
        .reserve_resume(&s.id, &[9; 32], &Uuid::from_u128(9))
        .unwrap();
    let resumed = reg.attach(&held).unwrap();
    assert!(resumed.resumed);
    let mid = sum(&rec.take_pending());
    assert_eq!((mid.0, mid.1, mid.2), (1, 1, 1), "success, fallback, offer");
    assert_eq!(mid.3, [0, 300, 0]);
    assert_eq!(mid.5, RelayPathKind::Pipe);
    assert!(!mid.4);

    reg.end(&s, end_reason::ENDED_BY_HOST);
    let end = sum(&rec.take_pending());
    assert!(end.4);
    assert_eq!((end.0, end.1), (0, 0), "counted once");
}

/// A session whose grace period runs out is closed in the counters too.
#[tokio::test]
async fn a_grace_expiry_ends_the_recorded_session() {
    let (reg, s, rec, _dir) = recorded();
    let a = reg.attach(&s).unwrap();
    reg.detach(&s, a.generation);
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    while !s.is_ended() {
        assert!(tokio::time::Instant::now() < deadline);
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(rec.take_pending().last().unwrap().ended);
    assert!(s.path_meter().is_closed());
}

/// Without a recorder the registry keeps nothing.
#[tokio::test]
async fn an_unrecorded_registry_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let rec = PathStatsRecorder::unstarted(&dir.path().join("db"));
    let (reg, _cleanup) = SessionRegistry::new(timings());
    let s = reg.create(guest(), Role::Owner, Scope::Machine);
    reg.attach(&s).unwrap();
    reg.end(&s, end_reason::ENDED_BY_HOST);
    assert!(rec.take_pending().is_empty());
}

/// Churn (#1130): a session the host accepted but no transport ever
/// attached to leaves no row and is not counted as a session.
#[tokio::test]
async fn a_session_that_never_attaches_leaves_no_row() {
    let (reg, s, rec, _dir) = recorded();
    reg.end(&s, end_reason::ENDED_BY_HOST);
    assert!(s.path_meter().is_closed());
    assert!(rec.take_pending().is_empty(), "never attached: no row");
}
