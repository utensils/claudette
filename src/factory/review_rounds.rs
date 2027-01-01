//! The review loop engine: a task's review rounds, the findings ledger
//! carried between them, the round cap at `review_spawn` and `run_resume`,
//! and the owner's answers when the loop stops to ask.
//!
//! Everything is `factory_events`, keyed by the round (no table, no
//! migration). A round's key, `review-round:<task>:<epoch>:<n>`, is the
//! `run_id` of every event about it, where `<epoch>` is the id of the task's
//! latest `task_restarted` decision (0 before any), so `task_restart` starts
//! the count again:
//!
//! - [`REVIEW_ROUND`]: the round was claimed at spawn, before any reviewer
//!   was planned (written once per key, so two racing spawns claim one
//!   round). It names the reviewer runs, the review group and the branch's
//!   head and base commits.
//! - [`REVIEW_ROUND_RESOLVED`]: the round's result, once every reviewer and
//!   the merge run settled: the [`ReviewRoundRecord`], the ledger after it,
//!   and the loop's [`LoopStep`]. Written once per key, in one transaction
//!   with the owner's ask ([`REVIEW_LOOP_ASK`], an owner action on the task)
//!   or the automatic acceptance decision, so neither can be lost or
//!   doubled between two resolvers.
//! - [`REVIEW_LOOP_ANSWER`]: the owner's answer to that round's ask, once
//!   per key, in one transaction with the ask's completion.
//! - [`REVIEW_LOOP_OVERRIDE`]: a task-level loop that replaces the recipe's
//!   (the newest one wins; `null` clears it).
//!
//! [`TaskLoop::fold`] reads those events into the task's loop, and is the
//! only reader: the gates, the snapshot fields, the round detail and the
//! wake lines all go through it. The rules themselves (`next_step`,
//! `growth_stops`, `carry_forward`, `count_open_blocking`) are
//! `crate::factory::review_loop`'s; [`resolve`] calls them.
//!
//! A role with no loop, or a `risky_only` loop on a routine task, leaves the
//! gates inert: one review round and one fix round by the lead brief, as
//! before loops existed. Its rounds are still recorded.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::db::Database;
use crate::model::factory::{AddressedOutcome, FindingPriority};
use crate::model::factory_review_loop::{
    FindingOutcome, LedgerFinding, LoopReason, LoopScope, LoopStep, LoopThen, Rereview, ReviewLoop,
    ReviewRoundRecord,
};
use crate::model::{
    BlockingFinding, FactoryEvent, FactoryEventKind, FactoryTask, Recipe, ReviewLoopState,
    RoleKind, RunStatus, TaskRisk, WorkerReport,
};

use super::{FactoryError, Result};

pub mod resolve;

/// `data.event` of the note that claims a round at spawn.
pub const REVIEW_ROUND: &str = "review_round";
/// `data.event` of the note that resolves a round.
pub const REVIEW_ROUND_RESOLVED: &str = "review_round_resolved";
/// `data.event` of the owner action that asks the owner what to do.
pub const REVIEW_LOOP_ASK: &str = "review_loop_ask";
/// `data.event` of the note holding the owner's answer to a round's ask.
pub const REVIEW_LOOP_ANSWER: &str = "review_loop_answer";
/// `data.event` of a task's loop override.
pub const REVIEW_LOOP_OVERRIDE: &str = "review_loop_override";
/// `data.event` of the decision `then: continue` records.
pub const REVIEW_LOOP_AUTO_ACCEPT: &str = "review_loop_auto_accept";
/// The reason a task blocked by "Stop and take it over" carries. It names no
/// one: whoever holds the Owner role may answer. Tasks blocked by an older
/// release keep `owner took over`; nothing matches on either.
pub const TAKEN_OVER: &str = "taken over by a person";
/// The most ledger findings a PRIOR section lists.
pub const PRIOR_MAX_FINDINGS: usize = 30;
/// The longest PRIOR section, in characters.
pub const PRIOR_MAX_CHARS: usize = 6_000;
/// The longest one-line finding body in a PRIOR section or an ask.
pub const FINDING_LINE_CHARS: usize = 140;
/// Rounds in a row with no reviewer report after which the loop asks the
/// owner (`LoopReason::NoReports`) instead of letting the lead retry.
pub const MAX_ROUNDS_WITHOUT_REPORTS: u32 = 2;

/// Every `data.event` [`TaskLoop::fold`] reads.
pub const LOOP_EVENT_KEYS: &[&str] = &[
    REVIEW_ROUND,
    REVIEW_ROUND_RESOLVED,
    REVIEW_LOOP_ASK,
    REVIEW_LOOP_ANSWER,
    REVIEW_LOOP_OVERRIDE,
    super::task_restart::TASK_RESTARTED,
    super::owner_review::OWNER_CHANGES_REQUESTED,
];

/// The policy of a review role without a loop, as a loop: one review
/// round, then one fix round, then stop. It states the policy (the lead's
/// role menu and brief read it from here); it never gates. A task without a
/// loop keeps the gates inert, exactly as before loops existed.
pub fn no_loop_policy() -> ReviewLoop {
    ReviewLoop {
        auto_rounds: 1,
        then: LoopThen::Stop,
        stop_early: Vec::new(),
        ..ReviewLoop::default()
    }
}

/// The lead's one line for a review role without a loop, from
/// [`no_loop_policy`].
pub fn no_loop_line() -> String {
    let p = no_loop_policy();
    format!(
        "no loop: {n} review round(s), then {n} fix round(s) for the blocking findings, then \
         {}; a second review only for a risky change substantially rewritten in its fix (with \
         auto_approve_tasks, after every fix)",
        p.then.as_str(),
        n = p.auto_rounds
    )
}

/// A review loop, as the lead's role menu says it.
fn loop_line(l: &ReviewLoop) -> String {
    let blocking: Vec<String> = l.blocking.iter().map(|p| format!("{p:?}")).collect();
    let mut line = format!(
        "{} round(s) without asking, then {}; blocking: {}; re-review: {}; fix: {}",
        l.auto_rounds,
        l.then.as_str(),
        blocking.join(","),
        l.rereview.as_str(),
        l.fix.as_str()
    );
    if l.applies_to == LoopScope::RiskyOnly {
        line.push_str("; risky tasks only");
    }
    line
}

/// The lead's line per review role (`roles.review_loops`): the loop of
/// the first review role with one (see [`TaskLoop::fold`]); for any other
/// role, the loop its rounds run under anyway; the no-loop policy when the
/// recipe has no loop at all.
pub fn review_loop_lines(recipe: &Recipe) -> std::collections::BTreeMap<String, String> {
    let governing = recipe
        .roles
        .iter()
        .find(|r| r.kind == RoleKind::Review && r.review_loop.is_some());
    recipe
        .roles
        .iter()
        .filter(|r| r.kind == RoleKind::Review)
        .map(|r| {
            let line = match (r.review_loop.as_ref(), governing) {
                (Some(l), Some(g)) if g.id != r.id => format!(
                    "its own loop ({}) is not used: a task's rounds run under the loop of role \
                     `{}` where it applies, whichever review role you name ({})",
                    loop_line(l),
                    g.id,
                    g.review_loop.as_ref().map(loop_line).unwrap_or_default()
                ),
                (Some(l), _) => loop_line(l),
                (None, Some(g)) => format!(
                    "no loop of its own: a task's rounds run under the loop of role `{}` where \
                     it applies, whichever review role you name ({})",
                    g.id,
                    g.review_loop.as_ref().map(loop_line).unwrap_or_default()
                ),
                (None, None) => no_loop_line(),
            };
            (r.id.clone(), line)
        })
        .collect()
}

/// The key of round `round` of `task_id` in `epoch`.
pub fn round_key(task_id: &str, epoch: i64, round: u32) -> String {
    format!("review-round:{task_id}:{epoch}:{round}")
}

