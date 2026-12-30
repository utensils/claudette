//! Runs in a real database file.

use std::path::PathBuf;
use std::sync::Barrier;
use std::time::Duration;

use super::replay::eventful;
use super::*;
use crate::db::Database;
use crate::db::test_support::{make_repo, make_workspace};
use crate::model::workflow::{WorkflowAgentStatus as A, WorkflowRunStatus as R};
use crate::workflow::store::*;

const BOTS: [&str; 5] = ["planner", "implementer", "reviewer", "one", "two"];

fn bots() -> Bots {
    let bot = |name: &&str| (name.to_string(), json!({ "handle": name, "v": 1 }));
    BOTS.iter().map(bot).collect()
}

/// A database file with one workspace, `w1`, and its chat.
struct Disk {
    path: PathBuf,
    chat: String,
    _dir: tempfile::TempDir,
}

impl Disk {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.db");
        let db = Database::open(&path).unwrap();
        db.insert_repository(&make_repo("r1", "/tmp/repo1", "repo1"))
            .unwrap();
        db.insert_workspace(&make_workspace("w1", "r1", "ws"))
            .unwrap();
        let chat = db.default_session_id_for_workspace("w1").unwrap().unwrap();
        Self {
            path,
            chat,
            _dir: dir,
        }
    }

    fn open(&self) -> Database {
        Database::open(&self.path).unwrap()
    }

    fn create(&self, definition: Value) -> String {
        let workflow = Workflow::from_value(definition).unwrap();
        create_run(&self.open(), &self.new_run(&workflow, &bots())).unwrap()
    }

    fn new_run<'a>(&'a self, workflow: &'a Workflow, bots: &'a Bots) -> NewRun<'a> {
        NewRun {
            workspace_id: "w1",
            chat_session_id: &self.chat,
            chat_message_id: Some("m1"),
            message: Some("please review"),
            quote: Some("this part"),
            workflow,
            bots,
            commit: Some("c0"),
        }
    }

    /// A run given `sim`'s events.
    fn replay(&self, sim: &Sim) -> String {
        let run = self.create(serde_json::to_value(sim.workflow.definition()).unwrap());
        let db = self.open();
        for event in &sim.events {
            changed(&db, &run, event);
        }
        run
    }

    fn second_chat(&self, id: &str) {
        self.open()
            .conn()
            .execute(
                "INSERT INTO chat_sessions (id, workspace_id, name, name_edited, turn_count,
                     sort_order, status) VALUES (?1, 'w1', 'Bot', 0, 0, 1, 'active')",
                [id],
            )
            .unwrap();
    }
}

#[track_caller]
fn changed(db: &Database, run: &str, event: &Event) -> Change {
    match apply_event(db, run, event, None).unwrap() {
        Applied::Changed(change) => *change,
        Applied::Ignored(why) => panic!("{event:?} was ignored: {why}"),
    }
}

fn two_reviewers() -> Value {
    one_step(json!({ "use": ["one", "two"], "report": "findings",
        "on": { "clean": "done", "blocking": "done" } }))
}

/// Everything stored about workflows, as text.
fn dump(db: &Database) -> Vec<String> {
    let tables = [
        ("workflow_runs", "id"),
        ("workflow_run_agents", "action_id"),
        ("workflow_events", "seq"),
        ("workflow_actions", "seq"),
    ];
    let mut out = Vec::new();
    for (table, order) in tables {
        let mut stmt = db
            .conn()
            .prepare(&format!("SELECT * FROM {table} ORDER BY {order}"))
            .unwrap();
        let columns = stmt.column_count();
        let mut rows = stmt.query([]).unwrap();
        while let Some(row) = rows.next().unwrap() {
            let cells: Vec<String> = (0..columns)
                .map(|i| format!("{:?}", row.get_ref(i).unwrap()))
                .collect();
            out.push(format!("{table}: {}", cells.join("|")));
        }
    }
    out
}

fn count(db: &Database, sql: &str) -> i64 {
    db.conn().query_row(sql, [], |r| r.get(0)).unwrap()
}

/// `(status, end_reason)`, and that a run that is over left nothing open.
#[track_caller]
fn ending(db: &Database, run: &str) -> (R, Option<String>) {
    let row = db.get_workflow_run(run).unwrap().unwrap();
    assert!(row.ended_at.is_some(), "still active: {row:?}");
    assert_eq!(row.waiting_for, None);
    assert_eq!(db.active_workflow_run_ids().unwrap(), [""; 0]);
    let agents = db.list_workflow_run_agents(run).unwrap();
    assert!(agents.iter().all(|a| a.finished_at.is_some()));
    let open = pending_actions(db, run).unwrap();
    assert!(open.iter().all(is_cancel), "{open:?}");
    let claimed = "SELECT COUNT(*) FROM workflow_actions WHERE status = 'claimed'";
    assert_eq!(count(db, claimed), 0);
    (row.status, row.end_reason)
}

