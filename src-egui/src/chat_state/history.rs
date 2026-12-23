//! Actions for completed turns. Build the index once per message page, never
//! in the list's measurement or paint loops.
use crate::backend::rollback::turn::{Draft, Request};
use crate::backend::{Command, ToastKind};
use crate::state::AppState;
use std::collections::HashMap;

use claudette::model::{ChatMessage, ChatRole, ConversationCheckpoint};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rollback {
    /// None clears the chat. Only the first real prompt can offer that.
    pub checkpoint: Option<String>,
    pub files: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Targets {
    pub fork: Option<String>,
    pub rollback: Option<Rollback>,
}

#[derive(Clone, Debug, Default)]
pub struct History {
    checkpoints: Vec<ConversationCheckpoint>,
    by_prompt: HashMap<String, Targets>,
    revision: u64,
}

fn restorable(cp: &ConversationCheckpoint, latest: &ConversationCheckpoint) -> bool {
    cp.has_file_state
        || cp.commit_hash.is_some() && (cp.id == latest.id || cp.commit_hash != latest.commit_hash)
}

impl History {
    pub fn get(&self, prompt_id: &str) -> Option<&Targets> {
        self.by_prompt.get(prompt_id)
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn page(
        &mut self,
        messages: &[ChatMessage],
        has_more: bool,
        checkpoints: Option<Vec<ConversationCheckpoint>>,
    ) {
        if let Some(rows) = checkpoints {
            self.checkpoints = rows;
        }
        self.by_prompt.clear();
        self.revision = self.revision.wrapping_add(1);
        let index: HashMap<_, _> = self
            .checkpoints
            .iter()
            .map(|cp| (cp.message_id.as_str(), cp))
            .collect();
        let mut previous: Option<&ConversationCheckpoint> = None;
        let mut first = !has_more;
        let mut prompt: Option<&str> = None;
        for msg in messages {
            let cp = index.get(msg.id.as_str()).copied();
            if cp.is_some() {
                previous = cp;
            }
            if msg.role == ChatRole::User {
                let rollback = if first {
                    first = false;
                    Some(Rollback {
                        checkpoint: None,
                        files: self
                            .checkpoints
                            .iter()
                            .any(|c| c.has_file_state || c.commit_hash.is_some()),
                    })
                } else {
                    previous
                        .zip(self.checkpoints.last())
                        .map(|(target, latest)| Rollback {
                            checkpoint: Some(target.id.clone()),
                            files: restorable(target, latest),
                        })
                };
                prompt = Some(&msg.id);
                self.by_prompt.insert(
                    msg.id.clone(),
                    Targets {
                        fork: None,
                        rollback,
                    },
                );
            } else if let (Some(key), Some(target)) = (prompt, cp)
                && let Some(turn) = self.by_prompt.get_mut(key)
            {
                turn.fork = Some(target.id.clone());
            }
        }
    }
}

pub fn fork(
    s: &mut AppState,
    workspace_id: String,
    chat_session_id: Option<String>,
    checkpoint_id: Option<String>,
) {
    if !s.agents.forking.insert(workspace_id.clone()) {
        return;
    }
    s.send(Command::ForkWorkspace {
        workspace_id,
        chat_session_id,
        checkpoint_id,
    });
}

pub fn forked(
    s: &mut AppState,
    source: &str,
    result: Result<(Box<claudette::model::Workspace>, String), String>,
) {
    s.agents.forking.remove(source);
    match result {
        Ok((ws, session)) => {
            let id = ws.id.clone();
            s.toasts
                .push(ToastKind::Success, format!("Forked into {}", ws.name));
            s.collapsed_repos.remove(&ws.repository_id);
            s.workspaces.retain(|w| w.id != id);
            s.workspaces.push(*ws);
            s.active_session.insert(id.clone(), session);
            if s.selected_workspace.as_deref() == Some(source) {
                s.select_workspace(&id);
            }
        }
        Err(e) => s.toasts.push(
            ToastKind::Error,
            crate::i18n::tf("chat", "fork_workspace_failed", &[("error", &e)]),
        ),
    }
}

#[derive(Debug)]
pub struct Dialog {
    pub request: Request,
    pub has_files: bool,
    pub preview: String,
    pub saving: bool,
    pub error: Option<String>,
}

impl Dialog {
    pub fn new(prompt: &ChatMessage, session: &str, last: &str, target: &Rollback) -> Self {
        let mut preview = prompt.content.chars().take(100).collect::<String>();
        if preview.len() < prompt.content.len() {
            preview.push_str("...");
        }
        Self {
            request: Request {
                workspace_id: prompt.workspace_id.clone(),
                session_id: session.into(),
                prompt_id: prompt.id.clone(),
                last_id: last.into(),
                checkpoint_id: target.checkpoint.clone(),
                restore_files: false,
            },
            has_files: target.files,
            preview,
            saving: false,
            error: None,
        }
    }
}

pub fn complete(s: &mut AppState, req: Request, result: Result<Draft, String>) {
    let current = s.agents.rollback.as_mut().filter(|d| d.request == req);
    let draft = match result {
        Err(error) => {
            if let Some(dialog) = current {
                dialog.saving = false;
                dialog.error = Some(error);
            } else {
                s.toasts.push(ToastKind::Error, error);
            }
            return;
        }
        Ok(draft) => draft,
    };
    if current.is_some() {
        s.agents.rollback = None;
    }
    let cs = &req.session_id;
    let ws = &req.workspace_id;
    let composer = s.composers.entry(cs.clone()).or_default();
    composer.text = draft.text;
    composer.attachments = draft.files;
    composer.pasted.clear();
    composer.slash = Default::default();
    s.agents.restored_draft = Some(cs.clone());
    s.agents.find.remove(ws);
    s.agents.subagents.remove(cs);
    s.agents.context_tokens.remove(cs);
    s.agents.harness.remove(cs);
    if let Some(entries) = s.agents.prompts.remove(cs) {
        for entry in entries {
            s.agents.forms.remove(&entry.info.tool_use_id);
        }
    }
    if s.last_messages
        .get(ws)
        .is_some_and(|m| m.chat_session_id == *cs)
    {
        s.last_messages.remove(ws);
        if let Some(anchor) = req.checkpoint_id.as_ref()
            && let Some(row) = s.transcripts.get(cs).and_then(|tr| {
                tr.history
                    .checkpoints
                    .iter()
                    .find(|c| &c.id == anchor)
                    .and_then(|c| tr.messages.iter().find(|m| m.id == c.message_id))
            })
        {
            s.last_messages.insert(ws.clone(), row.clone());
        }
    }
    crate::views::review::on_restored(
        s,
        ws,
        req.checkpoint_id.as_deref().unwrap_or(""),
        Some(cs),
        true,
    );
    s.workspace_totals.invalidate(ws);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::tests_support::workspace;

    #[test]
    fn fork_targets_one_answer_once_and_does_not_pull_you_back_after_switching() {
        let mut s = AppState::default();
        for _ in 0..2 {
            fork(&mut s, "w".into(), Some("cs".into()), Some("first".into()));
        }
        assert!(
            matches!(s.outbox.as_slice(),[Command::ForkWorkspace{workspace_id,chat_session_id:Some(cs),checkpoint_id:Some(cp)}]
            if workspace_id=="w" && cs=="cs" && cp=="first")
        );
        s.selected_workspace = Some("other".into());
        forked(
            &mut s,
            "w",
            Ok((Box::new(workspace("forked")), "dest".into())),
        );
        assert_eq!(s.selected_workspace.as_deref(), Some("other"));
        assert_eq!(s.active_session["forked"], "dest");
        assert!(s.agents.forking.is_empty());
    }
}
