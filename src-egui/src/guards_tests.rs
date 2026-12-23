use super::*;
use crate::backend::guards::ScriptSource;
use crate::backend::lifecycle::LifecycleCmd;
use crate::editor::Doc;
use crate::state::LiveTurn;
use crate::state::tests_support::{repository, workspace};

fn setup() -> AppState {
    let mut s = AppState::default();
    s.workspaces.push(workspace("ws"));
    s.workspaces.push(workspace("other"));
    s
}

/// An open buffer, edited (`dirty`) or not.
fn doc(s: &mut AppState, ws: &str, path: &str, dirty: bool) {
    let mut d = Doc::new(ws, path);
    d.load("one\n");
    if dirty {
        d.content_id += 1;
    }
    s.docs.insert((ws.to_string(), path.to_string()), d);
}

fn guard_cmds(s: &mut AppState) -> Vec<GuardCmd> {
    std::mem::take(&mut s.outbox)
        .into_iter()
        .filter_map(|c| match c {
            Command::Guard(g) => Some(g),
            _ => None,
        })
        .collect()
}

fn archive_cmds(s: &mut AppState) -> Vec<(String, ScriptChoice, bool)> {
    std::mem::take(&mut s.outbox)
        .into_iter()
        .filter_map(|c| match c {
            Command::Lifecycle(LifecycleCmd::Archive {
                workspace_id,
                script,
                remember_auto_run,
                ..
            }) => Some((workspace_id, script, remember_auto_run)),
            _ => None,
        })
        .collect()
}

fn script(auto_run: bool) -> ArchiveScript {
    ArchiveScript {
        repo_id: "r".into(),
        script: "make clean".into(),
        source: ScriptSource::Settings,
        auto_run,
    }
}

#[test]
fn quit_body_counts_running_agents_and_unsaved_files() {
    assert_eq!(quit_body(0, 0), None);
    assert_eq!(
        quit_body(1, 0).unwrap(),
        "1 agent is still running. Quitting stops the running agents and discards unsaved edits."
    );
    assert_eq!(
        quit_body(2, 3).unwrap(),
        "2 agents are still running and 3 files have unsaved changes. Quitting stops the running agents and discards unsaved edits."
    );
    assert!(
        quit_body(0, 1)
            .unwrap()
            .starts_with("1 file has unsaved changes.")
    );
}

#[test]
fn unsaved_paths_lists_only_dirty_buffers() {
    let mut s = setup();
    doc(&mut s, "ws", "b.rs", true);
    doc(&mut s, "ws", "a.rs", true);
    doc(&mut s, "ws", "clean.rs", false);
    doc(&mut s, "other", "c.rs", true);
    assert_eq!(unsaved_paths(&s, Some("ws")), ["a.rs", "b.rs"]);
    assert_eq!(unsaved_paths(&s, None).len(), 3);
}

#[test]
fn close_request_goes_through_when_nothing_would_be_lost() {
    let mut s = setup();
    doc(&mut s, "ws", "clean.rs", false);
    // Linux / Windows: the close quits.
    assert!(matches!(close_decision(&s, false), CloseDecision::Proceed));
    assert!(s.confirm.is_none());
    // On this host, `on_close_requested` follows the platform rule.
    let ctx = egui::Context::default();
    assert_eq!(on_close_requested(&ctx, &mut s), !cfg!(target_os = "macos"));
}

#[test]
fn macos_close_hides_until_an_explicit_quit() {
    let mut s = setup();
    // The red button / ⌘W hide the window, even with agents running: they
    // keep running in the background.
    assert!(matches!(close_decision(&s, true), CloseDecision::Hide));
    s.live.insert("cs".into(), LiveTurn::new("ws".into()));
    assert!(matches!(close_decision(&s, true), CloseDecision::Hide));
    assert!(s.confirm.is_none(), "hiding never asks");
    // ⌘Q / tray Quit: `OsAction::Quit` guards first, then confirms.
    let ctx = egui::Context::default();
    crate::os::apply(&ctx, &mut s, crate::os::OsAction::Quit);
    assert!(!s.guards.quit_confirmed, "a running agent asks first");
    assert!(s.confirm.is_some());
    s.confirm = None;
    s.live.clear();
    crate::os::apply(&ctx, &mut s, crate::os::OsAction::Quit);
    assert!(s.guards.quit_confirmed, "nothing to guard: quit at once");
    assert!(matches!(close_decision(&s, true), CloseDecision::Proceed));
}

