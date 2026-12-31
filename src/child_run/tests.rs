use super::*;
use crate::db::test_support::setup_db_with_workspace;
use serde_json::json;

struct Fixture {
    db: Database,
    registry: ChildAuthRegistry,
    log_dir: tempfile::TempDir,
    session_a: String,
    session_b: String,
}

impl Fixture {
    fn new() -> Self {
        let db = setup_db_with_workspace();
        let session_a = db.default_session_id_for_workspace("w1").unwrap().unwrap();
        let session_b = db.create_chat_session("w1").unwrap().id;
        Self {
            db,
            registry: ChildAuthRegistry::new(),
            log_dir: tempfile::tempdir().unwrap(),
            session_a,
            session_b,
        }
    }

    fn host(&self) -> ChildRunHost<'_> {
        ChildRunHost {
            db: &self.db,
            registry: &self.registry,
            log_dir: self.log_dir.path(),
        }
    }

    fn auth(&self, session: &str) -> String {
        self.registry.identity_for(session).child_auth().to_string()
    }

    fn start_params(&self, session: &str) -> StartParams {
        StartParams {
            child_auth: self.auth(session),
            name: Some("review".into()),
            command: "claude -p 'review the diff'".into(),
            harness: Some("claude".into()),
            pid: std::process::id(),
        }
    }

    fn start(&self, session: &str) -> ChildRun {
        self.host().start(&self.start_params(session)).unwrap().1
    }

    fn finish(&self, session: &str, id: &str, status: &str) -> Result<Option<ChildRun>, String> {
        self.host().finish(&FinishParams {
            child_auth: self.auth(session),
            id: id.into(),
            status: status.into(),
            exit_code: Some(0),
        })
    }
}

#[test]
fn child_run_start_attributes_to_the_credential_session_and_assigns_the_log_path() {
    let f = Fixture::new();
    // A client-chosen path or session is not part of the contract and is
    // ignored if sent.
    let raw = json!({
        "child_auth": f.auth(&f.session_a),
        "command": "codex exec review",
        "pid": 4242,
        "log_path": "/etc/passwd",
        "session_id": f.session_b,
    });
    let params: StartParams = parse_params(&raw).unwrap();
    let (result, row) = f.host().start(&params).unwrap();
    assert_eq!(row.session_id, f.session_a);
    assert_eq!(row.id, result.id);
    assert_eq!(row.status, ChildRunStatus::Running);
    assert_eq!(row.pid, 4242);
    assert_eq!(row.name, None);
    let expected = f.log_dir.path().join(format!("{}.log", result.id));
    assert_eq!(result.log_path, expected.to_string_lossy());
    assert_eq!(row.log_path, result.log_path);
    assert!(f.log_dir.path().is_dir());
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(f.log_dir.path())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o700);
    }
    assert_eq!(f.db.list_child_runs(&f.session_b).unwrap(), vec![]);
}

#[test]
fn child_run_rejects_unknown_credentials_on_every_method() {
    let f = Fixture::new();
    let run = f.start(&f.session_a);
    let foreign = ChildAuthRegistry::new().identity_for(&f.session_a);
    for auth in ["", "not-a-credential", foreign.child_auth()] {
        let mut start = f.start_params(&f.session_a);
        start.child_auth = auth.into();
        assert_eq!(f.host().start(&start).unwrap_err(), ERR_CREDENTIAL);
        let update = UpdateParams {
            child_auth: auth.into(),
            id: run.id.clone(),
            summary: "x".into(),
        };
        assert_eq!(f.host().update(&update).unwrap_err(), ERR_CREDENTIAL);
        let finish = FinishParams {
            child_auth: auth.into(),
            id: run.id.clone(),
            status: "completed".into(),
            exit_code: None,
        };
        assert_eq!(f.host().finish(&finish).unwrap_err(), ERR_CREDENTIAL);
        let poll = PollParams {
            child_auth: auth.into(),
            id: run.id.clone(),
        };
        assert_eq!(f.host().poll(&poll).unwrap_err(), ERR_CREDENTIAL);
    }
    assert_eq!(f.db.list_child_runs(&f.session_a).unwrap(), vec![run]);
}