fn set(db: &Database, run: &str, column: &str, value: impl rusqlite::ToSql) {
    let sql = format!("UPDATE workflow_runs SET {column} = ?2 WHERE id = ?1");
    let changed = db.conn().execute(&sql, rusqlite::params![run, value]);
    assert_eq!(changed.unwrap(), 1);
}

// ----- saving and loading -----

/// A run saved by the version before titles, down to the bytes.
#[test]
fn a_run_saved_before_titles_loads_and_goes_on() {
    let old = include_str!("before_titles.json").trim_end();
    let disk = Disk::new();
    let run = disk.create(serde_json::from_str(old).unwrap());
    let db = disk.open();
    set(&db, &run, "definition_json", old);
    let loaded = load(&db, &run).unwrap();
    assert_eq!(serde_json::to_string(&loaded.workflow).unwrap(), old);
    assert_eq!(changed(&db, &run, &Event::Start).actions.len(), 1);
}

/// Close the database after every event; each step must match the run that
/// was never saved.
fn matches_unsaved(sim: &Sim) {
    let disk = Disk::new();
    let run = disk.create(serde_json::to_value(sim.workflow.definition()).unwrap());
    let mut state = RunState::new(commit("c0"));
    let mut actions = Vec::new();
    for (i, event) in sim.events.iter().enumerate() {
        let expected = apply(&sim.workflow, &state, event);
        assert_eq!(load(&disk.open(), &run).unwrap().state, state);
        let change = changed(&disk.open(), &run, event);
        assert_eq!(change.seq, i as i64 + 1);
        assert_eq!(change.state, expected.state, "after {event:?}");
        assert_eq!(change.actions, expected.actions, "after {event:?}");
        state = expected.state;
        actions.extend(expected.actions);

        let db = disk.open();
        assert_eq!(load(&db, &run).unwrap().state, state);
        assert_open_actions_match(&db, &run, &state);
    }
    assert_eq!(state, sim.state);
    assert_eq!(actions, sim.actions);
    assert_eq!(events(&disk.open(), &run).unwrap(), sim.events);
}

/// What the tables call open is what the state waits for.
fn assert_open_actions_match(db: &Database, run: &str, state: &RunState) {
    use crate::workflow::state::{Position as P, WorkStatus};
    let waits: BTreeSet<String> = match &state.position {
        P::Choosing { action, .. } | P::Gate { action, .. } | P::AskOwner { action, .. } => {
            [action.clone()].into()
        }
        P::Working { work, .. } => work
            .iter()
            .filter(|w| w.status == WorkStatus::Running)
            .map(|w| w.action.clone())
            .collect(),
        _ => BTreeSet::new(),
    };
    let open = pending_actions(db, run).unwrap();
    let open: BTreeSet<String> = open
        .iter()
        .filter(|a| !is_cancel(a))
        .map(|a| a.id.clone())
        .collect();
    assert_eq!(open, waits);
    let agents = db.list_workflow_run_agents(run).unwrap();
    for agent in agents {
        assert_eq!(
            agent.finished_at.is_none(),
            waits.contains(&agent.action_id)
        );
    }
}

#[test]
fn a_saved_run_equals_one_that_was_never_saved() {
    let sim = eventful();
    let has = |f: &dyn Fn(&Event) -> bool| sim.events.iter().any(f);
    assert!(has(&|e| matches!(e, Event::Failed { .. })));
    assert!(has(&|e| matches!(e, Event::CommitChanged { .. })));
    assert!(has(
        &|e| matches!(e, Event::Answered { answer, .. } if answer == "approve")
    ));
    matches_unsaved(&sim);
}

#[test]
fn a_saved_approval_that_ended_stays_ended() {
    let mut sim = Sim::at_approval();
    sim.answer("approve");
    sim.expect("open_pr");
    assert!(sim.state.current_approval().is_some());
    sim.fail();
    sim.send(moved("c2"));
    // Back on the approved commit, which must not revive the approval.
    sim.send(moved("c1"));
    assert_eq!(sim.state.commit, commit("c1"));
    assert!(sim.state.decision.as_ref().unwrap().stale);
    assert!(sim.state.current_approval().is_none());
    assert_ne!(sim.state.step(), Some("open_pr"));
    matches_unsaved(&sim);

    let disk = Disk::new();
    let run = disk.replay(&sim);
    let loaded = load(&disk.open(), &run).unwrap().state;
    assert!(loaded.decision.as_ref().unwrap().stale);
    assert!(loaded.current_approval().is_none());
}

#[test]
fn a_saved_run_keeps_why_it_needs_a_person() {
    let sim = Sim::at_round_limit();
    assert!(sim.state.problem.is_some());
    matches_unsaved(&sim);
}

