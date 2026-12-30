//! A factory pauses when the person who created or last resumed it is
//! removed (#1210, D102), over real grant rows and a real database.

use std::path::Path;
use std::sync::{Arc, Barrier};

use super::*;
use crate::db::{GrantTargetKind, PersonGrantRow};
use crate::factory::lead::{NewLeadRun, create_factory_started_by, start_draft};
use crate::factory::runs::plan_run;
use crate::factory::state::{
    archive_factory, complete_factory, create_factory, get_factory, pause_factory, resume_factory,
    resume_factory_by,
};
use crate::factory::status::factory_status;
use crate::factory::test_support::*;
use crate::model::{Factory, FactoryStatus, RoleKind};
use crate::remote_access::Role;
use crate::remote_access::scope::Scope;

const ORIGIN: &str = "https://relay.example.com";

fn person(account: &str) -> PersonKey {
    PersonKey {
        relay_origin: ORIGIN.into(),
        account_id: account.into(),
        account_fingerprint: format!("fp-{account}"),
    }
}

fn grant_row(p: &PersonKey, role: &str, whole_machine: bool) -> PersonGrantRow {
    PersonGrantRow {
        relay_origin: p.relay_origin.clone(),
        account_id: p.account_id.clone(),
        account_fingerprint: p.account_fingerprint.clone(),
        display_name: None,
        role: role.into(),
        whole_machine,
        targets: if whole_machine {
            Vec::new()
        } else {
            vec![(GrantTargetKind::Workspace, "w1".into())]
        },
        created_at: "0".into(),
        updated_at: "0".into(),
    }
}

/// Give `p` the whole machine. Returns the factories that paused.
fn admit(db: &Database, p: &PersonKey) -> Vec<String> {
    db.relay_grant_put(&grant_row(p, "owner", true)).unwrap()
}

fn remove(db: &Database, p: &PersonKey) -> Vec<String> {
    let (_, paused) = db
        .relay_grant_delete(&p.relay_origin, &p.account_id)
        .unwrap();
    paused
}

fn lead_run() -> NewLeadRun {
    NewLeadRun {
        role_id: "lead".into(),
        agent: Default::default(),
        permission: "full".into(),
        chat_session_id: "lead-session".into(),
        choice_reason: None,
    }
}

fn start(db: &Database, lead: &str, starter: &Starter) -> Result<Factory> {
    create_factory_started_by(db, new_factory(lead), Vec::new(), lead_run(), None, starter)
        .map(|(f, _)| f)
}

fn status(db: &Database, f: &Factory) -> FactoryStatus {
    get_factory(db, &f.id).unwrap().status
}

fn pause_notes(db: &Database, f: &Factory) -> usize {
    db.list_factory_events(&f.id)
        .unwrap()
        .iter()
        .filter(|e| {
            e.data
                .as_ref()
                .is_some_and(|d| d["reason"] == STARTER_REMOVED)
        })
        .count()
}

fn by(p: &PersonKey) -> ResumedBy {
    ResumedBy::Starter(Starter::Person(p.clone()))
}

fn refused<T: std::fmt::Debug>(r: Result<T>) {
    assert!(
        matches!(r, Err(FactoryError::StarterWithoutAccess)),
        "{r:?}"
    );
}

/// A database where Kim has the whole machine and started a factory.
fn kims_factory() -> (Database, PersonKey, Factory) {
    let db = Database::open_in_memory().unwrap();
    seed(&db);
    let kim = person("kim");
    admit(&db, &kim);
    let f = start(&db, "lead", &Starter::Person(kim.clone())).unwrap();
    (db, kim, f)
}

/// A file database with the same, for tests that need several connections.
fn kims_factory_on_disk() -> (tempfile::TempDir, std::path::PathBuf, PersonKey, Factory) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("claudette.db");
    let db = open(&path);
    seed(&db);
    let kim = person("kim");
    admit(&db, &kim);
    let f = start(&db, "lead", &Starter::Person(kim.clone())).unwrap();
    (dir, path, kim, f)
}

type Job = Box<dyn FnOnce(&Database) + Send>;

