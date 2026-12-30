//! In-process host for "Share this machine".
//!
//! The WSS transport, pairing, and TLS come from `claudette-server`; request
//! handling and events come from this app. Remote clients therefore drive
//! the same command core (and the same live agent sessions) as the local
//! window, instead of a second agent runtime in a child process.
//!
//! Wire protocol: method names and snake_case params match the standalone
//! server (`src-server/src/handler.rs`), so a client behaves the same
//! against a desktop host and a headless one. Methods not handled here fall
//! through to the CLI's IPC dispatch (`ipc::dispatch_remote`).
//!
//! Every call arrives already checked against the caller's role
//! ([`claudette::remote_access`]): only methods in its table, at the
//! caller's role, get here, so the IPC fall-through is not the full CLI
//! surface.

use std::sync::Mutex;

use serde_json::{Value, json};
use tauri::{AppHandle, EventId, Listener, Manager};
use tokio::sync::broadcast;

use claudette::db::Database;
use claudette::remote_access::AuthorizedCall;
use claudette::rpc::RpcError;
use claudette_server::RpcHost;

use crate::state::AppState;

/// Local Tauri events re-broadcast to paired clients. Each carries the
/// workspace / session / PTY ID a client needs to route it.
const FORWARDED_EVENTS: &[&str] = &[
    "agent-stream",
    "subagent-run-updated",
    "subagent-control-resolved",
    "subagent-runs-invalidated",
    // argv is stripped in `outbound_envelope`.
    claudette::process_watch::EVENT_NAME,
    // command reduced to its program, log_path dropped, in `outbound_envelope`.
    crate::commands::chat::child_runs::CHILD_RUN_UPDATED_EVENT,
    "agent-permission-prompt",
    "agent-background-task",
    "agent-task-output",
    "agent-attachment-created",
    "agent-conclusion-created",
    "checkpoint-created",
    "chat-turn-started",
    "chat-turn-settings",
    "chat-system-message",
    "chat-session-created",
    "chat-session-archived",
    "session-renamed",
    "workspace-renamed",
    "workspaces-changed",
    crate::commands::review_workspace::LINK_UPDATED_EVENT,
    "workspace_env_progress",
    "workflow-activity-status",
    "pty-output",
    "pty-exit",
    claudette::ops::inbox::INBOX_CHANGED_EVENT,
    // The factory board's refresh signal; `{factory_id}`.
    "factory-updated",
    // Who is in which workspace (#1127), from `crate::presence`.
    claudette::presence::PRESENCE_EVENT,
];

/// Capacity of the outbound event bus. Matches the standalone server.
const EVENT_CHANNEL_CAPACITY: usize = 4096;

pub struct TauriRpcHost {
    app: AppHandle,
    events: broadcast::Sender<Value>,
    listeners: Mutex<Vec<EventId>>,
}

impl TauriRpcHost {
    /// Create the host and start mirroring [`FORWARDED_EVENTS`] onto its
    /// event bus. Call [`Self::detach`] when the server stops.
    pub fn attach(app: AppHandle) -> std::sync::Arc<Self> {
        let events = broadcast::channel(EVENT_CHANNEL_CAPACITY).0;
        let host = std::sync::Arc::new(Self {
            app: app.clone(),
            events: events.clone(),
            listeners: Mutex::new(Vec::new()),
        });
        let mut ids = Vec::with_capacity(FORWARDED_EVENTS.len());
        for &name in FORWARDED_EVENTS {
            let tx = events.clone();
            ids.push(app.listen_any(name, move |event| {
                if let Some(envelope) = outbound_envelope(name, event.payload()) {
                    let _ = tx.send(envelope);
                }
            }));
        }
        if let Ok(mut listeners) = host.listeners.lock() {
            *listeners = ids;
        }
        crate::mobile_rpc::inbox::start(&app);
        host
    }

