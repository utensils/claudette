//! A comparison cannot write, fail a factory, repeat itself or tell a secret.

use std::io::Write;
use std::sync::{Arc, Barrier};

use super::*;
use crate::factory::state::{TaskPatch, update_task};

/// A factory with one difference: a routine fix nobody reviewed.
async fn differing() -> Fx {
    let mut fx = Fx::new(plain());
    fx.implement();
    fx.review(Verdict::Blocking).await;
    fx.fix();
    fx
}

/// Every row of every table.
fn dump(db: &Database) -> Vec<String> {
    let conn = db.conn();
    let sql = "SELECT name FROM sqlite_master WHERE type = 'table' ORDER BY name";
    let mut tables = conn.prepare(sql).unwrap();
    let tables = tables.query_map([], |r| r.get::<_, String>(0)).unwrap();
    let mut rows = Vec::new();
    for table in tables.map(Result::unwrap) {
        let mut all = conn.prepare(&format!("SELECT * FROM \"{table}\"")).unwrap();
        let columns = all.column_count();
        let mut found = all.query([]).unwrap();
        while let Some(row) = found.next().unwrap() {
            let values = (0..columns).map(|i| format!("{:?}", row.get_ref(i).unwrap()));
            rows.push(format!("{table}: {}", values.collect::<Vec<_>>().join("|")));
        }
    }
    rows
}

#[tokio::test]
async fn a_comparison_changes_nothing() {
    let fx = differing().await;
    let (plan, rows) = (fx.plan(), dump(&fx.db));
    assert!(rows.len() > 10);
    let given = plan.clone();
    let found = Shadow::default().compare(&fx.db, &fx.f.id, false, false, &given);
    assert_eq!(found.unwrap().len(), 1);
    assert_eq!(given, plan);
    assert_eq!(dump(&fx.db), rows);
    assert_eq!(fx.plan(), plan);
    // The connection still writes.
    fx.advance();
}

#[tokio::test]
async fn a_comparison_that_tries_to_write_is_refused() {
    let fx = differing().await;
    let rows = dump(&fx.db);
    let wrote = guarded(&fx.db, |db| {
        db.conn().execute("DELETE FROM factory_events", [])?;
        Ok(())
    });
    assert_eq!(wrote, Err(Failure::Error("db")));
    assert_eq!(dump(&fx.db), rows);
}

#[tokio::test]
async fn a_panic_is_caught_and_the_factory_goes_on() {
    let fx = differing().await;
    let plan = fx.plan();
    let panicked = guarded(&fx.db, |_| -> Result<(), Failure> { panic!("on purpose") });
    assert_eq!(panicked, Err(Failure::Panicked));
    assert_eq!(fx.plan(), plan);

    // Nor does a lock poisoned by one stop later comparisons.
    let shadow = Shadow::default();
    let poison = catch_unwind(AssertUnwindSafe(|| {
        let _held = shadow.seen.lock().unwrap();
        panic!("on purpose");
    }));
    assert!(poison.is_err() && shadow.seen.is_poisoned());
    let found = shadow.compare(&fx.db, &fx.f.id, false, false, &plan);
    assert_eq!(found.unwrap().len(), 1);
    fx.advance();
}

