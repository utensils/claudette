//! Whose work a removal stops, over real grant rows and a real database.

use std::path::Path;
use std::sync::{Arc, Barrier};

use super::*;
use crate::db::{PersonGrantRow, RelayPinRow};
use crate::factory::lead::{first_brief_may_be_sent, never_started};
use crate::factory::starter::{PersonKey, ResumedBy, STARTER_REMOVED, Starter};
use crate::factory::state::{create_factory, get_factory, pause_factory, resume_factory_by};
use crate::factory::test_support::*;
use crate::model::FactoryStatus;
use crate::remote_access::Role;
use crate::remote_access::scope::Scope;
use crate::scheduling::{ScheduleTarget, ScheduledTask};

const ORIGIN: &str = "https://relay.example.com";
const APP: &str = "app";

fn person(account: &str) -> Starter {
    Starter::Person(PersonKey {
        relay_origin: ORIGIN.into(),
        account_id: account.into(),
        account_fingerprint: format!("fp-{account}"),
    })
}

fn device(id: &str) -> Starter {
    Starter::PairedDevice {
        session_id: id.into(),
    }
}

fn starts(starter: Starter, takes_over: bool) -> Starts {
    Starts {
        starter,
        takes_over,
    }
}

fn grant(account: &str, role: &str, whole_machine: bool) -> PersonGrantRow {
    PersonGrantRow {
        relay_origin: ORIGIN.into(),
        account_id: account.into(),
        account_fingerprint: format!("fp-{account}"),
        display_name: None,
        role: role.into(),
        whole_machine,
        targets: Vec::new(),
        created_at: "0".into(),
        updated_at: "0".into(),
    }
}

fn admit(db: &Database, account: &str) {
    db.relay_grant_put(&grant(account, "owner", true)).unwrap();
}

fn remove(db: &Database, account: &str) {
    db.relay_grant_delete(ORIGIN, account).unwrap();
}

/// A database file with a workspace and two chats, where Kim and Lee have
/// the whole machine.
struct Fx {
    _dir: tempfile::TempDir,
    path: PathBuf,
    db: Database,
    chat: String,
    other_chat: String,
}

fn fx() -> Fx {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("claudette.db");
    let db = open(&path);
    seed(&db);
    let ws = db.list_workspaces().unwrap()[0].id.clone();
    let chat = db.create_chat_session(&ws).unwrap().id;
    let other_chat = db.create_chat_session(&ws).unwrap().id;
    admit(&db, "kim");
    admit(&db, "lee");
    Fx {
        _dir: dir,
        path,
        db,
        chat,
        other_chat,
    }
}

impl Fx {
    async fn prompt(&self, by: PromptBy) -> Result<(), String> {
        let start = ChatStart::begin(&self.path, APP, &self.chat, by).await?;
        start.finish(true);
        Ok(())
    }

    async fn prompted_by(&self, starter: Starter) {
        self.prompt(PromptBy::Remote(starts(starter, false)))
            .await
            .unwrap();
    }

    fn stops(&self) -> Vec<Work> {
        self.db.requested_stops(APP).unwrap()
    }

    fn rows(&self) -> i64 {
        count(&self.db, "remote_work")
    }

    fn schedule(&self, by: &StartedBy) -> Result<ScheduledTask, String> {
        self.db
            .schedule_by(APP, by, None, |db| wakeup(db, &self.chat))
    }

    fn task(&self, id: &str) -> ScheduledTask {
        self.db.get_agent_scheduled_task(id).unwrap().unwrap()
    }

    fn resume(&self, id: &str, by: &StartedBy) -> Result<ScheduledTask, String> {
        self.db.schedule_by(APP, by, Some(id), |db| {
            let now = chrono::Utc::now();
            db.resume_agent_scheduled_task(id, now, now)
                .map_err(|e| e.to_string())
                .map(Option::unwrap)
        })
    }
}

fn wakeup(db: &Database, chat: &str) -> Result<ScheduledTask, String> {
    db.create_agent_wakeup(
        &ScheduleTarget::Session(chat.into()),
        chrono::Utc::now() - chrono::Duration::seconds(1),
        "carry on",
        None,
        None,
        None,
    )
    .map_err(|e| e.to_string())
}

