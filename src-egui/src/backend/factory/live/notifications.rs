//! Factory notification policy and high-signal owner notifications.
//!
//! Factory subagents (workers, fixers, reviewers, review-mergers) spin up,
//! run many turns, emit prompts handled by the lead, and finish constantly.
//! By default (`factory_subagent_notifications` unset or `"false"`), their
//! per-session sounds, OS notifications, `notification_command` runs, and
//! tray attention flips are suppressed so the owner only hears from the lead
//! and factory-level owner milestones (owner actions, review caps, budget
//! holds, completion, and lead errors).

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use claudette::db::Database;
use claudette::model::RoleKind;
use claudette::ops::NotificationEvent;

use super::AppHandle;
use crate::backend::Event;

/// App setting key controlling whether individual factory subagent sessions
/// play sounds, fire OS notifications, run `notification_command`, mark
/// workspaces unread, and flip the tray to Needs Attention. Default `"false"`.
pub(crate) const FACTORY_SUBAGENT_NOTIFICATIONS_KEY: &str = "factory_subagent_notifications";

/// Minimum window before an identical `(factory_id, body)` owner notification
/// is emitted again. Guards against racing callers firing duplicate banners.
const OWNER_NOTIFY_DEDUP_WINDOW: Duration = Duration::from_secs(5);

static OWNER_NOTIFY_DEDUP: LazyLock<Mutex<HashMap<(String, String), Instant>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Whether the user explicitly opted into per-subagent sounds and notifications.
pub(crate) fn subagent_notifications_enabled(db: &Database) -> bool {
    db.get_app_setting(FACTORY_SUBAGENT_NOTIFICATIONS_KEY)
        .ok()
        .flatten()
        .as_deref()
        == Some("true")
}

/// Whether `role_kind` is a factory subagent role (everything except the lead).
pub(crate) fn is_subagent_role(role_kind: RoleKind) -> bool {
    matches!(
        role_kind,
        RoleKind::Implement | RoleKind::Fix | RoleKind::Review | RoleKind::MergeReview
    )
}

/// Whether notifications/sounds for `chat_session_id` should be suppressed,
/// using an already-open database connection.
///
/// Returns `false` when `factory_subagent_notifications == "true"`, for lead
/// sessions (`RoleKind::Lead`), or for standalone sessions with no factory run.
/// Checks `list_factory_runs_for_session` so both in-flight and just-settled
/// runs (e.g. `ProcessExited` racing `report_submit`) are still classified as
/// subagents.
pub(crate) fn should_suppress_session_notification_in(
    db: &Database,
    chat_session_id: &str,
) -> bool {
    if subagent_notifications_enabled(db) {
        return false;
    }
    match db.list_factory_runs_for_session(chat_session_id) {
        Ok(runs) => runs.first().is_some_and(|r| is_subagent_role(r.role_kind)),
        Err(e) => {
            tracing::warn!(
                target: "claudette::factory",
                chat_session_id,
                error = %e,
                "could not check factory session notification policy"
            );
            false
        }
    }
}

/// Whether notifications/sounds for `chat_session_id` should be suppressed.
///
/// Uses the in-memory factory membership fast path so standalone sessions
/// return `false` immediately without opening SQLite.
pub(crate) fn should_suppress_session_notification(db_path: &Path, chat_session_id: &str) -> bool {
    if !super::orchestrator::is_member(super::host::app_runtime(), chat_session_id) {
        return false;
    }
    let Ok(db) = Database::open(db_path) else {
        return false;
    };
    should_suppress_session_notification_in(&db, chat_session_id)
}

/// Whether a turn-completion notification (`Finished` or `Error`) should be
/// suppressed for `chat_session_id`.
///
/// Autonomous lead wake turns pass `quiet_completion = true`, which suppresses
/// clean `Finished` notifications while still letting `Error` notifications
/// through. Subagent turns are suppressed unless the user opted in.
pub(crate) fn should_suppress_completion_notification(
    db_path: &Path,
    chat_session_id: &str,
    is_error: bool,
    quiet_completion: bool,
) -> bool {
    if quiet_completion && !is_error {
        return true;
    }
    should_suppress_session_notification(db_path, chat_session_id)
}

