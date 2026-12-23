//! IO-free view model for the factory screens: the sentences, column
//! groupings and glyph rules, with the
//! English strings (`locales/en/factory*.json`).

use claudette::factory::recipe::RecipeIssue;
use claudette::model::factory_overview::{
    FactoryHealth, FactoryOverview, HealthKind, LeadState, NextStepKind, WaitsOn,
};
use claudette::model::{
    FactoryStatus, FactoryStatusSnapshot, LastRunEnd, RunStatus, RunSummary, SpawnBlock,
    StallCause, StallInfo, TaskStage, TaskSummary,
};

use crate::i18n::{t, tf};
use crate::ui::agent_status::AgentState;

// ------------------------------------------------------------ formatting

/// `formatDuration`: "N s", "N min", "H h M min"; with `days`, 24 h or
/// more is "N days".
pub fn duration(seconds: i64, days: bool) -> String {
    let s = seconds.max(0);
    if s < 60 {
        return crate::i18n::tf("factory", "duration.s", &[("s", &s)]);
    }
    let minutes = s / 60;
    if minutes < 60 {
        return crate::i18n::tf("factory", "duration.m", &[("m", &minutes)]);
    }
    let hours = minutes / 60;
    if days && hours >= 24 {
        let d = hours / 24;
        return tf("factory", "duration.days", &[("count", &d)]);
    }
    let m = minutes % 60;
    if m == 0 {
        tf("factory", "duration.h", &[("h", &hours)])
    } else {
        crate::i18n::tf("factory", "duration.h_m", &[("h", &hours), ("m", &m)])
    }
}

/// `formatUsd`: 2 decimals, none at $100 or more; unpriced is "—".
pub fn usd(v: f64) -> String {
    if !v.is_finite() || v <= 0.0 {
        return "—".into();
    }
    if v >= 100.0 {
        format!("${:.0}", v.round())
    } else {
        format!("${v:.2}")
    }
}

/// A budget figure: whole dollars drop their cents ("$60").
pub fn budget(v: f64) -> String {
    if (v - v.round()).abs() < 0.005 {
        format!("${:.0}", v.round())
    } else {
        format!("${v:.2}")
    }
}

/// `formatAge`: "now" under 90 s, then minutes under 90 min, hours under
/// 36 h, days after.
pub fn age(seconds: i64) -> String {
    let s = seconds.max(0);
    if s < 90 {
        t("factory", "tracks.now").into()
    } else if s < 90 * 60 {
        tf(
            "factory",
            "duration.minutes_ago",
            &[("n", &((s + 30) / 60))],
        )
    } else if s < 36 * 3600 {
        tf(
            "factory",
            "duration.hours_ago",
            &[("n", &((s + 1800) / 3600))],
        )
    } else {
        match (s + 43_200) / 86_400 {
            2 => t("common", "day_before_yesterday").into(),
            d => tf("common", "day_ago", &[("count", &d)]),
        }
    }
}

pub fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// Seconds since a stored timestamp (RFC 3339 or SQLite's format).
pub fn seconds_since(ts: &str, now: chrono::DateTime<chrono::Utc>) -> Option<i64> {
    use chrono::{DateTime, NaiveDateTime, TimeZone, Utc};
    let t = DateTime::parse_from_rfc3339(ts)
        .map(|d| d.with_timezone(&Utc))
        .ok()
        .or_else(|| {
            NaiveDateTime::parse_from_str(ts, "%Y-%m-%d %H:%M:%S%.f")
                .ok()
                .map(|n| Utc.from_utc_datetime(&n))
        })?;
    Some((now - t).num_seconds())
}

// ------------------------------------------------------------- labels

pub fn status_label(s: FactoryStatus) -> &'static str {
    match s {
        FactoryStatus::Active => crate::i18n::t("factory", "status.active"),
        FactoryStatus::Paused => crate::i18n::t("factory", "status.paused"),
        FactoryStatus::Completed => crate::i18n::t("factory", "run_status.completed"),
        FactoryStatus::Archived => crate::i18n::t("factory", "status.archived"),
    }
}

/// `stage.*`: the stage name used outside the board.
pub fn stage_label(s: TaskStage) -> &'static str {
    match s {
        TaskStage::Backlog => crate::i18n::t("factory", "stage.backlog"),
        TaskStage::InFlight => crate::i18n::t("factory", "stage.in_flight"),
        TaskStage::InReview => crate::i18n::t("factory", "stage.in_review"),
        TaskStage::AwaitingApproval => crate::i18n::t("factory", "stage.awaiting_approval"),
        TaskStage::Done => crate::i18n::t("factory", "stage.done"),
    }
}