fn remote(starter: Starter) -> StartedBy {
    StartedBy::Remote(starts(starter, false))
}

fn agent_in(chat: &str) -> StartedBy {
    StartedBy::Agent {
        chat_session_id: Some(chat.into()),
    }
}

fn assert_disabled(task: &ScheduledTask) {
    assert!(!task.enabled);
    assert_eq!(task.next_fire_at, None);
    assert_eq!(
        task.disabled_reason.as_deref(),
        Some(ROUTINE_STARTER_REMOVED)
    );
}

#[tokio::test]
async fn removing_a_person_asks_for_the_stop_of_what_they_started_and_only_that() {
    let fx = fx();
    fx.prompted_by(person("kim")).await;
    let lees = ChatStart::begin(
        &fx.path,
        APP,
        &fx.other_chat,
        PromptBy::Remote(starts(person("lee"), false)),
    );
    lees.await.unwrap().finish(true);
    assert!(
        fx.db
            .record_remote_run(APP, "kims-run", &person("kim"))
            .unwrap()
    );
    assert!(fx.stops().is_empty());

    remove(&fx.db, "kim");
    let kims = [Work::Run("kims-run".into()), Work::Chat(fx.chat.clone())];
    assert_eq!(fx.stops(), kims);
    // Another program's agents are not this one's to stop.
    assert!(fx.db.requested_stops("server").unwrap().is_empty());
    // It is asked for until it was done, also after the access is back.
    admit(&fx.db, "kim");
    assert_eq!(fx.stops(), kims);
    for work in &kims {
        let asked = fx.db.asked_to_stop(APP, work).unwrap();
        fx.db.remote_work_stopped(&asked).unwrap();
    }
    assert!(fx.stops().is_empty());
}

#[tokio::test]
async fn a_chat_two_people_prompted_stops_when_either_is_removed() {
    let fx = fx();
    fx.prompted_by(person("kim")).await;
    fx.prompted_by(person("lee")).await;
    remove(&fx.db, "kim");
    assert_eq!(fx.stops(), [Work::Chat(fx.chat.clone())]);
}

/// D102: a lesser role over the whole machine keeps everything running.
#[tokio::test]
async fn lowering_a_role_stops_nothing() {
    let fx = fx();
    fx.prompted_by(person("kim")).await;
    let task = fx.schedule(&remote(person("kim"))).unwrap();
    fx.db.relay_grant_set_role(ORIGIN, "kim", "viewer").unwrap();
    fx.db
        .relay_grant_put(&grant("kim", "viewer", true))
        .unwrap();
    assert!(fx.stops().is_empty());
    assert!(fx.task(&task.id).enabled);
}

#[tokio::test]
async fn a_chat_the_owner_prompted_since_is_theirs() {
    let fx = fx();
    fx.prompted_by(person("kim")).await;
    // A prompt an agent or the app makes takes nothing over.
    fx.prompt(PromptBy::Agent).await.unwrap();
    assert_eq!(fx.rows(), 1);
    fx.prompt(PromptBy::Owner).await.unwrap();
    remove(&fx.db, "kim");
    assert!(fx.stops().is_empty());
}

/// Also when the removal came first and its stop was not carried out yet.
#[tokio::test]
async fn the_owners_prompt_withdraws_a_stop_that_is_still_pending() {
    let fx = fx();
    fx.prompted_by(person("kim")).await;
    remove(&fx.db, "kim");
    assert_eq!(fx.stops().len(), 1);
    // One that is not delivered withdraws nothing.
    ChatStart::begin(&fx.path, APP, &fx.chat, PromptBy::Owner)
        .await
        .unwrap()
        .finish(false);
    assert_eq!(fx.stops().len(), 1);
    fx.prompt(PromptBy::Owner).await.unwrap();
    assert!(fx.stops().is_empty());
}