#[test]
fn child_run_rejects_writes_to_another_sessions_run() {
    let f = Fixture::new();
    let run = f.start(&f.session_a);
    let auth_b = f.auth(&f.session_b);
    let update = UpdateParams {
        child_auth: auth_b.clone(),
        id: run.id.clone(),
        summary: "hijacked".into(),
    };
    assert_eq!(f.host().update(&update).unwrap_err(), ERR_UNKNOWN_RUN);
    assert_eq!(
        f.finish(&f.session_b, &run.id, "failed").unwrap_err(),
        ERR_UNKNOWN_RUN
    );
    let poll = PollParams {
        child_auth: auth_b,
        id: run.id.clone(),
    };
    assert_eq!(f.host().poll(&poll).unwrap_err(), ERR_UNKNOWN_RUN);
    // Same error as an id that does not exist at all.
    assert_eq!(
        f.finish(&f.session_a, "missing", "failed").unwrap_err(),
        ERR_UNKNOWN_RUN
    );
    assert_eq!(f.db.list_child_runs(&f.session_a).unwrap(), vec![run]);
}

#[test]
fn child_run_status_moves_only_from_running_to_a_launcher_final_state() {
    let f = Fixture::new();
    let run = f.start(&f.session_a);
    for bad in ["running", "lost", "disconnected", ""] {
        assert!(f.finish(&f.session_a, &run.id, bad).is_err(), "{bad}");
    }
    let done = f.finish(&f.session_a, &run.id, "failed").unwrap().unwrap();
    assert_eq!(done.status, ChildRunStatus::Failed);
    assert_eq!(done.exit_code, Some(0));
    assert!(done.finished_at.is_some());

    // Finishing again is an idempotent success that changes nothing.
    assert_eq!(f.finish(&f.session_a, &run.id, "completed").unwrap(), None);
    let update = UpdateParams {
        child_auth: f.auth(&f.session_a),
        id: run.id.clone(),
        summary: "late".into(),
    };
    assert_eq!(f.host().update(&update).unwrap(), None);
    assert_eq!(f.db.list_child_runs(&f.session_a).unwrap(), vec![done]);
}

#[test]
fn child_run_update_sets_summary_on_an_open_run() {
    let f = Fixture::new();
    let run = f.start(&f.session_a);
    let update = UpdateParams {
        child_auth: f.auth(&f.session_a),
        id: run.id.clone(),
        summary: "3 of 7 reviewers done".into(),
    };
    let row = f.host().update(&update).unwrap().unwrap();
    assert_eq!(row.summary.as_deref(), Some("3 of 7 reviewers done"));
    assert_eq!(row.status, ChildRunStatus::Running);
}

#[test]
fn child_run_enforces_length_limits_in_characters() {
    let f = Fixture::new();
    let host = f.host();
    let ok = |edit: &dyn Fn(&mut StartParams)| {
        let mut p = f.start_params(&f.session_a);
        edit(&mut p);
        host.start(&p)
    };
    // Multi-byte characters count once.
    assert!(ok(&|p| p.name = Some("é".repeat(MAX_NAME_CHARS))).is_ok());
    assert!(ok(&|p| p.name = Some("é".repeat(MAX_NAME_CHARS + 1))).is_err());
    assert!(ok(&|p| p.command = "x".repeat(MAX_COMMAND_CHARS)).is_ok());
    assert!(ok(&|p| p.command = "x".repeat(MAX_COMMAND_CHARS + 1)).is_err());
    assert!(ok(&|p| p.harness = Some("h".repeat(MAX_HARNESS_CHARS))).is_ok());
    assert!(ok(&|p| p.harness = Some("h".repeat(MAX_HARNESS_CHARS + 1))).is_err());
    assert!(ok(&|p| p.command = "   ".into()).is_err());
    assert!(ok(&|p| p.pid = 0).is_err());
    assert!(ok(&|p| p.pid = i32::MAX as u32 + 1).is_err());

    let run = f.start(&f.session_a);
    let summary = |s: String| UpdateParams {
        child_auth: f.auth(&f.session_a),
        id: run.id.clone(),
        summary: s,
    };
    assert!(host.update(&summary("s".repeat(MAX_SUMMARY_CHARS))).is_ok());
    assert!(
        host.update(&summary("s".repeat(MAX_SUMMARY_CHARS + 1)))
            .is_err()
    );
}

