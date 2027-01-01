//! The review loop engine end to end (T24), against [`FakeHost`]: three
//! reviewers (codex, antigravity, Claude running `/security-review`), a
//! merge, fix runs between rounds, the cap, the owner's ask and answers.

use claudette::factory::review_rounds::{self as rounds, LoopAnswer, REVIEW_LOOP_ASK};
use claudette::model::{ReviewLoopState, StallCause};
use claudette::slash_commands::SlashCommand;

use super::*;
use crate::commands::factory::review::{archive_round_session, resolve_groups_with};

const CODEX: &str = "codex/default";
const AGY: &str = "antigravity/default";

/// The motivating recipe: the built-in three-reviewer loop template, and
/// a repository that has the `security-review` command.
fn loop_fx() -> Fx {
    let f = fx();
    let mut factory = fstate::get_factory(&f.db(), &f.factory.id).unwrap();
    factory.recipe = claudette::factory::templates::builtin_templates()
        .remove(0)
        .recipe;
    f.db().update_factory(&factory).unwrap();
    f.fake.skills.lock().unwrap().push(SlashCommand {
        name: "security-review".into(),
        description: "Security review".into(),
        source: "builtin".into(),
        aliases: Vec::new(),
        argument_hint: None,
        kind: None,
    });
    f
}

fn finding_report(verdict: &str, with_finding: bool) -> serde_json::Value {
    let blocking = if with_finding {
        serde_json::json!([{
            "path": "src/login.rs", "line": 3, "priority": "P1",
            "scenario": "an expired cookie logs the user in", "fix": "check expiry"
        }])
    } else {
        serde_json::json!([])
    };
    serde_json::json!({
        "verdict": verdict, "blocking": blocking, "nits": [], "risksChecked": [],
        "summary": verdict,
    })
}

fn asks(f: &Fx) -> Vec<claudette::model::FactoryEvent> {
    f.db()
        .list_factory_events(&f.factory.id)
        .unwrap()
        .into_iter()
        .filter(|e| {
            e.kind == FactoryEventKind::OwnerAction
                && e.data
                    .as_ref()
                    .and_then(|d| d.get("event"))
                    .and_then(|v| v.as_str())
                    == Some(REVIEW_LOOP_ASK)
        })
        .collect()
}

fn owner_actions(f: &Fx) -> usize {
    f.db()
        .list_factory_events(&f.factory.id)
        .unwrap()
        .iter()
        .filter(|e| e.kind == FactoryEventKind::OwnerAction)
        .count()
}

fn loop_state(f: &Fx, task: &FactoryTask) -> rounds::TaskLoop {
    let factory = fstate::get_factory(&f.db(), &f.factory.id).unwrap();
    rounds::task_loop(&f.db(), &factory.recipe, &f.task_now(&task.id), None).unwrap()
}

/// One review round: spawn, the three reports (`blocking`: codex and
/// antigravity raise the finding, Claude approves), the merge, and the
/// round's resolution. Returns each reviewer's first message, in agent
/// order.
async fn run_round(f: &Fx, task: &FactoryTask, blocking: bool) -> Vec<String> {
    let reviews = review(f, task).await.unwrap();
    assert_eq!(reviews.len(), 3);
    let firsts: Vec<String> = reviews
        .iter()
        .map(|r| f.sends_to(&r.chat_session_id).remove(0).0)
        .collect();
    let verdict = if blocking {
        "changes_requested"
    } else {
        "approve"
    };
    for (i, r) in reviews.iter().enumerate() {
        let report = if i < 2 {
            finding_report(verdict, blocking)
        } else {
            finding_report("approve", false)
        };
        submit_report_with(&f.host, &r.chat_session_id, report).unwrap();
    }
    resolve_groups_with(&f.host, &f.factory.id).await;
    wait_until("the merge run", || {
        runs_of(f, RoleKind::MergeReview)
            .iter()
            .any(|r| r.status == RunStatus::Running)
    })
    .await;
    let merge = runs_of(f, RoleKind::MergeReview)
        .into_iter()
        .find(|r| r.status == RunStatus::Running)
        .unwrap();
    let session = merge.chat_session_id.clone().unwrap();
    wait_until("the merge prompt", || !f.sends_to(&session).is_empty()).await;
    let mut merged = finding_report(verdict, blocking);
    if blocking {
        merged["blocking"][0]["sources"] =
            serde_json::json!([format!("{CODEX}-1"), format!("{AGY}-1")]);
    }
    submit_report_with(&f.host, &session, merged).unwrap();
    resolve_groups_with(&f.host, &f.factory.id).await;
    let n = loop_state(f, task).rounds.len();
    wait_until("the round's resolution", || {
        loop_state(f, task).rounds[n - 1].resolved.is_some()
    })
    .await;
    firsts
}

