//! The Claudette MCP bridge for egui sessions, and the reply path for every
//! interactive prompt.
//!
//! Each live agent process owns one [`McpBridgeSession`]. Its grandchild
//! (`claudette-egui --agent-mcp`) forwards `ask_user`, `request_review`,
//! `send_to_user`, hook events and progress reports here. Questions and
//! reviews become the same cards the CLI's `can_use_tool` requests use, so
//! any harness can prompt the user; the answer goes back over whichever
//! route the prompt came in on ([`ReplyTo`]).

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use claudette::agent_backend::AgentBackendRuntimeHarness;
use claudette::agent_mcp::bridge::{McpBridgeSession, Sink};
use claudette::agent_mcp::launch::{self, ServerFeatures};
use claudette::agent_mcp::protocol::{BridgePayload, BridgeResponse};
use serde_json::Value;
use tokio::sync::oneshot;

use super::agent_runtime::{
    Pending, PermissionChoice, PromptKind, Reply, ReplyTo, reply_payload_with_option,
};
use super::mcp_scheduling::SchedCall;
use super::review::posts;
use super::{Event, PromptInfo, ToastKind, Worker};

/// Register a prompt and tell the UI to draw its card.
pub fn register(w: &Worker, tool_use_id: String, p: Pending) {
    let info = PromptInfo {
        tool_use_id: tool_use_id.clone(),
        tool_name: p.tool_name.clone(),
        input: p.input.clone(),
        kind: p.kind,
        via_mcp: matches!(p.reply_to, ReplyTo::Mcp(_)),
    };
    let (ws, cs) = (p.workspace_id.clone(), p.chat_session_id.clone());
    let attention =
        claudette::factory::prompts::build_attention_prompt(&tool_use_id, &p.tool_name, &p.input);
    w.runtime.clear_attention_ack(&cs);
    w.runtime.insert_pending(tool_use_id, p);
    w.emitter.emit(Event::Prompt {
        workspace_id: ws,
        chat_session_id: cs.clone(),
        prompt: info,
    });
    super::factory::live::orchestrator::on_attention_prompt(w, &cs, attention);
}

/// Tell the UI a set of prompts are gone (answered or torn down).
pub fn resolved(w: &Worker, chat_session_id: &str, ids: Vec<String>) {
    for tool_use_id in ids {
        w.emitter.emit(Event::PromptResolved {
            chat_session_id: chat_session_id.to_string(),
            tool_use_id,
        });
    }
    if w.runtime.pending_ids(chat_session_id).is_empty() {
        w.runtime.clear_attention_ack(chat_session_id);
    }
}

/// Route the user's reply to a pending prompt.
pub async fn answer(w: &Worker, chat_session_id: String, tool_use_id: String, reply: Reply) {
    match answer_result(w, &chat_session_id, &tool_use_id, reply).await {
        Ok(()) => {}
        Err(AnswerError::NotPending) => {
            w.emitter
                .toast(ToastKind::Info, "That prompt is no longer waiting for you.");
        }
        Err(AnswerError::Failed(e)) => {
            w.emitter.emit(Event::ReplyFailed { tool_use_id });
            w.emitter.toast(ToastKind::Error, e);
        }
    }
}

/// Why [`answer_result`] did not deliver a reply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AnswerError {
    /// No such prompt is pending on the session (answered, dismissed or
    /// torn down already).
    NotPending,
    /// The reply did not fit the prompt, or the agent could not take it.
    Failed(String),
}

impl std::fmt::Display for AnswerError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotPending => write!(f, "No pending prompt with that id"),
            Self::Failed(e) => f.write_str(e),
        }
    }
}

/// [`answer`] that reports instead of toasting (the CLI and the factory
/// lead answer prompts through this).
pub async fn answer_result(
    w: &Worker,
    chat_session_id: &str,
    tool_use_id: &str,
    reply: Reply,
) -> Result<(), AnswerError> {
    answer_result_with_option(w, chat_session_id, tool_use_id, reply, None).await
}

