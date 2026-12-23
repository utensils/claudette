use super::*;
use crate::backend::lifecycle::{LifecycleCmd, LifecycleUpdate};
use crate::backend::{Command, PrSummary};
use crate::state::tests_support::workspace;

fn setup() -> AppState {
    let mut s = AppState::default();
    s.workspaces.push(workspace("ws"));
    s.workspaces.push(workspace("other"));
    s.selected_workspace = Some("ws".into());
    s.view = View::Workspace;
    s
}

fn cmds(s: &mut AppState) -> Vec<LifecycleCmd> {
    std::mem::take(&mut s.outbox)
        .into_iter()
        .filter_map(|c| match c {
            Command::Lifecycle(l) => Some(l),
            _ => None,
        })
        .collect()
}

/// `Archive` for a repository with no archive script: the preflight
/// answers "none" and the optimistic archive goes ahead.
fn archive(s: &mut AppState, id: &str) {
    apply(s, WsAction::Archive(id.into()));
    crate::guards::apply_update(
        s,
        crate::backend::guards::GuardUpdate::ArchiveScript {
            workspace_id: id.into(),
            result: Ok(None),
        },
    );
}

fn ws<'a>(s: &'a AppState, id: &str) -> &'a Workspace {
    s.workspace(id).expect("row")
}

#[test]
fn sleep_is_optimistic_deselects_and_rolls_back_on_refusal() {
    let mut s = setup();
    apply(&mut s, WsAction::Sleep("ws".into()));
    assert!(ws(&s, "ws").sleeping);
    assert_eq!(s.selected_workspace, None);
    assert_eq!(s.view, View::Dashboard);
    assert!(matches!(
        cmds(&mut s).as_slice(),
        [LifecycleCmd::Sleep { workspace_id }] if workspace_id == "ws"
    ));
    // A second click while in flight sends nothing.
    apply(&mut s, WsAction::Sleep("ws".into()));
    assert!(cmds(&mut s).is_empty());

    apply_update(
        &mut s,
        LifecycleUpdate::Slept {
            workspace_id: "ws".into(),
            result: Err("Only active workspaces can sleep".into()),
        },
    );
    assert!(!ws(&s, "ws").sleeping, "rolled back");
    assert_eq!(s.selected_workspace.as_deref(), Some("ws"), "reselected");
    assert!(!s.ws_ops.in_flight("ws"));
    assert!(!s.toasts.is_empty());
}

#[test]
fn sleep_success_keeps_the_flag_and_wake_failure_restores_it() {
    let mut s = setup();
    apply(&mut s, WsAction::Sleep("other".into()));
    // Sleeping an unselected row leaves the selection alone.
    assert_eq!(s.selected_workspace.as_deref(), Some("ws"));
    apply_update(
        &mut s,
        LifecycleUpdate::Slept {
            workspace_id: "other".into(),
            result: Ok(()),
        },
    );
    assert!(ws(&s, "other").sleeping);
    assert!(!s.ws_ops.in_flight("other"));

    apply(&mut s, WsAction::Wake("other".into()));
    assert!(!ws(&s, "other").sleeping);
    assert!(matches!(
        cmds(&mut s).last(),
        Some(LifecycleCmd::Wake { .. })
    ));
    apply_update(
        &mut s,
        LifecycleUpdate::Woke {
            workspace_id: "other".into(),
            result: Err("db locked".into()),
        },
    );
    assert!(ws(&s, "other").sleeping);
}

#[test]
fn rename_submits_trimmed_changes_only_and_applies_on_success() {
    let mut s = setup();
    apply(&mut s, WsAction::StartRename("ws".into()));
    assert_eq!(s.ws_ops.renaming.as_ref().unwrap().draft, "ws");
    // Unchanged: closes without a command.
    apply(&mut s, WsAction::SubmitRename);
    assert!(s.ws_ops.renaming.is_none());
    assert!(cmds(&mut s).is_empty());

    apply(&mut s, WsAction::StartRename("ws".into()));
    s.ws_ops.renaming.as_mut().unwrap().draft = "  fresh-name ".into();
    apply(&mut s, WsAction::SubmitRename);
    assert!(matches!(
        cmds(&mut s).as_slice(),
        [LifecycleCmd::Rename { workspace_id, name }] if workspace_id == "ws" && name == "fresh-name"
    ));
    // Not optimistic: the name changes when the backend agrees.
    assert_eq!(ws(&s, "ws").name, "ws");
    apply_update(
        &mut s,
        LifecycleUpdate::Renamed {
            workspace_id: "ws".into(),
            result: Ok("fresh-name".into()),
        },
    );
    assert_eq!(ws(&s, "ws").name, "fresh-name");

    apply_update(
        &mut s,
        LifecycleUpdate::Renamed {
            workspace_id: "ws".into(),
            result: Err("taken".into()),
        },
    );
    assert_eq!(ws(&s, "ws").name, "fresh-name");
    assert!(!s.toasts.is_empty());

    apply(&mut s, WsAction::StartRename("ws".into()));
    apply(&mut s, WsAction::CancelRename);
    assert!(s.ws_ops.renaming.is_none());
}

