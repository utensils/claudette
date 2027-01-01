//! The remote method → minimum-role table.
//!
//! Default deny: a method that is not listed here (or declared in a mobile
//! feature area, `crate::model::capabilities`) is refused for every remote
//! caller, whatever its role. Adding an RPC method a paired device
//! should reach means adding a row here; tests in each host crate fail
//! while a method they serve has no row.
//!
//! Where a method didn't fit a role cleanly it sits at Owner, so nothing a
//! paired device could do before roles existed is lost (every existing
//! device is an Owner) and nothing is granted to a lower role by accident.
//!
//! Not listed, because the connection handles them before any host sees
//! them: `authenticate` (any unauthenticated client) and `revoke_session`
//! (any role may un-pair itself).

use super::Role;

/// Every remote-callable method and the lowest role that may call it.
pub const REMOTE_METHODS: &[(&str, Role)] = &[
    // Viewer: read chats, diffs, snapshots, events.
    ("capabilities", Role::Viewer),
    ("version", Role::Viewer),
    ("load_initial_data", Role::Viewer),
    ("list_repositories", Role::Viewer),
    ("list_workspaces", Role::Viewer),
    ("list_chat_sessions", Role::Viewer),
    ("get_chat_session", Role::Viewer),
    ("get_chat_snapshot", Role::Viewer),
    ("load_chat_history", Role::Viewer),
    ("load_completed_turns", Role::Viewer),
    ("load_attachments_for_session", Role::Viewer),
    ("load_attachment_data", Role::Viewer),
    ("load_diff_files", Role::Viewer),
    ("load_file_diff", Role::Viewer),
    ("load_commit_file_diff", Role::Viewer),
    ("get_subagent_runs", Role::Viewer),
    ("resolve_subagent_model", Role::Viewer),
    ("list_session_additional_dirs", Role::Viewer),
    ("list_chat_child_processes", Role::Viewer),
    ("list_child_runs", Role::Viewer),
    // Clients call it on their own after showing a chat; no user action.
    ("clear_attention", Role::Viewer),
    // Software factory reads (the board, runs, events, usage, insights,
    // proposals): pure database reads, whole machine only (see
    // `scope::METHOD_SCOPES`).
    ("factory_list", Role::Viewer),
    ("factory_get", Role::Viewer),
    ("factory_status", Role::Viewer),
    ("factory_runs", Role::Viewer),
    ("factory_roles", Role::Viewer),
    ("factory_events", Role::Viewer),
    ("factory_usage", Role::Viewer),
    ("factory_insights", Role::Viewer),
    ("factory_overview", Role::Viewer),
    ("factory_task_review_rounds", Role::Viewer),
    ("factory_get_overview", Role::Viewer),
    ("factory_task_story", Role::Viewer),
    ("factory_portfolio", Role::Viewer),
    ("factory_proposal_get", Role::Viewer),
    ("factory_proposal_list", Role::Viewer),
    // Workspace presence (#1127): any role may say it is looking. The host
    // drops "typing" below Collaborator and "in a terminal" below Operator.
    ("presence.update", Role::Viewer),
    ("presence.leave", Role::Viewer),
    // Collaborator: prompts and answers.
    ("send_chat_message", Role::Collaborator),
    ("steer_queued_chat_message", Role::Collaborator),
    ("submit_agent_answer", Role::Collaborator),
    ("create_chat_session", Role::Collaborator),
    ("rename_chat_session", Role::Collaborator),
    // Approver: approvals and stopping the agent.
    ("submit_agent_approval", Role::Approver),
    ("submit_plan_approval", Role::Approver),
    ("stop_agent", Role::Approver),
    ("stop_agent_background_task", Role::Approver),
    ("request_child_run_stop", Role::Approver),
    ("reset_agent_session", Role::Approver),
    ("archive_chat_session", Role::Approver),
    // Restarts the agent on another harness, at a level the caller picks.
    ("prepare_cross_harness_migration", Role::Approver),
    // Operator: terminals and workspaces.
    ("spawn_pty", Role::Operator),
    ("write_pty", Role::Operator),
    ("resize_pty", Role::Operator),
    ("close_pty", Role::Operator),
    ("create_workspace", Role::Operator),
    ("archive_workspace", Role::Operator),
    ("restore_workspace", Role::Operator),
    // Grants the agent access to arbitrary host paths.
    ("add_session_additional_dir", Role::Operator),
    ("remove_session_additional_dir", Role::Operator),
    ("clear_session_additional_dirs", Role::Operator),
    ("refresh_claude_flags", Role::Operator),
    ("scm.detect_provider", Role::Operator),
    ("plugin.list", Role::Operator),
    // Owner: settings and everything else.
    ("get_app_setting", Role::Owner),
    // Reads any allow-listed plan file on the machine, not only the shared
    // workspaces' plans.
    ("read_plan_file", Role::Owner),
    ("set_app_setting", Role::Owner),
    ("delete_workspaces_bulk", Role::Owner),
    // Runs code the owner has not vouched for (a fork's scripts, hooks and
    // agent config), with no question at the machine itself.
    ("allow_workspace_code", Role::Owner),
    // Only read before allowing it.
    ("workspace_code_head", Role::Owner),
    // Starts an agent turn with the caller's own prompt, model and note, past
    // the checks of a chat's sends (`closed_chats` among them).
    ("create_review_workspace", Role::Owner),
    ("schedule_wakeup", Role::Owner),
    ("routine.create", Role::Owner),
    ("routine.update", Role::Owner),
    ("routine.list", Role::Owner),
    ("routine.delete", Role::Owner),
    ("routine.run", Role::Owner),
    ("routine.pause", Role::Owner),
    ("routine.resume", Role::Owner),
    ("plugin.invoke", Role::Owner),
    ("child_run.start", Role::Owner),
    ("child_run.update", Role::Owner),
    ("child_run.finish", Role::Owner),
    ("child_run.poll", Role::Owner),
    // Software factory control. A factory runs its lead and workers at the
    // factory's own permission level (which can skip tool approval), and a
    // remote call without `caller_session_id` acts as the owner (D34), so
    // every factory write, setup helper and proposal action is Owner.
    ("factory_create", Role::Owner),
    ("factory_update_settings", Role::Owner),
    ("factory_pause", Role::Owner),
    ("factory_resume", Role::Owner),
    ("factory_complete", Role::Owner),
    ("factory_archive", Role::Owner),
    ("factory_task_create", Role::Owner),
    ("factory_task_update", Role::Owner),
    ("factory_task_move", Role::Owner),
    ("factory_task_block", Role::Owner),
    ("factory_task_restart", Role::Owner),
    ("factory_task_link", Role::Owner),
    ("factory_backlog_reorder", Role::Owner),
    ("factory_run_spawn", Role::Owner),
    ("factory_run_resume", Role::Owner),
    ("factory_run_stop", Role::Owner),
    ("factory_review_spawn", Role::Owner),
    ("factory_run_report", Role::Owner),
    ("factory_run_nudge", Role::Owner),
    ("factory_decision_record", Role::Owner),
    ("factory_owner_action_add", Role::Owner),
    ("factory_owner_action_complete", Role::Owner),
    ("factory_lesson_record", Role::Owner),
    ("factory_task_request_changes", Role::Owner),
    ("factory_describe_review_loop", Role::Owner),
    ("factory_review_loop_answer", Role::Owner),
    ("factory_review_loop_override", Role::Owner),
    ("factory_link_pr", Role::Owner),
    ("factory_validate_setup", Role::Owner),
    ("factory_setup_estimate", Role::Owner),
    ("factory_proposal_dismiss", Role::Owner),
    ("factory_proposal_clear_refusal", Role::Owner),
];