#[test]
fn creating_a_run_saves_what_started_it() {
    let disk = Disk::new();
    let run = disk.create(plan_to_pr());
    let db = disk.open();
    let row = db.get_workflow_run(&run).unwrap().unwrap();
    assert_eq!(row.status, R::Pending);
    assert_eq!(row.workspace_id, "w1");
    assert_eq!(row.origin_session_id.as_ref(), Some(&disk.chat));
    assert_eq!(row.origin_message_id.as_deref(), Some("m1"));
    assert_eq!(row.message.as_deref(), Some("please review"));
    assert_eq!(row.quote.as_deref(), Some("this part"));
    assert_eq!(row.ended_at, None);
    assert_eq!(db.list_workflow_runs("w1").unwrap(), [row]);
    assert_eq!(db.active_workflow_run_ids().unwrap(), [run.as_str()]);
    assert_eq!(pending_actions(&db, &run).unwrap(), []);

    assert!(
        db.set_workflow_run_waiting(&run, Some("workspace"))
            .unwrap()
    );
    let waiting = db.get_workflow_run(&run).unwrap().unwrap().waiting_for;
    assert_eq!(waiting.as_deref(), Some("workspace"));
    changed(&db, &run, &Event::Stop);
    assert_eq!(ending(&db, &run), (R::Stopped, None));
    assert!(
        !db.set_workflow_run_waiting(&run, Some("workspace"))
            .unwrap()
    );
}

/// What a run waited for goes with the agent that waited, also when the run is
/// not over: later steps must not look as if they waited.
#[test]
fn a_run_that_goes_on_no_longer_waits() {
    let disk = Disk::new();
    let run = disk.create(plan_to_pr());
    let db = disk.open();
    let mut agent = changed(&db, &run, &Event::Start).actions[0].id.clone();
    let mut waited = 0;
    loop {
        assert!(db.set_workflow_run_waiting(&run, Some("chat:s0")).unwrap());
        let next = changed(&db, &run, &failed(&agent));
        waited += 1;
        let row = db.get_workflow_run(&run).unwrap().unwrap();
        assert_eq!(row.ended_at, None);
        assert_eq!(row.waiting_for, None);
        match &next.actions[0].kind {
            ActionKind::RunAgent { .. } => agent = next.actions[0].id.clone(),
            _ => break,
        }
    }
    assert_eq!(row_status(&db, &run), R::NeedsOwner);
    assert!(waited > 1, "a retry and the question");
}

fn row_status(db: &Database, run: &str) -> R {
    db.get_workflow_run(run).unwrap().unwrap().status
}

#[test]
fn agents_keep_every_try_with_its_report() {
    let disk = Disk::new();
    let db = disk.open();
    let run = disk.create(two_reviewers());
    let ids: Vec<String> = changed(&db, &run, &Event::Start)
        .actions
        .iter()
        .map(|a| a.id.clone())
        .collect();
    let retry = changed(&db, &run, &failed(&ids[0])).actions[0].id.clone();
    let report = json!({ "findings": [] });
    apply_event(&db, &run, &finished(&ids[1], "clean", "c0"), Some(&report)).unwrap();
    // The commit moves, so the step runs a second round.
    changed(&db, &run, &moved("c1"));

    let agents = db.list_workflow_run_agents(&run).unwrap();
    let rows: Vec<_> = agents
        .iter()
        .map(|a| (a.bot.as_str(), a.round, a.attempt, a.status))
        .collect();
    assert_eq!(
        rows,
        [
            ("one", 1, 1, A::Failed),
            ("two", 1, 1, A::Finished),
            ("one", 1, 2, A::Cancelled),
            ("one", 2, 1, A::Pending),
            ("two", 2, 1, A::Pending),
        ]
    );
    assert_eq!(agents[0].error.as_deref(), Some("timed out"));
    assert_eq!(agents[1].report, Some(report));
    assert_eq!(agents[1].outcome.as_deref(), Some("clean"));
    assert_eq!(agents[1].result_commit, commit("c0"));
    assert_eq!(agents[2].action_id, retry);
    assert_eq!(agents[3].commit, commit("c1"));
}