#[tokio::test]
async fn a_run_whose_chat_the_owner_prompted_is_theirs() {
    let fx = fx();
    let f = create_factory(&fx.db, new_factory("lead")).unwrap();
    let task = add_task(&fx.db, &f, "t");
    let run = plan(&f, Some(&task), crate::model::RoleKind::Implement);
    let run = crate::factory::runs::plan_run(&fx.db, run).unwrap();
    let chat = &fx.chat;
    fx.db
        .execute_batch(&format!(
            "UPDATE factory_runs SET chat_session_id = '{chat}'"
        ))
        .unwrap();
    fx.db
        .record_remote_run(APP, &run.id, &person("kim"))
        .unwrap();
    assert_eq!(fx.db.run_chat(&run.id).unwrap(), Some(fx.chat.clone()));
    fx.prompt(PromptBy::Owner).await.unwrap();
    remove(&fx.db, "kim");
    assert!(fx.stops().is_empty());
}

#[tokio::test]
async fn a_removed_person_starts_nothing() {
    let fx = fx();
    remove(&fx.db, "kim");
    let err = fx
        .prompt(PromptBy::Remote(starts(person("kim"), false)))
        .await
        .unwrap_err();
    assert_eq!(err, NO_ACCESS_MESSAGE);
    let err = fx.schedule(&remote(person("kim"))).unwrap_err();
    assert_eq!(err, NO_ACCESS_MESSAGE);
    assert_eq!(fx.rows(), 0);
    assert!(fx.db.list_agent_scheduled_tasks().unwrap().is_empty());
    // A run is only known once it runs, so its stop is asked for.
    assert!(!fx.db.record_remote_run(APP, "r", &person("kim")).unwrap());
    assert_eq!(fx.stops(), [Work::Run("r".into())]);
}

#[tokio::test]
async fn a_person_removed_while_their_prompt_is_delivered_has_it_stopped() {
    let fx = fx();
    let by = PromptBy::Remote(starts(person("kim"), false));
    let start = ChatStart::begin(&fx.path, APP, &fx.chat, by).await.unwrap();
    assert!(is_starting(&fx.chat));
    remove(&fx.db, "kim");
    start.finish(true);
    assert!(!is_starting(&fx.chat));
    assert_eq!(fx.stops(), [Work::Chat(fx.chat.clone())]);
}

#[tokio::test]
async fn a_prompt_that_was_not_delivered_leaves_no_trace() {
    let fx = fx();
    let kim = || PromptBy::Remote(starts(person("kim"), false));
    let begin = || ChatStart::begin(&fx.path, APP, &fx.chat, kim());
    begin().await.unwrap().finish(false);
    assert_eq!(fx.rows(), 0);
    // Not when another of theirs is still being delivered, or was.
    let first = begin().await.unwrap();
    begin().await.unwrap().finish(false);
    assert_eq!(fx.rows(), 1);
    first.finish(true);
    begin().await.unwrap().finish(false);
    remove(&fx.db, "kim");
    assert_eq!(fx.stops().len(), 1);
}

#[test]
fn removing_a_person_disables_their_routines_and_says_why() {
    let fx = fx();
    let kims = fx.schedule(&remote(person("kim"))).unwrap();
    let mine = fx.schedule(&StartedBy::Owner).unwrap();
    remove(&fx.db, "kim");
    assert_disabled(&fx.task(&kims.id));
    assert_eq!(
        fx.task(&kims.id).last_error.as_deref(),
        Some(ROUTINE_STARTER_REMOVED_BODY)
    );
    assert!(fx.task(&mine.id).enabled);
    let due = fx.db.due_agent_scheduled_tasks(chrono::Utc::now()).unwrap();
    assert!(due.iter().all(|t| t.id == mine.id), "{due:?}");
}

/// The scheduler marked it as fired and is about to send it, or puts it off
/// since a bot works there.
#[test]
fn a_wake_up_that_is_firing_when_its_person_is_removed_does_not_go_out() {
    let fx = fx();
    let task = fx.schedule(&remote(person("kim"))).unwrap();
    let now = chrono::Utc::now();
    assert_eq!(
        fx.db.mark_agent_scheduled_task_fired(&task, now).unwrap(),
        1
    );
    remove(&fx.db, "kim");
    assert!(!fx.db.begin_routine_chat(&task.id, &fx.chat).unwrap());
    let put_off = fx.db.put_off_agent_scheduled_task(&task, now, now);
    assert_eq!(put_off.unwrap(), 0);
    assert!(!fx.task(&task.id).enabled);
}

