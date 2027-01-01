//! The executor against a real database file and a host that logs its calls.
//! A "restart" is a second executor with a fresh runtime on the same file.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use serde_json::json;

use super::*;
use crate::agent_host::BackendCheck;
use crate::agent_host::fake::{Call, FakeAgentHost, Op};
use crate::bots::test_support::{add_app_bot, approve};
use crate::bots::{AnswerFormat, Bot, BotPicture};
use crate::db::test_support::{make_chat_msg, make_repo, make_workspace};
use crate::factory::orchestration::{
    BOT_APPROVAL_REFUSED, SessionFactoryInfo, review_approval_refusal, send_level,
};
use crate::model::workflow::{WorkflowAgentStatus as A, WorkflowRunStatus as R};
use crate::model::{ChatRole, PromptSource};
use crate::scm::workspace_pr::ScmOperations;
use crate::workflow::pull_request::fake::Fake;

mod ending;
mod prompt;
mod routing;
mod step;
mod trust;
mod turns;
mod workflow;

struct TestEnv {
    plugins: Mutex<Arc<PluginRegistry>>,
    updated: Mutex<Vec<String>>,
    /// Runs once, at the next update of a run.
    on_update: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    closing: AtomicBool,
    turns: Mutex<Vec<String>>,
    /// The database [`WorkflowEnv::wake`] writes to.
    db_path: Mutex<PathBuf>,
    asked: Mutex<Vec<String>>,
    command_env: Mutex<ResolvedEnv>,
    /// Runs once, while the environment of a command is made.
    on_command_env: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// Runs once, just before a bot is sent its next message.
    on_send: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    on_wake: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    /// Making that environment does not end while this is set.
    slow_command_env: AtomicBool,
    /// The provider. Like a real one it survives a restart.
    scm: Mutex<Option<Arc<Fake>>>,
    scm_calls: Arc<Semaphore>,
    /// Each time the app was told to look at a workspace's pull request.
    pull_requests: Mutex<Vec<String>>,
    /// Each runs once, the last one when somebody next asks whether the app
    /// quits.
    on_closing: Mutex<Vec<Box<dyn FnOnce() + Send>>>,
}

impl Default for TestEnv {
    fn default() -> Self {
        Self {
            // No plugins: the folder does not exist.
            plugins: Mutex::new(Arc::new(PluginRegistry::discover(Path::new("")))),
            updated: Mutex::default(),
            on_update: Mutex::default(),
            closing: AtomicBool::default(),
            turns: Mutex::default(),
            db_path: Mutex::default(),
            asked: Mutex::default(),
            command_env: Mutex::default(),
            on_command_env: Mutex::default(),
            on_send: Mutex::default(),
            on_wake: Mutex::default(),
            slow_command_env: AtomicBool::default(),
            scm: Mutex::default(),
            scm_calls: Arc::new(Semaphore::new(4)),
            pull_requests: Mutex::default(),
            on_closing: Mutex::default(),
        }
    }
}

#[async_trait::async_trait]
impl WorkflowEnv for TestEnv {
    fn run_updated(&self, run_id: &str) {
        self.updated.lock().unwrap().push(run_id.into());
        let once = self.on_update.lock().unwrap().take();
        if let Some(once) = once {
            once();
        }
    }
    fn needs_owner(&self, run_id: &str) {
        self.asked.lock().unwrap().push(run_id.into());
    }
    fn bind_selection(&self, _: &str, _: &SendSpec) {
        let once = self.on_send.lock().unwrap().take();
        if let Some(once) = once {
            once();
        }
    }
    fn lacks_slash_commands(&self, _: &RecipeAgent) -> bool {
        false
    }
    fn turn_changed(&self, workspace_id: &str) {
        self.turns.lock().unwrap().push(workspace_id.into());
    }
    async fn wake(&self, workspace_id: &str) -> Result<(), String> {
        let db = Database::open(&self.db_path.lock().unwrap()).unwrap();
        db.set_workspace_sleeping(workspace_id, false).unwrap();
        let once = self.on_wake.lock().unwrap().take();
        if let Some(once) = once {
            once();
        }
        Ok(())
    }
    fn closing(&self) -> bool {
        let once = self.on_closing.lock().unwrap().pop();
        if let Some(once) = once {
            once();
        }
        self.closing.load(Ordering::SeqCst)
    }
    async fn plugins(&self) -> Arc<PluginRegistry> {
        self.plugins.lock().unwrap().clone()
    }
    async fn command_env(&self, _: &Workspace, _: &str) -> ResolvedEnv {
        let once = self.on_command_env.lock().unwrap().take();
        if let Some(once) = once {
            once();
        }
        while self.slow_command_env.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        self.command_env.lock().unwrap().clone()
    }
    async fn call_scm(
        &self,
        provider: &str,
        operation: &str,
        args: Value,
        workspace: WorkspaceInfo,
    ) -> Result<Value, PluginError> {
        let scm = self.scm.lock().unwrap().clone();
        match scm {
            Some(scm) => scm.call(provider, operation, args, workspace).await,
            None => Err(PluginError::NoProvider),
        }
    }
    fn scm_calls(&self) -> Arc<Semaphore> {
        self.scm_calls.clone()
    }
    fn pull_request_changed(&self, workspace_id: &str) {
        self.pull_requests.lock().unwrap().push(workspace_id.into());
    }
}

struct Fixture {
    dir: tempfile::TempDir,
    path: PathBuf,
    chat: String,
    host: Arc<FakeAgentHost>,
    env: Arc<TestEnv>,
    executor: Executor,
}

