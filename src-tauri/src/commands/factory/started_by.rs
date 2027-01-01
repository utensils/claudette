//! Who a create or resume running now is for (#1210): the authenticated
//! remote caller it runs under, else the person at this machine or one of
//! their agents. Never read from a request's params, except that a local
//! caller may say it is an agent (the D34 hint).

use claudette::factory::decided_by::DecidedBy;
use claudette::factory::starter::{ResumedBy, Starter};
use claudette::remote_access::CallerContext;
use claudette::remote_work::StartedBy;

use super::manage::CmdResult;

tokio::task_local! {
    /// The remote caller the current call runs for, set by
    /// `orchestrator::as_remote_caller` around every remote call.
    static REMOTE_CALLER: CallerContext;
    /// The chat of the agent on this machine that makes the current call,
    /// set by `orchestrator::as_ipc_caller` (the D34 hint).
    static AGENT_CHAT: String;
}

/// Run `fut` as a call of the agent in `chat_session_id`.
pub(super) async fn for_agent<F: std::future::Future>(chat_session_id: &str, fut: F) -> F::Output {
    AGENT_CHAT.scope(chat_session_id.to_string(), fut).await
}

/// Run `fut` as `caller`'s own call.
pub(super) async fn for_caller<F: std::future::Future>(
    caller: &CallerContext,
    fut: F,
) -> F::Output {
    REMOTE_CALLER.scope(caller.clone(), fut).await
}

/// The remote caller the current call runs for, if any.
pub(crate) fn remote_caller() -> Option<CallerContext> {
    REMOTE_CALLER.try_with(CallerContext::clone).ok()
}

/// Who answers one of the factory's asks now. `None`: someone at this
/// machine, who leaves no record.
pub(super) fn decided_by() -> Option<DecidedBy> {
    remote_caller().as_ref().map(DecidedBy::from_caller)
}

fn remote() -> Option<CmdResult<Starter>> {
    REMOTE_CALLER
        .try_with(|caller| Starter::from_caller(caller).map_err(Into::into))
        .ok()
}

/// Who becomes the starter of a factory created or first started now.
pub(super) fn starter() -> CmdResult<Starter> {
    remote().unwrap_or(Ok(Starter::Local))
}

/// Who a paused factory is resumed for now. `from_agent` counts only on
/// this machine: a remote caller who claims it is still the one who
/// resumed, or their removal would not pause the factory.
pub(super) fn resumed_by(from_agent: bool) -> CmdResult<ResumedBy> {
    match remote() {
        Some(starter) => starter.map(ResumedBy::Starter),
        None if from_agent => Ok(ResumedBy::Agent),
        None => Ok(ResumedBy::Starter(Starter::Local)),
    }
}

/// Whose the agent or routine is that starts now (`claudette::remote_work`).
/// What the app does by itself counts as an agent's.
pub(crate) fn started_by() -> Result<StartedBy, String> {
    if let Ok(remote) = REMOTE_CALLER.try_with(StartedBy::caller) {
        return remote;
    }
    let agent = AGENT_CHAT.try_with(String::clone).ok();
    Ok(if agent.is_some() || !super::orchestrator::by_the_owner() {
        StartedBy::Agent {
            chat_session_id: agent,
        }
    } else {
        StartedBy::Owner
    })
}

/// Whether the current call is the owner's own at this machine.
pub(crate) fn is_the_local_owner() -> bool {
    REMOTE_CALLER.try_with(|_| ()).is_err() && started_by() == Ok(StartedBy::Owner)
}
