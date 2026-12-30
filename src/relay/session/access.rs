//! Who from another account may hold a session on this host, and how
//! access changes reach live sessions (`relay/PROTOCOL.md` §8.2 step 4,
//! §11.5; issue #1126).
//!
//! The acceptor asks a [`GuestAccess`] for the role and scope of every
//! device of another account; the host's own devices are Owners of the
//! whole machine and never ask. [`crate::relay::grants`] implements it
//! over the grants table. Without one, every other account is refused
//! (phase 1).
//!
//! "Ask me before anyone joins": with it on, a person who holds a grant is
//! still refused until the host user approves that connect
//! ([`JoinApprovals`]). A person without a grant is refused without a
//! prompt either way (D65: approving them would need a scope, which is a
//! grant).

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use tokio::sync::oneshot;
use uuid::Uuid;

use super::end_reason;
use super::registry::{LogicalSession, SessionRegistry};
use crate::remote_access::Role;
use crate::remote_access::scope::Scope;

/// How long a connect waits for the host user's approval. The relay
/// cancels an offer the host has not answered within 30 s (§8.4).
pub const JOIN_APPROVAL_TIMEOUT: Duration = Duration::from_secs(25);

/// One connect waiting for the host user's approval.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct JoinRequest {
    /// A fresh UUID, for [`JoinApprovals::answer`].
    pub id: String,
    pub account_id: String,
    /// Relay-supplied, unauthenticated: show it next to the fingerprint.
    pub display_name: String,
    pub account_fingerprint: String,
    /// From the verified device log.
    pub device_name: String,
    pub device_fingerprint: String,
    /// The role the person's grant gives.
    pub role: Role,
    pub requested_at_ms: u64,
}

/// Role and scope for devices of other accounts.
#[allow(clippy::double_must_use)]
#[async_trait::async_trait]
pub trait GuestAccess: Send + Sync + 'static {
    /// The role and scope `account` holds on this machine, if its grant
    /// was given to the identity whose fingerprint is
    /// `account_fingerprint`. `None`: refused.
    fn resolve(&self, account: Uuid, account_fingerprint: &str) -> Option<(Role, Scope)>;

    /// The relay origin the grants are for, as they are keyed by it. It is
    /// passed on to the sessions' callers, so what a person starts can be
    /// matched to their grant later. `None`: they cannot start a factory.
    fn relay_origin(&self) -> Option<String> {
        None
    }

    /// Whether each connect of another account needs the host user's
    /// approval.
    fn ask_before_join(&self) -> bool;

    /// Ask the host user to approve `request`. `false` when refused, when
    /// nobody answered in time, or when nobody can be asked (a headless
    /// host fails closed).
    async fn approve_join(&self, request: JoinRequest) -> bool;

    /// Whether workspace `workspace_id` is inside `scope` (terminals in
    /// workspaces a narrowed scope no longer covers are closed).
    fn workspace_in_scope(&self, scope: &Scope, workspace_id: &str) -> bool;
}

/// Apply `account`'s current access to its live sessions at once (D24,
/// §11.5): a removed grant ends them (`access_revoked`, no grace), a
/// changed one changes their role and scope from the next request on,
/// closes terminals outside the new scope and, once the person no longer
/// has the whole machine, stops the agents their sessions started. A
/// removed grant stops those agents too. Own-account sessions are never
/// touched.
pub fn apply_to_sessions(registry: &SessionRegistry, access: &dyn GuestAccess, account: Uuid) {
    for session in registry.sessions_of_account(&account) {
        apply_to_session(registry, access, &session);
    }
}

/// [`apply_to_sessions`] for one session.
pub fn apply_to_session(
    registry: &SessionRegistry,
    access: &dyn GuestAccess,
    session: &Arc<LogicalSession>,
) {
    if session.guest.own_account {
        return;
    }
    match access.resolve(session.guest.account_id, &session.guest.account_fingerprint) {
        None => {
            if registry.end(session, end_reason::ACCESS_REVOKED) {
                tracing::info!(
                    target: "claudette::relay",
                    session = %session.id,
                    "ended a relayed session: its person grant was removed"
                );
            }
        }
        Some((role, scope)) => {
            let released = session.set_access(role, Arc::new(scope), |scope, ws| {
                access.workspace_in_scope(scope, ws)
            });
            registry.release(session, released);
        }
    }
}

type Notify = Arc<dyn Fn(&[JoinRequest]) + Send + Sync>;

/// Connects waiting for the host user's approval. The host UI lists them
/// ([`Self::pending`]) and answers ([`Self::answer`]); `notify` is called
/// with the pending list whenever it changes.
pub struct JoinApprovals {
    pending: Mutex<HashMap<String, (JoinRequest, oneshot::Sender<bool>)>>,
    notify: Notify,
    timeout: Duration,
}