#[test]
fn close_request_is_cancelled_and_asks_while_work_would_be_lost() {
    let mut s = setup();
    s.live.insert("cs".into(), LiveTurn::new("ws".into()));
    doc(&mut s, "ws", "a.rs", true);
    let CloseDecision::Ask(c) = close_decision(&s, false) else {
        panic!("the close asks first");
    };
    assert_eq!(c.title, "Quit Claudette");
    assert_eq!(c.confirm, "Quit anyway");
    assert!(c.body.contains("1 agent is still running"));
    assert!(c.body.contains("1 file has unsaved changes"));
    assert!(matches!(
        c.action,
        Action::Os(crate::os::OsAction::QuitConfirmed)
    ));
    // `on_close_requested` cancels and shows it (Linux / Windows; macOS
    // hides instead, `macos_close_hides_until_an_explicit_quit`).
    if !cfg!(target_os = "macos") {
        let ctx = egui::Context::default();
        assert!(!on_close_requested(&ctx, &mut s));
        assert_eq!(
            s.confirm.as_ref().map(|c| c.title.as_str()),
            Some("Quit Claudette")
        );
    }
    // After "Quit anyway" the next close request is let through.
    s.guards.quit_confirmed = true;
    assert!(matches!(close_decision(&s, false), CloseDecision::Proceed));
    assert!(matches!(close_decision(&s, true), CloseDecision::Proceed));
    let ctx = egui::Context::default();
    assert!(on_close_requested(&ctx, &mut s));
}

#[test]
fn ask_delete_runs_the_preflight_and_refreshes_the_confirmation() {
    let mut s = setup();
    doc(&mut s, "ws", "a.rs", true);
    ask_delete(&mut s, "ws");
    assert!(matches!(
        guard_cmds(&mut s).as_slice(),
        [GuardCmd::DeleteLoss { workspace_id }] if workspace_id == "ws"
    ));
    let body = s.confirm.as_ref().unwrap().body.clone();
    assert!(body.contains(t("modals", "delete_workspace_checking")));
    assert!(body.contains("1 unsaved file in the editor"));

    apply_update(
        &mut s,
        GuardUpdate::DeleteLoss {
            workspace_id: "ws".into(),
            result: Ok(DeletionLoss {
                commits: 2,
                uncommitted_files: 1,
            }),
        },
    );
    let c = s.confirm.as_ref().unwrap();
    assert!(c.body.contains(t("modals", "delete_workspace_loss_label")));
    assert!(c.body.contains(&format!(
        "• 2 {}",
        t("modals", "delete_workspace_loss_commits_plural")
    )));
    assert!(c.body.contains(&format!(
        "• 1 {}",
        t("modals", "delete_workspace_loss_files_singular")
    )));
    assert!(matches!(&c.action, Action::Workspace(WsAction::Delete(id)) if id == "ws"));
}

#[test]
fn delete_body_says_nothing_is_lost_for_a_clean_workspace() {
    let clean = delete_body(
        "ws",
        LossState::Ready(DeletionLoss {
            commits: 0,
            uncommitted_files: 0,
        }),
        0,
    );
    assert!(clean.contains(t("modals", "delete_workspace_loss_none")));
    assert!(!clean.contains("<strong>"));
    // A failed preflight shows only the warning.
    let unknown = delete_body("ws", LossState::Unknown, 0);
    assert!(!unknown.contains('\n'));
}

#[test]
fn ask_delete_skips_the_preflight_for_archived_workspaces() {
    let mut s = setup();
    s.workspaces[0].status = claudette::model::WorkspaceStatus::Archived;
    ask_delete(&mut s, "ws");
    assert!(guard_cmds(&mut s).is_empty());
    assert!(s.confirm.is_some());
    // A late answer for a different confirmation leaves it alone.
    s.confirm.as_mut().unwrap().action = Action::Workspace(WsAction::Delete("other".into()));
    let before = s.confirm.as_ref().unwrap().body.clone();
    apply_update(
        &mut s,
        GuardUpdate::DeleteLoss {
            workspace_id: "ws".into(),
            result: Ok(DeletionLoss {
                commits: 5,
                uncommitted_files: 0,
            }),
        },
    );
    assert_eq!(s.confirm.as_ref().unwrap().body, before);
}

#[test]
fn archive_asks_about_unsaved_buffers_first() {
    let mut s = setup();
    doc(&mut s, "ws", "a.rs", true);
    let c = unsaved_archive_confirm(&s, "ws").expect("confirm");
    assert!(c.body.contains("a.rs"));
    assert!(matches!(&c.action, Action::Workspace(WsAction::ArchiveConfirmed(id)) if id == "ws"));
    assert!(unsaved_archive_confirm(&s, "other").is_none());
}

#[test]
fn archive_script_that_is_not_auto_run_asks_for_consent() {
    let mut s = setup();
    start_archive_preflight(&mut s, "ws");
    // A second click while the preflight runs sends nothing more.
    start_archive_preflight(&mut s, "ws");
    assert_eq!(guard_cmds(&mut s).len(), 1);
    apply_update(
        &mut s,
        GuardUpdate::ArchiveScript {
            workspace_id: "ws".into(),
            result: Ok(Some(script(false))),
        },
    );
    assert!(
        archive_cmds(&mut s).is_empty(),
        "nothing runs before consent"
    );
    let consent = s.guards.archive_consent.clone().expect("consent modal");
    assert_eq!(consent.script.script, "make clean");

    // Cancel: nothing archived.
    apply(&mut s, GuardAction::ArchiveCancel);
    assert!(s.guards.archive_consent.is_none());
    assert!(archive_cmds(&mut s).is_empty());
}

