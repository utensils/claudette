//! Several agents in one step.

use super::super::super::combine::CombinedOutcome;
use super::super::super::engine::MAX_RECHECKS;
use super::super::super::state::Why;
use super::*;

const PANEL: [&str; 3] = ["claude", "codex", "agy"];
const TWO: [&str; 2] = ["claude", "codex"];

fn review(blocking: Value) -> Value {
    let verdict = match blocking.as_array().unwrap().is_empty() {
        true => "approve",
        false => "changes_requested",
    };
    json!({"verdict": verdict, "blocking": blocking, "nits": [], "risksChecked": [],
           "summary": "s"})
}

fn found(line: i64, priority: &str, scenario: &str) -> Value {
    json!({"path": "src/a.rs", "line": line, "scenario": scenario, "fix": "fix it",
           "priority": priority, "category": "correctness"})
}

impl Fixture {
    /// Three reviewers, each on a backend of its own name.
    fn with_reviewers() -> Self {
        let f = Self::new();
        for handle in PANEL {
            let bot = Bot {
                agent: RecipeAgent {
                    backend_id: Some(handle.into()),
                    ..RecipeAgent::default()
                },
                ..text_bot(handle, AnswerFormat::Findings)
            };
            add_app_bot(&f.db(), bot);
        }
        f
    }

    fn head(&self, commit: Option<&str>) {
        self.host.shas.lock().unwrap().0 = commit.map(Into::into);
    }

    fn detail(&self, run: &str) -> RunDetail {
        let db = self.db();
        let run = db.get_workflow_run(run).unwrap().unwrap();
        run_detail(&db, run).unwrap()
    }

    /// The newest try of a bot.
    fn newest(&self, run: &str, bot: &str) -> WorkflowRunAgent {
        let mut tries = self.agents(run).into_iter();
        tries.rfind(|a| a.bot == bot).unwrap()
    }

    async fn answers(&self, run: &str, bot: &str, report: Value) -> Result<(), ReportError> {
        let agent = self.newest(run, bot);
        let taken = self.executor.submit_report(session(&agent), &report).await;
        self.executor.drive(Some(run)).await;
        taken
    }

    /// The bot's turn ends with an error.
    async fn breaks(&self, run: &str, bot: &str) {
        let agent = self.newest(run, bot);
        self.host.set_idle(session(&agent));
        let end = TurnEnd {
            completed_ok: false,
            ..OK
        };
        self.executor.on_turn_end(session(&agent), end).await;
    }

    fn prompt_of(&self, agent: &WorkflowRunAgent) -> String {
        let sends = self.sends();
        let to = |s: &&(String, String, SendSpec)| s.0 == session(agent);
        sends.iter().find(to).unwrap().1.clone()
    }

    fn events(&self, run: &str) -> Vec<Event> {
        store::events(&self.db(), run).unwrap()
    }
}

// ----- the same task -----

#[tokio::test]
async fn every_agent_gets_the_same_task_on_its_own_backend_and_no_answer() {
    let f = Fixture::with_reviewers();
    let (run, agents) = f.running(&PANEL).await;
    let task = |agent: &WorkflowRunAgent| {
        let prompt = f.prompt_of(agent);
        let start = format!("You are {}.", agent.bot);
        prompt.strip_prefix(&start).unwrap().to_string()
    };
    for agent in &agents {
        let mut sends = f.sends().into_iter();
        let (_, _, spec) = sends.find(|s| s.0 == session(agent)).unwrap();
        assert_eq!(agent.commit.as_deref(), Some("c1"));
        assert!(task(agent).contains("`c1`"));
        assert_eq!(task(agent), task(&agents[0]));
        assert_eq!(spec.backend_id.as_deref(), Some(agent.bot.as_str()));
        assert_eq!(spec.permission, "readonly");
    }

    // One that begins after another answered learns nothing of it.
    let secret = review(json!([found(1, "P1", "the secret finding")]));
    f.answers(&run, "claude", secret).await.unwrap();
    f.breaks(&run, "codex").await;
    let retried = f.newest(&run, "codex");
    assert_eq!(retried.attempt, 2);
    assert_eq!(task(&retried), task(&agents[0]));
}

