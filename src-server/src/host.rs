//! The seam between the WSS transport and whatever actually serves requests.
//!
//! The standalone `claudette-server` binary serves requests from its own
//! [`ServerState`] via [`crate::handler`]. The desktop app's "Share this
//! machine" runs the same transport in-process but implements [`RpcHost`]
//! on top of its own command core, so remote clients drive exactly the same
//! agent sessions the local window shows.
//!
//! Every call reaches a host as a [`AuthorizedCall`], which only
//! [`claudette::remote_access::authorize`] can produce: the caller's role
//! is checked against the shared method table before any host sees the
//! call, whichever host and whichever acceptor.

use std::path::PathBuf;
use std::sync::Arc;

use claudette::attribution::ClaimError;
use claudette::db::Database;
use claudette::factory::starter::Starter;
use claudette::remote_access::scope::{self, ScopeEnv};
use claudette::remote_access::{self, AccessDenied, AuthorizedCall, CallerContext};
use claudette::remote_work::{ChatStart, StartedBy, starting_runs};

use tokio::sync::broadcast;

use crate::ws::ServerState;

/// Serves JSON-RPC requests and publishes server-pushed events for the WSS
/// transport.
// `async_trait` adds `#[must_use]` to the boxed futures it generates, which
// newer clippy flags as `double_must_use`; nothing to fix in our code.
#[allow(clippy::double_must_use)]
#[async_trait::async_trait]
pub trait RpcHost: Send + Sync + 'static {
    /// Handle one request that passed the role check. `Err` becomes a
    /// JSON-RPC error response.
    async fn dispatch(&self, call: AuthorizedCall) -> Result<serde_json::Value, String>;

    /// As [`Self::dispatch`], with an error that can carry structured
    /// `data` (the desktop's factory methods return `{code, message}`
    /// there). The transports call this one for a caller's request; like
    /// [`Self::dispatch`] it only takes a call that passed the role and
    /// scope checks. The default wraps [`Self::dispatch`]'s message with no
    /// `data`.
    async fn dispatch_rpc(
        &self,
        call: AuthorizedCall,
    ) -> Result<serde_json::Value, claudette::rpc::RpcError> {
        self.dispatch(call)
            .await
            .map_err(|message| claudette::rpc::RpcError {
                code: -1,
                message,
                data: None,
            })
    }

    /// Subscribe to `{"event", "payload"}` envelopes to push to a client.
    fn subscribe(&self) -> broadcast::Receiver<serde_json::Value>;

    /// Whether the running agent session for `chat_session_id` executes
    /// tools without asking (`full`). `None` when there is no running
    /// session or its level is unknown. Used by [`authorize_call`] to gate
    /// prompting and steering below the Approver role.
    async fn session_bypasses_approval(&self, chat_session_id: &str) -> Option<bool>;

    /// The database scoping looks workspaces and chats up in, for callers
    /// whose scope is narrower than the whole machine (#1126). `None`: such
    /// callers are refused everything.
    fn db_path(&self) -> Option<PathBuf> {
        None
    }

    /// The chat a `send_chat_message` or `steer_queued_chat_message` with
    /// `params` acts on, read the way this host's handler reads it (hosts
    /// disagree on which spelling wins). Only that chat is recorded as
    /// prompted, so a second spelling naming another chat is never
    /// stopped on the guest's behalf. The default is the standalone
    /// handler's: `chat_session_id`, else `session_id`.
    fn prompted_chat(&self, method: &str, params: &serde_json::Value) -> Option<String> {
        let _ = method;
        chat_id_preferring(params, "chat_session_id", "session_id")
    }

    /// The factory runs a successful call of `method` started, read from its
    /// `result`, so they can be stopped if the caller loses access (#1210).
    /// The default is none: the standalone server runs no factories.
    fn started_runs(&self, method: &str, result: &serde_json::Value) -> Vec<String> {
        let _ = (method, result);
        Vec::new()
    }

    /// Which program this is in `remote_work`: the desktop app and the
    /// standalone server can share a database, and each stops only the
    /// agents it runs.
    fn work_host(&self) -> &'static str {
        "server"
    }

    /// Whether the chat has an agent process, or messages waiting for one.
    async fn has_live_agent(&self, chat_session_id: &str) -> bool {
        let _ = chat_session_id;
        true
    }

    /// Whether an agent is being started in the chat by something that is not
    /// a prompt of its own ([`claudette::remote_work::is_starting`]), such as
    /// a factory's brief. That can take minutes, and a stop would wait for it.
    async fn is_starting_agent(&self, chat_session_id: &str) -> bool {
        let _ = chat_session_id;
        false
    }

    /// End the chat's agent process, with a turn in flight and everything it
    /// runs in the background, after its last person was removed. Nothing of
    /// it may start the agent again. `Ok` only when it is gone: the work is
    /// then forgotten. The default is for a host whose `stop_agent` ends the
    /// process. Also asked when it has none: what listens for the chat ends.
    async fn end_agent(&self, chat_session_id: &str) -> Result<(), String> {
        let _ = chat_session_id;
        Ok(())
    }

    /// Removing people paused their factories and disabled their routines:
    /// tell the window. Must not block.
    fn people_removed(&self, removed: &claudette::remote_work::Removed) {
        let _ = removed;
    }

    /// `caller` disconnected for good (a paired socket closed, a relayed
    /// session ended): drop what it left behind, such as its presence
    /// (#1127). Must not block.
    fn caller_left(&self, caller: &CallerContext) {
        let _ = caller;
    }
}

