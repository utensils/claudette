//! Workflow runs in the app: the commands the window calls, and the hooks the
//! chat calls. Everything that decides is in `claudette::workflow::executor`.
//!
//! Only the window starts bots and workflows. No agent tool, IPC method or
//! paired client reaches [`start_bot_run`] or
//! [`workflows::start_workflow_run`]; a test in the core crate checks that.

use std::future::Future;
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use claudette::agent_host::turn::TurnEnd;
use claudette::agent_host::{AgentHost, SendSpec};
use claudette::agent_mcp::protocol::{BridgePayload, BridgeResponse};
use claudette::bots::BotPermission;
use claudette::db::Database;
use claudette::env_provider::ResolvedEnv;
use claudette::model::workflow::WorkflowRun;
use claudette::model::{RecipeAgent, Workspace};
use claudette::ops::changes::PullRequestGates;
use claudette::plugin_runtime::PluginRegistry;
use claudette::workflow::SendTo;
use claudette::workflow::bot_tools::{self, REPORT_TOOL};
use claudette::workflow::command::CommandOutput;
use claudette::workflow::event::Ignored;
use claudette::workflow::executor::detail::command_output;
use claudette::workflow::executor::{
    Executor, ReportError, RunDetail, StartBots, WorkflowEnv, WorkflowRuntime, run_detail,
};
use claudette::workflow::store::Applied;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::Semaphore;

use crate::commands::agent_backends;
use crate::commands::factory::host::TauriHost;
use crate::commands::factory::manage::{CmdResult, CommandError};
use crate::commands::factory::orchestrator::TurnObserver;
use crate::commands::scm::scm_refresh;
use crate::commands::workspace::resolve_env_for_workspace;
use crate::state::{APP_SHUTTING_DOWN, AppState, AttentionKind};

pub(crate) mod turn;
pub mod workflows;

/// Emitted with [`WorkflowRunUpdated`] whenever a run or one of its agents
/// changes.
pub const WORKFLOW_RUN_UPDATED_EVENT: &str = "workflow-run-updated";

const TICK: Duration = Duration::from_secs(30);

static RUNTIME: LazyLock<Arc<WorkflowRuntime>> = LazyLock::new(Arc::default);

#[derive(Debug, Clone, Serialize)]
pub struct WorkflowRunUpdated {
    pub run_id: String,
    /// `None` when the run could not be read.
    pub workspace_id: Option<String>,
}

struct AppEnv {
    app: AppHandle,
}

impl AppEnv {
    fn open(&self) -> Result<Database, String> {
        Database::open(&self.app.state::<AppState>().db_path).map_err(|e| e.to_string())
    }
}

#[async_trait::async_trait]
impl WorkflowEnv for AppEnv {
    fn run_updated(&self, run_id: &str) {
        let run = self.open().ok().and_then(|db| {
            crate::tray::workflow_run_changed(&self.app, &db);
            let run = db.get_workflow_run(run_id);
            run.ok().flatten()
        });
        let payload = WorkflowRunUpdated {
            run_id: run_id.into(),
            workspace_id: run.map(|r| r.workspace_id),
        };
        let _ = self.app.emit(WORKFLOW_RUN_UPDATED_EVENT, &payload);
    }

    fn needs_owner(&self, run_id: &str) {
        let run = self.open().ok().and_then(|db| {
            let run = db.get_workflow_run(run_id);
            run.ok().flatten()
        });
        if let Some(run) = run {
            // From Rust, because a hidden window's own code does not run. The
            // sound and the banner are those of an agent's question.
            crate::tray::notify_attention(&self.app, &run.workspace_id, AttentionKind::Ask);
        }
    }

