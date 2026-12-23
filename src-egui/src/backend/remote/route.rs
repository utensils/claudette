//! Commands for a workspace, chat or repository on a paired machine. The id says which machine owns it ([`super::ids`]);
//! the call goes there and the reply becomes the [`Event`] the local path
//! emits. A tagged command that has no remote form stops here: it must
//! never reach the local database, worktree or shell.
use std::sync::Arc;
use std::time::Instant;

use serde_json::{Value, json};

use claudette::model::diff::{CommitEntry, DiffFile, FileDiff, StagedDiffFiles};
use claudette::model::{
    AgentStatus, ChatMessage, ChatRole, ChatSession, ChildRun, CompletedTurnData, SubagentRun,
    Workspace,
};

use super::client::{CallError, manager};
use super::feed::{message_row, prompt, read, scoped, scoped_link, started};
use super::{RemoteUpdate, WorkspaceChange, ids, track};
use crate::backend::code_trust::{TrustCmd, TrustUpdate};
use crate::backend::lifecycle::LifecycleCmd;
use crate::backend::review::{ReviewCmd, ReviewRequest, ReviewStarted, ReviewUpdate};
use crate::backend::turn::TurnUpdate;
use crate::backend::{
    ChangesSnapshot, Command, DiffSource, DirOp, Event, History, PermissionChoice, PromptInfo,
    PromptKind, Reply, ToastKind, Worker,
};
use crate::i18n::{t, tf};

/// `get_chat_snapshot`'s own maximum page.
const PAGE: usize = 200;

/// The id that decides which machine a command belongs to.
fn subject(cmd: &Command) -> Option<&str> {
    use Command as C;
    Some(match cmd {
        C::LoadSessions { workspace_id }
        | C::CreateSession { workspace_id, .. }
        | C::OpenSession { workspace_id, .. }
        | C::ArchiveSession { workspace_id, .. }
        | C::ReorderSessions { workspace_id, .. }
        | C::RestoreWorkspace { workspace_id }
        | C::LoadFileList { workspace_id, .. }
        | C::LoadChanges { workspace_id, .. }
        | C::LoadFileDiff { workspace_id, .. }
        | C::ReadDiffText { workspace_id, .. }
        | C::LoadDiffContext { workspace_id, .. }
        | C::WriteFile { workspace_id, .. }
        | C::LoadGutterBase { workspace_id, .. }
        | C::GitFileOp { workspace_id, .. }
        | C::LoadCheckpoints { workspace_id, .. }
        | C::LoadCheckpointSummary { workspace_id, .. }
        | C::RestoreCheckpoint { workspace_id, .. }
        | C::ReadFile { workspace_id, .. }
        | C::SendMessage { workspace_id, .. }
        | C::ForkWorkspace { workspace_id, .. }
        | C::LoadTerminalTabs { workspace_id }
        | C::LoadTaskHistory { workspace_id, .. }
        | C::OpenTranscript { workspace_id, .. }
        | C::CreateTerminalTab { workspace_id }
        | C::ReorderTerminalTabs { workspace_id, .. } => workspace_id,
        C::LoadMessages {
            chat_session_id, ..
        }
        | C::RenameSession {
            chat_session_id, ..
        }
        | C::Steer {
            chat_session_id, ..
        }
        | C::StopTurn {
            chat_session_id, ..
        }
        | C::Reply {
            chat_session_id, ..
        }
        | C::SessionDirs {
            chat_session_id, ..
        }
        | C::LoadSubagents { chat_session_id }
        | C::MigrateRemoteChat { chat_session_id }
        | C::StopBackgroundTask {
            chat_session_id, ..
        }
        | C::StopAgents {
            chat_session_id, ..
        }
        | C::PickAttachments { chat_session_id }
        | C::AttachPaths {
            chat_session_id, ..
        } => chat_session_id,
        #[cfg(claudette_image_bridge)]
        C::PasteAttachment {
            chat_session_id, ..
        } => chat_session_id,
        C::ClaudeRemote { chat, .. } => chat,
        C::ResetSession(id) | C::StopChildRun { session: id, .. } => id,
        C::CreateWorkspace { repo_id, .. } | C::ResolveBaseBranch { repo_id } => repo_id,
        C::Review(cmd) => cmd.repo_id(),
        C::Trust(TrustCmd::LoadHead { workspace_id } | TrustCmd::Allow { workspace_id, .. }) => {
            workspace_id
        }
        C::OpenInTerminal { worktree } | C::OpenInApp { worktree, .. } => worktree,
        C::OpenPath { path } => path,
        C::Lifecycle(
            LifecycleCmd::Sleep { workspace_id }
            | LifecycleCmd::Wake { workspace_id }
            | LifecycleCmd::Rename { workspace_id, .. }
            | LifecycleCmd::Archive { workspace_id, .. }
            | LifecycleCmd::Delete { workspace_id },
        ) => workspace_id,
        _ => return None,
    })
}

