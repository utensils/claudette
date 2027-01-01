//! Bookkeeping for the run orchestrator in the desktop app: what a turn end
//! means for a run, the one-time report reminder, attention notes, and the
//! lead's wake batch. Pure decisions and small event-log reads and writes;
//! the orchestrator owns sessions, processes and sends.
//!
//! Everything here is derived from the event log rather than memory, so a
//! restart neither repeats a reminder nor loses a pending wake:
//! - a reminder is a `note` with `data.event = "report_reminder"` and the
//!   run id, written at most once per run;
//! - an attention change is a `note` with `data.event` of
//!   `"run_needs_attention"` or `"run_attention_cleared"`;
//! - the wake cursor is a `note` with `data.event = "lead_woken"` and
//!   `data.through_event_id`; pending items are the `run_settled` events and
//!   attention notes after it. A run's attention is reported once: a cleared
//!   note is never a line, and only cancels a needs note not yet delivered.

use serde::Serialize;

use crate::agent::codex_app_server::CodexPermissionLevel;
use crate::agent_host::turn::{self, RunPhase, TurnAction};
use crate::bots::BotPermission;
use crate::db::{Database, ReviewedPr};
use crate::model::{
    Factory, FactoryEvent, FactoryEventKind, FactoryRun, FactoryStatus, FactoryTask, RoleKind,
    RunStatus,
};
use crate::workflow::executor::session_bot;

use super::owner_review::OWNER_CHANGES_REQUESTED;
use super::runs::{self, RunOutcome, SettleResult};
use super::{FactoryError, Result, truncate_chars};

/// `data.event` of the note recording that the report reminder was sent.
pub const REPORT_REMINDER: &str = "report_reminder";
/// `data.event` of the note recording that the lead was woken.
pub const LEAD_WOKEN: &str = "lead_woken";
/// `data.event` of the note written when a run starts needing attention.
pub const RUN_NEEDS_ATTENTION: &str = "run_needs_attention";
/// `data.event` of the note written when a run stops needing attention.
pub const RUN_ATTENTION_CLEARED: &str = "run_attention_cleared";
/// `data.event` of the note written when the lead answers a subagent prompt.
pub const LEAD_RESPONDED: &str = "lead_responded";
/// Maximum number of prompt-specific attention wakes delivered for a single
/// run before further prompt wakes are suppressed (runaway-loop safeguard).
pub const MAX_PROMPT_WAKES_PER_RUN: usize = 5;
/// `data.event` of the note written when the owner adds a task (D42).
pub const OWNER_TASK_ADDED: &str = "owner_task_added";
/// [`WakeItem::role`] of an answer another account's Owner gave.
const OTHER_ACCOUNT: &str = "owner_role";
/// The longest report summary a wake line carries, in characters.
pub const WAKE_SUMMARY_CHARS: usize = 200;
/// The most items one wake message lists; the rest go in the next one.
pub const WAKE_BATCH_LIMIT: u32 = 20;
/// The longest outcome (error or stop reason) a wake line carries.
pub const WAKE_OUTCOME_CHARS: usize = 200;
/// The longest reason a review-group line carries (ids are never cut).
pub const WAKE_REASON_CHARS: usize = 120;
/// The longest task title a wake line carries.
pub const WAKE_TITLE_CHARS: usize = 80;
/// `data.event` of the owner action opened when the lead's session is gone.
pub const LEAD_SESSION_MISSING: &str = "lead_session_missing";
/// The line every wake message ends with.
pub const WAKE_FOOTER: &str = "Call factory_status for the full picture.";

/// The error a run settles with when its turn ended in an error.
pub const TURN_ERROR: &str = "turn_error";
/// The stop reason when a person pressed Stop in the session.
pub const STOPPED_BY_USER: &str = "stopped by user";

// ----- sessions -----

/// What a chat session is to the factory and to workflow bots, from indexed
/// reads ([`session_info`]).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SessionFactoryInfo {
    /// The session's newest unsettled run.
    pub active_run: Option<FactoryRun>,
    /// The session has (or had) a review or merge-review run. Every send
    /// into it, from anyone, is capped at the `review` level (D31).
    pub reviewer: bool,
    /// The access of the workflow bot the session belongs to, which caps
    /// every send into it. [`session_info`] reads it from the database, so its
    /// callers need not ask again.
    pub bot: Option<BotPermission>,
    /// The pull request the session's workspace was made to review from the
    /// project page (`ops::review_workspace`). Capped like `reviewer`; kept
    /// apart from it because such a reviewer may ask the user to post on that
    /// pull request and may schedule, which a factory reviewer may not.
    pub project_review: Option<ReviewedPr>,
}

impl SessionFactoryInfo {
    /// The level a send into this session must use instead of the requested
    /// one, or `None` to leave the request alone.
    pub fn level_cap(&self, requested: Option<&str>) -> Option<&'static str> {
        let bot = self.bot.map(|bot| bot.cap(requested));
        if self.reviewer || self.project_review.is_some() {
            // A bot that works in a review workspace gets the lower of the
            // two ceilings.
            return Some(reviewer_level(bot.or(requested)));
        }
        bot
    }

    /// The URL of the pull request this session may ask the user to post on.
    /// `None` for a factory reviewer, also one that runs in a review
    /// workspace, for a bot, and for a link whose URL is not a GitHub pull
    /// request's.
    pub fn post_url(&self) -> Option<&str> {
        let pr = self
            .project_review
            .as_ref()
            .filter(|_| self.bot.is_none() && !self.is_factory_review())?;
        u64::try_from(pr.number)
            .is_ok_and(|n| crate::permissions::is_pull_request_url(&pr.url, n))
            .then_some(pr.url.as_str())
    }

    fn is_factory_review(&self) -> bool {
        self.reviewer
            || self.active_run.as_ref().is_some_and(|run| {
                matches!(run.role_kind, RoleKind::Review | RoleKind::MergeReview)
            })
    }

    /// The level a send into this session runs at: the requested one
    /// (`full` when none), or the reviewer level in a session that has had
    /// a review run or sits in a review workspace, whatever was requested
    /// (D31).
    pub fn effective_level<'a>(&self, requested: Option<&'a str>) -> &'a str {
        match self.level_cap(requested) {
            Some(capped) => capped,
            None => requested.unwrap_or("full"),
        }
    }

    /// The Codex-mapped `level` of a send into this session, given what
    /// [`Self::effective_level`] says. In the session of a read-only bot the
    /// host answers approvals itself, as for reviewers: `Review` is the
    /// `Readonly` sandbox with [`crate::agent::review_gate`] on. Antigravity
    /// and ACP sessions get their gate from this level too.
    pub fn gated_level(&self, level: CodexPermissionLevel) -> CodexPermissionLevel {
        match (self.bot, level) {
            (Some(_), CodexPermissionLevel::Readonly) => CodexPermissionLevel::Review,
            _ => level,
        }
    }
}