/// A fix run from the ledger, reporting every finding fixed.
async fn fix(f: &Fx, worker: &SpawnedRun) -> String {
    f.fake.set_idle(&worker.chat_session_id);
    let fixed = resume_run_with(
        &f.host,
        ResumeRunInput {
            run_id: worker.run.id.clone(),
            blocking_findings: Vec::new(),
            note: None,
        },
    )
    .await
    .unwrap();
    let (prompt, _) = f.sends_to(&fixed.chat_session_id).pop().unwrap();
    let mut report = worker_report("fixed", None);
    report["findingsAddressed"] = serde_json::json!([{ "id": "F1-1", "outcome": "fixed" }]);
    submit_report_with(&f.host, &fixed.chat_session_id, report).unwrap();
    prompt
}

#[tokio::test]
async fn three_rounds_run_without_asking_then_the_owner_is_asked_once() {
    let f = loop_fx();
    let (task, worker) = ready_for_review(&f).await;

    // Round 1: every reviewer gets its own first message.
    let firsts = run_round(&f, &task, true).await;
    assert!(firsts[0].starts_with("# Reviewer brief"), "{}", firsts[0]);
    assert!(firsts[1].starts_with("# Reviewer brief"), "{}", firsts[1]);
    assert!(firsts[2].starts_with("/security-review\n"), "{}", firsts[2]);
    assert!(!firsts[0].contains("\n<prior_review_rounds>\n"));
    let state = loop_state(&f, &task);
    assert_eq!(state.rounds[0].opened.round, 1);
    assert_eq!(state.state(), Some(ReviewLoopState::Fixing));
    assert_eq!(owner_actions(&f), 0);

    // The fix is sent the ledger's finding with its id.
    let prompt = fix(&f, &worker).await;
    assert!(
        prompt.contains("an expired cookie logs the user in"),
        "{prompt}"
    );
    assert!(
        prompt.contains("`F1-1`") && prompt.contains("findingsAddressed"),
        "{prompt}"
    );

    // Round 2: the reviewers see the ledger.
    let firsts = run_round(&f, &task, true).await;
    assert!(
        firsts[0].contains("\n<prior_review_rounds>\n"),
        "{}",
        firsts[0]
    );
    assert!(
        firsts[0].contains("`F1-1`") && firsts[0].contains("delta review"),
        "{}",
        firsts[0]
    );
    assert_eq!(owner_actions(&f), 0);
    fix(&f, &worker).await;

    // Round 3: the cap. One ask, nothing else.
    run_round(&f, &task, true).await;
    let state = loop_state(&f, &task);
    assert_eq!(state.counted(), 3);
    assert_eq!(state.state(), Some(ReviewLoopState::WaitingOnOwner));
    assert_eq!(asks(&f).len(), 1);
    assert_eq!(owner_actions(&f), 1);
    let ask = asks(&f).remove(0);
    let data = ask.data.unwrap();
    assert_eq!(data["rounds_done"], 3);
    assert_eq!(data["open_blocking"], 1);
    assert_eq!(data["open_findings"][0]["id"], "F1-1");
    assert_eq!(data["reason"]["kind"], "round_cap");
    // The whole command, for this factory and task (the CLI's own test
    // parses it).
    let command = format!(
        "`claudette factory review-loop {} {} --run-round`",
        f.factory.id, task.id
    );
    assert!(ask.body.contains(&command), "{}", ask.body);
    // A sweep again, and again: still one.
    resolve_groups_with(&f.host, &f.factory.id).await;
    resolve_groups_with(&f.host, &f.factory.id).await;
    assert_eq!(asks(&f).len(), 1);

    // T22's stall and the snapshot both see the ask.
    let snap = claudette::factory::status::factory_status(&f.db(), &f.factory.id).unwrap();
    let line = snap
        .stages
        .iter()
        .flat_map(|s| s.tasks.iter())
        .find(|t| t.id == task.id)
        .unwrap();
    assert_eq!(line.review_round, Some(3));
    assert_eq!(
        line.review_loop_state,
        Some(ReviewLoopState::WaitingOnOwner)
    );
    let stall = line.stall.as_ref().expect("a stall");
    assert_eq!(stall.cause, StallCause::WaitingOnOwner);
    assert_eq!(stall.detail.owner_action_ids, vec![ask.id]);

    // Both gates refuse while the owner has not answered.
    let err = review(&f, &task).await.unwrap_err();
    assert_eq!(err.code, "review_round_cap", "{err:?}");
    f.fake.set_idle(&worker.chat_session_id);
    let err = resume_run_with(
        &f.host,
        ResumeRunInput {
            run_id: worker.run.id.clone(),
            blocking_findings: findings(),
            note: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "review_round_cap", "{err:?}");

    // "Run one more round": exactly one round.
    let answered = rounds::answer(&f.db(), &f.factory.id, &task.id, LoopAnswer::RunRound).unwrap();
    assert_eq!(answered.closed_action_id, Some(ask.id));
    assert_eq!(loop_state(&f, &task).grants, 1);
    fix(&f, &worker).await;
    run_round(&f, &task, true).await;
    let state = loop_state(&f, &task);
    assert_eq!(state.counted(), 4);
    assert_eq!(state.state(), Some(ReviewLoopState::WaitingOnOwner));
    assert_eq!(asks(&f).len(), 2, "round 4 asks again");
    let err = review(&f, &task).await.unwrap_err();
    assert_eq!(err.code, "review_round_cap", "round 5 is refused");

    // The drawer's read: four rounds, each with its reviewers.
    let detail = rounds::task_review_rounds(&f.db(), &f.factory.id, &task.id).unwrap();
    assert_eq!(detail.len(), 4);
    assert_eq!(detail[0].record.reviewers.len(), 3);
    assert_eq!(detail[2].answer, Some(LoopAnswer::RunRound));
    assert!(detail.iter().all(|d| d.record.counts));
}

#[tokio::test]
async fn a_round_without_blocking_findings_converges() {
    let f = loop_fx();
    let (task, worker) = ready_for_review(&f).await;
    run_round(&f, &task, false).await;
    let state = loop_state(&f, &task);
    assert_eq!(state.state(), Some(ReviewLoopState::Converged));
    assert_eq!(owner_actions(&f), 0);
    // Converged: the gates stand aside (an owner's change request still
    // gets its fix round, with the lead's findings as given).
    f.fake.set_idle(&worker.chat_session_id);
    let fixed = resume_run_with(
        &f.host,
        ResumeRunInput {
            run_id: worker.run.id.clone(),
            blocking_findings: findings(),
            note: None,
        },
    )
    .await
    .unwrap();
    let (prompt, _) = f.sends_to(&fixed.chat_session_id).pop().unwrap();
    assert!(!prompt.contains("\n<review_ledger_ids>\n"), "{prompt}");
}

/// Without a loop (the default recipe), a review round leaves a record and
/// nothing else changes: no gate, no ledger in the fix, no PRIOR, no ask.
#[tokio::test]
async fn without_a_loop_rounds_are_recorded_and_nothing_else_changes() {
    let f = fx();
    let (task, worker) = reviewed(&f).await;
    resolve_groups_with(&f.host, &f.factory.id).await;
    let state = loop_state(&f, &task);
    assert!(!state.is_on());
    assert_eq!(
        state.rounds.len(),
        1,
        "a single-reviewer round leaves a record"
    );
    let resolved = state.rounds[0].resolved.as_ref().expect("resolved");
    assert!(resolved.record.counts && resolved.record.step.is_none());
    assert_eq!(resolved.record.reviewers.len(), 1);
    assert_eq!(state.state(), None);
    assert_eq!(state.round_number(), None);
    // The lead hears nothing extra.
    assert!(
        rounds::resolve::wake_item(
            &f.db(),
            &f.db()
                .list_factory_events(&f.factory.id)
                .unwrap()
                .into_iter()
                .find(
                    |e| e.run_id.as_deref() == Some(state.rounds[0].key.as_str())
                        && e.data
                            .as_ref()
                            .and_then(|d| d.get("event"))
                            .and_then(|v| v.as_str())
                            == Some(rounds::REVIEW_ROUND_RESOLVED)
                )
                .unwrap()
        )
        .unwrap()
        .is_none()
    );
    // The fix is sent the lead's findings as given, without ledger ids.
    let fixed = resume_run_with(
        &f.host,
        ResumeRunInput {
            run_id: worker.run.id.clone(),
            blocking_findings: findings(),
            note: None,
        },
    )
    .await
    .unwrap();
    let (prompt, _) = f.sends_to(&fixed.chat_session_id).pop().unwrap();
    assert!(!prompt.contains("\n<review_ledger_ids>\n"), "{prompt}");
    submit_report_with(
        &f.host,
        &fixed.chat_session_id,
        worker_report("fixed", None),
    )
    .unwrap();
    // As many rounds as the lead wants, none of them gated or with PRIOR.
    for _ in 0..2 {
        let r = review(&f, &task).await.unwrap().remove(0);
        let first = f.sends_to(&r.chat_session_id).remove(0).0;
        assert!(!first.contains("\n<prior_review_rounds>\n"), "{first}");
        submit_report_with(&f.host, &r.chat_session_id, changes_requested()).unwrap();
        resolve_groups_with(&f.host, &f.factory.id).await;
    }
    assert_eq!(loop_state(&f, &task).rounds.len(), 3);
    assert_eq!(owner_actions(&f), 0);
}

/// With a loop in progress, the lead's findings may narrow the ledger's
/// open ones, never add one.
#[tokio::test]
async fn a_fix_takes_the_ledgers_findings_and_the_lead_may_only_narrow_them() {
    let f = loop_fx();
    let (task, worker) = ready_for_review(&f).await;
    run_round(&f, &task, true).await;
    f.fake.set_idle(&worker.chat_session_id);
    let stranger = vec![BlockingFinding {
        path: "src/other.rs".into(),
        line: Some(9),
        scenario: "not on the ledger".into(),
        fix: "x".into(),
        ..Default::default()
    }];
    let err = resume_run_with(
        &f.host,
        ResumeRunInput {
            run_id: worker.run.id.clone(),
            blocking_findings: stranger,
            note: None,
        },
    )
    .await
    .unwrap_err();
    assert_eq!(err.code, "invalid", "{err:?}");
    let fixed = resume_run_with(
        &f.host,
        ResumeRunInput {
            run_id: worker.run.id.clone(),
            blocking_findings: findings(),
            note: None,
        },
    )
    .await
    .unwrap();
    let (prompt, _) = f.sends_to(&fixed.chat_session_id).pop().unwrap();
    assert!(prompt.contains("`F1-1`"), "{prompt}");
    assert!(!prompt.contains("not on the ledger"));
}

/// A `command` prompt sent to an agent that cannot run slash commands
/// (Codex here) arrives as the reviewer brief with the command named as its
/// focus, never as a bare `/security-review` line; Claude Code still gets
/// the command itself.
#[tokio::test]
async fn a_codex_reviewer_with_a_command_prompt_gets_the_brief() {
    let f = loop_fx();
    let mut factory = fstate::get_factory(&f.db(), &f.factory.id).unwrap();
    for role in &mut factory.recipe.roles {
        if role.kind == RoleKind::Review {
            role.agents[0].prompt = Some(claudette::model::PromptSource {
                command: Some("security-review".into()),
                ..Default::default()
            });
        }
    }
    f.db().update_factory(&factory).unwrap();
    let (task, _worker) = ready_for_review(&f).await;
    let reviews = review(&f, &task).await.unwrap();
    let firsts: Vec<String> = reviews
        .iter()
        .map(|r| f.sends_to(&r.chat_session_id).remove(0).0)
        .collect();
    let codex = &firsts[0];
    assert!(!codex.starts_with('/'), "{codex}");
    assert!(
        codex.contains("`/security-review`") && codex.contains("# Reviewer brief"),
        "{codex}"
    );
    assert!(codex.contains("report_submit"), "{codex}");
    assert!(firsts[2].starts_with("/security-review\n"), "{}", firsts[2]);
}

/// G1: while the loop waits on the owner, an implement run on the task is
/// refused before anything is planned (an unbounded fix that would skip
/// the loop's fix gate).
#[tokio::test]
async fn an_implement_run_is_refused_while_the_loop_waits() {
    let f = loop_fx();
    let (task, _worker) = ready_for_review(&f).await;
    run_round(&f, &task, true).await;
    // auto_rounds lowered to 1 after round 1 sent its findings to a fix:
    // the loop now waits on the owner.
    rounds::set_override(
        &f.db(),
        &f.factory.id,
        &task.id,
        Some(&serde_json::from_value(serde_json::json!({ "auto_rounds": 1 })).unwrap()),
    )
    .unwrap();
    assert!(loop_state(&f, &task).waiting_round().is_some());
    // The lead may not send it back to work; the board (the owner) may,
    // and the implement run is still refused there.
    let err = fstate::move_task_for_agent(&f.db(), &task.id, TaskStage::InFlight, None, None)
        .unwrap_err();
    assert_eq!(err.code(), "review_round_cap", "{err}");
    fstate::move_task(&f.db(), &task.id, TaskStage::InFlight, None).unwrap();
    let before = runs_of(&f, RoleKind::Implement).len();
    let err = spawn_run_with(&f.host, f.spawn_input(&task))
        .await
        .unwrap_err();
    assert_eq!(err.code, "review_round_cap", "{err:?}");
    assert_eq!(
        runs_of(&f, RoleKind::Implement).len(),
        before,
        "nothing planned"
    );
}

/// Set reviewer `i`'s prompt to `/command` and its backend to `backend`.
fn reviewer_command(f: &Fx, i: usize, backend: Option<&str>, command: &str) {
    let mut factory = fstate::get_factory(&f.db(), &f.factory.id).unwrap();
    for role in &mut factory.recipe.roles {
        if role.kind == RoleKind::Review {
            role.agents[i].backend_id = backend.map(str::to_string);
            role.agents[i].prompt = Some(claudette::model::PromptSource {
                command: Some(command.into()),
                ..Default::default()
            });
        }
    }
    f.db().update_factory(&factory).unwrap();
}

/// G3: "can run slash commands" comes from the agent's resolved harness:
/// a custom backend and an unset agent whose default resolves to a
/// harness without them get the brief, not a bare `/command`.
#[tokio::test]
async fn a_custom_or_default_backend_without_commands_gets_the_brief() {
    let f = loop_fx();
    reviewer_command(&f, 0, Some("my-acp"), "security-review");
    reviewer_command(&f, 1, None, "security-review");
    {
        let mut set = f.fake.no_slash_commands.lock().unwrap();
        set.insert("my-acp".into());
        set.insert(String::new());
    }
    let (task, _worker) = ready_for_review(&f).await;
    let reviews = review(&f, &task).await.unwrap();
    for r in &reviews[..2] {
        let first = f.sends_to(&r.chat_session_id).remove(0).0;
        assert!(!first.starts_with('/'), "{first}");
        assert!(first.contains("`/security-review` covers"), "{first}");
    }
}

/// G3: an agent without slash commands is sent a command file's own text.
#[tokio::test]
async fn a_codex_reviewer_gets_a_command_files_text() {
    let f = loop_fx();
    f.fake.skills.lock().unwrap().push(SlashCommand {
        name: "audit".into(),
        description: "Audit".into(),
        source: "project".into(),
        aliases: Vec::new(),
        argument_hint: None,
        kind: None,
    });
    f.fake
        .command_files
        .lock()
        .unwrap()
        .insert("audit".into(), "Audit every query for injection.".into());
    reviewer_command(&f, 0, Some("codex"), "audit");
    let (task, _worker) = ready_for_review(&f).await;
    let reviews = review(&f, &task).await.unwrap();
    let first = f.sends_to(&reviews[0].chat_session_id).remove(0).0;
    assert!(
        first.contains("Audit every query for injection."),
        "{first}"
    );
    assert!(!first.contains("# Reviewer brief"), "{first}");
    assert!(first.contains("report_submit"), "{first}");
}

/// G3: a merge agent on Codex with a slash-command merge prompt gets the
/// merge brief with the command as its focus, and the reports.
#[tokio::test]
async fn a_codex_merge_agent_with_a_command_prompt_gets_the_merge_brief() {
    let f = loop_fx();
    let mut factory = fstate::get_factory(&f.db(), &f.factory.id).unwrap();
    for role in &mut factory.recipe.roles {
        if role.kind == RoleKind::Review {
            let merge = role.merge.as_mut().unwrap();
            merge.agent.backend_id = Some("codex".into());
            merge.prompt = claudette::model::PromptSource {
                command: Some("security-review".into()),
                ..Default::default()
            };
        }
    }
    f.db().update_factory(&factory).unwrap();
    let (task, _worker) = ready_for_review(&f).await;
    let reviews = review(&f, &task).await.unwrap();
    for r in &reviews {
        submit_report_with(
            &f.host,
            &r.chat_session_id,
            finding_report("approve", false),
        )
        .unwrap();
    }
    resolve_groups_with(&f.host, &f.factory.id).await;
    wait_until("the merge run", || {
        runs_of(&f, RoleKind::MergeReview)
            .iter()
            .any(|r| r.status == RunStatus::Running)
    })
    .await;
    let merge = runs_of(&f, RoleKind::MergeReview).remove(0);
    let session = merge.chat_session_id.clone().unwrap();
    wait_until("the merge prompt", || !f.sends_to(&session).is_empty()).await;
    let prompt = f.sends_to(&session).remove(0).0;
    assert!(!prompt.starts_with('/'), "{prompt}");
    assert!(prompt.contains("`/security-review` covers"), "{prompt}");
    assert!(prompt.contains("\n<reviewer_reports>\n"), "{prompt}");
}

/// G3: a Claude reviewer sent `/security-review` whose send fails is
/// retried on a Codex fallback, which gets the brief, not the bare command.
#[tokio::test]
async fn a_codex_fallback_for_a_command_reviewer_gets_the_brief() {
    let f = loop_fx();
    let mut factory = fstate::get_factory(&f.db(), &f.factory.id).unwrap();
    for role in &mut factory.recipe.roles {
        if role.kind == RoleKind::Review {
            role.fallback = vec![claudette::model::RecipeAgent {
                backend_id: Some("codex-subscription".into()),
                ..Default::default()
            }];
        }
    }
    f.db().update_factory(&factory).unwrap();
    f.fake
        .send_fails_for
        .lock()
        .unwrap()
        .insert("anthropic".into());
    let (task, _worker) = ready_for_review(&f).await;
    let reviews = review(&f, &task).await.unwrap();
    let retried = f.run(&reviews[2].run.id);
    assert_eq!(retried.backend_id.as_deref(), Some("codex-subscription"));
    let first = f.sends_to(&reviews[2].chat_session_id).remove(0).0;
    assert!(!first.starts_with('/'), "{first}");
    assert!(first.contains("`/security-review` covers"), "{first}");
}

/// Settled review and merge runs release their idle agent processes once on
/// turn end (never interfering with a later manual turn), and resolving a
/// review round archives all of its idle review/merge tabs while keeping the
/// worker's implement tab active.
#[tokio::test]
async fn resolved_review_round_releases_idle_processes_and_archives_round_tabs() {
    let f = loop_fx();
    let (task, worker) = ready_for_review(&f).await;
    let reviews = review(&f, &task).await.unwrap();
    assert_eq!(reviews.len(), 3);

    // Reviewers submit reports and finish their turns: each idle process is
    // released once immediately on turn end.
    for r in &reviews {
        submit_report_with(
            &f.host,
            &r.chat_session_id,
            finding_report("approve", false),
        )
        .unwrap();
        f.fake.set_idle(&r.chat_session_id);
        on_turn_end_with(
            &f.host,
            &r.chat_session_id,
            TurnEnd {
                completed_ok: true,
                ..Default::default()
            },
        )
        .await;
    }

    let released: Vec<String> = f
        .fake
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            Call::ReleaseIdle { session } => Some(session),
            _ => None,
        })
        .collect();
    for r in &reviews {
        assert!(
            released.contains(&r.chat_session_id),
            "expected idle process release for reviewer {}",
            r.chat_session_id
        );
    }

    // A manual follow-up turn on an already-released reviewer tab does not
    // release its process a second time.
    let first_rev = &reviews[0].chat_session_id;
    f.fake.set_idle(first_rev);
    on_turn_end_with(
        &f.host,
        first_rev,
        TurnEnd {
            completed_ok: true,
            ..Default::default()
        },
    )
    .await;
    let release_count = f
        .fake
        .calls()
        .into_iter()
        .filter(|c| matches!(c, Call::ReleaseIdle { session } if session == first_rev))
        .count();
    assert_eq!(release_count, 1);

    // Merge spawns, reports, and finishes its turn.
    resolve_groups_with(&f.host, &f.factory.id).await;
    wait_until("the merge run", || {
        runs_of(&f, RoleKind::MergeReview)
            .iter()
            .any(|r| r.status == RunStatus::Running)
    })
    .await;
    let merge = runs_of(&f, RoleKind::MergeReview).remove(0);
    let merge_session = merge.chat_session_id.clone().unwrap();
    wait_until("the merge turn", || f.fake.turn_started(&merge_session)).await;
    submit_report_with(&f.host, &merge_session, finding_report("approve", false)).unwrap();
    f.fake.set_idle(&merge_session);
    on_turn_end_with(
        &f.host,
        &merge_session,
        TurnEnd {
            completed_ok: true,
            ..Default::default()
        },
    )
    .await;

    // Resolving the round archives every reviewer tab and the merge tab, while
    // leaving the worker's implement tab open. Wait for archiving to finish in
    // case the debounced wake task won the `resolve_review_round_once` write.
    resolve_groups_with(&f.host, &f.factory.id).await;
    let round_sessions: Vec<String> = reviews
        .iter()
        .map(|r| r.chat_session_id.clone())
        .chain(std::iter::once(merge_session.clone()))
        .collect();
    wait_until("round sessions archived", || {
        round_sessions.iter().all(|sid| {
            f.db()
                .get_chat_session(sid)
                .ok()
                .flatten()
                .is_some_and(|s| s.status == SessionStatus::Archived)
        })
    })
    .await;
    let archived: Vec<String> = f
        .fake
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            Call::Archive { session } => Some(session),
            _ => None,
        })
        .collect();
    for sid in &round_sessions {
        assert!(archived.contains(sid));
    }
    assert_eq!(
        f.db()
            .get_chat_session(&worker.chat_session_id)
            .unwrap()
            .unwrap()
            .status,
        SessionStatus::Active
    );
}