/// `column.*`: board column titles.
pub fn column_title(s: TaskStage) -> &'static str {
    match s {
        TaskStage::AwaitingApproval => crate::i18n::t("factory", "column.awaiting_approval"),
        other => stage_label(other),
    }
}

pub fn run_status_key(s: RunStatus) -> &'static str {
    match s {
        RunStatus::Queued => "queued",
        RunStatus::Running => "running",
        RunStatus::NeedsAttention => "needs_attention",
        RunStatus::Completed => "completed",
        RunStatus::Failed => "failed",
        RunStatus::Stopped => "stopped",
        RunStatus::TimedOut => "timed_out",
    }
}

pub fn run_glyph(s: RunStatus) -> AgentState {
    match s {
        RunStatus::NeedsAttention => AgentState::NeedsYou,
        RunStatus::Queued | RunStatus::Running => AgentState::Running,
        RunStatus::Completed => AgentState::Done,
        RunStatus::Failed | RunStatus::Stopped | RunStatus::TimedOut => AgentState::Stopped,
    }
}

pub fn is_active_run(s: RunStatus) -> bool {
    matches!(
        s,
        RunStatus::Queued | RunStatus::Running | RunStatus::NeedsAttention
    )
}

/// "{Backend} {model}", or "default agent".
pub fn agent_label(backend: Option<&str>, model: Option<&str>) -> String {
    // The configured backend's label, falling back to its id.
    let backend = backend.map(|id| {
        BACKEND_LABELS
            .with_borrow(|l| l.get(id).cloned())
            .unwrap_or_else(|| id.to_string())
    });
    let parts: Vec<&str> = [backend.as_deref(), model]
        .into_iter()
        .flatten()
        .filter(|s| !s.is_empty())
        .collect();
    if parts.is_empty() {
        crate::i18n::t("factory", "card.default_agent").into()
    } else {
        parts.join(" \u{b7} ")
    }
}

thread_local! {
    static BACKEND_LABELS: std::cell::RefCell<std::collections::HashMap<String, String>> =
        Default::default();
}

/// Name backends as `agent_label` should, from the configured list. Set by
/// the factory view as it draws.
pub fn set_backend_labels<'a>(backends: impl Iterator<Item = (&'a str, &'a str)>) {
    BACKEND_LABELS.with_borrow_mut(|l| {
        l.clear();
        l.extend(backends.map(|(id, name)| (id.to_string(), name.to_string())));
    });
}