    fn bind_selection(&self, chat_session_id: &str, spec: &SendSpec) {
        let bound = self.open().and_then(|db| {
            let (backend, model) = (spec.backend_id.as_deref(), spec.model.as_deref());
            let identity = agent_backends::agent_identity(&db, backend, model)?;
            claudette::factory::session_identity::write_selection(&db, chat_session_id, &identity)
                .map_err(|e| e.to_string())
        });
        if let Err(e) = bound {
            // The send names its model itself; only the tab's picker is off.
            tracing::warn!(target: "claudette::workflow", chat_session_id, error = %e, "could not record a bot's model");
        }
    }

    fn lacks_slash_commands(&self, agent: &RecipeAgent) -> bool {
        self.open().is_ok_and(|db| {
            let (backend, model) = (agent.backend_id.as_deref(), agent.model.as_deref());
            agent_backends::lacks_slash_commands(&db, backend, model)
        })
    }

    fn turn_changed(&self, workspace_id: &str) {
        turn::emit_turn_changed(&self.app, workspace_id);
    }

    async fn wake(&self, workspace_id: &str) -> Result<(), String> {
        let state = self.app.state::<AppState>();
        crate::commands::workspace_sleep::wake_workspace_inner(workspace_id, &self.app, &state)
            .await
            .map(drop)
    }

    fn closing(&self) -> bool {
        shutting_down()
    }

    async fn plugins(&self) -> Arc<PluginRegistry> {
        self.app.state::<AppState>().plugins_snapshot().await
    }

    async fn command_env(&self, workspace: &Workspace, repo_path: &str) -> ResolvedEnv {
        // As an agent gets it: the shell's variables only while the owner has
        // that provider on.
        let state = self.app.state::<AppState>();
        let app = Some(&self.app);
        let own = resolve_env_for_workspace(&state, workspace, repo_path, app).await;
        let mut env = own.unwrap_or_default();
        let path = match env.vars.get("PATH") {
            Some(Some(path)) => claudette::env::merge_path_with_enriched(path),
            _ => claudette::env::enriched_path(),
        };
        let path = path.to_string_lossy().into_owned();
        env.vars.insert("PATH".into(), Some(path));
        env
    }

    fn scm_calls(&self) -> Arc<Semaphore> {
        self.app.state::<AppState>().scm_semaphore.clone()
    }

    fn pull_request_changed(&self, workspace_id: &str) {
        let (app, workspace_id) = (self.app.clone(), workspace_id.to_string());
        tauri::async_runtime::spawn(async move {
            // As the poller does, which would only look later.
            if let Ok(detail) = scm_refresh(workspace_id, app.state::<AppState>()).await {
                let _ = app.emit("scm-data-updated", &detail);
            }
        });
    }
}

/// For everything in the app that opens pull requests without its window: the
/// steps of a workflow, and a paired phone.
pub(crate) fn pull_request_gates() -> &'static PullRequestGates {
    RUNTIME.pull_request_gates()
}

/// Set before the exit handler kills the agents, so every turn end the kill
/// causes comes after it.
fn shutting_down() -> bool {
    APP_SHUTTING_DOWN.load(Ordering::SeqCst)
}

fn executor(app: &AppHandle) -> Executor {
    let host: Arc<dyn AgentHost> = TauriHost::for_app(app);
    Executor::new(host, RUNTIME.clone(), Arc::new(AppEnv { app: app.clone() }))
}

/// End the loops of [`start_supervisor`]. Set `APP_SHUTTING_DOWN` first.
pub(crate) fn shut_down() {
    RUNTIME.turns.close();
}

/// Wait until the commands and pushes that [`shut_down`] stops are gone. Takes
/// a few seconds at most.
pub(crate) fn end_commands(app: &AppHandle) {
    let executor = executor(app);
    tauri::async_runtime::block_on(executor.end_commands_to_quit());
}

