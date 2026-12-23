//! /clear keeps the tab and the working tree. Compare the confirmation
//! with the current session before resetting the live process and history.
use super::{Worker, reset_session, with_db};
use crate::backend::turn::next_turn_id;

#[derive(Debug, Clone)]
pub struct ClearRequest {
    pub workspace: String,
    pub session: String,
    pub last_id: Option<String>,
}

struct Hold<'a>(&'a Worker, &'a str, u64);
impl Drop for Hold<'_> {
    fn drop(&mut self) {
        self.0.runtime.release_turn(self.1, self.2);
    }
}

pub(crate) async fn clear_conversation(w: &Worker, request: &ClearRequest) -> Result<(), String> {
    let cs = &request.session;
    let token = next_turn_id();
    w.runtime.reserve_clear(&request.workspace, cs, token)?;
    let _hold = Hold(w, cs, token);
    if w.running
        .lock()
        .map_err(|_| "Cannot check running agents")?
        .contains_key(cs)
    {
        return Err("Cannot clear conversation while the agent is running".into());
    }
    let live = w
        .runtime
        .sessions
        .lock()
        .await
        .get(cs)
        .map(|live| (live.session.pid(), live.progress.busy()));
    if live.is_some_and(|(_, agents)| agents) {
        return Err("Wait for the background agent or workflow to finish or stop it before clearing this conversation.".into());
    }
    if let Some((pid, _)) = live
        && w.runtime.shell_tasks.running(cs, pid).await
    {
        return Err("Wait for the background command to finish or stop it before clearing this conversation.".into());
    }
    let req = request.clone();
    with_db(w, move |db| {
        let session = db
            .get_chat_session(&req.session)
            .map_err(|e| e.to_string())?
            .ok_or("Chat session not found")?;
        if session.workspace_id != req.workspace {
            return Err("Chat session does not belong to this workspace".into());
        }
        let last = db
            .list_chat_messages_page(&req.session, 1, None)
            .map_err(|e| e.to_string())?;
        if req.last_id.as_deref() != last.first().map(|m| m.id.as_str()) {
            return Err(
                "This conversation changed. Review the latest messages and try again.".into(),
            );
        }
        Ok(())
    })
    .await?;
    reset_session(w, cs.to_owned(), None).await
}
