//! The owner's side of a task's review loop: the round table the task
//! drawer reads, the answer to a loop that stopped to ask, and a task's
//! own loop. Thin: parse, call `claudette::factory::review_rounds`, then
//! announce the factory and wake its lead. Owner surface only: there is no
//! agent tool for any of these (the IPC methods are owner-only).

use std::path::Path;

use tauri::{AppHandle, State};

use claudette::db::Database;
use claudette::factory::FactoryError;
use claudette::factory::review_loop::LoopInput;
use claudette::factory::review_rounds::{
    self as rounds, AnswerOutcome, LoopAnswer, ReviewRoundDetail,
};
use claudette::model::FactoryEvent;

use super::manage::{CmdResult, FactoryHost, TauriHost};
use crate::state::AppState;

fn open_db(path: &Path) -> CmdResult<Database> {
    Database::open(path).map_err(|e| FactoryError::from(e).into())
}

/// The task's review rounds since its last restart, oldest first.
pub(crate) fn task_review_rounds_in(
    db: &Database,
    factory_id: &str,
    task_id: &str,
) -> CmdResult<Vec<ReviewRoundDetail>> {
    Ok(rounds::task_review_rounds(db, factory_id, task_id)?)
}

/// Answer the round waiting on the owner, once (see
/// `review_rounds::answer`), then announce and wake the lead.
pub(crate) fn answer_review_loop_with<H: FactoryHost>(
    host: &H,
    factory_id: &str,
    task_id: &str,
    answer: LoopAnswer,
    ask_action_id: Option<i64>,
) -> CmdResult<AnswerOutcome> {
    let db = open_db(host.db_path())?;
    let outcome = rounds::answer_ask(&db, factory_id, task_id, answer, ask_action_id)?;
    host.factory_updated(factory_id);
    host.wake_lead(factory_id);
    Ok(outcome)
}

/// Set (`Some`) or clear (`None`) the task's own loop.
pub(crate) fn set_task_review_loop_with<H: FactoryHost>(
    host: &H,
    factory_id: &str,
    task_id: &str,
    review_loop: Option<&LoopInput>,
) -> CmdResult<FactoryEvent> {
    let event = rounds::set_override(&open_db(host.db_path())?, factory_id, task_id, review_loop)?;
    host.factory_updated(factory_id);
    Ok(event)
}

#[tauri::command]
pub async fn get_factory_task_review_rounds(
    factory_id: String,
    task_id: String,
    state: State<'_, AppState>,
) -> CmdResult<Vec<ReviewRoundDetail>> {
    task_review_rounds_in(&open_db(&state.db_path)?, &factory_id, &task_id)
}

#[tauri::command]
pub async fn answer_factory_review_loop(
    factory_id: String,
    task_id: String,
    answer: LoopAnswer,
    app: AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<AnswerOutcome> {
    answer_review_loop_with(
        &TauriHost {
            app: &app,
            state: &state,
        },
        &factory_id,
        &task_id,
        answer,
        None,
    )
}

#[tauri::command]
pub async fn set_factory_task_review_loop(
    factory_id: String,
    task_id: String,
    review_loop: Option<LoopInput>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<FactoryEvent> {
    set_task_review_loop_with(
        &TauriHost {
            app: &app,
            state: &state,
        },
        &factory_id,
        &task_id,
        review_loop.as_ref(),
    )
}