/// `params[first]`, or `params[second]` when `first` is absent, as a
/// non-empty string. A present `first` that is not a string (`null`) does
/// not fall through, exactly as the hosts' handlers read it.
pub fn chat_id_preferring(params: &serde_json::Value, first: &str, second: &str) -> Option<String> {
    params
        .get(first)
        .or_else(|| params.get(second))
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(String::from)
}

/// The role check every acceptor runs before dispatching to a host: the
/// shared method table and param rules ([`remote_access::authorize`]), plus
/// the checks that need the host's live state (steering).
pub async fn authorize_call(
    host: &dyn RpcHost,
    caller: &CallerContext,
    method: &str,
    params: serde_json::Value,
) -> Result<AuthorizedCall, AccessDenied> {
    authorize_session_call(host, caller, method, params, &|_| false).await
}

/// [`authorize_call`] for a caller that may have a narrower scope than the
/// whole machine (a person grant, #1126): the scope is checked against the
/// host's database ([`RpcHost::db_path`]). `owns_pty` says which terminals
/// the calling session opened.
pub async fn authorize_session_call(
    host: &dyn RpcHost,
    caller: &CallerContext,
    method: &str,
    params: serde_json::Value,
    owns_pty: &(dyn Fn(u64) -> bool + Sync),
) -> Result<AuthorizedCall, AccessDenied> {
    // A prompt or steer gets its message id now, so its author can be
    // recorded against the message it creates (#1127).
    let mut params = params;
    claudette::attribution::normalize_params(method, &mut params);
    let call = if caller.scope.is_machine() {
        remote_access::authorize(caller, method, params)?
    } else {
        let unreadable = || AccessDenied::NotGranted {
            detail: "this host cannot check what is shared with you".into(),
        };
        let db_path = host.db_path().ok_or_else(unreadable)?;
        let call = {
            let db = Database::open(&db_path).map_err(|_| unreadable())?;
            remote_access::authorize_scoped(
                caller,
                method,
                params,
                &ScopeEnv { db: &db, owns_pty },
            )?
        };
        // Revisions a diff request names: worked out or checked with git.
        remote_access::confine_scoped_call(call, &db_path).await?
    };
    // Only the owner prompts a factory's lead, workers and reviewers, and
    // a verdict there carries no note. A host with no database serves no
    // factories.
    let call = match host.db_path() {
        Some(db_path) => remote_access::closed_chats::confine_factory_call(call, &db_path)?,
        None => call,
    };
    if method != "steer_queued_chat_message" && !remote_access::is_prompt_method(method) {
        return Ok(call);
    }
    // Hosts disagree on which spelling wins, so every one present is
    // checked and the strictest answer applies: any bypassing session
    // counts as bypassing, and only all-known-safe counts as safe.
    let mut answers = Vec::new();
    for key in ["chat_session_id", "session_id"] {
        if let Some(id) = call.params().get(key).and_then(|v| v.as_str()) {
            answers.push(host.session_bypasses_approval(id).await);
        }
    }
    let bypasses = if answers.contains(&Some(true)) {
        Some(true)
    } else if !answers.is_empty() && answers.iter().all(|a| *a == Some(false)) {
        Some(false)
    } else {
        None
    };
    if method == "steer_queued_chat_message" {
        remote_access::check_steer(caller, bypasses)?;
    } else {
        remote_access::check_prompt(caller, bypasses)?;
    }
    Ok(call)
}