/// A claim owner whose process is surely gone.
const DEAD_OWNER: &str = "999999999/gone";

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.db");
        let db = Database::open(&path).unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir(&repo).unwrap();
        let mut repository = make_repo("r1", repo.to_str().unwrap(), "repo");
        repository.base_branch = Some("main".into());
        db.insert_repository(&repository).unwrap();
        let mut workspace = make_workspace("w1", "r1", "ws");
        workspace.worktree_path = Some(repo.to_str().unwrap().into());
        db.insert_workspace(&workspace).unwrap();
        let chat = db.default_session_id_for_workspace("w1").unwrap().unwrap();
        for (handle, answer_format) in [
            ("talker", AnswerFormat::Text),
            ("second", AnswerFormat::Text),
        ] {
            add_app_bot(&db, text_bot(handle, answer_format));
        }
        let host = FakeAgentHost::new(&path);
        *host.shas.lock().unwrap() = (Some("c1".into()), Some("base".into()));
        let env = Arc::new(TestEnv::default());
        *env.db_path.lock().unwrap() = path.clone();
        let executor = executor(&host, &env);
        executor.runtime.load_sessions(&db).unwrap();
        Self {
            dir,
            path,
            chat,
            host,
            env,
            executor,
        }
    }

    fn db(&self) -> Database {
        Database::open(&self.path).unwrap()
    }

    fn request(&self, handles: &[&str]) -> StartBots {
        StartBots {
            workspace_id: "w1".into(),
            chat_session_id: self.chat.clone(),
            chat_message_id: Some("m1".into()),
            message: Some("is this safe?".into()),
            quote: Some("the quoted part".into()),
            handles: handles.iter().map(|h| h.to_string()).collect(),
        }
    }

    async fn saved(&self, handles: &[&str]) -> String {
        self.executor
            .start_bots(self.request(handles))
            .await
            .unwrap()
    }

    /// Started, with every bot at work.
    async fn running(&self, handles: &[&str]) -> (String, Vec<WorkflowRunAgent>) {
        let run = self.saved(handles).await;
        self.executor.drive(Some(&run)).await;
        let agents = self.agents(&run);
        assert!(agents.iter().all(|a| a.status == A::Running), "{agents:?}");
        (run, agents)
    }

    async fn refused(&self, handles: &[&str]) -> StartError {
        let error = self.executor.start_bots(self.request(handles)).await;
        assert_eq!(self.db().list_workflow_runs("w1").unwrap(), []);
        error.unwrap_err()
    }

    /// The app closed and was opened again: no agent is live, and the claims
    /// belong to a process that is gone.
    fn restart(&mut self) {
        self.env.closing.store(false, Ordering::SeqCst);
        let host = FakeAgentHost::new(&self.path);
        *host.shas.lock().unwrap() = self.host.shas.lock().unwrap().clone();
        let real = self.host.real_shas.load(Ordering::SeqCst);
        host.real_shas.store(real, Ordering::SeqCst);
        self.host = host;
        let old = self.executor.runtime.owner().to_string();
        self.db()
            .execute_batch(&format!(
                "UPDATE workflow_actions SET claimed_by = '{DEAD_OWNER}'
                 WHERE claimed_by = '{old}';
                 UPDATE workflow_run_agents
                 SET extra_json = replace(extra_json, '{old}', '{DEAD_OWNER}')
                 WHERE extra_json IS NOT NULL"
            ))
            .unwrap();
        self.executor = executor(&self.host, &self.env);
    }

    async fn open_app(&self) {
        self.executor.startup().await.unwrap();
        self.executor.tick(Utc::now()).await.unwrap();
        self.executor.drive(None).await;
    }

    fn status(&self, run: &str) -> R {
        self.db().get_workflow_run(run).unwrap().unwrap().status
    }

    fn agents(&self, run: &str) -> Vec<WorkflowRunAgent> {
        self.db().list_workflow_run_agents(run).unwrap()
    }

    fn agent(&self, run: &str) -> WorkflowRunAgent {
        let mut agents = self.agents(run);
        assert_eq!(agents.len(), 1);
        agents.remove(0)
    }

    fn sends(&self) -> Vec<(String, String, SendSpec)> {
        let send = |call| match call {
            Call::Send {
                session,
                prompt,
                spec,
            } => Some((session, prompt, spec)),
            _ => None,
        };
        self.host.calls().into_iter().filter_map(send).collect()
    }

    fn stops(&self) -> Vec<String> {
        let stop = |call| match call {
            Call::Stop { session } => Some(session),
            _ => None,
        };
        self.host.calls().into_iter().filter_map(stop).collect()
    }

    fn created(&self) -> usize {
        let created = |c: &&Call| matches!(c, Call::CreateSession { .. });
        self.host.calls().iter().filter(created).count()
    }

    async fn turn_ends(&self, session: &str) {
        self.host.set_idle(session);
        self.executor.on_turn_end(session, OK).await;
    }
}

fn executor(host: &Arc<FakeAgentHost>, env: &Arc<TestEnv>) -> Executor {
    Executor::new(host.clone(), Arc::default(), env.clone())
}

impl Executor {
    /// A turn that began just now ended.
    async fn on_turn_end(&self, session: &str, end: TurnEnd) {
        self.on_end_of_turn(session, std::time::Instant::now(), end)
            .await;
    }

    /// One look at every workspace where a bot has or waits for a turn.
    async fn settle_turns(&self, now: DateTime<Utc>) {
        let in_use = self.turns().in_use();
        futures::future::join_all(in_use.iter().map(|w| self.look(w, now))).await;
    }
}

fn text_bot(handle: &str, answer_format: AnswerFormat) -> Bot {
    Bot {
        handle: handle.into(),
        name: handle.into(),
        picture: None::<BotPicture>,
        purpose: "Answers.".into(),
        instructions: PromptSource {
            inline: Some(format!("You are {handle}.")),
            ..PromptSource::default()
        },
        permission: BotPermission::Readonly,
        answer_format,
        ..Bot::default()
    }
}

fn add_writer(db: &Database, handle: &str) {
    let bot = Bot {
        permission: BotPermission::Standard,
        ..text_bot(handle, AnswerFormat::Text)
    };
    add_app_bot(db, bot);
}

fn session(agent: &WorkflowRunAgent) -> &str {
    agent.chat_session_id.as_deref().unwrap()
}

const OK: TurnEnd = TurnEnd {
    completed_ok: true,
    stopped_by_user: false,
    needs_attention: false,
};

fn answer() -> Value {
    json!({"text": "it is safe"})
}

// ----- a bot answers -----

