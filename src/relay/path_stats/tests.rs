//! Path counters: each path and transition, the flush rules, storage
//! through the recorder, and that recording never touches the network.

use std::sync::Arc;
use std::time::Duration;

use uuid::Uuid;

use super::*;
use crate::db::RelayPathDelta;

fn meter(side: RelaySessionSide) -> (Arc<PathMeter>, PathStatsRecorder, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let recorder = PathStatsRecorder::unstarted(&dir.path().join("claudette.db"));
    let m = PathMeter::new(side);
    m.record_to(&recorder);
    (m, recorder, dir)
}

/// The deltas summed, as the database would hold them.
fn total(deltas: &[RelayPathDelta]) -> RelayPathDelta {
    let mut t = deltas.first().expect("at least one delta").clone();
    for d in &deltas[1..] {
        for i in 0..3 {
            t.paths[i].duration_ms += d.paths[i].duration_ms;
            t.paths[i].bytes_in += d.paths[i].bytes_in;
            t.paths[i].bytes_out += d.paths[i].bytes_out;
        }
        t.upgrade_offers += d.upgrade_offers;
        t.upgrade_attempts += d.upgrade_attempts;
        t.upgrade_successes += d.upgrade_successes;
        t.upgrade_failures += d.upgrade_failures;
        t.fallbacks += d.fallbacks;
        t.last_path = d.last_path;
        t.ended |= d.ended;
        t.at_ms = d.at_ms;
    }
    t
}

const PIPE: usize = 0;
const DIRECT: usize = 1;
const IROH: usize = 2;

#[test]
fn a_session_on_the_pipe_records_its_bytes_and_time() {
    let (m, rec, _dir) = meter(RelaySessionSide::Host);
    m.enter(RelayPathKind::Pipe);
    let pipe = m.bytes(RelayPathKind::Pipe);
    pipe.add_in(100);
    pipe.add_out(40);
    std::thread::sleep(Duration::from_millis(20));
    m.close();
    let deltas = rec.take_pending();
    let last = deltas.last().unwrap();
    assert!(last.ended, "closing flushes the end");
    let t = total(&deltas);
    assert_eq!(t.side, RelaySessionSide::Host);
    assert_eq!(t.last_path, RelayPathKind::Pipe);
    assert_eq!((t.paths[PIPE].bytes_in, t.paths[PIPE].bytes_out), (100, 40));
    assert!(t.paths[PIPE].duration_ms >= 20, "{:?}", t.paths[PIPE]);
    assert!(t.paths[DIRECT].is_zero());
    assert!(t.paths[IROH].is_zero(), "iroh is not built: always zero");
    assert_eq!(t.fallbacks, 0);
}

/// Pipe, then a direct upgrade: the time splits at the cutover, and the
/// pipe still draining after it keeps counting as the pipe.
#[test]
fn moving_from_the_pipe_to_direct_splits_time_and_bytes() {
    let (m, rec, _dir) = meter(RelaySessionSide::Guest);
    m.enter(RelayPathKind::Pipe);
    let pipe = m.bytes(RelayPathKind::Pipe);
    pipe.add_out(10);
    m.upgrade_offered();
    m.upgrade_attempted();
    std::thread::sleep(Duration::from_millis(15));
    m.upgrade_succeeded(RelayPathKind::Direct);
    // The transition flushed: the pipe's time is out already.
    let at_cutover = total(&rec.take_pending());
    assert_eq!(at_cutover.last_path, RelayPathKind::Direct);
    assert!(at_cutover.paths[PIPE].duration_ms >= 15);
    assert_eq!(at_cutover.paths[PIPE].bytes_out, 10);
    assert_eq!(at_cutover.upgrade_successes, 1);

    pipe.add_in(7); // a response the draining pipe carried
    let direct = m.bytes(RelayPathKind::Direct);
    direct.add_in(1_000);
    direct.add_out(500);
    std::thread::sleep(Duration::from_millis(15));
    m.close();
    let after = total(&rec.take_pending());
    assert!(after.ended);
    assert_eq!(after.last_path, RelayPathKind::Direct);
    assert_eq!(after.paths[PIPE].bytes_in, 7);
    assert_eq!(
        after.paths[PIPE].duration_ms, 0,
        "the pipe's time ended at the cutover"
    );
    assert_eq!(
        (after.paths[DIRECT].bytes_in, after.paths[DIRECT].bytes_out),
        (1_000, 500)
    );
    assert!(after.paths[DIRECT].duration_ms >= 15);
    let all = RelayPathDelta {
        upgrade_offers: at_cutover.upgrade_offers + after.upgrade_offers,
        upgrade_attempts: at_cutover.upgrade_attempts + after.upgrade_attempts,
        ..after
    };
    assert_eq!((all.upgrade_offers, all.upgrade_attempts), (1, 1));
    assert_eq!(all.fallbacks, 0);
}

