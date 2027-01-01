//! Relay client tests. Every test runs in-process: HTTP goes through
//! [`fake::FakeRelay`] (an [`super::http::HttpBackend`]) and the control
//! socket through [`fake::FakePhoenix`], a local WebSocket server speaking
//! Phoenix v2 frames. Nothing touches the network or the OS keychain.
//!
//! TODO(#1123): the end-to-end harness runs [`RelayClient`] against the
//! real Phoenix relay in `relay/`. The hook is
//! `client::e2e_against_real_relay`, an `#[ignore]`d test that reads
//! `CLAUDETTE_RELAY_E2E_URL` and `CLAUDETTE_RELAY_E2E_INVITE`.
//!
//! [`RelayClient`]: super::RelayClient

mod channels;
mod client;
mod control;
mod control_people;
mod device_log;
mod enrol;
mod fake;
mod fake_mailbox;
mod fake_pages;
mod fake_teams;
mod identity_change;
mod key_known;
mod leave_keychain;
mod leave_other_relay;
mod own_log;
mod pages;
mod per_origin;
mod pins;
mod push;
mod refused_host;
mod share;
mod share_identity;
mod share_reach;
mod share_send;
mod sign_out;
mod signaling;
mod socket_join;
mod teams;
mod teams_invites;
mod teams_leave;
mod teams_refresh;
mod teams_unconfirmed;
mod teams_withheld;
mod tokens;
mod vectors;

use uuid::Uuid;

use crate::device_identity::{DeviceIdentity, MemoryStore};

/// A deterministic identity from an Ed25519 seed and X25519 secret.
pub(crate) fn identity(seed: [u8; 32], x25519: [u8; 32]) -> DeviceIdentity {
    let store = MemoryStore::new();
    let mut item = vec![1u8];
    item.extend_from_slice(&seed);
    item.extend_from_slice(&x25519);
    crate::device_identity::SecretStore::set(&store, "id", &item).unwrap();
    DeviceIdentity::load(&store, "id").unwrap().unwrap()
}

fn seq_bytes(start: u8) -> [u8; 32] {
    std::array::from_fn(|i| start + i as u8)
}

/// Device A of the protocol vectors (§19).
pub(crate) fn device_a() -> DeviceIdentity {
    identity(seq_bytes(0x00), seq_bytes(0x20))
}

/// Device B of the protocol vectors (§19).
pub(crate) fn device_b() -> DeviceIdentity {
    identity(seq_bytes(0x40), seq_bytes(0x60))
}

/// A third device, C, for multi-device logs.
pub(crate) fn device_c() -> DeviceIdentity {
    identity([0xc1; 32], [0xc2; 32])
}

/// A device the malicious relay controls.
pub(crate) fn device_mallory() -> DeviceIdentity {
    identity([0x99; 32], [0x98; 32])
}

pub(crate) fn account() -> Uuid {
    Uuid::parse_str("0190f5a2-7c3e-7b1a-9d2e-3f4a5b6c7d8e").unwrap()
}

pub(crate) fn origin() -> super::encoding::RelayOrigin {
    super::encoding::RelayOrigin::parse("https://relay.example.com").unwrap()
}

/// `created_at` of vector entry 0.
pub(crate) const T0: u64 = 1_765_300_000_000;