/// [`SessionFactoryInfo::effective_level`] from one read, for a send path
/// that has no other use for the session's factory info (a standalone
/// server sharing the app's database). An error must fail the send.
pub fn send_level(db: &Database, chat_session_id: &str, requested: Option<&str>) -> Result<String> {
    let info = session_info(db, chat_session_id)?;
    Ok(info.effective_level(requested).to_string())
}

/// Read [`SessionFactoryInfo`] for a session.
pub fn session_info(db: &Database, chat_session_id: &str) -> Result<SessionFactoryInfo> {
    let runs = db.list_factory_runs_for_session(chat_session_id)?;
    // Not from `runs`: a list read skips rows it cannot parse, and such a
    // row must not lift the cap.
    let reviewer = db.factory_session_had_review_run(chat_session_id)?;
    let active_run = runs.into_iter().find(|r| {
        matches!(
            r.status,
            RunStatus::Queued | RunStatus::Running | RunStatus::NeedsAttention
        )
    });
    let project_review = db.reviewed_pr_for_session(chat_session_id)?;
    Ok(SessionFactoryInfo {
        active_run,
        reviewer,
        bot: session_bot(db, chat_session_id)?,
        project_review,
    })
}

/// Why a scheduling tool (`ScheduleWakeup`, `CronCreate`, `CronList`,
/// `CronDelete`) is refused in a reviewer's session.
pub const SCHEDULING_REFUSED: &str = "scheduling tools are not available in a factory review \
     session: finish the review and call report_submit";

/// The refusal for a scheduling tool in this session, or `None` to allow
/// it. A session that has ever had a review-kind run (the same read as the
/// D31 cap) may not schedule wakeups or routines: a reviewer reports once.
pub fn scheduling_refusal(db: &Database, chat_session_id: &str) -> Result<Option<&'static str>> {
    Ok(db
        .factory_session_had_review_run(chat_session_id)?
        .then_some(SCHEDULING_REFUSED))
}

/// Why a document write tool (`doc_create`, `doc_edit`, `doc_replace`,
/// `doc_update_meta`) is refused in a reviewer's session.
pub const DOCUMENT_WRITE_REFUSED: &str = "document write tools are not available in a factory \
     review session: finish the review and call report_submit";

/// The same refusal in a pull request review started from the project page,
/// which reports in its chat and has no `report_submit`.
pub const PROJECT_REVIEW_DOCUMENT_WRITE_REFUSED: &str = "document write tools are not available \
     in a pull request review: give the review in this chat";

/// The refusal for a document write in this session, or `None` to allow
/// it. Factory reviewers and project-page reviews are both read-only for
/// documents, at the `readonly` level too.
pub fn document_write_refusal(
    db: &Database,
    chat_session_id: &str,
) -> Result<Option<&'static str>> {
    let info = session_info(db, chat_session_id)?;
    Ok(if info.is_factory_review() {
        Some(DOCUMENT_WRITE_REFUSED)
    } else if info.project_review.is_some() {
        Some(PROJECT_REVIEW_DOCUMENT_WRITE_REFUSED)
    } else {
        None
    })
}

/// Why an approval (or a question answer that grants a permission) is
/// refused in a factory review or merge-review session. The prefix is the
/// error code clients match on.
pub const REVIEW_APPROVAL_REFUSED: &str = "review_permission_ceiling: review sessions stay \
     read-only and cannot be approved for write, command, or plan escalation";

/// The same for the session of a workflow bot that may not edit files. It has
/// the same code, because clients handle both alike.
pub const BOT_APPROVAL_REFUSED: &str = "review_permission_ceiling: this bot has read-only access \
     and cannot be approved for write, command, or plan escalation";

/// The refusal for granting a pending prompt in this session, or `None` to
/// allow it. One decision for every approval path (desktop GUI, CLI IPC,
/// remote, the lead's `run_respond`, and the standalone server): a session
/// that has had a review-kind run, or whose active run is one, stays
/// read-only, and so does one of a bot without write access.
pub fn review_approval_refusal(
    db: &Database,
    chat_session_id: &str,
) -> Result<Option<&'static str>> {
    let info = session_info(db, chat_session_id)?;
    if info.bot.is_some_and(|bot| !bot.edits_files()) {
        return Ok(Some(BOT_APPROVAL_REFUSED));
    }
    Ok(info.is_factory_review().then_some(REVIEW_APPROVAL_REFUSED))
}

/// A reviewer's level: `readonly` if that was asked for, else `review`.
/// Nothing wider is ever granted (D30).
pub fn reviewer_level(requested: Option<&str>) -> &'static str {
    match requested.map(str::trim) {
        Some("readonly") => "readonly",
        _ => "review",
    }
}