#[test]
fn child_run_caps_open_runs_per_session() {
    let f = Fixture::new();
    for _ in 0..MAX_RUNNING_PER_SESSION {
        f.start(&f.session_a);
    }
    assert!(f.host().start(&f.start_params(&f.session_a)).is_err());
    // Another chat has its own budget, and finishing frees a slot.
    f.start(&f.session_b);
    let first = f.db.list_child_runs(&f.session_a).unwrap()[0].id.clone();
    f.finish(&f.session_a, &first, "completed").unwrap();
    f.start(&f.session_a);
}

#[test]
fn child_run_stop_request_is_seen_by_poll_only_while_running() {
    let f = Fixture::new();
    let run = f.start(&f.session_a);
    let poll = PollParams {
        child_auth: f.auth(&f.session_a),
        id: run.id.clone(),
    };
    assert!(!f.host().poll(&poll).unwrap().stop_requested);
    let ChildRunWrite::Changed(row) = f.db.request_child_run_stop(&run.id).unwrap() else {
        panic!("first stop request must change the row");
    };
    assert!(row.stop_requested);
    assert!(f.host().poll(&poll).unwrap().stop_requested);
    assert!(matches!(
        f.db.request_child_run_stop(&run.id).unwrap(),
        ChildRunWrite::Unchanged(_)
    ));
    assert_eq!(
        f.db.request_child_run_stop("missing").unwrap(),
        ChildRunWrite::NotFound
    );

    let other = f.start(&f.session_a);
    f.finish(&f.session_a, &other.id, "completed").unwrap();
    assert!(matches!(
        f.db.request_child_run_stop(&other.id).unwrap(),
        ChildRunWrite::Unchanged(ChildRun {
            stop_requested: false,
            ..
        })
    ));
}

#[test]
fn child_run_reconcile_marks_abandoned_runs_lost() {
    let f = Fixture::new();
    let alive = f.start(&f.session_a);
    let dead = f.start(&f.session_a);
    let previous_app = f.start(&f.session_b);
    let finished = f.start(&f.session_b);
    f.finish(&f.session_b, &finished.id, "completed").unwrap();
    f.db.conn()
        .execute(
            "UPDATE child_runs SET observer_id='earlier-app-run' WHERE id=?1",
            [&previous_app.id],
        )
        .unwrap();
    let dead_pid = 999_999;
    f.db.conn()
        .execute(
            "UPDATE child_runs SET pid=?2 WHERE id=?1",
            rusqlite::params![dead.id, dead_pid],
        )
        .unwrap();
    // The earlier app run's row is lost even though its pid is alive: its
    // credential died with that app run, so nothing can ever finish it.
    let is_alive = |pid: u32| pid != dead_pid;

    // Listing one chat reconciles only that chat.
    let changed = reconcile_lost(
        &f.db,
        f.registry.instance_id(),
        Some(&f.session_a),
        is_alive,
    )
    .unwrap();
    assert_eq!(
        changed.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
        vec![dead.id.as_str()]
    );
    assert_eq!(changed[0].status, ChildRunStatus::Lost);
    assert!(changed[0].finished_at.is_some());

    // The startup sweep covers every chat.
    let changed = reconcile_lost(&f.db, f.registry.instance_id(), None, is_alive).unwrap();
    assert_eq!(
        changed.iter().map(|r| r.id.as_str()).collect::<Vec<_>>(),
        vec![previous_app.id.as_str()]
    );
    assert!(
        reconcile_lost(&f.db, f.registry.instance_id(), None, is_alive)
            .unwrap()
            .is_empty()
    );

    let status = |id: &str, session: &str| {
        f.db.get_child_run_in_session(session, id)
            .unwrap()
            .unwrap()
            .status
    };
    assert_eq!(status(&alive.id, &f.session_a), ChildRunStatus::Running);
    assert_eq!(
        status(&finished.id, &f.session_b),
        ChildRunStatus::Completed
    );
    // `lost` was an inference: the launcher's own late finish wins
    // (`child_run_late_finish_corrects_a_lost_run`).
    assert!(
        f.finish(&f.session_a, &dead.id, "completed")
            .unwrap()
            .is_some()
    );
    assert_eq!(status(&dead.id, &f.session_a), ChildRunStatus::Completed);
}

