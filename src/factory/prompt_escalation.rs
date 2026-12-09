//! Escalating a member prompt the lead has not answered.
//!
//! While the lead can handle prompts, a question, plan or approval request
//! from an implement, fix or review run goes to the lead and not to the
//! owner (`overview::lead_can_handle_prompts`). If the lead never answers,
//! the member would wait silently until its deadline. A prompt still open
//! [`PROMPT_ESCALATION_SETTING`] seconds after its `run_needs_attention`
//! note escalates to the owner, once per `(run_id, request_id)`: the
//! supervisor claims a [`PROMPT_ESCALATED`] note (the dedupe record, so a
//! restart or a second tick never repeats it), then notifies the owner, and
//! the Overview lists the run in `needs_you` until the prompt closes.
//!
//! A prompt is open while its run is `needs_attention` and no closer came
//! after its note: a `run_attention_cleared` of the run (written when no
//! prompt remains), or a `lead_responded` with the same `request_id`.
//! Escalation changes neither who may answer nor the run: the lead may
//! still answer, and the owner may answer in the run's chat.
//!
//! Notes without a `request_id` (`orchestration::set_attention`, and rows
//! from before prompt notes existed) count only when the run's current
//! attention episode has no prompt note at all: then the episode's first
//! such note is one prompt, keyed by its event id.
//!
//! Pure over a run, its notes, `now` and the threshold, but for [`due`],
//! [`escalated_or_due_runs`] and [`claim`], which read or write the log.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};

use crate::db::Database;
use crate::model::{FactoryEvent, FactoryRun, RoleKind, RunStatus};

use super::orchestration::{LEAD_RESPONDED, RUN_ATTENTION_CLEARED, RUN_NEEDS_ATTENTION};
use super::{Result, parse_time};

/// `data.event` of the note that records a prompt's escalation; with
/// `data.episode` set to [`OpenPrompt::key`] it is the dedupe record.
pub const PROMPT_ESCALATED: &str = "prompt_escalated";
/// The app setting (seconds) after which an unanswered member prompt
/// escalates to the owner. `0` turns escalation off.
pub const PROMPT_ESCALATION_SETTING: &str = "factory_prompt_escalation_seconds";
/// The threshold when the setting is unset or not a whole number.
pub const DEFAULT_PROMPT_ESCALATION_SECONDS: i64 = 300;
/// The smallest positive threshold; smaller ones are raised to it (the
/// supervisor ticks every 30 s, so a shorter wait could not be kept).
pub const MIN_PROMPT_ESCALATION_SECONDS: i64 = 30;

/// The note keys this module reads.
const KEYS: &[&str] = &[
    RUN_NEEDS_ATTENTION,
    RUN_ATTENTION_CLEARED,
    LEAD_RESPONDED,
    PROMPT_ESCALATED,
];

/// The escalation threshold from the app settings; `None` when off.
pub fn escalation_threshold(db: &Database) -> Result<Option<i64>> {
    Ok(threshold_from(
        db.get_app_setting(PROMPT_ESCALATION_SETTING)?.as_deref(),
    ))
}

/// `0` is off; a positive whole number is raised to
/// [`MIN_PROMPT_ESCALATION_SECONDS`]; anything else (unset, negative, not
/// a number) is [`DEFAULT_PROMPT_ESCALATION_SECONDS`].
pub(crate) fn threshold_from(setting: Option<&str>) -> Option<i64> {
    match setting.and_then(|s| s.trim().parse::<i64>().ok()) {
        Some(0) => None,
        Some(n) if n > 0 => Some(n.max(MIN_PROMPT_ESCALATION_SECONDS)),
        _ => Some(DEFAULT_PROMPT_ESCALATION_SECONDS),
    }
}

/// One member prompt still open in its run's current attention episode.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenPrompt {
    pub run_id: String,
    /// The prompt's request id; `None` for a note without one.
    pub request_id: Option<String>,
    /// The dedupe key: the request id, or `legacy:<note id>`.
    pub key: String,
    /// `question`, `plan`, `approval`, or `prompt` when unrecorded.
    pub kind: String,
    /// When its first `run_needs_attention` note was written.
    pub since: String,
    /// A [`PROMPT_ESCALATED`] note with this key exists for the run.
    pub escalated: bool,
}

