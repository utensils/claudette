use std::sync::Barrier;

use super::*;
use crate::factory::runs::{RunOutcome, mark_running, settle_run};
use crate::factory::test_support::*;
use crate::model::RoleKind;

fn spec() -> SendSpec {
    SendSpec {
        permission: "review".into(),
        backend_id: Some("b".into()),
        model: None,
        effort: Some("high".into()),
        quiet_completion: true,
        plan_mode: Some(false),
        never_wakes: false,
    }
}

/// A file database with one running run.
fn running() -> (tempfile::TempDir, std::path::PathBuf, String) {
    let (dir, path, f) = file_db_with_factory();
    let db = Database::open(&path).unwrap();
    let task = add_task(&db, &f, "t");
    let run = plan_ok(&db, &f, Some(&task), RoleKind::Implement);
    mark_running(&db, &run.id, "w1", "s1").unwrap();
    (dir, path, run.id)
}

fn stop(db: &Database, run: &str) {
    settle_run(db, run, RunOutcome::Stopped { reason: None }).unwrap();
}

fn prompts(db: &Database) -> Vec<String> {
    due(db).unwrap().into_iter().map(|s| s.prompt).collect()
}

#[test]
fn a_prompt_is_kept_whole_and_in_order() {
    let (_dir, path, run) = running();
    let db = Database::open(&path).unwrap();
    for prompt in ["one", "two"] {
        assert!(put_off(&db, &run, "s1", prompt, &spec(), None).unwrap());
    }
    // Also for an app that starts later.
    let db = Database::open(&path).unwrap();
    assert_eq!(recover(&db).unwrap(), 0);
    let first = due(&db).unwrap();
    assert_eq!(first.len(), 1, "one at a time");
    assert_eq!(
        (first[0].prompt.as_str(), &first[0].spec),
        ("one", &Some(spec()))
    );
    assert_eq!(
        (&first[0].run_id, first[0].chat_session_id.as_str()),
        (&run, "s1")
    );
    // The second does not overtake the first while that is being sent.
    assert!(claim(&db, first[0].id).unwrap());
    assert_eq!(prompts(&db), [""; 0]);
    give_back(&db, first[0].id).unwrap();
    assert_eq!(prompts(&db), ["one"]);
    assert!(claim(&db, first[0].id).unwrap());
    sent(&db, first[0].id).unwrap();
    assert_eq!(prompts(&db), ["two"]);
}

#[test]
fn one_of_many_threads_gets_a_prompt() {
    const THREADS: usize = 8;
    let (_dir, path, run) = running();
    let db = Database::open(&path).unwrap();
    put_off(&db, &run, "s1", "p", &spec(), None).unwrap();
    let id = due(&db).unwrap()[0].id;
    let start = Barrier::new(THREADS);
    let taken = std::thread::scope(|scope| {
        let claim = || {
            let db = Database::open(&path).unwrap();
            start.wait();
            claim(&db, id).unwrap()
        };
        let threads: Vec<_> = (0..THREADS).map(|_| scope.spawn(claim)).collect();
        threads
            .into_iter()
            .map(|t| t.join().unwrap())
            .filter(|t| *t)
            .count()
    });
    assert_eq!(taken, 1);
}

#[test]
fn a_settled_run_gets_nothing_more() {
    let (_dir, path, run) = running();
    let db = Database::open(&path).unwrap();
    put_off(&db, &run, "s1", "p", &spec(), None).unwrap();
    let id = due(&db).unwrap()[0].id;
    stop(&db, &run);
    assert_eq!(prompts(&db), [""; 0]);
    assert!(!claim(&db, id).unwrap());
    assert!(!put_off(&db, &run, "s1", "late", &spec(), None).unwrap());
    let left = "SELECT count(*) FROM factory_waiting_sends";
    let left: i64 = db.conn().query_row(left, [], |r| r.get(0)).unwrap();
    assert_eq!(left, 0, "settling a run drops what waits for it");
}

#[test]
fn a_prompt_that_was_being_sent_when_the_app_died_is_not_sent_again() {
    let (_dir, path, run) = running();
    let db = Database::open(&path).unwrap();
    put_off(&db, &run, "s1", "one", &spec(), None).unwrap();
    put_off(&db, &run, "s1", "two", &spec(), None).unwrap();
    assert!(waiting_runs(&db).unwrap().contains(&run));
    claim(&db, due(&db).unwrap()[0].id).unwrap();
    assert!(waiting_or_sending_runs(&db).unwrap().contains(&run));
    // Nor does what came after it go to an agent that is gone.
    assert_eq!(recover(&db).unwrap(), 2);
    assert_eq!(prompts(&db), [""; 0]);
    // So the reconcile after it finds the run without a session.
    assert!(waiting_or_sending_runs(&db).unwrap().is_empty());
}

#[test]
fn a_run_whose_prompt_goes_out_now_no_longer_waits_for_it() {
    let (_dir, path, run) = running();
    let db = Database::open(&path).unwrap();
    put_off(&db, &run, "s1", "p", &spec(), None).unwrap();
    claim(&db, due(&db).unwrap()[0].id).unwrap();
    // Its turn may end before the send returns, and that end counts.
    assert!(waiting_runs(&db).unwrap().is_empty());
    assert!(waiting_or_sending_runs(&db).unwrap().contains(&run));
}

/// What was claimed waits again for the new session, and later prompts follow.
#[test]
fn a_run_that_moves_takes_its_prompts_along() {
    let (_dir, path, run) = running();
    let db = Database::open(&path).unwrap();
    let recipe = crate::factory::recipe::default_recipe();
    let role = recipe.roles.iter().find(|r| r.kind == RoleKind::Review);
    let role = crate::factory::recipe::resolve_role(&recipe, &role.unwrap().id).unwrap();
    let standby = Standby {
        agent: role.agents[0].clone(),
        role,
        text: "one".into(),
        without_commands: Some("plain".into()),
    };
    put_off(&db, &run, "s1", "one", &spec(), Some(&standby)).unwrap();
    put_off(&db, &run, "s1", "two", &spec(), None).unwrap();
    let first = due(&db).unwrap().remove(0);
    assert_eq!(first.standby, Some(standby));
    assert!(claim(&db, first.id).unwrap());
    let other = SendSpec {
        backend_id: Some("other".into()),
        ..spec()
    };
    hand_over(&db, first.id, "s2", "plain", &other).unwrap();
    for prompt in ["plain", "two"] {
        let next = due(&db).unwrap().remove(0);
        assert_eq!((next.prompt.as_str(), &next.standby), (prompt, &None));
        assert_eq!(next.chat_session_id, "s2");
        assert_eq!(next.spec, Some(other.clone()));
        sent(&db, next.id).unwrap();
    }
}