/// What the round note records at spawn.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RoundOpened {
    pub round: u32,
    pub epoch: i64,
    pub role_id: String,
    /// The review group, when the role has several reviewers.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group_id: Option<String>,
    /// The reviewer run ids, in the role's agent order (named before any is
    /// planned, as a group's are).
    pub members: Vec<String>,
    /// `backend/model` of each member, same order.
    pub labels: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head_sha: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_sha: Option<String>,
    /// Whether a loop applied to the task when the round was spawned.
    pub loop_on: bool,
}

/// A round's result, as its resolution note stores it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RoundResolved {
    pub record: ReviewRoundRecord,
    /// The task's ledger after this round.
    pub ledger: Vec<LedgerFinding>,
    /// This round's merged blocking findings, each with its ledger id: what
    /// a fix run is sent.
    pub findings: Vec<LedgerEntryFinding>,
    /// Blocking findings open after the round (per the loop's `blocking`).
    pub open_blocking: u32,
    /// Whether a loop applied (the step is the loop's).
    pub loop_on: bool,
    /// The round never got a reviewer started.
    pub abandoned: bool,
    /// What the task's runs had cost when the round resolved.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    /// What the task's runs cost since the previous round resolved: this
    /// round's share (its reviewers, merge and the fix before it).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub round_cost_usd: Option<f64>,
    /// The run the lead should read: the merge run, else the one reviewer
    /// that reported.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result_run_id: Option<String>,
}

/// A merged finding of a round under its ledger id.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LedgerEntryFinding {
    pub id: String,
    pub finding: BlockingFinding,
}

/// The owner's answer to a round's ask.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LoopAnswer {
    /// Run one more round (a second yes is needed for the next).
    RunRound,
    /// Accept the change with its findings open; they become `deferred`.
    Accept,
    /// Close the loop and block the task: the owner takes it over.
    TakeOver,
}

impl LoopAnswer {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::RunRound => "run_round",
            Self::Accept => "accept",
            Self::TakeOver => "take_over",
        }
    }

    fn sentence(self) -> &'static str {
        match self {
            Self::RunRound => "Run one more review round",
            Self::Accept => "Accept with the findings open",
            Self::TakeOver => "Stop; a person takes the task over",
        }
    }
}

/// How a loop was closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LoopClosed {
    /// The owner accepted, or `then: continue` did.
    Accepted,
    /// A person took the task over.
    TakenOver,
}

/// One round of a task as [`TaskLoop::fold`] read it.
#[derive(Debug, Clone, PartialEq)]
pub struct RoundView {
    pub key: String,
    pub opened: RoundOpened,
    /// When the round was claimed.
    pub opened_at: String,
    /// When it resolved.
    pub resolved_at: Option<String>,
    /// The resolution note's event id.
    pub resolved_event_id: Option<i64>,
    pub resolved: Option<RoundResolved>,
    pub answer: Option<LoopAnswer>,
    /// The round's ask, if one was opened; `open` while not completed.
    pub ask_action_id: Option<i64>,
    pub ask_open: bool,
    /// Whether an owner "run one more round" for this round raised the
    /// round cap (it answered a round that had used the allowance up). A
    /// yes to a growth stop below the cap only lets the loop go on.
    pub grant_raises_cap: bool,
    /// The round counted while an owner change request stood: it used
    /// that request (which grants a round past the allowance).
    pub used_change_request: bool,
}

impl RoundView {
    fn step(&self) -> Option<&LoopStep> {
        self.resolved.as_ref().and_then(|r| r.record.step.as_ref())
    }

    fn counts(&self) -> bool {
        self.resolved
            .as_ref()
            .is_some_and(|r| r.record.counts && !r.abandoned)
    }

    /// Whether the round's step asks the owner (or stops to ask once).
    fn asks(&self) -> bool {
        matches!(
            self.step(),
            Some(LoopStep::AskOwner { .. } | LoopStep::Stop { .. })
        )
    }
}

/// A task's review loop, folded from its events.
#[derive(Debug, Clone, PartialEq)]
pub struct TaskLoop {
    pub task_id: String,
    pub epoch: i64,
    /// The loop in force: the task's override, else the review role's;
    /// `None` when there is none or it does not apply to this task.
    pub review_loop: Option<ReviewLoop>,
    /// Whether the task has its own loop (an override).
    pub overridden: bool,
    /// Rounds since the last restart, oldest first.
    pub rounds: Vec<RoundView>,
    /// Extra rounds the owner granted at the cap.
    pub grants: u32,
    pub closed: Option<LoopClosed>,
    /// Every open ask on the task, any epoch: `(action id, round key)`.
    pub open_asks: Vec<(i64, String)>,
    /// The owner requested changes since the newest round that counted: a
    /// grant of one more round past the allowance once the loop finished.
    pub owner_requested_changes: bool,
    /// When the owner last requested changes since the last restart,
    /// whatever rounds ran since.
    pub changes_requested_at: Option<String>,
}

fn note_key(event: &FactoryEvent) -> Option<&str> {
    event.data.as_ref()?.get("event")?.as_str()
}

fn data_of<T: for<'de> Deserialize<'de> + Default>(event: &FactoryEvent) -> T {
    event
        .data
        .clone()
        .and_then(|d| serde_json::from_value(d).ok())
        .unwrap_or_default()
}