#[test]
fn archive_consent_run_remembers_always_run_and_skip_does_not() {
    for (action, always, expect) in [
        (GuardAction::ArchiveRun, true, (ScriptChoice::Run, true)),
        (GuardAction::ArchiveSkip, true, (ScriptChoice::Skip, false)),
        (GuardAction::ArchiveRun, false, (ScriptChoice::Run, false)),
    ] {
        let mut s = setup();
        s.repos.push(repository("r"));
        s.guards.archive_consent = Some(ArchiveConsent {
            workspace_id: "ws".into(),
            script: script(false),
            always_run: always,
        });
        apply(&mut s, action);
        assert_eq!(
            archive_cmds(&mut s),
            [("ws".to_string(), expect.0, expect.1)]
        );
        // The UI copy of the flag follows what the backend will store.
        assert_eq!(s.repos[0].archive_script_auto_run, expect.1);
    }
}

#[test]
fn archive_without_a_consent_need_goes_straight_through() {
    for (result, expect) in [
        (Ok(Some(script(true))), ScriptChoice::Run),
        (Ok(None), ScriptChoice::AutoRunOnly),
        (Err("boom".to_string()), ScriptChoice::AutoRunOnly),
    ] {
        let mut s = setup();
        let failed = result.is_err();
        start_archive_preflight(&mut s, "ws");
        guard_cmds(&mut s);
        apply_update(
            &mut s,
            GuardUpdate::ArchiveScript {
                workspace_id: "ws".into(),
                result,
            },
        );
        assert_eq!(archive_cmds(&mut s), [("ws".to_string(), expect, false)]);
        assert_eq!(!s.toasts.is_empty(), failed);
    }
}

#[test]
fn stale_archive_preflight_answers_are_ignored() {
    let mut s = setup();
    apply_update(
        &mut s,
        GuardUpdate::ArchiveScript {
            workspace_id: "ws".into(),
            result: Ok(None),
        },
    );
    assert!(archive_cmds(&mut s).is_empty());
}

#[test]
fn conflict_actions_overwrite_reload_or_cancel() {
    let mut s = setup();
    doc(&mut s, "ws", "a.rs", true);
    let conflict = SaveConflict {
        workspace_id: "ws".into(),
        path: "a.rs".into(),
        deleted: false,
    };
    s.guards.conflict = Some(conflict.clone());
    apply(&mut s, GuardAction::ConflictOverwrite);
    assert!(s.guards.conflict.is_none());
    assert!(matches!(
        s.outbox.as_slice(),
        [Command::WriteFile { expected: None, path, .. }] if path == "a.rs"
    ));
    s.outbox.clear();
    s.docs
        .get_mut(&("ws".into(), "a.rs".into()))
        .unwrap()
        .saving = None;

    s.guards.conflict = Some(conflict.clone());
    apply(&mut s, GuardAction::ConflictReload);
    assert!(matches!(
        s.outbox.as_slice(),
        [Command::ReadFile { path, .. }] if path == "a.rs"
    ));
    s.outbox.clear();

    s.guards.conflict = Some(conflict);
    apply(&mut s, GuardAction::ConflictCancel);
    assert!(s.guards.conflict.is_none());
    assert!(s.outbox.is_empty());
}

#[test]
fn forget_workspace_drops_its_guard_state() {
    let mut s = setup();
    s.guards
        .delete_loss
        .insert("ws".into(), LossState::Checking);
    s.guards.archive_consent = Some(ArchiveConsent {
        workspace_id: "ws".into(),
        script: script(false),
        always_run: false,
    });
    s.guards.conflict = Some(SaveConflict {
        workspace_id: "other".into(),
        path: "x".into(),
        deleted: true,
    });
    forget_workspace(&mut s, "ws");
    assert!(s.guards.delete_loss.is_empty());
    assert!(s.guards.archive_consent.is_none());
    assert!(
        s.guards.conflict.is_some(),
        "another workspace's conflict stays"
    );
}

#[test]
fn a_tray_icon_keeps_running_agents_alive_behind_a_closed_window() {
    let mut s = setup();
    s.os.tray_installed = true;
    assert!(matches!(close_decision(&s, false), CloseDecision::Proceed));
    s.live.insert("cs".into(), LiveTurn::new("ws".into()));
    assert!(matches!(close_decision(&s, false), CloseDecision::Hide));
    s.os.tray_installed = false;
    assert!(matches!(close_decision(&s, false), CloseDecision::Ask(_)));
}