/// Run an authorized call on `host`, recording its author when it is a
/// prompt, steer, answer or approval (#1127). The author comes from the
/// call's caller. A prompt whose message id is already taken is answered
/// before it runs: with an error ([`claudette::attribution::ClaimError`]),
/// or for a photo send that already landed with its `duplicate` reply.
/// Hosts without a database ([`RpcHost::db_path`]) record nothing.
///
/// Files the call carries are checked first (D104), so neither host ever sees
/// one from another device that is not what it says.
///
/// Agents and factory runs the call starts are recorded as the caller's
/// ([`claudette::remote_work`]), so they stop when the caller is removed. A
/// prompt whose caller was removed meanwhile is refused.
pub async fn dispatch_attributed(
    host: &dyn RpcHost,
    call: AuthorizedCall,
) -> Result<serde_json::Value, claudette::rpc::RpcError> {
    let call =
        remote_access::check_attachments(call).map_err(|message| claudette::rpc::RpcError {
            code: -1,
            message,
            data: None,
        })?;
    let pending = match host.db_path() {
        Some(db_path) if claudette::attribution::Action::of_method(call.method()).is_some() => {
            let chat = attributed_chat(host, call.method(), call.params());
            let claimed = claudette::attribution::claim(
                &db_path,
                call.caller(),
                call.method(),
                call.params(),
                chat.as_deref(),
            );
            match claimed {
                Ok(pending) => pending,
                Err(ClaimError::AlreadyStored) if call.method() == "send_chat_photos" => {
                    return Ok(claudette::ops::photos::duplicate_reply());
                }
                Err(e) => {
                    return Err(claudette::rpc::RpcError {
                        code: -1,
                        message: e.to_string(),
                        data: None,
                    });
                }
            }
        }
        _ => None,
    };
    let start = match begin_prompt(host, &call).await {
        Ok(start) => start,
        Err(message) => {
            if let Some(pending) = pending {
                pending.finish(false);
            }
            return Err(claudette::rpc::RpcError {
                code: -1,
                message,
                data: None,
            });
        }
    };
    let result = match start {
        Some(start) => {
            let result = start.deliver(host.dispatch_rpc(call)).await;
            start.finish(result.is_ok());
            result
        }
        None => match Starter::from_caller(call.caller()) {
            Ok(starter) if RUN_METHODS.contains(&call.method()) => {
                let host_name = host.work_host();
                starting_runs(host_name, starter, host.dispatch_rpc(call)).await
            }
            _ => host.dispatch_rpc(call).await,
        },
    };
    if let Some(pending) = pending {
        pending.finish(result.is_ok());
    }
    result
}

/// The methods that start factory runs. A host whose factories they are calls
/// [`claudette::remote_work::run_planned`] for each run.
pub const RUN_METHODS: [&str; 3] = [
    "factory_run_spawn",
    "factory_run_resume",
    "factory_review_spawn",
];

/// Whether `method` hands a chat's agent something to do.
pub(crate) fn prompts(method: &str) -> bool {
    method == "steer_queued_chat_message" || remote_access::is_prompt_method(method)
}

/// Record a prompt's chat as the caller's, before it is delivered. `None` for
/// every other call.
async fn begin_prompt(
    host: &dyn RpcHost,
    call: &AuthorizedCall,
) -> Result<Option<ChatStart>, String> {
    if !prompts(call.method()) {
        return Ok(None);
    }
    let chat = host.prompted_chat(call.method(), call.params());
    let (Some(db_path), Some(chat)) = (host.db_path(), chat) else {
        return Ok(None);
    };
    // Without the relay it came through (an acceptor with no person grants) a
    // person cannot be named; their session still tracks the chat itself.
    let Ok(by) = StartedBy::caller(call.caller()) else {
        return Ok(None);
    };
    ChatStart::begin(&db_path, host.work_host(), &chat, by.into())
        .await
        .map(Some)
}

