//! The scheduler bridge against a throwaway SQLite database (migrated by
//! `Database::open`).

use chrono::{Duration, Utc};
use claudette::db::Database;
use claudette::model::{AgentStatus, Repository, Workspace, WorkspaceStatus};
use claudette::scheduling::{
    PAUSED_BY_USER_REASON, ScheduleTarget, ScheduledTaskKind, next_cron_run_utc,
};

use super::*;

struct Fixture {
    _dir: tempfile::TempDir,
    db: Database,
    session: String,
}

fn repo(id: &str) -> Repository {
    Repository {
        id: id.into(),
        name: format!("{id}-name"),
        path: format!("/tmp/{id}"),
        path_slug: id.into(),
        icon: None,
        created_at: "2026-12-19T00:00:00Z".into(),
        setup_script: None,
        custom_instructions: None,
        sort_order: 0,
        branch_rename_preferences: None,
        setup_script_auto_run: false,
        archive_script: None,
        archive_script_auto_run: false,
        base_branch: None,
        default_remote: None,
        required_inputs: None,
        path_valid: true,
    }
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let db = Database::open(&dir.path().join("claudette.db")).unwrap();
    db.insert_repository(&repo("r1")).unwrap();
    db.insert_workspace(&Workspace {
        id: "w1".into(),
        repository_id: "r1".into(),
        name: "fix-bug".into(),
        branch_name: "claudette/fix-bug".into(),
        worktree_path: Some("/tmp/r1-w1".into()),
        status: WorkspaceStatus::Active,
        agent_status: AgentStatus::Idle,
        status_line: String::new(),
        created_at: String::new(),
        sort_order: 0,
        input_values: None,
        sleeping: false,
        code_trust: claudette::model::CodeTrust::Trusted,
    })
    .unwrap();
    let session = db
        .default_session_id_for_workspace("w1")
        .unwrap()
        .expect("insert_workspace seeds a session");
    Fixture {
        _dir: dir,
        db,
        session,
    }
}

fn cron(target: ScheduleTarget, expr: &str) -> Submit {
    Submit {
        target,
        kind: ScheduledTaskKind::Cron,
        name: Some("  standup  ".into()),
        prompt: "  Check CI  ".into(),
        fire_at: None,
        cron_expr: Some(expr.into()),
        recurring: true,
        backend_id: Some("anthropic".into()),
        model: Some("opus".into()),
    }
}

#[test]
fn create_cron_in_a_session_posts_the_note_and_lists_it() {
    let f = fixture();
    let task = save(
        &f.db,
        None,
        &cron(ScheduleTarget::Session(f.session.clone()), "0 9 * * 1-5"),
    )
    .unwrap();
    assert_eq!(task.kind, ScheduledTaskKind::Cron);
    assert_eq!(task.name.as_deref(), Some("standup"));
    assert_eq!(task.prompt, "Check CI");
    assert_eq!(task.workspace_id.as_deref(), Some("w1"));
    assert_eq!(task.repository_id, "r1");
    assert_eq!(task.model.as_deref(), Some("opus"));
    assert!(task.enabled && task.next_fire_at.is_some());

    let snap = load(&f.db).unwrap();
    assert_eq!(snap.tasks.len(), 1);
    let v = &snap.tasks[0];
    assert_eq!(
        v.human_schedule.as_deref(),
        Some(cron_to_human("0 9 * * 1-5").as_str())
    );
    assert!(!v.has_runs && v.last_run.is_none());
    assert!(!snap.sessions[&f.session].archived);

    // The confirmation note lands in the target session.
    let notes = f.db.list_chat_messages_for_session(&f.session).unwrap();
    assert_eq!(notes.len(), 1);
    assert!(notes[0].content.starts_with("Looping (`0 9 * * 1-5`"));
}

#[test]
fn a_new_task_returns_the_note_for_the_open_chat() {
    let f = fixture();
    let submit = cron(ScheduleTarget::Session(f.session.clone()), "0 9 * * *");
    let (task, note) = save_noting(&f.db, None, &submit).unwrap();
    assert!(note.unwrap().content.starts_with("Looping"));
    let (_, edited) = save_noting(&f.db, Some(&task.id), &submit).unwrap();
    assert!(edited.is_none());
}