#[tokio::test]
async fn a_bot_answers_in_its_own_tab_and_the_run_settles() {
    let f = Fixture::new();
    let db = f.db();
    let old = make_chat_msg(&db, "old", "w1", ChatRole::User, "earlier talk about lunch");
    db.insert_chat_message(&old).unwrap();
    let (run, agents) = f.running(&["talker"]).await;
    assert_ne!(session(&agents[0]), f.chat);
    assert!(agents[0].deadline.is_some());

    let sends = f.sends();
    assert_eq!(sends.len(), 1);
    let (to, prompt, spec) = &sends[0];
    assert_eq!(to, session(&agents[0]));
    assert_eq!(spec.permission, "readonly");
    for part in [
        "You are talker.",
        "is this safe?",
        "the quoted part",
        "`c1`",
        "report_submit",
    ] {
        assert!(prompt.contains(part), "{part:?} is missing: {prompt}");
    }
    assert!(!prompt.contains("lunch"), "the chat's history was sent");

    f.executor.submit_report(to, &answer()).await.unwrap();
    assert_eq!(f.status(&run), R::Done);
    let agent = f.agent(&run);
    assert_eq!((agent.status, agent.report), (A::Finished, Some(answer())));
    assert!(f.env.updated.lock().unwrap().contains(&run));

    // The turn end that follows changes nothing, nor does a second report.
    f.turn_ends(to).await;
    let again = f.executor.submit_report(to, &answer()).await;
    assert_eq!(again, Err(ReportError::NotWorking));
    assert_eq!(f.sends().len(), 1);
}

#[tokio::test]
async fn an_answer_is_kept_when_the_branch_moved_meanwhile() {
    let f = Fixture::new();
    let (run, agents) = f.running(&["talker"]).await;
    *f.host.shas.lock().unwrap() = (Some("c2".into()), Some("base".into()));
    let taken = f
        .executor
        .submit_report(session(&agents[0]), &answer())
        .await;
    assert_eq!(taken, Ok(()));
    assert_eq!(f.status(&run), R::Done);
    assert_eq!(f.agent(&run).commit.as_deref(), Some("c1"));
}

#[tokio::test]
async fn an_invalid_report_goes_back_once() {
    let f = Fixture::new();
    let (run, agents) = f.running(&["talker"]).await;
    let s = session(&agents[0]);
    for (bad, again) in [
        (json!({"answer": "x"}), true),
        (json!({"text": " "}), false),
    ] {
        match f.executor.submit_report(s, &bad).await.unwrap_err() {
            ReportError::Invalid { again: got, .. } => assert_eq!(got, again),
            e => panic!("{e:?}"),
        }
    }
    let agent = f.agent(&run);
    assert_eq!(agent.status, A::Failed);
    assert!(agent.error.unwrap().starts_with(reason::INVALID_REPORT));
    assert_eq!(f.status(&run), R::Done);
}

#[tokio::test]
async fn a_corrected_report_is_taken() {
    let f = Fixture::new();
    let (run, agents) = f.running(&["talker"]).await;
    let s = session(&agents[0]);
    f.executor
        .submit_report(s, &json!("nonsense"))
        .await
        .unwrap_err();
    f.executor.submit_report(s, &answer()).await.unwrap();
    assert_eq!(f.agent(&run).status, A::Finished);
}

#[test]
fn reports_are_checked_against_their_format() {
    use super::super::format::Report;
    let review = |verdict: &str, blocking: Value| {
        json!({"verdict": verdict, "blocking": blocking, "nits": [], "risksChecked": [],
               "summary": "s"})
    };
    let findings = |r: &Value| report::check(AnswerFormat::Findings, Report::Findings, r);
    assert_eq!(findings(&review("approve", json!([]))), Ok("clean"));
    // A verdict that contradicts its findings is no answer.
    assert!(findings(&review("changes_requested", json!([]))).is_err());
    assert!(findings(&answer()).is_err());
    let plan = json!({"plan": "1. do it"});
    assert_eq!(
        report::check(AnswerFormat::Plan, Report::Plan, &plan),
        Ok("ready")
    );
    assert!(report::check(AnswerFormat::Text, Report::Text, &plan).is_err());
    // In a mixed step each bot keeps its own format, with one outcome.
    let mixed = report::step_report([AnswerFormat::Plan, AnswerFormat::Text]);
    assert_eq!(mixed, Report::Text);
    assert_eq!(
        report::check(AnswerFormat::Plan, mixed, &plan),
        Ok("answered")
    );
    let long = json!({"text": "x".repeat(crate::factory::runs::MAX_REPORT_BYTES)});
    assert!(report::check(AnswerFormat::Text, Report::Text, &long).is_err());
}

// ----- turn ends -----