    /// A host that only carries out calls: no event reaches its bus.
    pub fn without_events(app: AppHandle) -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self {
            app,
            events: broadcast::channel(1).0,
            listeners: Mutex::new(Vec::new()),
        })
    }

    /// Stop mirroring local events.
    pub fn detach(&self) {
        let Some(ids) = crate::mobile_rpc::inbox::take_attached(&self.listeners) else {
            return;
        };
        crate::mobile_rpc::inbox::stop(&self.app);
        for id in ids {
            self.app.unlisten(id);
        }
    }

    fn state(&self) -> tauri::State<'_, AppState> {
        self.app.state::<AppState>()
    }
}

/// Build the `{"event", "payload"}` envelope for a local event, or `None`
/// when it shouldn't leave this machine.
///
/// Events that arrived *from* another machine (the desktop client tags them
/// with `remote_connection_id`) are dropped: re-broadcasting them would
/// loop when two machines are paired with each other.
fn outbound_envelope(name: &str, raw_payload: &str) -> Option<Value> {
    let mut payload: Value = serde_json::from_str(raw_payload).ok()?;
    if payload.get("remote_connection_id").is_some() {
        return None;
    }
    // The mobile client reads `session_id` on agent-stream; the desktop
    // reads `chat_session_id`. Same aliasing as the standalone server.
    if name == "agent-stream"
        && let Some(obj) = payload.as_object_mut()
        && let Some(id) = obj.get("chat_session_id").cloned()
    {
        obj.entry("session_id").or_insert(id);
    }
    if name == claudette::process_watch::EVENT_NAME {
        claudette::process_watch::redact_for_remote(&mut payload);
    }
    if name == crate::commands::chat::child_runs::CHILD_RUN_UPDATED_EVENT {
        claudette::child_run::remote::redact_for_remote(&mut payload);
    }
    Some(json!({ "event": name, "payload": payload }))
}

/// Whether a chat's live agent runs tools without asking. `None` when no
/// agent process is running (the next turn spawns at the level it is sent
/// with) or the level it was spawned with is unknown.
fn live_agent_bypasses_approval(session: &crate::state::AgentSessionState) -> Option<bool> {
    if session.persistent_session.is_none() && session.active_pid.is_none() {
        return None;
    }
    let tools = &session.session_allowed_tools;
    (!tools.is_empty()).then(|| claudette::permissions::is_bypass_tools(tools))
}

fn str_param(params: &Value, key: &str) -> Result<String, String> {
    params
        .get(key)
        .and_then(|v| v.as_str())
        .map(String::from)
        .ok_or_else(|| format!("missing {key}"))
}

fn chat_session_param(params: &Value) -> Result<String, String> {
    str_param(params, "chat_session_id").or_else(|_| str_param(params, "session_id"))
}

fn u64_param(params: &Value, key: &str) -> Result<u64, String> {
    params
        .get(key)
        .and_then(|v| v.as_u64())
        .ok_or_else(|| format!("missing {key}"))
}

fn u16_param_or(params: &Value, key: &str, default: u16) -> u16 {
    params
        .get(key)
        .and_then(|v| v.as_u64())
        .and_then(|n| u16::try_from(n).ok())
        .unwrap_or(default)
}

fn to_value<T: serde::Serialize>(value: T) -> Result<Value, String> {
    serde_json::to_value(value).map_err(|e| e.to_string())
}