impl std::fmt::Debug for JoinApprovals {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("JoinApprovals")
            .field("pending", &self.pending().len())
            .finish_non_exhaustive()
    }
}

impl JoinApprovals {
    pub fn new(notify: impl Fn(&[JoinRequest]) + Send + Sync + 'static) -> Arc<Self> {
        Self::with_timeout(notify, JOIN_APPROVAL_TIMEOUT)
    }

    /// [`Self::new`] with another wait (tests).
    pub fn with_timeout(
        notify: impl Fn(&[JoinRequest]) + Send + Sync + 'static,
        timeout: Duration,
    ) -> Arc<Self> {
        Arc::new(Self {
            pending: Mutex::new(HashMap::new()),
            notify: Arc::new(notify),
            timeout,
        })
    }

    /// Requests waiting now, oldest first.
    pub fn pending(&self) -> Vec<JoinRequest> {
        let mut v: Vec<JoinRequest> = self
            .pending
            .lock()
            .map(|p| p.values().map(|(r, _)| r.clone()).collect())
            .unwrap_or_default();
        v.sort_by_key(|r| r.requested_at_ms);
        v
    }

    fn changed(&self) {
        (self.notify)(&self.pending());
    }

    /// Ask, and wait for the answer or the timeout. One request per
    /// account at a time: a second while one waits is refused, so a
    /// guest cannot stack prompts.
    pub async fn ask(&self, request: JoinRequest) -> bool {
        let id = request.id.clone();
        let rx = {
            let Ok(mut pending) = self.pending.lock() else {
                return false;
            };
            if pending
                .values()
                .any(|(r, _)| r.account_id == request.account_id)
            {
                return false;
            }
            let (tx, rx) = oneshot::channel();
            pending.insert(id.clone(), (request, tx));
            rx
        };
        // Removed however this ends: answered, timed out, or the waiting
        // connect dropped (its offer cancelled, the acceptor stopping).
        let _entry = PendingEntry {
            approvals: self,
            id,
        };
        self.changed();
        let answer = tokio::time::timeout(self.timeout, rx).await;
        matches!(answer, Ok(Ok(true)))
    }

    /// Forget request `id`, telling `notify` when it was still waiting.
    fn remove(&self, id: &str) {
        let removed = self
            .pending
            .lock()
            .map(|mut p| p.remove(id).is_some())
            .unwrap_or(false);
        if removed {
            self.changed();
        }
    }

    /// Answer request `id`. `false` when it is no longer waiting.
    pub fn answer(&self, id: &str, approve: bool) -> bool {
        let entry = self.pending.lock().ok().and_then(|mut p| p.remove(id));
        let Some((_, tx)) = entry else {
            return false;
        };
        let _ = tx.send(approve);
        self.changed();
        true
    }
}

/// A request [`JoinApprovals::ask`] is waiting on, removed when the wait
/// ends for any reason.
struct PendingEntry<'a> {
    approvals: &'a JoinApprovals,
    id: String,
}

impl Drop for PendingEntry<'_> {
    fn drop(&mut self) {
        self.approvals.remove(&self.id);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use super::{JoinApprovals, JoinRequest};
    use crate::remote_access::Role;

    fn request(id: &str) -> JoinRequest {
        JoinRequest {
            id: id.into(),
            account_id: "acct".into(),
            display_name: "Kim".into(),
            account_fingerprint: "fp".into(),
            device_name: "laptop".into(),
            device_fingerprint: "dfp".into(),
            role: Role::Viewer,
            requested_at_ms: 0,
        }
    }

    /// C3: a connect that stops waiting (its task aborted) leaves no
    /// request behind, and the UI is told.
    #[tokio::test]
    async fn an_abandoned_ask_is_removed() {
        let seen = Arc::new(Mutex::new(Vec::<usize>::new()));
        let notes = Arc::clone(&seen);
        let approvals = JoinApprovals::with_timeout(
            move |p: &[JoinRequest]| notes.lock().unwrap().push(p.len()),
            Duration::from_secs(60),
        );
        let task = tokio::spawn({
            let approvals = Arc::clone(&approvals);
            async move { approvals.ask(request("r1")).await }
        });
        tokio::time::timeout(Duration::from_secs(5), async {
            while approvals.pending().is_empty() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("asked");
        task.abort();
        let _ = task.await;
        assert!(approvals.pending().is_empty());
        assert_eq!(seen.lock().unwrap().last(), Some(&0));
        // The account may ask again.
        assert!(!approvals.answer("r1", true));
        let again = tokio::spawn({
            let approvals = Arc::clone(&approvals);
            async move { approvals.ask(request("r2")).await }
        });
        tokio::time::timeout(Duration::from_secs(5), async {
            while !approvals.answer("r2", true) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("asked again");
        assert!(again.await.unwrap());
    }
}
