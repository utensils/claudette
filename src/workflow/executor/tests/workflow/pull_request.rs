//! The step that opens a pull request: real git with a bare repository beside
//! it, and a provider that counts.

use std::collections::BTreeSet;

use super::*;
use crate::git::commit::GitProcess;
use crate::model::CodeTrust;
use crate::ops::changes::{PullRequestHost, create_pull_request_once};
use crate::scm::types::PullRequest;
use crate::scm::workspace_pr::NewPullRequest;
use crate::workflow::executor::detail::pull_request::{
    PullRequestPhase as Phase, PullRequestShown,
};
use crate::workflow::pull_request::fake::{Create, Fake};
use crate::workflow::pull_request::{OpenedPullRequest, Progress, Step, code};
use crate::workflow::workspace_turn::{EditorKind, InUse, TurnRefused, recorded_editor};

mod whole;

const BRANCH: &str = "claudette/ws";

/// The owner approves, and the pull request is opened.
fn approve_and_open() -> Workflow {
    let done = json!({"type": "end", "stage": "done"});
    workflow(
        "approve",
        json!({
            "approve": {"type": "gate", "stage": "awaiting_approval",
                        "on": {"approve": "open_pr", "stop": "done"}},
            "open_pr": {"type": "scm", "stage": "awaiting_approval",
                        "action": "create_pull_request", "on": {"created": "done"}},
            "done": done,
        }),
    )
}

impl Fixture {
    /// A branch with one commit to push.
    fn with_work() -> (Self, Arc<Fake>) {
        let f = Self::with_git();
        let fake = f.add_provider();
        f.commit_more("two\n");
        (f, fake)
    }

    fn commit_more(&self, text: &str) {
        self.write_file("app.txt", text);
        self.git(&["commit", "-am", "more"]);
    }

    /// A run whose approved pull request nobody has begun.
    async fn approved(&self) -> String {
        let run = self.start(&approve_and_open(), &cast()).await;
        self.owner_says(&run, "approve", None).await;
        run
    }

    fn hook(&self, name: &str, body: &str) {
        std::fs::create_dir_all(self.worktree().join(".git/hooks")).unwrap();
        self.script(&format!(".git/hooks/{name}"), body);
    }

    /// Where the branch is on the remote.
    pub(super) fn pushed(&self) -> Option<String> {
        let full = format!("refs/heads/{BRANCH}");
        let said = self.git(&["ls-remote", "origin", &full]);
        Some(said.split('\t').next()?.to_string()).filter(|sha| !sha.is_empty())
    }

    /// How the last step that opens one is shown.
    fn step_shown(&self, run: &str) -> PullRequestShown {
        let history = self.shown(run).history.into_iter();
        history.filter_map(|v| v.pull_request).next_back().unwrap()
    }

    /// Nothing holds the workspace's turn.
    async fn is_free(&self) {
        let free = || recorded_editor(&self.db(), "w1").unwrap().is_none();
        until("the turn", free).await;
        self.chat_turn().await.unwrap();
    }

    fn open_action(&self, run: &str) -> Action {
        store::pending_actions(&self.db(), run).unwrap().remove(0)
    }

    /// What the database says when the app was cut off at `step`.
    fn cut_off(&self, run: &str, step: Option<Step>) -> String {
        let me = self.executor.runtime.owner().clone();
        let (db, action) = (self.db(), self.open_action(run));
        store::claim_action(&db, run, &action.id, &me).unwrap();
        let me = me.to_string();
        assert!(db.note_workflow_pull_request(run, &action.id, &me).unwrap());
        if let Some(step) = step {
            let progress = Progress {
                commit: self.head_sha(),
                branch: BRANCH.into(),
                step,
            };
            let text = serde_json::to_string(&progress).unwrap();
            let saved = db.save_workflow_pull_request(run, &action.id, &text, Some(&me));
            assert!(saved.unwrap());
        }
        action.id
    }

    async fn quits(&self) {
        self.env.closing.store(true, Ordering::SeqCst);
        self.executor.turns().close();
        let quit = self.executor.end_commands_to_quit();
        let quit = tokio::time::timeout(Duration::from_secs(30), quit);
        quit.await.expect("the quit hangs");
    }

    /// Right after it was saved that the push begins.
    fn when_pushing(&self, act: impl FnOnce() + Send + 'static) {
        let env = self.env.clone();
        *self.env.on_command_env.lock().unwrap() = Some(Box::new(move || {
            *env.on_update.lock().unwrap() = Some(Box::new(act));
        }));
    }
}