#[tokio::test]
async fn what_a_routine_prompts_is_whoevers_the_routine_is() {
    let fx = fx();
    let kims = fx.schedule(&remote(person("kim"))).unwrap();
    fx.prompt(PromptBy::Routine(kims.id.clone())).await.unwrap();
    // One that was not sent does not count.
    let other = ChatStart::begin(
        &fx.path,
        APP,
        &fx.other_chat,
        PromptBy::Routine(kims.id.clone()),
    );
    other.await.unwrap().finish(false);
    remove(&fx.db, "kim");
    assert_eq!(fx.stops(), [Work::Chat(fx.chat.clone())]);
    // The owner's own routine takes the chat over, like their prompt.
    let mine = fx.schedule(&StartedBy::Owner).unwrap();
    fx.prompt(PromptBy::Routine(mine.id)).await.unwrap();
    assert!(fx.stops().is_empty());
}

#[tokio::test]
async fn an_agents_routine_belongs_to_whoever_prompted_its_chat() {
    let fx = fx();
    fx.prompted_by(person("kim")).await;
    let task = fx.schedule(&agent_in(&fx.chat)).unwrap();
    let elsewhere = fx.schedule(&agent_in(&fx.other_chat)).unwrap();
    remove(&fx.db, "kim");
    assert_disabled(&fx.task(&task.id));
    assert!(fx.task(&elsewhere.id).enabled);
}

#[test]
fn only_the_owner_brings_back_a_removed_persons_routine() {
    let fx = fx();
    let task = fx.schedule(&remote(person("kim"))).unwrap();
    // An agent that pauses and resumes it leaves it to Kim.
    fx.db
        .pause_agent_scheduled_task(&task.id, chrono::Utc::now())
        .unwrap();
    fx.resume(&task.id, &agent_in(&fx.chat)).unwrap();
    remove(&fx.db, "kim");
    assert_disabled(&fx.task(&task.id));

    let err = fx.resume(&task.id, &agent_in(&fx.chat)).unwrap_err();
    assert_eq!(err, ROUTINE_NOT_THE_AGENTS_MESSAGE);
    assert_disabled(&fx.task(&task.id));
    fx.resume(&task.id, &StartedBy::Owner).unwrap();
    assert!(fx.task(&task.id).enabled);
    // From then on it is the owner's.
    admit(&fx.db, "kim");
    remove(&fx.db, "kim");
    assert!(fx.task(&task.id).enabled);
}

/// A build from before this resumes without knowing whose the work is. The
/// person before must then not decide over it.
#[test]
fn a_resume_by_an_older_version_forgets_the_starter() {
    let fx = fx();
    let task = fx.schedule(&remote(person("kim"))).unwrap();
    fx.db
        .pause_agent_scheduled_task(&task.id, chrono::Utc::now())
        .unwrap();
    let f = create_factory(&fx.db, new_factory("lead")).unwrap();
    pause_factory(&fx.db, &f.id).unwrap();
    let kim = || ResumedBy::Starter(person("kim"));
    resume_factory_by(&fx.db, &f.id, &kim()).unwrap();
    assert_eq!(fx.db.factory_starter(&f.id).unwrap(), Some(person("kim")));
    // This version's agents keep it.
    pause_factory(&fx.db, &f.id).unwrap();
    resume_factory_by(&fx.db, &f.id, &ResumedBy::Agent).unwrap();
    assert_eq!(fx.db.factory_starter(&f.id).unwrap(), Some(person("kim")));
    pause_factory(&fx.db, &f.id).unwrap();

    // What the older version writes.
    fx.db
        .execute_batch(
            "UPDATE factories SET status = 'active';
             UPDATE agent_scheduled_tasks
                SET enabled = 1, disabled_reason = NULL, next_fire_at = '2030-01-01T00:00:00Z';",
        )
        .unwrap();
    assert_eq!(fx.db.factory_starter(&f.id).unwrap(), None);
    remove(&fx.db, "kim");
    let status = get_factory(&fx.db, &f.id).unwrap().status;
    assert_eq!(status, FactoryStatus::Active);
    assert!(fx.task(&task.id).enabled);
}

