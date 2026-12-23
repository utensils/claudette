//! The owner's factory actions, run through the live orchestrator
//! (`live::manage`, `live::start`, `live::stall`, …) so each has the same
//! side effects as in the desktop app: a resume starts a draft (its lead
//! brief), Stop / Nudge / Resume act on the run's session, a restart
//! archives what it must, and every change wakes the lead.

use claudette::factory::review_rounds::LoopAnswer;
use claudette::factory::state::{FactorySettingsPatch, NewTask, TaskPatch};
use claudette::factory::task_restart::RestartBy;

use super::live::manage::{self, CmdResult, CommandError};
use super::live::{self, AppState};
use crate::backend::Worker;

/// One owner action on a factory.
#[derive(Debug, Clone)]
pub enum OwnerAction {
    Pause,
    /// Resume, or start a never-started draft (sends the lead its brief).
    Resume,
    Complete,
    Archive {
        archive_workers: bool,
    },
    CreateTask(Box<NewTask>),
    UpdateTask {
        task_id: String,
        patch: Box<TaskPatch>,
    },
    ReorderBacklog {
        task_ids: Vec<String>,
    },
    CompleteAction {
        action_id: i64,
        note: Option<String>,
    },
    RequestChanges {
        task_id: String,
        note: String,
    },
    RestartTask {
        task_id: String,
        reason: String,
    },
    AnswerLoop {
        task_id: String,
        answer: LoopAnswer,
    },
    SetTaskReviewLoop {
        task_id: String,
        review_loop: Option<Box<claudette::model::factory_review_loop::ReviewLoop>>,
    },
    UpdateSettings(Box<FactorySettingsPatch>),
    /// Steer a check-in into a silent run.
    NudgeRun {
        run_id: String,
    },
    /// Stop a run's agent and settle it `stopped`.
    StopRun {
        run_id: String,
        reason: Option<String>,
    },
    /// Stop several runs in order; the first refusal ends it.
    StopRuns {
        run_ids: Vec<String>,
    },
    /// Start a fix round on a settled implement or fix run.
    ResumeRun {
        run_id: String,
        note: Option<String>,
    },
    /// Link (or replace) the factory's integration PR.
    LinkPr {
        pr_url: String,
    },
}

fn orch(e: live::orchestrator::OrchestratorError) -> CommandError {
    CommandError::new(e.code, e.message)
}

/// Run `action` on `factory_id`; the success toast, or the refusal.
pub async fn run(w: &Worker, factory_id: &str, action: OwnerAction) -> CmdResult<String> {
    let state = AppState::of(w);
    let mh = manage::AppManager {
        app: w,
        state: &state,
    };
    let oh = live::egui_host::EguiHost::for_app(w);
    let id = factory_id;
    let done = match action {
        OwnerAction::Pause => {
            manage::pause_factory_with(&mh, id)?;
            "Factory paused".to_string()
        }
        OwnerAction::Resume => {
            let never_started = {
                let db = claudette::db::Database::open(&state.db_path)
                    .map_err(claudette::factory::FactoryError::from)?;
                claudette::factory::lead::never_started(&db, id)?
            };
            live::start::resume_or_start_factory_with(&mh, id, false).await?;
            if never_started {
                "Factory started: the lead has its brief".to_string()
            } else {
                "Factory resumed".to_string()
            }
        }
        OwnerAction::Complete => {
            manage::complete_factory_with(&mh, id).await?;
            "Factory completed".to_string()
        }
        OwnerAction::Archive { archive_workers } => {
            manage::archive_factory_with(&mh, id, archive_workers).await?;
            "Factory archived".to_string()
        }
        OwnerAction::CreateTask(task) => {
            manage::create_owner_factory_task_with(&mh, *task)?;
            "Added to backlog".to_string()
        }
        OwnerAction::UpdateTask { task_id, patch } => {
            manage::update_factory_task_with(&mh, &task_id, *patch)?;
            "Task saved".to_string()
        }
        OwnerAction::ReorderBacklog { task_ids } => {
            manage::reorder_factory_backlog_with(&mh, id, &task_ids)?;
            String::new()
        }
        OwnerAction::CompleteAction { action_id, note } => {
            manage::complete_factory_owner_action_with(&mh, id, action_id, note.as_deref())?;
            "Done".to_string()
        }
        OwnerAction::RequestChanges { task_id, note } => {
            live::insights::request_factory_task_changes_with(&mh, id, &task_id, &note)?;
            "Change request sent".to_string()
        }
        OwnerAction::RestartTask { task_id, reason } => {
            live::task_restart::restart_task_with(
                &mh,
                &oh,
                id,
                &task_id,
                &reason,
                RestartBy::Owner,
            )
            .await?;
            "Task back in the backlog".to_string()
        }
        OwnerAction::AnswerLoop { task_id, answer } => {
            live::review_loop::answer_review_loop_with(&mh, id, &task_id, answer)?;
            "Answer recorded".to_string()
        }
        OwnerAction::SetTaskReviewLoop {
            task_id,
            review_loop,
        } => {
            // The command takes the shorthand, which spells the same keys.
            let input = review_loop
                .map(|l| serde_json::to_value(l).and_then(serde_json::from_value))
                .transpose()
                .map_err(|e| claudette::factory::FactoryError::Invalid(e.to_string()))?;
            live::review_loop::set_task_review_loop_with(&mh, id, &task_id, input.as_ref())?;
            crate::i18n::t("factoryRecipe", "drawer.saved").to_string()
        }
        OwnerAction::UpdateSettings(patch) => {
            manage::update_factory_settings_with(&mh, id, *patch)?;
            crate::i18n::t("factoryRecipe", "drawer.saved").to_string()
        }
        OwnerAction::NudgeRun { run_id } => {
            let r = live::stall::nudge_run_with(&oh, &run_id)
                .await
                .map_err(orch)?;
            let key = if r.sent {
                "card.action.nudged"
            } else {
                "card.action.already_nudged"
            };
            crate::i18n::t("factory", key).to_string()
        }
        OwnerAction::StopRun { run_id, reason } => {
            live::stall::stop_run_by_owner_with(&oh, &run_id, reason)
                .await
                .map_err(orch)?;
            "Run stopped".to_string()
        }
        OwnerAction::StopRuns { run_ids } => {
            for run_id in run_ids {
                live::stall::stop_run_by_owner_with(&oh, &run_id, None)
                    .await
                    .map_err(orch)?;
            }
            "Run stopped".to_string()
        }
        OwnerAction::ResumeRun { run_id, note } => {
            let input = live::orchestrator::ResumeRunInput {
                run_id,
                note,
                ..Default::default()
            };
            live::orchestrator::resume_run_with(&oh, input)
                .await
                .map_err(orch)?;
            "Fix round started".to_string()
        }
        OwnerAction::LinkPr { pr_url } => {
            let number = claudette::factory::orchestration::pr_number_from_url(&pr_url);
            live::lead_ops::link_factory_pr_with(&mh, id, number, Some(&pr_url))?;
            "PR linked".to_string()
        }
    };
    Ok(done)
}
