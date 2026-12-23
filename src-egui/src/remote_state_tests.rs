use serde_json::json;

use super::*;
use crate::backend::{Event, PromptInfo, PromptKind};
use crate::keymap::ShellCmd;
use crate::state::Action;
use crate::state::tests_support::session;
use crate::terminal::TermAction;
use crate::terminal::pane_tree::SplitDirection;
use crate::workspace_ops::WsAction;

const MAC: &str = "mac";

fn data() -> Value {
    json!({
        "repositories": [{"id": "r", "name": "repo", "path": "/x"}],
        "workspaces": [
            {"id": "w", "repository_id": "r", "name": "same", "branch_name": "main",
             "worktree_path": "/remote/w", "status": "Active", "agent_status": "Running",
             "status_line": "", "created_at": ""},
            {"broken": true}],
        "default_branches": {"r": "origin/dev"},
    })
}

fn id(raw: &str) -> String {
    ids::tag(MAC, raw)
}

/// A local workspace and a paired one with the same id and name.
fn paired() -> AppState {
    let mut s = AppState::default();
    s.workspaces
        .push(crate::state::tests_support::workspace("w"));
    s.remote.active.insert(MAC.into());
    connected(&mut s, MAC, &data());
    s.sessions
        .insert(id("w"), vec![session(&id("cs"), &id("w"))]);
    s.active_session.insert(id("w"), id("cs"));
    s.outbox.clear();
    s
}

fn type_and_send(s: &mut AppState, text: &str) -> bool {
    s.composer(&id("cs")).text = text.into();
    s.start_turn(&id("w"), &id("cs"))
}

fn drop_link(s: &mut AppState) {
    s.remote.active.remove(MAC);
    disconnected(s, MAC);
}

fn reconnect(s: &mut AppState) {
    s.remote.active.insert(MAC.into());
    connected(s, MAC, &data());
    s.sessions
        .insert(id("w"), vec![session(&id("cs"), &id("w"))]);
}

#[test]
fn file_tabs_outlive_a_dropped_link_but_not_a_removed_machine() {
    let mut s = paired();
    s.open_file_tab(&id("w"), "a.rs");
    drop_link(&mut s);
    reconnect(&mut s);
    assert_eq!(s.file_tabs[&id("w")], ["a.rs"]);
    forget(&mut s, MAC);
    assert!(!s.file_tabs.contains_key(&id("w")));
}

#[test]
fn the_selected_chat_and_unread_marker_outlive_a_dropped_link() {
    let mut s = paired();
    s.active_session.insert(id("w"), id("second"));
    s.unseen_done.insert(id("w"));
    drop_link(&mut s);
    reconnect(&mut s);
    assert_eq!(s.active_session[&id("w")], id("second"));
    assert!(s.unseen_done.contains(&id("w")));
    forget(&mut s, MAC);
    assert!(!s.active_session.contains_key(&id("w")));
    assert!(s.unseen_done.is_empty());
}

#[test]
fn paired_rows_never_mix_with_local_ones() {
    let mut s = paired();
    let row = s.workspace(&id("w")).unwrap();
    assert_eq!(row.name, "same");
    assert_eq!(row.worktree_path.as_deref(), Some(&*id("/remote/w")));
    assert_eq!(s.repo(&id("r")).unwrap().name, "repo");
    assert_eq!(s.base_branches[&id("r")], "origin/dev");
    assert_eq!(s.workspaces.len(), 1, "lists of local rows stay local");
    let row = s.workspace(&id("w")).unwrap();
    let running = crate::ui::agent_status::AgentState::Running;
    assert_eq!(s.workspace_state(row), running);
    change(&mut s, WorkspaceChange::Idle(id("w")));
    assert_ne!(s.workspace_state(s.workspace(&id("w")).unwrap()), running);
    change(&mut s, WorkspaceChange::Deleted(id("w")));
    assert!(s.workspace(&id("w")).is_none());
    assert!(s.workspace("w").is_some());
}