#[async_trait::async_trait]
impl RpcHost for TauriRpcHost {
    async fn dispatch(&self, call: AuthorizedCall) -> Result<Value, String> {
        use crate::commands;

        let (caller, method, mut params) = call.into_parts();
        let method = method.as_str();
        let app = &self.app;
        // Whether this call is the factory owner's own (D34: an owner's
        // send releases a lead's held wakes, an owner's stop holds them) is
        // decided from the role the call was authorized with, never from a
        // param: below Owner, every method here runs as not the owner's.
        let serve = async {
            match method {
                "presence.update" | "presence.leave" => {
                    let db = Database::open(&self.state().db_path).ok();
                    claudette::presence::serve_remote_call(
                        &crate::presence::hub(app),
                        db.as_ref(),
                        &caller,
                        method,
                        &params,
                    )
                }
                "load_initial_data" => {
                    to_value(commands::data::load_initial_data(self.state()).await?)
                }
                "load_chat_history" => to_value(
                    commands::chat::send::load_chat_history(
                        chat_session_param(&params)?,
                        self.state(),
                    )
                    .await?,
                ),
                "load_diff_files" => to_value(
                    commands::diff::load_diff_files(
                        str_param(&params, "workspace_id")?,
                        self.state(),
                    )
                    .await?,
                ),
                "load_file_diff" => to_value({
                    self.confine_diff(&params, "merge_base")?;
                    commands::diff::load_file_diff(
                        str_param(&params, "worktree_path")?,
                        str_param(&params, "merge_base")?,
                        str_param(&params, "file_path")?,
                        params
                            .get("diff_layer")
                            .and_then(|v| v.as_str())
                            .map(String::from),
                    )
                    .await?
                }),
                "load_commit_file_diff" => to_value({
                    self.confine_diff(&params, "commit_hash")?;
                    commands::diff::load_commit_file_diff(
                        str_param(&params, "worktree_path")?,
                        str_param(&params, "commit_hash")?,
                        str_param(&params, "file_path")?,
                    )
                    .await?
                }),
                "prepare_cross_harness_migration" => {
                    commands::chat::lifecycle::prepare_cross_harness_migration(
                        chat_session_param(&params)?,
                        app.clone(),
                        self.state(),
                    )
                    .await?;
                    Ok(json!(null))
                }
                "read_plan_file" => {
                    to_value(commands::plan::read_plan_file(str_param(&params, "path")?).await?)
                }
                "restore_workspace" => {
                    let id = str_param(&params, "workspace_id")?;
                    let worktree_path =
                        commands::workspace::restore_workspace(id, app.clone(), self.state())
                            .await?;
                    Ok(json!({ "worktree_path": worktree_path }))
                }
                "submit_agent_answer" => {
                    crate::ipc::submit_remote_answer(app, &params, caller.role).await
                }
                "submit_agent_approval" => {
                    commands::chat::interaction::submit_agent_approval(
                        chat_session_param(&params)?,
                        str_param(&params, "tool_use_id")?,
                        params
                            .get("approved")
                            .and_then(|v| v.as_bool())
                            .ok_or("missing approved")?,
                        params
                            .get("reason")
                            .and_then(|v| v.as_str())
                            .map(String::from),
                        params
                            .get("option_id")
                            .or_else(|| params.get("optionId"))
                            .and_then(|v| v.as_str())
                            .map(String::from),
                        app.clone(),
                        self.state(),
                    )
                    .await?;
                    Ok(json!(null))
                }
                "list_chat_child_processes" => {
                    let watch = app.state::<claudette::process_watch::ChildProcessWatch>();
                    let mut value = to_value(watch.snapshot(&chat_session_param(&params)?))?;
                    claudette::process_watch::redact_for_remote(&mut value);
                    Ok(value)
                }
                "list_child_runs" => {
                    commands::chat::child_runs::remote_list(app, &chat_session_param(&params)?)
                }
                "request_child_run_stop" => commands::chat::child_runs::remote_request_stop(
                    app,
                    &chat_session_param(&params)?,
                    &str_param(&params, "id")?,
                ),
                "spawn_pty" => self.spawn_pty(&params).await,
                "write_pty" => {
                    let data: Vec<u8> = params
                        .get("data")
                        .cloned()
                        .map(serde_json::from_value)
                        .transpose()
                        .map_err(|e| format!("invalid data: {e}"))?
                        .unwrap_or_default();
                    crate::pty::write_pty(u64_param(&params, "pty_id")?, data, self.state())
                        .await?;
                    Ok(json!(null))
                }
                "resize_pty" => {
                    crate::pty::resize_pty(
                        u64_param(&params, "pty_id")?,
                        u16_param_or(&params, "cols", 80),
                        u16_param_or(&params, "rows", 24),
                        self.state(),
                    )
                    .await?;
                    Ok(json!(null))
                }
                "close_pty" => {
                    crate::pty::close_pty(u64_param(&params, "pty_id")?, self.state()).await?;
                    Ok(json!(null))
                }
                // Mobile-facing methods live in their own module (`mobile_rpc.rs`).
                m if crate::mobile_rpc::handles(m) => {
                    crate::mobile_rpc::dispatch(app, m, &params).await
                }
                _ => {
                    // The standalone server's `create_workspace` takes
                    // `repository_id`; the IPC handler takes `repo_id`.
                    if matches!(method, "create_workspace" | "create_review_workspace")
                        && params.get("repo_id").is_none()
                        && let Some(repo_id) = params.get("repository_id").cloned()
                        && let Some(obj) = params.as_object_mut()
                    {
                        obj.insert("repo_id".into(), repo_id);
                    }
                    crate::ipc::dispatch_remote(app, method, &params).await
                }
            }
        };
        crate::commands::factory::orchestrator::as_remote_caller(&caller, serve).await
    }

