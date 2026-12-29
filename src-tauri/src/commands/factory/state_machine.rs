//! Deterministic factory state-machine executor: runs the transitions planned
//! by `claudette::factory::state_machine` without waking the lead LLM.
//!
//! Invoked right after `review::resolve_groups_with` in `wake::enqueue_with`
//! and on every `supervisor::tick`. Serialized per factory with an async lock
//! so concurrent run settles never race.

use claudette::factory::review_evidence::{self, ReviewGap};
use claudette::factory::state as fstate;
use claudette::factory::state_machine::{self as sm, ConvergenceOutcome, NextAction};
use claudette::factory::{FactoryError, approval, journal};
use claudette::model::{FactoryStatus, TaskStage};
use claudette::workflow::shadow;

use super::host::Host;
use super::orchestrator::{
    OrchResult, ResumeRunInput, SpawnRunInput, case_insensitive_paths, db_ok, open,
    resume_run_with, spawn_run_with,
};
use super::review::{SpawnReviewInput, spawn_review_with};

/// Bound cascading passes in a single call (e.g., review passes -> auto-approve
/// -> Done -> unblock dependent -> dispatch backlog).
const MAX_ADVANCE_PASSES: usize = 8;

/// Advance every active factory: the supervisor's periodic catch-up for tasks
/// waiting on a worker slot, unpaused factories, or app restarts.
pub(crate) async fn advance_all(host: &Host) {
    if !host.runtime().auto_advance {
        return;
    }
    let factories = match open(host).and_then(|db| db_ok(db.list_factories())) {
        Ok(all) => all,
        Err(e) => {
            tracing::warn!(
                target: "claudette::factory",
                error = %e,
                "could not list factories to advance state machine"
            );
            return;
        }
    };
    for factory in factories {
        if factory.status == FactoryStatus::Active {
            advance_with(host, &factory.id).await;
        }
    }
}

/// Run the deterministic state machine for `factory_id` until no further
/// zero-wait transitions apply (up to [`MAX_ADVANCE_PASSES`]). Returns whether
/// any transition or deferred suppression was applied. Never fails: errors are
/// logged, and failed trigger transitions stay unsuppressed so the lead wakes
/// to recover.
pub(crate) async fn advance_with(host: &Host, factory_id: &str) -> bool {
    if !host.runtime().auto_advance {
        return false;
    }
    let lock = host.runtime().advance_lock(factory_id);
    let _guard = lock.lock().await;

    let mut any_progressed = false;
    for _ in 0..MAX_ADVANCE_PASSES {
        let lead_busy = is_lead_busy(host, factory_id).await;
        let plan = match open(host).and_then(|db| {
            let ignore_case = case_insensitive_paths();
            Ok(
                sm::plan_next_actions(&db, factory_id, lead_busy, ignore_case).inspect(|plan| {
                    shadow::observe(&db, factory_id, lead_busy, ignore_case, plan)
                })?,
            )
        }) {
            Ok(p) => p,
            Err(e) => {
                tracing::warn!(
                    target: "claudette::factory",
                    factory_id = %factory_id,
                    error = %e,
                    "factory state machine planning failed"
                );
                return any_progressed;
            }
        };

        // Suppress wake lines for fixes legitimately queued behind capacity/leases.
        for deferred in &plan.deferred_suppressions {
            match open(host).and_then(|db| {
                Ok(sm::suppress_events(
                    &db,
                    factory_id,
                    Some(&deferred.task_id),
                    &deferred.event_ids,
                    deferred.reason,
                )?)
            }) {
                Ok(()) => any_progressed = true,
                Err(e) => {
                    tracing::warn!(
                        target: "claudette::factory",
                        factory_id = %factory_id,
                        task_id = %deferred.task_id,
                        error = %e,
                        "could not record deferred suppression"
                    );
                }
            }
        }

        if plan.actions.is_empty() {
            return any_progressed;
        }

        let mut progressed = false;
        for action in plan.actions {
            match execute_action(host, factory_id, action).await {
                Ok(true) => {
                    progressed = true;
                    any_progressed = true;
                }
                Ok(false) => {}
                Err(e) => {
                    tracing::warn!(
                        target: "claudette::factory",
                        factory_id = %factory_id,
                        error = %e,
                        "factory state machine action failed; leaving for lead"
                    );
                }
            }
        }
        if !progressed {
            return any_progressed;
        }
    }
    any_progressed
}