/// A grant that went while an older version ran.
#[tokio::test]
async fn a_removal_nobody_noticed_is_made_up_for() {
    let fx = fx();
    fx.prompted_by(person("kim")).await;
    let task = fx.schedule(&remote(person("kim"))).unwrap();
    fx.db
        .execute_batch("DELETE FROM relay_person_grants WHERE account_id = 'kim'")
        .unwrap();
    assert!(fx.stops().is_empty());
    assert_eq!(fx.db.remove_without_access().unwrap().routines, 1);
    assert_eq!(fx.stops().len(), 1);
    assert_disabled(&fx.task(&task.id));
    assert!(fx.db.remove_without_access().unwrap().is_empty());
}

#[tokio::test]
async fn replacing_an_identity_removes_the_old_one() {
    let fx = fx();
    let f = create_factory(&fx.db, new_factory("lead")).unwrap();
    pause_factory(&fx.db, &f.id).unwrap();
    resume_factory_by(&fx.db, &f.id, &ResumedBy::Starter(person("kim"))).unwrap();
    fx.prompted_by(person("kim")).await;
    let task = fx.schedule(&remote(person("kim"))).unwrap();
    let pin = |account: &str| RelayPinRow {
        relay_origin: ORIGIN.into(),
        account_id: account.into(),
        root_device_id: "root".into(),
        head_seq: 0,
        head_hash: "h".into(),
        is_own: false,
        display_name: None,
        entries: Vec::new(),
    };
    // The same identity again, or somebody else's, changes nothing.
    fx.db.relay_pin_replace(&pin("kim"), "fp-kim").unwrap();
    fx.db.relay_pin_replace(&pin("lee"), "fp-new").unwrap();
    assert!(fx.stops().is_empty());

    fx.db.relay_pin_replace(&pin("kim"), "fp-new").unwrap();
    assert_eq!(fx.stops(), [Work::Chat(fx.chat.clone())]);
    assert_disabled(&fx.task(&task.id));
    let status = || get_factory(&fx.db, &f.id).unwrap().status;
    assert_eq!(status(), FactoryStatus::Paused);
    // The grant still names the old identity; an agent cannot use that.
    assert!(resume_factory_by(&fx.db, &f.id, &ResumedBy::Agent).is_err());
    // And it counts again once the owner has compared the old one again.
    fx.db.relay_pin_replace(&pin("kim"), "fp-kim").unwrap();
    resume_factory_by(&fx.db, &f.id, &ResumedBy::Agent).unwrap();
}

fn held(config: &str, ids: &[&str]) -> PairedSessions {
    PairedSessions {
        config: config.into(),
        session_ids: ids.iter().map(|s| s.to_string()).collect(),
    }
}

#[tokio::test]
async fn revoking_a_paired_device_stops_what_it_started() {
    let fx = fx();
    let sync = |config: &str, ids: &[&str]| fx.db.sync_paired_sessions(&held(config, ids)).unwrap();
    sync("a.toml", &["phone", "tablet"]);
    sync("b.toml", &["laptop"]);
    let f = create_factory(&fx.db, new_factory("lead")).unwrap();
    pause_factory(&fx.db, &f.id).unwrap();
    resume_factory_by(&fx.db, &f.id, &ResumedBy::Starter(device("phone"))).unwrap();
    fx.prompted_by(device("phone")).await;
    fx.db
        .record_remote_run(APP, "tablets", &device("tablet"))
        .unwrap();
    fx.db
        .record_remote_run(APP, "laptops", &device("laptop"))
        .unwrap();
    let task = fx.schedule(&remote(device("phone"))).unwrap();
    // The same file, and one this never saw, end nobody's.
    assert!(sync("a.toml", &["phone", "tablet"]).is_empty());
    assert!(sync("c.toml", &[]).is_empty());
    assert!(fx.stops().is_empty());

    let removed = sync("a.toml", &["tablet"]);
    assert_eq!(removed.factories, std::slice::from_ref(&f.id));
    assert_eq!(removed.routines, 1);
    assert_eq!(fx.stops(), [Work::Chat(fx.chat.clone())]);
    assert_disabled(&fx.task(&task.id));
    let status = get_factory(&fx.db, &f.id).unwrap().status;
    assert_eq!(status, FactoryStatus::Paused);
}