/// The command back when it is local.
pub async fn intercept(w: &Worker, cmd: Command) -> Option<Command> {
    let Some((conn, raw)) = subject(&cmd).and_then(ids::split) else {
        return Some(cmd);
    };
    let host = Host {
        w,
        conn: conn.to_owned(),
    };
    let raw = raw.to_owned();
    host.run(raw, cmd).await;
    None
}

pub(super) struct Host<'a> {
    w: &'a Worker,
    conn: String,
}

fn answer(cs: &str, info: &PromptInfo, reply: &Reply) -> Option<(&'static str, Value)> {
    let mut params = json!({"chat_session_id": cs, "tool_use_id": info.tool_use_id});
    let method = match (info.kind, reply) {
        (PromptKind::Question, Reply::Answers(answers)) => {
            params["answers"] = json!(answers);
            "submit_agent_answer"
        }
        (
            PromptKind::Plan,
            Reply::Plan {
                approved,
                accept_edits,
                feedback,
            },
        ) => {
            params["approved"] = json!(approved);
            params["accept_edits"] = json!(*accept_edits && *approved);
            if let Some(reason) = feedback {
                params["reason"] = json!(reason);
            }
            "submit_plan_approval"
        }
        (PromptKind::Permission, Reply::Permission(choice)) => {
            let approved = *choice != PermissionChoice::Deny;
            params["approved"] = json!(approved);
            if claudette::agent::is_acp_control_input(&info.input) {
                // Never turn a missing one-time option into another grant.
                if let Some(option) = choice.acp_option(&info.input) {
                    params["option_id"] = option["optionId"].clone();
                } else if approved {
                    return None;
                }
            } else if *choice == PermissionChoice::AlwaysAllow {
                params["option_id"] = json!("allow_always");
            }
            "submit_agent_approval"
        }
        (PromptKind::Permission, Reply::DenyWithReason(reason)) => {
            let deny = Reply::Permission(PermissionChoice::Deny);
            let (method, mut params) = answer(cs, info, &deny)?;
            params["reason"] = json!(reason);
            return Some((method, params));
        }
        _ => return None,
    };
    Some((method, params))
}

/// A paired chat's page of history.
struct Page {
    messages: Vec<ChatMessage>,
    turns: Vec<CompletedTurnData>,
    has_more: bool,
    /// `None`: an older host that has no snapshots.
    status: Option<AgentStatus>,
    controls: Vec<PromptInfo>,
}