/// Wait for `it`, but not for ever.
async fn soon<T>(it: impl Future<Output = T>) -> T {
    let limit = Duration::from_secs(60);
    tokio::time::timeout(limit, it)
        .await
        .expect("it never came")
}

fn no_pull_request(code: &str) -> Why {
    super::action::failed(&format!("no_pull_request: {code}"))
}

/// The screens word every reason, so they must know all of them.
#[test]
fn the_ui_knows_every_reason() {
    let types = Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ui/src/types/workflowRuns.ts");
    let types = std::fs::read_to_string(types).unwrap();
    let union = "type WorkflowPullRequestProblemCode =";
    let (_, after) = types.split_once(union).unwrap();
    let (known, _) = after.split_once(';').unwrap();
    let known: BTreeSet<&str> = known.split('"').skip(1).step_by(2).collect();
    assert_eq!(known, BTreeSet::from(code::ALL));
}

// ----- one pull request -----

#[tokio::test]
async fn the_approved_commit_is_pushed_and_gets_one_pull_request() {
    let (f, fake) = Fixture::with_work();
    f.hook(
        "pre-push",
        "echo \"$CLAUDETTE_WORKSPACE_NAME\" > \"$T/hook\"\n",
    );
    let run = f.start(&approve_and_open(), &cast()).await;
    f.executor.drive(Some(&run)).await;
    assert_eq!((f.pushed(), f.shown(&run).pull_request), (None, None));
    f.owner_says(&run, "approve", None).await;
    f.executor.drive(Some(&run)).await;
    f.is_over(&run).await;

    let commit = f.head_sha();
    assert_eq!(f.pushed().as_ref(), Some(&commit));
    assert_eq!((fake.creates(), fake.open()), (1, 1));
    // The app sees the branch on the remote, and looks at the pull request.
    assert_eq!(
        f.git(&["rev-parse", "--abbrev-ref", "@{u}"]),
        format!("origin/{BRANCH}")
    );
    assert_eq!(*f.env.pull_requests.lock().unwrap(), ["w1"]);
    // A hook runs in the workspace's environment.
    assert_eq!(f.note("hook"), "ws\n");

    let opened = OpenedPullRequest {
        number: 1,
        url: "https://example.test/1".into(),
        commit,
        created: true,
    };
    assert_eq!(f.shown(&run).pull_request.as_ref(), Some(&opened));
    let shown = PullRequestShown {
        phase: Phase::Created,
        branch: Some(BRANCH.into()),
        pull_request: Some(opened),
        problem: None,
    };
    assert_eq!(f.step_shown(&run), shown);
    f.is_free().await;
}

#[tokio::test]
async fn one_that_is_open_at_the_commit_is_used() {
    let (f, fake) = Fixture::with_work();
    f.git(&["push", "origin", BRANCH]);
    fake.add(None, "open", Some(false));
    let run = f.approved().await;
    f.executor.drive(Some(&run)).await;
    f.is_over(&run).await;
    assert_eq!(fake.creates(), 0);
    let opened = f.shown(&run).pull_request.unwrap();
    assert_eq!((opened.number, opened.created), (1, false));
}

#[tokio::test]
async fn passes_at_once_open_one() {
    let (f, fake) = Fixture::with_work();
    f.hook("pre-push", "echo x >> \"$T/pushes\"\n");
    let run = f.approved().await;
    let many = (0..5).map(|_| f.executor.drive(Some(&run)));
    futures::future::join_all(many).await;
    f.executor.tick(Utc::now()).await.unwrap();
    f.executor.drive(None).await;
    f.is_over(&run).await;
    assert_eq!((fake.creates(), fake.open()), (1, 1));
    assert_eq!(f.note("pushes"), "x\n");
}

/// A paired phone that opens one for the workspace at the same time.
struct Phone {
    fake: Arc<Fake>,
    begun: tokio::sync::Notify,
    may_go_on: tokio::sync::Notify,
}

impl PullRequestHost for Phone {
    async fn current_pull_request(&self, _: &str) -> Result<Option<PullRequest>, String> {
        self.begun.notify_one();
        self.may_go_on.notified().await;
        Ok(None)
    }