/// A direct transport that drops, then a resume on the pipe: a fallback.
#[test]
fn a_direct_session_that_resumes_on_the_pipe_counts_a_fallback() {
    let (m, rec, _dir) = meter(RelaySessionSide::Host);
    m.enter(RelayPathKind::Pipe);
    m.upgrade_succeeded(RelayPathKind::Direct);
    m.leave();
    m.enter(RelayPathKind::Pipe);
    m.close();
    let t = total(&rec.take_pending());
    assert_eq!(t.fallbacks, 1);
    assert_eq!(t.last_path, RelayPathKind::Pipe);
    // A pipe resume after a pipe drop is no fallback.
    let (m, rec, _dir) = meter(RelaySessionSide::Host);
    m.enter(RelayPathKind::Pipe);
    m.leave();
    m.enter(RelayPathKind::Pipe);
    m.close();
    assert_eq!(total(&rec.take_pending()).fallbacks, 0);
}

/// An upgrade that fails leaves the session on the pipe, counted as a
/// failure.
#[test]
fn a_failed_upgrade_stays_on_the_pipe() {
    let (m, rec, _dir) = meter(RelaySessionSide::Guest);
    m.enter(RelayPathKind::Pipe);
    m.upgrade_offered();
    m.upgrade_attempted();
    m.upgrade_failed();
    m.close();
    let t = total(&rec.take_pending());
    assert_eq!(
        (
            t.upgrade_attempts,
            t.upgrade_successes,
            t.upgrade_failures,
            t.fallbacks
        ),
        (1, 0, 1, 0)
    );
    assert_eq!(t.last_path, RelayPathKind::Pipe);
}

#[test]
fn nothing_is_recorded_after_close() {
    let (m, rec, _dir) = meter(RelaySessionSide::Host);
    m.enter(RelayPathKind::Pipe);
    m.close();
    let n = rec.take_pending().len();
    assert!(n >= 1);
    m.close();
    m.enter(RelayPathKind::Direct);
    m.leave();
    m.flush();
    assert!(
        rec.take_pending().is_empty(),
        "an ended session stays ended"
    );
}

/// Counted before a recorder was set, recorded with the first flush
/// after (a guest records once its caller asks).
#[test]
fn counts_wait_for_a_recorder() {
    let dir = tempfile::tempdir().unwrap();
    let m = PathMeter::new(RelaySessionSide::Guest);
    m.enter(RelayPathKind::Pipe);
    m.bytes(RelayPathKind::Pipe).add_in(33);
    let rec = PathStatsRecorder::unstarted(&dir.path().join("db"));
    assert!(rec.take_pending().is_empty());
    m.record_to(&rec);
    let t = total(&rec.take_pending());
    assert_eq!(t.paths[PIPE].bytes_in, 33);
}