impl TaskLoop {
    /// Fold a task's loop events (oldest first, as
    /// [`load_task_events`] returns them) with the loop that governs the
    /// task (see below). `_role_id`, the review role asked for, does not
    /// choose the loop. `open_actions` are the factory's open owner action
    /// ids.
    pub fn fold(
        recipe: &Recipe,
        task: &FactoryTask,
        _role_id: Option<&str>,
        events: &[FactoryEvent],
        open_actions: &std::collections::HashSet<i64>,
    ) -> Self {
        let task_events = events
            .iter()
            .filter(|e| e.task_id.as_deref() == Some(task.id.as_str()));
        let mut epoch = 0;
        let mut override_loop: Option<Option<ReviewLoop>> = None;
        let mut rounds: Vec<RoundView> = Vec::new();
        let mut index: HashMap<String, usize> = HashMap::new();
        let mut pending: Vec<&FactoryEvent> = Vec::new();
        let mut open_asks = Vec::new();
        let mut owner_requested_changes = false;
        let mut changes_requested_at = None;
        let mut used_change_request: std::collections::HashSet<String> =
            std::collections::HashSet::new();
        for e in task_events {
            if e.kind == FactoryEventKind::OwnerAction
                && note_key(e) == Some(REVIEW_LOOP_ASK)
                && open_actions.contains(&e.id)
            {
                open_asks.push((e.id, e.run_id.clone().unwrap_or_default()));
            }
            match note_key(e) {
                Some(super::task_restart::TASK_RESTARTED) => {
                    epoch = e.id;
                    rounds.clear();
                    index.clear();
                    pending.clear();
                    used_change_request.clear();
                    owner_requested_changes = false;
                    changes_requested_at = None;
                }
                Some(super::owner_review::OWNER_CHANGES_REQUESTED)
                    if e.kind == FactoryEventKind::Note =>
                {
                    owner_requested_changes = true;
                    changes_requested_at = Some(e.created_at.clone());
                }
                Some(REVIEW_LOOP_OVERRIDE) => {
                    let value = e
                        .data
                        .as_ref()
                        .and_then(|d| d.get("review_loop"))
                        .cloned()
                        .unwrap_or(serde_json::Value::Null);
                    override_loop = Some(serde_json::from_value(value).ok().flatten());
                }
                Some(REVIEW_ROUND) if e.kind == FactoryEventKind::Note => {
                    let opened: RoundOpened = data_of(e);
                    let key = e.run_id.clone().unwrap_or_default();
                    index.insert(key.clone(), rounds.len());
                    rounds.push(RoundView {
                        key,
                        opened,
                        opened_at: e.created_at.clone(),
                        resolved_at: None,
                        resolved_event_id: None,
                        resolved: None,
                        answer: None,
                        ask_action_id: None,
                        ask_open: false,
                        grant_raises_cap: false,
                        used_change_request: false,
                    });
                }
                Some(REVIEW_ROUND_RESOLVED) if e.kind == FactoryEventKind::Note => {
                    // The owner's change request lasts until a round that
                    // counts uses it: a round with no report, or one that
                    // never started, does not.
                    let r: RoundResolved = data_of(e);
                    if r.record.counts && !r.abandoned {
                        if owner_requested_changes && let Some(key) = e.run_id.clone() {
                            used_change_request.insert(key);
                        }
                        owner_requested_changes = false;
                    }
                    pending.push(e)
                }
                Some(REVIEW_ROUND_RESOLVED | REVIEW_LOOP_ANSWER | REVIEW_LOOP_ASK) => {
                    pending.push(e)
                }
                _ => {}
            }
        }
        for round in &mut rounds {
            round.used_change_request = used_change_request.contains(&round.key);
        }
        for e in pending {
            let Some(&i) = e.run_id.as_ref().and_then(|k| index.get(k)) else {
                continue;
            };
            let round = &mut rounds[i];
            match note_key(e) {
                Some(REVIEW_ROUND_RESOLVED) if e.kind == FactoryEventKind::Note => {
                    round.resolved = Some(data_of(e));
                    round.resolved_at = Some(e.created_at.clone());
                    round.resolved_event_id = Some(e.id);
                }
                Some(REVIEW_LOOP_ANSWER) if e.kind == FactoryEventKind::Note => {
                    round.answer = e
                        .data
                        .as_ref()
                        .and_then(|d| d.get("answer"))
                        .and_then(|v| serde_json::from_value(v.clone()).ok());
                }
                Some(REVIEW_LOOP_ASK) if e.kind == FactoryEventKind::OwnerAction => {
                    round.ask_action_id = Some(e.id);
                    round.ask_open = open_actions.contains(&e.id);
                }
                _ => {}
            }
        }

        // The loop that governs the task comes from the recipe and the
        // task, never from which review role the lead passes: the task's
        // override, else the loop of the first review role in recipe order
        // whose loop applies to the task. A role with no loop (or a looser
        // one) cannot reset the count or get around an ask.
        let applying = |r: &&crate::model::RecipeRole| {
            r.kind == RoleKind::Review && r.review_loop.as_ref().is_some_and(|l| applies(l, task))
        };
        let role = recipe.roles.iter().find(applying);
        let overridden = matches!(override_loop, Some(Some(_)));
        let configured = match override_loop {
            Some(Some(l)) => Some(l),
            Some(None) | None => role.and_then(|r| r.review_loop.clone()),
        };
        let review_loop = configured.filter(|l| applies(l, task));

        let mut out = Self {
            task_id: task.id.clone(),
            epoch,
            review_loop,
            overridden,
            rounds,
            grants: 0,
            closed: None,
            open_asks,
            owner_requested_changes,
            changes_requested_at,
        };
        out.count_grants();
        out.closed = out.closing();
        out
    }

    /// Owner grants that raise the cap: a "run one more round" to a round
    /// that had used the allowance up (`auto_rounds` plus earlier grants).
    /// An answer is only taken for a round that waits on the owner.
    fn count_grants(&mut self) {
        let auto = self.review_loop.as_ref().map_or(1, |l| l.auto_rounds);
        let mut counted = 0u32;
        let mut grants = 0u32;
        for round in &mut self.rounds {
            if round.counts() {
                counted += 1;
            }
            if round.answer == Some(LoopAnswer::RunRound) && counted >= auto.saturating_add(grants)
            {
                round.grant_raises_cap = true;
                grants += 1;
            }
        }
        self.grants = grants;
    }

    fn closing(&self) -> Option<LoopClosed> {
        for round in self.rounds.iter().rev() {
            match round.answer {
                Some(LoopAnswer::TakeOver) => return Some(LoopClosed::TakenOver),
                Some(LoopAnswer::Accept) => return Some(LoopClosed::Accepted),
                _ => {}
            }
            if round.asks() && round.answer.is_none() {
                // A newer round asked (rounds without reports after an
                // accepted loop): it waits on the owner, so the loop is
                // open again.
                return None;
            }
            if matches!(round.step(), Some(LoopStep::AcceptOpen)) {
                return Some(LoopClosed::Accepted);
            }
            if round.counts() || round.answer.is_some() {
                // Only the newest deciding round can close the loop.
                return None;
            }
        }
        None
    }

    /// The loop applies to this task.
    pub fn is_on(&self) -> bool {
        self.review_loop.is_some()
    }

    /// Whether the owner's latest change request came after `run` was
    /// planned (or either time cannot be read), so the run did not answer it.
    pub fn change_request_after(&self, run: &crate::model::FactoryRun) -> bool {
        let Some(asked) = self.changes_requested_at.as_deref() else {
            return false;
        };
        match (super::parse_time(asked), super::parse_time(&run.created_at)) {
            (Some(asked), Some(planned)) => planned < asked,
            _ => true,
        }
    }

    /// Rounds that count toward the cap.
    pub fn counted(&self) -> u32 {
        u32::try_from(self.rounds.iter().filter(|r| r.counts()).count()).unwrap_or(u32::MAX)
    }

    /// `auto_rounds` plus the owner's grants at the cap.
    pub fn allowed(&self) -> u32 {
        self.review_loop
            .as_ref()
            .map_or(no_loop_policy().auto_rounds, |l| {
                l.auto_rounds.saturating_add(self.grants)
            })
    }

    /// The allowance to report ("round n of m"): [`Self::allowed`] plus
    /// the rounds an owner change request let run past the allowance, so a
    /// round the gate permitted never reads as over it. Reporting only:
    /// the gates go by [`Self::allowed`] and `owner_requested_changes`.
    pub fn reported_allowed(&self) -> u32 {
        let mut cap = self
            .review_loop
            .as_ref()
            .map_or(no_loop_policy().auto_rounds, |l| l.auto_rounds);
        let mut counted = 0u32;
        for round in &self.rounds {
            if round.counts() {
                if counted >= cap && round.used_change_request {
                    cap = cap.saturating_add(1);
                }
                counted += 1;
            }
            if round.grant_raises_cap {
                cap = cap.saturating_add(1);
            }
        }
        cap
    }

    /// The newest round, resolved or not.
    pub fn latest(&self) -> Option<&RoundView> {
        self.rounds.last()
    }

    /// The newest round that counts.
    pub fn last_counted(&self) -> Option<&RoundView> {
        self.rounds.iter().rev().find(|r| r.counts())
    }

    /// The newest round whose outcome the loop goes by: the newest that
    /// counts, or a newer one without reports that asked the owner
    /// (`LoopReason::NoReports`).
    pub fn decider(&self) -> Option<&RoundView> {
        self.rounds
            .iter()
            .rev()
            .find(|r| r.counts() || (r.step().is_some() && r.resolved.is_some()))
    }

    /// Resolved rounds without a reviewer report since the newest round
    /// that counted or was answered, newest last; `before` limits the scan
    /// to rounds before that index.
    pub fn unreported_in_a_row(&self, before: usize) -> u32 {
        let mut n = 0;
        for round in self.rounds[..before.min(self.rounds.len())].iter().rev() {
            let Some(resolved) = &round.resolved else {
                break;
            };
            if resolved.abandoned {
                continue;
            }
            if round.counts() || round.answer.is_some() {
                break;
            }
            n += 1;
        }
        n
    }

    /// The round number the next spawn gets.
    pub fn next_round(&self) -> u32 {
        u32::try_from(self.rounds.len()).unwrap_or(u32::MAX - 1) + 1
    }

    /// The ledger after the newest round that counted, with the fix
    /// reports since applied, and `deferred` for what is open once the loop
    /// was accepted.
    pub fn ledger(&self, fix_reports: &[WorkerReport]) -> Vec<LedgerFinding> {
        let mut ledger = self
            .last_counted()
            .and_then(|r| r.resolved.as_ref())
            .map(|r| r.ledger.clone())
            .unwrap_or_default();
        apply_fix_reports(&mut ledger, fix_reports);
        if self.closed == Some(LoopClosed::Accepted) {
            defer_open(&mut ledger);
        }
        ledger
    }