    /// Factory methods keep their `{code, message}` error, as over the
    /// local IPC; everything else is [`Self::dispatch`].
    /// Takes the [`AuthorizedCall`] like [`Self::dispatch`]: the role and
    /// scope checks already ran, and the factory branch reads the checked
    /// (possibly rewritten) method and params, never the raw request.
    async fn dispatch_rpc(&self, call: AuthorizedCall) -> Result<Value, RpcError> {
        use crate::commands::factory::ipc as factory_ipc;
        use crate::commands::factory::orchestrator::as_remote_caller;
        let factory = factory_ipc::dispatch(&self.app, call.method(), call.params());
        if let Some(result) = as_remote_caller(call.caller(), factory).await {
            return result.map_err(factory_ipc::rpc_error);
        }
        self.dispatch(call).await.map_err(|message| RpcError {
            code: -1,
            message,
            data: None,
        })
    }

    fn subscribe(&self) -> broadcast::Receiver<Value> {
        self.events.subscribe()
    }

    async fn session_bypasses_approval(&self, chat_session_id: &str) -> Option<bool> {
        let state = self.state();
        let agents = state.agents.read().await;
        live_agent_bypasses_approval(agents.get(chat_session_id)?)
    }

    fn db_path(&self) -> Option<std::path::PathBuf> {
        Some(self.state().db_path.clone())
    }

    fn prompted_chat(&self, method: &str, params: &Value) -> Option<String> {
        desktop_prompted_chat(method, params)
    }

    fn started_runs(&self, method: &str, result: &Value) -> Vec<String> {
        desktop_started_runs(method, result)
    }

    fn work_host(&self) -> &'static str {
        crate::commands::remote_work::HOST
    }

    async fn has_live_agent(&self, chat_session_id: &str) -> bool {
        let state = self.state();
        let agents = state.agents.read().await;
        agents
            .get(chat_session_id)
            .is_some_and(|s| s.persistent_session.is_some() || s.active_pid.is_some())
    }

    async fn is_starting_agent(&self, chat_session_id: &str) -> bool {
        crate::commands::workflow::is_sending(&self.app, chat_session_id)
    }

    async fn end_agent(&self, chat_session_id: &str) -> Result<(), String> {
        crate::commands::remote_work::end_agent(&self.app, chat_session_id).await
    }

    fn people_removed(&self, removed: &claudette::remote_work::Removed) {
        for factory in &removed.factories {
            crate::commands::factory::manage::emit_updated(&self.app, factory);
        }
        if removed.routines > 0 {
            crate::commands::scheduling::notify_schedules_changed(&self.app);
        }
    }

    fn caller_left(&self, caller: &claudette::remote_access::CallerContext) {
        crate::presence::hub(&self.app).leave(&claudette::presence::participant_key(caller));
    }
}

/// The runs a factory call started (#1210): one `SpawnedRun` for a spawn or
/// a resumed run, a list of them for a review round.
pub(crate) fn desktop_started_runs(method: &str, result: &Value) -> Vec<String> {
    let spawned = match method {
        "factory_run_spawn" | "factory_run_resume" => std::slice::from_ref(result),
        "factory_review_spawn" => result.as_array().map(Vec::as_slice).unwrap_or_default(),
        _ => return Vec::new(),
    };
    spawned
        .iter()
        .filter_map(|s| s["run"]["id"].as_str())
        .map(String::from)
        .collect()
}