/// [`answer_result`] forwarding an explicit validated ACP `option_id`.
pub async fn answer_result_with_option(
    w: &Worker,
    chat_session_id: &str,
    tool_use_id: &str,
    reply: Reply,
    explicit_option_id: Option<&str>,
) -> Result<(), AnswerError> {
    let chat_session_id = chat_session_id.to_string();
    let tool_use_id = tool_use_id.to_string();
    if is_approval(&reply)
        && let Some(refusal) = review_ceiling(w, &chat_session_id).await
    {
        // Refused before the prompt is touched, so it stays pending.
        return Err(AnswerError::Failed(refusal));
    }
    let Some(pending) = w.runtime.take_pending(&chat_session_id, &tool_use_id) else {
        resolved(w, &chat_session_id, vec![tool_use_id]);
        return Err(AnswerError::NotPending);
    };
    // ACP permission prompts arrive as `AskUserQuestion` (`Reply::Answers`):
    // enforce the factory review approval ceiling on any granting answer
    // (the same ceiling the approval cards apply).
    if let Reply::Answers(ref answers) = reply
        && claudette::agent::acp_user_input_response_allows(&pending.input, answers)
        && let Some(refusal) = review_ceiling(w, &chat_session_id).await
    {
        w.runtime.restore_pending(tool_use_id, pending);
        return Err(AnswerError::Failed(refusal));
    }
    let judged = posts::check_answer(w, &pending, &reply).await;
    if let posts::Answer::Refused(refusal) = judged {
        w.runtime.restore_pending(tool_use_id, pending);
        return Err(AnswerError::Failed(refusal));
    }
    let mut reply = reply;
    if let Reply::Plan { accept_edits, .. } = &mut reply
        && *accept_edits
        && may_not_edit(w, &chat_session_id).await
    {
        *accept_edits = false;
    }
    let payload = match reply_payload_with_option(&pending, &reply, explicit_option_id) {
        Ok(p) => p,
        Err(e) => {
            w.runtime.restore_pending(tool_use_id, pending);
            return Err(AnswerError::Failed(e));
        }
    };
    let (payload, once) = match judged {
        posts::Answer::Instead(refusal) => (refusal, false),
        judged => (payload, judged == posts::Answer::Once),
    };
    let plan_approved = pending.kind == PromptKind::Plan
        && matches!(reply, Reply::Plan { approved: true, .. })
        && matches!(
            pending.reply_to,
            ReplyTo::Control {
                child_generation: None,
                ..
            }
        );
    let synthetic = crate::plan_replies::is_synthetic(&pending.tool_name, &pending.input);
    let mut result = Ok(());
    match pending.reply_to {
        // The turn that asked is over; the answer starts the next one.
        ReplyTo::Control { .. } if synthetic => {}
        ReplyTo::Mcp(tx) => {
            // A dropped receiver means the tool call already returned.
            let _ = tx.send(payload);
        }
        ReplyTo::Control {
            request_id,
            child_generation,
        } => {
            let session = {
                let mut sessions = w.runtime.sessions.lock().await;
                sessions
                    .get_mut(&chat_session_id)
                    .filter(|l| child_generation.is_none_or(|g| g == l.generation))
                    .map(|l| {
                        if plan_approved {
                            l.exited_plan = true;
                        }
                        l.session.clone()
                    })
            };
            match session {
                None => {
                    result = Err(AnswerError::Failed(
                        "The agent session is no longer running.".to_string(),
                    ));
                }
                Some(session) => {
                    if let Err(e) = session.send_control_response(&request_id, payload).await {
                        result = Err(AnswerError::Failed(format!(
                            "Failed to answer the agent: {e}"
                        )));
                    }
                }
            }
        }
    }
    if result.is_ok() {
        // A provider's persistent option belongs to that provider alone.
        if reply == Reply::Permission(PermissionChoice::AlwaysAllow)
            && !once
            && !claudette::agent::is_acp_control_input(&pending.input)
            && !super::agent_runtime::is_approval_tool(&pending.tool_name)
        {
            remember_always_allow(w, &pending.workspace_id, &pending.tool_name).await;
        }
        if plan_approved && let Reply::Plan { accept_edits, .. } = &reply {
            w.emitter.emit(Event::PlanApproved {
                chat_session_id: chat_session_id.clone(),
                accept_edits: *accept_edits,
            });
        }
        if synthetic
            && let Reply::Plan {
                approved, feedback, ..
            } = &reply
        {
            w.emitter.emit(Event::SyntheticPlanAnswered {
                chat_session_id: chat_session_id.clone(),
                tool_use_id: tool_use_id.clone(),
                approved: *approved,
                feedback: feedback.as_deref().unwrap_or_default().trim().to_owned(),
            });
        }
    }
    resolved(w, &chat_session_id, vec![tool_use_id]);
    if w.runtime.pending_ids(&chat_session_id).is_empty() {
        crate::backend::factory::live::orchestrator::on_attention_cleared(w, &chat_session_id);
    }
    result
}