/// A paired Owner is the machine's owner (D101), a lesser role is not.
#[tokio::test]
async fn a_paired_owner_takes_a_chat_over_from_others() {
    for (takes_over, stops) in [(true, 0), (false, 1)] {
        let fx = fx();
        fx.prompted_by(person("kim")).await;
        fx.prompt(PromptBy::Remote(starts(device("phone"), takes_over)))
            .await
            .unwrap();
        remove(&fx.db, "kim");
        assert_eq!(fx.stops().len(), stops, "takes_over={takes_over}");
    }
}

#[test]
fn who_a_caller_starts_as() {
    let phone = |role| CallerContext::paired_session("s", "phone", role);
    let of = |c: &CallerContext| StartedBy::caller(c);
    assert_eq!(
        of(&phone(Role::Owner)),
        Ok(StartedBy::Remote(starts(device("s"), true)))
    );
    assert_eq!(
        of(&phone(Role::Approver)),
        Ok(StartedBy::Remote(starts(device("s"), false)))
    );
    let relayed = |own: bool| {
        CallerContext::relay_session("s", "l", Role::Owner, Arc::new(Scope::Machine), "d", "kim")
            .with_account_identity("fp-kim", None, own)
            .with_relay_origin(Some(ORIGIN.into()))
    };
    assert_eq!(of(&relayed(true)), Ok(StartedBy::Owner));
    // Another account's Owner is not the machine's.
    assert_eq!(
        of(&relayed(false)),
        Ok(StartedBy::Remote(starts(person("kim"), false)))
    );
    let nobody =
        CallerContext::relay_session("s", "l", Role::Owner, Arc::new(Scope::Machine), "d", "kim");
    assert!(of(&nobody).is_err());
}

#[tokio::test]
async fn rows_go_with_what_they_are_about() {
    let fx = fx();
    fx.prompted_by(person("kim")).await;
    let task = fx.schedule(&remote(person("kim"))).unwrap();
    assert_eq!(fx.rows(), 2);
    fx.db.delete_agent_scheduled_task(&task.id).unwrap();
    assert_eq!(fx.rows(), 1);
    fx.db
        .execute_batch(&format!(
            "DELETE FROM chat_sessions WHERE id = '{}'",
            fx.chat
        ))
        .unwrap();
    assert_eq!(fx.rows(), 0);
}

#[test]
fn a_first_brief_waits_for_whoever_resumes_a_paused_factory() {
    let fx = fx();
    let f = create_factory(&fx.db, new_factory("lead")).unwrap();
    assert!(first_brief_may_be_sent(&fx.db, &f.id, None).unwrap());
    assert!(!never_started(&fx.db, &f.id).unwrap());
    pause_factory(&fx.db, &f.id).unwrap();
    assert!(!first_brief_may_be_sent(&fx.db, &f.id, Some("src")).unwrap());
    assert!(never_started(&fx.db, &f.id).unwrap());
    // The next resume is a first start, for a draft as well.
    let start = || crate::factory::lead::start_draft(&fx.db, &f.id, &Starter::Local).unwrap();
    use crate::factory::lead::DraftStartOutcome::Started;
    assert_eq!(start(), Started);
    pause_factory(&fx.db, &f.id).unwrap();
    assert!(!first_brief_may_be_sent(&fx.db, &f.id, None).unwrap());
    assert_eq!(start(), Started);
}

// ----- races, each job on its own connection -----

type Job = Box<dyn FnOnce(&Database) + Send>;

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