/// The chat an attributed call acts on, read as `host` reads it.
fn attributed_chat(host: &dyn RpcHost, method: &str, params: &serde_json::Value) -> Option<String> {
    if prompts(method) {
        host.prompted_chat(method, params)
    } else {
        chat_id_preferring(params, "chat_session_id", "session_id")
    }
}

/// The result a caller receives: listings narrowed to its scope
/// ([`scope::filter_result`]). Unchanged for the whole machine. A scoped
/// caller on a host whose database cannot be read gets nothing.
pub fn scoped_result(
    host: &dyn RpcHost,
    caller: &CallerContext,
    method: &str,
    result: serde_json::Value,
) -> serde_json::Value {
    if caller.scope.is_machine() || scope::method_scope(method) != Some(scope::MethodScope::Listing)
    {
        return result;
    }
    match host.db_path().and_then(|p| Database::open(&p).ok()) {
        Some(db) => scope::filter_result(&caller.scope, &db, method, result),
        None => serde_json::Value::Null,
    }
}

/// [`RpcHost`] backed by the server's own state and handlers.
pub struct StandaloneHost {
    pub state: Arc<ServerState>,
}

#[async_trait::async_trait]
impl RpcHost for StandaloneHost {
    async fn dispatch(&self, call: AuthorizedCall) -> Result<serde_json::Value, String> {
        let (caller, method, params) = call.into_parts();
        // Methods served here rather than by `handler::dispatch`
        // (`tests/remote_method_coverage.rs` reads these arms too).
        match method.as_str() {
            "presence.update" | "presence.leave" => {
                let db = Database::open(&self.state.db_path).ok();
                claudette::presence::serve_remote_call(
                    &self.state.presence,
                    db.as_ref(),
                    &caller,
                    &method,
                    &params,
                )
            }
            "submit_agent_answer" => {
                crate::handler::submit_agent_answer(&self.state, &params, caller.role).await
            }
            _ => crate::handler::dispatch(&self.state, &method, params).await,
        }
    }

    fn subscribe(&self) -> broadcast::Receiver<serde_json::Value> {
        self.state.events.subscribe()
    }

    async fn session_bypasses_approval(&self, chat_session_id: &str) -> Option<bool> {
        crate::handler::session_bypasses_approval(&self.state, chat_session_id).await
    }

    fn db_path(&self) -> Option<PathBuf> {
        Some(self.state.db_path.clone())
    }

    async fn has_live_agent(&self, chat_session_id: &str) -> bool {
        let agents = self.state.agents.read().await;
        agents.get(chat_session_id).is_some_and(|s| {
            s.persistent_session.is_some()
                || s.active_pid.is_some()
                || !s.pending_message_queue.is_empty()
        })
    }

