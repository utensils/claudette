//! Tests of the phase 3 envelope and pages: every §19 phase 3 vector byte
//! for byte ([`vectors`]), then the rejections ([`rejections`]).

mod rejections;
mod vectors;

use uuid::Uuid;

use super::body::DocumentBody;
use super::item::{Recipient, SealRequest, SealedItem, SenderDevice, seal_item_for_testing};
use crate::device_identity::DeviceIdentity;
use crate::relay::device_log::{DeviceKind, DeviceRecord, LogEntry, RecordBody, VerifiedLog};
use crate::relay::encoding::RelayOrigin;
use crate::relay::tests::identity;

pub(super) fn h(hex_str: &str) -> Vec<u8> {
    hex::decode(hex_str.split_whitespace().collect::<String>()).unwrap()
}

pub(super) fn h32(hex_str: &str) -> [u8; 32] {
    h(hex_str).try_into().unwrap()
}

fn seq(start: u8) -> [u8; 32] {
    std::array::from_fn(|i| start + i as u8)
}

/// Device A of §19.
pub(super) fn device_a() -> DeviceIdentity {
    identity(seq(0x00), seq(0x20))
}

/// Device B of §19.
pub(super) fn device_b() -> DeviceIdentity {
    identity(seq(0x40), seq(0x60))
}

/// Device C of §19's phase 3 vectors (not `relay::tests::device_c`).
pub(super) fn device_c() -> DeviceIdentity {
    identity(seq(0x80), seq(0xa0))
}

/// A device that is no recipient of the vector item.
pub(super) fn device_d() -> DeviceIdentity {
    identity([0xd1; 32], [0xd2; 32])
}

pub(super) fn recipient(d: &DeviceIdentity) -> Recipient {
    Recipient {
        device_id: d.public_identity().ed25519_public,
        x25519_pub: d.public_identity().x25519_public,
    }
}

pub(super) fn x25519(d: &DeviceIdentity) -> [u8; 32] {
    d.public_identity().x25519_public
}

pub(super) fn ed(d: &DeviceIdentity) -> [u8; 32] {
    d.public_identity().ed25519_public
}

/// A validated log whose only entry is A's self-signed root.
pub(super) fn log_of_a() -> VerifiedLog {
    let a = device_a();
    let p = a.public_identity();
    let record = DeviceRecord {
        account_id: account(),
        seq: 0,
        prev_hash: [0; 32],
        created_at: CREATED_AT - 1_000_000,
        signer: p.ed25519_public,
        subject: p.ed25519_public,
        body: RecordBody::Add {
            x25519_pub: p.x25519_public,
            binding_sig: p.binding_signature,
            kind: DeviceKind::Desktop,
            name: "Studio Mac".into(),
        },
    }
    .to_bytes();
    let entry = LogEntry {
        seq: 0,
        signature: a.sign(&record),
        record,
    };
    VerifiedLog::verify(account(), &[entry]).unwrap()
}

/// A as the recipient's step 2 finds it: active in its validated log.
pub(super) fn sender_a() -> SenderDevice {
    SenderDevice::from_log(&log_of_a(), &ed(&device_a())).unwrap()
}

pub(super) fn origin() -> RelayOrigin {
    RelayOrigin::parse("https://relay.example.com").unwrap()
}

pub(super) fn account() -> Uuid {
    Uuid::parse_str("0190f5a2-7c3e-7b1a-9d2e-3f4a5b6c7d8e").unwrap()
}

pub(super) fn item_id() -> Uuid {
    Uuid::parse_str("0190f5a8-0000-7000-8000-000000000001").unwrap()
}

pub(super) const CREATED_AT: u64 = 1_765_300_200_000;
pub(super) const EXPIRES_AT: u64 = 1_765_905_000_000;
pub(super) const CONTENT_KEY: [u8; 32] = [0x11; 32];
pub(super) const HTML: &str = "<!DOCTYPE html><html><head><title>Weekly report</title></head><body><p>Hello</p></body></html>";

pub(super) fn vector_body() -> DocumentBody {
    DocumentBody {
        share_id: Uuid::parse_str("0190f5a8-0000-7000-8000-000000000002").unwrap(),
        doc_version: 3,
        title: "Weekly report".into(),
        description: "Numbers for the week.".into(),
        tags: vec!["report".into(), "weekly".into()],
        html: HTML.into(),
    }
}

/// The §19 item from A to B and C, with the vector's fixed secrets. The
/// recipients are passed C first, so sealing must sort them.
pub(super) fn vector_item() -> SealedItem {
    let o = origin();
    let body = vector_body();
    let recipients = [recipient(&device_c()), recipient(&device_b())];
    let req = SealRequest {
        relay_origin: &o,
        sender_account_id: account(),
        created_at: CREATED_AT,
        expires_at: EXPIRES_AT,
        recipients: &recipients,
        body: &body,
    };
    seal_item_for_testing(
        &device_a(),
        &req,
        item_id(),
        &CONTENT_KEY,
        &[[0x22; 32], [0x33; 32]],
    )
    .unwrap()
}
