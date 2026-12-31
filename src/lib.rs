pub mod agent;
pub mod agent_backend;
pub mod agent_files;
pub mod agent_host;
pub mod agent_mcp;
pub mod app_chat;
pub mod attribution;
pub mod audio;
pub mod bots;
pub mod bundle;
pub mod cesp;
pub mod chat;
pub mod chat_turn_settings;
pub mod checkpoint_backfill;
pub mod child_run;
pub mod claude_accounts;
pub mod claude_flags_store;
pub mod claude_help;
pub mod code_excerpt;
pub mod code_trust;
pub mod community;
pub mod config;
pub mod db;
pub mod device_identity;
pub mod diff;
pub mod documents;
pub mod env;
pub mod env_provider;
pub mod external_url;
pub mod factory;
pub mod file_expand;
pub mod file_watcher;
pub mod fork;
pub mod git;
pub mod global_prompt;
pub mod grammar_provider;
pub mod i18n;
pub mod logging;
pub mod mcp;
pub mod mcp_supervisor;
pub mod metrics;
pub mod migrations;
pub mod missing_cli;
pub mod model;
pub mod names;
pub mod ops;
pub mod path;
pub mod permissions;
pub mod plugin;
pub mod plugin_runtime;
pub mod pr_review;
pub mod presence;
pub mod process;
pub mod process_tree;
pub mod process_watch;
pub mod relay;
pub mod remote_access;
pub mod remote_work;
pub mod rpc;
pub mod scheduling;
pub mod scheduling_calendar;
pub mod scm;
pub mod secrets;
pub mod session_dirs;
pub mod slash_commands;
pub mod snapshot;
pub mod tool_requests;
pub mod transport;
pub mod usage;
pub mod workflow;
pub mod workspace_alloc;
pub mod workspace_sync;

use base64::Engine;

pub fn base64_encode(data: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(data)
}

pub fn base64_decode(encoded: &str) -> Result<Vec<u8>, base64::DecodeError> {
    base64::engine::general_purpose::STANDARD.decode(encoded)
}
