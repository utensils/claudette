//! Path counters over a real direct listener (#1130): both ends count the
//! pipe, the cutover and the direct path, and failed upgrades, through
//! the same code the app runs.

use claudette::db::RelayPathDelta;
use claudette::relay::path_stats::{RelayPathKind, RelaySessionSide};

use super::*;

/// A session's deltas, summed as the database would.
struct Totals {
    bytes_in: [u64; 3],
    bytes_out: [u64; 3],
    offers: u64,
    attempts: u64,
    succeeded: u64,
    failed: u64,
    fallbacks: u64,
    last: RelayPathKind,
    ended: bool,
}

/// Each world runs one session, so a side's deltas are that session's.
/// They share one row id, and it is never the logical session id
/// (privacy: that id is logged next to the peer address).
fn totals(deltas: &[RelayPathDelta], side: RelaySessionSide, session: Uuid) -> Totals {
    let mine: Vec<&RelayPathDelta> = deltas.iter().filter(|d| d.side == side).collect();
    assert!(!mine.is_empty(), "no {side:?} deltas for the session");
    let row = &mine[0].session_id;
    assert!(
        mine.iter().all(|d| &d.session_id == row),
        "one row per session"
    );
    assert_ne!(*row, session.to_string(), "stored under its own id");
    let mut t = Totals {
        bytes_in: [0; 3],
        bytes_out: [0; 3],
        offers: 0,
        attempts: 0,
        succeeded: 0,
        failed: 0,
        fallbacks: 0,
        last: RelayPathKind::Pipe,
        ended: false,
    };
    for d in mine {
        for k in RelayPathKind::ALL {
            t.bytes_in[k.index()] += d.paths[k.index()].bytes_in;
            t.bytes_out[k.index()] += d.paths[k.index()].bytes_out;
        }
        t.offers += d.upgrade_offers;
        t.attempts += d.upgrade_attempts;
        t.succeeded += d.upgrade_successes;
        t.failed += d.upgrade_failures;
        t.fallbacks += d.fallbacks;
        t.last = d.last_path;
        t.ended |= d.ended;
    }
    t
}

const PIPE: usize = 0;
const DIRECT: usize = 1;
const IROH: usize = 2;

/// Host and guest both record the pipe, one successful upgrade, and the
/// direct path, and close the session when it ends.
#[tokio::test]
async fn both_ends_count_the_pipe_then_the_direct_path() {
    let w = World::new(Offer::default()).await;
    let guest_stats = PathStatsRecorder::unstarted(&w._tls.path().join("guest.db"));
    let t = w.connect(&w.b, true).await;
    t.record_paths(&guest_stats);
    wait_path(&t, TransportPath::Direct).await;
    assert_eq!(
        call(&t, "load_initial_data", json!({})).await["result"]["ok"],
        true
    );
    wait_until(|| w.relay.pipes()[0].host_closed()).await;
    let id = t.session_id();
    drop(t);
    assert!(w.acceptor.registry().end_by_host(&id));

    let host = totals(&w.stats.take_pending(), RelaySessionSide::Host, id);
    assert!(host.ended);
    assert_eq!(host.last, RelayPathKind::Direct);
    assert_eq!(
        (
            host.offers,
            host.attempts,
            host.succeeded,
            host.failed,
            host.fallbacks
        ),
        (1, 1, 1, 0, 0)
    );
    assert!(host.bytes_in[PIPE] > 0 && host.bytes_out[PIPE] > 0);
    assert!(host.bytes_in[DIRECT] > 0 && host.bytes_out[DIRECT] > 0);
    assert_eq!(host.bytes_in[IROH] + host.bytes_out[IROH], 0);

    let guest = totals(&guest_stats.take_pending(), RelaySessionSide::Guest, id);
    assert!(guest.ended);
    assert_eq!(guest.last, RelayPathKind::Direct);
    assert_eq!(
        (guest.offers, guest.attempts, guest.succeeded, guest.failed),
        (1, 1, 1, 0)
    );
    // The guest counted the pipe from its first frame, before it was
    // asked to record.
    assert!(guest.bytes_in[PIPE] > 0 && guest.bytes_out[PIPE] > 0);
    assert!(guest.bytes_in[DIRECT] > 0 && guest.bytes_out[DIRECT] > 0);
}

/// No candidate answers: the guest counts a failed attempt and stays on
/// the pipe; the host only counts the offer, since nothing reached it.
#[tokio::test]
async fn an_upgrade_that_finds_no_listener_counts_a_failure_and_stays_on_the_pipe() {
    let closed_port = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let w = World::new(Offer {
        candidates: Some(vec![Candidate {
            host: "127.0.0.1".into(),
            port: closed_port,
        }]),
        ..Offer::default()
    })
    .await;
    let guest_stats = PathStatsRecorder::unstarted(&w._tls.path().join("guest.db"));
    let t = w.connect(&w.b, true).await;
    t.record_paths(&guest_stats);
    tokio::time::sleep(timings().probe_total + Duration::from_millis(300)).await;
    assert_eq!(*t.path().borrow(), TransportPath::Pipe);
    let id = t.session_id();

    let guest = totals(&guest_stats.take_pending(), RelaySessionSide::Guest, id);
    assert_eq!(
        (guest.offers, guest.attempts, guest.succeeded, guest.failed),
        (1, 1, 0, 1)
    );
    assert_eq!(guest.last, RelayPathKind::Pipe);
    assert_eq!(guest.bytes_in[DIRECT] + guest.bytes_out[DIRECT], 0);

    drop(t);
    assert!(w.acceptor.registry().end_by_host(&id));
    let host = totals(&w.stats.take_pending(), RelaySessionSide::Host, id);
    assert_eq!(
        (host.offers, host.attempts, host.succeeded, host.failed),
        (1, 0, 0, 0)
    );
    assert_eq!(host.last, RelayPathKind::Pipe);
}

/// An upgrade that reaches the host with a live token but a bad proof is
/// a failed attempt there; a good one after it succeeds.
#[tokio::test]
async fn the_host_counts_refused_and_accepted_upgrades() {
    let w = World::new(Offer::default()).await;
    let t = w.connect(&w.b, false).await;
    let (port, fp) = w.listening().await;
    let reg = w.acceptor.registry();
    let token = reg
        .upgrade_tokens()
        .mint(t.session_id(), w.b.device_id(), Duration::from_secs(60));
    let r = authenticate_raw(
        port,
        &fp,
        upgrade_params(
            &w.b.identity(),
            &token,
            t.session_id(),
            &w.host_id,
            &[0x24; 32],
        ),
    )
    .await;
    assert!(auth_failed(&r), "{r}");
    let token = reg
        .upgrade_tokens()
        .mint(t.session_id(), w.b.device_id(), Duration::from_secs(60));
    let r = authenticate_raw(
        port,
        &fp,
        upgrade_params(&w.b.identity(), &token, t.session_id(), &w.host_id, &fp),
    )
    .await;
    assert_eq!(r["result"]["session_id"], json!(t.session_id().to_string()));
    let host = totals(
        &w.stats.take_pending(),
        RelaySessionSide::Host,
        t.session_id(),
    );
    assert_eq!((host.attempts, host.succeeded, host.failed), (2, 1, 1));
    assert_eq!(host.last, RelayPathKind::Direct);
}