#[test]
fn archiving_a_paired_workspace_leaves_its_local_twin() {
    let mut s = paired();
    s.select_workspace(&id("w"));
    s.outbox.clear();
    crate::workspace_ops::apply(&mut s, WsAction::Archive(id("w")));
    archive(&mut s, &id("w"));
    assert!(
        matches!(&s.outbox[..], [Command::Lifecycle(LifecycleCmd::Archive { workspace_id, .. })] if *workspace_id == id("w"))
    );
    change(&mut s, WorkspaceChange::Archived(id("w")));
    assert!(s.is_archived(&id("w")) && !s.is_archived("w"));
    assert!(s.selected_workspace.is_none());
    assert!(s.remotes.busy.is_empty());
}

#[test]
fn creating_ignores_repeats_until_answered_and_selects_the_result() {
    let mut s = paired();
    create_workspace(&mut s, &id("r"));
    create_workspace(&mut s, &id("r"));
    assert_eq!(s.outbox.len(), 1);
    let mut row = s.workspace(&id("w")).unwrap().clone();
    row.id = id("new");
    let workspace = Box::new(row);
    change(
        &mut s,
        WorkspaceChange::Row {
            workspace,
            select: true,
        },
    );
    assert_eq!(s.selected_workspace, Some(id("new")));
}

#[test]
fn drafts_and_selection_wait_for_the_link_only_on_the_same_machine() {
    let mut s = paired();
    s.select_workspace(&id("w"));
    s.composer(&id("cs")).text = "draft one".into();
    s.composer("cs").text = "local".into();
    drop_link(&mut s);
    assert!(s.workspace(&id("w")).is_none());
    assert_eq!(s.selected_workspace, Some(id("w")));
    s.remote.active.insert("lab".into());
    connected(&mut s, "lab", &data());
    assert!(s.composer(&ids::tag("lab", "cs")).text.is_empty());
    s.outbox.clear();
    reconnect(&mut s);
    assert_eq!(s.composer(&id("cs")).text, "draft one");
    assert!(
        s.outbox.iter().any(
            |c| matches!(c, Command::LoadSessions { workspace_id } if *workspace_id == id("w"))
        ),
        "the open workspace reloads"
    );
    forget(&mut s, MAC);
    assert!(s.composer(&id("cs")).text.is_empty());
    assert_eq!(s.composer("cs").text, "local");
    assert!(s.selected_workspace.is_none());
}

/// The reply was lost with the link. The host's history decides; nothing
/// is sent twice and a newer draft is not overwritten.
#[test]
fn an_interrupted_send_is_settled_by_the_hosts_history() {
    for accepted in [true, false] {
        let mut s = paired();
        assert!(type_and_send(&mut s, "first Δ"));
        drop_link(&mut s);
        unconfirmed(&mut s, id("cs"), "m1".into());
        reconnect(&mut s);
        assert!(s.outbox.iter().any(|c| matches!(c,
            Command::Remote(RemoteCmd::Verify { message_id, .. }) if message_id == "m1")));
        assert!(!type_and_send(&mut s, "second"), "one at a time");
        assert_eq!(s.composer(&id("cs")).text, "second");
        s.outbox.clear();
        delivered(&mut s, &id("cs"), "older", !accepted);
        delivered(&mut s, &id("cs"), "m1", accepted);
        let c = s.composer(&id("cs"));
        assert_eq!(c.text, "second");
        assert_eq!(c.queue.items.len(), usize::from(!accepted));
        assert!(
            !s.outbox
                .iter()
                .any(|c| matches!(c, Command::SendMessage { .. })),
            "never resent on its own"
        );
    }
}

/// Calls cut off by the old link fail after its rows are gone. Their
/// errors must not stand in for the data of the next one.
#[test]
fn errors_from_the_old_link_do_not_survive_the_next() {
    let mut s = paired();
    s.select_workspace(&id("w"));
    drop_link(&mut s);
    s.apply_event(Event::Changes {
        workspace_id: id("w"),
        result: Err("not connected".into()),
    });
    s.outbox.clear();
    reconnect(&mut s);
    assert!(s.changes.get(&id("w")).is_none_or(|c| c.files.is_none()));
    assert!(s.outbox.iter().any(
        |c| matches!(c, Command::LoadChanges { workspace_id, .. } if *workspace_id == id("w"))
    ));
}