/// The level a run of `kind` is sent at, given its recipe's `level`:
/// lead runs always run at [`LEAD_PERMISSION`](super::recipe::LEAD_PERMISSION)
/// (`full`, D40), and review/merge-review runs are capped at `review` (D30).
pub fn clamp_role_level(kind: RoleKind, level: &str) -> String {
    match kind {
        RoleKind::Lead => super::recipe::LEAD_PERMISSION.to_string(),
        RoleKind::Review | RoleKind::MergeReview => reviewer_level(Some(level)).to_string(),
        _ if level.trim().is_empty() => "full".to_string(),
        _ => level.to_string(),
    }
}

/// `text` on one line (whitespace collapsed) and cut to `max` characters,
/// with `…` when cut. `None` when nothing is left.
pub fn one_line_cut(text: &str, max: usize) -> Option<String> {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.is_empty() {
        return None;
    }
    let cut = truncate_chars(&flat, max);
    Some(if cut.len() < flat.len() {
        format!("{cut}…")
    } else {
        cut
    })
}

/// Release a task's workspace that can no longer be used (archived or
/// deleted), so the task can get a fresh one. Refused while the task has an
/// unsettled run (D24).
pub fn release_unusable_workspace(db: &Database, task_id: &str) -> Result<FactoryTask> {
    if let Some(run) = runs::list_runs_for_task(db, task_id)?
        .into_iter()
        .find(|r| {
            matches!(
                r.status,
                RunStatus::Queued | RunStatus::Running | RunStatus::NeedsAttention
            )
        })
    {
        return Err(FactoryError::TaskHasActiveRun {
            task_id: task_id.to_string(),
            run_id: run.id,
        });
    }
    super::state::detach_workspace(db, task_id)
}

/// Open one owner action saying the lead's session is gone, unless one is
/// already open. Returns whether this call opened it.
pub fn report_lead_session_missing(db: &Database, factory: &Factory) -> Result<bool> {
    let body = "The lead's chat session no longer exists, so the lead cannot be told about \
                finished runs. Restore the session or archive the factory.";
    Ok(db
        .add_owner_action_once(&factory.id, LEAD_SESSION_MISSING, body)?
        .is_some())
}

// ----- turn ends -----

pub use crate::agent_host::turn::TurnEnd;

/// What the orchestrator does about a turn end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnEndAction {
    /// Nothing: no unsettled run, or a run still being spawned.
    Ignore,
    /// The lead's own turn ended: deliver any pending wake.
    WakeLead,
    /// Flag the run for attention and wake the lead.
    MarkAttention,
    /// Settle `stopped` and wake the lead.
    SettleStopped,
    /// Settle `failed` with [`TURN_ERROR`] and wake the lead.
    SettleFailed,
    /// The turn ended normally with no report: send the reminder if
    /// [`claim_reminder`] wins, otherwise settle with no report (which the
    /// core records as failed `missing_report`) and wake the lead.
    RemindOrSettle,
}

/// [`decide_turn_end`]'s answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TurnEndPlan {
    /// The run is `needs_attention` and the turn ended without a pending
    /// prompt: clear the flag before acting.
    pub clear_attention: bool,
    pub action: TurnEndAction,
}

/// Decide what a turn end means for `run`, the session's newest unsettled
/// run: [`turn::decide_turn_end`], except that a lead run is never settled
/// here (D23). Its turn end only triggers wake delivery.
pub fn decide_turn_end(run: Option<&FactoryRun>, end: TurnEnd) -> TurnEndPlan {
    let plan = |action| TurnEndPlan {
        clear_attention: false,
        action,
    };
    let Some(run) = run else {
        return plan(TurnEndAction::Ignore);
    };
    if run.role_kind == RoleKind::Lead {
        return plan(TurnEndAction::WakeLead);
    }
    let phase = match run.status {
        RunStatus::Running => RunPhase::Running,
        RunStatus::NeedsAttention => RunPhase::NeedsAttention,
        _ => RunPhase::NotRunning,
    };
    let decided = turn::decide_turn_end(phase, end);
    TurnEndPlan {
        clear_attention: decided.clear_attention,
        action: match decided.action {
            TurnAction::Ignore => TurnEndAction::Ignore,
            TurnAction::MarkAttention => TurnEndAction::MarkAttention,
            TurnAction::SettleStopped => TurnEndAction::SettleStopped,
            TurnAction::SettleFailed => TurnEndAction::SettleFailed,
            TurnAction::RemindOrSettle => TurnEndAction::RemindOrSettle,
        },
    }
}

/// The outcome a settling [`TurnEndAction`] stores.
pub fn turn_end_outcome(action: TurnEndAction) -> Option<RunOutcome> {
    match action {
        TurnEndAction::SettleStopped => Some(RunOutcome::Stopped {
            reason: Some(STOPPED_BY_USER.into()),
        }),
        TurnEndAction::SettleFailed => Some(RunOutcome::Failed {
            error: TURN_ERROR.into(),
        }),
        TurnEndAction::RemindOrSettle => Some(RunOutcome::Completed { report: None }),
        _ => None,
    }
}

/// Whether the report reminder was already sent for `run_id`.
pub fn reminder_sent(db: &Database, run_id: &str) -> Result<bool> {
    Ok(db.factory_run_note_exists(run_id, REPORT_REMINDER)?)
}

/// Record that the report reminder is being sent for `run`. Exactly one
/// caller per run gets `true`, across restarts; every later caller gets
/// `false` and should settle the run instead.
pub fn claim_reminder(db: &Database, run: &FactoryRun) -> Result<bool> {
    Ok(db
        .insert_factory_run_note_once(
            &run.factory_id,
            run.task_id.as_deref(),
            &run.id,
            REPORT_REMINDER,
            "Report reminder sent",
        )?
        .is_some())
}

/// The reminder text for a run of `kind`.
pub fn reminder_prompt(kind: RoleKind) -> String {
    let instructions = match kind {
        RoleKind::Review | RoleKind::MergeReview => super::briefs::REVIEWER_REPORT_INSTRUCTIONS,
        _ => super::briefs::WORKER_REPORT_INSTRUCTIONS,
    };
    super::xml::block(
        "report_reminder",
        &turn::report_reminder(instructions.trim_end()),
    )
}

