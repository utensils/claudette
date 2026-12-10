//! Every test vector of `relay/PROTOCOL.md` §19, byte for byte.

use uuid::Uuid;

use super::{account, device_a, device_b, origin};
use crate::relay::device_log::{
    DeviceKind, DeviceRecord, LogEntry, RecordBody, VerifiedLog, WireEntry,
};
use crate::relay::encoding::{b64, b64_decode};
use crate::relay::enrol::code_ticket_hash;
use crate::relay::layouts::{
    ConnectDecision, ConnectRequest, ConnectResponse, EnrolRequest, InviteAudience,
    TeamInviteRecord, TokenOpKind, direct_upgrade, noise_prologue, socket_auth, token_op,
    verify_device_signature,
};

fn h(hex_str: &str) -> Vec<u8> {
    hex::decode(hex_str.split_whitespace().collect::<String>()).unwrap()
}

fn sig_b64(id: &crate::device_identity::DeviceIdentity, msg: &[u8]) -> String {
    b64(&id.sign(msg))
}

fn uuid(s: &str) -> Uuid {
    Uuid::parse_str(s).unwrap()
}

#[test]
fn vector_keys_device_ids_bindings_and_fingerprints() {
    let a = device_a();
    let b = device_b();
    let pa = a.public_identity();
    let pb = b.public_identity();
    assert_eq!(
        hex::encode(pa.ed25519_public),
        "03a107bff3ce10be1d70dd18e74bc09967e4d6309ba50d5f1ddc8664125531b8"
    );
    assert_eq!(
        hex::encode(pb.ed25519_public),
        "2543b92ff1095511476adc8369db6ddc933665a11978dda1404ee1066ca9559d"
    );
    assert_eq!(
        pa.device_id(),
        "A6EHv_POEL4dcN0Y50vAmWfk1jCbpQ1fHdyGZBJVMbg"
    );
    assert_eq!(
        pb.device_id(),
        "JUO5L_EJVRFHatyDadtt3JM2ZaEZeN2hQE7hBmypVZ0"
    );
    assert_eq!(
        hex::encode(pa.x25519_public),
        "358072d6365880d1aeea329adf9121383851ed21a28e3b75e965d0d2cd166254"
    );
    assert_eq!(
        hex::encode(pb.x25519_public),
        "675dd574ed7789310b3d2e7681f3790b466c773b1521fecf36577958371ea52f"
    );
    assert_eq!(
        b64(&pa.binding_signature),
        "THSQEDdmJERKvySlZOuUdqY_t7Mas2r2EnAiVX3L6GPdEdYammH2126AB5WhA3fTjCHRRJL_Wa9Qe63vKZcOAw"
    );
    assert_eq!(
        b64(&pb.binding_signature),
        "IUuo1fzmaL-VxOIlFaMOQLOR_DHopGbyGdShsOb2NVJOKPfpO_OtPxwmbss5Z9ZkCXbHexhn6IZdrdy9nwupAQ"
    );
    assert_eq!(pa.fingerprint, "80550 84038 13966 57820 24000 48639");
    assert_eq!(pb.fingerprint, "19509 52531 81339 81854 79436 48391");
    assert_eq!(
        crate::device_identity::binding_message(&pa.ed25519_public, &pa.x25519_public).to_vec(),
        h(
            "636c617564657474652d72656c6179007832353531392d62696e64696e6700763100
           03a107bff3ce10be1d70dd18e74bc09967e4d6309ba50d5f1ddc8664125531b8
           358072d6365880d1aeea329adf9121383851ed21a28e3b75e965d0d2cd166254"
        )
    );
}

