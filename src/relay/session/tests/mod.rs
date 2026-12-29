//! Session-layer tests, all in process: pipes are channels with a relay
//! in the middle that can tamper, stall or cut ([`super::loopback`]).
//! The serving side (roles, terminals, events through an `RpcHost`) is
//! tested end to end in `src-server/tests/relay_sessions.rs`.

mod acceptor;
mod channel;
mod direct;
mod head;
mod invalid_log;
mod own_access;
mod path_stats;
mod registry;
mod root_change;
mod ws_pipe;

use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::mpsc;
use uuid::Uuid;

use super::loopback::{PipeControl, Tamper, relayed_pipe};
use super::noise::{SessionBinding, Side, handshake};
use super::{Inbound, SecureChannel, SessionTimings, exchange_hello};
use crate::device_identity::DeviceIdentity;
use crate::relay::device_log::{DeviceKind, DeviceRecord, LogEntry, RecordBody};
use crate::relay::tests::{device_a, device_b, device_mallory};

/// Short timings, with margins wide enough for a loaded machine.
pub(super) fn timings() -> SessionTimings {
    SessionTimings {
        handshake: Duration::from_secs(5),
        hello: Duration::from_secs(5),
        keepalive_after: Duration::from_secs(2),
        liveness: Duration::from_secs(10),
        grace: Duration::from_millis(300),
        connect: Duration::from_secs(5),
        request: Duration::from_secs(10),
        ..SessionTimings::default()
    }
}

/// Guest B and host A, as in the protocol vectors.
pub(super) fn binding(pipe_id: Uuid) -> SessionBinding {
    SessionBinding {
        pipe_id,
        request_id: Uuid::new_v4(),
        session_id: Uuid::new_v4(),
        guest_device_id: device_b().public_identity().ed25519_public,
        host_device_id: device_a().public_identity().ed25519_public,
    }
}

pub(super) struct End {
    pub channel: SecureChannel,
    pub inbound: mpsc::Receiver<Inbound>,
}

impl End {
    pub async fn next(&mut self) -> Inbound {
        tokio::time::timeout(Duration::from_secs(5), self.inbound.recv())
            .await
            .expect("inbound in time")
            .expect("session open")
    }

    pub async fn ended(&self) -> super::EndReason {
        let mut rx = self.channel.ended();
        let r = tokio::time::timeout(Duration::from_secs(10), rx.wait_for(|e| e.is_some()))
            .await
            .expect("session ended in time")
            .expect("watch open")
            .clone();
        r.expect("reason")
    }
}

/// A handshaken pair over a relayed pipe; with `hello`, both hellos are
/// exchanged too.
pub(super) async fn secure_pair(
    tamper: Tamper,
    timings: SessionTimings,
    hello: bool,
) -> (End, End, PipeControl) {
    let (mut g, mut h, control) = relayed_pipe(tamper);
    let binding = binding(control.pipe_id);
    let (a, b) = (device_a(), device_b());
    let a_x = a.public_identity().x25519_public;
    let b_x = b.public_identity().x25519_public;
    let (gt, ht) = tokio::join!(
        handshake(
            &mut g,
            &b,
            &a_x,
            &binding,
            Side::Initiator,
            timings.handshake
        ),
        handshake(
            &mut h,
            &a,
            &b_x,
            &binding,
            Side::Responder,
            timings.handshake
        ),
    );
    let (gc, gi) = SecureChannel::start(g, gt.expect("guest handshake"), timings);
    let (hc, hi) = SecureChannel::start(h, ht.expect("host handshake"), timings);
    let mut guest = End {
        channel: gc,
        inbound: gi,
    };
    let mut host = End {
        channel: hc,
        inbound: hi,
    };
    if hello {
        let hello = |who: &str| json!({"type": "hello", "v": 1, "client_name": who});
        let (gh, hh) = tokio::join!(
            exchange_hello(
                &guest.channel,
                &mut guest.inbound,
                hello("guest"),
                timings.hello
            ),
            exchange_hello(
                &host.channel,
                &mut host.inbound,
                hello("host"),
                timings.hello
            ),
        );
        assert_eq!(gh.unwrap()["client_name"], "host");
        assert_eq!(hh.unwrap()["client_name"], "guest");
    }
    (guest, host, control)
}

pub(super) fn message(v: Inbound) -> Value {
    match v {
        Inbound::Message(m) => m,
        other => panic!("expected a message, got {other:?}"),
    }
}

/// A log of `account` rooted at `root` that adds each of `others`, signed
/// by the root.
pub(super) fn account_log(
    account: Uuid,
    root: &DeviceIdentity,
    others: &[&DeviceIdentity],
) -> Vec<LogEntry> {
    let mut entries = vec![
        crate::relay::enrol::root_entry(root, account, DeviceKind::Desktop, "Host", 1).unwrap(),
    ];
    for (i, d) in others.iter().enumerate() {
        let p = d.public_identity();
        let rec = DeviceRecord {
            account_id: account,
            seq: i as u64 + 1,
            prev_hash: entries.last().unwrap().hash(),
            created_at: 2 + i as u64,
            signer: root.public_identity().ed25519_public,
            subject: p.ed25519_public,
            body: RecordBody::Add {
                x25519_pub: p.x25519_public,
                binding_sig: p.binding_signature,
                kind: DeviceKind::Mobile,
                name: format!("device {i}"),
            },
        };
        entries.push(rec.sign(root));
    }
    entries
}

/// The entry after `log` that adds a key nobody in `account` approved,
/// signed with that same key (what a relay can forge, §6.7).
pub(super) fn outsider_entry(account: Uuid, log: &[LogEntry]) -> LogEntry {
    let mallory = device_mallory();
    let p = mallory.public_identity();
    DeviceRecord {
        account_id: account,
        seq: log.len() as u64,
        prev_hash: log.last().unwrap().hash(),
        created_at: 10,
        signer: p.ed25519_public,
        subject: p.ed25519_public,
        body: RecordBody::Add {
            x25519_pub: p.x25519_public,
            binding_sig: p.binding_signature,
            kind: DeviceKind::Mobile,
            name: "made up".into(),
        },
    }
    .sign(&mallory)
}
