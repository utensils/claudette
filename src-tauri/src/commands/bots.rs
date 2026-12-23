//! Bot commands: list, read, create, update and delete bots, and approve a
//! repository's. Thin wrappers over `claudette::bots`; nothing here runs a
//! bot.
//!
//! Approving is the owner's alone, so it is reachable only from the app's own
//! window: do not call it from IPC, an agent tool or the remote host.

use tauri::State;

use claudette::bots::{self, Bot, BotError, BotList, BotPermission, ListedBot, store::SavedBot};
use claudette::db::Database;
use claudette::model::RecipeAgent;

use super::factory::manage::{CmdResult, CommandError};
use crate::state::AppState;

fn command_error(e: BotError) -> CommandError {
    CommandError::new(e.code(), e.to_string())
}

fn open_db(state: &AppState) -> CmdResult<Database> {
    Database::open(&state.db_path).map_err(|e| command_error(BotError::Settings(e.to_string())))
}

fn lacks_commands(db: &Database) -> impl Fn(&RecipeAgent) -> bool + '_ {
    move |agent| {
        super::agent_backends::lacks_slash_commands(
            db,
            agent.backend_id.as_deref(),
            agent.model.as_deref(),
        )
    }
}

fn create_in(db: &Database, bot: Bot) -> CmdResult<SavedBot> {
    bots::store::create(db, bot, &lacks_commands(db)).map_err(command_error)
}

fn update_in(db: &Database, handle: &str, bot: Bot) -> CmdResult<SavedBot> {
    bots::store::update(db, handle, bot, &lacks_commands(db)).map_err(command_error)
}

/// The bots in effect for a repository, or the app's without one. With a
/// workspace, the list also says whether that is trusted.
#[tauri::command]
pub async fn list_bots(
    repository_id: Option<String>,
    workspace_id: Option<String>,
    state: State<'_, AppState>,
) -> CmdResult<BotList> {
    let (db, repository_id) = (open_db(&state)?, repository_id.as_deref());
    match workspace_id {
        Some(id) => bots::effective::list_for_workspace(&db, repository_id, &id),
        None => bots::effective::list(&db, repository_id),
    }
    .map_err(command_error)
}

#[tauri::command]
pub async fn get_bot(
    handle: String,
    repository_id: Option<String>,
    state: State<'_, AppState>,
) -> CmdResult<ListedBot> {
    bots::effective::get(&open_db(&state)?, repository_id.as_deref(), &handle)
        .map_err(command_error)
}

#[tauri::command]
pub async fn create_bot(bot: Bot, state: State<'_, AppState>) -> CmdResult<SavedBot> {
    create_in(&open_db(&state)?, bot)
}

#[tauri::command]
pub async fn update_bot(
    handle: String,
    bot: Bot,
    state: State<'_, AppState>,
) -> CmdResult<SavedBot> {
    update_in(&open_db(&state)?, &handle, bot)
}

#[tauri::command]
pub async fn delete_bot(handle: String, state: State<'_, AppState>) -> CmdResult<()> {
    bots::store::delete(&open_db(&state)?, &handle).map_err(command_error)
}

/// Approve a repository bot as listed. `access` is what the owner grants;
/// without it the bot gets read-only review.
#[tauri::command]
pub async fn approve_repository_bot(
    repository_id: String,
    handle: String,
    fingerprint: String,
    access: Option<BotPermission>,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    bots::approval::approve(
        &open_db(&state)?,
        &repository_id,
        &handle,
        &fingerprint,
        access.unwrap_or_default(),
    )
    .map_err(command_error)
}

#[tauri::command]
pub async fn revoke_repository_bot_approval(
    repository_id: String,
    handle: String,
    state: State<'_, AppState>,
) -> CmdResult<()> {
    bots::approval::revoke(&open_db(&state)?, &repository_id, &handle).map_err(command_error)
}

#[cfg(test)]
mod tests {
    use claudette::bots::BotIssue;
    use claudette::model::PromptSource;

    use super::*;

    fn command_bot(backend: &str) -> Bot {
        Bot {
            handle: "sec".into(),
            instructions: PromptSource {
                command: Some("/security-review".into()),
                ..PromptSource::default()
            },
            agent: RecipeAgent {
                backend_id: Some(backend.into()),
                ..RecipeAgent::default()
            },
            ..Bot::default()
        }
    }

    #[test]
    fn bots_saved_with_a_command_their_backend_cannot_run_get_a_warning() {
        let db = Database::open_in_memory().unwrap();
        db.set_app_setting("alternative_backends_enabled", "true")
            .unwrap();
        assert_eq!(
            create_in(&db, command_bot("anthropic")).unwrap().warnings,
            []
        );
        let saved = update_in(&db, "sec", command_bot("antigravity")).unwrap();
        assert_eq!(
            saved.warnings,
            [BotIssue::CommandPromptNotNative {
                fallback: None,
                name: "security-review".into()
            }]
        );
    }

    #[test]
    fn bots_errors_carry_their_code() {
        let db = Database::open_in_memory().unwrap();
        let err = create_in(&db, Bot::default()).unwrap_err();
        assert_eq!(err.code, "bot_invalid");
        let err = update_in(&db, "reviewer", command_bot("anthropic")).unwrap_err();
        assert_eq!(err.code, "bot_builtin");
    }
}