/// Selecting it must not set up, watch or poll anything here.
#[test]
fn a_selected_paired_workspace_starts_no_local_work() {
    let mut s = paired();
    s.hydrated = true;
    s.select_workspace(&id("w"));
    s.outbox.clear();
    crate::env_state::sync(&mut s, &egui::Context::default());
    crate::scm_state::sync(&mut s);
    assert!(!s.environment.preparing(&id("w")));
    assert!(s.selected_local().is_none() && s.selected().is_some());
    assert!(!s.outbox.iter().any(|c| matches!(c, Command::Settings(_))));
    let polled =
        |c: &Command| matches!(c, Command::Scm(cmd) if format!("{cmd:?}").contains(&id("w")));
    assert!(!s.outbox.iter().any(polled));
}

/// The reply can also arrive after the rows are gone.
#[test]
fn a_late_reply_settles_a_parked_send() {
    for failed in [true, false] {
        let mut s = paired();
        assert!(type_and_send(&mut s, "hello"));
        drop_link(&mut s);
        settled(&mut s, &id("cs"), failed);
        let kept = if failed { "hello" } else { "" };
        assert_eq!(s.composer(&id("cs")).text, kept);
        assert!(!s.remotes.send_blocked(&id("cs")));
    }
}

#[test]
fn one_end_reported_twice_is_one_end() {
    let mut s = paired();
    let finished = |error: Option<&str>| Event::Turn {
        chat_session_id: id("cs"),
        update: crate::backend::TurnUpdate::Finished {
            turn_id: None,
            cost_usd: None,
            duration_ms: None,
            input_tokens: None,
            output_tokens: None,
            context_tokens: None,
            error: error.map(str::to_owned),
        },
    };
    s.apply_event(Event::TurnStarted {
        workspace_id: id("w"),
        chat_session_id: id("cs"),
        pid: 0,
        turn_id: 0,
    });
    assert!(s.session_running(&id("cs")));
    assert_eq!(local_turns(&s), 0);
    assert!(crate::guards::quit_confirm(&s).is_none());
    s.apply_event(finished(None));
    s.apply_event(finished(Some("Agent exited with code 1")));
    assert!(!s.failed_turns.contains_key(&id("cs")));
}

#[test]
fn a_running_paired_turn_queues_instead_of_steering() {
    let mut s = paired();
    s.apply_event(Event::TurnStarted {
        workspace_id: id("w"),
        chat_session_id: id("cs"),
        pid: 0,
        turn_id: 0,
    });
    s.composer(&id("cs")).text = "next".into();
    assert!(s.submit(&id("w"), &id("cs"), true));
    let queued = s.composer(&id("cs")).queue.items[0].id;
    s.outbox.clear();
    s.send_queued(&id("cs"), queued);
    assert!(s.outbox.is_empty());
    assert_eq!(s.composer(&id("cs")).queue.items.len(), 1);
}

#[test]
fn a_resync_reloads_rows_and_open_chats() {
    let mut s = paired();
    s.transcripts.entry(id("cs")).or_default().loaded = true;
    resync(&mut s, MAC);
    assert!(matches!(
        &s.outbox[..],
        [
            Command::Remote(RemoteCmd::Reload(_)),
            Command::LoadSessions { .. }
        ]
    ));
    assert!(!s.transcripts[&id("cs")].loaded);
    let mut fewer = data();
    fewer["workspaces"] = json!([]);
    s.select_workspace(&id("w"));
    merge(&mut s, MAC, &fewer);
    assert!(s.workspace(&id("w")).is_none() && s.selected_workspace.is_none());
}