/// Entry 0 (A's root) and entry 1 (A adds B) of the vector log.
pub(crate) fn vector_log() -> Vec<LogEntry> {
    let a = device_a();
    let b = device_b();
    let pa = a.public_identity();
    let pb = b.public_identity();
    let e0 = DeviceRecord {
        account_id: account(),
        seq: 0,
        prev_hash: [0; 32],
        created_at: 1_765_300_000_000,
        signer: pa.ed25519_public,
        subject: pa.ed25519_public,
        body: RecordBody::Add {
            x25519_pub: pa.x25519_public,
            binding_sig: pa.binding_signature,
            kind: DeviceKind::Desktop,
            name: "Studio Mac".into(),
        },
    }
    .sign(&a);
    let e1 = DeviceRecord {
        account_id: account(),
        seq: 1,
        prev_hash: e0.hash(),
        created_at: 1_765_300_060_000,
        signer: pa.ed25519_public,
        subject: pb.ed25519_public,
        body: RecordBody::Add {
            x25519_pub: pb.x25519_public,
            binding_sig: pb.binding_signature,
            kind: DeviceKind::Mobile,
            name: "Pixel".into(),
        },
    }
    .sign(&a);
    vec![e0, e1]
}

#[test]
fn vector_device_log_entries() {
    let log = vector_log();
    assert_eq!(log[0].record.len(), 271);
    assert_eq!(
        log[0].record,
        h("636c617564657474652d72656c6179006465766963652d7265636f72640076310001
           0190f5a27c3e7b1a9d2e3f4a5b6c7d8e
           0000000000000000
           0000000000000000000000000000000000000000000000000000000000000000
           0000019b04145500
           03a107bff3ce10be1d70dd18e74bc09967e4d6309ba50d5f1ddc8664125531b8
           03a107bff3ce10be1d70dd18e74bc09967e4d6309ba50d5f1ddc8664125531b8
           358072d6365880d1aeea329adf9121383851ed21a28e3b75e965d0d2cd166254
           4c749010376624444abf24a564eb9476a63fb7b31ab36af6127022557dcbe863dd11d61a9a61f6d76e800795a10377d38c21d14492ff59af507badef29970e03
           01
           000a53747564696f204d6163")
    );
    assert_eq!(
        b64(&log[0].signature),
        "T5iDBpFsjAJ5nM0Oc3FFhRyVl0L2YOAgJnE-CN7q4WVt2GVDAgicZ8YGr82wpzvLlDbUCW-KvwW--pw7Y5I-Bw"
    );
    assert_eq!(
        b64(&log[0].hash()),
        "iGCRtWvTCMqXT75w-7KPjvt76ZNqSNFPw8YaOfKrcME"
    );
    assert_eq!(log[1].record.len(), 266);
    assert_eq!(
        b64(&log[1].record),
        "Y2xhdWRldHRlLXJlbGF5AGRldmljZS1yZWNvcmQAdjEAAQGQ9aJ8PnsanS4_SltsfY4AAAAAAAAAAYhgkbVr0wjKl0--cPuyj477e-mTakjRT8PGGjnyq3DBAAABmwQVP2ADoQe_884Qvh1w3RjnS8CZZ-TWMJulDV8d3IZkElUxuCVDuS_xCVURR2rcg2nbbdyTNmWhGXjdoUBO4QZsqVWdZ13VdO13iTELPS52gfN5C0ZsdzsVIf7PNld5WDcepS8hS6jV_OZov5XE4iUVow5As5H8MeikZvIZ1KGw5vY1Uk4o9-k7860_HCZuyzln1mQJdsd7GGfohl2t3L2fC6kBAgAFUGl4ZWw"
    );
    assert_eq!(
        b64(&log[1].signature),
        "l4aLgaMXkg1mcqMW06tQv2N09CiakMleb6L-8i7CrZZhNcrqmXdmuhbmF1ar9ubIvPiVrpFQGCshafH62vP6BQ"
    );
    assert_eq!(
        b64(&log[1].hash()),
        "px5MxQeJYVaSG_fmMs3gSI914JyTNfdHGzR4Jq3O3No"
    );
    // The vector log, decoded from the wire, verifies.
    let wire: Vec<WireEntry> = log.iter().map(LogEntry::to_wire).collect();
    let verified = VerifiedLog::verify_wire(account(), &wire).unwrap();
    assert_eq!(
        verified.account_fingerprint(),
        "80550 84038 13966 57820 24000 48639"
    );
    assert_eq!(verified.state().active().count(), 2);
}

#[test]
fn vector_socket_auth() {
    let b = device_b();
    let msg = socket_auth(
        &origin(),
        &[0xaa; 32],
        &account(),
        &b.public_identity().ed25519_public,
    );
    assert_eq!(msg.len(), 138);
    assert_eq!(
        msg,
        h(
            "636c617564657474652d72656c617900736f636b65742d617574680076310000
           1968747470733a2f2f72656c61792e6578616d706c652e636f6d
           aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
           0190f5a27c3e7b1a9d2e3f4a5b6c7d8e
           2543b92ff1095511476adc8369db6ddc933665a11978dda1404ee1066ca9559d"
        )
    );
    assert_eq!(
        sig_b64(&b, &msg),
        "LQacl20T-8BCyNADvJR_eAinUEocbGYyqfYNo_YKKU9aFJz_txSXMGbK_fe-Fe4BgCHBuHE2J5e2inOL4tu_Ag"
    );
}

#[test]
fn vector_connect_request_and_response() {
    let a = device_a();
    let b = device_b();
    let req = ConnectRequest {
        relay_origin: origin().as_str().into(),
        request_id: uuid("0190f5a3-0000-7000-8000-000000000001"),
        issued_at: 1_765_300_120_000,
        guest_account_id: account(),
        guest_device_id: b.public_identity().ed25519_public,
        host_device_id: a.public_identity().ed25519_public,
        resume_session_id: None,
    };
    let bytes = req.to_bytes();
    assert_eq!(bytes.len(), 182);
    assert_eq!(
        b64(&bytes),
        "Y2xhdWRldHRlLXJlbGF5AGNvbm5lY3QtcmVxdWVzdAB2MQAAGWh0dHBzOi8vcmVsYXkuZXhhbXBsZS5jb20BkPWjAABwAIAAAAAAAAABAAABmwQWKcABkPWifD57Gp0uP0pbbH2OJUO5L_EJVRFHatyDadtt3JM2ZaEZeN2hQE7hBmypVZ0DoQe_884Qvh1w3RjnS8CZZ-TWMJulDV8d3IZkElUxuAAAAAAAAAAAAAAAAAAAAAA"
    );
    assert_eq!(
        sig_b64(&b, &bytes),
        "5D5ixMS2JO_YnohsABCyeOpiQXD7-CBxU2IVLfCre522a3wp4H2ZhxoJvLMPC8dj0EY27ggdH1oNjpmtVWIUCA"
    );
    assert_eq!(ConnectRequest::parse(&bytes).unwrap(), req);

    let resp = ConnectResponse {
        relay_origin: origin().as_str().into(),
        request_id: req.request_id,
        issued_at: 1_765_300_125_000,
        host_device_id: a.public_identity().ed25519_public,
        guest_device_id: b.public_identity().ed25519_public,
        decision: ConnectDecision::Accept {
            session_id: uuid("0190f5a3-0000-7000-8000-000000000002"),
        },
    };
    let bytes = resp.to_bytes();
    assert_eq!(bytes.len(), 169);
    assert_eq!(
        b64(&bytes),
        "Y2xhdWRldHRlLXJlbGF5AGNvbm5lY3QtcmVzcG9uc2UAdjEAABlodHRwczovL3JlbGF5LmV4YW1wbGUuY29tAZD1owAAcACAAAAAAAAAAQAAAZsEFj1IA6EHv_POEL4dcN0Y50vAmWfk1jCbpQ1fHdyGZBJVMbglQ7kv8QlVEUdq3INp223ckzZloRl43aFATuEGbKlVnQEAAZD1owAAcACAAAAAAAAAAg"
    );
    assert_eq!(
        sig_b64(&a, &bytes),
        "glRdCDRUeqXU6B9ASD1qfU-0LLHBGZJQIiAxlPxEylAk1H3jIX6qOpqqu9_QoGWQ3oAmN_zk4XAluEoxaYGDAQ"
    );
    assert_eq!(ConnectResponse::parse(&bytes).unwrap(), resp);
}

#[test]
fn vector_noise_prologue() {
    let msg = noise_prologue(
        &uuid("0190f5a3-0000-7000-8000-000000000003"),
        &uuid("0190f5a3-0000-7000-8000-000000000001"),
        &uuid("0190f5a3-0000-7000-8000-000000000002"),
        &device_b().public_identity().ed25519_public,
        &device_a().public_identity().ed25519_public,
    );
    assert_eq!(msg.len(), 146);
    assert_eq!(
        msg,
        h(
            "636c617564657474652d72656c6179006e6f6973652d70726f6c6f67756500763100
           0190f5a3000070008000000000000003
           0190f5a3000070008000000000000001
           0190f5a3000070008000000000000002
           2543b92ff1095511476adc8369db6ddc933665a11978dda1404ee1066ca9559d
           03a107bff3ce10be1d70dd18e74bc09967e4d6309ba50d5f1ddc8664125531b8"
        )
    );
}

#[test]
fn vector_token_ops() {
    let a = device_a();
    let b = device_b();
    let msg = token_op(
        TokenOpKind::IssueTokens,
        &origin(),
        &[0xbb; 32],
        &account(),
        &b.public_identity().ed25519_public,
    );
    assert_eq!(msg.len(), 136);
    assert_eq!(
        msg,
        h("636c617564657474652d72656c617900746f6b656e2d6f7000763100
           01
           001968747470733a2f2f72656c61792e6578616d706c652e636f6d
           bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb
           0190f5a27c3e7b1a9d2e3f4a5b6c7d8e
           2543b92ff1095511476adc8369db6ddc933665a11978dda1404ee1066ca9559d")
    );
    assert_eq!(
        sig_b64(&b, &msg),
        "hDOpABcNISqrXOxPR1_LXEg1-s3okE3dQwkqtBuAkBBk4czmkaFyzHZ6ju0Tz6rbZpTKYlkncJzhBlVt92cYCw"
    );
    // "The same layout with op = 2 and A's device_id, signed by A" (nonce
    // still 32 bytes of 0xbb: an inferred input, see the PR notes).
    let msg2 = token_op(
        TokenOpKind::RevokeAllDevices,
        &origin(),
        &[0xbb; 32],
        &account(),
        &a.public_identity().ed25519_public,
    );
    assert_eq!(
        sig_b64(&a, &msg2),
        "RAYWBq0T6cVMin0G9HgBBfYZ7H6nbvzzad6uXGf28bOoCr5NeSKi1JKuX7zbn-SKQn8xvqcPmkP6YBbaPhJPDg"
    );
}

#[test]
fn vector_enrol_request() {
    let b = device_b();
    let pb = b.public_identity();
    let ticket_hash = code_ticket_hash("K7QM2XPA9DRT");
    assert_eq!(
        hex::encode(ticket_hash),
        "8cecfea36189e33632a31f7d2360ead4c568d6ffd8edc33a31d177910dd9512d"
    );
    // The typed, grouped form hashes the same.
    assert_eq!(code_ticket_hash("k7qm-2xpa-9drt"), ticket_hash);
    let req = EnrolRequest {
        relay_origin: origin().as_str().into(),
        issued_at: 1_765_300_030_000,
        account_id: Uuid::nil(),
        ticket_hash,
        device_id: pb.ed25519_public,
        x25519_pub: pb.x25519_public,
    };
    let bytes = req.to_bytes();
    assert_eq!(bytes.len(), 180);
    assert_eq!(
        b64(&bytes),
        "Y2xhdWRldHRlLXJlbGF5AGVucm9sLXJlcXVlc3QAdjEAABlodHRwczovL3JlbGF5LmV4YW1wbGUuY29tAAABmwQUyjAAAAAAAAAAAAAAAAAAAAAAjOz-o2GJ4zYyox99I2Dq1MVo1v_Y7cM6MdF3kQ3ZUS0lQ7kv8QlVEUdq3INp223ckzZloRl43aFATuEGbKlVnWdd1XTtd4kxCz0udoHzeQtGbHc7FSH-zzZXeVg3HqUv"
    );
    assert_eq!(
        sig_b64(&b, &bytes),
        "fVa0UnZhYxvrsIiJ4QDlpUv6vv8up-h8ZhzbOkIvmRq8JP9Pj7VxpcIzL5vzNZCncVx0hA0U3BkZWMsUzV3MAA"
    );
    assert_eq!(EnrolRequest::parse(&bytes).unwrap(), req);
}

#[test]
fn vector_direct_upgrade() {
    // Inputs the vector implies: the session and devices of the connect
    // vectors (guest B, host A).
    let b = device_b();
    let fp: [u8; 32] = h("b00724f2cdfd2ddab21a9963967f35eaf8268c48360a4b656bce4d11a20a5afb")
        .try_into()
        .unwrap();
    let msg = direct_upgrade(
        &[0x55; 32],
        &uuid("0190f5a3-0000-7000-8000-000000000002"),
        &b.public_identity().ed25519_public,
        &device_a().public_identity().ed25519_public,
        &fp,
    );
    assert_eq!(msg.len(), 178);
    assert_eq!(
        sig_b64(&b, &msg),
        "mk7owXgCylC84Rjf1KOLrHSyWR8wGB9agEkfyJ5fH6ktoIXG19Ru8pIq0zTZDPp9kHGnmbOtPfgjSWsZfLWoCw"
    );
}

#[test]
fn vector_signatures_verify_strictly_and_a_flipped_bit_fails() {
    let b = device_b();
    let msg = socket_auth(
        &origin(),
        &[0xaa; 32],
        &account(),
        &b.public_identity().ed25519_public,
    );
    let sig = b.sign(&msg);
    verify_device_signature(&b.public_identity().ed25519_public, &msg, &sig).unwrap();
    let mut bad = msg.clone();
    bad[40] ^= 1;
    assert!(verify_device_signature(&b.public_identity().ed25519_public, &bad, &sig).is_err());
    // b64 round trip of the documented signature.
    assert_eq!(
        b64_decode(
            "sig",
            "LQacl20T-8BCyNADvJR_eAinUEocbGYyqfYNo_YKKU9aFJz_txSXMGbK_fe-Fe4BgCHBuHE2J5e2inOL4tu_Ag"
        )
        .unwrap(),
        sig.to_vec()
    );
}

/// The `team-invite` vector (§12.3) that the relay pins in
/// `relay/test/claudette_relay/protocol/team_invite_test.exs` (#1166): a
/// link invite by device A whose secret is 32 bytes of `0xcc`, 194 bytes.
/// §19 lists the same vector, so the client, the relay and the document
/// all stay on the same bytes.
#[test]
fn vector_team_invite_link_record_and_signature() {
    use sha2::{Digest, Sha256};
    let a = device_a();
    let secret_hash: [u8; 32] = Sha256::digest([0xcc; 32]).into();
    assert_eq!(
        hex::encode(secret_hash),
        "c2f480d4dda9f4522b9f6d590011636d904accfe59f12f9d66a0221c2558e3a2"
    );
    let record = TeamInviteRecord {
        relay_origin: origin().as_str().to_string(),
        invite_id: uuid("0190f5a6-0000-7000-8000-000000000004"),
        team_id: uuid("0190f5a6-0000-7000-8000-000000000001"),
        inviter_account_id: account(),
        inviter_device_id: a.public_identity().ed25519_public,
        audience: InviteAudience::Link { secret_hash },
        expires_at: 1_765_904_920_000,
    };
    let bytes = record.to_bytes();
    assert_eq!(
        bytes,
        h(
            "636c617564657474652d72656c6179007465616d2d696e7669746500763100
           001968747470733a2f2f72656c61792e6578616d706c652e636f6d
           0190f5a6000070008000000000000004 0190f5a6000070008000000000000001
           0190f5a27c3e7b1a9d2e3f4a5b6c7d8e
           03a107bff3ce10be1d70dd18e74bc09967e4d6309ba50d5f1ddc8664125531b8
           00000000000000000000000000000000
           c2f480d4dda9f4522b9f6d590011636d904accfe59f12f9d66a0221c2558e3a2
           0000019b2822adc0"
        )
    );
    assert_eq!(bytes.len(), 194);
    let sig = a.sign(&bytes);
    assert_eq!(
        hex::encode(sig),
        "93d56a9044e90ed96bf12d6b9381792b7679d773fbb7e10bda4dcca0b74e0abc\
         6e4249f940dd613a3fa45c1605089847a853c3ad81ccf27075061a84f0f6ee0d"
    );
    verify_device_signature(&a.public_identity().ed25519_public, &bytes, &sig).unwrap();
    assert_eq!(TeamInviteRecord::parse(&bytes).unwrap(), record);

    // §19's version 2 link for this invite.
    let url = "https://relay.example.com/i/0190f5a6-0000-7000-8000-000000000004\
               #v=2&k=zMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMw\
               &fp=805508403813966578202400048639\
               &a=0190f5a2-7c3e-7b1a-9d2e-3f4a5b6c7d8e\
               &t=0190f5a6-0000-7000-8000-000000000001";
    let link = crate::relay::teams::InviteLink::parse(url).unwrap();
    let fingerprint_digits = crate::relay::device_log::fingerprint_digits;
    assert_eq!(link.invite_id, record.invite_id);
    assert_eq!(link.inviter_account_id, Some(record.inviter_account_id));
    assert_eq!(link.team_id, Some(record.team_id));
    assert_eq!(
        link.inviter_fingerprint,
        fingerprint_digits(&a.public_identity().fingerprint)
    );
    assert_eq!(
        Sha256::digest(link.secret()).as_slice(),
        secret_hash.as_slice()
    );
    assert_eq!(link.url().expose(), url);
}

/// Parsing is exact, and exactly one of target and secret hash is set.
#[test]
fn team_invite_parsing_is_exact() {
    let a = device_a();
    let link = TeamInviteRecord {
        relay_origin: origin().as_str().to_string(),
        invite_id: uuid("0190f5a6-0000-7000-8000-000000000004"),
        team_id: uuid("0190f5a6-0000-7000-8000-000000000001"),
        inviter_account_id: account(),
        inviter_device_id: a.public_identity().ed25519_public,
        audience: InviteAudience::Link {
            secret_hash: [7; 32],
        },
        expires_at: 1,
    };
    let bytes = link.to_bytes();
    let mut longer = bytes.clone();
    longer.push(0);
    assert!(TeamInviteRecord::parse(&longer).is_err());
    assert!(TeamInviteRecord::parse(&bytes[..bytes.len() - 1]).is_err());

    let target = uuid("0190f5a7-0000-7000-8000-000000000009");
    let targeted = TeamInviteRecord {
        audience: InviteAudience::Account(target),
        ..link.clone()
    };
    assert_eq!(
        TeamInviteRecord::parse(&targeted.to_bytes()).unwrap(),
        targeted
    );
    // Neither set: a link whose secret hash is zero.
    let neither = TeamInviteRecord {
        audience: InviteAudience::Link {
            secret_hash: [0; 32],
        },
        ..link.clone()
    };
    assert!(TeamInviteRecord::parse(&neither.to_bytes()).is_err());
    // Both set: patch the zero target of a link record.
    let mut both = bytes.clone();
    let target_at = 31 + 2 + origin().as_str().len() + 16 * 3 + 32;
    both[target_at..target_at + 16].copy_from_slice(target.as_bytes());
    assert!(TeamInviteRecord::parse(&both).is_err());
}