/// Whether the session runs at a level without edits, which no answer to a
/// plan raises.
async fn may_not_edit(w: &Worker, chat_session_id: &str) -> bool {
    let sessions = w.runtime.sessions.lock().await;
    sessions
        .get(chat_session_id)
        .is_some_and(|live| matches!(live.sig.permission_level.as_str(), "readonly" | "review"))
}

fn is_approval(reply: &Reply) -> bool {
    matches!(
        reply,
        Reply::Permission(PermissionChoice::AllowOnce | PermissionChoice::AlwaysAllow)
            | Reply::Plan { approved: true, .. }
    )
}

/// `check_review_approval_ceiling`: a factory review session's approvals
/// are refused on every path (GUI, CLI, the lead). Always queries SQLite
/// directly (one indexed read, fail closed) so sessions loaded from disk
/// before any turn ran are never missed.
async fn review_ceiling(w: &Worker, chat_session_id: &str) -> Option<String> {
    let cs = chat_session_id.to_string();
    match super::with_db(w, move |db| {
        claudette::factory::orchestration::review_approval_refusal(db, &cs)
            .map(|r| r.map(str::to_string))
            .map_err(|e| e.to_string())
    })
    .await
    {
        Ok(r) => r,
        Err(e) => Some(format!("Failed to check factory review ceiling: {e}")),
    }
}

async fn remember_always_allow(w: &Worker, workspace_id: &str, tool: &str) {
    let (ws, tool) = (workspace_id.to_string(), tool.to_string());
    let _ = super::with_db(w, move |db| {
        let ws = db
            .list_workspaces()
            .map_err(|e| e.to_string())?
            .into_iter()
            .find(|x| x.id == ws)
            .ok_or("Workspace not found")?;
        let key = format!(
            "{}{}",
            super::agent_runtime::ALWAYS_ALLOW_PREFIX,
            ws.repository_id
        );
        let raw = db.get_app_setting(&key).map_err(|e| e.to_string())?;
        let mut set: Vec<String> = super::agent_runtime::parse_always_allow(raw.as_deref())
            .into_iter()
            .collect();
        if !set.contains(&tool) {
            set.push(tool);
        }
        set.sort();
        let json = serde_json::to_string(&set).map_err(|e| e.to_string())?;
        db.set_app_setting(&key, &json).map_err(|e| e.to_string())
    })
    .await;
}

/// The bridge sink for one live process.
pub struct EguiSink {
    pub worker: Worker,
    pub workspace_id: String,
    pub chat_session_id: String,
    pub harness: AgentBackendRuntimeHarness,
    pub generation: i64,
}

impl Sink for EguiSink {
    fn handle(
        &self,
        payload: BridgePayload,
    ) -> Pin<Box<dyn Future<Output = BridgeResponse> + Send + '_>> {
        Box::pin(self.dispatch(payload))
    }
}

/// The card input `request_review` renders through (the plan card).
pub fn review_card_input(summary: &str, detail: Option<&str>) -> Value {
    let plan = match detail.map(str::trim).filter(|d| !d.is_empty()) {
        Some(d) => format!("{summary}\n\n{d}"),
        None => summary.to_string(),
    };
    serde_json::json!({ "plan": plan, "claudetteReview": true })
}