    async fn open_pull_request(
        &self,
        _: &str,
        new: &NewPullRequest,
    ) -> Result<PullRequest, String> {
        let number = self.fake.add(None, "open", Some(false));
        let made = json!({
            "number": number, "title": new.title, "url": "https://example.test/1",
            "author": "a", "branch": BRANCH, "base": "main", "draft": false, "state": "open",
        });
        Ok(serde_json::from_value(made).unwrap())
    }
}

#[tokio::test]
async fn the_apps_other_pull_requests_go_through_the_same_gate() {
    let (f, fake) = Fixture::with_work();
    f.git(&["push", "origin", BRANCH]);
    let run = f.approved().await;
    let phone = Phone {
        fake: fake.clone(),
        begun: Default::default(),
        may_go_on: Default::default(),
    };
    let workspace = crate::ops::changes::active_workspace(&f.db(), "w1").unwrap();
    let new = NewPullRequest {
        title: "t".into(),
        body: String::new(),
        base: "main".into(),
        draft: false,
    };
    let runtime = &f.executor.runtime;
    let gates = runtime.pull_request_gates();
    let opens = create_pull_request_once(&phone, gates, &workspace, &new);
    let meanwhile = async {
        soon(phone.begun.notified()).await;
        f.executor.drive(Some(&run)).await;
        until("the push", || f.step_shown(&run).phase == Phase::Pushed).await;
        // Long enough to open one, if it did not wait.
        tokio::time::sleep(Duration::from_millis(300)).await;
        phone.may_go_on.notify_one();
    };
    let (made, ()) = soon(async { tokio::join!(opens, meanwhile) }).await;
    assert!(made.unwrap().created);
    f.is_over(&run).await;
    assert_eq!((fake.creates(), fake.open()), (0, 1));
}

// ----- the workspace's turn -----

#[tokio::test]
async fn nobody_else_works_while_it_pushes() {
    let (f, fake) = Fixture::with_work();
    f.hook(
        "pre-push",
        "echo x > \"$T/began\"\nwhile [ -d \"$T\" ] && [ ! -e \"$T/go\" ]; do sleep 0.05; done\n",
    );
    let run = f.approved().await;
    f.executor.drive(Some(&run)).await;
    until("the push", || f.note("began") == "x\n").await;
    let refused = f.chat_turn().await.unwrap_err();
    assert_eq!(
        refused,
        TurnRefused::PullRequest {
            step: "open_pr".into()
        }
    );
    assert!(refused.to_string().starts_with("workspace_busy:"));
    let editor = recorded_editor(&f.db(), "w1").unwrap().unwrap();
    assert_eq!(
        (editor.kind, &editor.run_id),
        (EditorKind::PullRequest, &run)
    );
    assert_eq!(f.step_shown(&run).phase, Phase::Pushing);
    f.go();
    f.is_over(&run).await;
    f.is_free().await;
    assert_eq!(fake.creates(), 1);
}

#[tokio::test]
async fn it_waits_for_whoever_works() {
    let (mut f, fake) = Fixture::with_work();
    let busy = crate::agent_host::SessionLiveness {
        busy: true,
        ..Default::default()
    };
    f.host.set_live(&f.chat, busy);
    let run = f.approved().await;
    f.executor.drive(Some(&run)).await;
    let waits = f.db().get_workflow_run(&run).unwrap().unwrap().waiting_for;
    assert_eq!(waits, Some(format!("chat:{}", f.chat)));
    assert_eq!(f.pushed(), None);
    f.restart();
    f.open_app().await;
    f.is_over(&run).await;
    assert_eq!(fake.creates(), 1);
}

// ----- only what is approved now -----

/// Trust and the approval are the owner's to take back until the last moment.
#[tokio::test]
async fn what_allows_the_push_is_read_again_right_before_it() {
    let untrust = "UPDATE workspaces SET code_trust = 'untrusted'";
    let outdate = "UPDATE workflow_runs SET state_json = json_set(state_json, '$.decision', NULL)";
    let other = "UPDATE workflow_runs SET state_json =
                     json_set(state_json, '$.decision.commit', 'another')";
    for (sql, code) in [
        (untrust, code::WORKSPACE_NOT_TRUSTED),
        (outdate, code::APPROVAL_OUTDATED),
        (other, code::APPROVAL_OUTDATED),
    ] {
        let (f, fake) = Fixture::with_work();
        let run = f.approved().await;
        let path = f.path.clone();
        f.when_pushing(move || {
            let db = Database::open(&path).unwrap();
            db.execute_batch(sql).unwrap();
        });
        f.executor.drive(Some(&run)).await;
        assert_eq!(f.asks(&run).await, no_pull_request(code));
        assert_eq!((f.pushed(), fake.creates()), (None, 0), "{code}");
        // The others changed a state that no event leads to, so it is not shown.
        if sql == untrust {
            assert_eq!(f.step_shown(&run).problem.unwrap().code, code);
        }
    }
}