impl Host<'_> {
    fn tag(&self, raw: &str) -> String {
        ids::tag(&self.conn, raw)
    }

    fn emit(&self, event: Event) {
        self.w.emitter.emit_paired(event);
    }

    fn update(&self, update: RemoteUpdate) {
        self.emit(Event::Remote(Box::new(update)));
    }

    fn failed(&self, error: impl std::fmt::Display) {
        self.w.emitter.toast(
            ToastKind::Error,
            tf("sidebar", "remote_action_failed", &[("error", &error)]),
        );
    }

    fn no_attachments(&self) {
        let text = t("chat", "attachments_not_supported");
        self.w.emitter.toast(ToastKind::Info, text);
    }

    fn unsupported(&self) {
        self.w.emitter.toast(
            ToastKind::Info,
            "Not available for a workspace on a paired machine",
        );
    }

    async fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        self.try_call(method, params)
            .await
            .map_err(CallError::into_message)
    }

    async fn try_call(&self, method: &str, params: Value) -> Result<Value, CallError> {
        manager().call(&self.conn, method, params).await
    }

    fn session(&self, v: Value) -> Result<ChatSession, String> {
        read::<ChatSession>(v).map(|mut row| {
            row.id = self.tag(&row.id);
            row.workspace_id = self.tag(&row.workspace_id);
            row
        })
    }

    async fn run(&self, raw: String, cmd: Command) {
        use Command as C;
        match cmd {
            C::LoadSessions { workspace_id } => self.sessions(&raw, workspace_id).await,
            C::LoadMessages {
                chat_session_id,
                before_message_id,
            } => {
                self.messages(&raw, chat_session_id, before_message_id)
                    .await
            }
            C::CreateSession { launch, .. } => {
                match self
                    .call("create_chat_session", json!({ "workspace_id": raw }))
                    .await
                    .and_then(|v| self.session(v))
                {
                    Ok(session) => {
                        let chat_session_id = session.id.clone();
                        self.emit(Event::SessionCreated(session));
                        if let Some(launch) = launch {
                            self.emit(Event::ConfigureSession {
                                chat_session_id,
                                launch,
                            });
                        }
                    }
                    Err(e) => self.failed(e),
                }
            }
            C::ArchiveSession {
                workspace_id,
                chat_session_id,
                auto_replace,
            } => {
                let Some((_, cs)) = ids::split(&chat_session_id) else {
                    return;
                };
                // The snake-case name is what older servers read.
                let params = json!({"chat_session_id": cs, "autoReplace": auto_replace,
                    "auto_replace": auto_replace});
                match self.call("archive_chat_session", params).await {
                    Ok(v) => self.emit(Event::SessionArchived {
                        workspace_id,
                        chat_session_id,
                        replacement: self.session(v).ok(),
                    }),
                    Err(e) => self.failed(e),
                }
            }
            C::RenameSession {
                chat_session_id,
                name,
            } => {
                let name = match claudette::model::validate_session_name(&name) {
                    Ok(name) => name,
                    Err(e) => return self.failed(e),
                };
                let params = json!({"chat_session_id": raw, "name": name});
                match self.call("rename_chat_session", params).await {
                    Ok(_) => self.emit(Event::SessionRenamed {
                        chat_session_id,
                        name,
                    }),
                    Err(e) => self.failed(e),
                }
            }
            C::ResetSession(id) => {
                match self
                    .call("reset_agent_session", json!({ "chat_session_id": raw }))
                    .await
                {
                    Ok(_) => self.emit(Event::SessionReset(id)),
                    Err(e) => self.failed(e),
                }
            }
            C::SendMessage { .. } => self.send(cmd).await,
            C::StopTurn {
                chat_session_id, ..
            } => {
                match self
                    .call("stop_agent", json!({ "chat_session_id": raw }))
                    .await
                {
                    // Some hosts stop without an exit event.
                    Ok(_) => self.emit(Event::Turn {
                        chat_session_id,
                        update: finished(Some("Agent was stopped".into())),
                    }),
                    Err(e) => self.failed(e),
                }
            }
            C::Reply {
                chat_session_id,
                tool_use_id,
                reply,
            } => self.reply(&raw, chat_session_id, tool_use_id, reply).await,
            C::Steer {
                chat_session_id,
                id,
                ..
            } => self.emit(Event::Steered {
                chat_session_id,
                id,
                result: Err(t("chat", "steer_remote_unsupported").into()),
            }),
            C::SessionDirs {
                chat_session_id,
                op,
                ..
            } => self.dirs(&raw, chat_session_id, op).await,
            C::LoadTaskHistory {
                workspace_id,
                skip,
                asked,
            } => {
                let rows = self.task_history(&raw, skip).await.unwrap_or_default();
                self.emit(Event::TaskHistory {
                    workspace_id,
                    asked,
                    rows,
                });
            }
            C::LoadSubagents { chat_session_id } => self.agents(&raw, chat_session_id).await,
            C::MigrateRemoteChat { .. } => {
                let params = json!({"chat_session_id": raw});
                // A standalone server cannot stage the history; start over
                // there rather than resume it under the wrong harness.
                if self
                    .call("prepare_cross_harness_migration", params.clone())
                    .await
                    .is_err()
                    && let Err(e) = self.call("reset_agent_session", params).await
                {
                    self.failed(e);
                }
            }
            C::StopChildRun { session, id } => {
                let params = json!({"chat_session_id": raw, "id": id});
                if let Err(e) = self.call("request_child_run_stop", params).await {
                    self.failed(e);
                }
                self.agents(&raw, session).await;
            }
            C::StopBackgroundTask { task_id, .. } => {
                let params = json!({"chat_session_id": raw, "task_id": task_id});
                if let Err(e) = self.call("stop_agent_background_task", params).await {
                    self.failed(e);
                }
            }
            C::StopAgents { task_ids, .. } => {
                let mut errors = Vec::new();
                for task in task_ids {
                    let params = json!({"chat_session_id": raw, "task_id": task});
                    let done = self.call("stop_agent_background_task", params).await;
                    errors.extend(done.err().map(|e| e.to_string()));
                }
                crate::backend::background_tasks::report_unstopped(self.w, &errors);
            }
            C::CreateWorkspace { name, .. } => self.create(&raw, name).await,
            C::Review(cmd) => self.review(raw, cmd).await,
            C::Trust(cmd) => self.trust(raw, cmd).await,
            C::RestoreWorkspace { workspace_id } => {
                match self
                    .call("restore_workspace", json!({ "workspace_id": raw }))
                    .await
                    .and_then(|v| self.workspace(v))
                {
                    Ok(row) => {
                        self.update(RemoteUpdate::Workspace(WorkspaceChange::Row {
                            workspace: row,
                            select: false,
                        }));
                    }
                    Err(e) => self.failed(e),
                }
                self.emit(Event::WorkspaceRestoreFailed(workspace_id));
            }
            C::Lifecycle(LifecycleCmd::Archive { workspace_id, .. }) => {
                match self
                    .call("archive_workspace", json!({ "workspace_id": raw }))
                    .await
                {
                    Ok(_) => self.update(RemoteUpdate::Workspace(WorkspaceChange::Archived(
                        workspace_id,
                    ))),
                    Err(e) => {
                        self.failed(e);
                        self.update(RemoteUpdate::ArchiveFailed(workspace_id));
                    }
                }
            }
            C::LoadChanges { workspace_id, .. } => {
                let result = self
                    .call("load_diff_files", json!({ "workspace_id": raw }))
                    .await
                    .and_then(changes);
                self.emit(Event::Changes {
                    workspace_id,
                    result,
                });
            }
            C::LoadFileDiff {
                workspace_id,
                worktree,
                merge_base,
                path,
                request,
                source,
            } => {
                let result = self.diff(&worktree, &merge_base, &path, source).await;
                self.emit(Event::FileDiff {
                    workspace_id,
                    request,
                    result: result.map(Into::into),
                });
            }
            C::ReadDiffText {
                workspace_id,
                request,
                preview,
                ..
            } => self.emit(Event::DiffText {
                workspace_id,
                request,
                preview,
                result: Err(elsewhere()),
                cut: None,
            }),
            C::LoadDiffContext {
                workspace_id,
                request,
                ..
            } => self.emit(Event::DiffContext {
                workspace_id,
                request,
                result: Err(elsewhere()),
            }),
            C::LoadFileList {
                workspace_id,
                started,
                ..
            } => self.emit(Event::FileList {
                workspace_id,
                started,
                files: Err(elsewhere()),
            }),
            C::ReadFile {
                workspace_id,
                request,
                path,
                ..
            } => self.emit(Event::FileContent {
                request,
                workspace_id,
                path,
                result: Err(elsewhere()),
            }),
            C::LoadCheckpoints {
                workspace_id,
                chat_session_id,
            } => self.emit(Event::Checkpoints {
                workspace_id,
                chat_session_id,
                result: Ok(Vec::new()),
            }),
            C::PickAttachments { .. } | C::AttachPaths { .. } => self.no_attachments(),
            #[cfg(claudette_image_bridge)]
            C::PasteAttachment { .. } => self.no_attachments(),
            // Loaded with the machine's data, kept by the host, or not
            // shown for a paired workspace.
            C::ResolveBaseBranch { .. }
            | C::ReorderSessions { .. }
            | C::LoadTerminalTabs { .. }
            | C::ReorderTerminalTabs { .. }
            | C::LoadGutterBase { .. }
            | C::Lifecycle(LifecycleCmd::Wake { .. }) => {}
            _ => self.unsupported(),
        }
    }

    async fn sessions(&self, raw: &str, workspace_id: String) {
        let rows = self
            .call(
                "list_chat_sessions",
                json!({"workspace_id": raw, "include_archived": false}),
            )
            .await
            .and_then(read::<Vec<Value>>);
        match rows {
            // One unreadable row must not hide the other chats.
            Ok(rows) => self.emit(Event::Sessions {
                workspace_id,
                sessions: rows
                    .into_iter()
                    .filter_map(|v| self.session(v).ok())
                    .collect(),
                recent: Vec::new(),
            }),
            Err(e) => {
                self.emit(Event::SessionListFailed(workspace_id));
                self.failed(e);
            }
        }
    }

    async fn page(&self, raw: &str, before: Option<&str>, limit: usize) -> Result<Page, String> {
        let mut params = json!({"chat_session_id": raw, "limit": limit});
        if let Some(before) = before {
            params["before_message_id"] = json!(before);
        }
        let mut v = match self.call("get_chat_snapshot", params).await {
            Ok(v) => v,
            Err(e) if e.starts_with("Unknown method") && before.is_none() => {
                let v = self
                    .call("load_chat_history", json!({ "chat_session_id": raw }))
                    .await?;
                return Ok(Page {
                    messages: read(v)?,
                    turns: Vec::new(),
                    has_more: false,
                    status: None,
                    controls: Vec::new(),
                });
            }
            Err(e) => return Err(e),
        };
        Ok(Page {
            messages: read(v["messages"].take())?,
            turns: read(v["completed_turns"].take()).unwrap_or_default(),
            has_more: v["has_more"].as_bool().unwrap_or(false),
            status: read(v["session"]["agent_status"].take()).ok(),
            controls: v["pending_controls"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(prompt)
                .collect(),
        })
    }

    async fn messages(&self, raw: &str, cs: String, before: Option<String>) {
        let asked = Instant::now();
        let mut page = match self.page(raw, before.as_deref(), PAGE).await {
            Ok(page) => page,
            Err(e) => {
                self.update(RemoteUpdate::HistoryFailed(cs));
                return self.failed(e);
            }
        };
        let mut ws = String::new();
        for m in &mut page.messages {
            m.chat_session_id.clone_from(&cs);
            m.workspace_id = self.tag(&m.workspace_id);
            ws.clone_from(&m.workspace_id);
        }
        let prepended = before.is_some();
        self.emit(Event::Messages {
            chat_session_id: cs.clone(),
            messages: page.messages,
            conclusions: Vec::new(),
            attachments: Vec::new(),
            turns: if prepended { Vec::new() } else { page.turns },
            checkpoints: None,
            prepended,
            has_more: page.has_more,
        });
        if !prepended {
            self.catch_up(cs, ws, asked, page.status, page.controls);
        }
    }

    /// Prompts and a running turn this window missed. Anything a live event
    /// changed since `asked` is newer than the snapshot.
    fn catch_up(
        &self,
        cs: String,
        ws: String,
        asked: Instant,
        status: Option<AgentStatus>,
        controls: Vec<PromptInfo>,
    ) {
        let Some(status) = status else { return };
        let (running, stale, fresh) = {
            let mut track = track::state();
            // The host updates its status after it reports the end, so a
            // snapshot taken right after a turn can still say it runs.
            let current = !track.ended.contains_key(&cs);
            let running = matches!(status, AgentStatus::Running | AgentStatus::Compacting)
                && current
                && !track.sending.contains(&cs);
            let stale: Vec<String> = track
                .prompts
                .get(&cs)
                .into_iter()
                .flatten()
                .filter(|(p, at)| {
                    *at < asked && !controls.iter().any(|c| c.tool_use_id == p.tool_use_id)
                })
                .map(|(p, _)| p.tool_use_id.clone())
                .collect();
            for tool in &stale {
                track.resolve(&cs, tool);
            }
            let fresh: Vec<PromptInfo> = controls
                .into_iter()
                .filter(|p| current && track.prompt(&cs, p))
                .collect();
            (running, stale, fresh)
        };
        for tool_use_id in stale {
            self.emit(Event::PromptResolved {
                chat_session_id: cs.clone(),
                tool_use_id,
            });
        }
        if ws.is_empty() {
            return;
        }
        if running {
            self.emit(started(ws.clone(), cs.clone()));
        }
        for prompt in fresh {
            self.emit(Event::Prompt {
                workspace_id: ws.clone(),
                chat_session_id: cs.clone(),
                prompt,
            });
        }
    }

    async fn send(&self, cmd: Command) {
        let Command::SendMessage {
            workspace_id,
            chat_session_id: cs,
            prompt,
            options: o,
            attachments,
            cli,
            ..
        } = cmd
        else {
            return;
        };
        let fail = |error: String| {
            self.emit(Event::Turn {
                chat_session_id: cs.clone(),
                update: finished(Some(error)),
            })
        };
        let Some((_, raw)) = ids::split(&cs) else {
            return fail("The chat belongs to another machine.".into());
        };
        if !attachments.is_empty() {
            return fail(t("chat", "attachments_not_supported").into());
        }
        let message_id = cli
            .message_id
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let params = json!({
            "chat_session_id": raw,
            "message_id": message_id,
            "content": prompt,
            "mentioned_files": cli.mentioned_files,
            "permission_level": o.permission_level,
            "model": o.model,
            "fast_mode": o.fast,
            "thinking_enabled": o.thinking,
            "plan_mode": o.plan_mode,
            "effort": o.effort,
            "chrome_enabled": o.chrome,
            "disable_1m_context": o.disable_1m_context,
            "backend_id": o.backend_id,
        });
        let sent = Instant::now();
        track::state().sending.insert(cs.clone());
        let result = self.try_call("send_chat_message", params).await;
        let ended = {
            let mut track = track::state();
            track.sending.remove(&cs);
            track.ended_since(&cs, sent)
        };
        match result {
            Ok(_) => {
                self.emit(Event::UserMessagePersisted {
                    msg: message_row(&workspace_id, &cs, message_id, ChatRole::User, prompt),
                    attachments: Vec::new(),
                    steering: false,
                });
                if !ended {
                    self.emit(started(workspace_id, cs));
                }
            }
            Err(CallError::Rejected(e)) => fail(e),
            // The host may have taken it. Ask before offering it again.
            Err(CallError::Lost(e)) => {
                tracing::warn!(target: "claudette::remote", error = %e, "no reply to a message");
                self.update(RemoteUpdate::Unconfirmed {
                    chat_session_id: cs,
                    message_id,
                });
            }
        }
    }

    /// Whether an unconfirmed message is in the host's history.
    /// Only its id proves it: an earlier message can have the same text.
    pub(super) async fn verify(&self, cs: String, message_id: String) {
        let Some((_, raw)) = ids::split(&cs) else {
            return;
        };
        // Errors leave it unconfirmed: the next connection asks again.
        if let Ok(page) = self.page(raw, None, 20).await {
            self.update(RemoteUpdate::Delivered {
                accepted: page.messages.iter().any(|m| m.id == message_id),
                chat_session_id: cs,
                message_id,
            });
        }
    }

    async fn reply(&self, raw: &str, cs: String, tool_use_id: String, reply: Reply) {
        let info = track::state().pending(&cs, &tool_use_id);
        let call = info.as_ref().and_then(|info| answer(raw, info, &reply));
        let Some((method, params)) = call else {
            return self.emit(Event::ReplyFailed { tool_use_id });
        };
        match self.call(method, params).await {
            Ok(_) => {
                track::state().resolve(&cs, &tool_use_id);
                if let Reply::Plan {
                    approved: true,
                    accept_edits,
                    ..
                } = reply
                {
                    self.emit(Event::PlanApproved {
                        chat_session_id: cs.clone(),
                        accept_edits,
                    });
                }
                self.emit(Event::PromptResolved {
                    chat_session_id: cs,
                    tool_use_id,
                });
            }
            Err(e) => {
                self.emit(Event::ReplyFailed { tool_use_id });
                self.failed(e);
            }
        }
    }

    async fn dirs(&self, raw: &str, cs: String, op: DirOp) {
        let quiet = op == DirOp::Load;
        let mut calls = Vec::new();
        match op {
            DirOp::Load | DirOp::List => {}
            DirOp::Add(paths) => {
                calls.extend(
                    paths
                        .into_iter()
                        .map(|p| ("add_session_additional_dir", Some(p))),
                );
            }
            DirOp::Remove(paths) => {
                calls.extend(
                    paths
                        .into_iter()
                        .map(|p| ("remove_session_additional_dir", Some(p))),
                );
            }
            DirOp::Clear => calls.push(("clear_session_additional_dirs", None)),
            // A folder picker would offer this machine's folders.
            DirOp::Pick => return self.unsupported(),
        }
        for (method, path) in calls {
            let params = json!({"chat_session_id": raw, "path": path});
            if let Err(e) = self.call(method, params).await {
                self.failed(e);
            }
        }
        match self
            .call(
                "list_session_additional_dirs",
                json!({ "chat_session_id": raw }),
            )
            .await
            .and_then(read::<Vec<String>>)
        {
            Ok(dirs) => self.emit(Event::SessionDirs {
                chat_session_id: cs,
                dirs,
            }),
            Err(e) if !quiet => self.failed(e),
            Err(_) => {}
        }
    }

    async fn task_history(
        &self,
        raw: &str,
        skip: Option<String>,
    ) -> Result<Vec<crate::tasks::Other>, String> {
        let params = json!({"workspace_id": raw, "include_archived": true});
        let sessions: Vec<Value> = read(self.call("list_chat_sessions", params).await?)?;
        let mut out = Vec::new();
        for session in sessions.into_iter().filter_map(|v| self.session(v).ok()) {
            if Some(&session.id) == skip.as_ref() {
                continue;
            }
            let Some((_, id)) = ids::split(&session.id) else {
                continue;
            };
            let params = json!({ "chat_session_id": id });
            let (turns, runs) = tokio::join!(
                self.call("load_completed_turns", params.clone()),
                self.call("get_subagent_runs", params)
            );
            let turns: Vec<claudette::model::CompletedTurnData> =
                turns.and_then(read).unwrap_or_default();
            let runs: Vec<SubagentRun> = runs.and_then(read).unwrap_or_default();
            out.push(crate::tasks::reduce(session, &turns, &runs));
        }
        Ok(out)
    }

    async fn agents(&self, raw: &str, cs: String) {
        let params = json!({ "chat_session_id": raw });
        let (runs, children) = tokio::join!(
            self.call("get_subagent_runs", params.clone()),
            self.call("list_child_runs", params)
        );
        let mut runs: Vec<SubagentRun> = runs.and_then(read).unwrap_or_default();
        let mut children: Vec<ChildRun> = children.and_then(read).unwrap_or_default();
        runs.iter_mut().for_each(|r| r.session_id.clone_from(&cs));
        children
            .iter_mut()
            .for_each(|r| r.session_id.clone_from(&cs));
        self.emit(Event::SubagentRuns {
            chat_session_id: cs,
            runs,
            children,
        });
    }

    /// `{workspace, default_session_id, …}`, or the bare row older servers
    /// return.
    fn workspace(&self, mut v: Value) -> Result<Box<Workspace>, String> {
        let row = if v["workspace"].is_object() {
            v["workspace"].take()
        } else {
            v
        };
        read::<Workspace>(row)
            .map(|ws| Box::new(scoped(&self.conn, ws)))
            .map_err(|_| t("sidebar", "remote_invalid_workspace").to_owned())
    }

    /// Only starting a review has a remote form.
    async fn review(&self, repo: String, cmd: ReviewCmd) {
        let repo_id = cmd.repo_id().to_owned();
        let update = match cmd {
            ReviewCmd::Start(request) => {
                let number = request.number;
                let result = self.start_review(repo, *request).await.map(Box::new);
                ReviewUpdate::Started {
                    repo_id,
                    number,
                    result,
                }
            }
            ReviewCmd::Changes { generation, .. } => ReviewUpdate::Changes {
                repo_id,
                generation,
                result: Ok(Vec::new()),
            },
            command => ReviewUpdate::Settings {
                repo_id,
                write: !matches!(command, ReviewCmd::LoadSettings { .. }),
                generation: match command {
                    ReviewCmd::LoadSettings { generation, .. } => generation,
                    _ => 0,
                },
                result: Err(t("sidebar", "remote_owner_only").to_owned()),
            },
        };
        self.emit(Event::Review(Box::new(update)));
    }

    async fn start_review(
        &self,
        repo: String,
        mut request: ReviewRequest,
    ) -> Result<ReviewStarted, String> {
        request.repo_id = repo;
        let params = serde_json::to_value(request).map_err(|e| e.to_string())?;
        let reply = self.call("create_review_workspace", params).await?;
        let mut started: ReviewStarted = read(reply)?;
        started.workspace = scoped(&self.conn, started.workspace);
        started.default_session_id = self.tag(&started.default_session_id);
        started.link = scoped_link(&self.conn, started.link);
        self.update(RemoteUpdate::Workspace(WorkspaceChange::Row {
            workspace: Box::new(started.workspace.clone()),
            select: false,
        }));
        Ok(started)
    }

    async fn trust(&self, raw: String, cmd: TrustCmd) {
        let update = match cmd {
            TrustCmd::LoadHead { workspace_id } => {
                let params = json!({ "workspace_id": raw });
                let reply = self.call("workspace_code_head", params).await;
                let result = reply.and_then(|v| read(v["head_sha"].clone()));
                TrustUpdate::Head {
                    workspace_id,
                    result,
                }
            }
            TrustCmd::Allow {
                workspace_id,
                head_sha,
            } => {
                let params = json!({ "workspace_id": raw, "head_sha": head_sha });
                let reply = self.call("allow_workspace_code", params).await;
                let result = reply.and_then(|v| read(v["changed"].clone()));
                TrustUpdate::Allowed {
                    workspace_id,
                    result,
                }
            }
            TrustCmd::Answer { .. } => return,
        };
        self.emit(Event::Trust(Box::new(update)));
    }

    async fn create(&self, repo: &str, name: String) {
        let name = if name.trim().is_empty() {
            claudette::names::NameGenerator::new().generate().slug()
        } else {
            name
        };
        let params = json!({"repository_id": repo, "name": name});
        let result = self
            .call("create_workspace", params)
            .await
            .and_then(|v| self.workspace(v));
        match result {
            Ok(workspace) => self.update(RemoteUpdate::Workspace(WorkspaceChange::Row {
                workspace,
                select: true,
            })),
            Err(e) => self.failed(e),
        }
        self.update(RemoteUpdate::CreateDone(self.tag(repo)));
    }

    async fn diff(
        &self,
        worktree: &str,
        merge_base: &str,
        path: &str,
        source: DiffSource,
    ) -> Result<FileDiff, String> {
        let (_, worktree) = ids::split(worktree).ok_or_else(elsewhere)?;
        let (method, params) = match source {
            DiffSource::Worktree { layer } => (
                "load_file_diff",
                json!({"worktree_path": worktree, "file_path": path, "merge_base": merge_base,
                    "diff_layer": layer.map(|l| l.as_str())}),
            ),
            DiffSource::Commit { hash } => (
                "load_commit_file_diff",
                json!({"worktree_path": worktree, "file_path": path, "commit_hash": hash}),
            ),
            DiffSource::Checkpoint { .. } => return Err(elsewhere()),
        };
        let diff: FileDiff = self.call(method, params).await.and_then(read)?;
        if diff.path != path {
            return Err("The paired machine returned a different file.".into());
        }
        Ok(diff)
    }

    /// Reload this machine's repositories and workspaces after lost events.
    pub(super) async fn refresh(&self) {
        match self.call("load_initial_data", json!({})).await {
            Ok(initial_data) => self.update(RemoteUpdate::Refreshed {
                id: self.conn.clone(),
                initial_data,
            }),
            Err(e) => self.failed(e),
        }
    }
}

