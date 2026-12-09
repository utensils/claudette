//! `claudette routine …` — native scheduled agent routines.

use std::error::Error;

use clap::Subcommand;

use crate::{discovery, ipc, output};

#[derive(Subcommand)]
pub enum Action {
    /// List scheduled wakeups and routines.
    List,
    /// Create a cron-style routine for a chat session, workspace, or repository.
    Create {
        /// Target ID: a chat session ID by default, a workspace ID with
        /// `--new-session`, or a repository ID with `--new-workspace`.
        target: String,
        /// Standard 5-field cron expression in local time.
        cron: String,
        /// Prompt to send when the routine fires. Supports @file or - for stdin.
        prompt: String,
        /// Optional stable name for run/delete.
        #[arg(long)]
        name: Option<String>,
        /// Fire once at the next matching time, then disable.
        #[arg(long)]
        once: bool,
        /// Create a fresh chat session in the target workspace on each run.
        #[arg(long, conflicts_with = "new_workspace")]
        new_session: bool,
        /// Create a fresh workspace (worktree + session) in the target repository on each run.
        #[arg(long, conflicts_with = "new_session")]
        new_workspace: bool,
        /// Optional backend/provider ID to pin on the routine (e.g. `anthropic`, `codex`).
        #[arg(long)]
        backend: Option<String>,
        /// Optional model ID to pin on the routine (e.g. `opus`, `sonnet`).
        #[arg(long)]
        model: Option<String>,
    },
    /// Delete a routine by id or name.
    Delete {
        /// Routine id or name.
        id: String,
    },
    /// Run a routine immediately by id or name.
    Run {
        /// Routine id or name.
        id: String,
    },
    /// Pause a routine or wakeup so it stops firing until resumed.
    Pause {
        /// Routine id or name.
        id: String,
    },
    /// Resume a paused or auto-disabled routine or wakeup.
    Resume {
        /// Routine id or name.
        id: String,
    },
}

pub async fn run(action: Action, json: bool) -> Result<(), Box<dyn Error>> {
    let info = discovery::read_app_info()?;
    match action {
        Action::List => {
            let value = ipc::call(&info, "routine.list", serde_json::json!({})).await?;
            output::print_json(&value)?;
        }
        Action::Create {
            target,
            cron,
            prompt,
            name,
            once,
            new_session,
            new_workspace,
            backend,
            model,
        } => {
            let content = super::chat::resolve_prompt(&prompt)?;
            let mut payload = serde_json::json!({
                "cron": cron,
                "prompt": content,
                "name": name,
                "recurring": !once,
                "backend_id": backend,
                "model": model,
            });
            if new_workspace {
                payload["repository_id"] = serde_json::Value::String(target);
                payload["create_new_workspace"] = serde_json::Value::Bool(true);
            } else if new_session {
                payload["workspace_id"] = serde_json::Value::String(target);
                payload["create_new_session"] = serde_json::Value::Bool(true);
            } else {
                payload["session_id"] = serde_json::Value::String(target);
            }
            let value = ipc::call(&info, "routine.create", payload).await?;
            if json {
                output::print_json(&value)?;
            } else {
                let id = value
                    .get("id")
                    .and_then(|v| v.as_str())
                    .unwrap_or("<unknown>");
                println!("scheduled {id}");
            }
        }
        Action::Delete { id } => {
            let value = ipc::call(&info, "routine.delete", serde_json::json!({ "id": id })).await?;
            if json {
                output::print_json(&value)?;
            } else {
                println!("ok");
            }
        }
        Action::Run { id } => {
            let value = ipc::call(&info, "routine.run", serde_json::json!({ "id": id })).await?;
            if json {
                output::print_json(&value)?;
            } else {
                println!("ok");
            }
        }
        Action::Pause { id } => {
            let value = ipc::call(&info, "routine.pause", serde_json::json!({ "id": id })).await?;
            if json {
                output::print_json(&value)?;
            } else {
                println!("paused");
            }
        }
        Action::Resume { id } => {
            let value = ipc::call(&info, "routine.resume", serde_json::json!({ "id": id })).await?;
            if json {
                output::print_json(&value)?;
            } else {
                let next = value
                    .get("next_fire_at")
                    .and_then(|v| v.as_str())
                    .unwrap_or("<unscheduled>");
                println!("resumed; next fire {next}");
            }
        }
    }
    Ok(())
}