/// Pure helper for testing `should_suppress_completion_notification` against an
/// open DB.
#[cfg(test)]
pub(crate) fn should_suppress_completion_notification_in(
    db: &Database,
    chat_session_id: &str,
    is_error: bool,
    quiet_completion: bool,
) -> bool {
    if quiet_completion && !is_error {
        return true;
    }
    should_suppress_session_notification_in(db, chat_session_id)
}

/// Whether the `SessionStart` sound should be suppressed when spawning a fresh
/// factory worker workspace (before `task.workspace_id` is recorded in DB).
pub(crate) fn should_suppress_worker_workspace_sound(db_path: &Path) -> bool {
    let Ok(db) = Database::open(db_path) else {
        return true;
    };
    !subagent_notifications_enabled(&db)
}

fn should_emit_dedup_in(
    seen: &mut HashMap<(String, String), Instant>,
    factory_id: &str,
    body: &str,
    now: Instant,
    window: Duration,
) -> bool {
    seen.retain(|_, ts| now.saturating_duration_since(*ts) < window);
    let key = (factory_id.to_string(), body.to_string());
    if seen.contains_key(&key) {
        return false;
    }
    seen.insert(key, now);
    true
}

fn claim_owner_notify_slot(factory_id: &str, body: &str) -> bool {
    let mut guard = OWNER_NOTIFY_DEDUP.lock().unwrap_or_else(|e| e.into_inner());
    should_emit_dedup_in(
        &mut guard,
        factory_id,
        body,
        Instant::now(),
        OWNER_NOTIFY_DEDUP_WINDOW,
    )
}

fn one_line(text: &str, max_chars: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut chars = flat.chars();
    let truncated: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        format!("{truncated}…")
    } else {
        truncated
    }
}

/// Fire a high-signal OS notification + sound when a factory opens an owner
/// action (approval request, review cap call, budget hold, lead missing, setup
/// or brief failure). The banner names the factory and the lead workspace.
pub(crate) fn notify_owner_action(
    app: &AppHandle,
    factory_id: &str,
    action_title: &str,
    is_approval: bool,
) {
    let body = one_line(action_title, 180);
    if body.is_empty() || !claim_owner_notify_slot(factory_id, &body) {
        return;
    }
    let Ok(db) = Database::open(&app.db_path) else {
        return;
    };
    let Ok(Some(factory)) = db.get_factory(factory_id) else {
        return;
    };
    let kind = if is_approval {
        NotificationEvent::Plan
    } else {
        NotificationEvent::Ask
    };
    app.emitter.emit(Event::FactoryNotify {
        kind,
        workspace_id: Some(factory.lead_workspace_id),
        title: factory.name,
        body,
    });
}

/// Fire the attention notification a session prompt fires (OS banner,
/// sound, `notification_command`) for a member prompt the lead left
/// unanswered, regardless of [`FACTORY_SUBAGENT_NOTIFICATIONS_KEY`]: the
/// supervisor calls it once per escalated prompt. A plan is a Plan and
/// anything else an Ask, as the session path classifies (`ExitPlanMode`
/// or not).
pub(crate) fn notify_prompt_escalated(app: &AppHandle, workspace_id: &str, kind: &str) {
    app.emitter.emit(Event::FactoryNotify {
        kind: escalation_attention_kind(kind),
        workspace_id: Some(workspace_id.to_string()),
        title: String::new(),
        body: String::new(),
    });
}

fn escalation_attention_kind(kind: &str) -> NotificationEvent {
    match kind {
        "plan" => NotificationEvent::Plan,
        _ => NotificationEvent::Ask,
    }
}