/// Resolving a review round skips archiving a tab the user currently has
/// focused, and defers archiving a session whose turn is still finishing until
/// its turn ends.
#[tokio::test]
async fn resolved_review_round_skips_focused_tab_and_defers_busy_tab() {
    let f = loop_fx();
    let (task, _worker) = ready_for_review(&f).await;
    let reviews = review(&f, &task).await.unwrap();
    for r in &reviews {
        submit_report_with(
            &f.host,
            &r.chat_session_id,
            finding_report("approve", false),
        )
        .unwrap();
        f.fake.set_idle(&r.chat_session_id);
        on_turn_end_with(
            &f.host,
            &r.chat_session_id,
            TurnEnd {
                completed_ok: true,
                ..Default::default()
            },
        )
        .await;
    }

    // Focus the first reviewer tab so it must not be yanked away on resolve.
    *f.fake.focused_session.lock().unwrap() = Some(reviews[0].chat_session_id.clone());

    resolve_groups_with(&f.host, &f.factory.id).await;
    wait_until("the merge run", || {
        runs_of(&f, RoleKind::MergeReview)
            .iter()
            .any(|r| r.status == RunStatus::Running)
    })
    .await;
    let merge = runs_of(&f, RoleKind::MergeReview).remove(0);
    let merge_session = merge.chat_session_id.clone().unwrap();
    wait_until("the merge turn", || f.fake.turn_started(&merge_session)).await;

    // Submit merge report while merge turn is still busy (not yet set_idle).
    submit_report_with(&f.host, &merge_session, finding_report("approve", false)).unwrap();
    resolve_groups_with(&f.host, &f.factory.id).await;

    // Wait for unfocused idle siblings to finish archiving and the busy merge
    // session to be deferred (the debounced wake task may win the resolution
    // write).
    let unfocused = [&reviews[1].chat_session_id, &reviews[2].chat_session_id];
    wait_until("unfocused idle siblings archived", || {
        unfocused.iter().all(|sid| {
            f.db()
                .get_chat_session(sid)
                .ok()
                .flatten()
                .is_some_and(|s| s.status == SessionStatus::Archived)
        }) && f
            .fake
            .runtime()
            .deferred_round_archives
            .lock()
            .unwrap()
            .contains(&merge_session)
    })
    .await;

    // Focused tab and busy merge tab stay active.
    assert_eq!(
        f.db()
            .get_chat_session(&reviews[0].chat_session_id)
            .unwrap()
            .unwrap()
            .status,
        SessionStatus::Active
    );
    assert_eq!(
        f.db()
            .get_chat_session(&merge_session)
            .unwrap()
            .unwrap()
            .status,
        SessionStatus::Active
    );

    // Once the merge turn finishes, the deferred archive completes automatically.
    f.fake.set_idle(&merge_session);
    on_turn_end_with(
        &f.host,
        &merge_session,
        TurnEnd {
            completed_ok: true,
            ..Default::default()
        },
    )
    .await;
    assert_eq!(
        f.db()
            .get_chat_session(&merge_session)
            .unwrap()
            .unwrap()
            .status,
        SessionStatus::Archived
    );
}