#[tokio::test]
async fn an_error_is_logged_once_and_the_factory_goes_on() {
    let fx = differing().await;
    let plan = fx.plan();
    let rename = |from: &str, to: &str| {
        let sql = format!("ALTER TABLE {from} RENAME TO {to}");
        fx.db.conn().execute_batch(&sql).unwrap();
    };
    rename("factory_leases", "gone");
    rename("factory_runs", "gone_too");
    let shadow = Shadow::default();
    let log = logged(|| {
        shadow.observe(&fx.db, &fx.f.id, false, false, &plan);
        shadow.observe(&fx.db, &fx.f.id, false, false, &plan);
    });
    assert_eq!(log.lines().count(), 1, "{log}");
    assert!(
        log.contains(r#""error":"db""#) && log.contains(&fx.f.id),
        "{log}"
    );
    rename("gone", "factory_leases");
    rename("gone_too", "factory_runs");
    assert_eq!(fx.plan(), plan);
}

/// What `run` logs, as lines of JSON.
fn logged(run: impl FnOnce()) -> String {
    #[derive(Clone, Default)]
    struct Lines(Arc<Mutex<Vec<u8>>>);
    impl Write for Lines {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let lines = Lines::default();
    let writer = lines.clone();
    let subscriber = tracing_subscriber::fmt()
        .json()
        .with_max_level(tracing::Level::TRACE)
        .with_writer(move || writer.clone())
        .finish();
    tracing::subscriber::with_default(subscriber, run);
    let bytes = lines.0.lock().unwrap().clone();
    String::from_utf8(bytes).unwrap()
}

#[tokio::test]
async fn a_difference_is_logged_once_with_ids_and_no_text() {
    let fx = differing().await;
    let shadow = Shadow::default();
    let log = logged(|| {
        for _ in 0..3 {
            shadow.observe(&fx.db, &fx.f.id, false, false, &fx.plan());
            // Something happens, and the difference is still there.
            crate::factory::journal::record_lesson(&fx.db, &fx.f.id, None, PRIVATE).unwrap();
        }
    });
    let ours = |line: &&str| line.contains("claudette::workflow");
    let lines: Vec<&str> = log.lines().filter(ours).collect();
    assert_eq!(lines.len(), 1, "{log}");
    let line: serde_json::Value = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(
        line["fields"],
        serde_json::json!({
            "message": "the workflow engine would handle a factory task differently",
            "factory_id": fx.f.id,
            "task_id": fx.t.id,
            "factory": "advance",
            "engine": "start_review",
            "reason": "no review covers the work",
        })
    );
    // The reports, titles and notes are all this word.
    assert!(!lines[0].contains(PRIVATE), "{log}");
}

#[tokio::test]
async fn a_factory_is_compared_again_only_after_something_changed() {
    let fx = differing().await;
    let shadow = Shadow::default();
    let plan = fx.plan();
    let print = |f: &Factory, busy| fingerprint(&fx.db, f, busy, &plan).unwrap();
    let first = print(&fx.f, false);
    assert!(shadow.changed(&fx.f.id, first));
    assert!(!shadow.changed(&fx.f.id, print(&fx.f, false)));

    let mut settings = fx.f.clone();
    settings.permissions.auto_approve_tasks = true;
    assert_ne!(print(&settings, false), first);
    assert_ne!(print(&fx.f, true), first);
    let empty = fingerprint(&fx.db, &fx.f, false, &AdvancePlan::default());
    assert_ne!(empty.unwrap(), first);
    fx.to(TaskStage::InReview);
    assert_ne!(print(&fx.f, false), first);
    // The one before is forgotten.
    assert!(shadow.changed(&fx.f.id, 1) && shadow.changed(&fx.f.id, first));
}

/// Editing a task writes no event, and the plan may stay the same.
#[tokio::test]
async fn a_factory_is_compared_again_after_a_task_was_edited() {
    let fx = differing().await;
    let plan = fx.plan();
    let last_event = || fx.db.last_factory_event_id(&fx.f.id).unwrap();
    let before = last_event();
    let shadow = Shadow::default();
    let changed = || {
        let print = fingerprint(&fx.db, &fx.f, false, &plan).unwrap();
        shadow.changed(&fx.f.id, print)
    };
    assert!(changed() && !changed());
    let edits = [
        TaskPatch {
            risk: Some(TaskRisk::Risky),
            ..Default::default()
        },
        TaskPatch {
            hot_files: Some(vec!["a.rs".into()]),
            ..Default::default()
        },
        TaskPatch {
            review_role: Some(Some("review".into())),
            ..Default::default()
        },
    ];
    for edit in edits {
        update_task(&fx.db, &fx.t.id, edit.clone()).unwrap();
        assert!(changed(), "{edit:?}");
        assert!(!changed(), "{edit:?}");
    }
    // What neither planner reads is no reason to compare.
    let title = TaskPatch {
        title: Some("new".into()),
        ..Default::default()
    };
    update_task(&fx.db, &fx.t.id, title).unwrap();
    assert!(!changed());
    assert_eq!(last_event(), before);
}

/// Something happened between planning and comparing.
#[tokio::test]
async fn an_outdated_plan_is_no_difference() {
    let mut fx = Fx::new(plain());
    fx.implement();
    let outdated = fx.plan();
    fx.review(Verdict::Clean).await;
    let found = Shadow::default().compare(&fx.db, &fx.f.id, false, false, &outdated);
    assert_eq!(found, Ok(vec![]));
}

#[test]
fn one_of_many_threads_sees_a_difference_as_new() {
    const THREADS: usize = 8;
    let difference = |i: usize| Difference {
        factory_id: "f".into(),
        task_id: i.to_string(),
        factory: Move::Wait,
        engine: Move::StartFix,
        reason: Reason::GrowthStop,
    };
    let shadow = Shadow::default();
    let start = Barrier::new(THREADS);
    let new: usize = std::thread::scope(|scope| {
        let look = || {
            start.wait();
            let new = |i: &usize| shadow.is_new(&difference(*i));
            (0..500).filter(new).count()
        };
        let threads: Vec<_> = (0..THREADS).map(|_| scope.spawn(look)).collect();
        threads.into_iter().map(|t| t.join().unwrap()).sum()
    });
    assert_eq!(new, 500);
}

/// The same through whole comparisons, each on its own connection.
#[tokio::test]
async fn comparisons_at_once_report_a_difference_once() {
    const THREADS: usize = 6;
    let fx = differing().await;
    let plan = fx.plan();
    let (path, id) = (&fx.path, &fx.f.id);
    let shadow = Shadow::default();
    let start = Barrier::new(THREADS);
    // A busy lead is another state, so both kinds get to compare.
    let compare = |busy: bool| {
        let db = open(path);
        start.wait();
        shadow.compare(&db, id, busy, false, &plan).unwrap().len()
    };
    let compare = &compare;
    let new: usize = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..THREADS)
            .map(|i| scope.spawn(move || compare(i % 2 == 0)))
            .collect();
        threads.into_iter().map(|t| t.join().unwrap()).sum()
    });
    assert_eq!(new, 1);
}

#[test]
fn what_is_remembered_is_bounded() {
    let mut recent = Recent::default();
    for i in 0..10 {
        assert!(recent.insert(&i, 3));
        assert!(!recent.insert(&i, 3));
    }
    assert_eq!((recent.set.len(), recent.order.len()), (3, 3));
    assert!(recent.insert(&0, 3) && !recent.insert(&9, 3));

    let shadow = Shadow::default();
    for i in 0..MAX_FACTORIES + 5 {
        assert!(shadow.changed(&i.to_string(), 1));
        assert!(shadow.changed(&i.to_string(), 2));
    }
    let seen = shadow.seen();
    assert_eq!(seen.compared.set.len(), MAX_FACTORIES);
    assert_eq!(seen.compared.order.len(), MAX_FACTORIES);
}
