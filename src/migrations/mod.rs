/// A single schema migration.
///
/// Identity is the string `id` (typically `YYYYMMDDHHMMSS_snake_case`). Two
/// migrations authored on separate branches append entries to [`MIGRATIONS`]
/// with distinct IDs, so both run regardless of merge order.
pub struct Migration {
    pub id: &'static str,
    pub sql: &'static str,
    /// For migrations that existed before the `schema_migrations` redesign,
    /// the `PRAGMA user_version` this migration corresponds to. Used only
    /// during one-time backfill on pre-redesign databases. `None` for any
    /// migration added after the redesign.
    pub legacy_version: Option<i32>,
}

pub const MIGRATIONS: &[Migration] = &[
    Migration {
        id: "20250101000001_initial_repos_and_workspaces",
        sql: include_str!("20250101000001_initial_repos_and_workspaces.sql"),
        legacy_version: Some(1),
    },
    Migration {
        id: "20250101000002_chat_messages",
        sql: include_str!("20250101000002_chat_messages.sql"),
        legacy_version: Some(2),
    },
    Migration {
        id: "20250101000003_repository_icon_and_app_settings",
        sql: include_str!("20250101000003_repository_icon_and_app_settings.sql"),
        legacy_version: Some(3),
    },
    Migration {
        id: "20250101000004_terminal_tabs",
        sql: include_str!("20250101000004_terminal_tabs.sql"),
        legacy_version: Some(4),
    },
    Migration {
        id: "20250101000005_setup_script_column",
        sql: include_str!("20250101000005_setup_script_column.sql"),
        legacy_version: Some(5),
    },
    Migration {
        id: "20250101000006_custom_instructions_column",
        sql: include_str!("20250101000006_custom_instructions_column.sql"),
        legacy_version: Some(6),
    },
    Migration {
        id: "20250101000007_remote_connections",
        sql: include_str!("20250101000007_remote_connections.sql"),
        legacy_version: Some(7),
    },
    Migration {
        id: "20250101000008_slash_command_usage",
        sql: include_str!("20250101000008_slash_command_usage.sql"),
        legacy_version: Some(8),
    },
    Migration {
        id: "20250101000009_workspace_session_and_turn_count",
        sql: include_str!("20250101000009_workspace_session_and_turn_count.sql"),
        legacy_version: Some(9),
    },
    Migration {
        id: "20250101000010_conversation_checkpoints",
        sql: include_str!("20250101000010_conversation_checkpoints.sql"),
        legacy_version: Some(10),
    },
    Migration {
        id: "20250101000011_turn_tool_activities_and_message_count",
        sql: include_str!("20250101000011_turn_tool_activities_and_message_count.sql"),
        legacy_version: Some(11),
    },
    Migration {
        id: "20250101000012_repository_sort_order",
        sql: include_str!("20250101000012_repository_sort_order.sql"),
        legacy_version: Some(12),
    },
    Migration {
        id: "20250101000013_chat_message_thinking",
        sql: include_str!("20250101000013_chat_message_thinking.sql"),
        legacy_version: Some(13),
    },
    Migration {
        id: "20250101000014_branch_rename_preferences",
        sql: include_str!("20250101000014_branch_rename_preferences.sql"),
        legacy_version: Some(14),
    },
    Migration {
        id: "20250101000015_checkpoint_files",
        sql: include_str!("20250101000015_checkpoint_files.sql"),
        legacy_version: Some(15),
    },
    Migration {
        id: "20250101000016_attachments",
        sql: include_str!("20250101000016_attachments.sql"),
        legacy_version: Some(16),
    },
    Migration {
        id: "20250101000017_repository_mcp_servers",
        sql: include_str!("20250101000017_repository_mcp_servers.sql"),
        legacy_version: Some(17),
    },
    Migration {
        id: "20250101000018_repository_mcp_servers_enabled",
        sql: include_str!("20250101000018_repository_mcp_servers_enabled.sql"),
        legacy_version: Some(18),
    },
    Migration {
        id: "20250101000019_setup_script_auto_run",
        sql: include_str!("20250101000019_setup_script_auto_run.sql"),
        legacy_version: Some(19),
    },
    Migration {
        id: "20260420001941_chat_message_token_tracking",
        sql: include_str!("20260420001941_chat_message_token_tracking.sql"),
        legacy_version: Some(20),
    },
    Migration {
        id: "20260420185200_agent_metrics",
        sql: include_str!("20260420185200_agent_metrics.sql"),
        legacy_version: Some(21),
    },
    Migration {
        id: "20260420185201_agent_metrics_repo_indexes",
        sql: include_str!("20260420185201_agent_metrics_repo_indexes.sql"),
        legacy_version: Some(22),
    },
    Migration {
        id: "20260421192849_workspace_branch_auto_rename_claimed",
        sql: include_str!("20260421192849_workspace_branch_auto_rename_claimed.sql"),
        legacy_version: Some(23),
    },
    Migration {
        id: "20260421202734_deleted_workspace_summaries_tokens_and_chat_index",
        sql: include_str!("20260421202734_deleted_workspace_summaries_tokens_and_chat_index.sql"),
        legacy_version: Some(24),
    },
    Migration {
        id: "20260422000000_chat_sessions",
        sql: include_str!("20260422000000_chat_sessions.sql"),
        legacy_version: Some(25),
    },
    Migration {
        id: "20260423000001_repository_base_branch_and_default_remote",
        sql: include_str!("20260423000001_repository_base_branch_and_default_remote.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20260423190000_scm_status_cache",
        sql: include_str!("20260423190000_scm_status_cache.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20260424044912_pinned_commands",
        sql: include_str!("20260424044912_pinned_commands.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20260425003451_attachments_origin_and_tool_use",
        sql: include_str!("20260425003451_attachments_origin_and_tool_use.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20260430030147_pinned_prompts",
        sql: include_str!("20260430030147_pinned_prompts.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20260505055527_agent_task_terminal_tabs",
        sql: include_str!("20260505055527_agent_task_terminal_tabs.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20260505180023_workspace_sort_order",
        sql: include_str!("20260505180023_workspace_sort_order.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20260505214219_turn_tool_activity_chronology",
        sql: include_str!("20260505214219_turn_tool_activity_chronology.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20260506170933_heal_turn_tool_activity_agent_tool_calls_json",
        sql: include_str!("20260506170933_heal_turn_tool_activity_agent_tool_calls_json.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20260506220711_workspace_manual_order_modes",
        sql: include_str!("20260506220711_workspace_manual_order_modes.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20260506230000_archive_script_column",
        sql: include_str!("20260506230000_archive_script_column.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20260506230001_archive_script_auto_run_column",
        sql: include_str!("20260506230001_archive_script_auto_run_column.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20260507180353_chat_sessions_cli_invocation",
        sql: include_str!("20260507180353_chat_sessions_cli_invocation.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20260508142050_drop_legacy_workspace_session_columns",
        sql: include_str!("20260508142050_drop_legacy_workspace_session_columns.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20260508181215_rename_cycle_workspace_keybindings",
        sql: include_str!("20260508181215_rename_cycle_workspace_keybindings.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20260509000540_rename_close_file_tab_keybinding",
        sql: include_str!("20260509000540_rename_close_file_tab_keybinding.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20260511131643_pinned_prompts_toggle_overrides",
        sql: include_str!("20260511131643_pinned_prompts_toggle_overrides.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20260513144558_turn_tool_activity_agent_transcript",
        sql: include_str!("20260513144558_turn_tool_activity_agent_transcript.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20260513200000_repo_required_inputs",
        sql: include_str!("20260513200000_repo_required_inputs.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20260517190000_agent_scheduled_tasks",
        sql: include_str!("20260517190000_agent_scheduled_tasks.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20260519210359_repo_scm_lists_cache",
        sql: include_str!("20260519210359_repo_scm_lists_cache.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20260519231159_deleted_workspace_metric_details",
        sql: include_str!("20260519231159_deleted_workspace_metric_details.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20260520153000_workspace_scm_links",
        sql: include_str!("20260520153000_workspace_scm_links.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20260521062827_checkpoint_files_dedup",
        sql: include_str!("20260521062827_checkpoint_files_dedup.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20260521212019_agent_scheduled_task_failures",
        sql: include_str!("20260521212019_agent_scheduled_task_failures.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20260611120000_agent_conclusions",
        sql: include_str!("20260611120000_agent_conclusions.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20260723155203_turn_tool_activity_workflow_progress",
        sql: include_str!("20260723155203_turn_tool_activity_workflow_progress.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20260814002638_pinned_prompt_launch_options",
        sql: include_str!("20260814002638_pinned_prompt_launch_options.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20261030161412_turn_tool_activity_agent_usage",
        sql: include_str!("20261030161412_turn_tool_activity_agent_usage.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20261030150000_agent_scheduled_tasks_backend",
        sql: include_str!("20261030150000_agent_scheduled_tasks_backend.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20261030150001_agent_scheduled_tasks_new_session",
        sql: include_str!("20261030150001_agent_scheduled_tasks_new_session.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20261030150002_chat_message_scheduled_task",
        sql: include_str!("20261030150002_chat_message_scheduled_task.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20261030150003_agent_scheduled_task_runs",
        sql: include_str!("20261030150003_agent_scheduled_task_runs.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20261124135223_subagent_runs",
        sql: include_str!("20261124135223_subagent_runs.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20261124135722_team_agent_tabs",
        sql: include_str!("20261124135722_team_agent_tabs.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20261125184433_turn_usage",
        sql: include_str!("20261125184433_turn_usage.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20261125184434_factories",
        sql: include_str!("20261125184434_factories.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20261127224927_usage_and_factory_lookup_indexes",
        sql: include_str!("20261127224927_usage_and_factory_lookup_indexes.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20261204151154_workspace_sleeping",
        sql: include_str!("20261204151154_workspace_sleeping.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20261202205950_child_runs",
        sql: include_str!("20261202205950_child_runs.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20261208010855_subagent_model_attribution",
        sql: include_str!("20261208010855_subagent_model_attribution.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20261208143541_agent_session_end_reason",
        sql: include_str!("20261208143541_agent_session_end_reason.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20261209023826_agent_scheduled_tasks_new_workspace",
        sql: include_str!("20261209023826_agent_scheduled_tasks_new_workspace.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20261208013039_factory_run_last_activity",
        sql: include_str!("20261208013039_factory_run_last_activity.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20261208013139_factory_proposals",
        sql: include_str!("20261208013139_factory_proposals.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20261208202547_factory_delivery_mode",
        sql: include_str!("20261208202547_factory_delivery_mode.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20261208162653_documents",
        sql: include_str!("20261208162653_documents.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20261209231521_document_lifecycle",
        sql: include_str!("20261209231521_document_lifecycle.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20261210011606_document_decisions",
        sql: include_str!("20261210011606_document_decisions.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20261217020516_claude_accounts",
        sql: include_str!("20261217020516_claude_accounts.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20261218194012_factory_task_roles",
        sql: include_str!("20261218194012_factory_task_roles.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20261209101027_relay_pins",
        sql: include_str!("20261209101027_relay_pins.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20261209184654_relay_person_grants",
        sql: include_str!("20261209184654_relay_person_grants.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20261209204519_chat_attributions",
        sql: include_str!("20261209204519_chat_attributions.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20261210004041_relay_contact_trust",
        sql: include_str!("20261210004041_relay_contact_trust.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20261210023114_relay_path_stats",
        sql: include_str!("20261210023114_relay_path_stats.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20261210041000_relay_binding_confirmed",
        sql: include_str!("20261210041000_relay_binding_confirmed.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20261210041100_relay_invite_proposal_team",
        sql: include_str!("20261210041100_relay_invite_proposal_team.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20261210041200_relay_invite_proposal_members",
        sql: include_str!("20261210041200_relay_invite_proposal_members.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20261210041300_relay_known_teams",
        sql: include_str!("20261210041300_relay_known_teams.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20261210172517_relay_identity_per_origin",
        sql: include_str!("20261210172517_relay_identity_per_origin.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20261210180939_relay_pages",
        sql: include_str!("20261210180939_relay_pages.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20261210194627_relay_shares",
        sql: include_str!("20261210194627_relay_shares.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20261210212525_relay_received_sender_root",
        sql: include_str!("20261210212525_relay_received_sender_root.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20261222153034_factory_workspace_holds",
        sql: include_str!("20261222153034_factory_workspace_holds.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20261222155503_workspace_review_links",
        sql: include_str!("20261222155503_workspace_review_links.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20261222174137_workspace_code_trust",
        sql: include_str!("20261222174137_workspace_code_trust.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20261222232738_workflow_runs",
        sql: include_str!("20261222232738_workflow_runs.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20261228175505_factory_waiting_sends",
        sql: include_str!("20261228175505_factory_waiting_sends.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20261229142400_attribution_owner_acting",
        sql: include_str!("20261229142400_attribution_owner_acting.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20261229191806_chat_message_app_sent",
        sql: include_str!("20261229191806_chat_message_app_sent.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20261229210215_factory_starters",
        sql: include_str!("20261229210215_factory_starters.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20261230021056_workspace_created_branch",
        sql: include_str!("20261230021056_workspace_created_branch.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20261230143322_unattributed_forks",
        sql: include_str!("20261230143322_unattributed_forks.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20261230144200_remote_work",
        sql: include_str!("20261230144200_remote_work.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20261230174640_relay_unconfirmed_leaves",
        sql: include_str!("20261230174640_relay_unconfirmed_leaves.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20261230193418_workspace_kept_worktree",
        sql: include_str!("20261230193418_workspace_kept_worktree.sql"),
        legacy_version: None,
    },
    Migration {
        id: "20270101024821_subagent_resume",
        sql: include_str!("20270101024821_subagent_resume.sql"),
        legacy_version: None,
    },
];
