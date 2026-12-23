//! Checking a bot's report against its answer format.

use serde::Deserialize;
use serde_json::Value;

use super::super::format::{Report, outcome};
use crate::bots::AnswerFormat;
use crate::factory::runs::{self, MAX_REPORT_BYTES};
use crate::model::{ReviewVerdict, ReviewerReport, RoleKind, WorkerReport, WorkerReportStatus};

/// A step report that fits every one of `formats`. Bots with different formats
/// share only "answered"; each report still follows its own bot's format.
pub(super) fn step_report(formats: impl IntoIterator<Item = AnswerFormat>) -> Report {
    let mut formats = formats.into_iter();
    let first = formats.next().unwrap_or_default();
    if formats.any(|f| f != first) {
        return Report::Text;
    }
    match first {
        AnswerFormat::Findings => Report::Findings,
        AnswerFormat::Worker => Report::Worker,
        AnswerFormat::Plan => Report::Plan,
        AnswerFormat::Text => Report::Text,
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TextReport {
    text: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PlanReport {
    plan: String,
}

/// The outcome `report` has in a step of kind `step`, or what is wrong with it.
pub(super) fn check(
    format: AnswerFormat,
    step: Report,
    report: &Value,
) -> Result<&'static str, String> {
    let size = report.to_string().len();
    if size > MAX_REPORT_BYTES {
        return Err(format!(
            "it is {size} bytes, and the limit is {MAX_REPORT_BYTES}"
        ));
    }
    let shape = |e: serde_json::Error| e.to_string();
    let filled = |text: &str, field: &str| match text.trim().is_empty() {
        true => Err(format!("`{field}` is empty")),
        false => Ok(()),
    };
    let own = match format {
        AnswerFormat::Findings => {
            runs::validate_report(RoleKind::Review, report).map_err(|e| e.to_string())?;
            match ReviewerReport::deserialize(report).map_err(shape)? {
                r if r.verdict == ReviewVerdict::Approve && r.blocking.is_empty() => outcome::CLEAN,
                r if r.verdict == ReviewVerdict::ChangesRequested && !r.blocking.is_empty() => {
                    outcome::BLOCKING
                }
                _ => {
                    return Err("`verdict` is `approve` when `blocking` is empty, and \
                                `changes_requested` otherwise"
                        .into());
                }
            }
        }
        AnswerFormat::Worker => match WorkerReport::deserialize(report).map_err(shape)?.status {
            WorkerReportStatus::Completed => outcome::COMPLETED,
            WorkerReportStatus::NeedsDecision => outcome::NEEDS_DECISION,
            WorkerReportStatus::Blocked => outcome::BLOCKED,
        },
        AnswerFormat::Plan => {
            let r = PlanReport::deserialize(report).map_err(shape)?;
            filled(&r.plan, "plan")?;
            outcome::READY
        }
        AnswerFormat::Text => {
            let r = TextReport::deserialize(report).map_err(shape)?;
            filled(&r.text, "text")?;
            outcome::ANSWERED
        }
    };
    // In a step whose bots differ, every valid report counts the same.
    Ok(if step == Report::Text {
        outcome::ANSWERED
    } else {
        own
    })
}
