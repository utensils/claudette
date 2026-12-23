//! Paired-machine verbs for the opt-in debug driver (`debug_server.rs`),
//! used to check two isolated instances against each other:
//!
//! - `remote_state`: sharing status, saved and live connections, each live
//!   machine's repositories and workspaces, and the open chat.
//! - `remote_share {on}`, `remote_pair {connection}`, `remote_trust`.
//! - `remote_connect` / `remote_disconnect` / `remote_remove {id}`.
//! - `remote_create {repo_id}`, `remote_archive {workspace_id}`.
//! - `chat_send {text}`, `chat_stop`, `chat_new`, `chat_rename {name}`,
//!   `chat_close`: the selected workspace's open chat, local or paired.
//! - `chat_reply {allow}` or `{answers}`: its first waiting prompt.

use serde_json::{Value, json};

use crate::backend::{Command, PermissionChoice, PromptKind, Reply};
use crate::debug_workspace::Out;
use crate::state::{Action, AppState};
use crate::views::remote::RemoteAction;

fn chat(s: &AppState) -> Option<(String, String)> {
    let ws = s.selected_workspace.clone()?;
    let cs = s.active_session_id(&ws)?.to_owned();
    Some((ws, cs))
}

fn chat_json(s: &AppState) -> Value {
    let Some((ws, cs)) = chat(s) else {
        return Value::Null;
    };
    let transcript = s.transcripts.get(&cs);
    let composer = s.composers.get(&cs);
    json!({
        "workspace_id": ws,
        "session_id": cs,
        "sessions": s.sessions.get(&ws).into_iter().flatten()
            .map(|c| json!({"id": c.id, "name": c.name})).collect::<Vec<_>>(),
        "loaded": transcript.is_some_and(|t| t.loaded),
        "messages": transcript.into_iter().flat_map(|t| &t.messages)
            .map(|m| json!({"id": m.id, "role": m.role, "content": m.content}))
            .collect::<Vec<_>>(),
        "running": s.session_running(&cs),
        "segments": s.live.get(&cs).map(|l| l.segments.len()),
        "failed": s.failed_turns.get(&cs),
        "draft": composer.map(|c| c.text.clone()),
        "queue": composer.map(|c| c.queue.items.iter().map(|q| q.text.clone())
            .collect::<Vec<_>>()),
        "prompts": s.agents.prompts.get(&cs).into_iter().flatten()
            .map(|p| json!({"tool": p.info.tool_name, "input": p.info.input}))
            .collect::<Vec<_>>(),
        "changes": s.changes.get(&ws).and_then(|c| c.files.as_ref())
            .map(|r| match r {
                Ok(files) => json!(files.iter().map(|f| f.path.clone()).collect::<Vec<_>>()),
                Err(e) => json!({"error": e}),
            }),
    })
}

pub fn state_json(s: &AppState) -> Value {
    let machines: Vec<Value> = s
        .remote
        .saved
        .iter()
        .map(|c| {
            let m = s.remotes.machine(&c.id);
            json!({
                "id": c.id,
                "name": c.name,
                "active": s.remote.active.contains(&c.id),
                "connecting": s.remote.connecting.contains(&c.id),
                "reconnecting": s.remote.reconnecting(&c.id),
                "auto_connect": c.auto_connect,
                "repositories": m.into_iter().flat_map(|m| &m.repositories)
                    .map(|r| json!({"id": r.id, "name": r.name})).collect::<Vec<_>>(),
                "workspaces": m.into_iter().flat_map(|m| &m.workspaces)
                    .map(|w| json!({"id": w.id, "name": w.name, "status": w.status,
                        "branch": w.branch_name, "agent": w.agent_status}))
                    .collect::<Vec<_>>(),
            })
        })
        .collect();
    json!({
        "sharing": s.remote.host.running,
        "connection_string": s.remote.host.connection_string,
        "clients": s.remote.host.connected_clients,
        "host_error": s.remote.host_error,
        "error": s.remote.error,
        "connect_error": s.remote.connect_error,
        "trust": s.remote.trust.is_some(),
        "machines": machines,
        "chat": chat_json(s),
    })
}

fn reply(s: &AppState, cs: &str, p: &Value) -> Option<Command> {
    let info = &s.agents.prompts.get(cs)?.first()?.info;
    let allow = p["allow"].as_bool().unwrap_or(false);
    let reply = match info.kind {
        PromptKind::Question => Reply::Answers(serde_json::from_value(p["answers"].clone()).ok()?),
        PromptKind::Plan => Reply::Plan {
            approved: allow,
            accept_edits: false,
            feedback: None,
        },
        PromptKind::Permission => Reply::Permission(if allow {
            PermissionChoice::AllowOnce
        } else {
            PermissionChoice::Deny
        }),
    };
    Some(Command::Reply {
        chat_session_id: cs.to_owned(),
        tool_use_id: info.tool_use_id.clone(),
        reply,
    })
}

pub fn dispatch(cmd: &str, p: &Value, s: &mut AppState) -> Option<Result<Out, String>> {
    let text = |key: &str| p[key].as_str().unwrap_or_default().to_owned();
    let remote = |s: &mut AppState, a| s.act(Action::Remote(a));
    match cmd {
        "remote_state" => return Some(Ok(Out::Reply(state_json(s)))),
        "remote_share" if p["on"] == false => remote(s, RemoteAction::StopSharing),
        "remote_share" => remote(s, RemoteAction::StartSharing),
        "remote_pair" => {
            s.remote.conn_input = text("connection");
            remote(s, RemoteAction::SubmitConnectionString);
        }
        "remote_trust" => remote(s, RemoteAction::Trust),
        "remote_connect" => remote(s, RemoteAction::Connect(text("id"))),
        "remote_disconnect" => remote(s, RemoteAction::Disconnect(text("id"))),
        "remote_remove" => remote(s, RemoteAction::Remove(text("id"))),
        "remote_create" => remote(s, RemoteAction::CreateWorkspace(text("repo_id"))),
        "remote_archive" => remote(s, RemoteAction::ArchiveWorkspace(text("workspace_id"))),
        "chat_send" | "chat_stop" | "chat_new" | "chat_rename" | "chat_close" | "chat_reply" => {
            let Some((workspace_id, chat_session_id)) = chat(s) else {
                return Some(Err("no chat is open".into()));
            };
            match cmd {
                "chat_send" => {
                    s.composer(&chat_session_id).text = text("text");
                    s.act(Action::Send {
                        workspace_id,
                        chat_session_id,
                    });
                }
                "chat_stop" => s.send(Command::StopTurn {
                    chat_session_id,
                    from_agent: false,
                }),
                "chat_new" => s.send(Command::CreateSession {
                    workspace_id,
                    launch: None,
                }),
                "chat_rename" => s.send(Command::RenameSession {
                    chat_session_id,
                    name: text("name"),
                }),
                "chat_close" => s.send(Command::ArchiveSession {
                    workspace_id,
                    chat_session_id,
                    auto_replace: true,
                }),
                _ => match reply(s, &chat_session_id, p) {
                    Some(c) => s.send(c),
                    None => return Some(Err("no matching prompt".into())),
                },
            }
        }
        _ => return None,
    }
    Some(Ok(Out::Frames))
}