/// Nobody is asked what to do about it: the new commit needs their approval.
#[tokio::test]
async fn a_branch_that_moved_goes_back_to_the_approval() {
    let (f, fake) = Fixture::with_work();
    let run = f.approved().await;
    let repo = f.worktree();
    f.when_pushing(move || {
        std::fs::write(repo.join("app.txt"), "three\n").unwrap();
        git(&repo, &["commit", "-am", "three"]);
    });
    f.executor.drive(Some(&run)).await;
    let gate = || matches!(f.position(&run), Position::Gate { .. });
    until("the gate", gate).await;
    assert_eq!((f.pushed(), fake.creates()), (None, 0));
    f.is_free().await;
    // The visit before does not look as if it still pushed.
    let moved = f.step_shown(&run).problem.unwrap();
    assert_eq!(
        (moved.code.as_str(), moved.may_be_open),
        (code::BRANCH_MOVED, false)
    );
    f.owner_says(&run, "approve", None).await;
    f.executor.drive(Some(&run)).await;
    f.is_over(&run).await;
    assert_eq!(f.pushed(), Some(f.head_sha()));
    assert_eq!((fake.creates(), fake.open()), (1, 1));
}

// ----- no result -----

#[tokio::test]
async fn a_refused_push_asks_the_owner_with_gits_words() {
    let (f, fake) = Fixture::with_work();
    f.hook("pre-push", "echo 'no pushes on a friday' >&2\nexit 1\n");
    let run = f.approved().await;
    f.executor.drive(Some(&run)).await;
    assert_eq!(f.asks(&run).await, no_pull_request(code::PUSH_FAILED));
    let problem = f.step_shown(&run).problem.unwrap();
    assert!(
        problem.text.contains("no pushes on a friday"),
        "{problem:?}"
    );
    assert!(!problem.may_be_open);
    // Bots may be told of the state, and it holds no words of a program.
    let state = store::load(&f.db(), &run).unwrap().state;
    assert!(!serde_json::to_string(&state).unwrap().contains("friday"));
    assert_eq!((f.pushed(), fake.creates()), (None, 0));
    f.is_free().await;

    std::fs::remove_file(f.worktree().join(".git/hooks/pre-push")).unwrap();
    f.owner_says(&run, "retry", None).await;
    f.executor.drive(Some(&run)).await;
    f.is_over(&run).await;
    assert_eq!(fake.creates(), 1);
}

/// Also after the owner's `retry`, nothing is opened before the provider was
/// looked at again, for as long as it may be behind.
#[tokio::test]
async fn after_a_lost_answer_a_retry_looks_first() {
    let (f, fake) = Fixture::with_work();
    *fake.create.lock().unwrap() = Create::Fails;
    let run = f.approved().await;
    f.executor.drive(Some(&run)).await;
    assert_eq!(f.asks(&run).await, no_pull_request(code::MAY_BE_OPEN));
    let shown = f.step_shown(&run);
    assert_eq!(shown.phase, Phase::Creating);
    assert!(shown.problem.unwrap().may_be_open);
    assert_eq!(f.env.pull_requests.lock().unwrap().len(), 1);

    // It was opened after all, and one more look does not show it yet.
    fake.add(None, "open", Some(false));
    fake.lists_fail.store(1, Ordering::SeqCst);
    *fake.create.lock().unwrap() = Create::Answers;
    f.owner_says(&run, "retry", None).await;
    f.executor.drive(Some(&run)).await;
    f.is_over(&run).await;
    assert_eq!((fake.creates(), fake.open()), (1, 1));
    assert!(!f.shown(&run).pull_request.unwrap().created);
}