/// Capitalise a role id for display ("implement" → "Implement").
pub fn role_label(role: &str) -> String {
    let mut c = role.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

// ---------------------------------------------------------------- health

/// The one-line health reading.
pub fn health_sentence(h: Option<&FactoryHealth>) -> String {
    let Some(h) = h else {
        return crate::i18n::t("factoryPortfolio", "health.unknown").into();
    };
    let d = &h.detail;
    match h.kind {
        HealthKind::WaitingOnYou => {
            let n = d.count.unwrap_or(0);
            crate::i18n::tf(
                "factoryPortfolio",
                "health.waiting_on_you",
                &[("count", &n)],
            )
        }
        HealthKind::Budget => match (d.spent_usd, d.budget_usd) {
            (Some(s), Some(b)) => {
                let base = crate::i18n::tf(
                    "factoryPortfolio",
                    "health.budget",
                    &[("spent", &(usd(s))), ("budget", &(budget(b)))],
                );
                if d.held {
                    crate::i18n::tf(
                        "factoryPortfolio",
                        "health.budget_held",
                        &[("spent", &usd(s)), ("budget", &budget(b))],
                    )
                } else {
                    base
                }
            }
            _ if d.held => crate::i18n::t("factoryPortfolio", "health.budget_plain_held").into(),
            _ => crate::i18n::t("factoryPortfolio", "health.budget_plain").into(),
        },
        HealthKind::Stalled => {
            let Some(secs) = d.longest_seconds else {
                return crate::i18n::t("factoryPortfolio", "health.stalled_plain").into();
            };
            let dur = duration(secs, true);
            if d.lead {
                return crate::i18n::tf(
                    "factoryPortfolio",
                    "health.stalled_lead",
                    &[("duration", &(dur))],
                );
            }
            match d.cause {
                Some(StallCause::NoRun) => crate::i18n::tf(
                    "factoryPortfolio",
                    "health.stalled_cause.no_run",
                    &[("duration", &(dur))],
                ),
                Some(StallCause::RunSilent) => crate::i18n::tf(
                    "factoryPortfolio",
                    "health.stalled_cause.run_silent",
                    &[("duration", &(dur))],
                ),
                Some(StallCause::WaitingOnLease) => crate::i18n::tf(
                    "factoryPortfolio",
                    "health.stalled_cause.waiting_on_lease",
                    &[("duration", &(dur))],
                ),
                Some(StallCause::WaitingOnOwner) => crate::i18n::tf(
                    "factoryPortfolio",
                    "health.stalled_cause.waiting_on_owner",
                    &[("duration", &(dur))],
                ),
                None => crate::i18n::t("factory", "card.stalled").into(),
            }
        }
        HealthKind::Capacity => match d.queued {
            Some(n) if n > 0 => crate::i18n::tf(
                "factoryPortfolio",
                "health.capacity_queued",
                &[("count", &n)],
            ),
            _ => crate::i18n::t("factoryPortfolio", "health.capacity").into(),
        },
        HealthKind::Paused => match d.seconds {
            Some(s) => crate::i18n::tf(
                "factoryPortfolio",
                "health.paused_for",
                &[("duration", &(duration(s, true)))],
            ),
            None => crate::i18n::t("factory", "status.paused").into(),
        },
        HealthKind::NeverStarted => {
            crate::i18n::t("factoryPortfolio", "health.never_started").into()
        }
        HealthKind::Done => crate::i18n::t("factoryPortfolio", "health.done").into(),
        HealthKind::OnTrack => match d.eta_seconds {
            Some(s) => crate::i18n::tf(
                "factoryPortfolio",
                "health.on_track_eta",
                &[("duration", &(duration(s, true)))],
            ),
            None => crate::i18n::t("factoryPortfolio", "health.on_track").into(),
        },
    }
}

/// Whether the health reads as a warning (portfolio "Health" column).
pub fn health_warns(h: Option<&FactoryHealth>) -> bool {
    h.is_some_and(|h| {
        matches!(
            h.kind,
            HealthKind::WaitingOnYou | HealthKind::Stalled | HealthKind::Budget
        )
    })
}

/// Portfolio sort severity (lower = more urgent).
pub fn health_rank(h: Option<&FactoryHealth>) -> u8 {
    match h.map(|h| h.kind) {
        Some(HealthKind::WaitingOnYou) => 0,
        Some(HealthKind::Stalled) => 1,
        Some(HealthKind::Budget) => 2,
        Some(HealthKind::Capacity) => 3,
        Some(HealthKind::OnTrack) => 4,
        Some(HealthKind::Paused) => 5,
        Some(HealthKind::NeverStarted) => 6,
        Some(HealthKind::Done) => 7,
        None => 8,
    }
}

/// The Overview pulse: glyph, title and sub-line.
pub fn pulse(o: &FactoryOverview, ended: bool) -> (AgentState, String, String) {
    if ended {
        return (
            AgentState::Done,
            crate::i18n::t("factoryOverview", "health.ended_title").into(),
            crate::i18n::t("factoryOverview", "health.ended_sub").into(),
        );
    }
    let line = health_sentence(Some(&o.health));
    let held = |n: usize| {
        let mut parts = Vec::new();
        if n > 0 {
            parts.push(crate::i18n::tf(
                "factoryOverview",
                "health.waiting_blocks",
                &[("count", &n)],
            ));
        }
        if let Some(eta) = o.pace.eta_seconds {
            parts.push(crate::i18n::tf(
                "factoryOverview",
                "health.eta_clause",
                &[("eta", &(duration(eta, false)))],
            ));
        }
        parts.join(" ")
    };
    let join = |extra: String| {
        if extra.is_empty() {
            line.clone()
        } else {
            let args = [
                ("line", &line as &dyn std::fmt::Display),
                ("extras", &extra),
            ];
            crate::i18n::tf("factoryOverview", "health.with_extras", &args)
        }
    };
    match o.health.kind {
        HealthKind::Done => (
            AgentState::Done,
            crate::i18n::t("factoryOverview", "health.done_title").into(),
            line,
        ),
        HealthKind::NeverStarted => (
            AgentState::Sleeping,
            crate::i18n::t("factoryOverview", "health.never_started_title").into(),
            line,
        ),
        HealthKind::WaitingOnYou => {
            let n = o.health.detail.blocks_tasks.unwrap_or(0);
            let title = if o.workers_busy > 0 {
                crate::i18n::t("factoryOverview", "health.waiting_title_moving")
            } else {
                crate::i18n::t("factoryOverview", "health.waiting_title_idle")
            };
            (AgentState::NeedsYou, title.into(), join(held(n)))
        }
        HealthKind::Budget => (
            AgentState::Stopped,
            crate::i18n::t("factoryOverview", "health.budget_title").into(),
            line,
        ),
        HealthKind::Stalled => (
            AgentState::Stopped,
            crate::i18n::t("factoryOverview", "health.stalled_title").into(),
            line,
        ),
        HealthKind::Capacity => {
            let eta = o
                .pace
                .eta_seconds
                .map(|e| {
                    crate::i18n::tf(
                        "factoryOverview",
                        "health.eta_clause",
                        &[("eta", &(duration(e, true)))],
                    )
                })
                .unwrap_or_default();
            (
                AgentState::Running,
                crate::i18n::t("factoryOverview", "health.capacity_title").into(),
                join(eta),
            )
        }
        HealthKind::Paused => (
            AgentState::Sleeping,
            crate::i18n::t("factoryOverview", "health.paused_title").into(),
            line,
        ),
        HealthKind::OnTrack => (
            if o.workers_busy > 0 {
                AgentState::Running
            } else {
                AgentState::Idle
            },
            crate::i18n::t("factoryOverview", "health.on_track_title").into(),
            line,
        ),
    }
}

// ----------------------------------------------------------------- stall

/// `stall.*`: the Overview / drawer stall sentence.
pub fn stall_sentence(s: &StallInfo, holder_title: Option<&str>) -> String {
    let since = duration(s.seconds, true);
    let d = &s.detail;
    match s.cause {
        StallCause::RunSilent => {
            let silent = duration(d.silent_seconds.unwrap_or(s.seconds), true);
            match d.deadline_in_seconds {
                Some(left) if left >= 0 => crate::i18n::tf(
                    "factoryOverview",
                    "stall.silent_timeout",
                    &[("silent", &(silent)), ("timeout", &(duration(left, true)))],
                ),
                Some(over) => crate::i18n::tf(
                    "factoryOverview",
                    "stall.silent_overdue",
                    &[("silent", &(silent)), ("over", &(duration(-over, true)))],
                ),
                None => {
                    crate::i18n::tf("factoryOverview", "stall.silent", &[("silent", &(silent))])
                }
            }
        }
        StallCause::NoRun => {
            if d.workspace_gone {
                return crate::i18n::tf(
                    "factoryOverview",
                    "stall.no_run_workspace_gone",
                    &[("since", &(since))],
                );
            }
            match d.last_run_end {
                Some(LastRunEnd::Completed) => crate::i18n::tf(
                    "factoryOverview",
                    "stall.no_run_completed",
                    &[("since", &(since))],
                ),
                Some(LastRunEnd::Failed) => crate::i18n::tf(
                    "factoryOverview",
                    "stall.no_run_failed",
                    &[("since", &(since))],
                ),
                Some(LastRunEnd::MissingReport) => crate::i18n::tf(
                    "factoryOverview",
                    "stall.no_run_missing_report",
                    &[("since", &(since))],
                ),
                Some(LastRunEnd::TimedOut) => crate::i18n::tf(
                    "factoryOverview",
                    "stall.no_run_timed_out",
                    &[("since", &(since))],
                ),
                Some(LastRunEnd::Stopped) => crate::i18n::tf(
                    "factoryOverview",
                    "stall.no_run_stopped",
                    &[("since", &(since))],
                ),
                None => crate::i18n::tf("factoryOverview", "stall.no_run", &[("since", &(since))]),
            }
        }
        StallCause::WaitingOnLease => match (d.lease_resource.as_deref(), holder_title) {
            (Some(r), Some(h)) => crate::i18n::tf(
                "factoryOverview",
                "stall.lease_file_held",
                &[("resource", &(r)), ("holder", &(h)), ("since", &(since))],
            ),
            (Some(r), None) => crate::i18n::tf(
                "factoryOverview",
                "stall.lease_file",
                &[("resource", &(r)), ("since", &(since))],
            ),
            (None, Some(h)) => crate::i18n::tf(
                "factoryOverview",
                "stall.lease_held",
                &[("holder", &(h)), ("since", &(since))],
            ),
            (None, None) => {
                crate::i18n::tf("factoryOverview", "stall.lease", &[("since", &(since))])
            }
        },
        StallCause::WaitingOnOwner => {
            if d.approval {
                crate::i18n::tf(
                    "factoryOverview",
                    "stall.owner_approval",
                    &[("since", &(since))],
                )
            } else {
                crate::i18n::tf(
                    "factoryOverview",
                    "stall.owner_action",
                    &[("since", &(since))],
                )
            }
        }
    }
}

/// The task card's short exception line (`CardExceptions`). Approval
/// waits draw none: the approval links are that line.
pub fn card_exception(s: &StallInfo, holder_title: Option<&str>) -> Option<String> {
    let d = &s.detail;
    Some(match s.cause {
        StallCause::NoRun => {
            if d.workspace_gone {
                crate::i18n::t("factory", "card.stall.no_run.gone").into()
            } else {
                match d.last_run_end {
                    Some(LastRunEnd::Failed) => {
                        crate::i18n::t("factory", "card.stall.no_run.failed").into()
                    }
                    Some(LastRunEnd::MissingReport) => {
                        crate::i18n::t("factory", "card.stall.no_run.missing_report").into()
                    }
                    Some(LastRunEnd::TimedOut) => {
                        crate::i18n::t("factory", "card.stall.no_run.timed_out").into()
                    }
                    Some(LastRunEnd::Stopped) => {
                        crate::i18n::t("factory", "card.stall.no_run.stopped").into()
                    }
                    Some(LastRunEnd::Completed) => {
                        crate::i18n::t("factory", "card.stall.no_run.completed").into()
                    }
                    None => crate::i18n::t("factory", "card.stall.no_run.unknown").into(),
                }
            }
        }
        StallCause::RunSilent => crate::i18n::tf(
            "factory",
            "card.stall.run_silent",
            &[(
                "duration",
                &(duration(d.silent_seconds.unwrap_or(s.seconds), true)),
            )],
        ),
        StallCause::WaitingOnLease => match (d.lease_resource.as_deref(), holder_title) {
            (Some(r), Some(h)) => crate::i18n::tf(
                "factory",
                "card.line.waits_lease_held",
                &[("path", &(r)), ("task", &(h))],
            ),
            (Some(r), None) => {
                crate::i18n::tf("factory", "card.line.waits_lease", &[("path", &(r))])
            }
            _ => crate::i18n::t("factory", "card.stall.lease_unknown").into(),
        },
        StallCause::WaitingOnOwner if d.approval => return None,
        StallCause::WaitingOnOwner => {
            crate::i18n::t("factory", "card.stall.waiting_on_owner").into()
        }
    })
}

/// Suggestion-only stall actions, as muted text.
pub fn stall_suggestion(a: claudette::model::StallAction) -> Option<&'static str> {
    use claudette::model::StallAction as A;
    Some(match a {
        A::Reassign => crate::i18n::t("factoryOverview", "stall.suggest_reassign"),
        A::Restart => crate::i18n::t("factoryOverview", "stall.suggest_restart"),
        A::WaitForLease => crate::i18n::t("factoryOverview", "stall.suggest_wait_for_lease"),
        A::AnswerOwnerAction => {
            crate::i18n::t("factoryOverview", "stall.suggest_answer_owner_action")
        }
        A::Approve => crate::i18n::t("factoryOverview", "stall.suggest_approve"),
        A::Resume => "Suggested: resume the last run",
        A::Nudge => "Suggested: nudge the worker",
        A::Stop => "Suggested: stop the run",
        A::OpenSession => return None,
    })
}