    /// Where the loop stands; `None` without a loop or before round 1.
    pub fn state(&self) -> Option<ReviewLoopState> {
        self.review_loop.as_ref()?;
        match self.closed {
            Some(LoopClosed::TakenOver) => return Some(ReviewLoopState::Stopped),
            Some(LoopClosed::Accepted) => return Some(ReviewLoopState::AcceptedOpen),
            None => {}
        }
        if self.latest()?.resolved.is_none() {
            return Some(ReviewLoopState::Running);
        }
        if self.waiting_round().is_some() {
            return Some(ReviewLoopState::WaitingOnOwner);
        }
        let last = self.decider()?;
        Some(match last.step()? {
            LoopStep::Converged => ReviewLoopState::Converged,
            LoopStep::AcceptOpen => ReviewLoopState::AcceptedOpen,
            LoopStep::FixThenReview | LoopStep::AskOwner { .. } | LoopStep::Stop { .. } => {
                ReviewLoopState::Fixing
            }
        })
    }

    /// The round number to show: the newest round's.
    pub fn round_number(&self) -> Option<u32> {
        self.review_loop.as_ref()?;
        self.latest().map(|r| r.opened.round)
    }

    /// `review_spawn`'s gate. Inert without a loop; round 1 is always
    /// allowed. Refused while a round is out, while a round waits on the
    /// owner (whichever review role is asked for), once the owner took the
    /// task over, and once the allowance (`auto_rounds` plus the owner's
    /// grants) is used up. That holds after the loop finished too
    /// (converged, or accepted with findings open): a later round past the
    /// allowance needs the owner's change request, which grants one.
    pub fn check_review(&self) -> std::result::Result<(), String> {
        if let Some(waiting) = self.waiting_round() {
            return Err(self.asked_why(waiting));
        }
        let Some(review_loop) = &self.review_loop else {
            return Ok(());
        };
        if let Some(latest) = self.latest()
            && latest.resolved.is_none()
        {
            return Err(format!(
                "review round {} has not resolved yet; wait for it",
                latest.opened.round
            ));
        }
        if self.closed == Some(LoopClosed::TakenOver) {
            return Err("a person took the task over; no further rounds run".into());
        }
        let counted = self.counted();
        let allowed = self.allowed();
        if counted >= allowed && !self.owner_requested_changes {
            let after = match (self.closed, self.decider().and_then(RoundView::step)) {
                (Some(LoopClosed::Accepted), _) => "the loop was accepted",
                (_, Some(LoopStep::Converged)) => "the loop converged",
                _ => "wait for the owner",
            };
            return Err(format!(
                "{counted} of {allowed} review rounds have run (auto_rounds {} plus {} granted \
                 by the owner); {after}, and a further round needs the owner's change request",
                review_loop.auto_rounds, self.grants
            ));
        }
        Ok(())
    }

    /// `run_resume`'s gate for a fix after review. Inert without a loop,
    /// before the first round resolves, and once the last round converged
    /// or the change was accepted (an owner's change request still gets
    /// its fix round). Refused while a round waits on the owner. Otherwise
    /// the last round's step must be `fix_then_review`, or the owner must
    /// have answered "run one more round".
    pub fn check_fix(&self) -> std::result::Result<FixGate, String> {
        if self.review_loop.is_none() {
            return Ok(FixGate::Inert);
        }
        match self.closed {
            Some(LoopClosed::TakenOver) => {
                return Err("a person took the task over; no further runs".into());
            }
            Some(LoopClosed::Accepted) => return Ok(FixGate::Inert),
            None => {}
        }
        if let Some(latest) = self.latest()
            && latest.resolved.is_none()
        {
            return Err(format!(
                "review round {} is still out; wait for it to resolve",
                latest.opened.round
            ));
        }
        if let Some(waiting) = self.waiting_round() {
            return Err(self.asked_why(waiting));
        }
        let Some(last) = self.decider() else {
            return Ok(FixGate::Inert);
        };
        match last.step() {
            Some(LoopStep::FixThenReview) => Ok(FixGate::Loop),
            Some(LoopStep::AskOwner { reason } | LoopStep::Stop { reason })
                if last.answer == Some(LoopAnswer::RunRound)
                    && !matches!(reason, LoopReason::NoReports { .. }) =>
            {
                Ok(FixGate::Loop)
            }
            _ => Ok(FixGate::Inert),
        }
    }

    /// The round waiting on the owner's answer, the one definition the
    /// gates, the snapshot, the answer, the stall and the sweep's asks all
    /// read: the deciding round, unanswered, when its step asks, or when it
    /// sent the findings to a fix but the allowance is used up (`auto_rounds`
    /// was lowered after it resolved).
    pub fn waiting_round(&self) -> Option<&RoundView> {
        if self.closed.is_some() {
            return None;
        }
        let round = self.decider()?;
        if round.answer.is_some() {
            return None;
        }
        // A round that sent the findings to a fix, or that resolved with
        // no step (it ran before the loop applied), at a used-up
        // allowance: nothing else will ask, so it waits on the owner.
        let lowered = self.review_loop.is_some()
            && matches!(round.step(), Some(LoopStep::FixThenReview) | None)
            && round.counts()
            && self.counted() >= self.allowed();
        (round.asks() || lowered).then_some(round)
    }

    /// The reason `round` waits on the owner: its step's, or the cap for a
    /// round left over by a lowered `auto_rounds`.
    pub fn waiting_reason(&self, round: &RoundView) -> LoopReason {
        match round.step() {
            Some(LoopStep::AskOwner { reason } | LoopStep::Stop { reason }) => reason.clone(),
            _ => LoopReason::RoundCap {
                rounds: self.counted(),
            },
        }
    }

    /// Whether "run one more round" is offered for the round waiting now:
    /// always, except with `then: stop` once a round was granted that way
    /// and the allowance is used up again, whatever stopped the round.
    pub fn run_round_offered(&self) -> bool {
        let stop = self
            .review_loop
            .as_ref()
            .is_some_and(|l| l.then == LoopThen::Stop);
        !(stop && self.grants > 0 && self.counted() >= self.allowed())
    }
}

impl TaskLoop {
    fn asked_why(&self, round: &RoundView) -> String {
        format!(
            "round {} asked the owner what to do ({}); wait for their answer",
            round.opened.round,
            reason_text(&self.waiting_reason(round))
        )
    }
}

/// What `run_resume` does about the loop.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FixGate {
    /// No loop in force here: today's fix round, the lead's findings as
    /// given.
    Inert,
    /// A loop fix: the findings come from the ledger.
    Loop,
}

/// Why the loop stopped, in words.
pub fn reason_text(reason: &LoopReason) -> String {
    match reason {
        LoopReason::RoundCap { rounds } => format!("{rounds} rounds used up"),
        LoopReason::NoReports { rounds } => {
            format!("{rounds} rounds in a row ended with no reviewer report")
        }
        LoopReason::Growth { rules } => {
            let names: Vec<&str> = rules
                .iter()
                .map(|r| match r.as_str() {
                    "fix_outgrows_change" => "the fixes grew bigger than the change",
                    "findings_on_fix_code" => "most findings are on code the fixes wrote",
                    "preexisting_p0" => "a P0 finding predates the change",
                    other => other,
                })
                .collect();
            names.join("; ")
        }
    }
}

/// Whether `loop` applies to `task`: a `risky_only` loop skips routine
/// tasks (they keep today's one review round).
pub fn applies(review_loop: &ReviewLoop, task: &FactoryTask) -> bool {
    !(review_loop.applies_to == LoopScope::RiskyOnly && task.risk == TaskRisk::Routine)
}

fn is_open(outcome: FindingOutcome) -> bool {
    matches!(outcome, FindingOutcome::Open | FindingOutcome::Carried)
}