/// The periodic flush moves a live session's totals; an idle one with
/// nothing new adds no row.
#[test]
fn the_periodic_flush_covers_live_sessions_only() {
    let (m, rec, _dir) = meter(RelaySessionSide::Host);
    m.enter(RelayPathKind::Pipe);
    rec.take_pending();
    m.bytes(RelayPathKind::Pipe).add_out(5);
    rec.flush_live();
    let d = rec.take_pending();
    assert_eq!(d.len(), 1);
    assert_eq!(d[0].paths[PIPE].bytes_out, 5);
    assert!(!d[0].ended);

    m.leave();
    rec.take_pending();
    rec.flush_live();
    assert!(
        rec.take_pending().is_empty(),
        "detached and idle: nothing new"
    );

    m.close();
    rec.take_pending();
    rec.flush_live();
    assert!(rec.take_pending().is_empty(), "ended sessions are not live");
}

/// Through the database: the queued deltas land as one row per session.
#[test]
fn pending_deltas_are_written_to_the_database() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("claudette.db");
    let rec = PathStatsRecorder::unstarted(&db_path);
    for side in [RelaySessionSide::Host, RelaySessionSide::Guest] {
        let m = PathMeter::new(side);
        m.record_to(&rec);
        m.enter(RelayPathKind::Pipe);
        m.bytes(RelayPathKind::Pipe).add_in(10);
        m.upgrade_succeeded(RelayPathKind::Direct);
        m.bytes(RelayPathKind::Direct).add_in(20);
        m.close();
    }
    rec.write_pending().unwrap();
    let s = read_stats(&db_path).unwrap();
    assert_eq!((s.sessions, s.host_sessions, s.guest_sessions), (2, 1, 1));
    assert_eq!(s.paths[PIPE].bytes_in, 20);
    assert_eq!(s.paths[DIRECT].bytes_in, 40);
    assert_eq!(s.upgrades.succeeded, 2);
}

/// Privacy (#1130): the recorder and its storage import nothing that can
/// reach the network. A scan of the sources, so adding such a dependency
/// fails here.
#[test]
fn the_recorder_has_no_network_code() {
    let sources = [
        ("relay/path_stats.rs", include_str!("../path_stats.rs")),
        (
            "db/relay_path_stats.rs",
            include_str!("../../db/relay_path_stats.rs"),
        ),
    ];
    let forbidden = [
        "std::net",
        "tokio::net",
        "TcpStream",
        "UdpSocket",
        "reqwest",
        "hyper",
        "tungstenite",
        "relay::http",
        "relay::api",
        "relay::channels",
        "relay::signaling",
        "RelayClient",
        "Signaling",
        "transport::ws",
        "mdns",
    ];
    for (name, source) in sources {
        // Only the code: the module docs may say what it does not do.
        let code: String = source
            .lines()
            .filter(|l| !l.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        for word in forbidden {
            assert!(
                !code.contains(word),
                "{name} mentions {word}: path counters must stay local"
            );
        }
    }
}

/// Privacy (#1130): a whole record, flush and write cycle runs on a
/// runtime with no I/O driver, where any Tokio socket would panic, and
/// lands in the database.
#[test]
fn recording_runs_without_any_network_driver() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("claudette.db");
    rt.block_on(async {
        let rec = PathStatsRecorder::for_database(&db_path);
        let m = PathMeter::new(RelaySessionSide::Host);
        m.record_to(&rec);
        m.enter(RelayPathKind::Pipe);
        m.bytes(RelayPathKind::Pipe).add_out(64);
        m.close();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        loop {
            let s = read_stats(&db_path).unwrap();
            if s.paths[PIPE].bytes_out == 64 {
                break;
            }
            assert!(tokio::time::Instant::now() < deadline, "the writer wrote");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    });
}

/// The writer of a recorder whose runtime went away is replaced on the
/// next use.
#[test]
fn a_recorder_restarts_its_writer_on_a_new_runtime() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("claudette.db");
    for round in 1..=2u64 {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap();
        rt.block_on(async {
            let rec = PathStatsRecorder::for_database(&db_path);
            let m = PathMeter::new(RelaySessionSide::Guest);
            m.record_to(&rec);
            m.enter(RelayPathKind::Pipe);
            m.close();
            let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
            while read_stats(&db_path).unwrap().sessions < round {
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "round {round} written"
                );
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        });
        drop(rt);
    }
}

