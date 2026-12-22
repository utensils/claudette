//! Factory core: the only stateful piece of a factory. A lead session drives
//! worker and reviewer sessions through a backlog of tasks; this module
//! records what each run is for and what it returned.
//!
//! Models live in `crate::model::factory` and `crate::model::factory_status`;
//! raw and guarded table access in `crate::db::factory`. Every all-or-none
//! write is one `Database` method with one transaction. The submodules below
//! validate input and decide policy on top of those methods, and the Tauri
//! commands, the CLI IPC handler and the agent MCP tools all call them, so
//! the three entry points stay in step.
//!
//! - [`state`]: factory lifecycle, tasks and the stage machine.
//! - [`runs`]: planning, starting and settling runs, reports, the spawn
//!   gate, deadlines and reconciliation.
//! - [`leases`]: which leases a run takes and how hot-file keys are built.
//! - [`journal`]: decisions, owner actions and lessons.
//! - [`status`]: the compact snapshot and workspace membership.
//! - [`routing`]: the role menu a lead picks from.
//! - [`orchestration`]: turn ends, the report reminder, attention notes and
//!   the lead's wake batch, for the desktop run orchestrator.
//! - [`usage`]: spend and tokens by role and by task.
//! - [`lead`]: ending a factory together with its lead run.
//! - [`lead_hold`]: holding the lead's wakes after the owner stops it.
//! - [`budget_hold`]: holding the lead's wakes once spend reaches the budget,
//!   but for one final wake.
//! - [`membership`]: the app's in-memory "could this session be in a
//!   factory" answer, so ordinary sessions skip factory bookkeeping.
//! - [`review_merge`]: review groups (several reviewers) and their merge run.
//! - [`review_loop`]: a review role's loop: one normalize path for the
//!   recipe editor, "Describe it" and `.claudette.json`, and the rules the
//!   loop engine calls.
//! - [`approval`]: whether the owner approved a task (D32).
//! - [`owner_review`]: the owner's "request changes" note on a task
//!   awaiting approval.
//! - [`worker_restore`]: bringing an archived worker workspace back, on its
//!   own branch, for a fix round or a review.
//! - [`task_restart`]: starting a task over: its workspace detached and
//!   kept, the task back in the backlog.
//! - [`setup`]: the checks every way of starting a factory shares, initial
//!   dependencies by position, and the source chat for the first brief.
//! - [`proposal`]: factories an agent proposed (`propose_factory`) and the
//!   owner's answer.
//! - [`review_evidence`]: whether a review of a task's current work passed,
//!   which is what auto-approval rests on.
//! - [`estimate`]: the setup sheet's cost and time estimate.
//! - [`insights`]: spend per run and per hour, the Tracks timeline, and the
//!   app dashboard's factory overview.
//! - [`prompt_escalation`]: a member prompt the lead left unanswered too
//!   long escalates to the owner, once.
//! - [`lead_ceiling`]: the approvals the lead may never give a member; a
//!   refused one escalates to the owner at once.

pub mod approval;
pub mod briefs;
pub mod budget_hold;
pub mod command_prompts;
/// Debug builds only: never compiled into a release build.
#[cfg(debug_assertions)]
pub mod dev_seed;
pub mod done_workers;
mod error;
pub mod estimate;
pub mod insights;
pub mod journal;
pub mod lead;
pub mod lead_ceiling;
pub mod lead_hold;
pub mod leases;
pub mod membership;
pub mod orchestration;
pub(crate) mod outcome;
pub mod overview;
pub mod owner_review;
pub mod prompt_escalation;
pub mod prompts;
pub mod proposal;
pub mod recipe;
pub mod review_evidence;
pub mod review_loop;
pub mod review_merge;
pub mod review_rounds;
pub mod routing;
pub mod runs;
pub mod session_identity;
pub mod setup;
pub mod stall;
pub mod state;
pub mod state_machine;
pub mod status;
pub mod task_restart;
pub mod templates;
pub mod usage;
pub mod worker_restore;
pub mod workspace_hold;

pub use error::{FactoryError, FactoryErrorBody, ReportError};

pub type Result<T> = std::result::Result<T, FactoryError>;

/// Parse a timestamp: RFC 3339, or SQLite's `YYYY-MM-DD HH:MM:SS[.f]`
/// (taken as UTC). Used instead of comparing strings: the DB stamps
/// microseconds (`...00.000000Z`) while callers may not (`...00Z`), and `.`
/// sorts before `Z`.
pub(crate) fn parse_time(text: &str) -> Option<chrono::DateTime<chrono::Utc>> {
    chrono::DateTime::parse_from_rfc3339(text)
        .map(|t| t.with_timezone(&chrono::Utc))
        .ok()
        .or_else(|| {
            chrono::NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M:%S%.f")
                .ok()
                .map(|t| t.and_utc())
        })
}

/// `text` cut to at most `max` characters, on a character boundary.
pub(crate) fn truncate_chars(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((i, _)) => text[..i].to_string(),
        None => text.to_string(),
    }
}

/// The first line of `text`, at most `max` characters.
pub(crate) fn one_line(text: &str, max: usize) -> String {
    let line = text.lines().next().unwrap_or("").trim();
    if line.chars().count() <= max {
        return line.to_string();
    }
    let mut out: String = line.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

#[cfg(test)]
pub(crate) mod test_support;