fn is_archived(f: &Fx, session: &str) -> bool {
    f.db().get_chat_session(session).unwrap().unwrap().status == SessionStatus::Archived
}

/// #1467: the turn ends after the archive read the session as busy, and
/// before the deferral is noted. That turn end finds nothing deferred, and no
/// other one follows, so the archive must notice by itself.
#[tokio::test]
async fn a_turn_that_ends_while_its_archive_is_being_deferred_strands_nothing() {
    let f = loop_fx();
    let (task, _worker) = ready_for_review(&f).await;
    let reviews = review(&f, &task).await.unwrap();
    let session = reviews[0].chat_session_id.clone();
    submit_report_with(&f.host, &session, finding_report("approve", false)).unwrap();

    // The archive asks for the runtime right after it read the session, to
    // note the deferral. Background wakes ask for it too, on other threads.
    let (fake, host, ended) = (f.fake.clone(), f.host.clone(), session.clone());
    let here = std::thread::current().id();
    let fired = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = fired.clone();
    *f.fake.on_runtime.lock().unwrap() = Some(Arc::new(move || {
        use std::sync::atomic::Ordering::SeqCst;
        if std::thread::current().id() != here || count.fetch_add(1, SeqCst) > 0 {
            return;
        }
        fake.set_idle(&ended);
        let (host, ended) = (host.clone(), ended.clone());
        // The whole turn end, on a thread that can block on it.
        std::thread::spawn(move || {
            let end = TurnEnd {
                completed_ok: true,
                ..Default::default()
            };
            tauri::async_runtime::block_on(on_turn_end_with(&host, &ended, end));
        })
        .join()
        .unwrap();
    }));
    archive_round_session(&f.host, &session).await;
    *f.fake.on_runtime.lock().unwrap() = None;

    assert!(fired.load(std::sync::atomic::Ordering::SeqCst) > 0);
    assert!(is_archived(&f, &session), "the tab stays open");
    let deferred = f.fake.runtime().deferred_round_archives.lock().unwrap();
    assert!(!deferred.contains(&session));
}

/// A session whose row cannot be read is not taken for an archived one. One
/// that is archived is left alone.
#[tokio::test]
async fn a_failed_read_does_not_count_as_already_archived() {
    let f = loop_fx();
    let workspace = f.db().list_workspaces().unwrap().remove(0).id;
    let session = f.db().create_chat_session(&workspace).unwrap().id;
    let archives = || f.fake.count(|c| matches!(c, Call::Archive { .. }));

    f.fake.fail_db_open_in(1);
    archive_round_session(&f.host, &session).await;
    assert!(is_archived(&f, &session));
    assert_eq!(archives(), 1);

    archive_round_session(&f.host, &session).await;
    assert_eq!(archives(), 1);
}