/// Run `jobs` at once, each on its own connection.
fn at_once(path: &Path, jobs: Vec<Job>) {
    let barrier = Arc::new(Barrier::new(jobs.len()));
    let threads: Vec<_> = jobs
        .into_iter()
        .map(|job| {
            let (path, barrier) = (path.to_path_buf(), Arc::clone(&barrier));
            std::thread::spawn(move || {
                let db = open(&path);
                barrier.wait();
                job(&db);
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
}

#[test]
fn removing_the_person_who_created_a_factory_pauses_it_and_says_why() {
    let (db, kim, f) = kims_factory();
    let task = add_task(&db, &f, "t");
    assert_eq!(factory_status(&db, &f.id).unwrap().pause_reason, None);

    assert_eq!(remove(&db, &kim), std::slice::from_ref(&f.id));
    assert_eq!(status(&db, &f), FactoryStatus::Paused);
    assert_eq!(pause_notes(&db, &f), 1);
    let snapshot = factory_status(&db, &f.id).unwrap();
    assert_eq!(snapshot.pause_reason, Some(PauseReason::StarterRemoved));
    assert_eq!(
        serde_json::to_value(&snapshot).unwrap()["pause_reason"],
        "starter_removed"
    );
    // The existing pause: nothing new is spawned.
    let spawn = plan_run(&db, plan(&f, Some(&task), RoleKind::Implement));
    assert!(spawn.is_err(), "{spawn:?}");
}

#[test]
fn narrowing_the_person_below_the_whole_machine_pauses_too() {
    let (db, kim, f) = kims_factory();
    let paused = db
        .relay_grant_put(&grant_row(&kim, "viewer", false))
        .unwrap();
    assert_eq!(paused, std::slice::from_ref(&f.id));
    assert_eq!(status(&db, &f), FactoryStatus::Paused);
}

/// D102 part 2: a lesser role over the whole machine pauses nothing.
#[test]
fn lowering_an_owners_role_pauses_nothing() {
    let (db, kim, f) = kims_factory();
    db.relay_grant_set_role(ORIGIN, "kim", "viewer").unwrap();
    assert_eq!(status(&db, &f), FactoryStatus::Active);
    let paused = db
        .relay_grant_put(&grant_row(&kim, "viewer", true))
        .unwrap();
    assert!(paused.is_empty(), "{paused:?}");
    assert_eq!(status(&db, &f), FactoryStatus::Active);
}

#[test]
fn only_the_latest_starter_counts() {
    let (db, kim, f) = kims_factory();
    let lee = person("lee");
    admit(&db, &lee);

    // Lee resumed since: Kim's removal is nothing to it, Lee's is.
    pause_factory(&db, &f.id).unwrap();
    resume_factory_by(&db, &f.id, &by(&lee)).unwrap();
    assert!(remove(&db, &kim).is_empty());
    assert_eq!(status(&db, &f), FactoryStatus::Active);
    assert_eq!(remove(&db, &lee), std::slice::from_ref(&f.id));
    assert_eq!(status(&db, &f), FactoryStatus::Paused);

    // The owner resumed since: it is theirs, whoever goes next.
    resume_factory(&db, &f.id).unwrap();
    assert_eq!(db.factory_starter(&f.id).unwrap(), Some(Starter::Local));
    assert_eq!(factory_status(&db, &f.id).unwrap().pause_reason, None);
    admit(&db, &kim);
    admit(&db, &lee);
    assert!(remove(&db, &kim).is_empty());
    assert!(remove(&db, &lee).is_empty());
    assert_eq!(status(&db, &f), FactoryStatus::Active);

    // A pause by hand after all that is not blamed on a removal.
    pause_factory(&db, &f.id).unwrap();
    assert_eq!(factory_status(&db, &f.id).unwrap().pause_reason, None);
}

/// Factories the machine's owner started, from any of their devices, and
/// one from before this table (no row) are left alone.
#[test]
fn the_owners_factories_and_old_ones_are_never_paused() {
    let (db, kim, _) = kims_factory();
    let mine = [
        ("w1", Starter::Local),
        (
            "w2",
            Starter::PairedDevice {
                session_id: "s".into(),
            },
        ),
        (
            "w3",
            Starter::OwnDevice {
                device_id: "d".into(),
            },
        ),
    ]
    .map(|(ws, starter)| {
        let f = start(&db, ws, &starter).unwrap();
        assert_eq!(db.factory_starter(&f.id).unwrap(), Some(starter));
        f
    });
    let old = create_factory(
        &db,
        crate::factory::state::NewFactory {
            repository_id: "r2".into(),
            ..new_factory("other")
        },
    )
    .unwrap();
    assert_eq!(db.factory_starter(&old.id).unwrap(), None);

    assert_eq!(remove(&db, &kim).len(), 1, "only Kim's own");
    for f in mine.iter().chain([&old]) {
        assert_eq!(status(&db, f), FactoryStatus::Active);
    }
    // And an old one can be resumed by its owner or their agent.
    pause_factory(&db, &old.id).unwrap();
    resume_factory_by(&db, &old.id, &ResumedBy::Agent).unwrap();
    assert_eq!(db.factory_starter(&old.id).unwrap(), None);
}

#[test]
fn another_person_or_relay_does_not_pause_it() {
    let (db, kim, f) = kims_factory();
    let elsewhere = PersonKey {
        relay_origin: "https://other.example.com".into(),
        ..kim.clone()
    };
    for p in [person("lee"), elsewhere] {
        admit(&db, &p);
        assert!(remove(&db, &p).is_empty(), "{p:?}");
    }
    assert_eq!(status(&db, &f), FactoryStatus::Active);
}

/// A grant given to another identity of the same account is not the
/// person who started the factory.
#[test]
fn a_grant_to_a_new_identity_of_the_account_pauses_the_old_ones_factory() {
    let (db, kim, f) = kims_factory();
    let replaced = PersonKey {
        account_fingerprint: "fp-new".into(),
        ..kim
    };
    assert_eq!(admit(&db, &replaced), std::slice::from_ref(&f.id));
    assert_eq!(status(&db, &f), FactoryStatus::Paused);
}

/// No session exists in these tests at all; here the app restarts too.
#[test]
fn it_pauses_after_a_restart() {
    let (_dir, path, kim, f) = kims_factory_on_disk();
    let db = open(&path);
    assert_eq!(
        db.factory_starter(&f.id).unwrap(),
        Some(Starter::Person(kim.clone()))
    );
    assert_eq!(remove(&db, &kim), std::slice::from_ref(&f.id));
    assert_eq!(status(&open(&path), &f), FactoryStatus::Paused);
}

#[test]
fn a_paused_finished_or_archived_factory_stays_as_it_is() {
    type Move = fn(&Database, &str) -> Result<Factory>;
    let moves: [(Move, FactoryStatus); 3] = [
        (pause_factory, FactoryStatus::Paused),
        (complete_factory, FactoryStatus::Completed),
        (archive_factory, FactoryStatus::Archived),
    ];
    for (to, expected) in moves {
        let (db, kim, f) = kims_factory();
        db.conn()
            .execute("UPDATE factory_runs SET status = 'completed'", [])
            .unwrap();
        to(&db, &f.id).unwrap();
        assert!(remove(&db, &kim).is_empty());
        assert_eq!(status(&db, &f), expected);
        assert_eq!(pause_notes(&db, &f), 0);
        assert_eq!(factory_status(&db, &f.id).unwrap().pause_reason, None);
    }
}

#[test]
fn only_someone_with_access_can_resume_it() {
    let (db, kim, f) = kims_factory();
    let events = |db: &Database| db.list_factory_events(&f.id).unwrap().len();
    remove(&db, &kim);
    let before = events(&db);
    refused(resume_factory_by(&db, &f.id, &by(&kim)));
    // Nor may an agent here, on the removed person's behalf.
    refused(resume_factory_by(&db, &f.id, &ResumedBy::Agent));
    // Part of the machine is not enough either.
    db.relay_grant_put(&grant_row(&kim, "viewer", false))
        .unwrap();
    refused(resume_factory_by(&db, &f.id, &by(&kim)));
    assert_eq!(status(&db, &f), FactoryStatus::Paused);
    assert_eq!(events(&db), before, "a refusal writes nothing");
    assert_eq!(
        factory_status(&db, &f.id).unwrap().pause_reason,
        Some(PauseReason::StarterRemoved)
    );

    // Someone else with access can, and it is theirs from then on.
    let lee = person("lee");
    admit(&db, &lee);
    resume_factory_by(&db, &f.id, &by(&lee)).unwrap();
    assert_eq!(
        db.factory_starter(&f.id).unwrap(),
        Some(Starter::Person(lee))
    );
}

/// An agent's resume leaves the starter, so the factory cannot escape the
/// pause through one.
#[test]
fn an_agents_resume_keeps_the_stored_starter() {
    let (db, kim, f) = kims_factory();
    pause_factory(&db, &f.id).unwrap();
    resume_factory_by(&db, &f.id, &ResumedBy::Agent).unwrap();
    assert_eq!(
        db.factory_starter(&f.id).unwrap(),
        Some(Starter::Person(kim.clone()))
    );
    assert_eq!(remove(&db, &kim), std::slice::from_ref(&f.id));
}

#[test]
fn a_removed_person_cannot_create_a_factory_or_start_a_draft() {
    let db = Database::open_in_memory().unwrap();
    seed(&db);
    let kim = person("kim");
    let starter = Starter::Person(kim.clone());
    refused(start(&db, "lead", &starter));
    for table in [
        "factories",
        "factory_runs",
        "factory_starters",
        "factory_events",
    ] {
        assert_eq!(count(&db, table), 0, "{table}");
    }

    admit(&db, &kim);
    let draft = create_factory_started_by(
        &db,
        new_factory("lead"),
        Vec::new(),
        lead_run(),
        Some(None),
        &starter,
    )
    .unwrap()
    .0;
    remove(&db, &kim);
    refused(start_draft(&db, &draft.id, &starter));
    assert_eq!(status(&db, &draft), FactoryStatus::Paused);
    // The refusal did not use up the draft's first start.
    assert!(crate::factory::lead::never_started(&db, &draft.id).unwrap());

    // Whoever starts it is its starter.
    let lee = person("lee");
    admit(&db, &lee);
    start_draft(&db, &draft.id, &Starter::Person(lee.clone())).unwrap();
    assert_eq!(status(&db, &draft), FactoryStatus::Active);
    assert_eq!(remove(&db, &lee), std::slice::from_ref(&draft.id));
}

#[test]
fn two_removals_at_once_pause_it_once() {
    for _ in 0..10 {
        let (_dir, path, kim, f) = kims_factory_on_disk();
        let job = |kim: PersonKey| -> Job {
            Box::new(move |db| {
                remove(db, &kim);
            })
        };
        at_once(&path, vec![job(kim.clone()), job(kim)]);
        let db = open(&path);
        assert_eq!(status(&db, &f), FactoryStatus::Paused);
        assert_eq!(pause_notes(&db, &f), 1);
    }
}

/// Whichever wins, the factory ends paused: a resume that came first is
/// paused by the removal, one that came second is refused.
#[test]
fn a_resume_or_create_racing_a_removal_never_leaves_it_running() {
    for _ in 0..25 {
        let (_dir, path, kim, f) = kims_factory_on_disk();
        pause_factory(&open(&path), &f.id).unwrap();
        let (id, resumer, creator, removed) = (f.id.clone(), kim.clone(), kim.clone(), kim);
        at_once(
            &path,
            vec![
                Box::new(move |db| {
                    if let Err(e) = resume_factory_by(db, &id, &by(&resumer)) {
                        refused::<()>(Err(e));
                    }
                }),
                Box::new(move |db| {
                    if let Err(e) = start(db, "w1", &Starter::Person(creator)) {
                        refused::<()>(Err(e));
                    }
                }),
                Box::new(move |db| {
                    remove(db, &removed);
                }),
            ],
        );
        let active: i64 = open(&path)
            .conn()
            .query_row(
                "SELECT COUNT(*) FROM factories WHERE status = 'active'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(active, 0);
    }
}

/// A row that cannot be read any more must not keep someone's access.
#[test]
fn an_unreadable_factory_does_not_block_the_removal() {
    let (db, kim, f) = kims_factory();
    db.conn()
        .execute("UPDATE factories SET recipe_json = 'broken'", [])
        .unwrap();
    assert_eq!(remove(&db, &kim), [f.id]);
    assert!(db.relay_grant_get(ORIGIN, "kim").unwrap().is_none());
}

#[test]
fn the_starter_is_read_from_the_authenticated_caller() {
    let relayed = |own: bool| {
        CallerContext::relay_session(
            "session",
            "laptop",
            Role::Owner,
            Arc::new(Scope::Machine),
            "device",
            "kim",
        )
        .with_account_identity("fp-kim", Some("Kim".into()), own)
    };
    let of = |caller: CallerContext| Starter::from_caller(&caller);
    assert_eq!(
        of(relayed(false).with_relay_origin(Some(ORIGIN.into()))).unwrap(),
        Starter::Person(person("kim"))
    );
    assert_eq!(
        of(relayed(true).with_relay_origin(Some(ORIGIN.into()))).unwrap(),
        Starter::OwnDevice {
            device_id: "device".into()
        }
    );
    assert_eq!(
        of(CallerContext::paired_session(
            "paired",
            "phone",
            Role::Owner
        ))
        .unwrap(),
        Starter::PairedDevice {
            session_id: "paired".into()
        }
    );
    // Someone who could not be matched to a grant later is refused.
    assert!(matches!(of(relayed(false)), Err(FactoryError::Invalid(_))));
}

#[test]
fn deleting_a_factory_deletes_its_starter() {
    let (db, _, f) = kims_factory();
    db.conn()
        .execute("DELETE FROM factories WHERE id = ?1", [&f.id])
        .unwrap();
    assert_eq!(count(&db, "factory_starters"), 0);
}