/// Pick up what the last run of the app left, then look every 30 s, until the
/// app shuts down. Call once from app setup.
pub(crate) fn start_supervisor(app: &AppHandle) {
    turn::start_watcher(app);
    let executor = executor(app);
    tauri::async_runtime::spawn(async move {
        if let Err(e) = executor.startup().await {
            tracing::warn!(target: "claudette::workflow", error = %e, "workflow startup failed");
        }
        loop {
            // On its own task: a slow launch must not hold up the time limits
            // of other runs. Passes may overlap.
            let pass = executor.clone();
            tauri::async_runtime::spawn(async move {
                if let Err(e) = pass.tick(chrono::Utc::now()).await {
                    tracing::warn!(target: "claudette::workflow", error = %e, "workflow pass failed");
                }
                pass.drive(None).await;
            });
            tokio::select! {
                () = RUNTIME.turns.closed() => return,
                () = tokio::time::sleep(TICK) => {}
            }
        }
    });
}

// ----- commands -----

#[derive(Debug, Deserialize)]
pub struct StartBotRunInput {
    pub workspace_id: String,
    pub chat_session_id: String,
    pub chat_message_id: Option<String>,
    pub message: Option<String>,
    pub quote: Option<String>,
    pub handles: Vec<String>,
}

fn internal(e: impl std::fmt::Display) -> CommandError {
    CommandError::new("internal", e.to_string())
}

fn detail(db: &Database, run: WorkflowRun) -> CmdResult<RunDetail> {
    run_detail(db, run).map_err(|e| CommandError::new(e.code(), e.to_string()))
}

fn read_run(state: &AppState, run_id: &str) -> CmdResult<RunDetail> {
    let db = Database::open(&state.db_path).map_err(internal)?;
    let run = db.get_workflow_run(run_id).map_err(internal)?;
    let run = run.ok_or_else(|| CommandError::new("not_found", "the run does not exist"))?;
    detail(&db, run)
}

/// The answer of [`start_bot_run`].
#[derive(Debug, Serialize)]
pub struct StartedBotRun {
    pub run_id: String,
}

/// Start the named bots together, about one message. Returns once the run is
/// saved; the bots begin in the background. An error means that nothing was
/// saved, so nothing after the save may fail: a caller that tries again would
/// start the bots twice. [`get_workflow_run`] reads the rest.
#[tauri::command]
pub async fn start_bot_run(input: StartBotRunInput, app: AppHandle) -> CmdResult<StartedBotRun> {
    let executor = executor(&app);
    let start = StartBots {
        workspace_id: input.workspace_id,
        chat_session_id: input.chat_session_id,
        chat_message_id: input.chat_message_id,
        message: input.message,
        quote: input.quote,
        handles: input.handles,
    };
    let started = executor.start_bots(start).await;
    let run_id = started.map_err(|e| CommandError::new(e.code(), e.to_string()))?;
    let run = run_id.clone();
    tauri::async_runtime::spawn(async move { executor.drive(Some(&run)).await });
    Ok(StartedBotRun { run_id })
}