#[test]
fn archive_is_optimistic_and_rolls_back_with_the_old_row() {
    let mut s = setup();
    s.pr.insert(
        "ws".into(),
        PrSummary {
            number: Some(1),
            ..PrSummary::default()
        },
    );
    archive(&mut s, "ws");
    let row = ws(&s, "ws");
    assert_eq!(row.status, WorkspaceStatus::Archived);
    assert!(row.worktree_path.is_none());
    assert_eq!(s.selected_workspace, None);
    assert!(matches!(
        cmds(&mut s).as_slice(),
        [LifecycleCmd::Archive { workspace_id, script: ScriptChoice::AutoRunOnly, remember_auto_run: false, require_idle: false }]
            if workspace_id == "ws"
    ));

    apply_update(
        &mut s,
        LifecycleUpdate::Archived {
            workspace_id: "ws".into(),
            result: Err("leads an active factory".into()),
        },
    );
    let row = ws(&s, "ws");
    assert_eq!(row.status, WorkspaceStatus::Active);
    assert_eq!(row.worktree_path.as_deref(), Some("/tmp/x"));
    assert_eq!(s.selected_workspace.as_deref(), Some("ws"));
    assert!(!s.toasts.is_empty());
}

#[test]
fn archive_success_keeps_or_drops_the_row() {
    let mut s = setup();
    archive(&mut s, "ws");
    apply_update(
        &mut s,
        LifecycleUpdate::Archived {
            workspace_id: "ws".into(),
            result: Ok(false),
        },
    );
    assert_eq!(ws(&s, "ws").status, WorkspaceStatus::Archived);
    assert!(!s.ws_ops.in_flight("ws"));
    // Archiving an archived row is a no-op.
    cmds(&mut s);
    archive(&mut s, "ws");
    assert!(cmds(&mut s).is_empty());

    // "Delete branch on archive": the row is gone for good.
    archive(&mut s, "other");
    apply_update(
        &mut s,
        LifecycleUpdate::Archived {
            workspace_id: "other".into(),
            result: Ok(true),
        },
    );
    assert!(s.workspace("other").is_none());
}

#[test]
fn delete_goes_through_the_confirm_and_removes_on_success() {
    let mut s = setup();
    s.unseen_done.insert("ws".into());
    apply(&mut s, WsAction::AskDelete("ws".into()));
    let confirm = s.confirm.clone().expect("confirm dialog");
    assert!(confirm.danger);
    assert_eq!(confirm.title, "Delete workspace");
    assert!(confirm.body.contains("ws") && !confirm.body.contains("<strong>"));
    assert!(matches!(
        &confirm.action,
        Action::Workspace(WsAction::Delete(id)) if id == "ws"
    ));
    // Nothing is sent until confirmed.
    assert!(cmds(&mut s).is_empty());

    apply(&mut s, WsAction::Delete("ws".into()));
    assert!(matches!(
        cmds(&mut s).as_slice(),
        [LifecycleCmd::Delete { workspace_id }] if workspace_id == "ws"
    ));
    assert!(s.workspace("ws").is_some(), "not optimistic");

    apply_update(
        &mut s,
        LifecycleUpdate::Deleted {
            workspace_id: "other".into(),
            result: Err("refused".into()),
        },
    );
    assert!(s.workspace("other").is_some());
    assert!(!s.toasts.is_empty());

    apply_update(
        &mut s,
        LifecycleUpdate::Deleted {
            workspace_id: "ws".into(),
            result: Ok(()),
        },
    );
    assert!(s.workspace("ws").is_none());
    assert_eq!(s.selected_workspace, None);
    assert!(!s.unseen_done.contains("ws"));
}