/// The chat the desktop's IPC handlers act on: `send_chat_message` and
/// `send_chat_photos` read `session_id` first (`parse_send_chat_params`),
/// steering reads `chat_session_id` first (`param_chat_session_id`).
fn desktop_prompted_chat(method: &str, params: &Value) -> Option<String> {
    if claudette::remote_access::is_prompt_method(method) {
        claudette_server::host::chat_id_preferring(params, "session_id", "chat_session_id")
    } else {
        claudette_server::host::chat_id_preferring(params, "chat_session_id", "session_id")
    }
}

impl TauriRpcHost {
    /// Refuse a diff request whose caller-supplied worktree isn't one of
    /// this machine's workspaces, whose file leaves it, or whose revision
    /// (`rev_key`) would be read as a git option.
    fn confine_diff(&self, params: &Value, rev_key: &str) -> Result<(), String> {
        let db = Database::open(&self.state().db_path).map_err(|e| e.to_string())?;
        claudette::remote_access::confine::diff_request(
            &db,
            &str_param(params, "worktree_path")?,
            &str_param(params, "file_path")?,
            &str_param(params, rev_key)?,
        )
        .map_err(|e| e.to_string())
    }

    /// Open a shell in a workspace. Params: `workspace_id`, optional `cwd`
    /// (defaults to the worktree), `rows`, `cols`. Returns `{"pty_id"}`;
    /// output arrives as `pty-output` events.
    async fn spawn_pty(&self, params: &Value) -> Result<Value, String> {
        let workspace_id = str_param(params, "workspace_id")?;
        let (workspace, repo) = {
            let db = Database::open(&self.state().db_path).map_err(|e| e.to_string())?;
            let workspace = db
                .list_workspaces()
                .map_err(|e| e.to_string())?
                .into_iter()
                .find(|w| w.id == workspace_id)
                .ok_or("Workspace not found")?;
            let repo = db
                .get_repository(&workspace.repository_id)
                .map_err(|e| e.to_string())?
                .ok_or("Repository not found")?;
            (workspace, repo)
        };
        let worktree_path = workspace
            .worktree_path
            .clone()
            .ok_or("Workspace has no worktree")?;
        let cwd = params
            .get("cwd")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(String::from)
            .unwrap_or_else(|| worktree_path.clone());
        let default_branch = match repo.base_branch.clone() {
            Some(branch) => branch,
            None => claudette::git::default_branch(&repo.path, repo.default_remote.as_deref())
                .await
                .unwrap_or_else(|_| "main".into()),
        };

        let pty_id = crate::pty::spawn_pty(
            cwd,
            workspace.name.clone(),
            workspace.id.clone(),
            repo.path.clone(),
            default_branch,
            workspace.branch_name.clone(),
            self.app.clone(),
            self.state(),
        )
        .await?;
        let _ = crate::pty::resize_pty(
            pty_id,
            u16_param_or(params, "cols", 80),
            u16_param_or(params, "rows", 24),
            self.state(),
        )
        .await;
        Ok(json!({ "pty_id": pty_id }))
    }
}

#[cfg(test)]
mod tests {
    /// #1178: only the chat the desktop's handler acts on is recorded.
    #[test]
    fn the_prompted_chat_is_the_one_the_desktop_handler_reads() {
        let both = serde_json::json!({"chat_session_id": "a", "session_id": "b"});
        for method in claudette::remote_access::PROMPT_METHODS {
            assert_eq!(
                super::desktop_prompted_chat(method, &both).as_deref(),
                Some("b"),
                "{method}"
            );
        }
        assert_eq!(
            super::desktop_prompted_chat("steer_queued_chat_message", &both).as_deref(),
            Some("a")
        );
        let one = serde_json::json!({"chat_session_id": "a"});
        assert_eq!(
            super::desktop_prompted_chat("send_chat_message", &one).as_deref(),
            Some("a")
        );
    }

    use super::*;