/// Stop a run and its bots. One that is over stays as it is.
#[tauri::command]
pub async fn stop_workflow_run(
    run_id: String,
    app: AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<RunDetail> {
    read_run(&state, &run_id)?;
    let stopped = executor(&app).stop_run(&run_id).await;
    stopped.map_err(|e| CommandError::new(e.code(), e.to_string()))?;
    read_run(&state, &run_id)
}

/// The owner answers a run's question, and may write why or what to change
/// (`comment`, at most 10,000 characters). One that is no longer open changes
/// nothing, and the run comes back as it is now. Wakes a sleeping workspace.
#[tauri::command]
pub async fn answer_workflow_run(
    run_id: String,
    action_id: String,
    answer: String,
    comment: Option<String>,
    app: AppHandle,
    state: State<'_, AppState>,
) -> CmdResult<RunDetail> {
    let executor = executor(&app);
    let comment = comment.as_deref();
    let answered = executor.answer_and_wake(&run_id, &action_id, &answer, comment);
    let answered = answered
        .await
        .map_err(|e| CommandError::new(e.code(), e.to_string()))?;
    if let Applied::Ignored(why @ Ignored::UnknownOutcome { .. }) = answered {
        return Err(CommandError::new("invalid", why.to_string()));
    }
    let run = run_id.clone();
    tauri::async_runtime::spawn(async move { executor.drive(Some(&run)).await });
    read_run(&state, &run_id)
}

#[tauri::command]
pub async fn get_workflow_run(run_id: String, state: State<'_, AppState>) -> CmdResult<RunDetail> {
    read_run(&state, &run_id)
}

/// Everything kept of what the command of a step printed, for a `command` in
/// the run's `history` with `more_output`. At most 256 KB.
#[tauri::command]
pub async fn get_workflow_command_output(
    run_id: String,
    action_id: String,
    state: State<'_, AppState>,
) -> CmdResult<CommandOutput> {
    let db = Database::open(&state.db_path).map_err(internal)?;
    let output = command_output(&db, &run_id, &action_id)
        .map_err(|e| CommandError::new(e.code(), e.to_string()))?;
    output.ok_or_else(|| CommandError::new("not_found", "no output of this command is kept"))
}

#[tauri::command]
pub async fn list_workflow_runs(
    workspace_id: String,
    state: State<'_, AppState>,
) -> CmdResult<Vec<RunDetail>> {
    let db = Database::open(&state.db_path).map_err(internal)?;
    let runs = db.list_workflow_runs(&workspace_id).map_err(internal)?;
    runs.into_iter().map(|run| detail(&db, run)).collect()
}

// ----- hooks -----

/// A turn ended. Runs in the background; nothing happens for a session no bot
/// worked in, nor for a turn that ended because the app is quitting. The
/// executor checks the latter again just before it settles anything.
pub(crate) fn on_turn_end(app: &AppHandle, chat_session_id: &str, turn: &TurnObserver) {
    if shutting_down() || !RUNTIME.may_be_bot(chat_session_id) {
        return;
    }
    let host = TauriHost::for_app(app);
    let executor = executor(app);
    let session = chat_session_id.to_string();
    let end: TurnEnd = turn.turn_end(false);
    let began = turn.began();
    tauri::async_runtime::spawn(async move {
        let live = host.session(&session).await;
        let end = TurnEnd {
            needs_attention: live.is_some_and(|s| s.needs_attention),
            ..end
        };
        executor.on_end_of_turn(&session, began, end).await;
    });
}

/// The owner pressed Stop; call it before the turn is interrupted.
pub(crate) async fn on_user_stop(app: &AppHandle, chat_session_id: &str) {
    if RUNTIME.may_be_bot(chat_session_id) {
        executor(app).on_user_stop(chat_session_id).await;
    }
}

/// A chat is about to be archived.
pub(crate) async fn on_session_closed(app: &AppHandle, chat_session_id: &str) {
    if RUNTIME.may_be_needed(chat_session_id) {
        executor(app).on_session_closed(chat_session_id).await;
    }
}

/// A workspace is about to be archived. Call it before its agents are stopped,
/// or the runs count as failed.
pub(crate) async fn stop_workspace_runs(app: &AppHandle, workspace_id: &str) {
    executor(app).stop_workspace_runs(workspace_id).await;
}

/// A workspace was just put to sleep: stop its runs, except a workflow that
/// only waits for the owner. Call it before its agents are stopped, as above.
pub(crate) async fn sleep_workspace_runs(app: &AppHandle, workspace_id: &str) {
    executor(app).sleep_workspace_runs(workspace_id).await;
}

/// A workspace is about to be deleted. Only writes to the database; the caller
/// ends the agents, and then calls [`forget_deleted`].
pub(crate) fn settle_workspace_runs(app: &AppHandle, workspace_id: &str) {
    if let Err(e) = executor(app).settle_workspace_runs(workspace_id) {
        tracing::warn!(target: "claudette::workflow", workspace_id, error = %e, "could not settle the runs of a workspace");
    }
}

/// Wait until no send into these sessions is on its way.
pub(crate) async fn wait_for_sends(app: &AppHandle, sessions: &[String]) {
    let host = TauriHost::for_app(app);
    let locks = host.session_locks();
    futures::future::join_all(sessions.iter().map(|s| locks.wait_for_send(s))).await;
}

/// A workspace is being deleted, and its runs were settled: wait until no
/// command of them runs in it.
pub(crate) async fn wait_for_commands(app: &AppHandle, workspace_id: &str) {
    executor(app).wait_for_commands(workspace_id).await;
}

/// Whether a send into the session is on its way, and may be starting its
/// agent.
pub(crate) fn is_sending(app: &AppHandle, session: &str) -> bool {
    TauriHost::for_app(app).session_locks().is_sending(session)
}

/// Workspaces were deleted, and their agents ended.
pub(crate) async fn forget_deleted(app: &AppHandle) {
    if let Err(e) = executor(app).forget_deleted().await {
        tracing::warn!(target: "claudette::workflow", error = %e, "could not forget deleted workspaces");
    }
}

/// The access of the bot `chat_session_id` belongs to, or `None` for any other
/// session. It limits the session, so it is always read from `db`: another
/// app process may have started the bot, and this one's memory would say no.
pub(crate) fn session_bot(
    db: &Database,
    chat_session_id: &str,
) -> Result<Option<BotPermission>, String> {
    RUNTIME
        .session_bot(db, chat_session_id)
        .map_err(|e| e.to_string())
}

/// Send a message to an agent's process, kept or new. Every one goes through
/// here: a bot's process is saved first, so that the next start of the app can
/// end it if this one crashes.
pub(crate) async fn send_to_agent<T>(
    db_path: &Path,
    chat_session_id: &str,
    to: SendTo,
    send: impl Future<Output = Result<T, String>>,
) -> Result<T, String> {
    RUNTIME
        .send_to_agent(db_path, chat_session_id, to, send)
        .await
}

/// A check found a bot's session in the database: the hooks apply to it from
/// now on.
pub(crate) fn note_bot_session(chat_session_id: &str) {
    RUNTIME.add_bot(chat_session_id);
}

/// Answers what a bot's session asks of the MCP bridge differently from an
/// ordinary chat: it reports there, and gets none of the tools
/// [`bot_tools::refusal`] names. `Err` hands the payload back.
pub(crate) async fn bot_payload(
    app: &AppHandle,
    chat_session_id: &str,
    payload: BridgePayload,
) -> Result<BridgeResponse, Box<BridgePayload>> {
    let access = match bot_access(&app.state::<AppState>().db_path, chat_session_id, &payload) {
        Ok(Some(access)) => access,
        Ok(None) => return Err(Box::new(payload)),
        Err(e) => {
            return Ok(BridgeResponse::err(format!(
                "could not check whether this session may use the tool: {e}"
            )));
        }
    };
    match payload {
        BridgePayload::FactoryToolList => Ok(BridgeResponse::data(
            "bot tools",
            bot_tools::report_tool_listing(),
        )),
        BridgePayload::FactoryTool { name, arguments } if name == REPORT_TOOL => {
            let report = bot_tools::report_argument(arguments);
            let executor = executor(app);
            let taken = executor.submit_report(chat_session_id, &report).await;
            tauri::async_runtime::spawn(async move { executor.drive(None).await });
            Ok(match taken {
                Ok(()) => BridgeResponse::data(REPORT_TOOL, json!({ "status": "reported" })),
                Err(e) => BridgeResponse::err(report_error(&e)),
            })
        }
        other => match bot_tools::refusal(&other, access) {
            Some(why) => Ok(BridgeResponse::err(why)),
            None => Err(Box::new(other)),
        },
    }
}

/// The access of the bot that asks for `payload`, when [`bot_payload`] may
/// have to answer it: a bot's session asks for one of the tools that differ
/// for bots. Reads no database for any other payload, such as a hook event for
/// every tool call of every chat.
fn bot_access(
    db_path: &Path,
    chat_session_id: &str,
    payload: &BridgePayload,
) -> Result<Option<BotPermission>, String> {
    if !bot_tools::differs_for_bots(payload) {
        return Ok(None);
    }
    let db = Database::open(db_path).map_err(|e| e.to_string())?;
    session_bot(&db, chat_session_id)
}

fn report_error(e: &ReportError) -> String {
    json!({ "code": e.code(), "message": e.to_string() }).to_string()
}

/// What the app does at its start: from here on the memory answers for every
/// session, also for those it does not know.
#[cfg(test)]
pub(crate) fn load_sessions_for_test(db: &Database) {
    RUNTIME.load_sessions(db).unwrap();
}

#[cfg(test)]
pub(crate) fn is_bots_for_test(
    db_path: &Path,
    chat_session_id: &str,
    payload: &BridgePayload,
) -> Result<bool, String> {
    bot_access(db_path, chat_session_id, payload).map(|access| access.is_some())
}

/// Make `chat_session_id` the session of a bot, as the executor does, without
/// telling this process.
#[cfg(test)]
pub(crate) fn make_bot_session_for_test(db: &Database, workspace_id: &str, chat_session_id: &str) {
    use claudette::workflow::store::{
        self, Bots, ClaimOwner, NewRun, claim_action, set_agent_session,
    };
    use claudette::workflow::{Event, Workflow};

    let workflow = Workflow::from_value(json!({
        "version": 1, "id": "w", "start": "ask",
        "steps": {
            "ask": { "type": "agents", "stage": "in_flight", "use": ["b"],
                     "access": "read", "report": "text", "on": { "answered": "done" } },
            "done": { "type": "end", "stage": "done" },
        }
    }))
    .unwrap();
    let bots = Bots::from([("b".to_string(), json!({}))]);
    let run = NewRun {
        workspace_id,
        chat_session_id,
        chat_message_id: None,
        message: None,
        quote: None,
        workflow: &workflow,
        bots: &bots,
        commit: None,
    };
    let run = store::create_run(db, &run).unwrap();
    let Applied::Changed(change) = store::apply_event(db, &run, &Event::Start, None).unwrap()
    else {
        panic!("the run did not start");
    };
    let action = &change.actions[0].id;
    let owner = ClaimOwner::new();
    claim_action(db, &run, action, &owner).unwrap().unwrap();
    assert!(set_agent_session(db, &run, action, &owner, chat_session_id, None).unwrap());
}

#[cfg(test)]
pub(crate) fn may_be_bot_for_test(chat_session_id: &str) -> bool {
    RUNTIME.may_be_bot(chat_session_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_check_that_cannot_read_the_database_refuses() {
        let dir = tempfile::tempdir().unwrap();
        // A directory is no database file.
        let monitor = BridgePayload::Monitor {
            task_id: "t".into(),
            until: None,
        };
        assert!(bot_access(dir.path(), "s", &monitor).is_err());
        // Nor is a document written then.
        let write = BridgePayload::DocUpdateMeta(Default::default());
        assert!(bot_access(dir.path(), "s", &write).is_err());
        // What no bot is refused needs no database.
        let question = BridgePayload::AskUser {
            questions: json!([]),
        };
        assert_eq!(bot_access(dir.path(), "s", &question), Ok(None));
    }

    /// The tray counts bot cards that ask, and only hears of them here.
    #[test]
    fn a_changed_run_reaches_the_tray() {
        let source = include_str!("mod.rs");
        let body = &source[source.find("fn run_updated(").unwrap()..];
        let body = &body[..body.find("\n    }\n").unwrap()];
        let call = "crate::tray::workflow_run_changed(&self.app, &db);";
        assert_eq!(body.matches(call).count(), 1);
    }

    /// Every place the chat tells the executor something. A missing one leaves
    /// a run open, or a bot at a level nobody chose.
    #[test]
    fn the_chat_calls_every_hook() {
        let count = |source: &str, call: &str| source.matches(call).count();
        let turns = include_str!("../factory/orchestrator.rs");
        assert_eq!(count(turns, "commands::workflow::on_turn_end("), 1);
        // The executor tells a late end by when its turn began.
        let hooks = include_str!("mod.rs");
        let end = &hooks[hooks.find("pub(crate) fn on_turn_end(").unwrap()..];
        let end = &end[..end.find("\n}\n").unwrap()];
        assert_eq!(count(end, "let began = turn.began();"), 1);
        assert_eq!(count(end, ".on_end_of_turn(&session, began, end)"), 1);
        // Every send asks `factory_session` for its level; tests there check it.
        // It has the bot from `session_info`, and asks the database only once.
        let start = turns.find("fn factory_session(").unwrap();
        let send = &turns[start..][..turns[start..].find("\n}\n").unwrap()];
        assert_eq!(count(send, "session_info(db, chat_session_id)"), 1);
        assert_eq!(count(send, "commands::workflow::note_bot_session("), 1);
        assert_eq!(count(turns, "session_bot("), 0);
        let stop = include_str!("../chat/lifecycle.rs");
        let hook = stop.find("commands::workflow::on_user_stop(").unwrap();
        assert!(hook < stop.find("halt_turn_then_end(\n").unwrap());
        let close = include_str!("../chat/session.rs");
        let hook = close
            .find("commands::workflow::on_session_closed(")
            .unwrap();
        assert!(hook < close.find("archive_chat_session_only(").unwrap());
        let archive = include_str!("../workspace.rs");
        let body = &archive[archive.find("async fn archive_workspace_inner(").unwrap()..];
        let hook = body
            .find("commands::workflow::stop_workspace_runs(")
            .unwrap();
        assert!(hook < body.find("agent::stop_agent(").unwrap());
        let sink = include_str!("../../agent_mcp_sink.rs");
        assert_eq!(count(sink, "commands::workflow::bot_payload("), 1);
        // Approvals: the ceiling asks the database about every session, and
        // Codex-mapped levels are gated.
        let approvals = include_str!("../chat/interaction.rs");
        let start = approvals.find("fn check_review_approval_ceiling(").unwrap();
        let ceiling = &approvals[start..][..approvals[start..].find("\n}\n").unwrap()];
        assert_eq!(
            count(ceiling, "review_approval_refusal(&db, session_id)"),
            1
        );
        assert_eq!(count(ceiling, "commands::workflow::note_bot_session("), 1);
        assert_eq!(count(ceiling, "return"), 0);
        let send = include_str!("../chat/send.rs");
        // The workspace's name is only claimed by the function that knows bots.
        let claim = "claim_auto_rename(&db, &workspace_id, &factory_session)";
        assert_eq!(count(send, claim), 1);
        assert_eq!(count(send, "claim_branch_auto_rename("), 0);
        let gated =
            "factory_session.gated_level(CodexPermissionLevel::from_claudette_level(level))";
        assert_eq!(count(send, gated), 1);
        assert_eq!(
            count(send, "CodexPermissionLevel::from_claudette_level("),
            1
        );
    }
    /// Every way a bot's session ends: its run is settled first, then the
    /// session of an editing bot is ended with everything it started, and only
    /// then come the steps that need that.
    #[test]
    fn a_bots_run_is_settled_before_its_session_ends() {
        let in_order = |source: &str, body: &str, steps: &[&str]| {
            let source = &source[source.find(body).unwrap_or_else(|| panic!("{body}"))..];
            let mut from = 0;
            for step in steps {
                let found = source[from..].find(step);
                from += found.unwrap_or_else(|| panic!("{body}: {step}"));
            }
        };
        let (stop, bot) = ("workflow::on_user_stop(", "::end_editing_bot(");
        let (runs, bots) = ("workflow::stop_workspace_runs(", "::end_editing_bots(");
        // A login ends the agents that hold the old credentials.
        let sweep = include_str!("../agent_backends/login_sweep.rs");
        let steps = ["drop_chats(", stop, "end_editing_bot(app, &bot"];
        in_order(sweep, "async fn drop_agents(", &steps);
        let logins = include_str!("../agent_backends/mod.rs");
        for (login, kind) in [
            ("launch_codex_login(", "CodexAppServer"),
            ("launch_antigravity_login(", "AntigravityAcp"),
        ] {
            let sweep = format!("login_sweep::drop_agents(&app, AgentHarnessKind::{kind}");
            in_order(logins, login, &["child.wait()", &sweep]);
        }
        // Nothing there takes a session's agent in another way.
        assert!(!logins.contains("persistent_session = None;"));
        // A pull request's new code replaces that of the workspace.
        let review = include_str!("../review_workspace.rs");
        let steps = [runs, "put_on_agent("];
        in_order(review, "async fn create_inner(", &steps);
        let steps = [runs, "WorkspaceSessions(self.state)"];
        in_order(review, "async fn stop_sessions(", &steps);
        let trust = include_str!("../workspace_code_trust.rs");
        let steps = ["::end_editing_bots_quietly(", "stop_workspace_agents("];
        in_order(trust, "async fn stop_agents(", &steps);

        let lifecycle = include_str!("../chat/lifecycle.rs");
        let body = "async fn reset_agent_session(";
        in_order(lifecycle, body, &[stop, bot, "agents.remove("]);
        let body = "async fn prepare_cross_harness_migration(";
        in_order(lifecycle, body, &[stop, bot, "migrate_session_harness("]);
        let checkpoint = include_str!("../chat/checkpoint.rs");
        let steps = [stop, bot, "restore_to_commit(", "apply_migration_to"];
        in_order(checkpoint, "async fn rollback_to_checkpoint(", &steps);
        let steps = [stop, bot, "restore_to_commit(", "agents.remove("];
        in_order(checkpoint, "async fn clear_conversation(", &steps);
        let close = "workflow::on_session_closed(";
        let session = include_str!("../chat/session.rs");
        in_order(
            session,
            "async fn archive_chat_session(",
            &[close, bot, "turn_usage::forget("],
        );

        let sleep = include_str!("../workspace_sleep.rs");
        // A workflow that only waits for the owner is kept.
        let some = "workflow::sleep_workspace_runs(";
        let steps = ["set_sleeping(", some, bots, "stop_workspace_agents(id"];
        in_order(sleep, "async fn sleep_workspace_inner(", &steps);
        let workspace = include_str!("../workspace.rs");
        let steps = [runs, bots, "agents.remove(", "ops_workspace::archive("];
        in_order(workspace, "async fn archive_workspace_inner(", &steps);
        // No agent is left in a worktree that is gone. That new turns are held
        // back meanwhile is tested in `auto_archive.rs`.
        let scm = include_str!("../scm.rs");
        let steps = ["archive_when_idle(", "remove_merged_workspace("];
        in_order(scm, "async fn auto_archive_workspace(", &steps);
        let steps = [runs, bots, "agents.remove(", "ops_workspace::archive("];
        in_order(scm, "async fn remove_merged_workspace(", &steps);
        let all = "end_workspace_sessions(";
        let steps = [runs, all, "remove_worktree(", "forget_deleted("];
        in_order(
            include_str!("../repository.rs"),
            "async fn remove_repository(",
            &steps,
        );
        let delete = include_str!("../workspace_delete.rs");
        in_order(
            delete,
            "async fn delete_workspace_inner(",
            &["settle_workspace_runs("],
        );
        let steps = [
            all,
            "wait_for_sends(",
            all,
            "wait_for_commands(",
            "forget_deleted(",
            "remove_worktree_and",
        ];
        in_order(delete, "async fn run_background_cleanup(", &steps);
        // A bot's send that comes too late does not wake the workspace.
        let steps = [
            "send_wakes(ws.sleeping, never_wakes",
            "wake_workspace_inner(",
        ];
        in_order(
            include_str!("../chat/send.rs"),
            "async fn send_chat_message(",
            &steps,
        );
    }
}