/// A retry that got nowhere does not forget what the try before it may have
/// left, and says so too.
#[tokio::test]
async fn a_retry_that_got_nowhere_still_says_that_one_may_be_open() {
    let (f, fake) = Fixture::with_work();
    *fake.create.lock().unwrap() = Create::Fails;
    let run = f.approved().await;
    f.executor.drive(Some(&run)).await;
    assert_eq!(f.asks(&run).await, no_pull_request(code::MAY_BE_OPEN));
    *fake.create.lock().unwrap() = Create::Answers;

    f.pick_provider("gone");
    let lists = fake.lists.load(Ordering::SeqCst);
    f.owner_says(&run, "retry", None).await;
    f.executor.drive(Some(&run)).await;
    assert_eq!(f.asks(&run).await, no_pull_request(code::NO_PROVIDER));
    assert_eq!(fake.lists.load(Ordering::SeqCst), lists);
    let problem = f.step_shown(&run).problem.unwrap();
    assert!(problem.may_be_open, "{problem:?}");

    // It shows only the second time somebody looks.
    f.pick_provider("fake");
    fake.add(None, "open", Some(false));
    fake.lists_fail.store(1, Ordering::SeqCst);
    f.owner_says(&run, "retry", None).await;
    f.executor.drive(Some(&run)).await;
    f.is_over(&run).await;
    assert_eq!((fake.creates(), fake.open()), (1, 1));
}

/// The app was cut off while one was opened, and then nobody can look: an agent
/// it cannot end has the workspace, or the run is stopped.
#[tokio::test]
async fn the_owner_hears_that_one_may_be_open_also_when_nobody_looks() {
    for stopped in [false, true] {
        let (mut f, fake) = Fixture::with_work();
        let run = f.approved().await;
        f.cut_off(&run, Some(Step::Creating));
        if stopped {
            f.executor.apply(&run, &Event::Stop, None).unwrap();
        }
        assert_eq!(f.step_shown(&run).problem, None);
        f.restart();
        let busy = crate::agent_host::SessionLiveness {
            background: true,
            ..Default::default()
        };
        f.host.set_live(&f.chat, busy);
        f.open_app().await;
        let shown = f.step_shown(&run);
        let problem = shown.problem.expect("it says so");
        assert_eq!(
            (shown.phase, problem.code.as_str(), problem.may_be_open),
            (Phase::Creating, code::MAY_BE_OPEN, true)
        );
        assert_eq!(fake.lists.load(Ordering::SeqCst), 0);
        if stopped {
            continue;
        }
        // Once it can, it goes on and finds out.
        f.git(&["push", "origin", BRANCH]);
        fake.add(None, "open", Some(false));
        f.host.set_live(&f.chat, Default::default());
        f.executor.drive(Some(&run)).await;
        f.is_over(&run).await;
        assert_eq!(f.step_shown(&run).problem, None);
        assert_eq!(fake.creates(), 0);
    }
}

#[tokio::test]
async fn a_provider_that_says_no_has_opened_nothing() {
    let (f, fake) = Fixture::with_work();
    *fake.create.lock().unwrap() = Create::Refuses;
    let run = f.approved().await;
    f.executor.drive(Some(&run)).await;
    assert_eq!(f.asks(&run).await, no_pull_request(code::PROVIDER_REFUSED));
    let problem = f.step_shown(&run).problem.unwrap();
    assert!(problem.text.contains("No commits between"), "{problem:?}");
    assert!(!problem.may_be_open);
    assert_eq!(fake.creates(), 1);
}

/// The step is the workflow's own to allow, and no answer of the owner is
/// needed or looked for.
#[tokio::test]
async fn a_step_that_needs_no_approval_opens_one_by_itself() {
    let (f, fake) = Fixture::with_work();
    let done = json!({"type": "end", "stage": "done"});
    let alone = workflow(
        "open_pr",
        json!({
            "open_pr": {"type": "scm", "stage": "awaiting_approval", "needs_approval": false,
                        "action": "create_pull_request", "on": {"created": "done"}},
            "done": done,
        }),
    );
    let run = f.start(&alone, &cast()).await;
    f.executor.drive(Some(&run)).await;
    f.is_over(&run).await;
    assert_eq!(f.status(&run), R::Done);
    assert_eq!(f.pushed(), Some(f.head_sha()));
    assert_eq!((fake.creates(), fake.open()), (1, 1));
}

#[tokio::test]
async fn without_a_provider_nothing_is_pushed() {
    let (f, fake) = Fixture::with_work();
    f.pick_provider("gone");
    let run = f.approved().await;
    f.executor.drive(Some(&run)).await;
    assert_eq!(f.asks(&run).await, no_pull_request(code::NO_PROVIDER));
    assert_eq!((f.pushed(), fake.creates()), (None, 0));
}

// ----- stopping -----