/// Churn (#1130): a session that is recorded but never carried by a
/// transport leaves no row, whatever else it counted, so a guest opening
/// and abandoning sessions cannot push history out of the cap.
#[test]
fn a_session_that_never_attaches_leaves_no_row() {
    let (m, rec, _dir) = meter(RelaySessionSide::Host);
    m.upgrade_offered();
    m.upgrade_failed();
    m.leave();
    rec.flush_live();
    m.close();
    assert!(rec.take_pending().is_empty(), "never attached: no row");
}

/// Privacy (#1130): each meter keys its row with an id of its own, so a
/// row cannot be joined to the logical session id other tables and logs
/// hold next to the device and address.
#[test]
fn each_meter_records_under_its_own_random_id() {
    let (a, rec, _dir) = meter(RelaySessionSide::Host);
    let b = PathMeter::new(RelaySessionSide::Host);
    b.record_to(&rec);
    assert_ne!(a.record_id(), b.record_id());
    assert!(Uuid::parse_str(a.record_id()).is_ok());
    a.enter(RelayPathKind::Pipe);
    a.close();
    let deltas = rec.take_pending();
    assert!(deltas.iter().all(|d| d.session_id == a.record_id()));
}

/// A write that fails (the database path is a directory) keeps the
/// deltas queued for the next try instead of losing them.
#[test]
fn a_failed_write_keeps_the_deltas_for_the_next_try() {
    let dir = tempfile::tempdir().unwrap();
    let rec = PathStatsRecorder::unstarted(dir.path());
    let m = PathMeter::new(RelaySessionSide::Guest);
    m.record_to(&rec);
    m.enter(RelayPathKind::Pipe);
    m.bytes(RelayPathKind::Pipe).add_in(42);
    m.close();
    assert!(rec.write_pending().is_err());
    let kept = rec.take_pending();
    assert!(!kept.is_empty(), "the failed write's deltas are back");
    let t = total(&kept);
    assert_eq!(t.paths[PIPE].bytes_in, 42);
    assert!(t.ended);
}

/// The requeue keeps the failed deltas ahead of newer ones, and at most
/// `MAX_QUEUED`.
#[test]
fn the_requeue_keeps_order_and_is_bounded() {
    let dir = tempfile::tempdir().unwrap();
    let rec = PathStatsRecorder::unstarted(dir.path());
    let delta = |n: u64| RelayPathDelta {
        session_id: String::new(),
        side: RelaySessionSide::Host,
        started_at_ms: 0,
        at_ms: n,
        ended: false,
        last_path: RelayPathKind::Pipe,
        paths: Default::default(),
        upgrade_offers: 0,
        upgrade_attempts: 0,
        upgrade_successes: 0,
        upgrade_failures: 0,
        fallbacks: 0,
    };
    rec.push(delta(2));
    rec.requeue(vec![delta(1)]);
    let order: Vec<u64> = rec.take_pending().iter().map(|d| d.at_ms).collect();
    assert_eq!(order, [1, 2]);
    rec.requeue((0..MAX_QUEUED as u64 + 5).map(delta).collect());
    let kept = rec.take_pending();
    assert_eq!(kept.len(), MAX_QUEUED);
    assert_eq!(kept[0].at_ms, 5, "the oldest go first");
}

/// The writer task ends once nothing is tracked or queued, and the next
/// session starts it again.
#[test]
fn the_writer_stops_when_idle_and_starts_again() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("claudette.db");
    rt.block_on(async {
        let rec = PathStatsRecorder::for_database(&db_path);
        assert!(!rec.writer_running(), "nothing to do yet");
        for round in 1..=2u64 {
            let m = PathMeter::new(RelaySessionSide::Host);
            m.record_to(&rec);
            assert!(
                rec.writer_running(),
                "round {round}: a tracked session starts it"
            );
            m.enter(RelayPathKind::Pipe);
            m.close();
            let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
            while rec.writer_running() || read_stats(&db_path).unwrap().sessions < round {
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "round {round}: written, then the writer stopped"
                );
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        }
    });
}
