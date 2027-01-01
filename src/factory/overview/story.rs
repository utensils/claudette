//! The task drawer's story: one task's decisions, stage moves, runs,
//! review rounds, owner actions and change requests in one time-ordered
//! list, with what is running now, what happens next and the cost of each
//! run. Read-only over the same facts as the overview plus the task's own
//! events.

use super::*;
use crate::factory::decided_by::is_the_owners;

/// How many of a task's events one page reads.
const EVENTS_PAGE: u32 = 500;

/// Every event of `task_id`, oldest first.
fn task_events(db: &Database, factory_id: &str, task_id: &str) -> Result<Vec<FactoryEvent>> {
    let mut out = Vec::new();
    let mut after = 0;
    loop {
        let page =
            db.list_factory_task_events_page(factory_id, task_id, Some(after), EVENTS_PAGE)?;
        let n = page.len();
        if let Some(last) = page.last() {
            after = last.id;
        }
        out.extend(page);
        if n < EVENTS_PAGE as usize {
            return Ok(out);
        }
    }
}

/// A decision's text and the reason the lead appended (`\n\nReason: …`).
pub(crate) fn split_reason(body: &str) -> (&str, Option<&str>) {
    match body.rsplit_once("\n\nReason: ") {
        Some((text, reason)) => {
            let trimmed = reason.trim();
            (text, (!trimmed.is_empty()).then_some(trimmed))
        }
        None => (body, None),
    }
}

/// The story of `task_id`, stalls judged by `inputs`.
pub fn task_story_with(
    db: &Database,
    task_id: &str,
    now: DateTime<Utc>,
    inputs: &StallInputs,
) -> Result<TaskStory> {
    let task = super::super::state::get_task(db, task_id)?;
    let f = load(db, &task.factory_id, now, inputs)?;
    let events = task_events(db, &task.factory_id, task_id)?;
    let mut story = story(&f, &task, &events, now);
    // The review loop engine's rounds since the task's last restart (T24).
    story.loop_rounds =
        super::super::review_rounds::task_review_rounds(db, &task.factory_id, task_id)?
            .into_iter()
            .map(|d| d.record)
            .collect();
    Ok(story)
}

/// [`task_story_with`] with the settings' silence threshold and no
/// live-session facts.
pub fn task_story(db: &Database, task_id: &str, now: DateTime<Utc>) -> Result<TaskStory> {
    task_story_with(db, task_id, now, &StallInputs::from_settings(db)?)
}

