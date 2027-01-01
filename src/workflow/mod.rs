//! Workflows: named steps as data, and the engine that moves a run through
//! them.
//!
//! - [`format`] is the definition as it is written and stored.
//! - `graph` answers which steps can lead to which.
//! - [`validate`] checks a definition and wraps it as a [`Workflow`], the
//!   only form the engine accepts; [`error`] names each problem.
//! - [`text`] is what titles and descriptions may contain.
//! - [`state`] and [`event`] are what a run stores, what happens to it, and
//!   what it asks an executor to do.
//! - [`engine`] is one pure function over those: no database, clock,
//!   randomness or I/O.
//! - [`combine`] joins the reports of a step's reviewers. The engine does not
//!   call it.
//! - [`approval`] keeps the owner's approval of a workflow's commands.
//! - [`check_commands`] are those the owner may replace at a start.
//! - [`command`] runs one command to its end. It knows nothing of runs.
//! - [`pull_request`] pushes one commit and opens its pull request. It knows
//!   nothing of runs either.
//! - `factory_pipeline` is today's factory pipeline as a definition, and
//!   [`shadow`] compares it with what factories do, which changes nothing.
//! - [`store`] keeps runs in the database and applies events to them there.
//! - [`executor`] starts runs, carries out their actions through an
//!   `AgentHost`, and brings the results back as events.
//! - [`routing`] lets a plugin choose a step's bots from the change.
//! - [`bot_tools`] says which of the app's MCP tools a bot's session may use.
//! - `agent_process` notes the process an agent works in, so that the next
//!   start of the app can end what a crash left.
//! - [`workspace_turn`] decides who may work in a workspace now: a bot that
//!   edits files works there alone. Every turn start asks it. `turn_signal`
//!   says when to look again.
//!
//! Not to be confused with Claude Code's own Workflow tool, whose runs the
//! chat shows.

mod agent_process;
pub mod approval;
pub mod bot_tools;
pub mod catalog;
pub mod check_commands;
pub mod combine;
pub mod command;
pub mod engine;
pub mod error;
pub mod event;
pub mod executor;
mod factory_pipeline;
pub mod format;
mod graph;
pub mod pull_request;
pub mod routing;
pub mod shadow;
pub mod state;
pub mod store;
pub mod text;
mod turn_signal;
pub mod validate;
pub mod workspace_turn;

pub use engine::{Transition, apply};
pub use error::DefinitionError;
pub use event::{Action, ActionKind, Event, Ignored};
pub use format::{Definition, FORMAT_VERSION};
pub use state::RunState;
pub use validate::Workflow;

#[cfg(test)]
mod tests;

pub use agent_process::SendTo;