/// Whichever is first: nothing of Kim's is left that no stop is asked for.
#[test]
fn a_removal_racing_a_start_refuses_it_or_asks_for_its_stop() {
    let fx = fx();
    for round in 0..40 {
        admit(&fx.db, "kim");
        fx.db.take_over_chat(&fx.chat).unwrap();
        let (chat, path) = (fx.chat.clone(), fx.path.clone());
        let (tx, rx) = std::sync::mpsc::channel();
        at_once(
            &fx.path,
            vec![
                Box::new(|db| remove(db, "kim")),
                Box::new(move |_| {
                    let rt = tokio::runtime::Builder::new_current_thread()
                        .build()
                        .unwrap();
                    let by = PromptBy::Remote(starts(person("kim"), false));
                    let start = rt.block_on(ChatStart::begin(&path, APP, &chat, by));
                    tx.send(start.map(|s| s.finish(true)).is_ok()).unwrap();
                }),
            ],
        );
        let started = rx.recv().unwrap();
        assert_eq!(fx.stops().len(), usize::from(started), "round {round}");
        assert_eq!(fx.rows(), i64::from(started), "round {round}");
    }
}

#[test]
fn a_removal_racing_a_new_routine_leaves_none_enabled() {
    let fx = fx();
    for round in 0..40 {
        admit(&fx.db, "kim");
        let chat = fx.chat.clone();
        at_once(
            &fx.path,
            vec![
                Box::new(|db| remove(db, "kim")),
                Box::new(move |db| {
                    let _ =
                        db.schedule_by(APP, &remote(person("kim")), None, |db| wakeup(db, &chat));
                }),
            ],
        );
        let tasks = fx.db.list_agent_scheduled_tasks().unwrap();
        for task in tasks {
            assert!(!task.enabled, "round {round}: {task:?}");
            fx.db.delete_agent_scheduled_task(&task.id).unwrap();
        }
    }
}

#[test]
fn a_removal_racing_the_owners_prompt_never_asks_for_its_stop() {
    let fx = fx();
    for round in 0..40 {
        admit(&fx.db, "kim");
        let kim = person("kim");
        assert!(fx.db.begin_remote_chat(APP, &fx.chat, &kim).unwrap());
        fx.db
            .confirm_remote_chat(APP, &fx.chat, &kim, false)
            .unwrap();
        let chat = fx.chat.clone();
        at_once(
            &fx.path,
            vec![
                Box::new(|db| remove(db, "kim")),
                Box::new(move |db| db.take_over_chat(&chat).unwrap()),
            ],
        );
        assert!(fx.stops().is_empty(), "round {round}");
    }
}

#[test]
fn the_two_reasons_have_one_spelling() {
    assert_eq!(ROUTINE_STARTER_REMOVED, STARTER_REMOVED);
}

/// A fork copies who wrote what, but no agent runs in it. So it is nobody's
/// work until somebody prompts it, and removing Kim leaves it alone.
#[tokio::test]
async fn a_fork_of_a_persons_chat_is_not_their_work() {
    use crate::db::test_support::{make_chat_msg, make_workspace};
    let fx = fx();
    let source = fx.db.list_workspaces().unwrap()[0].clone();
    let mut message = make_chat_msg(&fx.db, "m", &source.id, crate::model::ChatRole::User, "hi");
    message.chat_session_id = fx.chat.clone();
    fx.db.insert_chat_message(&message).unwrap();
    fx.prompted_by(person("kim")).await;
    let fork = make_workspace("fork", &source.repository_id, "fork");
    fx.db.insert_workspace(&fork).unwrap();
    let checkpoint = crate::model::ConversationCheckpoint {
        id: "cp".into(),
        workspace_id: source.id.clone(),
        chat_session_id: fx.chat.clone(),
        message_id: "m".into(),
        commit_hash: None,
        has_file_state: false,
        turn_index: 0,
        message_count: 1,
        created_at: "2026-12-01 10:00:00".into(),
    };
    crate::fork::copy_history(&fx.db, &source.id, "fork", &checkpoint).unwrap();
    let chat = fx
        .db
        .default_session_id_for_workspace("fork")
        .unwrap()
        .unwrap();
    assert_eq!(
        fx.db.list_chat_messages_for_session(&chat).unwrap().len(),
        1
    );
    assert!(fx.db.chat_rows(&chat).unwrap().is_empty());
    remove(&fx.db, "kim");
    assert_eq!(fx.stops(), [Work::Chat(fx.chat.clone())]);
}
