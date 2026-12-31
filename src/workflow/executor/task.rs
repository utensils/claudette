//! Where an agent begins, and its message: for bots called from a chat as
//! [`bot::first_prompt`] says, and in a workflow from what the steps before it
//! left ([`context`]).

use super::super::format::{Report, Step};
use super::super::store::LoadedRun;
use super::bot::BotCopy;
use super::session::{self, Earlier};
use super::{Done, Executor, Place, bot, brief, context};
use crate::model::workflow::{WorkflowRun, WorkflowRunAgent};

impl Executor {
    /// The chat `row`'s agent goes on in, if it does not begin in a new one, and
    /// what it is told.
    pub(super) async fn task(
        &self,
        run: &WorkflowRun,
        stored: &LoadedRun,
        row: &WorkflowRunAgent,
        copy: &BotCopy,
        place: &Place,
    ) -> Done<(Option<Earlier>, String)> {
        let base_branch = place.base_branch().await;
        let mut request = bot::Request {
            message: run.message.clone(),
            quote: run.quote.clone(),
            branch: place.workspace.branch_name.clone(),
            commit: row.commit.clone(),
            diff: None,
            base_branch,
        };
        if stored.origin.is_none() {
            request.diff = self.step_change(row, place, &request.base_branch).await?;
            return Ok((None, bot::first_prompt(copy, &request)));
        }
        let (told, chat) = {
            let db = self.open()?;
            let rows = db.list_workflow_run_agents(&row.run_id)?;
            let told = context::told(&db, stored, &rows, row)?;
            let chat = match &row.chat_session_id {
                Some(_) => session::recorded(&rows, row),
                None => session::earlier(&db, stored, &rows, row, copy)?,
            };
            (told, chat)
        };
        let definition = stored.workflow.definition();
        let step = definition.steps.get(&row.step);
        let report = match step {
            Some(Step::Agents(step)) => step.report(),
            _ => Report::Text,
        };
        let at = brief::Place {
            workflow: definition.title.as_deref().unwrap_or(&definition.id),
            step: &row.step,
            title: step.and_then(Step::title),
            report,
        };
        if chat.is_none() || !copy.edits_files() {
            request.diff = self.step_change(row, place, &request.base_branch).await?;
        }
        let prompt = match &chat {
            Some(chat) => brief::next(copy, &at, &request, &told, chat),
            None => brief::first(copy, &at, &request, &told),
        };
        Ok((chat, prompt))
    }
}
