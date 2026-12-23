//! Software Factory bridge: reads and owner actions straight on
//! `claudette::factory`, one fresh connection per request.
//!
//! The owner actions (`owner.rs`) and creation run through the live
//! orchestrator (`live/`):
//! starting a factory sends the lead its brief, Stop / Nudge / Resume act
//! on the run's session, and every change wakes the lead.

pub mod chat_proposals;
pub mod create;
pub mod live;
pub mod load;
pub mod owner;

use std::collections::HashMap;
use std::sync::Arc;

use chrono::Utc;
use claudette::factory::proposal;
use claudette::factory::recipe::RecipeTemplate;
use claudette::factory::review_rounds::LoopAnswer;
use claudette::factory::state::{FactorySettingsPatch, NewTask, TaskPatch};
use claudette::model::{Factory, Recipe, Workspace};

pub use create::{CreateInput, RecipeSource, SetupDefaults};
pub use live::recipes::{PromptQuery, PromptReport};
pub use load::{Member, Portfolio, Snapshot, TaskDetail};
pub use owner::OwnerAction;

use super::{Event, ToastKind, Worker, with_db};

#[derive(Debug, Clone)]
pub enum FactoryCmd {
    LoadMemberships,
    LoadPortfolio {
        repo_id: Option<String>,
    },
    LoadFactory {
        factory_id: String,
    },
    LoadTask {
        factory_id: String,
        task_id: String,
    },
    LoadSetup {
        repo_id: String,
    },
    Create(Box<CreateInput>),
    Pause {
        factory_id: String,
    },
    Resume {
        factory_id: String,
    },
    Complete {
        factory_id: String,
    },
    Archive {
        factory_id: String,
        /// Also archive the workers' workspaces (agents stopped, branches kept).
        archive_workers: bool,
    },
    CreateTask(Box<NewTask>),
    UpdateTask {
        factory_id: String,
        task_id: String,
        patch: Box<TaskPatch>,
    },
    ReorderBacklog {
        factory_id: String,
        task_ids: Vec<String>,
    },
    /// Approve (an approval action) or mark an owner action done.
    CompleteAction {
        factory_id: String,
        action_id: i64,
        note: Option<String>,
    },
    RequestChanges {
        factory_id: String,
        task_id: String,
        note: String,
    },
    RestartTask {
        factory_id: String,
        task_id: String,
        reason: String,
    },
    AnswerLoop {
        factory_id: String,
        task_id: String,
        answer: LoopAnswer,
    },
    /// Give one task its own review loop, or (`None`) the recipe's again.
    SetTaskReviewLoop {
        factory_id: String,
        task_id: String,
        review_loop: Option<Box<claudette::model::factory_review_loop::ReviewLoop>>,
    },
    UpdateSettings {
        factory_id: String,
        patch: Box<FactorySettingsPatch>,
    },
    SaveTemplate {
        name: String,
        recipe: Box<Recipe>,
    },
    DeleteTemplate {
        name: String,
    },
    DismissProposal {
        id: String,
        repo_id: String,
    },
    /// The proposals a chat's cards show.
    ChatProposals {
        chat_session_id: String,
    },
    /// Steer a check-in into a silent run.
    NudgeRun {
        factory_id: String,
        run_id: String,
    },
    /// Stop a run's agent and settle it.
    StopRun {
        factory_id: String,
        run_id: String,
        reason: Option<String>,
    },
    /// Stop every listed run of one task (the drawer's Stop).
    StopRuns {
        factory_id: String,
        run_ids: Vec<String>,
    },
    /// Start a fix round on a settled implement or fix run.
    ResumeRun {
        factory_id: String,
        run_id: String,
        note: Option<String>,
    },
    /// Link the factory's PR (integration-branch delivery).
    LinkPr {
        factory_id: String,
        pr_url: String,
    },
    /// Validate a draft, optionally rendering a sample for the selected role.
    InspectPrompts {
        editor: String,
        ticket: u64,
        query: Box<PromptQuery>,
    },
}