/// Mark what is still open (or carried) `deferred`: accepted open.
fn defer_open(ledger: &mut [LedgerFinding]) {
    for f in ledger {
        if is_open(f.outcome) {
            f.outcome = FindingOutcome::Deferred;
        }
    }
}

/// Mark ledger findings from fix reports' `findingsAddressed`, in order.
/// An id the ledger does not have is ignored.
pub fn apply_fix_reports(ledger: &mut [LedgerFinding], reports: &[WorkerReport]) {
    for report in reports {
        for addressed in &report.findings_addressed {
            if let Some(f) = ledger.iter_mut().find(|f| f.id == addressed.id) {
                f.outcome = match addressed.outcome {
                    AddressedOutcome::Fixed => FindingOutcome::Fixed,
                    AddressedOutcome::Declined => FindingOutcome::Declined,
                };
                f.reason = addressed
                    .reason
                    .as_deref()
                    .map(str::trim)
                    .filter(|r| !r.is_empty())
                    .map(str::to_string)
                    .or(f.reason.take());
            }
        }
    }
}

/// Whether a ledger finding is open and blocking under `loop`.
pub fn is_open_blocking(review_loop: &ReviewLoop, f: &LedgerFinding) -> bool {
    is_open(f.outcome) && f.priority.is_none_or(|p| review_loop.blocking.contains(&p))
}

// ----- reads -----

/// A task's loop events (any kind), oldest first: one read.
pub fn load_task_events(
    db: &Database,
    factory_id: &str,
    task_id: &str,
) -> Result<Vec<FactoryEvent>> {
    Ok(db.list_factory_tagged_events(factory_id, Some(task_id), LOOP_EVENT_KEYS)?)
}

fn open_action_ids(db: &Database, factory_id: &str) -> Result<std::collections::HashSet<i64>> {
    Ok(db
        .list_open_factory_owner_actions(factory_id)?
        .into_iter()
        .map(|e| e.id)
        .collect())
}

/// The loop of `task` for review role `role_id` (see [`TaskLoop::fold`]).
pub fn task_loop(
    db: &Database,
    recipe: &Recipe,
    task: &FactoryTask,
    role_id: Option<&str>,
) -> Result<TaskLoop> {
    let events = load_task_events(db, &task.factory_id, &task.id)?;
    Ok(TaskLoop::fold(
        recipe,
        task,
        role_id,
        &events,
        &open_action_ids(db, &task.factory_id)?,
    ))
}

/// Every task's loop of a factory, from two reads.
pub fn factory_loops(
    db: &Database,
    recipe: &Recipe,
    tasks: &[FactoryTask],
    open_actions: &[FactoryEvent],
) -> Result<HashMap<String, TaskLoop>> {
    let factory_id = match tasks.first() {
        Some(t) => t.factory_id.clone(),
        None => return Ok(HashMap::new()),
    };
    let events = db.list_factory_tagged_events(&factory_id, None, LOOP_EVENT_KEYS)?;
    let open: std::collections::HashSet<i64> = open_actions.iter().map(|e| e.id).collect();
    let mut by_task: HashMap<&str, Vec<FactoryEvent>> = HashMap::new();
    for e in events {
        if let Some(t) = e.task_id.as_deref() {
            let key = tasks
                .iter()
                .find(|task| task.id == t)
                .map(|task| task.id.as_str());
            if let Some(key) = key {
                by_task.entry(key).or_default().push(e);
            }
        }
    }
    Ok(tasks
        .iter()
        .map(|t| {
            let events = by_task.remove(t.id.as_str()).unwrap_or_default();
            (
                t.id.clone(),
                TaskLoop::fold(recipe, t, None, &events, &open),
            )
        })
        .collect())
}

/// The worker reports of the task's fix runs that settled after `after`
/// (an RFC 3339 time, or everything when `None`), oldest first.
pub fn fix_reports_since(
    db: &Database,
    task_id: &str,
    after_event_time: Option<&str>,
) -> Result<Vec<WorkerReport>> {
    let runs = super::runs::list_runs_for_task(db, task_id)?;
    Ok(fix_reports_after(runs.iter(), after_event_time))
}

/// [`fix_reports_since`] over runs already read: the worker reports of
/// the completed fix runs among `runs` that settled after `after`, in the
/// order given.
pub fn fix_reports_after<'a>(
    runs: impl IntoIterator<Item = &'a crate::model::FactoryRun>,
    after_event_time: Option<&str>,
) -> Vec<WorkerReport> {
    let after = after_event_time.and_then(super::parse_time);
    runs.into_iter()
        .filter(|r| r.role_kind == RoleKind::Fix && r.status == RunStatus::Completed)
        .filter(|r| {
            after.is_none_or(|a| {
                r.finished_at
                    .as_deref()
                    .and_then(super::parse_time)
                    .is_none_or(|t| t >= a)
            })
        })
        .filter_map(|r| serde_json::from_value(r.report.clone()?).ok())
        .collect()
}

// ----- the gates -----

/// `review_spawn`'s gate for `task` with review role `role_id`:
/// `review_round_cap` when the loop has no round to give (see
/// [`TaskLoop::check_review`]).
pub fn ensure_review_round_allowed(
    db: &Database,
    recipe: &Recipe,
    task: &FactoryTask,
    role_id: &str,
) -> Result<TaskLoop> {
    let state = task_loop(db, recipe, task, Some(role_id))?;
    state
        .check_review()
        .map_err(|why| FactoryError::ReviewRoundCap {
            task_id: task.id.clone(),
            why,
        })?;
    Ok(state)
}

/// The gate for work that would move a task on while its loop waits on
/// the owner (an implement run, the lead's move back to `in_flight`):
/// `review_round_cap` with the ask's reason.
pub fn ensure_no_owner_wait(db: &Database, recipe: &Recipe, task: &FactoryTask) -> Result<()> {
    let state = task_loop(db, recipe, task, None)?;
    match state.waiting_round() {
        Some(round) => Err(FactoryError::ReviewRoundCap {
            task_id: task.id.clone(),
            why: state.asked_why(round),
        }),
        None => Ok(()),
    }
}

/// What a fix run after review is sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FixFindings {
    /// The findings, in ledger order.
    pub findings: Vec<BlockingFinding>,
    /// Their ledger ids, same order; empty when the loop is inert.
    pub ids: Vec<String>,
    pub fresh: bool,
}

/// `run_resume`'s gate for `task`: with the loop inert, `requested` as
/// given. With a loop, `review_round_cap` unless the last round asked for
/// a fix (or the owner granted one more round), and the findings are the
/// ledger's open blocking ones: `requested`, when not empty, may narrow
/// them (matched by path and line) but never adds one.
pub fn fix_findings(
    db: &Database,
    recipe: &Recipe,
    task: &FactoryTask,
    requested: &[BlockingFinding],
) -> Result<FixFindings> {
    let state = task_loop(db, recipe, task, None)?;
    let refused = |why: String| FactoryError::ReviewRoundCap {
        task_id: task.id.clone(),
        why,
    };
    let gate = state.check_fix().map_err(refused)?;
    let Some(review_loop) = state.review_loop.as_ref().filter(|_| gate == FixGate::Loop) else {
        return Ok(FixFindings {
            findings: requested.to_vec(),
            ids: Vec::new(),
            fresh: false,
        });
    };
    let resolved_at = state.last_counted().and_then(|r| r.resolved_at.clone());
    let reports = fix_reports_since(db, &task.id, resolved_at.as_deref())?;
    let ledger = state.ledger(&reports);
    let texts: HashMap<&str, &BlockingFinding> = state
        .rounds
        .iter()
        .filter_map(|r| r.resolved.as_ref())
        .flat_map(|r| r.findings.iter())
        .map(|f| (f.id.as_str(), &f.finding))
        .collect();
    let mut findings = Vec::new();
    let mut ids = Vec::new();
    for entry in ledger.iter().filter(|f| is_open_blocking(review_loop, f)) {
        let wanted = requested.is_empty()
            || requested
                .iter()
                .any(|r| resolve::normalize_path(&r.path) == entry.path && r.line == entry.line);
        if !wanted {
            continue;
        }
        let finding = texts
            .get(entry.id.as_str())
            .map(|f| BlockingFinding {
                raised_by: entry.raised_by.clone(),
                ..(*f).clone()
            })
            .unwrap_or_else(|| BlockingFinding {
                path: entry.path.clone(),
                line: entry.line,
                scenario: entry.scenario.clone(),
                fix: String::new(),
                priority: entry.priority,
                category: entry.category.clone(),
                raised_by: entry.raised_by.clone(),
                sources: Vec::new(),
            });
        findings.push(finding);
        ids.push(entry.id.clone());
    }
    if findings.is_empty() {
        return Err(FactoryError::Invalid(if requested.is_empty() {
            "the review loop's ledger has no open blocking finding to fix".into()
        } else {
            "none of the findings passed is an open blocking finding on the review loop's \
             ledger; pass none to send them all"
                .into()
        }));
    }
    Ok(FixFindings {
        findings,
        ids,
        fresh: review_loop.fix == crate::model::factory_review_loop::FixMode::Fresh,
    })
}

