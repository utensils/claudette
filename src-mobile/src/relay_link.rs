//! The state of a relayed session, reported to the webview like that of a
//! supervised direct connection ([`crate::link`]).
//!
//! The session has an entry in [`ConnectionManager`]'s links, so
//! `connection-state`, `connection_states`, the offline refusal of
//! `send_rpc` and the foreground check all cover it. It differs in one way:
//! nothing reconnects it. When it is over it becomes [`LinkState::Ended`]
//! with the reason, and stays so until the user opens the machine again or
//! leaves it.
//!
//! The reason comes from the host or the relay (`relay/PROTOCOL.md` §11.5,
//! D58). It is shown and nothing else: this module has no access to the
//! enrolment, its keys or its pins.

use std::sync::Arc;
use std::time::Duration;

use claudette::relay::session::{RelayTransport, end_reason};
use claudette::transport::Transport;
use serde::Serialize;
use tokio::sync::Notify;

use crate::link::{
    ConnectionStatus, LinkEnv, LinkSpec, LinkState, close_within, spawn_forwarder, until_lost,
};
use crate::state::{Connection, ConnectionManager, OpenTicket};

/// Why a relayed session is over. Codes only: a reason this build does not
/// know is not passed on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionEnd {
    /// This phone was removed from the account.
    DeviceRevoked,
    AccessRevoked,
    /// The relay served an older device list than the host had seen.
    DeviceLogRollback,
    /// The device list could not be fetched to check it.
    DeviceLogUnavailable,
    EndedByHost,
    /// Nobody said why: the network went away, the host died, or iOS
    /// suspended the app. This phone's own finding, never the other side's.
    ConnectionLost,
}

impl SessionEnd {
    /// A reason received from the other side; `None` if unknown.
    pub fn parse(reason: &str) -> Option<Self> {
        match reason {
            end_reason::DEVICE_REVOKED => Some(Self::DeviceRevoked),
            end_reason::ACCESS_REVOKED => Some(Self::AccessRevoked),
            end_reason::DEVICE_LOG_ROLLBACK => Some(Self::DeviceLogRollback),
            end_reason::DEVICE_LOG_UNAVAILABLE => Some(Self::DeviceLogUnavailable),
            end_reason::ENDED_BY_HOST => Some(Self::EndedByHost),
            _ => None,
        }
    }
}

/// What the user is told when a session ended while it was being opened.
/// Fixed text: an unknown `reason` is not repeated.
pub fn ended_message(reason: &str) -> &'static str {
    match SessionEnd::parse(reason) {
        Some(SessionEnd::DeviceRevoked) => "This phone was removed from your account.",
        Some(SessionEnd::AccessRevoked) => "This phone's access to that machine was revoked.",
        Some(SessionEnd::DeviceLogRollback) => {
            "The relay served an older device list than that machine has already seen, so \
             nothing was trusted. The relay may be misbehaving."
        }
        Some(SessionEnd::DeviceLogUnavailable) => {
            "Your device list couldn't be fetched to check this phone. Try again."
        }
        Some(SessionEnd::EndedByHost) => "That machine ended the session.",
        Some(SessionEnd::ConnectionLost) | None => "The session ended.",
    }
}

/// Reads why the session ended, as the other side put it. Asked once the
/// transport has closed.
pub type EndedReason = Box<dyn Fn() -> Option<String> + Send + Sync>;

/// An open relayed session to register.
pub struct RelayedSession {
    pub transport: Arc<dyn Transport>,
    pub ended_reason: EndedReason,
}

impl From<RelayTransport> for RelayedSession {
    fn from(transport: RelayTransport) -> Self {
        let transport = Arc::new(transport);
        let ended = Arc::clone(&transport);
        Self {
            transport,
            ended_reason: Box::new(move || ended.ended_reason()),
        }
    }
}

/// How long after a failed foreground check the transport may still take to
/// close and learn why. A pipe the relay closed as revoked refuses requests
/// at once, but waits 2 s (`SessionTimings::revoked_settle`) for the reason
/// before it reports itself closed.
const REASON_WAIT: Duration = Duration::from_millis(2_500);

/// Register `session` under `spec.id` as connected and report its state
/// until it is removed or replaced. A previous session with that id is
/// closed and can report nothing more. `None`: the user left while it was
/// opening (`ticket` is void), and it was closed.
pub async fn watch(
    manager: &ConnectionManager,
    ticket: OpenTicket,
    spec: LinkSpec,
    session: RelayedSession,
    env: LinkEnv,
) -> Option<ConnectionStatus> {
    let RelayedSession {
        transport,
        ended_reason,
    } = session;
    let conn = Connection {
        id: spec.id.clone(),
        route: spec.route,
        server_name: spec.server_name,
        transport: Arc::clone(&transport),
        event_forwarder: Some(spawn_forwarder(
            spec.id.clone(),
            Arc::clone(&transport),
            Arc::clone(&env.sink),
            Arc::clone(&env.clock),
            manager.clone(),
        )),
    };
    let owner = manager.clone();
    manager
        .adopt(ticket, conn, move |generation, kick, replaced| {
            report(Report {
                manager: owner,
                id: spec.id,
                generation,
                kick,
                replaced,
                transport,
                ended_reason,
                env,
            })
        })
        .await
}

struct Report {
    manager: ConnectionManager,
    id: String,
    generation: u64,
    kick: Arc<Notify>,
    /// A session that was still registered as live was replaced.
    replaced: bool,
    transport: Arc<dyn Transport>,
    ended_reason: EndedReason,
    env: LinkEnv,
}

async fn report(r: Report) {
    let set = |state| {
        if let Some(status) = r.manager.set_link_state(&r.id, r.generation, state) {
            r.env.sink.state(&status);
        }
    };
    set(LinkState::Connected);
    if r.replaced {
        // The webview saw no state between the two sessions: have it refetch.
        r.env.sink.resumed(&r.id);
    }
    until_lost(&r.transport, &r.kick, r.env.probe_timeout).await;
    let why = || match (r.ended_reason)() {
        Some(told) => SessionEnd::parse(&told),
        None => Some(SessionEnd::ConnectionLost),
    };
    let mut reason = why();
    // Said at once, even if the reason is still to come: it is not connected.
    set(LinkState::Ended { reason });
    r.manager.detach(&r.id, r.generation).await;
    // The transport learns the reason before it reports itself closed, and
    // closing it here would keep it from learning one.
    let mut closed = r.transport.closed();
    let _ = tokio::time::timeout(REASON_WAIT, closed.wait_for(|c| *c)).await;
    let told = why();
    if told != reason {
        reason = told;
        set(LinkState::Ended { reason });
    }
    tracing::info!(target: "claudette::mobile", connection_id = %r.id, ?reason, "relayed session ended");
    close_within(r.transport.as_ref()).await;
}

#[cfg(test)]
#[path = "relay_link/tests.rs"]
mod tests;