#[test]
fn a_choice_of_agents_is_saved_with_its_plugin() {
    let disk = Disk::new();
    let db = disk.open();
    let sim = Sim::at_review();
    let run = disk.replay(&sim);
    let id = sim.open().id;
    let by = json!({ "plugin": "review-router", "version": "1.2.0", "reason": "docs" });
    apply_event(&db, &run, &chosen(&id, &["one"]), Some(&by)).unwrap();
    let stored: String = db
        .conn()
        .query_row(
            "SELECT result_json FROM workflow_actions WHERE action_id = ?1",
            [&id],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(serde_json::from_str::<Value>(&stored).unwrap(), by);
}

// ----- all or nothing -----

#[test]
fn a_failed_write_keeps_nothing() {
    // One event that writes to every table: the commit moves under an agent.
    let writes = [
        "INSERT ON workflow_events",
        "INSERT ON workflow_actions",
        "UPDATE ON workflow_actions",
        "INSERT ON workflow_run_agents",
        "UPDATE ON workflow_run_agents",
        "UPDATE ON workflow_runs",
    ];
    for write in writes {
        let disk = Disk::new();
        let run = disk.create(two_reviewers());
        let db = disk.open();
        changed(&db, &run, &Event::Start);
        let before = dump(&db);
        db.execute_batch(&format!(
            "CREATE TEMP TRIGGER broken BEFORE {write}
             BEGIN SELECT RAISE(ABORT, 'disk full'); END;"
        ))
        .unwrap();
        let error = apply_event(&db, &run, &moved("c1"), None).unwrap_err();
        assert!(matches!(error, StoreError::Database(_)), "{error}");
        assert!(!error.ends_run());
        assert_eq!(dump(&disk.open()), before, "{write}");

        // Nothing was lost: the same event works once the disk does.
        db.execute_batch("DROP TRIGGER broken").unwrap();
        assert_eq!(changed(&db, &run, &moved("c1")).seq, 2);
    }
}

#[test]
fn an_ignored_event_leaves_no_trace() {
    let disk = Disk::new();
    let run = disk.create(two_reviewers());
    let db = disk.open();
    let ids: Vec<String> = changed(&db, &run, &Event::Start)
        .actions
        .iter()
        .map(|a| a.id.clone())
        .collect();
    let retry = changed(&db, &run, &failed(&ids[0])).actions[0].id.clone();
    changed(&db, &run, &finished(&ids[1], "clean", "c0"));
    let before = dump(&db);
    let id = |a: &str| a.to_string();
    let cases = [
        (Event::Start, Ignored::AlreadyStarted),
        (Event::Unknown, Ignored::UnknownEvent),
        (moved("c0"), Ignored::SameCommit),
        (
            failed(&ids[0]),
            Ignored::Late {
                action: id(&ids[0]),
            },
        ),
        (
            finished(&ids[1], "blocking", "c0"),
            Ignored::Duplicate {
                action: id(&ids[1]),
            },
        ),
        (failed("9/x"), Ignored::UnknownAction { action: id("9/x") }),
        (
            answered(&retry, "approve"),
            Ignored::WrongEvent {
                action: retry.clone(),
            },
        ),
    ];
    for (event, why) in cases {
        let applied = apply_event(&db, &run, &event, Some(&json!("late"))).unwrap();
        assert_eq!(applied, Applied::Ignored(why));
        assert_eq!(dump(&db), before, "{event:?}");
    }
    changed(&db, &run, &finished(&retry, "clean", "c0"));
    assert_eq!(ending(&db, &run), (R::Done, None));
    let over = apply_event(&db, &run, &Event::Stop, None).unwrap();
    assert_eq!(over, Applied::Ignored(Ignored::RunOver));
}

// ----- several connections -----

/// Both reviewers answer at once, each through its own connection.
fn finish_both(disk: &Disk, during: impl FnOnce(&Barrier)) {
    let run = disk.create(two_reviewers());
    let ids: Vec<String> = changed(&disk.open(), &run, &Event::Start)
        .actions
        .iter()
        .map(|a| a.id.clone())
        .collect();
    let dbs = [disk.open(), disk.open()];
    let go = Barrier::new(3);
    let seqs = std::thread::scope(|s| {
        let threads: Vec<_> = dbs
            .into_iter()
            .zip(&ids)
            .map(|(db, id)| {
                let (go, run) = (&go, &run);
                s.spawn(move || {
                    go.wait();
                    changed(&db, run, &finished(id, "clean", "c0")).seq
                })
            })
            .collect();
        during(&go);
        let joined = threads.into_iter().map(|t| t.join().unwrap());
        joined.collect::<BTreeSet<_>>()
    });
    assert_eq!(seqs, BTreeSet::from([2, 3]));
    let db = disk.open();
    let state = load(&db, &run).unwrap().state;
    // Lost, either answer would leave the step waiting.
    assert_eq!(state.evidence["work"].agents.len(), 2);
    assert_eq!(ending(&db, &run), (R::Done, None));
    assert_eq!(events(&db, &run).unwrap().len(), 3);
}

#[test]
fn two_connections_at_once_lose_no_event() {
    let disk = Disk::new();
    for _ in 0..20 {
        finish_both(&disk, |go| {
            go.wait();
        });
    }
}

/// The same with both made to wait: had either read the run before it held
/// the lock, it would now write over the other's change or fail.
#[test]
fn events_waiting_for_the_lock_read_the_run_after_it() {
    let disk = Disk::new();
    let blocker = disk.open();
    finish_both(&disk, |go| {
        blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
        go.wait();
        std::thread::sleep(Duration::from_millis(300));
        blocker.execute_batch("COMMIT").unwrap();
    });
}

// ----- claims -----

#[test]
fn an_action_is_claimed_once() {
    let disk = Disk::new();
    for _ in 0..20 {
        let run = disk.create(two_reviewers());
        let id = changed(&disk.open(), &run, &Event::Start).actions[0]
            .id
            .clone();
        let go = Barrier::new(4);
        let won = std::thread::scope(|s| {
            let threads: Vec<_> = (0..4)
                .map(|_| {
                    let (go, run, id, db) = (&go, &run, &id, disk.open());
                    s.spawn(move || {
                        go.wait();
                        claim_action(&db, run, id, &ClaimOwner::new()).unwrap()
                    })
                })
                .collect();
            threads
                .into_iter()
                .filter_map(|t| t.join().unwrap())
                .count()
        });
        assert_eq!(won, 1);
    }
}

#[test]
fn closed_and_withdrawn_actions_cannot_be_claimed() {
    let disk = Disk::new();
    let run = disk.create(two_reviewers());
    let db = disk.open();
    let me = ClaimOwner::new();
    let first = changed(&db, &run, &Event::Start).actions;
    changed(&db, &run, &finished(&first[0].id, "clean", "c0"));
    changed(&db, &run, &moved("c1"));
    for action in &first {
        assert_eq!(claim_action(&db, &run, &action.id, &me).unwrap(), None);
    }
    assert_eq!(claim_action(&db, &run, "nope", &me).unwrap(), None);

    // Only the cancellation is closed by hand.
    let cancel = format!("cancel/{}", first[1].id);
    assert!(!finish_cancel(&db, &run, &cancel, &me).unwrap());
    assert!(claim_action(&db, &run, &cancel, &me).unwrap().is_some());
    assert!(!finish_cancel(&db, &run, &cancel, &ClaimOwner::new()).unwrap());
    assert!(finish_cancel(&db, &run, &cancel, &me).unwrap());
    assert!(!finish_cancel(&db, &run, &cancel, &me).unwrap());
    let again = pending_actions(&db, &run).unwrap().remove(0);
    assert!(claim_action(&db, &run, &again.id, &me).unwrap().is_some());
    assert!(!finish_cancel(&db, &run, &again.id, &me).unwrap());
}

/// An owner in a process that is not this one.
fn owner(pid: u32) -> ClaimOwner {
    ClaimOwner::for_test(pid)
}

#[test]
fn a_dead_owners_claim_passes_to_one_caller() {
    let disk = Disk::new();
    let run = disk.create(two_reviewers());
    let db = disk.open();
    disk.second_chat("bot-chat");
    let actions = changed(&db, &run, &Event::Start).actions;
    let (dead, live) = (owner(1), owner(2));
    claim_action(&db, &run, &actions[0].id, &dead).unwrap();
    claim_action(&db, &run, &actions[1].id, &live).unwrap();
    let alive = |owner: &ClaimOwner| owner.pid() != 1;

    let set = |id: &str, owner: &ClaimOwner| {
        set_agent_session(
            &db,
            &run,
            id,
            owner,
            "bot-chat",
            Some("2027-01-01T00:00:00Z"),
        )
        .unwrap()
    };
    assert!(set(&actions[0].id, &dead));
    assert!(!set(&actions[0].id, &live), "not its claim");

    let go = Barrier::new(2);
    let mut got = std::thread::scope(|s| {
        let threads: Vec<_> = [3, 4]
            .map(|pid| {
                let (go, db) = (&go, disk.open());
                s.spawn(move || {
                    go.wait();
                    recover_claims(&db, &owner(pid), alive).unwrap()
                })
            })
            .into_iter()
            .collect();
        let joined = threads.into_iter().flat_map(|t| t.join().unwrap());
        joined.collect::<Vec<_>>()
    });
    assert_eq!(got.len(), 1, "{got:?}");
    let got = got.remove(0);
    assert_eq!(
        (got.run_id, got.action_id),
        (run.clone(), actions[0].id.clone())
    );
    assert_eq!(got.action.unwrap(), actions[0]);

    // It is not up for grabs again, the dead owner has lost it, and the crash
    // left the session to find.
    let anyone = claim_action(&db, &run, &actions[0].id, &owner(5)).unwrap();
    assert_eq!(anyone, None);
    assert!(!set(&actions[0].id, &dead));
    let agent = db.list_workflow_run_agents(&run).unwrap().remove(0);
    assert_eq!(agent.status, A::Running);
    assert_eq!(agent.chat_session_id.as_deref(), Some("bot-chat"));
    assert_eq!(agent.deadline.as_deref(), Some("2027-01-01T00:00:00Z"));

    // The process id of a dead owner is this process's own now.
    assert_eq!(recover_claims(&db, &owner(2), alive).unwrap().len(), 1);
    assert_eq!(recover_claims(&db, &live, |_| true).unwrap().len(), 1);
    assert_eq!(recover_claims(&db, &live, |_| false).unwrap().len(), 1);
    assert_eq!(recover_claims(&db, &live, |_| false).unwrap().len(), 0);
}

/// Moved but not returned, a claim would be lost: its new owner is alive and
/// does not know of it.
#[test]
fn a_failed_recovery_moves_no_claim() {
    let disk = Disk::new();
    let run = disk.create(two_reviewers());
    let db = disk.open();
    let actions = changed(&db, &run, &Event::Start).actions;
    let dead = [owner(1), owner(2)];
    for (action, owner) in actions.iter().zip(&dead) {
        claim_action(&db, &run, &action.id, owner).unwrap().unwrap();
    }
    let before = dump(&db);
    let me = owner(3);
    // Owners are taken in order, so the first has moved when this one fails.
    db.execute_batch(&format!(
        "CREATE TEMP TRIGGER broken BEFORE UPDATE ON workflow_actions
         WHEN OLD.claimed_by = '{}'
         BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
        dead[1]
    ))
    .unwrap();
    let error = recover_claims(&db, &me, |_| false).unwrap_err();
    assert!(matches!(error, StoreError::Database(_)), "{error}");
    assert_eq!(dump(&disk.open()), before);

    db.execute_batch("DROP TRIGGER broken").unwrap();
    let got = recover_claims(&db, &me, |_| false).unwrap();
    let got: Vec<Action> = got.into_iter().map(|r| r.action.unwrap()).collect();
    assert_eq!(got, actions);
}

// ----- copies -----

#[test]
fn edits_do_not_reach_a_run_that_exists() {
    let disk = Disk::new();
    let db = disk.open();
    let (mut definition, mut now) = (plan_to_pr(), bots());
    let old = Workflow::from_value(definition.clone()).unwrap();
    let run = create_run(&db, &disk.new_run(&old, &now)).unwrap();

    // The owner edits both, and starts another run of the same workflow.
    definition["steps"]["plan"]["on"]["ready"] = json!("implement");
    now.insert(
        "implementer".into(),
        json!({ "handle": "implementer", "v": 2 }),
    );
    let new = Workflow::from_value(definition).unwrap();
    let other = create_run(&db, &disk.new_run(&new, &now)).unwrap();

    let plan = changed(&db, &run, &Event::Start).actions.remove(0);
    let ask = changed(&db, &run, &finished(&plan.id, "ready", "c0"));
    assert_eq!(ask.state.step(), Some("approve_plan"));
    changed(&db, &run, &answered(&ask.actions[0].id, "approve"));
    let version = |run: &str| {
        let agent = db.list_workflow_run_agents(run).unwrap().remove(1);
        assert_eq!(agent.bot, "implementer");
        agent.bot_config["v"].clone()
    };
    assert_eq!(version(&run), 1);

    let plan = changed(&db, &other, &Event::Start).actions.remove(0);
    changed(&db, &other, &finished(&plan.id, "ready", "c0"));
    assert_eq!(version(&other), 2);
}

#[test]
fn a_run_needs_a_copy_of_every_bot() {
    let disk = Disk::new();
    let db = disk.open();
    let workflow = Workflow::from_value(plan_to_pr()).unwrap();
    let mut some = bots();
    some.remove("planner");
    let error = create_run(&db, &disk.new_run(&workflow, &some)).unwrap_err();
    assert_eq!(error.code(), "missing_bot");
    assert_eq!(dump(&db), [""; 0]);

    // A plugin's choice is known only later. The run waits for a better one.
    let sim = Sim::at_review();
    let run = disk.replay(&sim);
    let before = dump(&db);
    let id = sim.open().id;
    let error = apply_event(&db, &run, &chosen(&id, &["one", "stranger"]), None).unwrap_err();
    assert!(matches!(&error, StoreError::MissingBot { bot, .. } if bot == "stranger"));
    assert_eq!(dump(&db), before);
    let asked = changed(&db, &run, &failed(&id));
    assert!(matches!(asked.actions[0].kind, ActionKind::AskOwner { .. }));
}

// ----- what cannot be read -----

/// Breaks a run at its approval gate, and expects every way in to refuse it.
#[track_caller]
fn ends_with(code: &str, break_it: impl Fn(&Database, &str)) {
    let sim = Sim::at_approval();
    let approve = answered(&sim.open().id, "approve");
    type Enter<'a> = &'a dyn Fn(&Database, &str) -> StoreError;
    let enter: [Enter<'_>; 2] = [&|db, run| load(db, run).unwrap_err(), &|db, run| {
        apply_event(db, run, &approve, None).unwrap_err()
    }];
    for enter in enter {
        let disk = Disk::new();
        let db = disk.open();
        let run = disk.replay(&sim);
        break_it(&db, &run);
        let stored = |db: &Database| -> Vec<rusqlite::types::Value> {
            db.conn()
                .query_row(
                    "SELECT definition_json, bots_json, state_json, state_version FROM workflow_runs",
                    [],
                    |r| (0..4).map(|i| r.get(i)).collect(),
                )
                .unwrap()
        };
        let before = stored(&db);
        let error = enter(&db, &run);
        assert_eq!(error.code(), code, "{error}");
        assert_eq!(ending(&db, &run), (R::Failed, Some(code.into())));
        assert_eq!(stored(&db), before, "kept as it was");
        assert_eq!(events(&db, &run).unwrap(), sim.events);
        let row = db.get_workflow_run(&run).unwrap().unwrap();
        assert_eq!(row.error, Some(error.to_string()));
        let later = apply_event(&db, &run, &approve, None).unwrap();
        assert_eq!(later, Applied::Ignored(Ignored::RunOver));
    }
}