/// The stop returns when the push is gone, and nobody gets the workspace
/// before.
#[tokio::test]
async fn stopping_the_run_ends_the_push() {
    let (f, fake) = Fixture::with_work();
    f.hook(
        "pre-push",
        "trap '' TERM HUP INT\necho $$ > \"$T/began\"\nwhile [ -d \"$T\" ]; do sleep 0.05; done\n",
    );
    let run = f.approved().await;
    f.executor.drive(Some(&run)).await;
    until("the push", || f.note("began").ends_with('\n')).await;
    let hook: u32 = f.note("began").trim().parse().unwrap();
    let stopping = tokio::spawn({
        let (executor, run) = (f.executor.clone(), run.clone());
        async move { executor.stop_run(&run).await.unwrap() }
    });
    until("the stop", || f.status(&run) == R::Stopped).await;
    let refused = f.chat_turn().await;
    assert!(
        matches!(refused, Err(TurnRefused::PullRequest { .. })),
        "{refused:?}"
    );
    let closed = f.executor.turns();
    let closed = closed.close_if_idle(&f.path, "w1", async { Ok(()) }).await;
    assert_eq!(closed.unwrap_err(), InUse::Run(run.clone()));
    stopping.await.unwrap();
    let running = crate::process_tree::running().unwrap();
    assert!(!running.iter().any(|p| p.pid == hook));
    assert_eq!((f.pushed(), fake.creates()), (None, 0));
    f.is_free().await;
}

/// Nobody can see the run any more, so it ends, and its push with it.
#[tokio::test]
async fn closing_the_chat_ends_the_push() {
    let (f, fake) = Fixture::with_work();
    f.hook(
        "pre-push",
        "echo $$ > \"$T/began\"\nwhile [ -d \"$T\" ]; do sleep 0.05; done\n",
    );
    let run = f.approved().await;
    f.executor.drive(Some(&run)).await;
    until("the push", || f.note("began").ends_with('\n')).await;
    let hook: u32 = f.note("began").trim().parse().unwrap();
    f.db().archive_chat_session_only(&f.chat).unwrap();
    f.executor.tick(Utc::now()).await.unwrap();
    assert_eq!(f.status(&run), R::Stopped);
    f.executor.wait_for_commands("w1").await;
    let running = crate::process_tree::running().unwrap();
    assert!(!running.iter().any(|p| p.pid == hook));
    assert_eq!((f.pushed(), fake.creates()), (None, 0));
    assert!(recorded_editor(&f.db(), "w1").unwrap().is_none());
}

/// A moment before the push, when nobody looks whether the run goes on.
#[tokio::test]
async fn a_run_that_is_stopped_right_before_the_push_pushes_nothing() {
    let (f, fake) = Fixture::with_work();
    let run = f.approved().await;
    let (executor, stopped) = (f.executor.clone(), run.clone());
    f.when_pushing(move || {
        executor.apply(&stopped, &Event::Stop, None).unwrap();
    });
    f.executor.drive(Some(&run)).await;
    until("the stop", || f.status(&run) == R::Stopped).await;
    f.executor.wait_for_commands("w1").await;
    assert_eq!((f.pushed(), fake.creates()), (None, 0));
    f.is_free().await;
}

/// It cannot be taken back, so the stop waits for its number.
#[tokio::test]
async fn a_pull_request_that_is_opened_during_a_stop_is_shown() {
    let (f, fake) = Fixture::with_work();
    *fake.create.lock().unwrap() = Create::AnswersLate(0);
    let run = f.approved().await;
    f.executor.drive(Some(&run)).await;
    soon(fake.hangs.notified()).await;
    f.executor.stop_run(&run).await.unwrap();
    assert_eq!(f.status(&run), R::Stopped);
    assert_eq!(f.shown(&run).pull_request.unwrap().number, 1);
    assert_eq!(f.step_shown(&run).phase, Phase::Created);
    assert_eq!((fake.creates(), fake.open()), (1, 1));
    f.is_free().await;
}

#[tokio::test]
async fn a_workspace_that_is_deleted_waits_for_the_push() {
    let (f, _) = Fixture::with_work();
    f.hook(
        "pre-push",
        "echo $$ > \"$T/began\"\nwhile [ -d \"$T\" ]; do sleep 0.05; done\n",
    );
    let run = f.approved().await;
    f.executor.drive(Some(&run)).await;
    until("the push", || f.note("began").ends_with('\n')).await;
    let hook: u32 = f.note("began").trim().parse().unwrap();
    f.executor.settle_workspace_runs("w1").unwrap();
    f.db().delete_workspace("w1").unwrap();
    f.executor.wait_for_commands("w1").await;
    let running = crate::process_tree::running().unwrap();
    assert!(!running.iter().any(|p| p.pid == hook));
}