#[derive(Debug, Clone)]
pub enum FactoryUpdate {
    Memberships(HashMap<String, Member>),
    ReviewSessions(std::collections::HashSet<String>),
    Portfolio {
        repo_id: Option<String>,
        result: Result<Arc<Portfolio>, String>,
    },
    Snapshot {
        factory_id: String,
        result: Result<Box<Snapshot>, String>,
    },
    Task {
        factory_id: String,
        task_id: String,
        result: Result<Box<TaskDetail>, String>,
    },
    Setup {
        repo_id: String,
        result: Result<Box<SetupDefaults>, String>,
    },
    Created {
        factory: Box<Factory>,
        workspace: Box<Workspace>,
    },
    CreateFailed(String),
    /// A mutation landed: re-read whatever shows this factory.
    Changed {
        factory_id: String,
    },
    /// A mutation was refused; the view shows it inline.
    Refused {
        factory_id: Option<String>,
        error: String,
    },
    Templates(Vec<RecipeTemplate>),
    ProposalDismissed {
        repo_id: String,
        id: String,
    },
    ChatProposals {
        chat_session_id: String,
        list: Vec<chat_proposals::ChatProposal>,
    },
    PromptsChecked {
        editor: String,
        ticket: u64,
        result: Result<Box<PromptReport>, String>,
    },
    /// An agent proposed a factory, or the owner answered a proposal.
    ProposalChanged(Box<claudette::model::factory_proposal::FactoryProposal>),
}