/// The Tauri commands that manage pairing and roles ("Share this
/// machine") and this device's relay account. They exist only on the machine itself, alongside the
/// headless `claudette-server` subcommands (which aren't RPC at all), and
/// are never remote-callable whatever the caller's role: a paired device
/// can't raise its own role, lower someone else's, or revoke another
/// device. Tests prove none of them is in [`REMOTE_METHODS`] (here, and in
/// `claudette-tauri` against the command functions themselves). A device
/// may still un-pair itself with `revoke_session`, which the connection
/// handles and which only ever forgets the caller's own session.
pub const LOCAL_ONLY_METHODS: &[&str] = &[
    "list_local_server_devices",
    "set_local_server_device_role",
    "revoke_local_server_device",
    "set_local_server_pairing_role",
    "reset_local_server_pairing",
    "start_local_server",
    "stop_local_server",
    "get_local_server_status",
    // Relay account, sign-in, enrolment and own devices (#1121).
    "relay_get_status",
    "relay_start",
    "relay_set_enabled",
    "relay_set_url",
    "relay_set_direct_connections",
    "relay_clear_error",
    "relay_sign_in_invite",
    "relay_start_oidc",
    "relay_redeem",
    "relay_confirm_account",
    "relay_cancel_flow",
    "relay_create_ticket",
    "relay_revoke_ticket",
    "relay_approve_request",
    "relay_deny_request",
    "relay_revoke_device",
    "relay_sign_out",
    "relay_remove_here",
    "relay_connect_device",
    // Person grants, connected people and join approvals (#1126): never
    // remotely writable (D30).
    "relay_list_people",
    "relay_person_fingerprint",
    "relay_grant_person",
    "relay_set_person_role",
    "relay_remove_person",
    "relay_end_session",
    "relay_set_ask_before_join",
    "relay_answer_join_request",
    "relay_propose_invite_grant",
    "relay_confirm_invite_grant",
    "relay_dismiss_invite_proposal",
    // Relay teams, invites and teammates (#1125).
    "relay_team_create",
    "relay_team_rename",
    "relay_team_leave",
    "relay_team_confirm",
    "relay_team_remove_member",
    "relay_team_share_device",
    "relay_team_invite_link",
    "relay_team_invite_account",
    "relay_team_redeem_link",
    "relay_team_accept_invite",
    "relay_team_decline_invite",
    "relay_contact_reverify",
    "relay_contact_compare_fingerprint",
    // Path counters (#1130): local totals, never read remotely.
    "relay_path_stats",
    // The People UI (#1128, #1256).
    "relay_team_inspect_link",
    "relay_contact_forget_binding",
    "relay_team_invite",
    "relay_connect_contact",
    // Public pages and private links (#1283, D79): only the person at the
    // machine starts one.
    "relay_page_publish",
    "relay_page_republish",
    "relay_page_unpublish",
    "relay_pages",
    // Sharing documents through the relay mailbox, and documents received
    // that way (#1282, D79, D82): only the person at the machine shares or
    // reads them.
    "relay_doc_share",
    "relay_doc_withdraw",
    "relay_doc_shares",
    "relay_received_docs",
    "relay_received_doc_get",
    "relay_received_doc_delete",
    // Claude accounts (#1314): sign-ins and which account a repository or
    // workspace runs as are managed only at the machine.
    "list_claude_accounts",
    "create_claude_account",
    "rename_claude_account",
    "delete_claude_account",
    "get_repository_claude_accounts",
    "set_repository_claude_accounts",
    "get_workspace_claude_account",
    "set_workspace_claude_account",
    // Accepting a document (#1215): only the user, in the app.
    "documents_accept",
    // The Decisions view (#1221) and the code excerpts of a document's
    // blocks (#1220): read by the app's own webview only.
    "documents_decisions",
    "read_workspace_code_excerpt",
    // Bots and their workflow runs (#1404): a run prompts agents in a
    // workspace. The commands that approve a bot or a workflow's commands,
    // start a bot or a workflow, or answer for a run have no row at all, so
    // default-deny refuses them: tests in `src/bots/tests.rs`,
    // `src/workflow/approval/tests.rs` and `src/workflow/executor/tests.rs`
    // let no file outside the app window's commands name them.
    "list_bots",
    "get_bot",
    "create_bot",
    "update_bot",
    "delete_bot",
    "revoke_repository_bot_approval",
    "stop_workflow_run",
    "get_workflow_run",
    "get_workflow_command_output",
    "list_workflow_runs",
    "list_active_workflow_runs",
    "list_workflow_runs_ended_by",
    "preflight_workflow_run",
    "get_workflow_commands",
    // The user's answer when a program asks to run untrusted code (#1352).
    "answer_allow_code_request",
    // Which tab this app's window shows (#1457): cleanup spares that tab.
    "set_selected_chat_session",
];