/// Fire a high-signal OS notification + sound when a factory completes.
pub(crate) fn notify_factory_completed(app: &AppHandle, factory_id: &str) {
    const BODY: &str = "Factory completed";
    if !claim_owner_notify_slot(factory_id, BODY) {
        return;
    }
    let Ok(db) = Database::open(&app.db_path) else {
        return;
    };
    let Ok(Some(factory)) = db.get_factory(factory_id) else {
        return;
    };
    app.emitter.emit(Event::FactoryNotify {
        kind: NotificationEvent::Finished,
        workspace_id: Some(factory.lead_workspace_id),
        title: factory.name,
        body: BODY.to_string(),
    });
}

// ----- the shell's per-session suppression -----

/// Sessions whose current turn was sent with `quiet_completion` (an
/// autonomous lead wake): its clean finish is not announced.
static QUIET: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Mutex::default);

/// Record whether the turn about to start in `chat_session_id` is quiet.
pub(crate) fn set_quiet_completion(chat_session_id: &str, quiet: bool) {
    let mut q = QUIET.lock().unwrap_or_else(|e| e.into_inner());
    if quiet {
        q.insert(chat_session_id.to_string());
    } else {
        q.remove(chat_session_id);
    }
}

fn take_quiet(chat_session_id: &str) -> bool {
    QUIET
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(chat_session_id)
}

