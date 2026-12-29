//! Driving an agent's chat session, whoever is doing the driving: create a
//! session, send to it, steer, stop or archive it, see whether it is busy,
//! and answer its prompts.
//!
//! [`AgentHost`] is the seam. The desktop app implements it over its live
//! sessions; tests use the fake in `fake.rs`, so a runner can be tested
//! without agents or worktrees. [`SessionLocks`] orders sends, stops and
//! turn ends within the process, and [`turn`] and [`deadline`] hold the
//! decisions a runner makes about a run. What a run is, and where it is
//! stored, belongs to the caller: nothing here knows.

use std::collections::HashMap;
use std::path::Path;

use crate::slash_commands::SlashCommand;

mod branch;
pub mod deadline;
#[cfg(test)]
pub(crate) mod fake;
mod locks;
#[cfg(test)]
mod tests;
pub mod turn;
mod types;

pub use branch::branch_shas;
pub use locks::{SEND_WAIT_LIMIT, SessionLocks};
pub use types::{
    BackendCheck, LivenessInput, PromptReply, SendSpec, SessionLiveness, SessionPendingPrompt,
};

/// The app, as something that runs agent sessions.
///
/// A caller that sends holds [`SessionLocks::send_lock`] from the check that
/// its run may still send until [`Self::send_prompt`] returns, and a caller
/// that stops waits with [`SessionLocks::wait_for_send`] first. A caller
/// that acts on turn ends holds [`SessionLocks::turn_end_lock`] while it
/// does. The turn-end lock is taken before the send lock, never after.
// `async_trait` marks the boxed futures `#[must_use]` again.
#[allow(clippy::double_must_use)]
#[async_trait::async_trait]
pub trait AgentHost: Send + Sync + 'static {
    fn db_path(&self) -> &Path;
    /// The process's session locks: the same instance for every caller, so
    /// a Stop waits out a send whoever made it.
    fn session_locks(&self) -> &SessionLocks;
    /// Create a fresh chat session tab named `name`.
    async fn create_session(&self, workspace_id: &str, name: &str) -> Result<String, String>;
    /// Send `prompt` as a user turn. Returns once the turn has started.
    async fn send_prompt(
        &self,
        chat_session_id: &str,
        prompt: &str,
        spec: &SendSpec,
    ) -> Result<(), String>;
    /// Steer `prompt` into the session's running turn, as the composer's
    /// steer does. Fails when the session has no steerable turn.
    async fn steer_prompt(&self, chat_session_id: &str, prompt: &str) -> Result<(), String>;
    /// End what the session's agent left running in the background, once no
    /// turn is in flight. [`Self::stop_agent`] is about the turn and leaves
    /// that alone. When this returns the background work is gone.
    async fn stop_background(&self, chat_session_id: &str) -> Result<(), String>;
    /// Stop the session's agent through the ordinary Stop path.
    async fn stop_agent(&self, chat_session_id: &str) -> Result<(), String>;
    /// Stop and drop an idle agent process for `chat_session_id` without
    /// archiving the tab or clearing its persisted resume state. A no-op when
    /// the session is missing, mid-turn, waiting on a prompt, or running
    /// background work.
    async fn release_idle_session(&self, _chat_session_id: &str) -> Result<(), String> {
        Ok(())
    }
    /// Archive a session tab (reversible), without opening a replacement.
    async fn archive_session(&self, chat_session_id: &str) -> Result<(), String>;
    /// Every session with a live agent entry.
    async fn live_sessions(&self) -> HashMap<String, SessionLiveness>;
    /// One session's live state, or `None` when it has no agent entry.
    async fn session(&self, chat_session_id: &str) -> Option<SessionLiveness> {
        self.live_sessions().await.get(chat_session_id).copied()
    }
    /// Pending interactive prompts on `chat_session_id`.
    async fn pending_requests(&self, chat_session_id: &str) -> Vec<SessionPendingPrompt>;
    /// Whether `request_id` is currently pending on `chat_session_id`.
    async fn has_pending_request(&self, chat_session_id: &str, request_id: &str) -> bool {
        self.pending_requests(chat_session_id)
            .await
            .iter()
            .any(|p| p.request_id == request_id)
    }
    /// Deliver an answer or approval decision to a pending prompt on
    /// `chat_session_id`, returning how many pending prompts remain on it.
    async fn respond_to_request(
        &self,
        chat_session_id: &str,
        request_id: &str,
        reply: PromptReply,
    ) -> Result<usize, String>;
    /// Whether the backend a send with `backend_id` and `model` (either
    /// unset for the app's default) resolves to can run a turn. Sign-in and
    /// quota are only found out by sending.
    async fn check_agent(&self, backend_id: Option<&str>, model: Option<&str>) -> BackendCheck;
    /// The skills and commands a prompt may name, for the repository.
    fn skills(&self, repo_path: &Path) -> Vec<SlashCommand>;
    /// The text of slash command `name` when it is a command file of the
    /// repository or the user.
    fn command_text(&self, repo_path: &Path, name: &str) -> Option<String>;
    /// The head commit of `worktree` and its merge base with `base_branch`,
    /// each `None` when git cannot tell.
    async fn branch_shas(
        &self,
        worktree: &str,
        base_branch: &str,
    ) -> (Option<String>, Option<String>) {
        branch_shas(worktree, base_branch).await
    }
}