// ----- after a quit or a crash -----

#[tokio::test]
async fn a_quit_during_the_push_goes_on_at_the_next_launch() {
    let (mut f, fake) = Fixture::with_work();
    f.hook(
        "pre-push",
        "echo $$ >> \"$T/began\"\nwhile [ -d \"$T\" ] && [ ! -e \"$T/go\" ]; do sleep 0.05; done\n",
    );
    let run = f.approved().await;
    f.executor.drive(Some(&run)).await;
    until("the push", || f.note("began").ends_with('\n')).await;
    f.quits().await;
    assert_eq!((f.status(&run), f.pushed()), (R::Running, None));
    f.go();
    f.restart();
    f.open_app().await;
    f.is_over(&run).await;
    assert_eq!((fake.creates(), fake.open()), (1, 1));
    f.is_free().await;
}

/// What the quit cuts off is no answer, and nobody is asked about it.
#[tokio::test]
async fn a_quit_while_it_looks_for_one_asks_nobody() {
    let (mut f, fake) = Fixture::with_work();
    let run = f.approved().await;
    f.cut_off(&run, Some(Step::Creating));
    f.git(&["push", "origin", BRANCH]);
    fake.add(None, "open", Some(false));
    fake.list_hangs.store(true, Ordering::SeqCst);
    f.restart();
    f.open_app().await;
    soon(fake.hangs.notified()).await;
    f.quits().await;
    assert_eq!(f.status(&run), R::Running);
    fake.list_hangs.store(false, Ordering::SeqCst);
    f.restart();
    f.open_app().await;
    f.is_over(&run).await;
    assert_eq!((fake.creates(), fake.open()), (0, 1));
}

/// Each saved step, and what can be true of the world then. Every one goes on
/// by itself to one pull request.
#[tokio::test]
async fn a_restart_at_any_step_ends_in_one_pull_request() {
    let opened = |commit: String| Step::Created {
        pull_request: OpenedPullRequest {
            number: 1,
            url: "https://example.test/1".into(),
            commit,
            created: true,
        },
    };
    type At = fn(String) -> Option<Step>;
    let pushing: At = |_| Some(Step::Pushing { process: None });
    // The last saved step, whether the remote has the commit, whether there is
    // a pull request, and how many the provider is asked to open after.
    for (name, step, on_remote, open, creates) in [
        ("nothing", (|_| None) as At, false, false, 1),
        ("before the push", pushing, false, false, 1),
        ("after the push", pushing, true, false, 1),
        ("pushed", |_| Some(Step::Pushed), true, false, 1),
        (
            "before the create",
            |_| Some(Step::Creating),
            true,
            false,
            1,
        ),
        ("after the create", |_| Some(Step::Creating), true, true, 0),
    ] {
        let (mut f, fake) = Fixture::with_work();
        let run = f.approved().await;
        f.cut_off(&run, step(f.head_sha()));
        if on_remote {
            f.git(&["push", "origin", BRANCH]);
        }
        if open {
            fake.add(None, "open", Some(false));
        }
        f.restart();
        f.open_app().await;
        f.is_over(&run).await;
        assert_eq!((fake.creates(), fake.open()), (creates, 1), "{name}");
        assert_eq!(f.pushed(), Some(f.head_sha()), "{name}");
        assert_eq!(f.shown(&run).pull_request.unwrap().number, 1, "{name}");
        f.is_free().await;
    }

    // Its number is known, and only its commit is read.
    let (mut f, fake) = Fixture::with_work();
    let run = f.approved().await;
    let Step::Created { pull_request } = opened(f.head_sha()) else {
        unreachable!()
    };
    f.cut_off(&run, Some(Step::Opened { pull_request }));
    let shown = f.step_shown(&run);
    assert_eq!(shown.phase, Phase::Creating);
    assert_eq!(shown.pull_request.unwrap().number, 1);
    f.git(&["push", "origin", BRANCH]);
    fake.add(None, "open", Some(false));
    f.restart();
    f.open_app().await;
    f.is_over(&run).await;
    assert!(f.shown(&run).pull_request.unwrap().created);
    assert_eq!(*fake.log.lock().unwrap(), [""; 0]);

    // All of it is known, so nobody is asked.
    let (mut f, fake) = Fixture::with_work();
    let run = f.approved().await;
    f.cut_off(&run, Some(opened(f.head_sha())));
    f.restart();
    f.open_app().await;
    f.is_over(&run).await;
    assert_eq!(f.shown(&run).pull_request.unwrap().number, 1);
    assert_eq!(*fake.log.lock().unwrap(), [""; 0]);
}