#[test]
fn child_run_late_finish_corrects_a_lost_run() {
    let f = Fixture::new();
    for final_status in [
        ChildRunStatus::Completed,
        ChildRunStatus::Failed,
        ChildRunStatus::Stopped,
    ] {
        let run = f.start(&f.session_a);
        let lost = f.db.mark_child_run_lost(&run.id).unwrap().unwrap();
        assert_eq!(lost.status, ChildRunStatus::Lost);

        // Another chat's credential still can't see it.
        let foreign = f.host().finish(&FinishParams {
            child_auth: f.auth(&f.session_b),
            id: run.id.clone(),
            status: final_status.as_str().into(),
            exit_code: Some(3),
        });
        assert_eq!(foreign, Err(ERR_UNKNOWN_RUN.to_string()));

        let done = f
            .host()
            .finish(&FinishParams {
                child_auth: f.auth(&f.session_a),
                id: run.id.clone(),
                status: final_status.as_str().into(),
                exit_code: Some(3),
            })
            .unwrap()
            .expect("a lost run takes the launcher's status, and is emitted");
        assert_eq!(done.status, final_status);
        assert_eq!(done.exit_code, Some(3));
        assert!(done.finished_at.is_some());
        assert!(done.updated_at >= lost.updated_at);

        // Once the launcher has reported, the row is final for good: no
        // second finish, no lost marking, no reopening.
        assert_eq!(f.finish(&f.session_a, &run.id, "failed").unwrap(), None);
        assert_eq!(f.db.mark_child_run_lost(&run.id).unwrap(), None);
        assert_eq!(
            f.db.get_child_run_in_session(&f.session_a, &run.id)
                .unwrap()
                .unwrap(),
            done
        );
    }
    // `lost` itself is still not a status a launcher may send.
    let run = f.start(&f.session_a);
    assert!(f.finish(&f.session_a, &run.id, "lost").is_err());

    // A run lost because an earlier app run ended stays lost: its launcher's
    // credential died with that app run, so a report now can't be its own.
    let earlier = f.start(&f.session_a);
    f.db.conn()
        .execute(
            "UPDATE child_runs SET observer_id='earlier-app-run' WHERE id=?1",
            [&earlier.id],
        )
        .unwrap();
    f.db.mark_child_run_lost(&earlier.id).unwrap().unwrap();
    assert_eq!(
        f.finish(&f.session_a, &earlier.id, "completed").unwrap(),
        None
    );
    assert_eq!(
        f.db.get_child_run_in_session(&f.session_a, &earlier.id)
            .unwrap()
            .unwrap()
            .status,
        ChildRunStatus::Lost
    );
}

#[test]
fn child_run_param_errors_never_echo_values() {
    let secret = "s3cr3t-credential-value";
    let err = parse_params::<StartParams>(&json!({
        "child_auth": secret, "command": "x", "pid": secret,
    }))
    .unwrap_err();
    assert!(!err.contains(secret), "{err}");
    let err = parse_params::<PollParams>(&json!({ "id": "x" })).unwrap_err();
    assert!(err.contains("child_auth"), "{err}");
}

