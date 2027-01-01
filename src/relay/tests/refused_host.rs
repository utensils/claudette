//! A host whose relay keeps refusing its socket (#1169) still ends the live
//! session of a revoked guest once the relay takes it back (§7.2, §11.5).

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::mpsc;

use super::client::{client_config, start_device_channels, store_with_a, wait_until};
use super::fake::FakePhoenix;
use super::{T0, device_a, device_b};
use crate::relay::channels::{ChannelsConfig, ConnectionState};
use crate::relay::device_log::{
    DeviceKind, DeviceRecord, LogEntry, RecordBody, RevokeReason, VerifiedLog,
};
use crate::relay::enrol::revoke_entry;
use crate::relay::refusals::MAX_SAME_REFUSALS;
use crate::relay::session::registry::{Attachment, GuestIdentity, LogicalSession};
use crate::relay::session::{
    AcceptorConfig, Inbound, SecureChannel, SessionServer, SessionTimings, end_reason, run_acceptor,
};
use crate::remote_access::Role;
use crate::remote_access::scope::Scope;

struct NoServer;

#[async_trait::async_trait]
impl SessionServer for NoServer {
    async fn serve(
        &self,
        _session: Arc<LogicalSession>,
        _attachment: Attachment,
        _channel: SecureChannel,
        _inbound: mpsc::Receiver<Inbound>,
    ) {
    }
    async fn close_ptys(&self, _session: Arc<LogicalSession>, _ptys: Vec<u64>) {}
}

/// `log` with device B added by device A.
fn with_b(log: &VerifiedLog) -> LogEntry {
    let b = device_b();
    let pb = b.public_identity();
    DeviceRecord {
        account_id: log.account_id(),
        seq: log.head().0 + 1,
        prev_hash: log.head().1,
        created_at: T0,
        signer: device_a().public_identity().ed25519_public,
        subject: pb.ed25519_public,
        body: RecordBody::Add {
            x25519_pub: pb.x25519_public,
            binding_sig: pb.binding_signature,
            kind: DeviceKind::Desktop,
            name: "Laptop".into(),
        },
    }
    .sign(&device_a())
}

#[tokio::test]
async fn a_refused_host_ends_a_revoked_guests_session_once_it_is_back() {
    let phoenix = FakePhoenix::start().await;
    phoenix.relay.lock().invites.insert("ABCD2345".into());
    let a = start_device_channels(
        &phoenix,
        "a1a1a1a100001170",
        store_with_a(&phoenix, "a1a1a1a100001170"),
        ChannelsConfig {
            refused_retry: Duration::from_millis(500),
            ..client_config()
        },
    )
    .await;
    a.client
        .sign_in_with_invite("ABCD2345", "Sean")
        .await
        .unwrap();
    a.client
        .enrol_as_root(DeviceKind::Desktop, "Studio Mac")
        .await
        .unwrap();
    let account = a.client.own_account().unwrap();
    let append = |make: &dyn Fn(&VerifiedLog) -> LogEntry| {
        let mut st = phoenix.relay.lock();
        let entries = &mut st.accounts.get_mut(&account).unwrap().1;
        let next = make(&VerifiedLog::verify(account, entries).unwrap());
        entries.push(next);
    };
    append(&with_b);
    a.client.connect().await.unwrap();
    a.client.wait_ready(Duration::from_secs(10)).await.unwrap();

    let client = Arc::new(a.client);
    let acceptor = run_acceptor(
        Arc::clone(&client) as _,
        Arc::new(NoServer),
        AcceptorConfig {
            server_name: "Host".into(),
            app_version: "test".into(),
            timings: SessionTimings {
                // Each re-check verifies a log, which is slow in a debug
                // build: much closer together, they starve this runtime.
                recheck: Duration::from_millis(500),
                ..SessionTimings::default()
            },
            direct: None,
            access: None,
        },
    );
    let b = device_b();
    let guest = b.public_identity();
    let session = acceptor.registry().create(
        GuestIdentity {
            device_id: guest.ed25519_public,
            account_id: account,
            own_account: true,
            device_name: "Laptop".into(),
            device_fingerprint: String::new(),
            account_fingerprint: String::new(),
            display_name: None,
        },
        Role::Owner,
        Scope::Machine,
    );
    // Attached, as over a direct path: losing the relay does not end it.
    let _attached = acceptor.registry().attach(&session).unwrap();

    phoenix.relay.lock().refuse_sockets = Some(("signature_invalid", u32::MAX));
    phoenix.drop_all();
    let state = client.connection_state().await.unwrap();
    wait_until(|| matches!(*state.borrow(), ConnectionState::Refused { .. })).await;
    append(&|log| {
        revoke_entry(
            &device_a(),
            log.state(),
            guest.ed25519_public,
            RevokeReason::Lost,
            T0 + 1,
        )
        .unwrap()
    });
    // Several re-checks run, and none can reach the relay.
    tokio::time::sleep(Duration::from_millis(1200)).await;
    assert!(!session.is_ended(), "a failed re-check ends nothing");

    phoenix.relay.lock().refuse_sockets = None;
    wait_until(|| session.is_ended()).await;
    assert_eq!(session.end_reason(), Some(end_reason::DEVICE_REVOKED));
    acceptor.stop().await;
    client.close().await;
}

/// New tokens for the device's proof (§5.4) are bounded like the socket: ten
/// refusals, then only the slow retry, which says why and recovers by itself.
/// It counts from the first, whether the relay stopped taking the old token
/// at the nonce or at the socket.
#[tokio::test]
async fn refused_tokens_are_retried_slowly_too() {
    for (code, at_the_socket) in [("signature_invalid", false), ("nonce_invalid", true)] {
        let phoenix = FakePhoenix::start().await;
        phoenix.relay.lock().invites.insert("ABCD2345".into());
        let store = store_with_a(&phoenix, "a1a1a1a100001465");
        let config = ChannelsConfig {
            refused_retry: Duration::from_secs(2),
            ..client_config()
        };
        let a = start_device_channels(&phoenix, "a1a1a1a100001465", store, config).await;
        a.client
            .sign_in_with_invite("ABCD2345", "Sean")
            .await
            .unwrap();
        a.client
            .enrol_as_root(DeviceKind::Desktop, "Studio Mac")
            .await
            .unwrap();
        a.client.connect().await.unwrap();
        a.client.wait_ready(Duration::from_secs(10)).await.unwrap();
        let before = {
            let mut st = phoenix.relay.lock();
            st.refuse_device_tokens = Some(code);
            st.refresh_error = Some((401, "token_revoked".into()));
            match at_the_socket {
                true => st.refuse_sockets = Some(("token_expired", 1)),
                false => st.expire_access_tokens(),
            }
            st.token_device_calls
        };
        phoenix.drop_all();
        let calls = || phoenix.relay.lock().token_device_calls - before;
        let state = a.client.connection_state().await.unwrap();
        let refused = |s: &ConnectionState| matches!(s, ConnectionState::Refused { code: c, .. } if c == code);
        wait_until(|| refused(&state.borrow())).await;
        assert_eq!(calls(), MAX_SAME_REFUSALS as usize, "{code}");
        // Many times the longest backoff of `client_config`.
        tokio::time::sleep(Duration::from_millis(1000)).await;
        assert_eq!(calls(), MAX_SAME_REFUSALS as usize, "{code}");
        assert!(refused(&state.borrow()));

        phoenix.relay.lock().refuse_device_tokens = None;
        a.client.wait_ready(Duration::from_secs(10)).await.unwrap();
        a.client.shutdown().await;
    }
}