fn edit_state(db: &Database, run: &str, edit: impl Fn(&mut Value)) {
    let state = load(db, run).unwrap().state;
    let mut state = serde_json::to_value(state).unwrap();
    edit(&mut state);
    set(db, run, "state_json", state.to_string());
}

#[test]
fn an_unreadable_state_ends_the_run() {
    ends_with("unreadable", |db, run| set(db, run, "state_json", "{"));
    ends_with("unreadable", |db, run| {
        set(db, run, "state_json", vec![255u8])
    });
    ends_with("unreadable", |db, run| set(db, run, "state_version", 2));
    ends_with("unreadable", |db, run| set(db, run, "bots_json", "[]"));
}

/// serde alone would read each of these as "nothing there".
#[test]
fn a_state_with_a_part_missing_or_unknown_ends_the_run() {
    for field in ["decision", "problem", "commit"] {
        ends_with("unreadable", |db, run| {
            edit_state(db, run, |s| {
                s.as_object_mut().unwrap().remove(field).unwrap();
            });
        });
    }
    ends_with("unreadable", |db, run| {
        edit_state(db, run, |s| {
            s["evidence"]["review"]["revoked"] = json!(true)
        });
    });
}

#[test]
fn a_definition_that_is_refused_ends_the_run() {
    ends_with("invalid_definition", |db, run| {
        set(db, run, "definition_json", "nonsense");
    });
    ends_with("invalid_definition", |db, run| {
        let mut definition = plan_to_pr();
        definition["version"] = json!(2);
        set(db, run, "definition_json", definition.to_string());
    });
    // Readable, but the loop has lost its limit.
    ends_with("invalid_definition", |db, run| {
        let mut definition = plan_to_pr();
        let step = definition["steps"]["incorporate"].as_object_mut().unwrap();
        step.remove("max_rounds");
        step.remove("exhausted");
        set(db, run, "definition_json", definition.to_string());
    });
}