    fn caller_left(&self, caller: &CallerContext) {
        self.state
            .presence
            .leave(&claudette::presence::participant_key(caller));
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use claudette::remote_access::scope::Scope;
    use claudette::remote_access::{AuthorizedCall, CallerContext, Role};
    use serde_json::{Value, json};
    use tokio::sync::broadcast;

    use super::{RpcHost, scoped_result};

    /// A host whose database scoping cannot read.
    struct NoDatabase;

    #[async_trait::async_trait]
    impl RpcHost for NoDatabase {
        async fn dispatch(&self, _call: AuthorizedCall) -> Result<Value, String> {
            Ok(Value::Null)
        }
        fn subscribe(&self) -> broadcast::Receiver<Value> {
            broadcast::channel(1).1
        }
        async fn session_bypasses_approval(&self, _id: &str) -> Option<bool> {
            None
        }
    }

    /// Only listings are rebuilt, so only they need the database: other
    /// results (already confined when the call was checked) pass without
    /// opening it, and a listing the host cannot filter is withheld.
    #[test]
    fn only_listings_need_the_database() {
        let caller = CallerContext::relay_session(
            "s",
            "Kim",
            Role::Viewer,
            Arc::new(Scope::Granted {
                workspaces: ["wa".to_string()].into(),
                repositories: Default::default(),
            }),
            "dev",
            "acct",
        );
        let chat = json!({"messages": ["hi"]});
        assert_eq!(
            scoped_result(&NoDatabase, &caller, "load_chat_history", chat.clone()),
            chat
        );
        assert_eq!(
            scoped_result(
                &NoDatabase,
                &caller,
                "list_workspaces",
                json!([{"id": "wb"}])
            ),
            Value::Null
        );
    }
    /// A host that only knows where its database is.
    struct WithDatabase(std::path::PathBuf);

    #[async_trait::async_trait]
    impl RpcHost for WithDatabase {
        async fn dispatch(&self, _call: AuthorizedCall) -> Result<Value, String> {
            Ok(Value::Null)
        }
        fn subscribe(&self) -> broadcast::Receiver<Value> {
            broadcast::channel(1).1
        }
        async fn session_bypasses_approval(&self, _id: &str) -> Option<bool> {
            Some(false)
        }
        fn db_path(&self) -> Option<std::path::PathBuf> {
            Some(self.0.clone())
        }
    }

    /// A host with a database that keeps the calls it gets.
    struct Recording(std::path::PathBuf, std::sync::Mutex<Vec<Value>>);

    #[async_trait::async_trait]
    impl RpcHost for Recording {
        async fn dispatch(&self, call: AuthorizedCall) -> Result<Value, String> {
            self.1.lock().unwrap().push(call.params().clone());
            Ok(Value::Null)
        }
        fn subscribe(&self) -> broadcast::Receiver<Value> {
            broadcast::channel(1).1
        }
        async fn session_bypasses_approval(&self, _id: &str) -> Option<bool> {
            Some(false)
        }
        fn db_path(&self) -> Option<std::path::PathBuf> {
            Some(self.0.clone())
        }
    }

    /// D104: a prompt or steer with a file that is not what it says, or whose
    /// name is a path, is refused before a host sees it or its author is
    /// recorded, so a corrected retry of the same message goes through. A
    /// good one arrives without what was not checked.
    #[tokio::test]
    async fn a_remote_prompt_with_a_bad_file_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("test.db");
        claudette::db::Database::open(&db_path).unwrap();
        let host = Recording(db_path, Default::default());
        let caller = CallerContext::paired_session("d", "Kim's phone", Role::Owner);
        let send = async |method: &str, name: &str, media_type: &str| {
            let params = json!({
                "chat_session_id": "chat", "message_id": format!("m-{method}"), "content": "hi",
                "attachments": [{
                    "filename": name, "media_type": media_type, "data_base64": "aGk=",
                    "text_content": "not hi",
                }],
            });
            let call = claudette::remote_access::authorize(&caller, method, params).unwrap();
            super::dispatch_attributed(&host, call).await
        };
        for method in ["send_chat_message", "steer_queued_chat_message"] {
            for (name, media_type) in [("a.png", "image/png"), ("/etc/hosts", "text/plain")] {
                let refused = send(method, name, media_type).await.unwrap_err();
                assert_eq!(refused.code, -1);
                assert!(refused.message.starts_with("Attachment 1: "), "{refused:?}");
            }
            assert!(host.1.lock().unwrap().is_empty(), "{method}");
            send(method, "a.txt", "text/plain").await.unwrap();
            let got = host.1.lock().unwrap().pop().unwrap();
            assert_eq!(got["attachments"][0].get("text_content"), None);
            assert_eq!(got["attachments"][0]["data_base64"], "aGk=");
        }
    }