impl OpenPrompt {
    /// Seconds since [`Self::since`] at `now` (0 when unreadable).
    pub fn waited_seconds(&self, now: DateTime<Utc>) -> i64 {
        parse_time(&self.since).map_or(0, |t| (now - t).num_seconds().max(0))
    }

    /// Open for at least `threshold` seconds (never, when off).
    pub fn is_due(&self, now: DateTime<Utc>, threshold: Option<i64>) -> bool {
        threshold
            .is_some_and(|t| parse_time(&self.since).is_some() && self.waited_seconds(now) >= t)
    }
}

fn data_str<'a>(event: &'a FactoryEvent, key: &str) -> Option<&'a str> {
    event
        .data
        .as_ref()?
        .get(key)?
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn note_key(event: &FactoryEvent) -> Option<&str> {
    data_str(event, "event")
}

/// The open prompts of `run`, oldest first, from `notes` (the run's notes
/// tagged with any of this module's keys, oldest first; notes of other runs
/// are ignored). Empty unless `run` is a member run in `needs_attention`.
pub fn open_prompts(run: &FactoryRun, notes: &[&FactoryEvent]) -> Vec<OpenPrompt> {
    if run.role_kind == RoleKind::Lead || run.status != RunStatus::NeedsAttention {
        return Vec::new();
    }
    let mine: Vec<&FactoryEvent> = notes
        .iter()
        .copied()
        .filter(|e| e.run_id.as_deref() == Some(run.id.as_str()))
        .collect();
    let escalated: HashSet<&str> = mine
        .iter()
        .filter(|e| note_key(e) == Some(PROMPT_ESCALATED))
        .filter_map(|e| data_str(e, "episode"))
        .collect();
    // The current episode starts after the run's last clear.
    let start = mine
        .iter()
        .rposition(|e| note_key(e) == Some(RUN_ATTENTION_CLEARED))
        .map_or(0, |i| i + 1);
    let episode = &mine[start..];
    // Per request id: the first note's index, and whether a later
    // `lead_responded` closed it.
    let mut prompts: Vec<(&str, &FactoryEvent)> = Vec::new();
    let mut first_at: HashMap<&str, usize> = HashMap::new();
    let mut legacy: Option<&FactoryEvent> = None;
    for event in episode {
        match note_key(event) {
            Some(RUN_NEEDS_ATTENTION) => match data_str(event, "request_id") {
                Some(req) => {
                    if !first_at.contains_key(req) {
                        first_at.insert(req, prompts.len());
                        prompts.push((req, event));
                    }
                }
                None => {
                    legacy.get_or_insert(event);
                }
            },
            Some(LEAD_RESPONDED) => {
                if let Some(req) = data_str(event, "request_id")
                    && let Some(i) = first_at.remove(req)
                {
                    // Closed: a later note for the same id starts afresh.
                    prompts[i].0 = "";
                }
            }
            _ => {}
        }
    }
    let had_prompt_note = !prompts.is_empty();
    let mut out: Vec<OpenPrompt> = prompts
        .into_iter()
        .filter(|(req, _)| !req.is_empty())
        .map(|(req, note)| OpenPrompt {
            run_id: run.id.clone(),
            request_id: Some(req.to_string()),
            key: req.to_string(),
            kind: data_str(note, "kind").unwrap_or("prompt").to_string(),
            since: note.created_at.clone(),
            escalated: escalated.contains(req),
        })
        .collect();
    if !had_prompt_note && let Some(note) = legacy {
        let key = format!("legacy:{}", note.id);
        out.push(OpenPrompt {
            run_id: run.id.clone(),
            request_id: None,
            escalated: escalated.contains(key.as_str()),
            key,
            kind: "prompt".to_string(),
            since: note.created_at.clone(),
        });
    }
    out
}

/// The prompts of `run` the supervisor should escalate now: open, due, and
/// not escalated yet.
pub fn due_prompts(
    run: &FactoryRun,
    notes: &[&FactoryEvent],
    now: DateTime<Utc>,
    threshold: Option<i64>,
) -> Vec<OpenPrompt> {
    if threshold.is_none() {
        return Vec::new();
    }
    open_prompts(run, notes)
        .into_iter()
        .filter(|p| !p.escalated && p.is_due(now, threshold))
        .collect()
}