/// A git that pushes, which only ends when it is killed.
fn leftover() -> (Killed, GitProcess) {
    let mut cmd = crate::process::std_command("perl");
    cmd.args(["-e", "use POSIX; POSIX::setsid(); sleep 300"]);
    let child = Killed(cmd.spawn().unwrap());
    let pid = child.0.id();
    let started = crate::process_tree::start_id(pid).unwrap();
    (child, GitProcess { pid, started })
}

/// A run that ended while its app was gone. What it left pushes no more, and
/// until that is so the workspace is not free.
#[tokio::test]
async fn a_push_that_outlived_its_run_is_ended() {
    let (mut f, fake) = Fixture::with_work();
    let run = f.approved().await;
    let (mut left, process) = leftover();
    let process = Some(process);
    f.cut_off(&run, Some(Step::Pushing { process }));
    f.executor.apply(&run, &Event::Stop, None).unwrap();
    f.restart();
    let refused = f.chat_turn().await;
    assert!(
        matches!(refused, Err(TurnRefused::PullRequest { .. })),
        "{refused:?}"
    );
    assert!(left.runs());
    f.executor.tick(Utc::now()).await.unwrap();
    assert!(!left.runs());
    f.is_free().await;
    assert_eq!((f.pushed(), fake.creates()), (None, 0));
}

/// A pass that only looks for what nobody needs leaves one alone that will go
/// on, and its workspace is not free meanwhile.
#[tokio::test]
async fn a_push_that_will_go_on_keeps_the_workspace() {
    let (mut f, fake) = Fixture::with_work();
    let run = f.approved().await;
    let (mut left, process) = leftover();
    let process = Some(process);
    f.cut_off(&run, Some(Step::Pushing { process }));
    f.restart();
    f.executor.tick(Utc::now()).await.unwrap();
    let refused = f.chat_turn().await;
    assert!(
        matches!(refused, Err(TurnRefused::PullRequest { .. })),
        "{refused:?}"
    );
    assert!(left.runs());
    f.executor.drive(Some(&run)).await;
    f.is_over(&run).await;
    assert!(!left.runs());
    assert_eq!((fake.creates(), fake.open()), (1, 1));
}

/// Another Claudette on the same database looks after its own.
#[tokio::test]
async fn a_push_of_another_app_that_runs_is_left_to_it() {
    let (f, _) = Fixture::with_work();
    let run = f.approved().await;
    let (mut left, process) = leftover();
    let process = Some(process);
    f.cut_off(&run, Some(Step::Pushing { process }));
    f.claimed_by(&store::ClaimOwner::new().to_string());
    f.executor.apply(&run, &Event::Stop, None).unwrap();
    f.executor.tick(Utc::now()).await.unwrap();
    assert!(left.runs());
    assert!(f.chat_turn().await.is_err());
    f.claimed_by(DEAD_OWNER);
    f.executor.tick(Utc::now()).await.unwrap();
    assert!(!left.runs());
    f.is_free().await;
}

struct Killed(std::process::Child);

impl Killed {
    fn runs(&mut self) -> bool {
        self.0.try_wait().unwrap().is_none()
    }
}

impl Drop for Killed {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

// ----- trust -----

#[tokio::test]
async fn trust_that_is_taken_back_ends_the_push() {
    let (f, fake) = Fixture::with_work();
    f.hook(
        "pre-push",
        "echo x > \"$T/began\"\nwhile [ -d \"$T\" ]; do sleep 0.05; done\n",
    );
    let run = f.approved().await;
    f.executor.drive(Some(&run)).await;
    until("the push", || f.note("began") == "x\n").await;
    f.set_trust(CodeTrust::Untrusted);
    let why = no_pull_request(code::WORKSPACE_NOT_TRUSTED);
    assert_eq!(f.asks(&run).await, why);
    let problem = f.step_shown(&run).problem.unwrap();
    assert_eq!(problem.code, code::WORKSPACE_NOT_TRUSTED);
    assert_eq!((f.pushed(), fake.creates()), (None, 0));
}
