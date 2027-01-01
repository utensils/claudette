//! Letting a plugin choose the agents of a step ([`routing`]).
//!
//! - **One commit, one choice.** The branch's head is read after the change
//!   and the answer. When it is not the commit the action is about, the choice
//!   is dropped and the engine asks again, a limited number of times. Once the
//!   agents work, [`super::step`] watches the commit.
//! - **Asked once.** The choice is saved in the transaction that closes its
//!   action and creates the agents. A quit before it leaves the action open,
//!   and it is asked anew; after it nothing is left to ask, and a retry of a
//!   failed agent goes by what is stored.
//! - **No default.** Anything that goes wrong ends as [`Event::Failed`], which
//!   the engine never retries, because the same question has the same answer.

use serde_json::Value;

use super::super::event::{Action, Event};
use super::super::format::Step;
use super::super::routing::{self, Asking, Choice, Chooser};
use super::super::store::{self, StoreError};
use super::{Done, Executor};

impl Executor {
    /// Carry out a claimed `choose_agents` action.
    pub(super) async fn choose_agents(&self, run_id: &str, action: &Action, by: &str) -> Done {
        let (run, stored, place) = {
            let db = self.open()?;
            let stored = store::load(&db, run_id)?;
            (
                db.get_workflow_run(run_id)?,
                stored,
                self.place(&db, run_id)?,
            )
        };
        let Some(run) = run else { return Ok(()) };
        let Some(place) = place else {
            return self.stop_run_later(run_id);
        };
        let base_branch = place.base_branch().await;
        let registry = self.env.plugins().await;
        let chooser = Chooser::of(&registry, by);
        let asking = Asking {
            worktree: &place.worktree,
            base_branch: &base_branch,
            workspace: &place.workspace,
            run: &run,
            known: routing::names(&self.open()?, &place.workspace, &stored.bots),
        };
        let answer = routing::ask(&registry, &chooser, asking).await;

        let commit = self.head(&place).await;
        // Quitting may be what made git or the plugin fail.
        if self.env.closing() {
            return Ok(());
        }
        if commit.is_some() && commit != action.commit {
            return self
                .apply(run_id, &Event::CommitChanged { commit }, None)
                .map(drop);
        }
        let checked = answer.and_then(|(bots, reason)| {
            if commit.is_none() {
                return Err("the branch's commit could not be read".into());
            }
            let steps = &stored.workflow.definition().steps;
            let Some(Step::Agents(step)) = steps.get(&action.step) else {
                return Err("the step runs no agents".into());
            };
            let db = self.open().map_err(|e| e.to_string())?;
            let check = match stored.origin {
                Some(_) => routing::check_in_workflow,
                None => routing::check,
            };
            check(
                &db,
                &place.workspace,
                (&action.step, step),
                &stored.bots,
                &bots,
            )?;
            Ok((bots, reason))
        });
        let (event, result) = match checked {
            Ok((bots, reason)) => {
                let event = Event::AgentsChosen {
                    action: action.id.clone(),
                    agents: bots.clone(),
                    reason: reason.clone(),
                };
                let choice = Choice {
                    chooser,
                    bots,
                    reason,
                    commit,
                };
                (event, to_value(&choice)?)
            }
            Err(why) => {
                let event = Event::Failed {
                    action: action.id.clone(),
                    reason: format!("{}: {why}", chooser.plugin),
                };
                (event, to_value(&chooser)?)
            }
        };
        self.apply(run_id, &event, Some(&result)).map(drop)
    }
}

fn to_value(value: &impl serde::Serialize) -> Done<Value> {
    serde_json::to_value(value)
        .map_err(|e| StoreError::Database(rusqlite::Error::ToSqlConversionFailure(Box::new(e))))
}