/// Whether the owner's `needs_you` lists `run` (a `needs_attention` run).
/// The lead's own run, and any run while the lead cannot handle prompts,
/// are listed as before. Otherwise a member run is listed once one of its
/// open prompts is escalated or due, so the Overview is right before the
/// supervisor's next tick; one item per run, never two.
pub fn owner_sees(
    run: &FactoryRun,
    notes: &[&FactoryEvent],
    now: DateTime<Utc>,
    threshold: Option<i64>,
    lead_can_handle: bool,
) -> bool {
    if run.role_kind == RoleKind::Lead || !lead_can_handle {
        return true;
    }
    open_prompts(run, notes)
        .iter()
        .any(|p| p.escalated || p.is_due(now, threshold))
}

/// A due prompt and its run.
#[derive(Debug, Clone)]
pub struct DuePrompt {
    pub run: FactoryRun,
    pub prompt: OpenPrompt,
}

/// The member runs of `factory_id` in `needs_attention`, oldest first.
fn waiting_runs(db: &Database, factory_id: &str) -> Result<Vec<FactoryRun>> {
    Ok(db
        .list_factory_runs(factory_id)?
        .into_iter()
        .filter(|r| r.role_kind != RoleKind::Lead && r.status == RunStatus::NeedsAttention)
        .collect())
}

/// Every prompt of `factory_id` due for escalation at `now`. No read of
/// the notes when no member run waits.
pub fn due(
    db: &Database,
    factory_id: &str,
    now: DateTime<Utc>,
    threshold: Option<i64>,
) -> Result<Vec<DuePrompt>> {
    if threshold.is_none() {
        return Ok(Vec::new());
    }
    let runs = waiting_runs(db, factory_id)?;
    if runs.is_empty() {
        return Ok(Vec::new());
    }
    let notes = db.list_factory_notes_any(factory_id, KEYS)?;
    let refs: Vec<&FactoryEvent> = notes.iter().collect();
    Ok(runs
        .into_iter()
        .flat_map(|run| {
            due_prompts(&run, &refs, now, threshold)
                .into_iter()
                .map(move |prompt| DuePrompt {
                    run: run.clone(),
                    prompt,
                })
        })
        .collect())
}

/// The ids of `runs` (any; the waiting member runs are picked out) with an
/// open prompt escalated or due at `now`: what `needs_you` adds while the
/// lead can handle prompts.
pub fn escalated_or_due_runs(
    db: &Database,
    factory_id: &str,
    runs: &[FactoryRun],
    now: DateTime<Utc>,
    threshold: Option<i64>,
) -> Result<HashSet<String>> {
    let waiting: Vec<&FactoryRun> = runs
        .iter()
        .filter(|r| r.role_kind != RoleKind::Lead && r.status == RunStatus::NeedsAttention)
        .collect();
    if waiting.is_empty() {
        return Ok(HashSet::new());
    }
    let notes = db.list_factory_notes_any(factory_id, KEYS)?;
    let refs: Vec<&FactoryEvent> = notes.iter().collect();
    Ok(waiting
        .into_iter()
        .filter(|r| owner_sees(r, &refs, now, threshold, true))
        .map(|r| r.id.clone())
        .collect())
}

/// Claim `due`'s escalation: write its [`PROMPT_ESCALATED`] note unless one
/// with the same key exists for the run (checked in the same transaction).
/// `true` for the one caller that wrote it, across ticks, racing callers
/// and restarts; only that caller notifies the owner.
pub fn claim(db: &Database, due: &DuePrompt, now: DateTime<Utc>) -> Result<bool> {
    let waited = due.prompt.waited_seconds(now);
    let body = format!(
        "{} unanswered for {}; escalated to you",
        capitalized(&due.prompt.kind),
        minutes(waited)
    );
    Ok(db
        .insert_factory_episode_note_once(
            &due.run.factory_id,
            due.run.task_id.as_deref(),
            &due.run.id,
            PROMPT_ESCALATED,
            &due.prompt.key,
            &body,
            &serde_json::json!({
                "request_id": due.prompt.request_id,
                "kind": due.prompt.kind,
                "waited_seconds": waited,
                "since": due.prompt.since,
            }),
        )?
        .is_some())
}

fn capitalized(word: &str) -> String {
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => "Prompt".to_string(),
    }
}

fn minutes(seconds: i64) -> String {
    let m = seconds / 60;
    if m >= 1 {
        format!("{m}m")
    } else {
        format!("{seconds}s")
    }
}

#[cfg(test)]
mod tests;