pub(super) fn host<'a>(w: &'a Worker, conn: &str) -> Host<'a> {
    Host {
        w,
        conn: conn.to_owned(),
    }
}

/// `read_plan_file` on the machine that wrote it.
pub async fn read_plan(conn: &str, path: &str) -> Result<String, ()> {
    let plan = manager()
        .call(conn, "read_plan_file", json!({ "path": path }))
        .await
        .map_err(|_| ())?;
    plan.as_str().map(str::to_owned).ok_or(())
}

fn elsewhere() -> String {
    "Available on the machine that owns this workspace.".into()
}

fn finished(error: Option<String>) -> TurnUpdate {
    TurnUpdate::Finished {
        turn_id: None,
        cost_usd: None,
        duration_ms: None,
        input_tokens: None,
        output_tokens: None,
        context_tokens: None,
        error,
    }
}

fn changes(mut v: Value) -> Result<ChangesSnapshot, String> {
    let commits: Vec<CommitEntry> = read(v["commits"].take()).unwrap_or_default();
    Ok(ChangesSnapshot {
        merge_base: read(v["merge_base"].take())?,
        files: read::<Vec<DiffFile>>(v["files"].take())?,
        staged: read::<Option<StagedDiffFiles>>(v["staged_files"].take()).unwrap_or_default(),
        history: (!commits.is_empty()).then(|| Arc::new(History::remote(commits))),
    })
}

#[cfg(test)]
#[path = "route_tests.rs"]
mod tests;