pub(super) async fn is_lead_busy(host: &Host, factory_id: &str) -> bool {
    let lead_session = open(host)
        .ok()
        .and_then(|db| fstate::get_factory(&db, factory_id).ok())
        .and_then(|f| f.lead_session_id);
    match lead_session {
        Some(session) => host
            .session(&session)
            .await
            .is_some_and(|s| !s.accepts_wake()),
        None => false,
    }
}

async fn execute_action(host: &Host, factory_id: &str, action: NextAction) -> OrchResult<bool> {
    match action {
        NextAction::SpawnReview {
            task_id,
            role_id,
            suppress_event_ids,
        } => {
            let spawned = spawn_review_with(
                host,
                SpawnReviewInput {
                    factory_id: factory_id.to_string(),
                    task_id: task_id.clone(),
                    role_id: Some(role_id),
                    risks: Vec::new(),
                    decided: Vec::new(),
                },
            )
            .await?;
            if spawned.is_empty() {
                return Ok(false);
            }
            sm::suppress_events(
                &open(host)?,
                factory_id,
                Some(&task_id),
                &suppress_event_ids,
                "spawn_review",
            )?;
            Ok(true)
        }
        NextAction::SpawnFix {
            task_id,
            parent_run_id,
            blocking_findings,
            suppress_event_ids,
        } => {
            match resume_run_with(
                host,
                ResumeRunInput {
                    run_id: parent_run_id,
                    blocking_findings,
                    note: None,
                },
            )
            .await
            {
                Ok(_) => {
                    sm::suppress_events(
                        &open(host)?,
                        factory_id,
                        Some(&task_id),
                        &suppress_event_ids,
                        "spawn_fix",
                    )?;
                    Ok(true)
                }
                Err(e) if matches!(e.code, "spawn_refused" | "lease_held") => {
                    // Capacity or hot-file lease raced between planning and execution;
                    // keep suppressed and retry when a slot opens.
                    sm::suppress_events(
                        &open(host)?,
                        factory_id,
                        Some(&task_id),
                        &suppress_event_ids,
                        "fix queued for worker slot",
                    )?;
                    Ok(false)
                }
                Err(e) => Err(e),
            }
        }
        NextAction::AdvanceApproved {
            task_id,
            outcome,
            round_key,
            summary,
            suppress_event_ids,
        } => {
            advance_approved(
                host,
                factory_id,
                &task_id,
                outcome,
                &round_key,
                &summary,
                &suppress_event_ids,
            )
            .await
        }
        NextAction::FinishOwnerApproved {
            task_id,
            suppress_event_ids,
        } => {
            let db = open(host)?;
            fstate::move_task(&db, &task_id, TaskStage::Done, Some("Approved by owner"))?;
            sm::suppress_events(
                &db,
                factory_id,
                Some(&task_id),
                &suppress_event_ids,
                "owner_approved_done",
            )?;
            drop(db);
            host.emit_factory_updated(factory_id);
            Ok(true)
        }
        NextAction::DispatchBacklog { task_id, role_id } => {
            match spawn_run_with(
                host,
                SpawnRunInput {
                    factory_id: factory_id.to_string(),
                    task_id,
                    role_id,
                    choice_reason: Some("scheduled automatically by factory state machine".into()),
                    risks: Vec::new(),
                    decided: Vec::new(),
                },
            )
            .await
            {
                Ok(_) => Ok(true),
                Err(e) if matches!(e.code, "spawn_refused" | "lease_held" | "stage_conflict") => {
                    Ok(false)
                }
                Err(e) => Err(e),
            }
        }
    }
}

/// The commit `task_id`'s branch is at now, read in its worktree. `None`
/// when it has none or git cannot tell, which never passes for reviewed.
pub(super) async fn task_head(host: &Host, task_id: &str) -> Option<String> {
    let worktree = {
        let db = open(host).ok()?;
        let ws_id = fstate::get_task(&db, task_id).ok()?.workspace_id?;
        db.list_workspaces()
            .ok()?
            .into_iter()
            .find(|w| w.id == ws_id)?
            .worktree_path?
    };
    host.branch_shas(&worktree, "").await.0
}