#[test]
fn parts_that_contradict_each_other_end_the_run() {
    ends_with("inconsistent", |db, run| {
        set(db, run, "definition_json", two_reviewers().to_string());
    });
    ends_with("inconsistent", |db, run| {
        edit_state(db, run, |s| {
            s["position"] = json!({ "at": "ended", "step": "done" });
        });
    });

    // The state waits for an action that is closed.
    let disk = Disk::new();
    let db = disk.open();
    let run = disk.create(two_reviewers());
    let id = changed(&db, &run, &Event::Start).actions[0].id.clone();
    let close = "UPDATE workflow_actions SET status = 'done' WHERE action_id = ?1";
    db.conn().execute(close, [&id]).unwrap();
    let error = apply_event(&db, &run, &finished(&id, "clean", "c0"), None).unwrap_err();
    assert_eq!(error.code(), "inconsistent");
    assert_eq!(ending(&db, &run), (R::Failed, Some("inconsistent".into())));
    assert_eq!(events(&db, &run).unwrap(), [Event::Start]);
}

#[test]
fn an_unreadable_action_ends_the_run() {
    let me = ClaimOwner::new();
    type Enter<'a> = &'a dyn Fn(&Database, &str, &str) -> StoreError;
    let enter: [Enter<'_>; 3] = [
        &|db, run, _| pending_actions(db, run).unwrap_err(),
        &|db, run, id| claim_action(db, run, id, &me).unwrap_err(),
        &|db, run, id| {
            let sql = "UPDATE workflow_actions SET status = 'claimed', claimed_by = '1/x'
                       WHERE action_id = ?1";
            db.conn().execute(sql, [id]).unwrap();
            let mut got = recover_claims(db, &me, |_| false).unwrap();
            assert_eq!(got[0].run_id, run);
            got.remove(0).action.unwrap_err()
        },
    ];
    for enter in enter {
        let disk = Disk::new();
        let db = disk.open();
        let run = disk.create(two_reviewers());
        let id = changed(&db, &run, &Event::Start).actions[0].id.clone();
        let sql = "UPDATE workflow_actions SET action_json = '{}' WHERE action_id = ?1";
        db.conn().execute(sql, [&id]).unwrap();
        assert_eq!(enter(&db, &run, &id).code(), "unreadable");
        assert_eq!(ending(&db, &run), (R::Failed, Some("unreadable".into())));
    }
}