#[tokio::test]
async fn a_turn_without_a_report_is_reminded_once_then_fails() {
    let f = Fixture::new();
    let (run, agents) = f.running(&["talker"]).await;
    let s = session(&agents[0]);
    f.turn_ends(s).await;
    let sends = f.sends();
    assert_eq!(sends.len(), 2);
    assert_eq!(sends[1].2, sends[0].2, "the reminder keeps the level");
    assert_eq!(f.agent(&run).status, A::Running);

    f.turn_ends(s).await;
    assert_eq!(f.sends().len(), 2);
    assert_eq!(f.agent(&run).error.as_deref(), Some(reason::MISSING_REPORT));
    assert_eq!(f.status(&run), R::Done);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_ends_of_one_turn_send_one_reminder() {
    let f = Fixture::new();
    let (run, agents) = f.running(&["talker"]).await;
    let s = session(&agents[0]);
    *f.host.send_delay.lock().unwrap() = Duration::from_millis(50);
    f.host.set_idle(s);
    futures::join!(f.executor.on_turn_end(s, OK), f.executor.on_turn_end(s, OK));
    assert_eq!(f.sends().len(), 2, "the task and one reminder");
    assert_eq!(f.agent(&run).status, A::Running);
}

#[tokio::test]
async fn a_question_keeps_the_run_open() {
    let f = Fixture::new();
    let (run, agents) = f.running(&["talker"]).await;
    let end = TurnEnd {
        needs_attention: true,
        ..OK
    };
    f.executor.on_turn_end(session(&agents[0]), end).await;
    assert_eq!(f.sends().len(), 1);
    assert_eq!(f.agent(&run).status, A::Running);
}

#[tokio::test]
async fn a_failed_turn_fails_the_bot() {
    let f = Fixture::new();
    let (run, agents) = f.running(&["talker"]).await;
    let s = session(&agents[0]);
    f.host.set_idle(s);
    let end = TurnEnd {
        completed_ok: false,
        ..OK
    };
    f.executor.on_turn_end(s, end).await;
    assert_eq!(f.agent(&run).error.as_deref(), Some(reason::TURN_ERROR));
    assert_eq!(f.status(&run), R::Done);
}

#[tokio::test]
async fn a_send_that_fails_fails_the_bot_with_the_reason() {
    for (op, sent) in [(Op::CreateSession, 0), (Op::Send, 1)] {
        let f = Fixture::new();
        f.host.fail.lock().unwrap().insert(op);
        let run = f.saved(&["talker"]).await;
        f.executor.drive(None).await;
        assert_eq!(f.agent(&run).status, A::Failed);
        assert!(f.agent(&run).error.is_some());
        assert_eq!(f.status(&run), R::Done);
        assert_eq!(f.sends().len(), sent);
    }
}

// ----- levels -----

#[tokio::test]
async fn no_send_into_a_bots_session_goes_above_its_level() {
    let f = Fixture::new();
    let (_, agents) = f.running(&["talker"]).await;
    let db = f.db();
    let level = |requested| send_level(&db, session(&agents[0]), requested).unwrap();
    for requested in [None, Some(""), Some("full"), Some("review"), Some("root")] {
        assert_eq!(level(requested), "readonly", "{requested:?}");
    }
    assert_eq!(send_level(&db, &f.chat, None).unwrap(), "full");

    // A bot that cannot be read any more is not trusted with more.
    db.execute_batch("UPDATE workflow_run_agents SET bot_json = 'broken'")
        .unwrap();
    assert_eq!(level(Some("full")), "readonly");
}

#[tokio::test]
async fn a_review_bot_is_sent_at_review() {
    let f = Fixture::new();
    let bot = Bot {
        permission: BotPermission::Review,
        ..text_bot("runner", AnswerFormat::Text)
    };
    add_app_bot(&f.db(), bot);
    let (_, agents) = f.running(&["runner"]).await;
    f.turn_ends(session(&agents[0])).await;
    let sends = f.sends();
    assert_eq!(sends.len(), 2);
    assert!(sends.iter().all(|s| s.2.permission == "review"));
    let level = |requested| send_level(&f.db(), session(&agents[0]), requested).unwrap();
    assert_eq!(level(Some("full")), "review");
    assert_eq!(level(Some("readonly")), "readonly");
}

/// Codex and ACP agents ask to leave the sandbox. In a read-only bot's session
/// the host answers that, and nobody can approve it.
/// Make the workspace of `chat` one that reviews a pull request.
fn link_to_pull_request(db: &Database, chat: &str) {
    db.execute_batch(&format!(
        "INSERT INTO workspace_scm_links (workspace_id, repo_id, kind, number, url, title, purpose)
         SELECT w.id, w.repository_id, 'pr', 7, 'https://github.com/o/r/pull/7', 't', 'review'
         FROM chat_sessions s JOIN workspaces w ON w.id = s.workspace_id WHERE s.id = '{chat}'"
    ))
    .unwrap();
}

/// In a workspace made to review a pull request, a chat may ask the user to
/// post on it. A bot there may not, and gets the lower of the two limits.
#[tokio::test]
async fn a_bot_in_a_review_workspace_cannot_ask_to_post() {
    use crate::factory::orchestration::session_info;
    let f = Fixture::new();
    let review = Bot {
        permission: BotPermission::Review,
        ..text_bot("runner", AnswerFormat::Text)
    };
    add_app_bot(&f.db(), review);
    let (_, agents) = f.running(&["talker", "runner"]).await;
    let db = f.db();
    link_to_pull_request(&db, &f.chat);

    let chat = session_info(&db, &f.chat).unwrap();
    assert!(chat.post_url().is_some());
    for (agent, level) in agents.iter().zip(["readonly", "review"]) {
        let info = session_info(&db, session(agent)).unwrap();
        assert!(info.project_review.is_some());
        assert_eq!(info.post_url(), None, "{}", agent.bot);
        assert_eq!(info.effective_level(Some("full")), level);
        assert_eq!(info.effective_level(None), level);
    }
}

#[tokio::test]
async fn nobody_can_approve_a_write_in_a_read_only_bots_session() {
    use crate::agent::codex_app_server::CodexPermissionLevel as Level;
    use crate::agent::review_gate::is_review_session;
    let f = Fixture::new();
    let review = Bot {
        permission: BotPermission::Review,
        ..text_bot("runner", AnswerFormat::Text)
    };
    add_app_bot(&f.db(), review);
    let (_, agents) = f.running(&["talker", "runner"]).await;
    let db = f.db();
    for agent in &agents {
        let refusal = review_approval_refusal(&db, session(agent)).unwrap();
        assert_eq!(refusal, Some(BOT_APPROVAL_REFUSED), "{}", agent.bot);
        let info = SessionFactoryInfo {
            bot: session_bot(&db, session(agent)).unwrap(),
            ..Default::default()
        };
        let level = Level::from_claudette_level(info.effective_level(Some("full")));
        assert!(is_review_session(info.gated_level(level)), "{}", agent.bot);
    }
    assert!(BOT_APPROVAL_REFUSED.starts_with("review_permission_ceiling:"));

    assert_eq!(review_approval_refusal(&db, &f.chat).unwrap(), None);
    // An ordinary read-only chat still asks the owner.
    let ordinary = SessionFactoryInfo::default().gated_level(Level::Readonly);
    assert!(!is_review_session(ordinary));
}

// ----- quitting -----

#[tokio::test]
async fn quitting_before_the_run_started_loses_nothing() {
    let mut f = Fixture::new();
    let run = f.saved(&["talker"]).await;
    f.restart();
    f.open_app().await;
    assert_eq!(f.sends().len(), 1);
    f.open_app().await;
    assert_eq!(f.sends().len(), 1, "sent again");
    assert_eq!(f.agent(&run).status, A::Running);
}

#[tokio::test]
async fn a_run_saved_without_its_start_event_begins_at_the_present_commit() {
    let mut f = Fixture::new();
    let run = {
        // What `start_bots` does up to its first write.
        let (place, runnable) = f.executor.check_start(&f.request(&["talker"])).unwrap();
        let copy = f
            .executor
            .copy_bot(&place.repo_path, &runnable[0])
            .await
            .unwrap();
        let workflow = start::one_step(std::slice::from_ref(&copy)).unwrap();
        let bots = [("talker".to_string(), serde_json::to_value(&copy).unwrap())];
        let new = store::NewRun {
            workspace_id: "w1",
            chat_session_id: &f.chat,
            chat_message_id: None,
            message: Some("hello"),
            quote: None,
            workflow: &workflow,
            bots: &bots.into_iter().collect(),
            commit: Some("c0"),
        };
        store::create_run(&f.db(), &new).unwrap()
    };
    assert_eq!(f.status(&run), R::Pending);
    f.restart();
    f.open_app().await;
    let sends = f.sends();
    assert_eq!(sends.len(), 1);
    assert!(sends[0].1.contains("`c1`"), "{}", sends[0].1);
    assert_eq!(f.status(&run), R::Running);
}

/// The app closed after the claim and before the session was recorded.
#[tokio::test]
async fn quitting_while_starting_begins_the_bot_once() {
    let mut f = Fixture::new();
    let run = f.saved(&["talker"]).await;
    let action = f.agent(&run).action_id;
    let me = f.executor.runtime.owner().clone();
    store::claim_action(&f.db(), &run, &action, &me)
        .unwrap()
        .unwrap();
    f.restart();
    f.open_app().await;
    f.open_app().await;
    assert_eq!((f.created(), f.sends().len()), (1, 1));
    assert_eq!(f.agent(&run).status, A::Running);
}

/// It closed after the session was recorded and before the send: the chat is
/// empty, so the bot gets its task, in that chat.
#[tokio::test]
async fn quitting_just_before_the_send_uses_the_same_chat() {
    let mut f = Fixture::new();
    let (run, agents) = f.running(&["talker"]).await;
    f.restart();
    f.open_app().await;
    let sends = f.sends();
    assert_eq!((f.created(), sends.len()), (0, 1));
    assert_eq!(sends[0].0, session(&agents[0]));
    assert!(sends[0].1.starts_with("You are talker."));
    assert_eq!(f.agent(&run).deadline, agents[0].deadline, "more time");
}

#[tokio::test]
async fn quitting_mid_turn_goes_on_in_the_same_chat() {
    let mut f = Fixture::new();
    let (run, agents) = f.running(&["talker"]).await;
    let s = session(&agents[0]).to_string();
    let db = f.db();
    let mut message = make_chat_msg(&db, "p", "w1", ChatRole::User, "the task");
    message.chat_session_id = s.clone();
    db.insert_chat_message(&message).unwrap();
    f.restart();
    f.open_app().await;
    f.open_app().await;
    let sends = f.sends();
    assert_eq!((f.created(), sends.len()), (0, 1));
    assert_eq!(sends[0].0, s);
    assert!(sends[0].1.starts_with("Claudette closed"));
    assert_eq!(sends[0].2.permission, "readonly");
    f.executor.submit_report(&s, &answer()).await.unwrap();
    assert_eq!(f.status(&run), R::Done);
}

/// Quitting kills the agent, and the turn end that causes arrives while the
/// app still runs. It must not settle the run the next launch goes on with.
#[tokio::test]
async fn a_turn_end_caused_by_the_quit_does_not_lose_the_run() {
    for completed_ok in [false, true] {
        let mut f = Fixture::new();
        let (run, agents) = f.running(&["talker"]).await;
        let s = session(&agents[0]).to_string();
        f.env.closing.store(true, Ordering::SeqCst);
        f.host.set_idle(&s);
        let end = TurnEnd { completed_ok, ..OK };
        f.executor.on_turn_end(&s, end).await;
        assert_eq!(f.agent(&run).status, A::Running);
        assert_eq!(f.sends().len(), 1, "a reminder while quitting");

        f.restart();
        f.open_app().await;
        assert_eq!(f.sends().len(), 1);
        // The one reminder is still to come.
        f.turn_ends(&s).await;
        assert_eq!(f.sends().len(), 2);
        f.executor.submit_report(&s, &answer()).await.unwrap();
        assert_eq!(f.status(&run), R::Done);
    }
}

/// The quit can also come after a turn end was looked at, or during a send.
#[tokio::test]
async fn a_failure_while_quitting_settles_nothing() {
    let mut f = Fixture::new();
    let (run, agents) = f.running(&["talker"]).await;
    f.env.closing.store(true, Ordering::SeqCst);
    let action = &agents[0].action_id;
    f.executor.fail(&run, action, reason::TURN_ERROR).unwrap();
    f.host.fail.lock().unwrap().insert(Op::Send);
    let second = f.saved(&["second"]).await;
    f.executor.drive(Some(&second)).await;
    f.restart();
    f.open_app().await;
    for run in [&run, &second] {
        assert_eq!(f.agent(run).status, A::Running);
    }
}

/// The host's stop calls `on_user_stop`, so stopping an agent whose run was left
/// open for the next launch would end that run.
#[tokio::test]
async fn nothing_is_stopped_while_quitting() {
    let mut f = Fixture::new();
    let (run, agents) = f.running(&["talker"]).await;
    let s = session(&agents[0]).to_string();
    let busy = f.host.live.lock().unwrap()[&s];
    assert!(busy.busy);
    f.env.closing.store(true, Ordering::SeqCst);
    let later = Utc::now() + chrono::Duration::days(1);
    f.executor.tick(later).await.unwrap();
    assert_eq!(f.stops(), [] as [String; 0]);
    f.executor.on_user_stop(&s).await;
    assert_eq!(f.status(&run), R::Running);

    // The same for a send that fails while the session is live.
    f.restart();
    f.executor.startup().await.unwrap();
    f.host.set_live(&s, busy);
    f.host.fail.lock().unwrap().insert(Op::Send);
    f.env.closing.store(true, Ordering::SeqCst);
    f.executor.tick(Utc::now()).await.unwrap();
    f.executor.drive(None).await;
    assert_eq!((f.sends().len(), f.stops().len()), (1, 0));
    assert_eq!(f.agent(&run).status, A::Running);

    f.restart();
    f.open_app().await;
    assert_eq!(f.sends().len(), 1);
    f.executor.submit_report(&s, &answer()).await.unwrap();
    assert_eq!(f.status(&run), R::Done);
}

#[tokio::test]
async fn quitting_after_the_answer_repeats_nothing() {
    let mut f = Fixture::new();
    let (run, agents) = f.running(&["talker"]).await;
    let s = session(&agents[0]).to_string();
    f.executor.submit_report(&s, &answer()).await.unwrap();
    f.restart();
    f.open_app().await;
    assert_eq!(f.host.calls(), []);
    assert_eq!(f.agent(&run).report, Some(answer()));
    // The restarted app still knows the tab is a bot's.
    assert!(f.executor.runtime.may_be_bot(&s));
}

#[tokio::test]
async fn a_cancel_left_by_a_quit_is_carried_out() {
    let mut f = Fixture::new();
    let (run, _) = f.running(&["talker"]).await;
    f.executor.stop_run_later(&run).unwrap();
    assert_eq!(store::open_actions(&f.db()).unwrap().len(), 1);
    f.restart();
    f.open_app().await;
    assert!(store::open_actions(&f.db()).unwrap().is_empty());
    assert_eq!(f.sends(), []);
    assert_eq!(f.status(&run), R::Stopped);
}

#[tokio::test]
async fn one_unreadable_action_does_not_stop_the_others() {
    let f = Fixture::new();
    let broken = f.saved(&["talker"]).await;
    let good = f.saved(&["second"]).await;
    f.db()
        .execute_batch(&format!(
            "UPDATE workflow_actions SET action_json = 'broken' WHERE run_id = '{broken}'"
        ))
        .unwrap();
    let open = store::open_actions(&f.db()).unwrap();
    assert_eq!(open.len(), 2);
    assert_eq!(open.iter().filter(|o| o.action.is_err()).count(), 1);
    f.executor.drive(None).await;
    assert_eq!(f.agent(&good).status, A::Running);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn passes_that_overlap_start_each_bot_once() {
    let f = Fixture::new();
    *f.host.send_delay.lock().unwrap() = Duration::from_millis(20);
    f.saved(&["talker", "second"]).await;
    // Tasks of one app, and a second app on the same database.
    let other = executor(&f.host, &f.env);
    let passes = (0..8).map(|i| {
        let e = if i % 2 == 0 { &f.executor } else { &other }.clone();
        tokio::spawn(async move { e.drive(None).await })
    });
    for pass in futures::future::join_all(passes).await {
        pass.unwrap();
    }
    assert_eq!((f.created(), f.sends().len()), (2, 2));
}

/// The bot has its task, and then the database fails once.
#[tokio::test]
async fn a_failed_read_after_the_send_does_not_send_again() {
    let f = Fixture::new();
    let run = f.saved(&["talker"]).await;
    let path = f.path.clone();
    *f.env.on_update.lock().unwrap() = Some(Box::new(move || {
        let db = Database::open(&path).unwrap();
        db.execute_batch("UPDATE workflow_run_agents SET status = 'broken'")
            .unwrap();
    }));
    f.executor.drive(None).await;
    assert_eq!(f.sends().len(), 1);
    let action = store::open_actions(&f.db()).unwrap().remove(0).action_id;
    f.db().get_workflow_run_agent(&run, &action).unwrap_err();
    f.db()
        .execute_batch("UPDATE workflow_run_agents SET status = 'running'")
        .unwrap();

    f.executor.tick(Utc::now()).await.unwrap();
    f.executor.drive(None).await;
    assert_eq!(f.sends().len(), 1, "the agent was sent a second message");
    let agent = f.agent(&run);
    f.executor
        .submit_report(session(&agent), &answer())
        .await
        .unwrap();
    assert_eq!(f.status(&run), R::Done);
}

// ----- ending early -----

#[tokio::test]
async fn a_bot_out_of_time_is_failed_and_stopped() {
    let f = Fixture::new();
    let (run, agents) = f.running(&["talker"]).await;
    let s = session(&agents[0]);
    f.executor.tick(Utc::now()).await.unwrap();
    assert_eq!(f.agent(&run).status, A::Running);
    let later = Utc::now() + chrono::Duration::minutes(i64::from(DEFAULT_TIMEOUT_MINUTES) + 1);
    f.executor.tick(later).await.unwrap();
    assert_eq!(f.agent(&run).error.as_deref(), Some(reason::TIME_LIMIT));
    assert_eq!(f.stops(), [s]);
    assert_eq!(f.status(&run), R::Done);
}

#[tokio::test]
async fn a_bot_out_of_time_during_a_quit_is_not_sent_again() {
    let mut f = Fixture::new();
    let (run, _) = f.running(&["talker"]).await;
    f.db()
        .execute_batch("UPDATE workflow_run_agents SET deadline = '2020-01-01T00:00:00Z'")
        .unwrap();
    f.restart();
    f.open_app().await;
    assert_eq!(f.sends(), []);
    assert_eq!(f.agent(&run).error.as_deref(), Some(reason::TIME_LIMIT));
}

#[tokio::test]
async fn stopping_a_run_stops_every_bot() {
    let f = Fixture::new();
    let (run, agents) = f.running(&["talker", "second"]).await;
    f.executor.stop_run(&run).await.unwrap();
    assert_eq!(f.status(&run), R::Stopped);
    let mut stops = f.stops();
    let mut sessions: Vec<_> = agents.iter().map(|a| session(a).to_string()).collect();
    stops.sort();
    sessions.sort();
    assert_eq!(stops, sessions);
}

/// The Stop button stops its own session's agent itself.
#[tokio::test]
async fn the_stop_button_in_a_bots_tab_stops_the_run() {
    let f = Fixture::new();
    let (run, agents) = f.running(&["talker", "second"]).await;
    f.executor.on_user_stop(session(&agents[0])).await;
    assert_eq!(f.status(&run), R::Stopped);
    assert_eq!(f.stops(), [session(&agents[1])]);
    // In the chat it came from, Stop is about that chat's own agent.
    let (run, _) = f.running(&["talker"]).await;
    f.executor.on_user_stop(&f.chat).await;
    assert_eq!(f.status(&run), R::Running);
}

/// A stop that comes while a bot is being sent its task waits for the send
/// and then finds the agent.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stop_during_the_send_leaves_no_agent_running() {
    let f = Fixture::new();
    *f.host.send_delay.lock().unwrap() = Duration::from_millis(100);
    let run = f.saved(&["talker"]).await;
    let driving = f.executor.clone();
    let drive = tokio::spawn(async move { driving.drive(None).await });
    while f.sends().is_empty() {
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    f.executor.stop_run(&run).await.unwrap();
    drive.await.unwrap();
    assert_eq!(f.status(&run), R::Stopped);
    let live = f.host.live.lock().unwrap().clone();
    assert!(live.values().all(|l| l.idle()), "{live:?}");
}

#[tokio::test]
async fn closing_a_chat_the_run_needs_stops_it() {
    let f = Fixture::new();
    let (run, agents) = f.running(&["talker"]).await;
    f.executor.on_session_closed(session(&agents[0])).await;
    assert_eq!(f.status(&run), R::Stopped);

    let (run, _) = f.running(&["talker"]).await;
    let chat = f.chat.clone();
    f.executor.on_session_closed(&chat).await;
    assert_eq!(f.status(&run), R::Stopped);
}

#[tokio::test]
async fn a_finished_run_is_left_alone() {
    let f = Fixture::new();
    let (run, agents) = f.running(&["talker"]).await;
    let s = session(&agents[0]);
    f.executor.submit_report(s, &answer()).await.unwrap();
    f.executor.on_session_closed(s).await;
    f.executor.on_user_stop(s).await;
    f.executor.on_session_closed(&f.chat).await;
    f.executor.stop_workspace_runs("w1").await;
    f.executor.stop_run(&run).await.unwrap();
    assert_eq!(f.status(&run), R::Done);
    assert_eq!(f.stops(), [] as [String; 0]);
}

#[tokio::test]
async fn archiving_the_workspace_stops_its_runs() {
    let f = Fixture::new();
    let (run, agents) = f.running(&["talker"]).await;
    f.executor.stop_workspace_runs("w1").await;
    assert_eq!(f.status(&run), R::Stopped);
    assert_eq!(f.stops(), [session(&agents[0])]);
}

/// The app died between archiving and the hook, or an older version archived.
#[tokio::test]
async fn a_run_whose_workspace_was_archived_unseen_is_stopped() {
    let f = Fixture::new();
    let (run, _) = f.running(&["talker"]).await;
    f.db()
        .execute_batch("UPDATE workspaces SET status = 'archived'")
        .unwrap();
    f.executor.tick(Utc::now()).await.unwrap();
    assert_eq!(f.status(&run), R::Stopped);
}

// ----- several bots -----

#[tokio::test]
async fn bots_called_together_share_one_run() {
    let f = Fixture::new();
    let (run, agents) = f.running(&["talker", "planner"]).await;
    assert_eq!(agents.len(), 2);
    assert_ne!(session(&agents[0]), session(&agents[1]));
    for agent in &agents {
        assert_eq!(f.status(&run), R::Running);
        let report = match agent.bot.as_str() {
            "planner" => json!({"plan": "1. wait"}),
            _ => answer(),
        };
        let taken = f.executor.submit_report(session(agent), &report).await;
        assert_eq!(taken, Ok(()), "{}", agent.bot);
    }
    assert_eq!(f.status(&run), R::Done);
    assert!(f.agents(&run).iter().all(|a| a.report.is_some()));
}

// ----- refusals -----

#[tokio::test]
async fn a_bot_whose_agent_is_unavailable_is_refused() {
    let f = Fixture::new();
    let down = |why: &str| BackendCheck::Unavailable(why.into());
    let set = |id: &str, check| f.host.backends.lock().unwrap().insert(id.into(), check);
    // The default agent, which is all `talker` has.
    set("", down("not signed in"));
    let error = f.refused(&["talker"]).await;
    assert_eq!(error.code(), "bot_agent_unavailable");
    let message = error.to_string();
    assert!(
        message.contains("talker") && message.contains("not signed in"),
        "{message}"
    );

    let bot = Bot {
        fallback: vec![RecipeAgent {
            backend_id: Some("other".into()),
            ..RecipeAgent::default()
        }],
        ..text_bot("backed", AnswerFormat::Text)
    };
    add_app_bot(&f.db(), bot);
    set("other", down("gone"));
    assert_eq!(f.refused(&["backed"]).await.code(), "bot_agent_unavailable");
    // Not knowing whether the first agent works is no reason to change models.
    set("other", BackendCheck::Usable);
    set("", BackendCheck::Error("no answer".into()));
    assert_eq!(f.refused(&["backed"]).await.code(), "bot_agent_unavailable");
    assert_eq!(f.host.calls(), []);

    set("", down("not signed in"));
    f.running(&["backed"]).await;
    assert_eq!(f.sends()[0].2.backend_id.as_deref(), Some("other"));
}

/// An error from a start says that nothing was saved.
#[tokio::test]
async fn a_start_that_cannot_be_saved_leaves_no_run() {
    let mut f = Fixture::new();
    // The run's row is written before its first action.
    f.db()
        .execute_batch(
            "CREATE TRIGGER broken BEFORE INSERT ON workflow_actions
             BEGIN SELECT RAISE(ABORT, 'disk full'); END;",
        )
        .unwrap();
    assert_eq!(f.refused(&["talker"]).await.code(), "database");
    f.db().execute_batch("DROP TRIGGER broken").unwrap();
    f.restart();
    f.open_app().await;
    assert_eq!(f.host.calls(), []);
    assert_eq!(f.db().list_workflow_runs("w1").unwrap(), []);
}

#[tokio::test]
async fn a_bot_that_may_not_run_is_refused_before_anything_is_saved() {
    let f = Fixture::new();
    let unknown = f.refused(&["nobody"]).await;
    assert_eq!(unknown.code(), "bot_unknown");
    assert!(unknown.to_string().contains("nobody"));
    // One bad bot keeps the good one from starting too.
    assert_eq!(f.refused(&["talker", "nobody"]).await.code(), "bot_unknown");
    assert_eq!(f.refused(&["talker", "Talker"]).await.code(), "invalid");
    assert_eq!(f.refused(&[]).await.code(), "invalid");

    // One that edits files runs alone.
    add_writer(&f.db(), "writer");
    let together = f.refused(&["talker", "writer"]).await;
    assert_eq!(together.code(), "bot_edits_alone");
    assert_eq!(f.host.calls(), []);
}

/// The agent runs a slash command at the start of a message, from a file the
/// branch can change.
#[tokio::test]
async fn an_approved_text_that_starts_with_a_slash_is_not_sent_as_a_command() {
    let f = Fixture::new();
    let repo = f.dir.path().join("repo");
    let commands = repo.join(".claude/commands");
    std::fs::create_dir_all(&commands).unwrap();
    std::fs::write(commands.join("look.md"), "---\nx: y\n---\n\n /other now").unwrap();
    let config = json!({"bots": [{
        "handle": "looker", "name": "Looker", "purpose": "Looks.",
        "instructions": {"command": "look"}, "answer_format": "text"
    }]});
    std::fs::write(repo.join(".claudette.json"), config.to_string()).unwrap();
    approve(&f.db(), "r1", "looker", BotPermission::Readonly);
    std::fs::create_dir(repo.join(".git")).unwrap();
    f.saved(&["looker"]).await;
    f.executor.drive(None).await;
    let prompt = &f.sends()[0].1;
    assert!(prompt.contains("/other now"));
    assert!(!prompt.trim_start().starts_with('/'), "{prompt}");
}

#[tokio::test]
async fn a_bots_own_session_cannot_start_bots() {
    let f = Fixture::new();
    let (run, agents) = f.running(&["talker"]).await;
    let mut request = f.request(&["second"]);
    request.chat_session_id = session(&agents[0]).into();
    let error = f.executor.start_bots(request).await.unwrap_err();
    assert_eq!(error.code(), "bot_called_from_bot");
    assert_eq!(f.db().list_workflow_runs("w1").unwrap().len(), 1);
    assert_eq!(f.status(&run), R::Running);
}

/// Only the app's window starts bots. Reads the sources, because the other
/// crates are not dependencies of this one.
#[test]
fn bots_are_started_only_from_the_app_window() {
    fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                rust_files(&path, out);
            } else if path.extension().is_some_and(|e| e == "rs") {
                out.push(path);
            }
        }
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut files = Vec::new();
    for dir in [
        "src",
        "src-tauri/src",
        "src-server/src",
        "src-cli/src",
        "src-mobile/src",
    ] {
        rust_files(&root.join(dir), &mut files);
    }
    let own = root.join("src/workflow/executor");
    let mut callers: Vec<_> = files
        .iter()
        .filter(|p| !p.starts_with(&own) && !p.ends_with("src/workflow/executor.rs"))
        // What saves a run. Nothing outside this module reaches it: see below.
        .filter(|p| !p.ends_with("src/workflow/store.rs"))
        .filter(|p| {
            let text = std::fs::read_to_string(p).unwrap();
            [
                "start_bot_run",
                "start_bots",
                "StartBots",
                // `retry` runs bots again.
                "answer_workflow_run",
                "answer_run_question",
                "answer_and_wake",
                "start_workflow",
                "StartWorkflow",
            ]
            .iter()
            .any(|name| text.contains(name))
        })
        .map(|p| p.strip_prefix(root).unwrap().to_path_buf())
        .collect();
    callers.sort();
    assert_eq!(
        callers,
        [
            Path::new("src-tauri/src/commands/workflow/mod.rs"),
            Path::new("src-tauri/src/commands/workflow/workflows.rs"),
            Path::new("src-tauri/src/main.rs"),
        ]
    );
    // Its hooks for the agent bridge must not start one either.
    let commands = std::fs::read_to_string(root.join(callers[0].as_path())).unwrap();
    let hooks = &commands[commands.find("// ----- hooks -----").unwrap()..];
    assert!(
        ["start_bot", "start_workflow", "answer_"]
            .iter()
            .all(|name| !hooks.contains(name))
    );
}