/// The `<review_ledger_ids>` block a fix brief adds: each finding's ledger id
/// and how to report what became of it.
pub fn fix_ids_note(ids: &[String]) -> String {
    if ids.is_empty() {
        return String::new();
    }
    let list: Vec<String> = ids
        .iter()
        .enumerate()
        .map(|(i, id)| format!("{}. `{id}`", i + 1))
        .collect();
    let body = format!(
        "The blocking findings above carry these ledger ids, in order:\n{}\n\nIn your \
         report, list each in `findingsAddressed` with `outcome` `fixed` or `declined` (and a \
         `reason` when you decline one).",
        list.join("\n")
    );
    format!("\n\n{}", super::xml::block("review_ledger_ids", &body))
}

// ----- claiming a round at spawn -----

/// Claim round `next` of the task at spawn, before any reviewer is
/// planned. `None` when another spawn claimed that round first (a review
/// is in progress).
pub fn claim_round(
    db: &Database,
    factory_id: &str,
    task_id: &str,
    opened: &RoundOpened,
) -> Result<Option<String>> {
    let key = round_key(task_id, opened.epoch, opened.round);
    let body = format!("Review round {} started", opened.round);
    let data = serde_json::to_value(opened).expect("a round always serializes");
    Ok(db
        .insert_factory_note_once_with(
            factory_id,
            Some(task_id),
            &key,
            REVIEW_ROUND,
            &[],
            &body,
            &data,
        )?
        .map(|_| key))
}

/// Close a claimed round that never got a reviewer started: it does not
/// count, and the lead hears nothing (the spawn returned the error).
pub fn abandon_round(
    db: &Database,
    factory_id: &str,
    task_id: &str,
    key: &str,
    opened: &RoundOpened,
    reason: &str,
) -> Result<bool> {
    let resolved = RoundResolved {
        record: ReviewRoundRecord {
            round: opened.round,
            head_sha: opened.head_sha.clone(),
            base_sha: opened.base_sha.clone(),
            counts: false,
            ..ReviewRoundRecord::default()
        },
        loop_on: opened.loop_on,
        abandoned: true,
        ..RoundResolved::default()
    };
    let mut data = serde_json::to_value(&resolved).expect("a round always serializes");
    data["reason"] = reason.into();
    Ok(db
        .resolve_review_round_once(
            factory_id,
            task_id,
            key,
            REVIEW_ROUND_RESOLVED,
            &format!("Review round {} did not start", opened.round),
            &data,
            &[],
        )?
        .is_some())
}

// ----- PRIOR -----

/// The "Prior review rounds" section of a reviewer's or merger's brief
/// from round 2 on: the ledger (id, priority, `path:line`, one line, what
/// became of it), at most [`PRIOR_MAX_FINDINGS`] entries and
/// [`PRIOR_MAX_CHARS`] characters, open ones first, then what this round
/// reviews (`delta`: `prev..head` and the fixes; `full`: the whole branch).
pub fn prior_section(
    round: u32,
    ledger: &[LedgerFinding],
    rereview: &Rereview,
    prev_head: Option<&str>,
    head: Option<&str>,
) -> String {
    if round < 2 {
        return String::new();
    }
    let mut sorted: Vec<&LedgerFinding> = ledger.iter().collect();
    sorted.sort_by_key(|f| {
        (
            !is_open(f.outcome),
            f.priority.unwrap_or(FindingPriority::P3),
        )
    });
    let scope = match rereview {
        Rereview::Full => "This is round {round}. Review the whole branch again, as round 1 did, \
                           and say for each finding below whether it is fixed: raise it again \
                           (same path and line) if it is not."
            .replace("{round}", &round.to_string()),
        _ => {
            let range = match (prev_head, head) {
                (Some(p), Some(h)) => format!("`git diff {p}..{h}`"),
                (Some(p), None) => format!("`git diff {p}..HEAD`"),
                _ => "the commits since the last review round".to_string(),
            };
            format!(
                "This is round {round}, a delta review. Review only what changed since the last \
                 round ({range}) and verify the fixes for the findings below: raise one again \
                 (same path and line) if its fix does not hold, and do not re-review the rest of \
                 the branch."
            )
        }
    };
    let mut out = format!("{scope}\n\nThe findings ledger so far:");
    let mut shown = 0;
    for f in &sorted {
        if shown == PRIOR_MAX_FINDINGS {
            break;
        }
        let location = match f.line {
            Some(l) => format!("{}:{l}", f.path),
            None => f.path.clone(),
        };
        let priority = f.priority.map(|p| format!("{p:?} ")).unwrap_or_default();
        let line = format!(
            "\n- `{}` {priority}`{location}` ({}): {}",
            f.id,
            outcome_word(f.outcome),
            super::one_line(&f.scenario, FINDING_LINE_CHARS)
        );
        if out.chars().count() + line.chars().count() > PRIOR_MAX_CHARS {
            break;
        }
        out.push_str(&line);
        shown += 1;
    }
    if shown < sorted.len() {
        out.push_str(&format!(
            "\n- … and {} more not shown (fixed or lower priority first left out).",
            sorted.len() - shown
        ));
    }
    if sorted.is_empty() {
        out.push_str("\n- (empty)");
    }
    out
}

fn outcome_word(outcome: FindingOutcome) -> &'static str {
    match outcome {
        FindingOutcome::Open => "open",
        FindingOutcome::Carried => "open, raised again",
        FindingOutcome::Fixed => "reported fixed",
        FindingOutcome::Declined => "declined",
        FindingOutcome::Deferred => "deferred",
    }
}

/// The PRIOR section for the next round of `state` (empty for round 1 and
/// without a loop), with the fix reports since the last round applied.
pub fn prior_for_next_round(db: &Database, state: &TaskLoop, head: Option<&str>) -> Result<String> {
    prior_for_round(db, state, state.next_round(), head)
}

/// The PRIOR section for round `round` of `state` (a reviewer's, or the
/// merge run's of the round in progress): the ledger after the newest
/// earlier round that counted, with the fix reports since applied.
pub fn prior_for_round(
    db: &Database,
    state: &TaskLoop,
    round: u32,
    head: Option<&str>,
) -> Result<String> {
    let Some(review_loop) = &state.review_loop else {
        return Ok(String::new());
    };
    let Some(last) = state
        .rounds
        .iter()
        .rev()
        .filter(|r| r.opened.round < round)
        // A round that did not count reviewed nothing: the delta runs from
        // the newest round that did.
        .find(|r| r.counts())
    else {
        return Ok(String::new());
    };
    let reports = fix_reports_since(db, &state.task_id, last.resolved_at.as_deref())?;
    let mut ledger = last
        .resolved
        .as_ref()
        .map(|r| r.ledger.clone())
        .unwrap_or_default();
    apply_fix_reports(&mut ledger, &reports);
    if state.closed == Some(LoopClosed::Accepted) {
        defer_open(&mut ledger);
    }
    Ok(prior_section(
        round,
        &ledger,
        &review_loop.rereview,
        last.opened.head_sha.as_deref(),
        head,
    ))
}