#[test]
fn a_missing_run_is_an_error() {
    let db = Disk::new().open();
    let error = apply_event(&db, "nope", &Event::Start, None).unwrap_err();
    assert_eq!(error.code(), "not_found");
    assert_eq!(load(&db, "nope").unwrap_err().code(), "not_found");
}

// ----- deletions -----

/// A run with one agent at work in `bot-chat`, and one not claimed yet.
fn at_work(disk: &Disk) -> (String, Vec<String>) {
    disk.second_chat("bot-chat");
    let db = disk.open();
    let run = disk.create(two_reviewers());
    let ids: Vec<String> = changed(&db, &run, &Event::Start)
        .actions
        .iter()
        .map(|a| a.id.clone())
        .collect();
    let me = ClaimOwner::new();
    claim_action(&db, &run, &ids[0], &me).unwrap().unwrap();
    assert!(set_agent_session(&db, &run, &ids[0], &me, "bot-chat", None).unwrap());
    db.set_workflow_run_waiting(&run, Some("workspace"))
        .unwrap();
    (run, ids)
}

fn no_broken_links(db: &Database) {
    assert_eq!(
        count(db, "SELECT COUNT(*) FROM pragma_foreign_key_check"),
        0
    );
}

#[test]
fn deleting_a_workspace_deletes_its_runs() {
    let ways: [&dyn Fn(&Database); 5] = [
        &|db| db.delete_workspace("w1").unwrap(),
        &|db| db.delete_workspace_with_summary("w1").unwrap(),
        &|db| {
            let work = db.delete_workspace_with_summary_deferring_housekeeping("w1");
            assert_eq!(work.unwrap().deleted, 1);
        },
        &|db| {
            db.execute_batch("UPDATE workspaces SET status = 'archived'")
                .unwrap();
            let done = db.try_delete_archived_workspace_with_summary("w1");
            assert!(done.unwrap());
        },
        &|db| db.delete_repository_with_summaries("r1").unwrap(),
    ];
    for delete in ways {
        let disk = Disk::new();
        at_work(&disk);
        let db = disk.open();
        delete(&db);
        assert_eq!(count(&db, "SELECT COUNT(*) FROM workspaces"), 0);
        assert_eq!(dump(&db), [""; 0]);
        no_broken_links(&db);
    }
}