/// An error tells the caller to try again, which would start the bots twice.
#[test]
fn the_start_command_cannot_fail_after_a_run_is_saved() {
    let path = "src-tauri/src/commands/workflow/mod.rs";
    let source = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join(path)).unwrap();
    let body = &source[source.find("pub async fn start_bot_run(").unwrap()..];
    let body = &body[..body.find("\n}\n").unwrap()];
    let saved = "started.map_err(|e| CommandError::new(e.code(), e.to_string()))?;";
    let after = &body[body.find(saved).unwrap() + saved.len()..];
    assert!(
        after.trim_end().ends_with("Ok(StartedBotRun { run_id })"),
        "{after}"
    );
    for fallible in ["?", "return", "Err(", "read_run"] {
        assert!(!after.contains(fallible), "{after}");
    }
}

// ----- two apps on one database -----

#[tokio::test]
async fn an_app_learns_the_bots_another_one_started() {
    let f = Fixture::new();
    let other = executor(&f.host, &f.env);
    other.runtime.load_sessions(&f.db()).unwrap();
    let (_, agents) = f.running(&["talker", "second"]).await;
    let (first, second) = (session(&agents[0]), session(&agents[1]));
    assert!(!other.runtime.may_be_bot(first));
    let bot = other.runtime.session_bot(&f.db(), first).unwrap();
    assert_eq!(bot, Some(BotPermission::Readonly));
    assert!(other.runtime.may_be_bot(first));
    assert_eq!(other.runtime.session_bot(&f.db(), &f.chat).unwrap(), None);
    assert!(!other.runtime.may_be_bot(&f.chat));

    assert!(!other.runtime.may_be_bot(second));
    other.tick(Utc::now()).await.unwrap();
    assert!(other.runtime.may_be_bot(second));
}