#[test]
fn child_run_never_stores_or_returns_its_own_credential() {
    let f = Fixture::new();
    let auth = f.auth(&f.session_a);
    let mut params = f.start_params(&f.session_a);
    params.command = format!("env CLAUDETTE_CHILD_AUTH={auth} claude -p 'use {auth}'");
    params.name = Some(format!("run {auth}"));
    params.harness = Some(auth.clone());
    let (_, started) = f.host().start(&params).unwrap();
    let update = UpdateParams {
        child_auth: auth.clone(),
        id: started.id.clone(),
        summary: format!("token is {auth}"),
    };
    // `started` and `updated` are the payloads emitted as child-run-updated.
    let updated = f.host().update(&update).unwrap().unwrap();
    let stored = f.db.list_child_runs(&f.session_a).unwrap();
    for json in [
        serde_json::to_string(&started).unwrap(),
        serde_json::to_string(&updated).unwrap(),
        serde_json::to_string(&stored).unwrap(),
    ] {
        assert!(!json.contains(&auth), "{json}");
    }
    assert_eq!(
        updated.command,
        "env CLAUDETTE_CHILD_AUTH=<redacted> claude -p 'use <redacted>'"
    );
    assert_eq!(updated.name.as_deref(), Some("run <redacted>"));
    assert_eq!(updated.summary.as_deref(), Some("token is <redacted>"));
    // A 64-char credential no longer counts against the limit once redacted.
    let mut long = f.start_params(&f.session_a);
    long.command = format!("{}{auth}", "x".repeat(MAX_COMMAND_CHARS - REDACTED.len()));
    assert!(f.host().start(&long).is_ok());
}

#[test]
fn child_run_param_debug_redacts_the_credential() {
    let f = Fixture::new();
    let auth = f.auth(&f.session_a);
    let start = f.start_params(&f.session_a);
    let update = UpdateParams {
        child_auth: auth.clone(),
        id: "r".into(),
        summary: "s".into(),
    };
    let finish = FinishParams {
        child_auth: auth.clone(),
        id: "r".into(),
        status: "completed".into(),
        exit_code: None,
    };
    let poll = PollParams {
        child_auth: auth.clone(),
        id: "r".into(),
    };
    for debug in [
        format!("{start:?}"),
        format!("{update:?}"),
        format!("{finish:?}"),
        format!("{poll:?}"),
    ] {
        assert!(!debug.contains(&auth), "{debug}");
        assert!(debug.contains(REDACTED), "{debug}");
    }
}

/// A launcher of an earlier app instance still works while its process does. A
/// later process with its pid must not keep the workspace for ever.
#[test]
fn a_run_of_an_earlier_app_counts_only_while_its_own_process_lives() {
    let f = Fixture::new();
    let run = f.start(&f.session_a);
    let registered = chrono::DateTime::parse_from_rfc3339(&run.started_at)
        .unwrap()
        .timestamp_millis() as u64;
    let works = |instance: &str, workspace: &str, alive: bool, started: Option<u64>| {
        works_in_workspace(&f.db, instance, workspace, |_| alive, |_| started).unwrap()
    };
    let own = f.registry.instance_id();
    let before = Some(registered - 1_000);
    let reused = Some(registered + 60_000);
    // This app started it, so its credentials are enough.
    assert!(works(own, "w1", true, None));
    assert!(!works(own, "w1", false, before));
    for lost in [false, true] {
        if lost {
            f.db.mark_child_run_lost(&run.id).unwrap().unwrap();
        }
        assert!(works("later", "w1", true, before));
        assert!(!works("later", "another", true, before));
        assert!(!works("later", "w1", false, before));
        assert!(!works("later", "w1", true, reused));
        assert!(!works("later", "w1", true, None));
    }
    f.finish(&f.session_a, &run.id, "completed").unwrap();
    assert!(!works("later", "w1", true, before));
}