// ----- attention -----

/// Metadata for a specific interactive prompt raised by a subagent session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct AttentionPrompt {
    pub request_id: String,
    /// `"question"`, `"plan"`, or `"approval"`.
    pub kind: String,
    pub tool_name: String,
    pub summary: String,
}

/// Flag `run_id` for attention and write a `run_needs_attention` note, or
/// clear the flag and write `run_attention_cleared`. Only the caller whose
/// transition happened writes the note, so racing callers write one.
/// Returns the run if this call changed it.
pub fn set_attention(db: &Database, run_id: &str, needs: bool) -> Result<Option<FactoryRun>> {
    let changed = if needs {
        runs::mark_needs_attention(db, run_id)
    } else {
        runs::clear_needs_attention(db, run_id)
    };
    let run = match changed {
        Ok(run) => run,
        Err(FactoryError::IllegalRunStatus { .. }) => return Ok(None),
        Err(e) => return Err(e),
    };
    let (key, body) = if needs {
        (RUN_NEEDS_ATTENTION, "Run needs attention")
    } else {
        (RUN_ATTENTION_CLEARED, "Run no longer needs attention")
    };
    db.insert_factory_event(
        &run.factory_id,
        run.task_id.as_deref(),
        Some(&run.id),
        FactoryEventKind::Note,
        body,
        Some(&serde_json::json!({ "event": key, "run_id": run.id })),
    )?;
    Ok(Some(run))
}

/// Flag `run_id` for attention for a specific prompt, recording `request_id`,
/// `kind`, `tool_name`, and `summary` on the `run_needs_attention` note so the
/// lead's wake message tells it what the subagent asked.
///
/// Unlike [`set_attention`], this also records a note when the run is already
/// in [`RunStatus::NeedsAttention`] (for example when a second prompt arrives
/// concurrently on the same run). Settled or queued runs return `Ok(None)`.
pub fn set_attention_for_prompt(
    db: &Database,
    run_id: &str,
    prompt: &AttentionPrompt,
) -> Result<Option<FactoryRun>> {
    let run = match runs::mark_needs_attention(db, run_id) {
        Ok(run) => run,
        Err(FactoryError::IllegalRunStatus { .. }) => {
            let Some(existing) = db.get_factory_run(run_id)? else {
                return Ok(None);
            };
            if existing.status != RunStatus::NeedsAttention {
                return Ok(None);
            }
            existing
        }
        Err(e) => return Err(e),
    };
    let body = one_line_cut(&prompt.summary, WAKE_SUMMARY_CHARS)
        .unwrap_or_else(|| "Run needs attention".to_string());
    db.insert_factory_event(
        &run.factory_id,
        run.task_id.as_deref(),
        Some(&run.id),
        FactoryEventKind::Note,
        &body,
        Some(&serde_json::json!({
            "event": RUN_NEEDS_ATTENTION,
            "run_id": run.id,
            "request_id": prompt.request_id,
            "kind": prompt.kind,
            "tool_name": prompt.tool_name,
            "summary": prompt.summary,
        })),
    )?;
    Ok(Some(run))
}

// ----- the lead's wake -----

/// One line of a wake message.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WakeItem {
    pub event_id: i64,
    pub run_id: String,
    pub role: String,
    pub task_title: String,
    pub outcome: String,
    pub summary: Option<String>,
    /// For a review group: each reviewer's stored tally, one bounded line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// What the lead has not been told yet.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WakeBatch {
    pub factory_id: String,
    /// The newest event this batch covers: the cursor to write once the
    /// message is sent.
    pub through_event_id: i64,
    pub items: Vec<WakeItem>,
}