// --------------------------------------------------------------- waits on

/// Up next reasons.
pub fn waits_on_text(w: &WaitsOn, capacity_left: i64) -> String {
    match w {
        WaitsOn::Ready { .. } if capacity_left <= 0 => {
            crate::i18n::t("factoryOverview", "next.ready_slot").into()
        }
        WaitsOn::Ready { .. } => crate::i18n::t("factoryOverview", "next.ready_next").into(),
        WaitsOn::Slot => crate::i18n::t("factoryOverview", "next.ready_slot").into(),
        WaitsOn::Dependency { tasks } => crate::i18n::tf(
            "factory",
            "card.line.waits_dependency",
            &[(
                "tasks",
                &(tasks
                    .iter()
                    .map(|t| t.title.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")),
            )],
        ),
        WaitsOn::Lease {
            resource,
            holder_task_title,
            ..
        } => match holder_task_title {
            Some(h) => crate::i18n::tf(
                "factory",
                "card.line.waits_lease_held",
                &[("path", &(resource)), ("task", &(h))],
            ),
            None => crate::i18n::tf("factory", "card.line.waits_lease", &[("path", &(resource))]),
        },
        WaitsOn::Owner { .. } => crate::i18n::t("factoryOverview", "next.owner").into(),
        WaitsOn::Blocked { reason } => {
            crate::i18n::tf("factoryOverview", "next.blocked", &[("reason", &(reason))])
        }
    }
}

/// The backlog card line from `waits_on` (`cardLine`).
pub fn backlog_line(w: &WaitsOn) -> String {
    match w {
        WaitsOn::Ready { position } if *position <= 1 => {
            crate::i18n::t("factory", "card.line.ready_next").into()
        }
        WaitsOn::Ready { position } => crate::i18n::tf(
            "factory",
            "card.line.ready_position",
            &[("position", &(position))],
        ),
        WaitsOn::Slot => crate::i18n::t("factory", "card.line.waits_slot").into(),
        WaitsOn::Dependency { tasks } => crate::i18n::tf(
            "factory",
            "card.line.waits_dependency",
            &[(
                "tasks",
                &(tasks
                    .iter()
                    .map(|t| t.title.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")),
            )],
        ),
        WaitsOn::Lease {
            resource,
            holder_task_title,
            ..
        } => match holder_task_title {
            Some(h) => crate::i18n::tf(
                "factory",
                "card.line.waits_lease_held",
                &[("path", &(resource)), ("task", &(h))],
            ),
            None => crate::i18n::tf("factory", "card.line.waits_lease", &[("path", &(resource))]),
        },
        WaitsOn::Owner { .. } => crate::i18n::t("factory", "card.line.waits_owner").into(),
        WaitsOn::Blocked { reason } if reason.is_empty() => {
            crate::i18n::t("factory", "card.blocked").into()
        }
        WaitsOn::Blocked { reason } => {
            crate::i18n::tf("factory", "card.line.blocked", &[("reason", &(reason))])
        }
    }
}

/// `next.*`: the drawer's final story row.
pub fn next_step_text(kind: NextStepKind, merge: bool, integration: bool) -> &'static str {
    match kind {
        NextStepKind::Unblock => crate::i18n::t("factoryDetail", "next.unblock"),
        NextStepKind::Dependencies => crate::i18n::t("factoryDetail", "next.dependencies"),
        NextStepKind::Implement => crate::i18n::t("factoryDetail", "next.implement"),
        NextStepKind::Wait => crate::i18n::t("factoryDetail", "next.wait"),
        NextStepKind::Review => crate::i18n::t("factoryDetail", "next.review"),
        NextStepKind::Fix => crate::i18n::t("factoryDetail", "next.fix"),
        NextStepKind::Approve if integration => {
            crate::i18n::t("factoryDetail", "next.approve_integration")
        }
        NextStepKind::Approve if merge => crate::i18n::t("factoryDetail", "next.approve_merge"),
        NextStepKind::Approve => crate::i18n::t("factoryDetail", "next.approve"),
        NextStepKind::Nothing => crate::i18n::t("factoryDetail", "right_now.wait_nothing"),
    }
}

// ---------------------------------------------------------------- board

/// One board column.
#[derive(Debug, Clone, PartialEq)]
pub struct Column {
    pub stage: TaskStage,
    pub title: &'static str,
    pub tasks: Vec<TaskSummary>,
    pub total: usize,
    /// Active runs on this column's tasks (shown for the middle columns).
    pub workers: usize,
}

/// `TASK_STAGES`, in board order.
pub const BOARD_STAGES: [TaskStage; 5] = [
    TaskStage::Backlog,
    TaskStage::InFlight,
    TaskStage::InReview,
    TaskStage::AwaitingApproval,
    TaskStage::Done,
];

/// Group the status snapshot into the five board columns, in board order,
/// whatever order the snapshot lists its stages in.
pub fn board_columns(s: &FactoryStatusSnapshot) -> Vec<Column> {
    BOARD_STAGES
        .iter()
        .map(|&stage| {
            let col = s.stages.iter().find(|c| c.stage == stage);
            let tasks = col.map(|c| c.tasks.clone()).unwrap_or_default();
            let workers = if matches!(
                stage,
                TaskStage::InFlight | TaskStage::InReview | TaskStage::AwaitingApproval
            ) {
                s.active_runs
                    .iter()
                    .filter(|r| is_active_run(r.status))
                    .filter(|r| {
                        r.task_id
                            .as_deref()
                            .is_some_and(|id| tasks.iter().any(|t| t.id == id))
                    })
                    .count()
            } else {
                0
            };
            Column {
                stage,
                title: column_title(stage),
                total: col.map(|c| c.total).unwrap_or(tasks.len()),
                tasks,
                workers,
            }
        })
        .collect()
}

/// `cardGlyph`.
pub fn card_glyph(
    t: &TaskSummary,
    stage: TaskStage,
    runs: &[&RunSummary],
    paused: bool,
) -> AgentState {
    let stalled_no_run = t
        .stall
        .as_ref()
        .is_some_and(|s| s.cause == StallCause::NoRun)
        || (t.stalled && t.stall.is_none());
    let state = if stage != TaskStage::Done && runs.is_empty() && stalled_no_run {
        AgentState::Stopped
    } else if runs.iter().any(|r| r.status == RunStatus::NeedsAttention)
        || (stage == TaskStage::AwaitingApproval && t.pending_approval_action_id.is_some())
    {
        AgentState::NeedsYou
    } else if t.blocked {
        AgentState::Stopped
    } else if stage == TaskStage::Done {
        AgentState::Done
    } else if runs
        .iter()
        .any(|r| matches!(r.status, RunStatus::Running | RunStatus::Queued))
    {
        AgentState::Running
    } else {
        AgentState::Idle
    };
    if paused && state == AgentState::Running {
        AgentState::Sleeping
    } else {
        state
    }
}

/// The card's run line (`cardLine`), for stages past the backlog.
pub fn card_line(
    t: &TaskSummary,
    stage: TaskStage,
    runs: &[&RunSummary],
    merge_after_approval: bool,
) -> Option<String> {
    if stage == TaskStage::Done {
        return None;
    }
    if t.blocked {
        return Some(match t.blocked_reason.as_deref() {
            Some(r) if !r.is_empty() => {
                crate::i18n::tf("factory", "card.line.blocked", &[("reason", &(r))])
            }
            _ => crate::i18n::t("factory", "card.blocked").into(),
        });
    }
    let run_line = |r: &RunSummary| {
        let agent = agent_label(r.backend_id.as_deref(), r.model.as_deref());
        let role = role_label(&r.role);
        let elapsed = crate::format::format_elapsed_compact(r.age_seconds.max(0) as u64);
        let key = if r.status == RunStatus::Queued {
            "card.line.run_queued"
        } else {
            "card.line.run"
        };
        let args: [(&str, &dyn std::fmt::Display); 3] =
            [("role", &role), ("agent", &agent), ("elapsed", &elapsed)];
        crate::i18n::tf("factory", key, &args)
    };
    match stage {
        TaskStage::AwaitingApproval => {
            if t.changes_requested.is_some() {
                let fixing = runs
                    .iter()
                    .find(|r| r.role_kind != claudette::model::RoleKind::Review);
                return Some(match fixing {
                    Some(r) => crate::i18n::tf(
                        "factory",
                        "card.line.fixing",
                        &[(
                            "agent",
                            &(agent_label(r.backend_id.as_deref(), r.model.as_deref())),
                        )],
                    ),
                    None => crate::i18n::t("factory", "approval.you_asked_for_changes").into(),
                });
            }
            if t.pending_approval_action_id.is_some() {
                return Some(
                    if t.latest_review_verdict == Some(claudette::model::ReviewVerdict::Approve) {
                        if merge_after_approval {
                            crate::i18n::t("factory", "card.line.approved_merge").into()
                        } else {
                            crate::i18n::t("factory", "card.line.approved").into()
                        }
                    } else {
                        crate::i18n::t("factory", "approval.awaiting").into()
                    },
                );
            }
            runs.first().map(|r| run_line(r))
        }
        TaskStage::InReview => {
            let reviews: Vec<_> = runs
                .iter()
                .filter(|r| r.role_kind == claudette::model::RoleKind::Review)
                .collect();
            if !reviews.is_empty() && reviews.iter().all(|r| r.status == RunStatus::Queued) {
                return Some(crate::i18n::t("factory", "card.line.review_queued").into());
            }
            if reviews.is_empty() {
                return runs.first().map(|r| run_line(r));
            }
            let mut parts = vec![match t.review_round {
                Some(n) => crate::i18n::tf("factory", "card.line.review_round", &[("round", &(n))]),
                None => crate::i18n::t("factory", "role_kind.review").to_string(),
            }];
            parts.push(plural(reviews.len(), "reviewer", "reviewers"));
            if let Some(age) = reviews.iter().map(|r| r.age_seconds).max() {
                parts.push(crate::format::format_elapsed_compact(age.max(0) as u64));
            }
            Some(parts.join(" · "))
        }
        _ => runs.first().map(|r| run_line(r)),
    }
}

// ----------------------------------------------------------------- lead

/// `leadLine`: the header's lead state, first match wins.
pub fn lead_line(s: &FactoryStatusSnapshot, o: &FactoryOverview) -> (&'static str, AgentState) {
    if s.never_started {
        return (
            crate::i18n::t("factoryOverview", "header.lead_not_started"),
            AgentState::Idle,
        );
    }
    match s.status {
        FactoryStatus::Paused => return ("paused", AgentState::Sleeping),
        FactoryStatus::Completed | FactoryStatus::Archived => return ("ended", AgentState::Done),
        FactoryStatus::Active => {}
    }
    if s.lead_wakes_held {
        return (
            crate::i18n::t("factoryOverview", "header.lead_held"),
            AgentState::Sleeping,
        );
    }
    if s.budget_wakes_held {
        return (
            crate::i18n::t("factoryOverview", "header.lead_budget_held"),
            AgentState::Sleeping,
        );
    }
    if s.lead_stall.is_some() {
        return ("silent", AgentState::Stopped);
    }
    match o.lead.state {
        LeadState::Working => ("working", AgentState::Running),
        LeadState::WaitingForRun => {
            let queued = o
                .up_next
                .iter()
                .any(|n| matches!(n.waits_on, WaitsOn::Slot));
            if o.workers_busy == 0 && o.lanes_busy == 0 && !queued {
                ("idle", AgentState::Idle)
            } else {
                (
                    crate::i18n::t("factoryOverview", "header.lead_waiting_for_run"),
                    AgentState::Sleeping,
                )
            }
        }
        LeadState::Held => (
            crate::i18n::t("factoryOverview", "header.lead_held"),
            AgentState::Sleeping,
        ),
        LeadState::BudgetHeld => (
            crate::i18n::t("factoryOverview", "header.lead_budget_held"),
            AgentState::Sleeping,
        ),
        LeadState::Stopped => (
            crate::i18n::t("factoryOverview", "header.lead_stopped"),
            AgentState::Stopped,
        ),
        LeadState::Silent => ("silent", AgentState::Stopped),
    }
}

/// The header's "New work is …" note.
pub fn blocked_note(s: &FactoryStatusSnapshot) -> Option<String> {
    match s.spend.blocked_by? {
        SpawnBlock::NotActive => Some(crate::i18n::tf(
            "factory",
            "blocked.not_active",
            &[("status", &(status_label(s.status)))],
        )),
        SpawnBlock::AtCapacity => Some(crate::i18n::t("factory", "blocked.at_capacity").into()),
        SpawnBlock::OverBudget if s.budget_wakes_held => None,
        SpawnBlock::OverBudget => Some(crate::i18n::t("factory", "blocked.over_budget").into()),
    }
}

/// The header's spend stat: "{spent} of {budget}", "{x} est.", or "—".
pub fn spend_stat(spent: f64, budget_usd: Option<f64>, estimated: bool) -> String {
    let amount = if spent > 0.0 {
        if estimated {
            let amount = usd(spent);
            crate::i18n::tf("factory", "header.spend_estimated", &[("amount", &amount)])
        } else {
            usd(spent)
        }
    } else {
        "—".to_string()
    };
    match budget_usd {
        Some(b) => {
            let budget = usd(b);
            let args = [
                ("spent", &amount as &dyn std::fmt::Display),
                ("budget", &budget),
            ];
            crate::i18n::tf("factoryOverview", "header.spend_of", &args)
        }
        None => amount,
    }
}

// --------------------------------------------------------------- recipe

/// `recipeIssueText`.
pub fn recipe_issue_text(i: &RecipeIssue) -> String {
    use RecipeIssue as I;
    match i {
        I::DuplicateRoleId { role } => crate::i18n::tf(
            "factory",
            "create.issue_duplicate_role_id",
            &[("role", &(role))],
        ),
        I::NoLeadRole => crate::i18n::t("factory", "create.issue_no_lead_role").into(),
        I::NoAgents { role } => {
            crate::i18n::tf("factory", "create.issue_no_agents", &[("role", &(role))])
        }
        I::MultipleAgentsOnNonReviewRole { role, count } => crate::i18n::tf(
            "factory",
            "create.issue_multiple_agents_on_non_review_role",
            &[("role", &(role)), ("count", &(count))],
        ),
        I::MissingMerge { role } => crate::i18n::tf(
            "factory",
            "create.issue_missing_merge",
            &[("role", &(role))],
        ),
        I::UnknownPermission { role, permission } => crate::i18n::tf(
            "factory",
            "create.issue_unknown_permission",
            &[("role", &(role)), ("permission", &(permission))],
        ),
        I::LeadPermissionNotFull { role, .. } => crate::i18n::tf(
            "factory",
            "create.issue_lead_permission_not_full",
            &[("role", &(role))],
        ),
        I::UnknownBuiltin { role, name } => crate::i18n::tf(
            "factory",
            "create.issue_unknown_builtin",
            &[("role", &(role)), ("name", &(name))],
        ),
        I::ZeroTimeout { role } => {
            crate::i18n::tf("factory", "create.issue_zero_timeout", &[("role", &(role))])
        }
        I::ReviewLoopOnNonReviewRole { role } => crate::i18n::tf(
            "factoryLoop",
            "issue.review_loop_on_non_review_role",
            &[("role", &(role))],
        ),
        I::AutoRoundsOutOfRange { role, value } => crate::i18n::tf(
            "factoryLoop",
            "issue.auto_rounds_out_of_range",
            &[
                ("role", &role),
                ("value", &value),
                (
                    "max",
                    &claudette::model::factory_review_loop::MAX_AUTO_ROUNDS,
                ),
            ],
        ),
        I::EmptyBlocking { role } => {
            crate::i18n::tf("factoryLoop", "issue.empty_blocking", &[("role", &role)])
        }
        I::FixWithoutLoop { role } => {
            format!(
                "{role}: {}",
                crate::i18n::t("factoryLoop", "issue.fix_without_loop")
            )
        }
        other => super::loop_issues::text(other).unwrap_or_else(|| {
            crate::i18n::tf("factory", "create.issue_unknown", &[("issue", &(other))])
        }),
    }
}

#[cfg(test)]
mod tests;