#[test]
fn paired_shells_stay_out_of_the_local_tab_database() {
    let mut s = paired();
    s.select_workspace(&id("w"));
    s.outbox.clear();
    let act = |s: &mut AppState, a| crate::terminal::actions::apply(s, a);
    act(&mut s, TermAction::New(id("w")));
    assert!(
        matches!(&s.outbox[..], [Command::Remote(RemoteCmd::Terminal { id, ws, cwd, .. })]
            if id == MAC && ws == "w" && cwd == "/remote/w")
    );
    let first = s.terminals.active_pane_id(&id("w")).unwrap();
    act(&mut s, TermAction::Split(SplitDirection::Vertical));
    assert_eq!(s.terminals.panes.len(), 2);
    act(&mut s, TermAction::ClosePane);
    assert_eq!(s.terminals.active_pane_id(&id("w")), Some(first));
    act(&mut s, TermAction::New(id("w")));
    assert_eq!(s.terminals.workspace_tabs(&id("w")).len(), 2);
    s.actions.clear();
    crate::views::chat::cycle_tab(&mut s, &id("w"), false);
    match s.actions.pop() {
        Some(Action::Terminal(a)) => act(&mut s, a),
        other => panic!("expected terminal select action, got {other:?}"),
    }
    assert_eq!(s.terminals.active_pane_id(&id("w")), Some(first));
    act(&mut s, TermAction::ClosePane);
    assert!(!s.terminals.tabs.contains_key("w"));
    assert!(
        s.outbox
            .iter()
            .all(|c| matches!(c, Command::Remote(RemoteCmd::Terminal { .. }))),
        "no tab row or layout is written: {:?}",
        s.outbox
    );
    drop_link(&mut s);
    assert!(s.terminals.panes.is_empty());
}

#[test]
fn shortcuts_act_on_the_selected_paired_workspace() {
    let mut s = paired();
    s.select_workspace(&id("w"));
    s.actions.clear();
    crate::os::run_shell(&mut s, ShellCmd::NewTerminalTab, 13.);
    assert!(
        matches!(&s.actions[..], [Action::Terminal(TermAction::New(ws))] if *ws == id("w")),
        "{:?}",
        s.actions
    );
}

#[test]
fn prompts_from_two_machines_with_the_same_ids_are_separate() {
    let mut s = paired();
    connected(&mut s, "lab", &data());
    for machine in [MAC, "lab"] {
        s.apply_event(Event::Prompt {
            workspace_id: ids::tag(machine, "w"),
            chat_session_id: ids::tag(machine, "cs"),
            prompt: PromptInfo {
                tool_use_id: "t".into(),
                tool_name: "Bash".into(),
                input: json!({"command": "date"}),
                kind: PromptKind::Permission,
                via_mcp: false,
            },
        });
    }
    assert_eq!(s.agents.prompts.len(), 2);
    s.apply_event(Event::PromptResolved {
        chat_session_id: id("cs"),
        tool_use_id: "t".into(),
    });
    assert!(s.agents.prompts.contains_key(&ids::tag("lab", "cs")));
    assert!(!s.agents.prompts.contains_key(&id("cs")));
}

#[test]
fn a_paired_turns_settings_fill_the_composer_and_keep_unnamed_choices() {
    let mut s = paired();
    s.composer(&id("cs")).options.effort = Some("low".into());
    turn_settings(
        &mut s,
        crate::backend::remote::TurnSettings {
            chat_session_id: id("cs"),
            model: Some("opus".into()),
            backend_id: Some("anthropic".into()),
            plan_mode: true,
            ..Default::default()
        },
    );
    let o = &s.composers[&id("cs")].options;
    assert_eq!(o.model.as_deref(), Some("opus"));
    assert_eq!(o.backend_id, None);
    assert_eq!(o.effort.as_deref(), Some("low"));
    assert!(o.plan_mode && !o.thinking);
}

#[test]
fn a_paired_chat_is_migrated_only_when_the_harness_changes() {
    let mut s = paired();
    s.agents.backends = vec![claudette::agent_backend::AgentBackendConfig::builtin_codex_native()];
    let codex = s.agents.backends[0].id.clone();
    let mut asked = |cs: &str, backend: Option<&str>| {
        s.composer(cs).options.backend_id = backend.map(str::to_string);
        s.outbox.clear();
        model_changed(&mut s, cs, (Some("sonnet".into()), None));
        s.outbox
            .iter()
            .any(|c| matches!(c, Command::MigrateRemoteChat { .. }))
    };
    assert!(!asked(&id("cs"), None));
    assert!(asked(&id("cs"), Some(&codex)));
    assert!(!asked("local", Some(&codex)));
}