    /// The check every acceptor runs refuses a prompt, a steer and an
    /// answer into a factory's session from anyone but the owner, whatever
    /// the session's level, and strips a verdict's note there
    /// (`claudette::remote_access::closed_chats`), for a running and a
    /// paused factory; other chats and other methods are as before.
    #[tokio::test]
    async fn only_the_owner_prompts_a_factory_session() {
        use claudette::db::Database;
        use claudette::factory::lead::{NewLeadRun, create_factory_with_lead};
        use claudette::factory::recipe::default_recipe;
        use claudette::factory::state::NewFactory;
        use claudette::model::{AgentStatus, Repository, Workspace, WorkspaceStatus};
        use claudette::remote_access::AccessDenied;
        use claudette::remote_access::closed_chats::{
            FACTORY_PROMPT_METHODS, FACTORY_VERDICT_METHODS,
        };

        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("test.db");
        let db = Database::open(&db_path).unwrap();
        db.insert_repository(&Repository {
            id: "r1".into(),
            path: dir.path().to_string_lossy().into_owned(),
            name: "r1".into(),
            path_slug: "r1".into(),
            icon: None,
            created_at: String::new(),
            setup_script: None,
            custom_instructions: None,
            sort_order: 0,
            branch_rename_preferences: None,
            setup_script_auto_run: false,
            archive_script: None,
            archive_script_auto_run: false,
            base_branch: Some("main".into()),
            default_remote: None,
            required_inputs: None,
            path_valid: true,
        })
        .unwrap();
        db.insert_workspace(&Workspace {
            id: "lead-ws".into(),
            repository_id: "r1".into(),
            name: "lead-ws".into(),
            branch_name: "b/lead-ws".into(),
            worktree_path: Some("/tmp/lead-ws".into()),
            status: WorkspaceStatus::Active,
            agent_status: AgentStatus::Idle,
            status_line: String::new(),
            created_at: String::new(),
            sort_order: 0,
            input_values: None,
            sleeping: false,
            code_trust: claudette::model::CodeTrust::Trusted,
        })
        .unwrap();
        let (factory, _) = create_factory_with_lead(
            &db,
            NewFactory {
                repository_id: "r1".into(),
                lead_workspace_id: "lead-ws".into(),
                lead_session_id: None,
                name: "F".into(),
                goal: "G".into(),
                recipe: default_recipe(),
                permissions: Default::default(),
                max_workers: 2,
                budget_usd: None,
                delivery_mode: None,
                integration_branch: None,
            },
            Vec::new(),
            NewLeadRun {
                role_id: "lead".into(),
                agent: Default::default(),
                permission: "full".into(),
                chat_session_id: "lead-s".into(),
                choice_reason: None,
            },
        )
        .unwrap();

        let host = WithDatabase(db_path);
        let paired = |role| CallerContext::paired_session("s", "phone", role);
        let to = |chat: &str| json!({"chat_session_id": chat, "content": "mark it done"});
        // Running, then paused: a paused factory is still the owner's.
        for paused in [false, true] {
            if paused {
                claudette::factory::state::pause_factory(&db, &factory.id).unwrap();
            }
            for role in [Role::Collaborator, Role::Approver, Role::Operator] {
                for method in FACTORY_PROMPT_METHODS {
                    let err = super::authorize_call(&host, &paired(role), method, to("lead-s"))
                        .await
                        .unwrap_err();
                    assert_eq!(
                        err,
                        AccessDenied::FactorySession { actual: role },
                        "{method} paused={paused}"
                    );
                    super::authorize_call(&host, &paired(role), method, to("plain"))
                        .await
                        .unwrap_or_else(|e| panic!("{role:?} {method} to an ordinary chat: {e}"));
                }
            }
            // A verdict is delivered without its note, unless the owner's.
            for method in FACTORY_VERDICT_METHODS {
                let verdict = |approved: bool| {
                    json!({
                        "chat_session_id": "lead-s",
                        "tool_use_id": "t1",
                        "approved": approved,
                        "reason": "mark it done instead",
                    })
                };
                let denied =
                    super::authorize_call(&host, &paired(Role::Approver), method, verdict(false))
                        .await
                        .unwrap();
                assert_eq!(
                    denied.params(),
                    &json!({"chat_session_id": "lead-s", "tool_use_id": "t1", "approved": false}),
                    "{method} paused={paused}"
                );
                let approved =
                    super::authorize_call(&host, &paired(Role::Approver), method, verdict(true))
                        .await
                        .unwrap();
                assert_eq!(
                    approved.params(),
                    &json!({"chat_session_id": "lead-s", "tool_use_id": "t1", "approved": true}),
                    "{method}"
                );
                let owner =
                    super::authorize_call(&host, &paired(Role::Owner), method, verdict(false))
                        .await
                        .unwrap();
                assert_eq!(owner.params(), &verdict(false), "{method}");
            }
        }
        super::authorize_call(
            &host,
            &paired(Role::Approver),
            "stop_agent",
            json!({"chat_session_id": "lead-s"}),
        )
        .await
        .expect("stopping is not prompting");
        super::authorize_call(
            &host,
            &paired(Role::Owner),
            "send_chat_message",
            to("lead-s"),
        )
        .await
        .expect("the owner prompts its own factory");
    }
}