    #[test]
    fn outbound_envelope_aliases_session_id_on_agent_stream() {
        let env = outbound_envelope(
            "agent-stream",
            r#"{"workspace_id":"w","chat_session_id":"c","event":{}}"#,
        )
        .unwrap();
        assert_eq!(env["event"], "agent-stream");
        assert_eq!(env["payload"]["chat_session_id"], "c");
        assert_eq!(env["payload"]["session_id"], "c");
    }

    #[test]
    fn outbound_envelope_drops_events_relayed_from_another_machine() {
        assert!(
            outbound_envelope(
                "agent-stream",
                r#"{"chat_session_id":"c","remote_connection_id":"peer"}"#
            )
            .is_none()
        );
    }

    #[test]
    fn paired_clients_get_factory_updates() {
        assert!(FORWARDED_EVENTS.contains(&"factory-updated"));
        let env = outbound_envelope("factory-updated", r#"{"factory_id":"f1"}"#).unwrap();
        assert_eq!(
            env,
            json!({"event": "factory-updated", "payload": {"factory_id": "f1"}})
        );
    }

    /// A factory refusal reaches a paired client as the IPC shape: the
    /// message, plus `{code, message}` in `data`.
    #[test]
    fn factory_errors_keep_their_code_for_paired_clients() {
        let err = crate::commands::factory::manage::CommandError::new("not_found", "no factory");
        let wire = claudette_server::handler::rpc_envelope_with_data(
            json!(7),
            Err(crate::commands::factory::ipc::rpc_error(err)),
        );
        assert_eq!(
            wire,
            json!({"id": 7, "error": {
                "code": -1,
                "message": "no factory",
                "data": {"code": "not_found", "message": "no factory"},
            }})
        );
    }

    /// `dispatch_rpc` sends factory methods to the factory module before
    /// anything else, so their errors are never flattened to a string.
    #[test]
    fn factory_methods_are_dispatched_with_their_error_shape() {
        let src = include_str!("remote_host.rs");
        let body = &src[src.find("async fn dispatch_rpc(").unwrap()..];
        let factory = body
            .find("factory_ipc::dispatch(&self.app, call.method(), call.params())")
            .unwrap();
        let mapped = body.find("result.map_err(factory_ipc::rpc_error)").unwrap();
        let rest = body.find("self.dispatch(call)").unwrap();
        assert!(factory < mapped && mapped < rest);
    }

    /// Every method this host serves, and the factory branch, runs inside
    /// `as_remote_caller` with the authorized caller, so only an Owner's
    /// own call can hold or release a factory lead's wakes (D34). The
    /// decision itself is tested in `orchestrator_tests`.
    #[test]
    fn every_remote_call_runs_as_its_authorized_caller() {
        let src = include_str!("remote_host.rs");
        let dispatch = &src[src
            .find("async fn dispatch(&self, call: AuthorizedCall)")
            .unwrap()..];
        let dispatch = &dispatch[..dispatch.find("async fn dispatch_rpc(").unwrap()];
        assert!(dispatch.contains("let (caller, method, mut params) = call.into_parts();"));
        let serve = dispatch.find("let serve = async {").unwrap();
        let first_arm = dispatch.find("\"load_initial_data\" =>").unwrap();
        let wrapped = dispatch
            .find("crate::commands::factory::orchestrator::as_remote_caller(&caller, serve).await")
            .unwrap();
        assert!(serve < first_arm && first_arm < wrapped);
        let rpc = &src[src.find("async fn dispatch_rpc(").unwrap()..];
        let rpc = &rpc[..rpc.find("fn subscribe(").unwrap()];
        assert!(rpc.contains("as_remote_caller(call.caller(), factory).await"));
    }

    #[test]
    fn outbound_envelope_strips_child_process_argv() {
        let env = outbound_envelope(
            claudette::process_watch::EVENT_NAME,
            r#"{"chat_session_id":"c","sampled_at":1,"processes":[{"pid":2,"ppid":1,"name":"claude","argv_summary":"claude -p --key=secret","agent_cli":"claude","started_at_ms":null}]}"#,
        )
        .unwrap();
        assert!(!env.to_string().contains("secret"));
        assert!(env["payload"]["processes"][0].get("argv_summary").is_none());
        assert_eq!(env["payload"]["processes"][0]["agent_cli"], "claude");
    }

    #[test]
    fn outbound_envelope_leaves_other_events_untouched() {
        let env = outbound_envelope("pty-exit", r#"{"pty_id":3}"#).unwrap();
        assert_eq!(env, json!({"event": "pty-exit", "payload": {"pty_id": 3}}));
    }

    #[test]
    fn outbound_envelope_reduces_child_runs_to_their_program() {
        let env = outbound_envelope(
            crate::commands::chat::child_runs::CHILD_RUN_UPDATED_EVENT,
            r#"{"id":"r1","session_id":"c","name":"review","command":"/usr/local/bin/claude -p --api-key=s3cret","harness":"claude","pid":42,"status":"running","exit_code":null,"summary":null,"log_path":"/Users/me/Library/claudette/child-runs/r1.log","started_at":"t","updated_at":"t","finished_at":null,"stop_requested":false}"#,
        )
        .unwrap();
        assert!(!env.to_string().contains("s3cret"));
        assert!(!env.to_string().contains("child-runs"));
        assert_eq!(env["payload"]["command"], "claude");
        assert!(env["payload"].get("log_path").is_none());
        assert_eq!(env["payload"]["session_id"], "c");
        assert_eq!(env["payload"]["status"], "running");
    }

    /// The fall-through serves `ipc::METHODS` to paired devices; each needs
    /// a row in the remote role table or it is refused for everyone.
    /// (`src-server/tests/remote_method_coverage.rs` also checks this, and
    /// this host's own arms, in CI.)
    #[test]
    fn every_ipc_method_has_a_remote_role() {
        let missing: Vec<&str> = crate::ipc::METHODS
            .iter()
            .chain(crate::commands::factory::ipc::METHODS)
            .chain(crate::commands::factory::start::ipc_methods())
            .copied()
            // Documents are the local CLI's only (D14) and have no row.
            .filter(|m| !claudette::remote_access::methods::LOCAL_CLI_ONLY_METHODS.contains(m))
            .filter(|m| claudette::remote_access::methods::required_role(m).is_none())
            .collect();
        assert!(missing.is_empty(), "no remote role for {missing:?}");
    }

    #[test]
    fn a_live_agent_bypasses_approval_only_when_spawned_at_full() {
        use crate::ipc::tests::fresh_agent_state;
        let running = |tools: &[&str]| {
            let mut s = fresh_agent_state("cli", Some(42));
            s.session_allowed_tools = tools.iter().map(|t| t.to_string()).collect();
            s
        };
        assert_eq!(live_agent_bypasses_approval(&running(&["*"])), Some(true));
        assert_eq!(
            live_agent_bypasses_approval(&running(&["Read", "Write", "Edit"])),
            Some(false)
        );
        // Running, but its level is unknown.
        assert_eq!(live_agent_bypasses_approval(&running(&[])), None);
        // Nothing running: the next turn spawns at the level it is sent with.
        let mut idle = running(&["*"]);
        idle.active_pid = None;
        assert_eq!(live_agent_bypasses_approval(&idle), None);
    }

    /// Every event this host forwards has a role: unlisted events reach
    /// Owners only, which would silently hide them from every other role.
    #[test]
    fn every_forwarded_event_has_a_remote_role() {
        let missing: Vec<&str> = FORWARDED_EVENTS
            .iter()
            .copied()
            .filter(|e| {
                !claudette::remote_access::events::REMOTE_EVENTS
                    .iter()
                    .any(|(name, _)| name == e)
            })
            .collect();
        assert!(missing.is_empty(), "no remote role for events {missing:?}");
    }

    #[test]
    fn child_run_updates_are_forwarded_to_paired_clients() {
        assert!(
            FORWARDED_EVENTS.contains(&crate::commands::chat::child_runs::CHILD_RUN_UPDATED_EVENT)
        );
    }
}