// ----- the owner's answers -----

/// What [`answer`] did.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct AnswerOutcome {
    pub task_id: String,
    pub round: u32,
    pub answer: LoopAnswer,
    /// The ask this answer completed, if it was open.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub closed_action_id: Option<i64>,
    /// The answer's event id.
    pub event_id: i64,
}

/// Record the owner's answer to the round waiting on them: exactly once
/// per round (a second answer, from any connection, is
/// `review_loop_not_waiting`), with the ask completed in the same
/// transaction. "Run one more round" buys one round; with `then: stop` it
/// is offered once. "Take it over" blocks the task.
pub fn answer(
    db: &Database,
    factory_id: &str,
    task_id: &str,
    answer: LoopAnswer,
) -> Result<AnswerOutcome> {
    answer_ask(db, factory_id, task_id, answer, None)
}

/// [`answer`], but with `ask_action_id` only if the round waiting now is
/// the one whose ask the caller saw. A stale card, or a retry after a
/// reconnect, would otherwise answer a later round (and "run one more
/// round" would buy one the owner never saw). A mismatch is "that round was
/// answered already" and writes nothing. The ask's id, not the round
/// number, names the round: numbers start again after `task_restart`, ids
/// never repeat. `None` checks nothing, as [`answer`].
pub fn answer_ask(
    db: &Database,
    factory_id: &str,
    task_id: &str,
    answer: LoopAnswer,
    ask_action_id: Option<i64>,
) -> Result<AnswerOutcome> {
    answer_ask_by(db, factory_id, task_id, answer, ask_action_id, None)
}

/// [`answer_ask`] for the remote caller `by`, recorded with the answer.
pub fn answer_ask_by(
    db: &Database,
    factory_id: &str,
    task_id: &str,
    answer: LoopAnswer,
    ask_action_id: Option<i64>,
    by: Option<&super::decided_by::DecidedBy>,
) -> Result<AnswerOutcome> {
    let task = match db.get_factory_task(task_id)? {
        Some(t) if t.factory_id == factory_id => t,
        _ => return Err(FactoryError::not_found("task", task_id)),
    };
    let factory = db
        .get_factory(factory_id)?
        .ok_or_else(|| FactoryError::not_found("factory", factory_id))?;
    let state = task_loop(db, &factory.recipe, &task, None)?;
    let not_waiting = |why: &str| FactoryError::ReviewLoopNotWaiting {
        task_id: task_id.to_string(),
        why: why.to_string(),
    };
    let Some(round) = state.waiting_round() else {
        return Err(not_waiting("no review round is waiting on an answer"));
    };
    // The write below is keyed by this round, so it cannot land on a later
    // one: checking the snapshot's round is enough.
    if let Some(seen) = ask_action_id
        && round.ask_action_id != Some(seen)
    {
        return Err(not_waiting("that round was answered already"));
    }
    if answer == LoopAnswer::RunRound && !state.run_round_offered() {
        return Err(not_waiting(
            "the loop stops after one extra round (then: stop); accept or take it over",
        ));
    }
    let body = format!(
        "Review loop: {} (answering round {})",
        answer.sentence(),
        round.opened.round
    );
    let data = serde_json::json!({
        "answer": answer.as_str(),
        "round": round.opened.round,
    });
    let written = db
        .answer_review_loop_once(
            factory_id,
            task_id,
            &round.key,
            REVIEW_LOOP_ANSWER,
            REVIEW_LOOP_ASK,
            &body,
            &data,
            &body,
            // Taking it over blocks the task in the answer's transaction.
            (answer == LoopAnswer::TakeOver).then_some(TAKEN_OVER),
            by,
        )?
        .ok_or_else(|| not_waiting("that round was answered already"))?;
    Ok(AnswerOutcome {
        task_id: task_id.to_string(),
        round: round.opened.round,
        answer,
        closed_action_id: written.closed_action,
        event_id: written.answer_id,
    })
}

/// Whether "run one more round" is offered for the round waiting on the
/// owner; see [`TaskLoop::run_round_offered`].
pub fn run_round_offered(state: &TaskLoop) -> bool {
    state.run_round_offered()
}

/// Set (or with `None`, clear) the task's own loop, which wins over the
/// recipe's. The loop goes through `review_loop::normalize`, as every
/// other way of writing one does.
pub fn set_override(
    db: &Database,
    factory_id: &str,
    task_id: &str,
    input: Option<&super::review_loop::LoopInput>,
) -> Result<FactoryEvent> {
    match db.get_factory_task(task_id)? {
        Some(t) if t.factory_id == factory_id => {}
        _ => return Err(FactoryError::not_found("task", task_id)),
    }
    let review_loop = match input {
        None => None,
        Some(input) => {
            let normalized = super::review_loop::normalize(&super::review_loop::ReviewInput {
                review_loop: Some(input.clone()),
                ..Default::default()
            })
            .map_err(|issues| {
                FactoryError::Invalid(
                    issues
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>()
                        .join("; "),
                )
            })?;
            normalized.patch.review_loop
        }
    };
    let body = match &review_loop {
        Some(l) => format!(
            "Task review loop set: {} round(s) without asking, then {}",
            l.auto_rounds,
            l.then.as_str()
        ),
        None => "Task review loop cleared: the recipe's applies".to_string(),
    };
    Ok(db.insert_factory_event(
        factory_id,
        Some(task_id),
        Some(&format!("review-loop-override:{task_id}")),
        FactoryEventKind::Note,
        &body,
        Some(&serde_json::json!({
            "event": REVIEW_LOOP_OVERRIDE,
            "review_loop": review_loop,
        })),
    )?)
}

// ----- the drawer's read -----

/// One round as the task drawer reads it: the record, the ledger after it,
/// and the owner's side. Every field T24 added after the first cut is
/// `#[serde(default)]`, so an older payload still reads.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReviewRoundDetail {
    #[serde(flatten)]
    pub record: ReviewRoundRecord,
    pub ledger: Vec<LedgerFinding>,
    pub resolved: bool,
    pub abandoned: bool,
    pub loop_on: bool,
    pub open_blocking: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<LoopAnswer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ask_action_id: Option<i64>,
    pub ask_open: bool,
    /// The task's total cost when the round resolved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_run_id: Option<String>,
    /// This round waits on the owner's answer now.
    #[serde(default)]
    pub waiting: bool,
    /// The answers the owner may give now (`run_round` only when offered);
    /// empty unless `waiting`.
    #[serde(default)]
    pub options: Vec<LoopAnswer>,
    /// "Run one more round" is among `options`.
    #[serde(default)]
    pub run_round_offered: bool,
    /// Why the round waits, when it does.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub waiting_reason: Option<LoopReason>,
    /// "Round n of m": the counted rounds up to and including this one...
    #[serde(default)]
    pub rounds_counted: u32,
    /// ...of the rounds the loop allows now (`auto_rounds` plus the
    /// owner's grants, a change request that let a round run past the
    /// allowance included); absent without a loop, which caps nothing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rounds_allowed: Option<u32>,
    /// The loop in force for the task, `None` without one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review_loop: Option<ReviewLoop>,
    /// The loop in force is the task's own, not the recipe's.
    #[serde(default)]
    pub overridden: bool,
    /// What this round cost: the task's spend since the previous round
    /// resolved (its reviewers, merge, and the fix before it).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub round_cost_usd: Option<f64>,
    /// Each finding of the ledger after this round: id, priority, outcome
    /// and the round whose fix run addressed it.
    #[serde(default)]
    pub finding_details: Vec<RoundFindingDetail>,
    /// The lead's take on the round's ask: their newest decision on the
    /// task after the round resolved (and before it was answered).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lead_take: Option<LeadTake>,
}