impl EguiSink {
    fn harness_name(&self) -> &'static str {
        match self.harness {
            AgentBackendRuntimeHarness::ClaudeCode => "claude",
            AgentBackendRuntimeHarness::CodexAppServer => "codex",
            AgentBackendRuntimeHarness::AntigravityAcp => "antigravity",
            AgentBackendRuntimeHarness::Acp => "acp",
        }
    }

    async fn block_on_prompt(&self, tool: &str, input: Value, kind: PromptKind) -> Option<Value> {
        let (tx, rx) = oneshot::channel();
        let id = format!("mcp-{}", uuid::Uuid::new_v4());
        register(
            &self.worker,
            id.clone(),
            Pending {
                chat_session_id: self.chat_session_id.clone(),
                workspace_id: self.workspace_id.clone(),
                tool_name: tool.to_string(),
                input,
                kind,
                reply_to: ReplyTo::Mcp(tx),
            },
        );
        struct PendingGuard<'a> {
            worker: &'a Worker,
            chat_session_id: String,
            id: String,
            armed: bool,
        }
        impl Drop for PendingGuard<'_> {
            fn drop(&mut self) {
                if !self.armed {
                    return;
                }
                if self
                    .worker
                    .runtime
                    .take_pending(&self.chat_session_id, &self.id)
                    .is_some()
                {
                    self.worker.emitter.emit(Event::PromptResolved {
                        chat_session_id: self.chat_session_id.clone(),
                        tool_use_id: self.id.clone(),
                    });
                }
            }
        }
        let mut guard = PendingGuard {
            worker: &self.worker,
            chat_session_id: self.chat_session_id.clone(),
            id,
            armed: true,
        };
        let answer = rx.await.ok();
        guard.armed = false;
        answer
    }

    async fn dispatch(&self, payload: BridgePayload) -> BridgeResponse {
        use super::factory::live;
        let is_sched = matches!(
            payload,
            BridgePayload::ScheduleWakeup { .. }
                | BridgePayload::CronCreate { .. }
                | BridgePayload::CronList
                | BridgePayload::CronDelete { .. }
        );
        if is_sched {
            let db_path = self.worker.db_path.clone();
            let cs = self.chat_session_id.clone();
            let p_ref = payload.clone();
            let refusal = crate::backend::blocking(move || {
                live::orchestrator::scheduling_refusal(&p_ref, &db_path, &cs)
            })
            .await
            .unwrap_or_else(|e| Some(format!("could not check scheduling policy: {e}")));
            if let Some(refusal) = refusal {
                return BridgeResponse::err(refusal);
            }
        }
        match payload {
            BridgePayload::AskUser { questions } => {
                let input = serde_json::json!({ "questions": questions });
                match self
                    .block_on_prompt("AskUserQuestion", input, PromptKind::Question)
                    .await
                {
                    Some(answer) => BridgeResponse::data("The user answered.", answer),
                    None => {
                        BridgeResponse::err("The question was dismissed before the user answered.")
                    }
                }
            }
            BridgePayload::RequestReview {
                summary, detail, ..
            } => {
                let input = review_card_input(&summary, detail.as_deref());
                match self
                    .block_on_prompt("ExitPlanMode", input, PromptKind::Plan)
                    .await
                {
                    Some(answer) => {
                        let verdict = answer
                            .get("verdict")
                            .and_then(Value::as_str)
                            .unwrap_or("respond")
                            .to_string();
                        BridgeResponse::data(format!("The user's verdict: {verdict}."), answer)
                    }
                    None => {
                        BridgeResponse::err("The review was dismissed before the user answered.")
                    }
                }
            }
            BridgePayload::SendAttachment {
                file_path,
                media_type,
                caption,
            } => self.send_attachment(file_path, media_type, caption).await,
            BridgePayload::HookEvent { input } => {
                let progress = {
                    let sessions = self.worker.runtime.sessions.lock().await;
                    sessions
                        .get(&self.chat_session_id)
                        .filter(|live| live.generation == self.generation)
                        .map(|live| live.progress.clone())
                };
                if let Some(progress) = progress
                    && input["agent_id"].is_string()
                {
                    let signal = super::turn::progress::Signal::Hook(input.clone());
                    progress
                        .observe(&self.worker, &self.chat_session_id, self.generation, signal)
                        .await;
                }
                if self.harness == AgentBackendRuntimeHarness::ClaudeCode
                    && let Some(update) =
                        claudette::agent::subagent_tracking::claude_subagent_hook(&input)
                {
                    super::subagents::persist(
                        &self.worker,
                        &self.chat_session_id,
                        self.generation,
                        update,
                    )
                    .await;
                }
                BridgeResponse {
                    ok: true,
                    attachment_id: None,
                    message: None,
                    data: None,
                    error: None,
                }
            }
            BridgePayload::ReportAgentProgress { report } => {
                if let Err(err) = report.validate() {
                    return BridgeResponse::err(err);
                }
                let (cs, harness, gen_) = (
                    self.chat_session_id.clone(),
                    self.harness_name(),
                    self.generation,
                );
                let row = super::with_db(&self.worker, move |db| {
                    db.report_subagent_progress(
                        &cs,
                        harness,
                        report.run_id.trim(),
                        gen_,
                        report.kind.as_str(),
                        report.summary.trim(),
                    )
                })
                .await;
                match row {
                    Ok(row) => {
                        if let Some(row) = row {
                            self.worker.emitter.emit(Event::SubagentRun(row));
                        }
                        BridgeResponse::message("Progress recorded.")
                    }
                    Err(e) => BridgeResponse::err(e),
                }
            }
            BridgePayload::PresentConclusion {
                title,
                summary,
                artifacts,
            } => {
                super::mcp_scheduling::present_conclusion(
                    &self.worker,
                    &self.workspace_id,
                    &self.chat_session_id,
                    title,
                    summary,
                    artifacts,
                )
                .await
            }
            BridgePayload::ScheduleWakeup {
                delay_seconds,
                fire_at,
                prompt,
                reason,
            } => {
                self.schedule(SchedCall::Wakeup {
                    delay_seconds,
                    fire_at,
                    prompt,
                    reason,
                })
                .await
            }
            BridgePayload::CronCreate {
                name,
                cron_expr,
                prompt,
                recurring,
            } => {
                self.schedule(SchedCall::CronCreate {
                    name,
                    cron_expr,
                    prompt,
                    recurring,
                })
                .await
            }
            BridgePayload::CronList => self.schedule(SchedCall::CronList).await,
            BridgePayload::CronDelete { id } => self.schedule(SchedCall::CronDelete { id }).await,
            // The caller is this bridge's session; tool arguments never name it.
            BridgePayload::FactoryToolList => live::proposals::add_proposal_tool(
                live::agent_tools::list(&self.worker.db_path, &self.chat_session_id),
                &self.worker.db_path,
                &self.chat_session_id,
            ),
            BridgePayload::FactoryTool { name, arguments } => {
                live::agent_tools::call(&self.worker, &self.chat_session_id, &name, arguments).await
            }
            // Stores a proposal and draws its card; never starts anything.
            BridgePayload::ProposeFactory { arguments } => live::proposals::propose(
                &self.worker,
                &self.worker.db_path,
                &self.chat_session_id,
                arguments,
            ),
            p if claudette::agent_mcp::documents::is_document_payload(&p) => {
                super::mcp_documents::handle_payload(
                    &self.worker,
                    &self.workspace_id,
                    &self.chat_session_id,
                    self.harness,
                    p,
                )
                .await
            }
            BridgePayload::Monitor { task_id, until } => {
                let armed = super::background_tasks::monitor::arm(
                    &self.worker,
                    &self.chat_session_id,
                    &task_id,
                    until,
                );
                match armed {
                    Ok(reply) => BridgeResponse::message(reply),
                    Err(e) => BridgeResponse::err(e),
                }
            }
            _ => BridgeResponse::err("This Claudette tool is not available in the egui shell yet."),
        }
    }

    /// The scheduling tools, bound to this bridge's own chat session.
    async fn schedule(&self, call: SchedCall) -> BridgeResponse {
        super::mcp_scheduling::dispatch(&self.worker, &self.chat_session_id, call).await
    }

    /// `send_to_user`: validate with the shared policy, then store the file
    /// as an agent attachment on the running turn's user message.
    async fn send_attachment(
        &self,
        file_path: String,
        media_type: String,
        caption: Option<String>,
    ) -> BridgeResponse {
        // Honor the Settings → Plugins "Agent Attachments" toggle.
        let enabled = match super::with_db(&self.worker, |db| {
            Ok(claudette::agent_mcp::is_builtin_plugin_enabled(
                db,
                "send_to_user",
            ))
        })
        .await
        {
            Ok(v) => v,
            Err(e) => return BridgeResponse::err(format!("open db: {e}")),
        };
        if !enabled {
            return BridgeResponse::err(
                "The Agent Attachments plugin is disabled. Enable it in Settings → Plugins to deliver files inline.",
            );
        }
        let path = std::path::Path::new(&file_path);
        if !path.is_absolute() {
            return BridgeResponse::err(format!("file_path must be absolute, got {file_path:?}"));
        }
        let filename = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        let meta = match tokio::fs::metadata(&file_path).await {
            Ok(m) => m,
            Err(e) => return BridgeResponse::err(format!("stat {file_path}: {e}")),
        };
        if !meta.is_file() {
            return BridgeResponse::err(format!("{file_path} is not a regular file"));
        }
        let size = meta.len();
        if let Err(reason) =
            claudette::agent_mcp::tools::send_to_user::policy(&media_type, size, &filename)
        {
            return BridgeResponse::err(reason);
        }
        let anchor = self
            .worker
            .runtime
            .turn_anchor
            .lock()
            .ok()
            .and_then(|m| m.get(&self.chat_session_id).cloned());
        let Some(message_id) = anchor else {
            return BridgeResponse::err(
                "no in-flight turn — agent attachments may only be sent during a turn",
            );
        };
        // Bounded read so a growing file or FIFO cannot exhaust memory after stat.
        let max_bytes = claudette::agent_mcp::tools::send_to_user::MAX_PDF_BYTES;
        let bytes = {
            use tokio::io::AsyncReadExt;
            let file = match tokio::fs::File::open(&file_path).await {
                Ok(f) => f,
                Err(e) => return BridgeResponse::err(format!("read {file_path}: {e}")),
            };
            let mut buf = Vec::with_capacity((size.min(max_bytes)) as usize);
            if let Err(e) = file.take(max_bytes + 1).read_to_end(&mut buf).await {
                return BridgeResponse::err(format!("read {file_path}: {e}"));
            }
            if let Err(reason) = claudette::agent_mcp::tools::send_to_user::policy(
                &media_type,
                buf.len() as u64,
                &filename,
            ) {
                return BridgeResponse::err(reason);
            }
            buf
        };
        let actual_size = bytes.len() as i64;
        let id = uuid::Uuid::new_v4().to_string();
        let row = claudette::model::Attachment {
            id: id.clone(),
            message_id,
            filename: filename.clone(),
            media_type,
            data: bytes,
            width: None,
            height: None,
            size_bytes: actual_size,
            created_at: chrono::Utc::now().to_rfc3339(),
            origin: claudette::model::AttachmentOrigin::Agent,
            tool_use_id: None,
        };
        // Only a paired client needs a copy of the bytes.
        let file = claudette::model::AttachmentMeta::from(&row);
        let sent = super::remote::bus::is_open().then(|| row.clone());
        match super::with_db(&self.worker, move |db| {
            db.insert_attachment(&row).map_err(|e| e.to_string())
        })
        .await
        {
            Ok(()) => {
                self.worker.emitter.emit(Event::AgentAttachment {
                    chat_session_id: self.chat_session_id.clone(),
                    file,
                });
                if let Some(sent) = &sent {
                    super::remote::forward::attachment_created(
                        &self.workspace_id,
                        &self.chat_session_id,
                        sent,
                        caption.as_deref(),
                    );
                }
                self.worker
                    .emitter
                    .toast(ToastKind::Info, format!("The agent sent {filename}"));
                BridgeResponse::ok(id)
            }
            Err(e) => BridgeResponse::err(format!("persist: {e}")),
        }
    }
}