fn delete_chat(db: &Database, id: &str) {
    let deleted = db
        .conn()
        .execute("DELETE FROM chat_sessions WHERE id = ?1", [id]);
    assert_eq!(deleted.unwrap(), 1);
    no_broken_links(db);
}

#[test]
fn deleting_the_chat_a_run_came_from_stops_and_detaches_it() {
    let disk = Disk::new();
    let (run, ids) = at_work(&disk);
    let db = disk.open();
    delete_chat(&db, &disk.chat);
    let stopped = (R::Stopped, Some("session_deleted".to_string()));
    assert_eq!(ending(&db, &run), stopped);
    let row = db.get_workflow_run(&run).unwrap().unwrap();
    assert_eq!(row.origin_session_id, None);
    // Written by SQL, in the form Rust writes, so that times sort as text.
    let ended = row.ended_at.unwrap();
    assert!(chrono::DateTime::parse_from_rfc3339(&ended).is_ok());
    assert_eq!(ended.len(), row.created_at.len());

    // What had begun still has to be stopped, as when a person stops a run.
    let cancel = pending_actions(&db, &run).unwrap();
    let targets: Vec<_> = cancel.iter().map(|a| a.kind.clone()).collect();
    let target = ids[0].clone();
    assert_eq!(targets, [ActionKind::Cancel { target }]);
    let me = ClaimOwner::new();
    assert!(
        claim_action(&db, &run, &cancel[0].id, &me)
            .unwrap()
            .is_some()
    );
    assert!(finish_cancel(&db, &run, &cancel[0].id, &me).unwrap());
    let late = apply_event(&db, &run, &finished(&ids[0], "clean", "c0"), None).unwrap();
    assert_eq!(late, Applied::Ignored(Ignored::RunOver));
}

#[test]
fn deleting_the_chat_of_an_agent_at_work_stops_the_run() {
    let disk = Disk::new();
    let (run, _) = at_work(&disk);
    let db = disk.open();
    delete_chat(&db, "bot-chat");
    let stopped = (R::Stopped, Some("agent_session_deleted".to_string()));
    assert_eq!(ending(&db, &run), stopped);
    let row = db.get_workflow_run(&run).unwrap().unwrap();
    assert_eq!(row.origin_session_id, Some(disk.chat));
}

#[test]
fn deleting_the_chat_of_a_finished_agent_only_detaches_it() {
    let disk = Disk::new();
    let (run, ids) = at_work(&disk);
    let db = disk.open();
    let report = json!("fine");
    apply_event(&db, &run, &finished(&ids[0], "clean", "c0"), Some(&report)).unwrap();
    delete_chat(&db, "bot-chat");
    let agent = db.list_workflow_run_agents(&run).unwrap().remove(0);
    assert_eq!((agent.chat_session_id, agent.report), (None, Some(report)));
    changed(&db, &run, &finished(&ids[1], "clean", "c0"));
    assert_eq!(ending(&db, &run), (R::Done, None));

    // Nor does a run that is over change when its own chat goes.
    delete_chat(&db, &disk.chat);
    assert_eq!(ending(&db, &run), (R::Done, None));
}