/// Whether the shell drops the notification a session event calls for: a
/// prompt (`finished = None`) or a turn end (`Some(is_error)`). A factory
/// subagent's are dropped unless the owner opted in, and a quiet lead
/// wake's clean finish is. Ordinary sessions answer from memory.
pub(crate) fn suppress_session_event(chat_session_id: &str, finished: Option<bool>) -> bool {
    let quiet = finished.is_some() && take_quiet(chat_session_id);
    let Some(db_path) = super::db_path() else {
        return false;
    };
    match finished {
        Some(is_error) => {
            should_suppress_completion_notification(&db_path, chat_session_id, is_error, quiet)
        }
        None => should_suppress_session_notification(&db_path, chat_session_id),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use claudette::factory::lead::{NewLeadRun, create_factory_with_lead};
    use claudette::factory::runs::{PlanRun, RunOutcome, mark_running, plan_run, settle_run};
    use claudette::factory::state::{NewFactory, NewTask, create_task};
    use claudette::model::{
        AgentStatus, Recipe, RecipeAgent, RecipeRole, Repository, Workspace, WorkspaceStatus,
    };

    fn test_recipe() -> Recipe {
        Recipe {
            roles: [
                RoleKind::Lead,
                RoleKind::Implement,
                RoleKind::Fix,
                RoleKind::Review,
                RoleKind::MergeReview,
            ]
            .into_iter()
            .map(|kind| RecipeRole {
                id: format!("role-{kind}"),
                kind,
                agents: vec![RecipeAgent::default()],
                permission: "full".into(),
                ..Default::default()
            })
            .collect(),
            guidance: String::new(),
        }
    }

    fn seed_db() -> (Database, String, String, String, String) {
        let db = Database::open_in_memory().unwrap();
        let repo = Repository {
            id: "r1".into(),
            path: "/tmp/repo".into(),
            name: "repo".into(),
            path_slug: "repo".into(),
            icon: None,
            created_at: String::new(),
            setup_script: None,
            custom_instructions: None,
            sort_order: 0,
            branch_rename_preferences: None,
            setup_script_auto_run: false,
            archive_script: None,
            archive_script_auto_run: false,
            base_branch: Some("main".into()),
            default_remote: None,
            required_inputs: None,
            path_valid: true,
        };
        db.insert_repository(&repo).unwrap();
        for (id, name) in [
            ("ws-lead", "lead"),
            ("ws-worker", "worker"),
            ("ws-plain", "plain"),
        ] {
            db.insert_workspace(&Workspace {
                id: id.into(),
                repository_id: "r1".into(),
                name: name.into(),
                branch_name: format!("b/{name}"),
                worktree_path: Some(format!("/tmp/{name}")),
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
        }
        let lead_session = db
            .default_session_id_for_workspace("ws-lead")
            .unwrap()
            .unwrap();
        let worker_session = db
            .default_session_id_for_workspace("ws-worker")
            .unwrap()
            .unwrap();
        let plain_session = db
            .default_session_id_for_workspace("ws-plain")
            .unwrap()
            .unwrap();

        let (factory, _lead_run) = create_factory_with_lead(
            &db,
            NewFactory {
                repository_id: "r1".into(),
                lead_workspace_id: "ws-lead".into(),
                lead_session_id: Some(lead_session.clone()),
                name: "Test Factory".into(),
                goal: "Ship".into(),
                recipe: test_recipe(),
                permissions: Default::default(),
                max_workers: 4,
                budget_usd: None,
                delivery_mode: None,
                integration_branch: None,
            },
            vec![],
            NewLeadRun {
                role_id: "role-lead".into(),
                agent: RecipeAgent::default(),
                permission: "full".into(),
                chat_session_id: lead_session.clone(),
                choice_reason: None,
            },
        )
        .unwrap();

        (db, factory.id, lead_session, worker_session, plain_session)
    }

    fn bind_run_on_task(
        db: &Database,
        factory_id: &str,
        task_id: &str,
        role_kind: RoleKind,
        ws_id: &str,
        session_id: &str,
    ) -> String {
        let planned = plan_run(
            db,
            PlanRun {
                factory_id: factory_id.into(),
                task_id: Some(task_id.into()),
                role_kind,
                role_id: format!("role-{role_kind}"),
                agent: RecipeAgent::default(),
                permission: Some("full".into()),
                deadline_at: None,
                choice_reason: None,
                parent_run_id: None,
                case_insensitive_paths: false,
            },
        )
        .unwrap();
        mark_running(db, &planned.id, ws_id, session_id).unwrap();
        planned.id
    }

    #[test]
    fn subagent_notifications_default_off_and_respect_setting() {
        let db = Database::open_in_memory().unwrap();
        assert!(!subagent_notifications_enabled(&db));

        db.set_app_setting(FACTORY_SUBAGENT_NOTIFICATIONS_KEY, "false")
            .unwrap();
        assert!(!subagent_notifications_enabled(&db));

        db.set_app_setting(FACTORY_SUBAGENT_NOTIFICATIONS_KEY, "true")
            .unwrap();
        assert!(subagent_notifications_enabled(&db));
    }

    #[test]
    fn suppresses_all_subagent_roles_but_not_lead_or_standalone() {
        let (db, factory_id, lead_session, worker_session, plain_session) = seed_db();

        // Lead and standalone are never suppressed.
        assert!(!should_suppress_session_notification_in(&db, &lead_session));
        assert!(!should_suppress_session_notification_in(
            &db,
            &plain_session
        ));

        let task = create_task(
            &db,
            NewTask {
                factory_id: factory_id.clone(),
                title: "Ship feature".into(),
                ..Default::default()
            },
        )
        .unwrap();

        // Implement worker is suppressed while running AND after settling (ProcessExited race).
        let run_id = bind_run_on_task(
            &db,
            &factory_id,
            &task.id,
            RoleKind::Implement,
            "ws-worker",
            &worker_session,
        );
        assert!(should_suppress_session_notification_in(
            &db,
            &worker_session
        ));
        settle_run(
            &db,
            &run_id,
            RunOutcome::Failed {
                error: "boom".into(),
            },
        )
        .unwrap();
        assert!(
            should_suppress_session_notification_in(&db, &worker_session),
            "just-settled subagent session stays suppressed on ProcessExited"
        );

        // Fix, Review, and MergeReview roles are all suppressed too.
        for role_kind in [RoleKind::Fix, RoleKind::Review, RoleKind::MergeReview] {
            let tab = db.create_chat_session("ws-worker").unwrap();
            let rid = bind_run_on_task(&db, &factory_id, &task.id, role_kind, "ws-worker", &tab.id);
            assert!(
                should_suppress_session_notification_in(&db, &tab.id),
                "{role_kind} should be suppressed by default"
            );
            settle_run(&db, &rid, RunOutcome::Stopped { reason: None }).unwrap();
        }

        // Enabling the setting lifts suppression for subagents.
        db.set_app_setting(FACTORY_SUBAGENT_NOTIFICATIONS_KEY, "true")
            .unwrap();
        assert!(!should_suppress_session_notification_in(
            &db,
            &worker_session
        ));
    }

    #[test]
    fn quiet_completion_suppresses_lead_success_but_keeps_lead_errors() {
        let (db, _factory_id, lead_session, _worker_session, _plain_session) = seed_db();

        // Human-typed lead message (`quiet_completion = false`): notifies on both success and error.
        assert!(!should_suppress_completion_notification_in(
            &db,
            &lead_session,
            false,
            false
        ));
        assert!(!should_suppress_completion_notification_in(
            &db,
            &lead_session,
            true,
            false
        ));

        // Autonomous lead wake (`quiet_completion = true`): suppresses clean Finished, keeps Error!
        assert!(should_suppress_completion_notification_in(
            &db,
            &lead_session,
            false,
            true
        ));
        assert!(!should_suppress_completion_notification_in(
            &db,
            &lead_session,
            true,
            true
        ));
    }

    #[test]
    fn worker_workspace_sound_suppressed_by_default_and_honors_opt_in() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("claudette.db");
        let db = Database::open(&db_path).unwrap();
        assert!(should_suppress_worker_workspace_sound(&db_path));

        db.set_app_setting(FACTORY_SUBAGENT_NOTIFICATIONS_KEY, "true")
            .unwrap();
        assert!(!should_suppress_worker_workspace_sound(&db_path));
    }

    /// The escalation notifier consults no suppression helper, so it fires
    /// whatever `factory_subagent_notifications` says.
    #[test]
    fn an_escalated_prompt_notifies_whatever_the_subagent_setting() {
        let src = include_str!("notifications.rs");
        let start = src.find("pub(crate) fn notify_prompt_escalated(").unwrap();
        let body = &src[start..start + src[start..].find("\n}\n").unwrap()];
        assert!(body.contains("Event::FactoryNotify"), "{body}");
        for helper in [
            "should_suppress",
            "subagent_notifications_enabled",
            "FACTORY_SUBAGENT_NOTIFICATIONS_KEY",
        ] {
            assert!(!body.contains(helper), "{helper} in {body}");
        }
    }

    #[test]
    fn an_escalated_plan_rings_as_a_plan_and_anything_else_as_a_question() {
        use NotificationEvent as AttentionKind;
        assert_eq!(escalation_attention_kind("plan"), AttentionKind::Plan);
        for kind in ["question", "approval", "prompt", ""] {
            assert_eq!(
                escalation_attention_kind(kind),
                AttentionKind::Ask,
                "{kind}"
            );
        }
    }

    #[test]
    fn owner_notification_dedup_suppresses_rapid_duplicates_only() {
        let mut seen = HashMap::new();
        let t0 = Instant::now();
        let window = Duration::from_secs(5);

        assert!(should_emit_dedup_in(
            &mut seen,
            "f1",
            "Approve task",
            t0,
            window
        ));
        assert!(!should_emit_dedup_in(
            &mut seen,
            "f1",
            "Approve task",
            t0 + Duration::from_secs(2),
            window
        ));
        assert!(should_emit_dedup_in(
            &mut seen,
            "f1",
            "Different action",
            t0 + Duration::from_secs(2),
            window
        ));
        assert!(should_emit_dedup_in(
            &mut seen,
            "f1",
            "Approve task",
            t0 + Duration::from_secs(6),
            window
        ));
    }
}