/// The files can change between two launches without a commit.
#[tokio::test]
async fn a_retried_agent_gets_the_diff_the_others_got() {
    let f = Fixture::with_reviewers();
    let repo = f.dir.path().join("repo");
    let git = |args: &[&str]| {
        let done = crate::process::std_command("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(&repo)
            .output()
            .unwrap();
        assert!(done.status.success(), "{done:?}");
    };
    git(&["init", "-b", "main"]);
    std::fs::write(repo.join("a.txt"), "one\n").unwrap();
    git(&["add", "."]);
    git(&["commit", "-m", "one"]);
    std::fs::write(repo.join("a.txt"), "first edit\n").unwrap();
    let (run, agents) = f.running(&TWO).await;
    assert!(f.prompt_of(&agents[1]).contains("+first edit"));
    std::fs::write(repo.join("a.txt"), "second edit\n").unwrap();
    f.breaks(&run, "codex").await;
    let prompt = f.prompt_of(&f.newest(&run, "codex"));
    assert_eq!(prompt, f.prompt_of(&agents[1]));

    // A step that begins again is a new task.
    f.breaks(&run, "codex").await;
    f.answers(&run, "claude", review(json!([]))).await.unwrap();
    let question = f.detail(&run).question.unwrap();
    f.executor
        .answer_run_question(&run, &question.action_id, "retry")
        .unwrap();
    f.executor.drive(Some(&run)).await;
    let prompt = f.prompt_of(&f.newest(&run, "codex"));
    assert!(prompt.contains("+second edit"), "{prompt}");
}

// ----- the end of the step -----

#[tokio::test]
async fn the_step_ends_with_the_last_answer_and_combines_them() {
    let f = Fixture::with_reviewers();
    let (run, _) = f.running(&PANEL).await;
    let both = found(3, "P1", "claude says");
    f.answers(&run, "claude", review(json!([both])))
        .await
        .unwrap();
    f.answers(&run, "agy", review(json!([]))).await.unwrap();
    assert_eq!(f.status(&run), R::Running);
    assert_eq!(f.detail(&run).combined, None, "one review is missing");
    let codex = json!([found(3, "P2", "codex says"), found(9, "P2", "minor")]);
    f.answers(&run, "codex", review(codex)).await.unwrap();
    assert_eq!(f.status(&run), R::Done);

    let combined = f.detail(&run).combined.unwrap();
    assert_eq!(combined.outcome, CombinedOutcome::Blocking);
    let raised: Vec<_> = combined.findings.iter().map(|f| &f.raised_by[..]).collect();
    assert_eq!(raised, [&["claude", "codex"][..], &["codex"][..]]);
    let evidence = &store::load(&f.db(), &run).unwrap().state.evidence["ask"];
    assert_eq!(evidence.outcome, "blocking");
    assert_eq!(evidence.commit.as_deref(), Some("c1"));
}

/// Two commits that git could not read may be two different ones.
#[tokio::test]
async fn reviews_of_an_unreadable_commit_are_not_combined() {
    let f = Fixture::with_reviewers();
    let (run, _) = f.running(&TWO).await;
    for bot in TWO {
        f.answers(&run, bot, review(json!([]))).await.unwrap();
    }
    assert!(f.detail(&run).combined.is_some());
    f.db()
        .execute_batch("UPDATE workflow_run_agents SET commit_sha = NULL, result_commit_sha = NULL")
        .unwrap();
    assert_eq!(f.detail(&run).combined, None);
}

/// The step's outcome comes from the engine, and the card's from `combine`.
#[test]
fn the_worst_outcome_is_the_combined_one() {
    use super::super::super::combine::{CombineOptions, ReviewerResult, combine};
    use super::super::super::format::Report;
    let reports: Vec<Value> = ["P0", "P1", "P2", "P3"]
        .into_iter()
        .map(|p| review(json!([found(1, p, p)])))
        .chain([review(json!([]))])
        .collect();
    for a in &reports {
        for b in &reports {
            let outcomes =
                [a, b].map(|r| report::check(AnswerFormat::Findings, Report::Findings, r).unwrap());
            let results = [("a", a), ("b", b)].map(|(name, report)| ReviewerResult {
                reviewer: name.into(),
                report: serde_json::from_value(report.clone()).unwrap(),
            });
            let options = CombineOptions {
                round: 1,
                blocking: None,
                previous: &[],
            };
            let clean = combine(&results, &options).outcome == CombinedOutcome::Clean;
            assert_eq!(outcomes == ["clean", "clean"], clean, "{a} {b}");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_answers_at_the_same_moment_settle_the_step_once() {
    for _ in 0..20 {
        let f = Fixture::with_reviewers();
        let (run, agents) = f.running(&TWO).await;
        let barrier = Arc::new(tokio::sync::Barrier::new(2));
        let answers = agents.iter().map(|agent| {
            let (e, s) = (f.executor.clone(), session(agent).to_string());
            let barrier = barrier.clone();
            tokio::spawn(async move {
                barrier.wait().await;
                e.submit_report(&s, &review(json!([]))).await
            })
        });
        for taken in futures::future::join_all(answers).await {
            assert_eq!(taken.unwrap(), Ok(()));
        }
        assert_eq!(f.status(&run), R::Done);
        let events = f.events(&run);
        let finished = |e: &&Event| matches!(e, Event::Finished { .. });
        assert_eq!(events.iter().filter(finished).count(), 2);
        assert!(f.agents(&run).iter().all(|a| a.status == A::Finished));
        let state = store::load(&f.db(), &run).unwrap().state;
        assert_eq!(state.evidence["ask"].agents.len(), 2, "an answer was lost");
        assert!(f.detail(&run).combined.is_some());
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_failures_at_the_same_moment_ask_the_owner_once() {
    for _ in 0..20 {
        let f = Fixture::with_reviewers();
        let (run, _) = f.running(&TWO).await;
        for bot in TWO {
            f.breaks(&run, bot).await;
        }
        let last = TWO.map(|bot| f.newest(&run, bot));
        let fails = last.map(|agent| {
            let (e, run) = (f.executor.clone(), run.clone());
            tokio::spawn(async move { e.fail(&run, &agent.action_id, reason::TURN_ERROR) })
        });
        for failed in futures::future::join_all(fails).await {
            failed.unwrap().unwrap();
        }
        assert_eq!(f.status(&run), R::NeedsOwner);
        assert_eq!(f.env.asked.lock().unwrap().len(), 1);
        assert_eq!(f.agents(&run).len(), 4, "a third try");
    }
}

// ----- retry and the owner -----

#[tokio::test]
async fn a_failed_agent_is_tried_once_more_and_then_the_owner_is_asked() {
    let f = Fixture::with_reviewers();
    let (run, _) = f.running(&PANEL).await;
    f.answers(&run, "claude", review(json!([]))).await.unwrap();
    f.answers(&run, "agy", review(json!([]))).await.unwrap();
    f.breaks(&run, "codex").await;
    assert_eq!(f.newest(&run, "codex").attempt, 2);
    assert_eq!(f.status(&run), R::Running);
    f.breaks(&run, "codex").await;

    assert_eq!(f.status(&run), R::NeedsOwner);
    assert_eq!(*f.env.asked.lock().unwrap(), [run.as_str()]);
    let detail = f.detail(&run);
    let question = detail.question.unwrap();
    let Why::AgentsFailed { agents } = question.problem.unwrap().why else {
        panic!("another problem");
    };
    assert_eq!(agents.keys().collect::<Vec<_>>(), ["codex"]);
    assert_eq!(detail.combined, None, "a missing review is not clean");
    let state = store::load(&f.db(), &run).unwrap().state;
    assert!(state.evidence.is_empty(), "the step has an outcome");

    // The question waits for the owner, also through passes and a restart.
    let mut f = f;
    f.restart();
    f.open_app().await;
    assert_eq!(f.host.calls(), []);
    assert_eq!(f.status(&run), R::NeedsOwner);
    assert_eq!(
        f.detail(&run).question.unwrap().action_id,
        question.action_id
    );

    // Again: everybody is asked anew, and an old question stays answered.
    let answer = |a: &str| {
        f.executor
            .answer_run_question(&run, &question.action_id, a)
            .unwrap()
    };
    assert!(matches!(
        answer("approve"),
        Applied::Ignored(Ignored::UnknownOutcome { .. })
    ));
    assert!(matches!(answer("retry"), Applied::Changed(_)));
    assert!(matches!(answer("stop"), Applied::Ignored(_)));
    f.executor.drive(Some(&run)).await;
    assert_eq!(f.sends().len(), 3);
    for bot in PANEL {
        f.answers(&run, bot, review(json!([]))).await.unwrap();
    }
    assert_eq!(f.status(&run), R::Done);
    let combined = f.detail(&run).combined.unwrap();
    assert_eq!(combined.outcome, CombinedOutcome::Clean);
}

#[tokio::test]
async fn the_owner_can_end_a_run_that_asks() {
    for stop_button in [false, true] {
        let f = Fixture::with_reviewers();
        let (run, _) = f.running(&TWO).await;
        let kept = review(json!([found(1, "P1", "kept")]));
        f.answers(&run, "claude", kept.clone()).await.unwrap();
        f.breaks(&run, "codex").await;
        assert!(f.db().workspaces_asking_owner().unwrap().is_empty());
        f.breaks(&run, "codex").await;
        // What the tray shows, for as long as the card asks.
        assert_eq!(f.db().workspaces_asking_owner().unwrap().len(), 1);
        if stop_button {
            f.executor.stop_run(&run).await.unwrap();
        } else {
            let question = f.detail(&run).question.unwrap();
            f.executor
                .answer_run_question(&run, &question.action_id, "stop")
                .unwrap();
            f.executor.drive(None).await;
        }
        assert_eq!(f.status(&run), R::Stopped);
        assert!(f.db().workspaces_asking_owner().unwrap().is_empty());
        assert!(store::open_actions(&f.db()).unwrap().is_empty());
        assert_eq!(f.newest(&run, "claude").report, Some(kept));
        assert_eq!(f.detail(&run).combined, None);
    }
}

/// A second invalid report ends the try in the middle of its turn.
#[tokio::test]
async fn a_retry_begins_after_the_old_session_stopped_and_ignores_its_answer() {
    let f = Fixture::with_reviewers();
    let (run, _) = f.running(&TWO).await;
    let old = f.newest(&run, "codex");
    f.answers(&run, "codex", json!("x")).await.unwrap_err();
    f.answers(&run, "codex", json!("x")).await.unwrap_err();
    let new = f.newest(&run, "codex");
    assert_eq!((new.attempt, new.status), (2, A::Running));
    assert_ne!(session(&old), session(&new));
    let calls = f.host.calls();
    let at = |found: &dyn Fn(&Call) -> bool| calls.iter().position(found).unwrap();
    let stopped = at(&|c| matches!(c, Call::Stop { session: s } if s == session(&old)));
    let sent = at(&|c| matches!(c, Call::Send { session: s, .. } if s == session(&new)));
    assert!(stopped < sent);

    let late = f
        .executor
        .submit_report(session(&old), &review(json!([])))
        .await;
    assert_eq!(late, Err(ReportError::NotWorking));
    // Nor does the end of the old turn count against the new try.
    f.turn_ends(session(&old)).await;
    assert_eq!(f.newest(&run, "codex").status, A::Running);
}

#[tokio::test]
async fn every_agent_out_of_time_ends_the_step() {
    let f = Fixture::with_reviewers();
    let (run, _) = f.running(&TWO).await;
    for days in 1..=2 {
        assert_eq!(f.status(&run), R::Running);
        let later = Utc::now() + chrono::Duration::days(days);
        f.executor.tick(later).await.unwrap();
        f.executor.drive(None).await;
    }
    assert_eq!(f.status(&run), R::NeedsOwner);
    let live = f.host.live.lock().unwrap().clone();
    assert!(live.values().all(|l| l.idle()), "{live:?}");
}

/// A bot on its own ends its run as before.
#[tokio::test]
async fn one_agent_gets_no_second_try() {
    let f = Fixture::with_reviewers();
    let (run, _) = f.running(&["codex"]).await;
    f.breaks(&run, "codex").await;
    assert_eq!((f.status(&run), f.agents(&run).len()), (R::Done, 1));
    assert_eq!(f.detail(&run).question, None);
}

// ----- a commit that moves -----

#[tokio::test]
async fn a_new_commit_begins_the_step_again_and_old_answers_are_not_combined() {
    let f = Fixture::with_reviewers();
    let (run, first) = f.running(&TWO).await;
    let old = review(json!([found(1, "P0", "about c1")]));
    f.answers(&run, "claude", old.clone()).await.unwrap();
    f.head(Some("c2"));
    f.answers(&run, "codex", old.clone()).await.unwrap();

    let agents = f.agents(&run);
    assert_eq!(agents.len(), 4);
    assert!(agents[..2].iter().all(|a| a.report == Some(old.clone())));
    for (agent, before) in agents[2..].iter().zip(&first) {
        assert_eq!((agent.round, agent.status), (2, A::Running));
        assert_eq!(agent.commit.as_deref(), Some("c2"));
        assert_ne!(session(agent), session(before));
        assert!(f.prompt_of(agent).contains("`c2`"));
    }
    assert_eq!(f.detail(&run).combined, None);
    for bot in TWO {
        f.answers(&run, bot, review(json!([]))).await.unwrap();
    }
    let combined = f.detail(&run).combined.unwrap();
    assert_eq!(combined.outcome, CombinedOutcome::Clean);
    assert_eq!(combined.findings, []);
}

/// Whoever is still at work on the old commit is stopped before the new round.
#[tokio::test]
async fn a_new_commit_stops_the_agents_at_work() {
    let f = Fixture::with_reviewers();
    let (run, first) = f.running(&TWO).await;
    f.head(Some("c2"));
    f.answers(&run, "claude", review(json!([]))).await.unwrap();
    let calls = f.host.calls();
    let stop = |a: &WorkflowRunAgent| {
        let wanted = Call::Stop {
            session: session(a).into(),
        };
        calls.iter().position(|c| *c == wanted).unwrap()
    };
    let third = calls
        .iter()
        .enumerate()
        .filter(|(_, c)| matches!(c, Call::Send { .. }))
        .nth(2)
        .unwrap()
        .0;
    assert!(first.iter().all(|a| stop(a) < third), "{calls:?}");
    let late = f
        .executor
        .submit_report(session(&first[1]), &review(json!([])))
        .await;
    assert_eq!(late, Err(ReportError::NotWorking));
}

#[tokio::test]
async fn a_commit_that_keeps_moving_ends_with_the_owner() {
    let f = Fixture::with_reviewers();
    let (run, _) = f.running(&TWO).await;
    for n in 0..=MAX_RECHECKS {
        assert_eq!(f.status(&run), R::Running, "{n}");
        f.answers(&run, "claude", review(json!([]))).await.unwrap();
        f.head(Some(&format!("moved-{n}")));
        f.answers(&run, "codex", review(json!([]))).await.unwrap();
    }
    assert_eq!(f.status(&run), R::NeedsOwner);
    let detail = f.detail(&run);
    let why = detail.question.unwrap().problem.unwrap().why;
    assert_eq!(why, Why::CommitKeptMoving);
    // Everybody answered in the last round, but not about one commit.
    assert_eq!(detail.combined, None);
}

/// The commit moves after the run was saved, and while the agents get their
/// tasks.
#[tokio::test]
async fn an_agent_is_never_sent_an_old_commit() {
    let f = Fixture::with_reviewers();
    let run = f.saved(&PANEL).await;
    f.head(Some("c2"));
    f.executor.drive(Some(&run)).await;
    let sends = f.sends();
    assert_eq!(sends.len(), 3);
    assert!(sends.iter().all(|s| s.1.contains("`c2`")));
    assert_eq!(f.created(), 3, "a tab for an old commit");
}

#[tokio::test]
async fn an_answer_is_not_taken_while_the_commit_is_unknown() {
    let f = Fixture::with_reviewers();
    let (run, _) = f.running(&TWO).await;
    f.head(None);
    let taken = f.answers(&run, "claude", review(json!([]))).await;
    assert!(matches!(taken, Err(ReportError::Failed(_))), "{taken:?}");
    assert_eq!(f.newest(&run, "claude").status, A::Running);
    f.head(Some("c1"));
    f.answers(&run, "claude", review(json!([]))).await.unwrap();
}

// ----- read-only -----

/// The definition says "read", and what is stored of one bot does not.
#[tokio::test]
async fn no_agent_of_a_step_begins_beside_one_that_edits_files() {
    let stored = [
        "json_set(bots_json, '$.codex.bot.permission', 'standard')",
        "json_set(bots_json, '$.codex.bot.permission', 'full')",
        "json_set(bots_json, '$.codex', 'damaged')",
    ];
    for bots in stored {
        let f = Fixture::with_reviewers();
        let run = f.saved(&PANEL).await;
        f.db()
            .execute_batch(&format!("UPDATE workflow_runs SET bots_json = {bots}"))
            .unwrap();
        f.executor.drive(Some(&run)).await;
        assert_eq!(f.host.calls(), [], "{bots}");
        assert_eq!(f.status(&run), R::NeedsOwner);
        let error = f.newest(&run, "claude").error.unwrap();
        assert_eq!(error, "not_read_only: codex");
    }
}

// ----- stopping and restarting -----

#[tokio::test]
async fn a_restart_keeps_the_answers_and_asks_only_the_others() {
    let mut f = Fixture::with_reviewers();
    let (run, _) = f.running(&PANEL).await;
    let kept = review(json!([found(1, "P1", "kept")]));
    f.answers(&run, "claude", kept.clone()).await.unwrap();
    f.restart();
    f.open_app().await;
    f.open_app().await;
    let mut asked: Vec<_> = f.sends().into_iter().map(|s| s.0).collect();
    let mut open = ["codex", "agy"].map(|b| session(&f.newest(&run, b)).to_string());
    asked.sort();
    open.sort();
    assert_eq!(asked, open);
    for bot in ["codex", "agy"] {
        f.answers(&run, bot, review(json!([]))).await.unwrap();
    }
    assert_eq!(f.status(&run), R::Done);
    assert_eq!(f.newest(&run, "claude").report, Some(kept));
    assert_eq!(f.detail(&run).combined.unwrap().findings.len(), 1);
}

#[tokio::test]
async fn stop_reaches_every_agent_also_a_retried_one() {
    let f = Fixture::with_reviewers();
    let (run, _) = f.running(&PANEL).await;
    f.breaks(&run, "codex").await;
    f.executor.stop_run(&run).await.unwrap();
    assert_eq!(f.status(&run), R::Stopped);
    let live = f.host.live.lock().unwrap().clone();
    assert_eq!(live.len(), 4);
    assert!(live.values().all(|l| l.idle()), "{live:?}");
}

/// Before this version a failed bot ended the run, with no retry.
#[tokio::test]
async fn a_run_an_earlier_version_saved_keeps_its_own_rules() {
    let mut f = Fixture::with_reviewers();
    let (run, _) = f.running(&TWO).await;
    f.db()
        .execute_batch(
            "UPDATE workflow_runs SET definition_json = json_remove(
                 json_set(definition_json, '$.defaults.failed', json('{\"retry\":0,\"then\":\"failed\"}')),
                 '$.steps.ask.combine')",
        )
        .unwrap();
    f.restart();
    f.open_app().await;
    f.breaks(&run, "codex").await;
    assert_eq!(f.newest(&run, "codex").attempt, 1);
    f.answers(&run, "claude", review(json!([]))).await.unwrap();
    assert_eq!(f.status(&run), R::Done);
    let detail = f.detail(&run);
    assert_eq!((detail.question, detail.combined), (None, None));
}