#[test]
fn hook_changes_reconcile_rows_from_elsewhere() {
    let mut s = setup();
    apply_update(
        &mut s,
        LifecycleUpdate::Changed {
            workspace_id: "other".into(),
            kind: WorkspaceChangeKind::Archived,
        },
    );
    assert_eq!(ws(&s, "other").status, WorkspaceStatus::Archived);
    apply_update(
        &mut s,
        LifecycleUpdate::Changed {
            workspace_id: "ws".into(),
            kind: WorkspaceChangeKind::Deleted,
        },
    );
    assert!(s.workspace("ws").is_none());
    assert_eq!(s.selected_workspace, None);
    // Sleep / rename notifications carry no row data: nothing changes.
    apply_update(
        &mut s,
        LifecycleUpdate::Changed {
            workspace_id: "other".into(),
            kind: WorkspaceChangeKind::Renamed,
        },
    );
    assert_eq!(ws(&s, "other").name, "other");
}

#[test]
fn selecting_an_archive_refreshes_chat_without_opening_the_dead_worktree() {
    use crate::state::tests_support::session;
    let mut s = setup();
    s.sessions.insert("ws".into(), vec![session("chat", "ws")]);
    s.active_session.insert("ws".into(), "chat".into());
    s.transcripts.entry("chat".into()).or_default().loaded = true;
    s.panes.insert(
        "ws".into(),
        crate::state::Pane::File {
            path: "left-behind.rs".into(),
        },
    );
    apply_update(
        &mut s,
        LifecycleUpdate::Changed {
            workspace_id: "ws".into(),
            kind: WorkspaceChangeKind::Archived,
        },
    );
    s.outbox.clear();
    s.select_workspace("ws");
    assert!(matches!(s.pane("ws"), crate::state::Pane::Chat));
    assert!(s.outbox.iter().any(
        |c| matches!(c, Command::LoadMessages { chat_session_id, .. } if chat_session_id=="chat")
    ));
    assert!(!s.outbox.iter().any(|c| matches!(
        c,
        Command::LoadTerminalTabs { .. } | Command::LoadSlashCommands { .. }
    )));
    s.actions.clear();
    for cmd in [
        crate::keymap::ShellCmd::NewTab,
        crate::keymap::ShellCmd::NewTerminalTab,
        crate::keymap::ShellCmd::CloseTab,
    ] {
        crate::os::run_shell(&mut s, cmd, 13.);
    }
    assert!(s.actions.is_empty());
}

#[test]
fn restore_is_single_flight_and_reloads_the_selected_checkout_on_success() {
    use crate::backend::Event;
    let mut s = setup();
    s.workspaces[0].status = WorkspaceStatus::Archived;
    s.request_restore("ws".into());
    s.request_restore("ws".into());
    assert!(
        matches!(s.outbox.as_slice(), [Command::RestoreWorkspace { workspace_id }] if workspace_id=="ws")
    );
    s.apply_event(Event::WorkspaceRestoreFailed("ws".into()));
    assert!(!s.ws_ops.in_flight("ws"));
    assert!(s.is_archived("ws"));
    s.outbox.clear();
    s.request_restore("ws".into());
    assert!(s.ws_ops.in_flight("ws"));
    s.apply_event(Event::WorkspaceRestored(Box::new(workspace("ws"))));
    assert!(!s.ws_ops.in_flight("ws"));
    assert!(!s.is_archived("ws"));
    assert!(
        s.outbox
            .iter()
            .any(|c| matches!(c, Command::LoadTerminalTabs { .. }))
    );
}

#[test]
fn restore_reuses_the_restore_command_and_mark_unread_flags_done() {
    let mut s = setup();
    apply(&mut s, WsAction::Restore("ws".into()));
    assert!(matches!(
        s.actions.as_slice(),
        [Action::RestoreWorkspace(id)] if id == "ws"
    ));
    apply(&mut s, WsAction::MarkUnread("other".into()));
    assert!(s.unseen_done.contains("other"));
}

#[test]
fn selecting_a_sleeping_workspace_wakes_it() {
    let mut s = setup();
    s.workspaces[1].sleeping = true;
    s.select_workspace("other");
    assert!(!ws(&s, "other").sleeping);
    assert!(
        cmds(&mut s)
            .iter()
            .any(|c| matches!(c, LifecycleCmd::Wake { workspace_id } if workspace_id == "other"))
    );
    // An awake workspace sends nothing.
    s.select_workspace("ws");
    assert!(
        !cmds(&mut s)
            .iter()
            .any(|c| matches!(c, LifecycleCmd::Wake { .. }))
    );
}