async fn advance_approved(
    host: &Host,
    factory_id: &str,
    task_id: &str,
    outcome: ConvergenceOutcome,
    round_key: &str,
    summary: &str,
    suppress_event_ids: &[i64],
) -> OrchResult<bool> {
    let head = match outcome {
        ConvergenceOutcome::AskOwnerApproval => None,
        _ => task_head(host, task_id).await,
    };
    let db = open(host)?;
    let factory = fstate::get_factory(&db, factory_id)?;
    let mut task = fstate::get_task(&db, task_id)?;
    if task.stage == TaskStage::InFlight {
        task = fstate::move_task(
            &db,
            task_id,
            TaskStage::InReview,
            Some("Fix round completed"),
        )?;
    }
    if task.stage == TaskStage::InReview {
        task = fstate::move_task(
            &db,
            task_id,
            TaskStage::AwaitingApproval,
            Some("Review passed"),
        )?;
    }
    if task.stage != TaskStage::AwaitingApproval {
        return Ok(false);
    }

    // Auto-approval needs a review of the work as it is now; without one the
    // owner is asked.
    let gap: Option<ReviewGap> = match outcome {
        ConvergenceOutcome::AskOwnerApproval => None,
        _ => review_evidence::for_task(&db, &factory, &task)?
            .and_then(|passed| passed.at_head(head.as_deref()))
            .err(),
    };
    let outcome = match gap {
        Some(_) => ConvergenceOutcome::AskOwnerApproval,
        None => outcome,
    };

    let mut notify_title: Option<String> = None;
    match outcome {
        ConvergenceOutcome::AskOwnerApproval => {
            let approval_state = approval::task_approval(&db, factory_id, task_id)?;
            if approval_state == approval::TaskApproval::NotRequested {
                let body = match &gap {
                    Some(gap) => unreviewed_ask_body(&task.title, gap),
                    None => approval_ask_body(&task.title, summary),
                };
                journal::add_owner_action(&db, factory_id, Some(task_id), &body)?;
                notify_title = Some(body);
            }
            sm::suppress_events(
                &db,
                factory_id,
                Some(task_id),
                suppress_event_ids,
                "awaiting_approval",
            )?;
        }
        ConvergenceOutcome::AutoApproveAndDone => {
            // Checked again inside the move's transaction, as an agent's
            // is: an owner who steps in meanwhile wins.
            match fstate::move_task_for_agent(
                &db,
                task_id,
                TaskStage::Done,
                Some("Auto-approved after review passed"),
                head.as_deref(),
            ) {
                Err(
                    FactoryError::ApprovalRequired { .. } | FactoryError::ReviewRequired { .. },
                ) => {
                    return Ok(false);
                }
                moved => moved?,
            };
            sm::record_auto_approved(&db, factory_id, task_id, round_key)?;
            sm::suppress_events(
                &db,
                factory_id,
                Some(task_id),
                suppress_event_ids,
                "auto_approved_done",
            )?;
        }
        ConvergenceOutcome::AutoApproveForLeadMerge => {
            sm::record_auto_approved(&db, factory_id, task_id, round_key)?;
            sm::record_ready_to_integrate(&db, &factory, &task, round_key, summary)?;
            sm::suppress_events(
                &db,
                factory_id,
                Some(task_id),
                suppress_event_ids,
                "auto_approved_integrate",
            )?;
        }
    }
    drop(db);
    host.emit_factory_updated(factory_id);
    if let Some(title) = notify_title {
        host.notify_owner_action(factory_id, &title, true);
    }
    Ok(true)
}

fn unreviewed_ask_body(title: &str, gap: &ReviewGap) -> String {
    let title = title.lines().next().unwrap_or(title).trim();
    format!(
        "Approve \u{201c}{title}\u{201d}: it was not auto-approved because {}.",
        gap.reason()
    )
}

fn approval_ask_body(title: &str, summary: &str) -> String {
    let title = title.lines().next().unwrap_or(title).trim();
    let summary = summary.lines().next().unwrap_or("").trim();
    if summary.is_empty() {
        format!("Approve \u{201c}{title}\u{201d}: review passed.")
    } else {
        format!("Approve \u{201c}{title}\u{201d}: review passed ({summary}).")
    }
}

#[cfg(test)]
#[path = "state_machine_tests.rs"]
mod tests;