#[test]
fn create_wakeup_and_new_workspace_targets() {
    let f = fixture();
    let at = Utc::now() + Duration::hours(2);
    let wake = save(
        &f.db,
        None,
        &Submit {
            target: ScheduleTarget::NewSessionInWorkspace("w1".into()),
            kind: ScheduledTaskKind::Wakeup,
            name: None,
            prompt: "Ping".into(),
            fire_at: Some(at),
            cron_expr: None,
            recurring: false,
            backend_id: None,
            model: None,
        },
    )
    .unwrap();
    assert_eq!(wake.kind, ScheduledTaskKind::Wakeup);
    assert!(wake.create_new_session && !wake.create_new_workspace);
    assert_eq!(wake.next_fire_at, wake.fire_at);

    let per_run = save(
        &f.db,
        None,
        &cron(
            ScheduleTarget::NewWorkspaceInRepository("r1".into()),
            "*/15 * * * *",
        ),
    )
    .unwrap();
    assert!(per_run.create_new_workspace);
    assert_eq!(per_run.workspace_id, None);
    assert_eq!(per_run.repository_id, "r1");

    // No session at creation time: no note anywhere.
    assert!(
        f.db.list_chat_messages_for_session(&f.session)
            .unwrap()
            .is_empty()
    );
    // Validation done before the DB call.
    let mut empty = cron(ScheduleTarget::Session(f.session.clone()), "0 9 * * *");
    empty.prompt = "   ".into();
    assert!(save(&f.db, None, &empty).is_err());
    let bad = cron(ScheduleTarget::Session(f.session.clone()), "61 * * * *");
    assert!(save(&f.db, None, &bad).is_err());
    let missing = cron(
        ScheduleTarget::NewWorkspaceInRepository("nope".into()),
        "0 9 * * *",
    );
    assert!(save(&f.db, None, &missing).is_err());
}

#[test]
fn edit_rewrites_an_unrun_task_and_refuses_one_that_ran() {
    let f = fixture();
    let task = save(
        &f.db,
        None,
        &cron(ScheduleTarget::Session(f.session.clone()), "0 9 * * *"),
    )
    .unwrap();
    let mut edit = cron(
        ScheduleTarget::NewSessionInWorkspace("w1".into()),
        "30 7 * * *",
    );
    edit.prompt = "Triage issues".into();
    edit.model = None;
    edit.backend_id = None;
    let updated = save(&f.db, Some(&task.id), &edit).unwrap();
    assert_eq!(updated.id, task.id);
    assert_eq!(updated.cron_expr.as_deref(), Some("30 7 * * *"));
    assert_eq!(updated.prompt, "Triage issues");
    assert!(updated.create_new_session && updated.chat_session_id.is_none());
    assert_eq!(updated.model, None);
    let expected = next_cron_run_utc("30 7 * * *", Utc::now()).unwrap();
    let next = chrono::DateTime::parse_from_rfc3339(updated.next_fire_at.as_deref().unwrap())
        .unwrap()
        .with_timezone(&Utc);
    assert!((next - expected).num_minutes().abs() <= 1);

    f.db.record_agent_scheduled_task_run(&task.id, Some("w1"), None, "manual", Utc::now(), None)
        .unwrap();
    let snap = load(&f.db).unwrap();
    assert!(snap.tasks[0].has_runs);
    assert_eq!(snap.recent_runs.len(), 1);
    let err = save(&f.db, Some(&task.id), &edit).unwrap_err();
    assert!(err.contains("already run"), "{err}");
}

#[test]
fn pause_resume_and_delete() {
    let f = fixture();
    let task = save(
        &f.db,
        None,
        &cron(ScheduleTarget::Session(f.session.clone()), "0 * * * *"),
    )
    .unwrap();
    let now = Utc::now();
    let paused = pause(&f.db, &task.id, now).unwrap();
    assert!(!paused.enabled);
    assert_eq!(paused.next_fire_at, None);
    assert_eq!(
        paused.disabled_reason.as_deref(),
        Some(PAUSED_BY_USER_REASON)
    );

    // A paused loop still shows on the calendar, flagged.
    let from = now.to_rfc3339();
    let to = (now + Duration::days(1)).to_rfc3339();
    let cal = calendar(&f.db, &from, &to, now).unwrap();
    assert_eq!(cal.projections.len(), 1);
    assert!(cal.projections[0].paused);
    assert!(!cal.projections[0].fires.is_empty());

    let resumed = resume(&f.db, &task.id, now).unwrap();
    assert!(resumed.enabled);
    assert_eq!(resumed.disabled_reason, None);
    assert!(resumed.next_fire_at.is_some());
    // By name, as the core's lookup accepts.
    assert!(!pause(&f.db, "standup", now).unwrap().enabled);
    assert!(pause(&f.db, "missing", now).is_err());

    assert_eq!(delete(&f.db, std::slice::from_ref(&task.id)).unwrap(), 1);
    assert!(load(&f.db).unwrap().tasks.is_empty());
    assert_eq!(delete(&f.db, &["missing".to_string()]).unwrap(), 0);
}

#[test]
fn calendar_rejects_bad_ranges() {
    let f = fixture();
    assert!(calendar(&f.db, "nope", "2027-01-01T00:00:00Z", Utc::now()).is_err());
    assert!(
        calendar(
            &f.db,
            "2027-01-01T00:00:00Z",
            "2027-03-01T00:00:00Z",
            Utc::now()
        )
        .is_err()
    );
}