/// Every send asks this, so it must not grow with the number of runs.
#[test]
fn finding_a_sessions_bot_uses_an_index() {
    let f = Database::open_in_memory().unwrap();
    let plan: String = f
        .conn()
        .query_row(
            "EXPLAIN QUERY PLAN SELECT bot_json FROM workflow_run_agents
             WHERE chat_session_id = 's' ORDER BY created_at DESC LIMIT 1",
            [],
            |row| row.get("detail"),
        )
        .unwrap();
    assert!(plan.contains("idx_workflow_run_agents_session"), "{plan}");
}

// ----- ordinary chats -----

/// With the database gone, a hook that read it would log or fail; these calls
/// only return because they never look.
#[tokio::test]
async fn an_ordinary_chat_never_reaches_the_database() {
    let f = Fixture::new();
    let nowhere = f.dir.path().join("missing/none.db");
    let host = FakeAgentHost::new(&nowhere);
    let e = Executor::new(host.clone(), f.executor.runtime.clone(), f.env.clone());
    assert!(!e.runtime.may_be_bot("ordinary"));
    assert!(!e.runtime.may_be_needed("ordinary"));
    e.on_turn_end("ordinary", OK).await;
    e.on_user_stop("ordinary").await;
    e.on_session_closed("ordinary").await;
    let report = e.submit_report("ordinary", &answer()).await;
    // `Failed` is what a read of this database gives.
    assert_eq!(report, Err(ReportError::NotWorking));
    assert_eq!(host.calls(), []);
}

#[tokio::test]
async fn a_bots_session_is_no_factory_session() {
    let f = Fixture::new();
    let (_, agents) = f.running(&["talker"]).await;
    let info = crate::factory::orchestration::session_info(&f.db(), session(&agents[0])).unwrap();
    assert!(info.active_run.is_none() && !info.reviewer);
}