fn emit(w: &Worker, u: FactoryUpdate) {
    w.emitter.emit(Event::Factory(Box::new(u)));
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

/// Run one owner action through the live orchestrator, then announce it
/// (or the refusal).
async fn live_action(w: &Worker, factory_id: String, action: OwnerAction) {
    match owner::run(w, &factory_id, action).await {
        Ok(msg) => {
            if !msg.is_empty() {
                w.emitter.toast(ToastKind::Success, msg);
            }
            emit(w, FactoryUpdate::Changed { factory_id });
        }
        Err(e) => refuse(w, factory_id, e.message),
    }
}

/// The message with its stable code after it.
fn template_failure(e: claudette::factory::templates::TemplateError) -> String {
    use claudette::factory::templates::TemplateError as E;
    let code = match &e {
        E::Name(_) => "invalid",
        E::Recipe(_) => "recipe_invalid",
        E::NotFound(_) => "not_found",
        E::Settings(_) => return e.to_string(),
    };
    format!("{e} ({code})")
}

fn dismiss_failed(error: &str) -> String {
    let args = [("message", &error as &dyn std::fmt::Display)];
    crate::i18n::tf("factoryStart", "proposal.dismiss_failed", &args)
}

fn refuse(w: &Worker, factory_id: String, error: String) {
    w.emitter.toast(ToastKind::Error, error.clone());
    emit(
        w,
        FactoryUpdate::Refused {
            factory_id: Some(factory_id),
            error,
        },
    );
}

pub async fn dispatch(w: &Worker, cmd: FactoryCmd) {
    match cmd {
        FactoryCmd::LoadMemberships => {
            if let Ok(m) = with_db(w, load::memberships).await {
                emit(w, FactoryUpdate::Memberships(m));
            }
            if let Ok(ids) = with_db(w, load::review_sessions).await {
                emit(w, FactoryUpdate::ReviewSessions(ids));
            }
        }
        FactoryCmd::LoadPortfolio { repo_id } => {
            let id = repo_id.clone();
            let result = with_db(w, move |db| load::portfolio(db, id.as_deref(), Utc::now()))
                .await
                .map(Arc::new);
            emit(w, FactoryUpdate::Portfolio { repo_id, result });
        }
        FactoryCmd::LoadFactory { factory_id } => {
            let id = factory_id.clone();
            let path = w.db_path.clone();
            let result = with_db(w, move |db| load::snapshot(db, &path, &id, Utc::now()))
                .await
                .map(Box::new);
            emit(w, FactoryUpdate::Snapshot { factory_id, result });
        }
        FactoryCmd::LoadTask {
            factory_id,
            task_id,
        } => {
            let (f, t) = (factory_id.clone(), task_id.clone());
            let result = with_db(w, move |db| load::task_detail(db, &f, &t, Utc::now()))
                .await
                .map(Box::new);
            emit(
                w,
                FactoryUpdate::Task {
                    factory_id,
                    task_id,
                    result,
                },
            );
        }
        FactoryCmd::LoadSetup { repo_id } => {
            let id = repo_id.clone();
            let result = with_db(w, move |db| create::setup_defaults(db, &id))
                .await
                .map(Box::new);
            emit(w, FactoryUpdate::Setup { repo_id, result });
        }
        FactoryCmd::Create(input) => create(w, *input).await,
        FactoryCmd::Pause { factory_id } => live_action(w, factory_id, OwnerAction::Pause).await,
        FactoryCmd::Resume { factory_id } => live_action(w, factory_id, OwnerAction::Resume).await,
        FactoryCmd::Complete { factory_id } => {
            live_action(w, factory_id, OwnerAction::Complete).await
        }
        FactoryCmd::Archive {
            factory_id,
            archive_workers,
        } => live_action(w, factory_id, OwnerAction::Archive { archive_workers }).await,
        FactoryCmd::CreateTask(input) => {
            let factory_id = input.factory_id.clone();
            live_action(w, factory_id, OwnerAction::CreateTask(input)).await
        }
        FactoryCmd::UpdateTask {
            factory_id,
            task_id,
            patch,
        } => live_action(w, factory_id, OwnerAction::UpdateTask { task_id, patch }).await,
        FactoryCmd::ReorderBacklog {
            factory_id,
            task_ids,
        } => live_action(w, factory_id, OwnerAction::ReorderBacklog { task_ids }).await,
        FactoryCmd::CompleteAction {
            factory_id,
            action_id,
            note,
        } => {
            live_action(
                w,
                factory_id,
                OwnerAction::CompleteAction { action_id, note },
            )
            .await
        }
        FactoryCmd::RequestChanges {
            factory_id,
            task_id,
            note,
        } => live_action(w, factory_id, OwnerAction::RequestChanges { task_id, note }).await,
        FactoryCmd::RestartTask {
            factory_id,
            task_id,
            reason,
        } => live_action(w, factory_id, OwnerAction::RestartTask { task_id, reason }).await,
        FactoryCmd::AnswerLoop {
            factory_id,
            task_id,
            answer,
        } => live_action(w, factory_id, OwnerAction::AnswerLoop { task_id, answer }).await,
        FactoryCmd::SetTaskReviewLoop {
            factory_id,
            task_id,
            review_loop,
        } => {
            let action = OwnerAction::SetTaskReviewLoop {
                task_id,
                review_loop,
            };
            live_action(w, factory_id, action).await
        }
        FactoryCmd::UpdateSettings { factory_id, patch } => {
            if let Some(r) = &patch.recipe {
                let (errors, _) = load::recipe_issue_lines(r);
                if !errors.is_empty() {
                    let error = format!("recipe is invalid: {}", errors.join("; "));
                    return refuse(w, factory_id, error);
                }
            }
            live_action(w, factory_id, OwnerAction::UpdateSettings(patch)).await
        }
        FactoryCmd::NudgeRun { factory_id, run_id } => {
            live_action(w, factory_id, OwnerAction::NudgeRun { run_id }).await
        }
        FactoryCmd::StopRun {
            factory_id,
            run_id,
            reason,
        } => live_action(w, factory_id, OwnerAction::StopRun { run_id, reason }).await,
        FactoryCmd::StopRuns {
            factory_id,
            run_ids,
        } => live_action(w, factory_id, OwnerAction::StopRuns { run_ids }).await,
        FactoryCmd::ResumeRun {
            factory_id,
            run_id,
            note,
        } => live_action(w, factory_id, OwnerAction::ResumeRun { run_id, note }).await,
        FactoryCmd::LinkPr { factory_id, pr_url } => {
            live_action(w, factory_id, OwnerAction::LinkPr { pr_url }).await
        }
        FactoryCmd::InspectPrompts {
            editor,
            ticket,
            query,
        } => {
            let result = with_db(w, move |db| {
                query.run(db).map(Box::new).map_err(|e| e.message)
            })
            .await;
            emit(
                w,
                FactoryUpdate::PromptsChecked {
                    editor,
                    ticket,
                    result,
                },
            );
        }
        FactoryCmd::SaveTemplate { name, recipe } => {
            let n = name.clone();
            match with_db(w, move |db| {
                let wanted = n.trim().to_lowercase();
                let replacing = claudette::factory::recipe::load_recipe_templates(db)
                    .is_ok_and(|all| all.iter().any(|x| x.name.to_lowercase() == wanted));
                let list = claudette::factory::templates::save_template(db, &n, *recipe);
                list.map(|l| (replacing, l)).map_err(template_failure)
            })
            .await
            {
                Ok((replacing, list)) => {
                    let key = if replacing {
                        "templates.replaced"
                    } else {
                        "templates.saved"
                    };
                    let saved = crate::i18n::tf("factoryRecipe", key, &[("name", &name.trim())]);
                    w.emitter.toast(ToastKind::Success, saved);
                    emit(w, FactoryUpdate::Templates(list));
                }
                Err(e) => w.emitter.toast(ToastKind::Error, e),
            }
        }
        FactoryCmd::DeleteTemplate { name } => {
            match with_db(w, move |db| {
                claudette::factory::templates::delete_template(db, &name).map_err(err)
            })
            .await
            {
                Ok(list) => emit(w, FactoryUpdate::Templates(list)),
                Err(e) => w.emitter.toast(ToastKind::Error, e),
            }
        }
        FactoryCmd::ChatProposals { chat_session_id } => {
            let session = chat_session_id.clone();
            match with_db(w, move |db| chat_proposals::load(db, &session)).await {
                Ok(list) => emit(
                    w,
                    FactoryUpdate::ChatProposals {
                        chat_session_id,
                        list,
                    },
                ),
                Err(e) => tracing::warn!("factory proposals for a chat: {e}"),
            }
        }
        FactoryCmd::DismissProposal { id, repo_id } => {
            let pid = id.clone();
            match with_db(w, move |db| {
                proposal::dismiss(db, &pid).map(drop).map_err(err)
            })
            .await
            {
                Ok(()) => emit(w, FactoryUpdate::ProposalDismissed { repo_id, id }),
                Err(e) => w.emitter.toast(ToastKind::Error, dismiss_failed(&e)),
            }
        }
    }
}

/// Check the setup the way the sheet words it, then create through the
/// live orchestrator: the lead workspace, the rows, and (unless it is a
/// draft) the lead's first brief.
async fn create(w: &Worker, input: CreateInput) {
    let pre = input.clone();
    if let Err(e) = with_db(w, move |db| create::plan(db, &pre).map(drop)).await {
        return emit(w, FactoryUpdate::CreateFailed(e));
    }
    let starts = input.start;
    let state = live::AppState::of(w);
    let mh = live::manage::AppManager {
        app: w,
        state: &state,
    };
    let factory = match live::manage::create_factory_with(&mh, input.into_live()).await {
        Ok(f) => f,
        Err(e) => return emit(w, FactoryUpdate::CreateFailed(e.message)),
    };
    let lead = factory.lead_workspace_id.clone();
    let workspace = with_db(w, move |db| {
        db.list_workspaces()
            .map_err(err)?
            .into_iter()
            .find(|x| x.id == lead)
            .ok_or_else(|| "the lead workspace is gone".to_string())
    })
    .await;
    match workspace {
        Ok(workspace) => {
            let key = if starts {
                "proposal.started"
            } else {
                "proposal.saved_draft"
            };
            let msg = crate::i18n::tf("factoryStart", key, &[("name", &factory.name)]);
            w.emitter.toast(ToastKind::Success, msg);
            emit(
                w,
                FactoryUpdate::Created {
                    factory: Box::new(factory),
                    workspace: Box::new(workspace),
                },
            );
        }
        Err(e) => emit(w, FactoryUpdate::CreateFailed(e)),
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod template_tests {
    use super::*;

    #[test]
    fn template_failures_carry_their_code() {
        use claudette::factory::templates::TemplateError;
        let failed = template_failure(TemplateError::Name("too long".into()));
        assert_eq!(failed, "too long (invalid)");
    }
}