/// The items since the factory's wake cursor: settled runs, a run's first
/// need for attention (see [`attention_lines`]), review-group results, the
/// owner's answers on tasks (D37) and the tasks the owner added (D42),
/// oldest first, lead runs left out. `None` when there are none.
/// Events about lead runs still move the cursor.
pub fn pending_wake(db: &Database, factory_id: &str) -> Result<Option<WakeBatch>> {
    let cursor = db.factory_wake_cursor(factory_id, LEAD_WOKEN)?;
    let events = db.list_factory_wake_events(
        factory_id,
        cursor,
        &[
            RUN_NEEDS_ATTENTION,
            RUN_ATTENTION_CLEARED,
            OWNER_CHANGES_REQUESTED,
            OWNER_TASK_ADDED,
            super::review_merge::REVIEW_GROUP_RESOLVED,
            super::stall::RUN_SILENT,
            super::review_rounds::REVIEW_ROUND_RESOLVED,
            super::state_machine::TASK_READY_TO_INTEGRATE,
        ],
        WAKE_BATCH_LIMIT,
    )?;
    let Some(last) = events.last() else {
        return Ok(None);
    };
    let through_event_id = last.id;
    let attention = attention_lines(db, factory_id, cursor, &events)?;
    let suppressed = super::state_machine::suppressed_event_ids(db, factory_id)?;
    // Two reads for every group of the factory, not per event.
    let groups = super::review_merge::GroupIndex::load(db, factory_id)?;
    let mut items = Vec::new();
    for event in &events {
        if suppressed.contains(&event.id) {
            continue;
        }
        match note_key(event) {
            Some(RUN_ATTENTION_CLEARED) => continue,
            Some(RUN_NEEDS_ATTENTION) if !attention.contains(&event.id) => continue,
            _ => {}
        }
        if let Some(item) = wake_item(db, &groups, event)? {
            items.push(item);
        }
    }
    Ok(Some(WakeBatch {
        factory_id: factory_id.to_string(),
        through_event_id,
        items,
    }))
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum AttentionKey {
    /// Legacy `run_needs_attention` note with no `request_id`: reported at most
    /// once per run.
    LegacyRun(String),
    /// Prompt-specific `run_needs_attention` note: deduped per `(run_id, request_id)`
    /// and bounded by [`MAX_PROMPT_WAKES_PER_RUN`] per run.
    Prompt(String, String),
}

impl AttentionKey {
    fn run_id(&self) -> &str {
        match self {
            Self::LegacyRun(run_id) | Self::Prompt(run_id, _) => run_id,
        }
    }
}

fn attention_key(event: &FactoryEvent, run_id: &str) -> AttentionKey {
    let req_id = event
        .data
        .as_ref()
        .and_then(|d| d.get("request_id"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    match req_id {
        Some(id) => AttentionKey::Prompt(run_id.to_string(), id.to_string()),
        None => AttentionKey::LegacyRun(run_id.to_string()),
    }
}

/// The ids of the `run_needs_attention` notes in `window` (the events after
/// `cursor` a batch covers) that get a wake line.
///
/// - Within a window, a run's `run_attention_cleared` cancels its earlier
///   needs notes.
/// - Legacy notes (without `request_id`) keep the original rule: reported at
///   most once per run.
/// - Prompt notes (with `request_id`) are deduped by `(run_id, request_id)`
///   and capped at [`MAX_PROMPT_WAKES_PER_RUN`] delivered wakes per run, so
///   the lead can answer sequential or concurrent prompts without risking a
///   runaway wake loop.
fn attention_lines(
    db: &Database,
    factory_id: &str,
    cursor: i64,
    window: &[FactoryEvent],
) -> Result<std::collections::HashSet<i64>> {
    let lines = surviving_needs(window.iter());
    if lines.is_empty() {
        return Ok(Default::default());
    }
    // "Told" and per-run prompt wake counts are derived from the log, so a
    // restart changes nothing: replay the delivered batches (each ends at a
    // `lead_woken` cursor) with the same rule.
    let history = db.list_factory_notes_any(
        factory_id,
        &[RUN_NEEDS_ATTENTION, RUN_ATTENTION_CLEARED, LEAD_WOKEN],
    )?;
    let mut bounds: Vec<i64> = history
        .iter()
        .filter(|e| note_key(e) == Some(LEAD_WOKEN))
        .filter_map(|e| e.data.as_ref()?.get("through_event_id")?.as_i64())
        .filter(|&through| through <= cursor)
        .collect();
    bounds.sort_unstable();
    bounds.dedup();
    // `history` is oldest first, so each delivered batch is one slice of it.
    let attention: Vec<&FactoryEvent> = history
        .iter()
        .filter(|e| note_key(e) != Some(LEAD_WOKEN))
        .collect();
    let mut told: std::collections::HashSet<AttentionKey> = std::collections::HashSet::new();
    let mut prompt_wakes: std::collections::HashMap<String, usize> =
        std::collections::HashMap::new();
    let mut rest = attention.as_slice();
    for end in bounds {
        let split = rest.partition_point(|e| e.id <= end);
        let mut batch: Vec<(AttentionKey, i64)> = surviving_needs(rest[..split].iter().copied())
            .into_iter()
            .collect();
        batch.sort_by_key(|(_, id)| *id);
        for (key, _) in batch {
            if told.contains(&key) {
                continue;
            }
            match &key {
                AttentionKey::LegacyRun(_) => {
                    told.insert(key);
                }
                AttentionKey::Prompt(run_id, _) => {
                    let count = prompt_wakes.entry(run_id.clone()).or_default();
                    if *count < MAX_PROMPT_WAKES_PER_RUN {
                        *count += 1;
                        told.insert(key);
                    }
                }
            }
        }
        rest = &rest[split..];
    }
    let mut current: Vec<(AttentionKey, i64)> = lines.into_iter().collect();
    current.sort_by_key(|(_, id)| *id);
    let mut selected = std::collections::HashSet::new();
    for (key, event_id) in current {
        if told.contains(&key) {
            continue;
        }
        match &key {
            AttentionKey::LegacyRun(_) => {
                told.insert(key);
                selected.insert(event_id);
            }
            AttentionKey::Prompt(run_id, _) => {
                let count = prompt_wakes.entry(run_id.clone()).or_default();
                if *count < MAX_PROMPT_WAKES_PER_RUN {
                    *count += 1;
                    told.insert(key);
                    selected.insert(event_id);
                }
            }
        }
    }
    Ok(selected)
}

/// Per attention key, the newest `run_needs_attention` note among `events`
/// that no later `run_attention_cleared` of the same run cancels.
fn surviving_needs<'a>(
    events: impl Iterator<Item = &'a FactoryEvent>,
) -> std::collections::HashMap<AttentionKey, i64> {
    let mut pending = std::collections::HashMap::new();
    for event in events {
        let Some(run_id) = event.run_id.as_deref() else {
            continue;
        };
        match note_key(event) {
            Some(RUN_NEEDS_ATTENTION) => {
                pending.insert(attention_key(event, run_id), event.id);
            }
            Some(RUN_ATTENTION_CLEARED) => {
                pending.retain(|k, _| k.run_id() != run_id);
            }
            _ => {}
        }
    }
    pending
}

fn wake_item(
    db: &Database,
    groups: &super::review_merge::GroupIndex,
    event: &FactoryEvent,
) -> Result<Option<WakeItem>> {
    if event.kind == FactoryEventKind::Note && note_key(event) == Some(OWNER_TASK_ADDED) {
        return owner_task_item(db, event);
    }
    if let Some(item) = owner_wake_item(db, event)? {
        return Ok(Some(item));
    }
    if note_key(event) == Some(super::review_merge::REVIEW_GROUP_RESOLVED) {
        return group_item(db, event);
    }
    if note_key(event) == Some(super::review_rounds::REVIEW_ROUND_RESOLVED) {
        return super::review_rounds::resolve::wake_item(db, event);
    }
    if note_key(event) == Some(super::state_machine::TASK_READY_TO_INTEGRATE) {
        return super::state_machine::ready_to_integrate_wake_item(db, event);
    }
    let Some(run_id) = event.run_id.as_deref() else {
        return Ok(None);
    };
    let Some(run) = db.get_factory_run(run_id)? else {
        return Ok(None);
    };
    if run.role_kind == RoleKind::Lead {
        return Ok(None);
    }
    // A reviewer in a group is reported once, with its group: through the
    // merge run's settle or the group's resolution note.
    if event.kind == FactoryEventKind::RunSettled
        && run.role_kind == RoleKind::Review
        && groups.group_of_member(&run.id).is_some()
    {
        return Ok(None);
    }
    let task_title = match run.task_id.as_deref() {
        Some(id) => db
            .get_factory_task(id)?
            .and_then(|t: FactoryTask| one_line_cut(&t.title, WAKE_TITLE_CHARS))
            .unwrap_or_else(|| id.to_string()),
        None => String::new(),
    };
    let (outcome, summary) = match event.kind {
        FactoryEventKind::RunSettled => (settled_outcome(&run), report_summary(&run)),
        _ => match note_key(event) {
            Some(RUN_NEEDS_ATTENTION) => attention_wake_fields(event),
            Some(super::stall::RUN_SILENT) => (super::stall::silent_outcome(event), None),
            _ => return Ok(None),
        },
    };
    let mut role = run.role.clone();
    let mut detail = None;
    if run.role_kind == RoleKind::MergeReview
        && let Some(note) = groups.merging_of_run(&run.id)
    {
        let members: Vec<&str> = note
            .get("members")
            .and_then(|m| m.as_array())
            .map(|a| a.iter().filter_map(|v| v.as_str()).collect())
            .unwrap_or_default();
        role = if run.status == RunStatus::Completed {
            format!(
                "{role} (merged review of {} reviewers; read its report)",
                members.len()
            )
        } else {
            // Never point at a report that does not exist.
            format!(
                "{role} (merge of {} reviewers did not complete; read the reviewers' reports: {})",
                members.len(),
                members.join(", ")
            )
        };
        detail = Some(super::review_merge::merged_tallies(
            note,
            run.report.as_ref(),
        ));
    }
    Ok(Some(WakeItem {
        event_id: event.id,
        run_id: run.id,
        role,
        task_title,
        outcome,
        summary,
        detail,
    }))
}

/// The one line for a group that resolved without a merge run.
fn group_item(db: &Database, event: &FactoryEvent) -> Result<Option<WakeItem>> {
    let Some(data) = event.data.as_ref() else {
        return Ok(None);
    };
    let text = |key: &str| data.get(key).and_then(|v| v.as_str()).unwrap_or_default();
    let list = |key: &str| {
        data.get(key)
            .and_then(|v| v.as_array())
            .map(|a| {
                a.iter()
                    .filter_map(|v| v.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            })
            .unwrap_or_default()
    };
    let members = data
        .get("members")
        .and_then(|m| m.as_array())
        .map_or(0, Vec::len);
    let task_title = match event.task_id.as_deref() {
        Some(id) => db
            .get_factory_task(id)?
            .and_then(|t| one_line_cut(&t.title, WAKE_TITLE_CHARS))
            .unwrap_or_else(|| id.to_string()),
        None => String::new(),
    };
    let (run_id, outcome, summary) = match text("outcome") {
        "single" => {
            let result = text("result_run_id").to_string();
            let run = db.get_factory_run(&result)?;
            let verdict = run.as_ref().map(settled_outcome).unwrap_or_default();
            (
                result,
                format!(
                    "1 of {members} reviewers reported (failed: {}); {verdict}",
                    list("failed")
                ),
                run.as_ref().and_then(report_summary),
            )
        }
        "failed" => (
            text("group_id").to_string(),
            format!(
                "review produced no result: none of {members} reviewers reported (runs: {})",
                list("failed")
            ),
            None,
        ),
        // Silent: the round never started, and the caller got the error.
        "abandoned" => return Ok(None),
        // The ids come first and are never cut; only the reason is bounded.
        _ => (
            text("group_id").to_string(),
            format!(
                "reviews not merged; read the reviewers' reports: {} (reason: {})",
                list("valid"),
                one_line_cut(text("reason"), WAKE_REASON_CHARS).unwrap_or_default()
            ),
            None,
        ),
    };
    Ok(Some(WakeItem {
        event_id: event.id,
        run_id,
        role: format!("{} (review group)", text("role_id")),
        task_title,
        outcome,
        summary,
        detail: Some(super::review_merge::tallies_of_note(data)),
    }))
}

fn owner_item_role(event: &FactoryEvent) -> String {
    match super::decided_by::is_the_owners(event) {
        true => "owner".to_string(),
        false => OTHER_ACCOUNT.to_string(),
    }
}

/// A task the owner added to the board (D42). The line carries the task
/// id, because the title is cut.
fn owner_task_item(db: &Database, event: &FactoryEvent) -> Result<Option<WakeItem>> {
    let Some(task_id) = event.task_id.as_deref() else {
        return Ok(None);
    };
    let title = db
        .get_factory_task(task_id)?
        .and_then(|t: FactoryTask| one_line_cut(&t.title, WAKE_TITLE_CHARS))
        .unwrap_or_default();
    Ok(Some(WakeItem {
        event_id: event.id,
        run_id: String::new(),
        role: owner_item_role(event),
        task_title: format!("{task_id} to the backlog"),
        outcome: "added task".to_string(),
        summary: Some(title).filter(|t| !t.is_empty()),
        detail: None,
    }))
}

/// The owner's answer on a task (D37): an approval (an owner action on
/// the task completed) or a change request. An owner item has an empty
/// `run_id` and the role `owner`; `summary` is the owner's note. The role is
/// [`OTHER_ACCOUNT`] when another account's Owner answered (D101).
fn owner_wake_item(db: &Database, event: &FactoryEvent) -> Result<Option<WakeItem>> {
    let is_change_request =
        event.kind == FactoryEventKind::Note && note_key(event) == Some(OWNER_CHANGES_REQUESTED);
    if event.kind != FactoryEventKind::OwnerActionDone && !is_change_request {
        return Ok(None);
    }
    // An action with no task stays silent, as before.
    let Some(task_id) = event.task_id.as_deref() else {
        return Ok(None);
    };
    let data = event.data.as_ref();
    let field = |key: &str| data.and_then(|d| d.get(key));
    // A change request closes the round's open actions (its own line says
    // it), and so does a move out of awaiting_approval: neither is the owner.
    if super::owner_review::is_system_closure(field("reason").and_then(|v| v.as_str())) {
        return Ok(None);
    }
    let task = db.get_factory_task(task_id)?;
    let task_title = task
        .as_ref()
        .and_then(|t: &FactoryTask| one_line_cut(&t.title, WAKE_TITLE_CHARS))
        .unwrap_or_else(|| task_id.to_string());
    let (outcome, note) = if is_change_request {
        let note = field("note")
            .and_then(|v| v.as_str())
            .unwrap_or(&event.body);
        ("requested changes on".to_string(), note)
    } else {
        // "Approved" only for an action of the task's current round in
        // awaiting_approval, and only if that round now stands approved.
        let action_id = field("action_id").and_then(|v| v.as_i64());
        let approved = task
            .as_ref()
            .is_some_and(|t| t.stage == crate::model::TaskStage::AwaitingApproval)
            && action_id.is_some_and(|id| {
                // A read error fails closed ("completed", never "approved").
                super::approval::round_states(db, &event.factory_id)
                    .inspect_err(|e| {
                        tracing::warn!(
                            target: "claudette::factory",
                            factory_id = %event.factory_id,
                            error = %e,
                            "could not read the approval round for a wake line"
                        );
                    })
                    .ok()
                    .and_then(|mut r| r.remove(task_id))
                    .is_some_and(|r| {
                        r.actions.contains(&id)
                            && r.approval() == super::approval::TaskApproval::Approved
                    })
            });
        let outcome = if approved {
            "approved".to_string()
        } else {
            match action_id {
                Some(id) => format!("completed action {id} on"),
                None => "completed an action on".to_string(),
            }
        };
        (outcome, event.body.as_str())
    };
    Ok(Some(WakeItem {
        event_id: event.id,
        run_id: String::new(),
        role: owner_item_role(event),
        task_title,
        outcome,
        summary: one_line_cut(note, WAKE_SUMMARY_CHARS),
        detail: None,
    }))
}

fn note_key(event: &FactoryEvent) -> Option<&str> {
    event.data.as_ref()?.get("event")?.as_str()
}

fn attention_wake_fields(event: &FactoryEvent) -> (String, Option<String>) {
    let data = event.data.as_ref();
    let req_id = data
        .and_then(|d| d.get("request_id"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let Some(req_id) = req_id else {
        return ("needs attention".to_string(), None);
    };
    let kind = data
        .and_then(|d| d.get("kind"))
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("prompt");
    let summary = data
        .and_then(|d| d.get("summary"))
        .and_then(|v| v.as_str())
        .and_then(|s| one_line_cut(s, WAKE_SUMMARY_CHARS));
    (
        format!("waiting on {kind} (req {req_id}; call run_pending_requests / run_respond)"),
        summary,
    )
}

fn settled_outcome(run: &FactoryRun) -> String {
    let field = |key: &str| {
        run.report
            .as_ref()
            .and_then(|r| r.get(key))
            .and_then(|v| v.as_str())
            .map(str::to_string)
    };
    match run.status {
        RunStatus::Completed => match (field("status"), field("verdict")) {
            (Some(status), _) => format!("completed ({status})"),
            (None, Some(verdict)) => {
                let blocking = run
                    .report
                    .as_ref()
                    .and_then(|r| r.get("blocking"))
                    .and_then(|b| b.as_array())
                    .map_or(0, Vec::len);
                format!("completed ({verdict}, {blocking} blocking)")
            }
            _ => "completed".to_string(),
        },
        RunStatus::Failed => format!(
            "failed: {}",
            run.error
                .as_deref()
                .and_then(|e| one_line_cut(e, WAKE_OUTCOME_CHARS))
                .unwrap_or_else(|| "no error recorded".into())
        ),
        RunStatus::Stopped => match run
            .error
            .as_deref()
            .and_then(|e| one_line_cut(e, WAKE_OUTCOME_CHARS))
        {
            Some(reason) => format!("stopped: {reason}"),
            None => "stopped".to_string(),
        },
        RunStatus::TimedOut => "timed out".to_string(),
        other => other.to_string(),
    }
}

fn report_summary(run: &FactoryRun) -> Option<String> {
    let summary = run.report.as_ref()?.get("summary")?.as_str()?;
    one_line_cut(summary, WAKE_SUMMARY_CHARS)
}

/// The wake message: one line per item, then [`WAKE_FOOTER`], wrapped in
/// `<factory_update>` so automated wakes are unambiguously distinct from
/// owner messages in the lead's session.
pub fn format_wake_message(batch: &WakeBatch) -> String {
    let mut body = String::new();
    for item in &batch.items {
        if item.run_id.is_empty() {
            // An owner item (D37): "Owner approved <task>: <note>".
            let who = super::decided_by::named(item.role != OTHER_ACCOUNT);
            body.push_str(&format!("- {who} {} {}", item.outcome, item.task_title));
            if let Some(note) = &item.summary {
                body.push_str(&format!(": {note}"));
            }
            body.push('\n');
            continue;
        }
        body.push_str(&format!("- run {} · {}", item.run_id, item.role));
        if !item.task_title.is_empty() {
            body.push_str(&format!(" · {}", item.task_title));
        }
        body.push_str(&format!(" · {}", item.outcome));
        if let Some(summary) = &item.summary {
            body.push_str(&format!(" · {summary}"));
        }
        if let Some(detail) = &item.detail {
            body.push_str(&format!(" · {detail}"));
        }
        body.push('\n');
    }
    body.push_str(WAKE_FOOTER);
    super::xml::block("factory_update", &body)
}

/// Move the wake cursor once `batch` was delivered (or had nothing worth a
/// message). Returns whether this call moved it.
pub fn advance_wake(db: &Database, batch: &WakeBatch) -> Result<bool> {
    let body = format!("Lead told about {} item(s)", batch.items.len());
    Ok(db
        .advance_factory_wake_cursor(&batch.factory_id, LEAD_WOKEN, batch.through_event_id, &body)?
        .is_some())
}

/// Whether a wake may be delivered to this factory's lead now. A paused,
/// completed or archived factory keeps its items pending.
pub fn wake_allowed(factory: &Factory) -> bool {
    factory.status == FactoryStatus::Active && factory.lead_session_id.is_some()
}

// ----- guards the core leaves to the orchestrator -----

/// The task's unsettled implement or fix run, if any.
pub fn active_worker_run(db: &Database, task_id: &str) -> Result<Option<FactoryRun>> {
    Ok(runs::list_runs_for_task(db, task_id)?
        .into_iter()
        .find(|r| {
            matches!(r.role_kind, RoleKind::Implement | RoleKind::Fix)
                && matches!(
                    r.status,
                    RunStatus::Queued | RunStatus::Running | RunStatus::NeedsAttention
                )
        }))
}

/// Refuse a review while the task's implement or fix run is unsettled: the
/// reviewer would read work in progress.
pub fn ensure_reviewable(db: &Database, task_id: &str) -> Result<()> {
    match active_worker_run(db, task_id)? {
        Some(run) => Err(FactoryError::TaskHasActiveRun {
            task_id: task_id.to_string(),
            run_id: run.id,
        }),
        None => Ok(()),
    }
}

/// [`runs::plan_run`] behind the orchestrator's guard: a review waits for
/// the task's worker run to settle. (Lead runs are created with their
/// factory by `lead::create_factory_with_lead`, never planned here.)
pub fn plan_run_guarded(db: &Database, req: runs::PlanRun) -> Result<FactoryRun> {
    plan_run_guarded_as(db, req, uuid::Uuid::new_v4().to_string())
}

/// [`plan_run_guarded`] with a caller-chosen run id.
pub fn plan_run_guarded_as(
    db: &Database,
    req: runs::PlanRun,
    run_id: String,
) -> Result<FactoryRun> {
    if req.role_kind == RoleKind::Review
        && let Some(task_id) = req.task_id.as_deref()
    {
        ensure_reviewable(db, task_id)?;
    }
    runs::plan_run_as(db, req, run_id)
}

/// The pull request number in a GitHub-style PR URL (`.../pull/123`).
pub fn pr_number_from_url(url: &str) -> Option<i64> {
    let mut parts = url.trim_end_matches('/').rsplit('/');
    let number = parts.next()?.split(['?', '#']).next()?;
    match parts.next()? {
        "pull" | "pulls" | "merge_requests" => number.parse().ok(),
        _ => None,
    }
}

/// Settle a run that submitted `report`: validate first and refuse an
/// invalid or oversized report WITHOUT settling, so the agent can correct
/// it and call again; otherwise settle `completed` and, for a worker report
/// with a `prUrl`, link the PR on the task. Returns the settle result (with
/// `newly_settled: false` when a racing call won).
pub fn submit_report(
    db: &Database,
    run: &FactoryRun,
    report: serde_json::Value,
) -> Result<SettleResult> {
    if run.role_kind == RoleKind::Lead {
        return Err(FactoryError::Invalid(
            "the lead's run takes no report".to_string(),
        ));
    }
    let size = report.to_string().len();
    if size > runs::MAX_REPORT_BYTES {
        return Err(FactoryError::Invalid(format!(
            "report is {size} bytes; the limit is {} bytes. Shorten it and call report_submit again.",
            runs::MAX_REPORT_BYTES
        )));
    }
    runs::validate_run_report(db, run, &report)?;
    let pr_url = report
        .get("prUrl")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let result = runs::settle_run(
        db,
        &run.id,
        RunOutcome::Completed {
            report: Some(report),
        },
    )?;
    if result.newly_settled
        && result.run.status == RunStatus::Completed
        && matches!(run.role_kind, RoleKind::Implement | RoleKind::Fix)
        && let (Some(task_id), Some(url)) = (run.task_id.as_deref(), pr_url.as_deref())
        && !url.trim().is_empty()
    {
        // The run is settled either way; a refused or failed link must not
        // hide that. The report keeps the URL as the agent wrote it.
        if !is_acceptable_pr_url(url) {
            let _ = db.insert_factory_event(
                &run.factory_id,
                Some(task_id),
                Some(&run.id),
                FactoryEventKind::Note,
                "Reported pull request URL not linked: not an https URL of at most 2048 characters",
                Some(&serde_json::json!({ "event": PR_URL_REJECTED, "run_id": run.id })),
            );
        } else if let Err(e) =
            super::state::link_pr(db, task_id, pr_number_from_url(url), Some(url))
        {
            tracing::warn!(
                target: "claudette::factory",
                run_id = %run.id,
                error = %e,
                "could not link the reported pull request to the task"
            );
        }
    }
    Ok(result)
}

/// `data.event` of the note written when a report's `prUrl` is not linked.
pub const PR_URL_REJECTED: &str = "pr_url_rejected";
/// The longest `prUrl` linked to a task.
pub const MAX_PR_URL_CHARS: usize = 2048;

/// Whether a worker-reported `prUrl` may become the task's PR link: an
/// `https://` URL with a host, of bounded length, with no whitespace or
/// control characters.
pub fn is_acceptable_pr_url(url: &str) -> bool {
    url.len() <= MAX_PR_URL_CHARS
        && url
            .strip_prefix("https://")
            .is_some_and(|rest| !rest.is_empty() && !rest.starts_with('/'))
        && !url.chars().any(|c| c.is_whitespace() || c.is_control())
}

#[cfg(test)]
mod tests;