/// Build the story of `task` from the factory's facts and the task's own
/// events (oldest first).
pub(crate) fn story(
    f: &Facts,
    task: &FactoryTask,
    events: &[FactoryEvent],
    now: DateTime<Utc>,
) -> TaskStory {
    let runs: Vec<&FactoryRun> = f
        .runs
        .iter()
        .filter(|r| r.task_id.as_deref() == Some(task.id.as_str()))
        .collect();
    let all_units = review_units(&f.runs, &f.groups);
    let units: Vec<&ReviewUnit<'_>> = all_units
        .iter()
        .filter(|u| u.task_id == Some(task.id.as_str()))
        .collect();
    let cost = |r: &FactoryRun| f.run_cost.get(&r.id).copied().unwrap_or(0.0);

    // ----- entries -----
    let mut entries: Vec<(Option<DateTime<Utc>>, StoryEntry)> = Vec::new();
    let done: HashMap<i64, &FactoryEvent> = f
        .events
        .iter()
        .filter(|e| e.kind == FactoryEventKind::OwnerActionDone)
        .filter_map(|e| {
            let id = e.data.as_ref()?.get("action_id")?.as_i64()?;
            Some((id, e))
        })
        .collect();
    let mut stage: Option<TaskStage> = None;
    for e in events {
        let at = || e.created_at.clone();
        let entry = match e.kind {
            FactoryEventKind::Decision => {
                let (text, reason) = split_reason(&e.body);
                Some(StoryEntry::Decision {
                    event_id: e.id,
                    seq: e.seq,
                    summary: one_line(text, SUMMARY_CHARS),
                    reason: reason.map(|r| one_line(r, SUMMARY_CHARS)),
                    at: at(),
                })
            }
            FactoryEventKind::StageChanged => {
                let to = data_str(e, "to").and_then(|s| s.parse::<TaskStage>().ok());
                let from = data_str(e, "from").and_then(|s| s.parse::<TaskStage>().ok());
                stage = to.or(stage);
                Some(StoryEntry::StageChanged {
                    event_id: e.id,
                    from,
                    to,
                    at: at(),
                })
            }
            FactoryEventKind::OwnerAction => Some(StoryEntry::OwnerAction {
                event_id: e.id,
                summary: one_line(&e.body, SUMMARY_CHARS),
                approval: stage == Some(TaskStage::AwaitingApproval),
                done_at: done.get(&e.id).map(|d| d.created_at.clone()),
                done_by_someone_else: done.get(&e.id).is_some_and(|d| !is_the_owners(d)),
                at: at(),
            }),
            FactoryEventKind::Note if data_str(e, "event") == Some(OWNER_CHANGES_REQUESTED) => {
                Some(StoryEntry::ChangeRequest {
                    event_id: e.id,
                    note: one_line(data_str(e, "note").unwrap_or(&e.body), SUMMARY_CHARS),
                    by_someone_else: !is_the_owners(e),
                    at: at(),
                })
            }
            _ => None,
        };
        if let Some(entry) = entry {
            entries.push((parse_time(&e.created_at), entry));
        }
    }
    let mut fix_round = 0;
    for run in runs
        .iter()
        .filter(|r| matches!(r.role_kind, RoleKind::Implement | RoleKind::Fix))
    {
        let fix = (run.role_kind == RoleKind::Fix).then(|| {
            fix_round += 1;
            fix_round
        });
        let report = worker_report(run);
        let checks = report.as_ref().map(|r| r.checks.as_slice()).unwrap_or(&[]);
        let at = run
            .started_at
            .clone()
            .unwrap_or_else(|| run.created_at.clone());
        entries.push((
            parse_time(&at),
            StoryEntry::Run {
                run_id: run.id.clone(),
                role: run.role.clone(),
                role_kind: run.role_kind,
                fix_round: fix,
                backend_id: run.backend_id.clone(),
                model: run.model.clone(),
                status: run.status,
                checks_passed: checks.iter().filter(|c| c.passed).count(),
                checks_total: checks.len(),
                unverified: report.as_ref().map_or(0, |r| r.unverified.len()),
                finished_at: run.finished_at.clone(),
                at,
            },
        ));
    }
    for (i, unit) in units.iter().enumerate() {
        let start = unit.start();
        let finished_at = (!unit.runs.iter().any(|r| is_unsettled(r)))
            .then(|| {
                unit.runs
                    .iter()
                    .filter_map(|r| r.finished_at.as_deref())
                    .max_by_key(|s| parse_time(s))
                    .map(str::to_string)
            })
            .flatten();
        entries.push((
            start,
            StoryEntry::ReviewRound {
                round: i as u32 + 1,
                run_ids: unit.runs.iter().map(|r| r.id.clone()).collect(),
                tally: tally(unit),
                findings: findings(unit),
                finished_at,
                at: start.map(|t| t.to_rfc3339()).unwrap_or_default(),
            },
        ));
    }
    // Stable: equal times keep events, then runs, then rounds.
    entries.sort_by_key(|(at, _)| *at);
    let truncated = entries.len() > STORY_ENTRY_LIMIT;
    if truncated {
        entries.drain(..entries.len() - STORY_ENTRY_LIMIT);
    }

    // ----- right now -----
    let runs_of = runs_by_task(&f.runs);
    let ctx = lane_ctx(
        f,
        &all_units,
        progress_of(&f.tasks, &runs_of, &all_units),
        now,
    );
    let occ = occupants(&f.runs, &all_units);
    let right_now: Vec<LaneRun> = occ
        .iter()
        .filter(|o| o.end.is_none())
        .filter(|o| {
            o.runs
                .iter()
                .any(|r| r.task_id.as_deref() == Some(task.id.as_str()))
        })
        .filter_map(|o| ctx.lane_run(o))
        .collect();

    // ----- cost by run -----
    let mut lines: Vec<(Option<DateTime<Utc>>, CostLine)> = Vec::new();
    let implement: Vec<&&FactoryRun> = runs
        .iter()
        .filter(|r| r.role_kind == RoleKind::Implement)
        .collect();
    if !implement.is_empty() {
        let n = implement.len();
        lines.push((
            implement.iter().filter_map(|r| run_start(r)).min(),
            CostLine {
                label: if n > 1 {
                    format!("Implement ×{n}")
                } else {
                    "Implement".into()
                },
                role_kind: RoleKind::Implement,
                round: None,
                runs: n,
                usd: implement.iter().map(|r| cost(r)).fold(0.0, |a, c| a + c),
            },
        ));
    }
    let mut fix_n = 0;
    for run in runs.iter().filter(|r| r.role_kind == RoleKind::Fix) {
        fix_n += 1;
        lines.push((
            run_start(run),
            CostLine {
                label: format!("Fix {fix_n}"),
                role_kind: RoleKind::Fix,
                round: Some(fix_n),
                runs: 1,
                usd: cost(run),
            },
        ));
    }
    for (i, unit) in units.iter().enumerate() {
        let reviewers = unit.members.len();
        let round = i as u32 + 1;
        lines.push((
            unit.start(),
            CostLine {
                label: if reviewers > 1 {
                    format!("Review {round} ×{reviewers}")
                } else {
                    format!("Review {round}")
                },
                role_kind: RoleKind::Review,
                round: Some(round),
                runs: reviewers,
                usd: unit.runs.iter().map(|r| cost(r)).fold(0.0, |a, c| a + c),
            },
        ));
    }
    lines.sort_by_key(|(at, _)| *at);
    // Folded from +0.0: an empty f64 `sum` is -0.0.
    let cost_usd = runs.iter().map(|r| cost(r)).fold(0.0, |a, c| a + c);

    // ----- next -----
    let card = cards(&f.snap).get(task.id.as_str()).copied();
    let active = runs.iter().any(|r| is_unsettled(r));
    let unmet = task.depends_on.iter().any(|d| {
        f.tasks
            .iter()
            .find(|t| &t.id == d)
            .is_none_or(|t| t.stage != TaskStage::Done)
    });
    let kind = match task.stage {
        TaskStage::Done => NextStepKind::Nothing,
        TaskStage::Backlog if task.blocked_reason.is_some() => NextStepKind::Unblock,
        TaskStage::Backlog if unmet => NextStepKind::Dependencies,
        TaskStage::Backlog => NextStepKind::Implement,
        _ if active => NextStepKind::Wait,
        TaskStage::InFlight => NextStepKind::Review,
        TaskStage::InReview => match card.and_then(|c| c.latest_review_verdict) {
            Some(ReviewVerdict::ChangesRequested) => NextStepKind::Fix,
            Some(ReviewVerdict::Approve) => NextStepKind::Approve,
            None => NextStepKind::Review,
        },
        TaskStage::AwaitingApproval if card.is_some_and(|c| c.changes_requested.is_some()) => {
            NextStepKind::Fix
        }
        TaskStage::AwaitingApproval => NextStepKind::Approve,
    };
    let next = NextStep {
        kind,
        // Moving any task to done needs the owner's approval (D32).
        owner_asked: task.stage != TaskStage::Done,
        merge_after_approval: f.factory.permissions.merge_after_approval,
        risky: task.risk == TaskRisk::Risky,
    };

    let acceptance = acceptance(task, &runs, &merge_members(&all_units));
    TaskStory {
        task_id: task.id.clone(),
        factory_id: task.factory_id.clone(),
        title: task.title.clone(),
        stage: task.stage,
        risk: task.risk,
        entries: entries.into_iter().map(|(_, e)| e).collect(),
        truncated,
        right_now,
        next,
        cost_by_run: lines.into_iter().map(|(_, l)| l).collect(),
        cost_usd,
        acceptance_items: task
            .acceptance
            .iter()
            .enumerate()
            .map(|(i, text)| AcceptanceItem {
                text: text.clone(),
                met: acceptance.indices.contains(&i),
            })
            .collect(),
        acceptance,
        loop_rounds: Vec::new(),
    }
}