/// Start a bridge for one process and return it with the merged
/// `--mcp-config` and the Claude hook wiring.
pub async fn start(
    w: &Worker,
    workspace_id: &str,
    repo_id: &str,
    chat_session_id: &str,
    harness: AgentBackendRuntimeHarness,
    generation: i64,
) -> Result<
    (
        Arc<McpBridgeSession>,
        Option<String>,
        Option<claudette::agent::AgentHookBridge>,
    ),
    String,
> {
    let sink = Arc::new(EguiSink {
        worker: w.clone(),
        workspace_id: workspace_id.to_string(),
        chat_session_id: chat_session_id.to_string(),
        harness,
        generation,
    });
    let bridge = Arc::new(McpBridgeSession::start(sink).await?);
    let exe = std::env::current_exe()
        .map_err(|e| format!("current_exe: {e}"))?
        .to_string_lossy()
        .to_string();
    // Load user-configured repository MCP servers alongside the Claudette
    // document/rich-blocks settings so agents see both.
    let repo_id = repo_id.to_string();
    // `interaction`: the experimental `claudette_mcp_enabled` flag (off
    // unless `"true"`).
    // The server itself is injected either way (scheduling rides it).
    let (documents, rich_blocks, interaction, base_mcp) = super::with_db(w, move |db| {
        // A new process picks up edits to `.mcp.json` and `~/.claude.json`.
        let base_mcp = super::settings::agents::mcp::initial_rows(db, &repo_id)
            .ok()
            .and_then(|(rows, _)| claudette::mcp::cli_config_from_rows(&rows));
        Ok((
            claudette::documents::settings::documents_enabled(db),
            claudette::agent_mcp::rich_blocks_enabled(db),
            claudette::agent_mcp::claudette_mcp_enabled(db),
            base_mcp,
        ))
    })
    .await
    .unwrap_or((false, true, false, None));
    let mut entry = launch::server_entry(
        &exe,
        bridge.handle(),
        ServerFeatures {
            interaction,
            documents,
        },
    );
    launch::set_rich_blocks(&mut entry, rich_blocks);
    let mcp_config = launch::merge_into_mcp_config(base_mcp.as_deref(), entry)?;
    let hook = (harness == AgentBackendRuntimeHarness::ClaudeCode).then(|| {
        claudette::agent::AgentHookBridge::new(
            format!("{} --agent-hook", shell_quote(&exe)),
            bridge.handle(),
        )
    });
    Ok((bridge, Some(mcp_config), hook))
}

fn shell_quote(value: &str) -> String {
    if value
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '/' | '\\' | '.' | '_' | '-' | ':'))
    {
        value.to_string()
    } else if cfg!(windows) {
        format!("\"{}\"", value.replace('"', "\\\""))
    } else {
        format!("'{}'", value.replace('\'', "'\\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn review_input_renders_through_the_plan_card() {
        let v = review_card_input("Ship it?", Some("  details "));
        assert_eq!(v["claudetteReview"], true);
        assert_eq!(v["plan"], "Ship it?\n\ndetails");
        assert_eq!(review_card_input("x", Some(" "))["plan"], "x");
    }

    #[test]
    fn shell_quote_leaves_plain_paths_alone() {
        assert_eq!(
            shell_quote("/usr/bin/claudette-egui"),
            "/usr/bin/claudette-egui"
        );
        if !cfg!(windows) {
            assert_eq!(shell_quote("/a b/c"), "'/a b/c'");
        }
    }
}