/// One ledger finding in a round's detail.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RoundFindingDetail {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub priority: Option<FindingPriority>,
    /// `open` stays `open` after a round that converged on a finding the
    /// loop does not block on (see `blocking`); once the task is `done`,
    /// what was still open in the newest counted round shows `deferred`.
    pub outcome: FindingOutcome,
    /// Whether the loop in force counts this finding's priority as
    /// blocking (a finding without a priority counts); `None` without a
    /// loop, or from an older build.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocking: Option<bool>,
    /// The round after which the fix run that reported it fixed or
    /// declined ran (`None`: no fix report named it).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub addressed_after_round: Option<u32>,
}

/// The lead's decision about a round's ask.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LeadTake {
    pub event_id: i64,
    pub text: String,
}

/// The task's rounds since its last restart, oldest first. A round still
/// out has its spawn facts only.
pub fn task_review_rounds(
    db: &Database,
    factory_id: &str,
    task_id: &str,
) -> Result<Vec<ReviewRoundDetail>> {
    let task = match db.get_factory_task(task_id)? {
        Some(t) if t.factory_id == factory_id => t,
        _ => return Err(FactoryError::not_found("task", task_id)),
    };
    let factory = db
        .get_factory(factory_id)?
        .ok_or_else(|| FactoryError::not_found("factory", factory_id))?;
    let state = task_loop(db, &factory.recipe, &task, None)?;
    // The newest counted round shows the ledger as it stands now: the fix
    // reports since applied, and `deferred` once the loop was accepted.
    // A task that reached `done` was approved with what was still open:
    // that shows as `deferred` (no fix is assumed that no report recorded).
    let newest = state.last_counted();
    let current = match newest {
        Some(r) => {
            let mut ledger =
                state.ledger(&fix_reports_since(db, &task.id, r.resolved_at.as_deref())?);
            if task.stage == crate::model::TaskStage::Done {
                defer_open(&mut ledger);
            }
            Some((r.key.clone(), ledger))
        }
        None => None,
    };
    let addressed = addressed_after(db, &state)?;
    let waiting_key = state.waiting_round().map(|r| r.key.clone());
    let offered = state.run_round_offered();
    let mut counted = 0u32;
    let mut out = Vec::with_capacity(state.rounds.len());
    for r in &state.rounds {
        if r.counts() {
            counted += 1;
        }
        let resolved = r.resolved.clone();
        let record = match &resolved {
            Some(x) => x.record.clone(),
            None => ReviewRoundRecord {
                round: r.opened.round,
                head_sha: r.opened.head_sha.clone(),
                base_sha: r.opened.base_sha.clone(),
                reviewers: r
                    .opened
                    .members
                    .iter()
                    .zip(r.opened.labels.iter())
                    .map(
                        |(id, label)| crate::model::factory_review_loop::RoundReviewer {
                            label: label.clone(),
                            run_id: Some(id.clone()),
                            ..Default::default()
                        },
                    )
                    .collect(),
                ..ReviewRoundRecord::default()
            },
        };
        let ledger = match &current {
            Some((key, now)) if *key == r.key => now.clone(),
            _ => resolved
                .as_ref()
                .map(|x| x.ledger.clone())
                .unwrap_or_default(),
        };
        let waiting = waiting_key.as_deref() == Some(r.key.as_str());
        let options: Vec<LoopAnswer> = if waiting {
            let mut o = Vec::new();
            if offered {
                o.push(LoopAnswer::RunRound);
            }
            o.extend([LoopAnswer::Accept, LoopAnswer::TakeOver]);
            o
        } else {
            Vec::new()
        };
        let finding_details = ledger
            .iter()
            .map(|f| RoundFindingDetail {
                id: f.id.clone(),
                priority: f.priority,
                outcome: f.outcome,
                blocking: state
                    .review_loop
                    .as_ref()
                    .map(|l| f.priority.is_none_or(|p| l.blocking.contains(&p))),
                addressed_after_round: addressed
                    .iter()
                    .filter(|(round, _)| *round <= r.opened.round)
                    .filter(|(_, ids)| ids.contains(&f.id))
                    .map(|(round, _)| *round)
                    .next_back(),
            })
            .collect();
        let lead_take = if r.ask_action_id.is_some() || waiting {
            lead_take(db, factory_id, task_id, r)?
        } else {
            None
        };
        out.push(ReviewRoundDetail {
            record,
            ledger,
            resolved: resolved.is_some(),
            abandoned: resolved.as_ref().is_some_and(|x| x.abandoned),
            loop_on: r.opened.loop_on,
            open_blocking: resolved.as_ref().map_or(0, |x| x.open_blocking),
            answer: r.answer,
            ask_action_id: r.ask_action_id,
            ask_open: r.ask_open,
            cost_usd: resolved.as_ref().and_then(|x| x.cost_usd),
            result_run_id: resolved.as_ref().and_then(|x| x.result_run_id.clone()),
            waiting,
            run_round_offered: options.contains(&LoopAnswer::RunRound),
            options,
            waiting_reason: waiting.then(|| state.waiting_reason(r)),
            rounds_counted: counted,
            rounds_allowed: state.is_on().then(|| state.reported_allowed()),
            review_loop: state.review_loop.clone(),
            overridden: state.overridden,
            round_cost_usd: resolved.as_ref().and_then(|x| x.round_cost_usd),
            finding_details,
            lead_take,
        });
    }
    Ok(out)
}

/// For each counted round, oldest first, the ledger ids the fix runs that
/// settled after it (and before the next round was claimed) reported fixed
/// or declined.
fn addressed_after(db: &Database, state: &TaskLoop) -> Result<Vec<(u32, Vec<String>)>> {
    let runs = super::runs::list_runs_for_task(db, &state.task_id)?;
    let mut out = Vec::new();
    for (i, r) in state.rounds.iter().enumerate() {
        if !r.counts() {
            continue;
        }
        let from = r.resolved_at.as_deref().and_then(super::parse_time);
        let until = state
            .rounds
            .get(i + 1..)
            .and_then(|rest| rest.first())
            .and_then(|next| super::parse_time(&next.opened_at));
        let ids: Vec<String> = runs
            .iter()
            .filter(|run| run.role_kind == RoleKind::Fix && run.status == RunStatus::Completed)
            .filter(|run| {
                let at = run.finished_at.as_deref().and_then(super::parse_time);
                from.is_none_or(|f| at.is_none_or(|t| t >= f))
                    && until.is_none_or(|u| at.is_none_or(|t| t <= u))
            })
            .filter_map(|run| serde_json::from_value::<WorkerReport>(run.report.clone()?).ok())
            .flat_map(|report| report.findings_addressed.into_iter().map(|a| a.id))
            .collect();
        out.push((r.opened.round, ids));
    }
    Ok(out)
}

/// The lead's newest decision on the task after `round` resolved, before
/// it was answered (the automatic acceptance is not the lead's).
fn lead_take(
    db: &Database,
    factory_id: &str,
    task_id: &str,
    round: &RoundView,
) -> Result<Option<LeadTake>> {
    let Some(after) = round.resolved_event_id else {
        return Ok(None);
    };
    let events = db.list_factory_task_events_page(factory_id, task_id, Some(after), 500)?;
    let answered_at = events
        .iter()
        .find(|e| {
            note_key(e) == Some(REVIEW_LOOP_ANSWER) && e.run_id.as_deref() == Some(&round.key)
        })
        .map(|e| e.id);
    Ok(events
        .iter()
        .rev()
        .find(|e| {
            e.kind == FactoryEventKind::Decision
                && answered_at.is_none_or(|a| e.id < a)
                && note_key(e) != Some(REVIEW_LOOP_AUTO_ACCEPT)
        })
        .map(|e| LeadTake {
            event_id: e.id,
            text: e.body.clone(),
        }))
}

#[cfg(test)]
mod tests;
