//! Client-only setup notices survive a transcript reload without entering
//! chat history, the agent's context or message pagination counts.

use std::collections::{HashMap, VecDeque};
use std::time::Instant;

use crate::backend::setup::{Review, Update};
use crate::backend::{Command, ToastKind};
use crate::i18n::tf;
use crate::state::AppState;

#[derive(Default)]
pub struct SetupState {
    pub reviews: VecDeque<Review>,
    pub remember: bool,
    pub banners: HashMap<String, Banner>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Status {
    Running(Instant),
    Completed,
    Failed,
    TimedOut,
}

#[derive(Debug)]
pub struct Banner {
    pub workspace_id: String,
    pub source: &'static str,
    pub status: Status,
    pub output: String,
    /// Append a finished notice after any messages received during setup.
    /// Keep that position even when an earlier page is loaded later.
    pub after_message: Option<String>,
}

fn label(source: &str) -> &'static str {
    if source == "repo" {
        ".claudette.json"
    } else {
        "settings"
    }
}

impl SetupState {
    fn clear_matching(&mut self, matches: impl Fn(&Review) -> bool) {
        if self.reviews.front().is_some_and(&matches) {
            self.remember = false;
        }
        self.reviews.retain(|r| !matches(r));
    }

    pub fn remove_session(&mut self, cs: &str) {
        self.banners.remove(cs);
        self.clear_matching(|r| r.session_id == cs);
    }

    pub fn remove_workspace(&mut self, ws: &str) {
        self.banners.retain(|_, b| b.workspace_id != ws);
        self.clear_matching(|r| r.workspace_id == ws);
    }
}

pub fn respond(s: &mut AppState, approved: bool) {
    let remember = std::mem::take(&mut s.setup.remember);
    if let Some(review) = s.setup.reviews.pop_front()
        && approved
    {
        s.send(Command::ApproveSetup(Box::new(review), remember));
    }
}

pub fn apply(s: &mut AppState, update: Update) {
    match update {
        Update::Review(r) => {
            if s.workspace(&r.workspace_id).is_some() {
                s.setup.reviews.push_back(r);
            }
        }
        Update::AutoRun(id) => {
            if let Some(repo) = s.repos.iter_mut().find(|repo| repo.id == id) {
                repo.setup_script_auto_run = true;
            }
        }
        Update::Running {
            workspace_id,
            session_id,
            source,
        } => {
            if s.workspace(&workspace_id).is_some() {
                s.setup.banners.insert(
                    session_id,
                    Banner {
                        workspace_id,
                        source: label(source),
                        status: Status::Running(Instant::now()),
                        output: String::new(),
                        after_message: None,
                    },
                );
            }
        }
        Update::Finished {
            workspace_id,
            session_id,
            name,
            result,
        } => {
            // A late completion must not recreate a closed chat or deleted workspace.
            if !s.setup.banners.contains_key(&session_id) && !result.script.is_empty() {
                return;
            }
            if s.workspace(&workspace_id).is_none() {
                return;
            }
            let status = if result.success {
                Status::Completed
            } else {
                s.toasts.push(
                    ToastKind::Error,
                    tf(
                        "modals",
                        "setup_script_failed_toast_named",
                        &[("name", &name)],
                    ),
                );
                if result.timed_out {
                    Status::TimedOut
                } else {
                    Status::Failed
                }
            };
            let after_message = s
                .transcripts
                .get(&session_id)
                .and_then(|tr| tr.messages.last())
                .map(|m| m.id.clone());
            s.setup.banners.insert(
                session_id,
                Banner {
                    workspace_id,
                    source: label(&result.source),
                    status,
                    output: result.output,
                    after_message,
                },
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::tests_support::{repository, workspace};
    use claudette::ops::workspace::SetupResult;

    fn running() -> AppState {
        let mut s = AppState::default();
        s.repos.push(repository("r"));
        s.workspaces.push(workspace("w"));
        apply(
            &mut s,
            Update::Running {
                workspace_id: "w".into(),
                session_id: "c".into(),
                source: "repo",
            },
        );
        s
    }

    fn failure() -> Update {
        Update::Finished {
            workspace_id: "w".into(),
            session_id: "c".into(),
            name: "sample".into(),
            result: SetupResult {
                source: "repo".into(),
                script: "exit 1".into(),
                output: "error".into(),
                exit_code: Some(1),
                success: false,
                timed_out: false,
            },
        }
    }

    #[test]
    fn output_survives_history_reload_and_does_not_affect_message_counts() {
        let mut s = running();
        assert!(matches!(s.setup.banners["c"].status, Status::Running(_)));
        s.transcripts.insert("c".into(), Default::default());
        apply(&mut s, failure());
        let banner = &s.setup.banners["c"];
        assert_eq!(banner.status, Status::Failed);
        assert_eq!(banner.source, ".claudette.json");
        assert_eq!(banner.output, "error");
        assert!(s.transcripts["c"].messages.is_empty());
        assert!(!s.toasts.is_empty());
        crate::workspace_cache::evict(&mut s, "w");
        assert!(s.setup.banners.is_empty());
    }

    #[test]
    fn late_completion_cannot_reopen_a_closed_session() {
        let mut s = running();
        s.setup.remove_session("c");
        apply(&mut s, failure());
        assert!(s.setup.banners.is_empty());
        assert!(s.toasts.is_empty());
    }
}