/// Local-socket IPC methods only the `claudette` CLI on this machine may
/// call (documents, D14; the relay's path counters, #1130): they sit in
/// the desktop's `ipc::METHODS` but are never remote-callable, whatever
/// the caller's role or scope. The desktop refuses them a second time for
/// paired callers (`ipc_documents::check_caller`,
/// `ipc_local_cli::check_caller`). The coverage tests skip exactly these
/// when they require every IPC method to have a row, and fail if one gains
/// a row.
pub const LOCAL_CLI_ONLY_METHODS: &[&str] = &[
    "doc.publish",
    "doc.search",
    "doc.meta",
    "doc.decisions",
    "relay.stats",
];

/// The lowest role that may call `method` remotely, or `None` when no
/// remote caller may. Mobile area methods declare their role in their area
/// (`crate::model::capabilities`) instead of a row here.
pub fn required_role(method: &str) -> Option<Role> {
    REMOTE_METHODS
        .iter()
        .find(|(name, _)| *name == method)
        .map(|(_, role)| *role)
        .or_else(|| crate::model::capabilities::area_method(method).map(|m| m.role))
}

/// Every remote-callable method and its role: [`REMOTE_METHODS`] plus the
/// mobile area methods. Iterate this, not the table, to cover every method.
pub fn all_remote_methods() -> Vec<(&'static str, Role)> {
    REMOTE_METHODS
        .iter()
        .copied()
        .chain(
            crate::model::capabilities::AREAS
                .iter()
                .flat_map(|area| area.methods)
                .map(|m| (m.name, m.role)),
        )
        .collect()
}
