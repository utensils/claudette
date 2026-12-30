//! What the envelope and page code must refuse.

use chacha20poly1305::aead::AeadInOut;
use chacha20poly1305::{ChaCha20Poly1305, KeyInit, Nonce};
use sha2::{Digest, Sha256};

use super::vectors::NEGATIVE_WRAP_B;
use super::*;
use crate::relay::encoding::{EncodingError, b64};
use crate::relay::layouts::SignatureError;
use crate::relay::mailbox::body::{self, MAX_BUCKET, MIN_BUCKET, bucket_for, is_bucket};
use crate::relay::mailbox::header::{
    ContentKind, MailboxHeader, body_aad, header_hash, wrap_prologue,
};
use crate::relay::mailbox::item::SenderDevice;
use crate::relay::mailbox::item::{ItemDelivery, ItemUpload, OpenError, SealError, seal_item};
use crate::relay::mailbox::pages::{
    self, FragmentError, LinkError, LinkKey, PageId, PageMode, PageOp, PageOpError, PageOpKind,
    PageUpload, open_link, parse_link_fragment, seal_link,
};
use crate::relay::mailbox::wrap::{WrapError, wrap_key};
use crate::relay::mailbox::{MAX_EXPIRY_MS, MAX_RECIPIENTS, SKEW_MS};

const NOW: u64 = CREATED_AT + 1_000;

/// An order-8 point on Curve25519 (non-zero, non-contributory).
const LOW_ORDER_POINT: &str = "e0eb7a7c3b41b8ae1656e3faf19fc46ada098deb9c32b1fd866205165f49b800";

fn delivery_for(item: &SealedItem, to: &DeviceIdentity) -> Vec<u8> {
    let upload = ItemUpload::parse(&item.upload_bytes()).unwrap();
    upload.delivery_bytes(&ed(to)).unwrap()
}

fn open_as(bytes: &[u8], to: &DeviceIdentity) -> Result<(), OpenError> {
    let d = ItemDelivery::parse(bytes)?;
    d.open(to, &origin(), &item_id(), &sender_a(), NOW)
        .map(|_| ())
}

/// An item to B, signed and wrapped properly by A, with an arbitrary
/// `padded_plaintext` and header changes: what a malicious sender could
/// make.
fn craft(padded: &[u8], edit: impl FnOnce(&mut MailboxHeader)) -> Vec<u8> {
    craft_by(&device_a(), padded, edit, &CONTENT_KEY)
}

/// [`craft`] from any sender device, with the wrap carrying `wrapped_key`
/// (the body is always sealed under [`CONTENT_KEY`]).
fn craft_by(
    a: &DeviceIdentity,
    padded: &[u8],
    edit: impl FnOnce(&mut MailboxHeader),
    wrapped_key: &[u8; 32],
) -> Vec<u8> {
    let mut ct = padded.to_vec();
    let aad = body_aad(origin().as_str(), &item_id(), &ed(a));
    let tag = ChaCha20Poly1305::new_from_slice(&CONTENT_KEY)
        .unwrap()
        .encrypt_inout_detached(&Nonce::default(), &aad, ct.as_mut_slice().into())
        .unwrap();
    ct.extend_from_slice(&tag);
    let mut header = MailboxHeader {
        relay_origin: origin().as_str().into(),
        item_id: item_id(),
        content_kind: ContentKind::DocumentVersion,
        sender_account_id: account(),
        sender_device_id: ed(a),
        created_at: CREATED_AT,
        expires_at: EXPIRES_AT,
        padded_size: ct.len() as u32,
        body_hash: Sha256::digest(&ct).into(),
        recipient_device_ids: vec![ed(&device_b())],
    };
    edit(&mut header);
    let header_bytes = header.to_bytes();
    let hh = header_hash(&header_bytes);
    let prologue = wrap_prologue(
        &header.relay_origin,
        &header.item_id,
        &header.sender_device_id,
        &ed(&device_b()),
        &hh,
    );
    let wrap = wrap_key(a, &x25519(&device_b()), &prologue, wrapped_key, None).unwrap();
    let mut out = (header_bytes.len() as u32).to_be_bytes().to_vec();
    out.extend_from_slice(&header_bytes);
    out.extend_from_slice(&a.sign(&header_bytes));
    out.extend_from_slice(&wrap);
    out.extend_from_slice(&ct);
    out
}

fn padded_of(document: &[u8]) -> Vec<u8> {
    body::pad(document).unwrap().to_vec()
}

#[test]
fn crafted_valid_item_opens() {
    let doc = vector_body().to_bytes().unwrap();
    open_as(&craft(&padded_of(&doc), |_| {}), &device_b()).unwrap();
}

#[test]
fn a_tampered_byte_in_any_region_is_rejected() {
    let item = vector_item();
    let good = delivery_for(&item, &device_b());
    let hl = item.header_bytes().len();
    let regions = [
        ("header_len", 3, 1),
        ("prefix", 4 + 5, 1),
        ("origin", 4 + 34 + 3, 3),
        ("item_id", 4 + 32 + 27 + 3, 1),
        ("sender_account", 4 + 32 + 27 + 17 + 3, 1),
        ("sender_device", 4 + 32 + 27 + 33 + 3, 1),
        ("created_at", 4 + 32 + 27 + 65 + 7, 1),
        ("expires_at", 4 + 32 + 27 + 73 + 7, 3),
        ("padded_size", 4 + 32 + 27 + 81 + 3, 3),
        ("body_hash", 4 + 32 + 27 + 85 + 3, 1),
        ("recipient", 4 + hl - 1, 1),
        ("signature", 4 + hl + 10, 3),
        ("wrap ephemeral", 4 + hl + 64 + 5, 6),
        ("wrap payload", 4 + hl + 64 + 40, 6),
        ("wrap tag", 4 + hl + 64 + 79, 6),
        ("ciphertext", 4 + hl + 64 + 80 + 100, 5),
        ("tag", good.len() - 1, 5),
    ];
    for (name, at, want) in regions {
        let mut bad = good.clone();
        bad[at] ^= 0x01;
        let err = open_as(&bad, &device_b()).expect_err(name);
        if want <= 3 {
            // Framing and header: it no longer parses (step 1), names
            // another sender (step 2), or the signature fails (step 3).
            assert!(matches!(err.step(), 1..=3), "{name}: {err:?}");
        } else {
            assert_eq!(err.step(), want, "{name}: {err:?}");
        }
        if want == 5 {
            assert_eq!(err, OpenError::BodyHash, "{name}");
        }
    }
}

#[test]
fn ciphertext_tamper_with_a_matching_body_hash_fails_the_signature() {
    let item = vector_item();
    let mut bad = delivery_for(&item, &device_b());
    let hl = item.header_bytes().len();
    let ct_at = 4 + hl + 64 + 80;
    bad[ct_at] ^= 1;
    let new_hash: [u8; 32] = Sha256::digest(&bad[ct_at..]).into();
    let hash_at = 4 + 32 + 27 + 85;
    bad[hash_at..hash_at + 32].copy_from_slice(&new_hash);
    assert_eq!(
        open_as(&bad, &device_b()),
        Err(OpenError::Signature(SignatureError::Invalid))
    );
}

#[test]
fn wrong_recipient_is_rejected() {
    let item = vector_item();
    // D is not in the header.
    let to_b = delivery_for(&item, &device_b());
    let d = ItemDelivery::parse(&to_b).unwrap();
    assert_eq!(
        d.check_addressed(&origin(), &item_id(), &ed(&device_d())),
        Err(OpenError::NotARecipient)
    );
    assert_eq!(open_as(&to_b, &device_d()), Err(OpenError::NotARecipient));
    // B is a recipient, but holds C's wrap.
    let to_c = delivery_for(&item, &device_c());
    assert_eq!(
        open_as(&to_c, &device_b()),
        Err(OpenError::Wrap(WrapError::Decrypt))
    );
    // The wrong sender key.
    assert_eq!(
        d.open(
            &device_b(),
            &origin(),
            &item_id(),
            &SenderDevice::new_for_testing(account(), ed(&device_a()), x25519(&device_c())),
            NOW
        )
        .map(|_| ()),
        Err(OpenError::Wrap(WrapError::Decrypt))
    );
    // Another relay, another item id.
    let other = RelayOrigin::parse("https://other.example.com").unwrap();
    assert_eq!(
        d.open(&device_b(), &other, &item_id(), &sender_a(), NOW)
            .map(|_| ()),
        Err(OpenError::WrongOrigin)
    );
    let other_id = uuid::Uuid::from_u128(7);
    assert_eq!(
        d.check_addressed(&origin(), &other_id, &ed(&device_b())),
        Err(OpenError::WrongItemId)
    );
}

#[test]
fn a_moved_recipient_set_is_rejected() {
    let item = vector_item();
    let a = device_a();

    // The relay drops C from the signed set: the signature fails.
    let mut h = item.header().clone();
    h.recipient_device_ids.truncate(1);
    let hb = h.to_bytes();
    let mut bytes = (hb.len() as u32).to_be_bytes().to_vec();
    bytes.extend_from_slice(&hb);
    bytes.extend_from_slice(item.signature());
    bytes.extend_from_slice(&item.wraps()[0]);
    bytes.extend_from_slice(item.ciphertext());
    assert_eq!(
        open_as(&bytes, &device_b()),
        Err(OpenError::Signature(SignatureError::Invalid))
    );

    // Out of order or repeated recipients do not parse.
    let mut swapped = item.header().clone();
    swapped.recipient_device_ids.reverse();
    assert_eq!(
        MailboxHeader::parse(&swapped.to_bytes()),
        Err(EncodingError::UnknownValue {
            field: "recipient_device_ids",
            value: 0
        })
    );
    let mut repeated = item.header().clone();
    repeated.recipient_device_ids[1] = repeated.recipient_device_ids[0];
    assert_eq!(
        MailboxHeader::parse(&repeated.to_bytes()),
        Err(EncodingError::UnknownValue {
            field: "recipient_device_ids",
            value: 0
        })
    );

    // A's wrap to B moved from another item with the same recipients: the
    // header hash in the prologue differs.
    let o = origin();
    let body = vector_body();
    let recipients = [recipient(&device_b()), recipient(&device_c())];
    let req = SealRequest {
        relay_origin: &o,
        sender_account_id: account(),
        created_at: CREATED_AT,
        expires_at: EXPIRES_AT,
        recipients: &recipients,
        body: &body,
    };
    let other = seal_item_for_testing(
        &a,
        &req,
        uuid::Uuid::from_u128(9),
        &CONTENT_KEY,
        &[[0x22; 32], [0x33; 32]],
    )
    .unwrap();
    let mut bad = delivery_for(&item, &device_b());
    let at = 4 + item.header_bytes().len() + 64;
    bad[at..at + 80].copy_from_slice(&other.wraps()[0]);
    assert_eq!(
        open_as(&bad, &device_b()),
        Err(OpenError::Wrap(WrapError::Decrypt))
    );
}

#[test]
fn times_are_checked() {
    let item = vector_item();
    let bytes = delivery_for(&item, &device_b());
    let d = ItemDelivery::parse(&bytes).unwrap();
    let open_at = |now| {
        d.open(&device_b(), &origin(), &item_id(), &sender_a(), now)
            .map(|_| ())
    };
    assert_eq!(open_at(EXPIRES_AT + 120_000), Ok(()));
    assert_eq!(open_at(EXPIRES_AT + 120_001), Err(OpenError::Expired));
    assert_eq!(open_at(CREATED_AT - 120_000), Ok(()));
    assert_eq!(
        open_at(CREATED_AT - 120_001),
        Err(OpenError::CreatedInFuture)
    );
    assert_eq!(open_at(u64::MAX), Err(OpenError::Expired));

    let doc = vector_body().to_bytes().unwrap();
    let padded = padded_of(&doc);
    let too_long = craft(&padded, |h| h.expires_at = h.created_at + MAX_EXPIRY_MS + 1);
    assert_eq!(open_as(&too_long, &device_b()), Err(OpenError::BadExpiry));
    let backwards = craft(&padded, |h| h.expires_at = h.created_at);
    assert_eq!(open_as(&backwards, &device_b()), Err(OpenError::BadExpiry));
    let max = craft(&padded, |h| h.expires_at = h.created_at + MAX_EXPIRY_MS);
    assert_eq!(open_as(&max, &device_b()), Ok(()));
}

#[test]
fn weak_keys_are_rejected() {
    let item = vector_item();
    let bytes = delivery_for(&item, &device_b());
    let d = ItemDelivery::parse(&bytes).unwrap();
    let low = h32(LOW_ORDER_POINT);

    // A non-contributory sender static key.
    for weak in [[0u8; 32], low] {
        assert_eq!(
            d.open(
                &device_b(),
                &origin(),
                &item_id(),
                &SenderDevice::new_for_testing(account(), ed(&device_a()), weak),
                NOW
            )
            .map(|_| ()),
            Err(OpenError::Wrap(WrapError::WeakStaticKey))
        );
    }
    // A non-contributory ephemeral, zero or of small order.
    for eph in [h(NEGATIVE_WRAP_B)[..32].to_vec(), low.to_vec()] {
        let mut bad = bytes.clone();
        let at = 4 + item.header_bytes().len() + 64;
        bad[at..at + 32].copy_from_slice(&eph);
        assert_eq!(
            open_as(&bad, &device_b()),
            Err(OpenError::Wrap(WrapError::WeakEphemeralKey))
        );
    }
    // A small-order Ed25519 sender key.
    let doc = vector_body().to_bytes().unwrap();
    let weak_sender = craft(&padded_of(&doc), |h| {
        h.sender_device_id = [0; 32];
        h.sender_device_id[0] = 1; // the identity point
    });
    let mut weak_id = [0; 32];
    weak_id[0] = 1;
    let as_header_says = SenderDevice::new_for_testing(account(), weak_id, x25519(&device_a()));
    assert_eq!(
        ItemDelivery::parse(&weak_sender)
            .unwrap()
            .open(&device_b(), &origin(), &item_id(), &as_header_says, NOW)
            .map(|_| ()),
        Err(OpenError::Signature(SignatureError::WeakKey))
    );

    // Sealing to a weak recipient key.
    let o = origin();
    let body = vector_body();
    let mut r = recipient(&device_b());
    r.x25519_pub = low;
    let req = SealRequest {
        relay_origin: &o,
        sender_account_id: account(),
        created_at: CREATED_AT,
        expires_at: EXPIRES_AT,
        recipients: &[r],
        body: &body,
    };
    assert_eq!(
        seal_item(&device_a(), &req).unwrap_err(),
        SealError::WeakRecipientKey
    );
    let mut r = recipient(&device_b());
    r.device_id = [0; 32];
    r.device_id[0] = 1;
    let req = SealRequest {
        recipients: &[r],
        ..req
    };
    assert_eq!(
        seal_item(&device_a(), &req).unwrap_err(),
        SealError::WeakRecipientKey
    );
}

#[test]
fn truncated_and_over_long_buffers_are_rejected() {
    let item = vector_item();
    let good = delivery_for(&item, &device_b());
    let malformed = |b: &[u8]| matches!(ItemDelivery::parse(b), Err(OpenError::Malformed(_)));
    assert!(malformed(&good[..good.len() - 1]));
    assert!(malformed(&[good.as_slice(), &[0]].concat()));
    assert!(malformed(&good[..3]));
    assert!(malformed(&[]));
    // header_len one off either way.
    for delta in [1i64, -1] {
        let mut bad = good.clone();
        let hl = (item.header_bytes().len() as i64 + delta) as u32;
        bad[..4].copy_from_slice(&hl.to_be_bytes());
        assert!(malformed(&bad), "header_len {delta}");
    }
    // An upload with one wrap too few or too many.
    let up = item.upload_bytes();
    assert!(ItemUpload::parse(&up).is_ok());
    let cut = 4 + item.header_bytes().len() + 64 + 80;
    let short = [&up[..cut], &up[cut + 80..]].concat();
    assert_eq!(
        ItemUpload::parse(&short).unwrap_err(),
        EncodingError::Truncated {
            field: "ciphertext"
        }
    );
    let long = [&up[..cut], &[0u8; 80], &up[cut..]].concat();
    assert_eq!(
        ItemUpload::parse(&long).unwrap_err(),
        EncodingError::TrailingBytes { count: 80 }
    );
    // A header with a trailing byte, signed or not.
    let mut hb = item.header_bytes().to_vec();
    hb.push(0);
    assert_eq!(
        MailboxHeader::parse(&hb),
        Err(EncodingError::TrailingBytes { count: 1 })
    );
}

#[test]
fn header_fields_outside_the_layout_are_rejected() {
    let item = vector_item();
    let content_kind_at = 32 + 27 + 16;
    let mut bad = item.header_bytes().to_vec();
    bad[content_kind_at] = 2;
    assert_eq!(
        MailboxHeader::parse(&bad),
        Err(EncodingError::UnknownValue {
            field: "content_kind",
            value: 2
        })
    );

    let mut none = item.header().clone();
    none.recipient_device_ids.clear();
    assert_eq!(
        MailboxHeader::parse(&none.to_bytes()),
        Err(EncodingError::UnknownValue {
            field: "recipient_count",
            value: 0
        })
    );

    let mut many = item.header().clone();
    many.recipient_device_ids = (0..=MAX_RECIPIENTS as u16)
        .map(|i| {
            let mut id = [0u8; 32];
            id[..2].copy_from_slice(&i.to_be_bytes());
            id
        })
        .collect();
    assert_eq!(
        MailboxHeader::parse(&many.to_bytes()),
        Err(EncodingError::UnknownValue {
            field: "recipient_count",
            value: 257
        })
    );
    many.recipient_device_ids.pop();
    assert!(MailboxHeader::parse(&many.to_bytes()).is_ok());

    let mut long_origin = item.header().clone();
    long_origin.relay_origin = format!("https://{}.example", "a".repeat(240));
    assert_eq!(
        MailboxHeader::parse(&long_origin.to_bytes()),
        Err(EncodingError::Text {
            field: "relay_origin"
        })
    );
}

#[test]
fn padding_and_body_rules_are_enforced() {
    let doc = vector_body().to_bytes().unwrap();

    let mut nonzero = padded_of(&doc);
    *nonzero.last_mut().unwrap() = 1;
    assert!(matches!(
        open_as(&craft(&nonzero, |_| {}), &device_b()),
        Err(OpenError::Padding(_))
    ));

    // body_len past the end: padded_size - 20 + 1.
    let mut overlong = padded_of(&doc);
    let too_big = (overlong.len() - 4 + 1) as u32;
    overlong[..4].copy_from_slice(&too_big.to_be_bytes());
    assert!(matches!(
        open_as(&craft(&overlong, |_| {}), &device_b()),
        Err(OpenError::Padding(_))
    ));
    // body_len exactly padded_size - 20 is allowed by the padding check
    // (the body then fails to parse, step 8).
    let mut full = padded_of(&doc);
    let max = (full.len() - 4) as u32;
    full[..4].copy_from_slice(&max.to_be_bytes());
    assert!(matches!(
        open_as(&craft(&full, |_| {}), &device_b()),
        Err(OpenError::Document(_))
    ));

    // A document whose html does not match content_hash.
    let mut wrong_hash = doc.to_vec();
    let html_at = wrong_hash.len() - HTML.len();
    wrong_hash[html_at + 1] ^= 1;
    assert!(matches!(
        open_as(&craft(&padded_of(&wrong_hash), |_| {}), &device_b()),
        Err(OpenError::Document(_))
    ));

    // A trailing byte inside body_len.
    let trailing = [doc.as_slice(), &[0]].concat();
    assert_eq!(
        DocumentBody::parse(&trailing),
        Err(EncodingError::TrailingBytes { count: 1 })
    );

    // A padded_size that is not a bucket (sender-signed, so steps 1 to 4
    // pass).
    let mut small = padded_of(&doc);
    small.truncate(1000);
    assert_eq!(
        open_as(&craft(&small, |_| {}), &device_b()),
        Err(OpenError::PaddedSize)
    );
}

#[test]
fn document_body_limits() {
    let mut b = vector_body();
    b.doc_version = 0;
    assert!(b.to_bytes().is_err());
    let mut b = vector_body();
    b.title = String::new();
    assert!(b.to_bytes().is_err());
    let mut b = vector_body();
    b.title = "é".repeat(201);
    assert!(b.to_bytes().is_err());
    b.title = "é".repeat(200);
    assert!(b.to_bytes().is_ok());
    let mut b = vector_body();
    b.tags = vec![String::new()];
    assert!(b.to_bytes().is_err());
    let mut b = vector_body();
    b.html = String::new();
    assert!(b.to_bytes().is_err());
    // More than 32 tags: the first 32 are sent.
    let mut b = vector_body();
    b.tags = (0..40).map(|i| format!("t{i}")).collect();
    let parsed = DocumentBody::parse(&b.to_bytes().unwrap()).unwrap();
    assert_eq!(parsed.tags, b.tags[..32].to_vec());
}

#[test]
fn buckets() {
    assert_eq!(bucket_for(0), Some(MIN_BUCKET));
    assert_eq!(bucket_for(65_536 - 20), Some(65_536));
    assert_eq!(bucket_for(65_536 - 19), Some(131_072));
    assert_eq!(bucket_for(MAX_BUCKET as usize - 20), Some(MAX_BUCKET));
    assert_eq!(bucket_for(MAX_BUCKET as usize - 19), None);
    assert_eq!(bucket_for(usize::MAX), None);
    let all: Vec<u32> = (16..=23).map(|p| 1u32 << p).collect();
    for size in [0u32, 1, 32_768, 65_535, 65_537, 98_304, MAX_BUCKET * 2] {
        assert!(!is_bucket(size), "{size}");
    }
    assert!(all.iter().all(|s| is_bucket(*s)));
}

#[test]
fn seal_refuses_bad_requests() {
    let o = origin();
    let body = vector_body();
    let base = SealRequest {
        relay_origin: &o,
        sender_account_id: account(),
        created_at: CREATED_AT,
        expires_at: EXPIRES_AT,
        recipients: &[],
        body: &body,
    };
    let a = device_a();
    assert_eq!(seal_item(&a, &base).unwrap_err(), SealError::RecipientCount);
    let b = recipient(&device_b());
    let dup = [b, b];
    assert_eq!(
        seal_item(
            &a,
            &SealRequest {
                recipients: &dup,
                ..base
            }
        )
        .unwrap_err(),
        SealError::DuplicateRecipient
    );
    let too_many = vec![b; MAX_RECIPIENTS + 1];
    assert_eq!(
        seal_item(
            &a,
            &SealRequest {
                recipients: &too_many,
                ..base
            }
        )
        .unwrap_err(),
        SealError::RecipientCount
    );
    let one = [b];
    for (created, expires) in [
        (CREATED_AT, CREATED_AT),
        (CREATED_AT, CREATED_AT + MAX_EXPIRY_MS + 1),
    ] {
        assert_eq!(
            seal_item(
                &a,
                &SealRequest {
                    recipients: &one,
                    created_at: created,
                    expires_at: expires,
                    ..base
                }
            )
            .unwrap_err(),
            SealError::Expiry
        );
    }
    let long = RelayOrigin::parse(&format!("https://{}.example", "a".repeat(250))).unwrap();
    assert_eq!(
        seal_item(
            &a,
            &SealRequest {
                recipients: &one,
                relay_origin: &long,
                ..base
            }
        )
        .unwrap_err(),
        SealError::OriginTooLong
    );
    let mut huge = vector_body();
    huge.html = "a".repeat(5_000_000);
    huge.description = "d".repeat(2000);
    // 5 MB fits the 8 MiB bucket.
    let sealed = seal_item(
        &a,
        &SealRequest {
            recipients: &one,
            body: &huge,
            ..base
        },
    )
    .unwrap();
    assert_eq!(sealed.ciphertext().len(), MAX_BUCKET as usize);
}

#[test]
fn seal_draws_fresh_secrets() {
    let o = origin();
    let body = vector_body();
    let one = [recipient(&device_b())];
    let req = SealRequest {
        relay_origin: &o,
        sender_account_id: account(),
        created_at: CREATED_AT,
        expires_at: EXPIRES_AT,
        recipients: &one,
        body: &body,
    };
    let x = seal_item(&device_a(), &req).unwrap();
    let y = seal_item(&device_a(), &req).unwrap();
    assert_ne!(x.item_id(), y.item_id());
    assert_ne!(x.ciphertext()[..32], y.ciphertext()[..32]);
    assert_ne!(x.wraps()[0][..32], y.wraps()[0][..32]);
    let bytes = ItemUpload::parse(&x.upload_bytes())
        .unwrap()
        .delivery_bytes(&ed(&device_b()))
        .unwrap();
    let opened = ItemDelivery::parse(&bytes)
        .unwrap()
        .open(&device_b(), &o, &x.item_id(), &sender_a(), NOW)
        .unwrap();
    assert_eq!(opened.body, body);
}

#[test]
fn fragment_parse_edge_cases() {
    let k = b64(&[0x66; 32]);
    assert!(parse_link_fragment(&format!("v=1&k={k}")).is_ok());
    assert!(parse_link_fragment(&format!("k={k}&v=1")).is_ok());
    let cases: Vec<(String, FragmentError)> = vec![
        (String::new(), FragmentError::MissingEquals),
        (format!("v=1&k={k}&"), FragmentError::MissingEquals),
        (format!("v=1&&k={k}"), FragmentError::MissingEquals),
        (format!("v&k={k}"), FragmentError::MissingEquals),
        (format!("v=1&v=1&k={k}"), FragmentError::DuplicateName),
        (format!("v=1&k={k}&k={k}"), FragmentError::DuplicateName),
        (format!("v=1&k={k}&x=1"), FragmentError::UnknownName),
        (format!("v=1&K={k}"), FragmentError::UnknownName),
        (format!("=1&k={k}"), FragmentError::UnknownName),
        (format!("#v=1&k={k}"), FragmentError::UnknownName),
        (format!("v=2&k={k}"), FragmentError::Version),
        (format!("v=01&k={k}"), FragmentError::Version),
        (format!("v=&k={k}"), FragmentError::Version),
        (format!("v=1=1&k={k}"), FragmentError::Version),
        (format!("k={k}"), FragmentError::Version),
        ("v=1".into(), FragmentError::Key),
        ("v=1&k=".into(), FragmentError::Key),
        (format!("v=1&k={k}="), FragmentError::Key),
        (format!("v=1&k={}", &k[..42]), FragmentError::Key),
        (format!("v=1&k={k}A"), FragmentError::Key),
        (format!("v=1&k={}", k.replace('Z', "+")), FragmentError::Key),
        (format!("v=1&k=={k}"), FragmentError::Key),
        // Non-canonical trailing bits: the last char of 32 bytes carries
        // 2 unused bits; 'Z' + 1 sets one of them.
        (format!("v=1&k={}{}", &k[..42], "Z"), FragmentError::Key),
    ];
    for (frag, want) in cases {
        assert_eq!(parse_link_fragment(&frag).unwrap_err(), want, "{frag:?}");
    }
}

#[test]
fn private_link_rejections() {
    let page = PageId::from_bytes([0x44; 16]);
    let key = LinkKey::from_bytes([0x66; 32]);
    let blob = seal_link(&key, &page, HTML.as_bytes()).unwrap();
    assert_eq!(&**open_link(&key, &page, &blob).unwrap(), HTML.as_bytes());
    // A fresh nonce every seal.
    assert_ne!(seal_link(&key, &page, HTML.as_bytes()).unwrap(), blob);

    for at in [1, 12, 13, blob.len() - 1] {
        let mut bad = blob.clone();
        bad[at] ^= 1;
        assert_eq!(
            open_link(&key, &page, &bad),
            Err(LinkError::Decrypt),
            "{at}"
        );
    }
    let mut v2 = blob.clone();
    v2[0] = 2;
    assert_eq!(open_link(&key, &page, &v2), Err(LinkError::Version));
    assert_eq!(
        open_link(&key, &PageId::from_bytes([0x45; 16]), &blob),
        Err(LinkError::Decrypt)
    );
    assert_eq!(
        open_link(&LinkKey::from_bytes([0x67; 32]), &page, &blob),
        Err(LinkError::Decrypt)
    );
    assert_eq!(
        open_link(&key, &page, &blob[..28]),
        Err(LinkError::Truncated)
    );
    // An empty html still has a 29-byte blob.
    let empty = pages::seal_link_with_nonce(&key, &page, b"", [0; 12]).unwrap();
    assert_eq!(empty.len(), 29);
    assert!(open_link(&key, &page, &empty).unwrap().is_empty());
    assert_eq!(
        seal_link(&key, &page, &vec![0u8; pages::PAGE_MAX_BYTES]),
        Err(LinkError::TooLarge)
    );

    // Secrets stay out of Debug.
    assert_eq!(format!("{key:?}"), "LinkKey(..)");
    assert_eq!(format!("{page:?}"), "PageId(..)");
    assert!(PageId::parse("RERERERERERERERERERERA").is_ok());
    assert!(PageId::parse("RERERERERERERERERERERB").is_err());
    assert!(PageId::parse("RERERERERERERERERERER").is_err());
}

fn publish_op() -> PageOp {
    let content = HTML.as_bytes();
    let (content_size, content_hash) = PageOp::content_fields(content).unwrap();
    PageOp {
        op: PageOpKind::Publish,
        relay_origin: origin().as_str().into(),
        page_id: PageId::from_bytes([0x44; 16]),
        mode: PageMode::Public,
        account_id: account(),
        device_id: ed(&device_a()),
        issued_at: CREATED_AT,
        revision: 1,
        expires_at: EXPIRES_AT,
        content_size,
        content_hash,
    }
}

#[test]
fn page_op_rejections() {
    let a = device_a();
    let op = publish_op();
    let content = HTML.as_bytes();
    let upload = op.sign_upload(&a, content).unwrap();
    PageUpload::parse(&upload).unwrap().verify().unwrap();

    // Signed by another device.
    assert_eq!(
        op.sign_upload(&device_b(), content),
        Err(PageOpError::WrongDevice)
    );
    // Content that is not what the op signs.
    assert_eq!(
        op.sign_upload(&a, b"other"),
        Err(PageOpError::ContentMismatch)
    );
    let short = &upload[..upload.len() - 1];
    assert_eq!(
        PageUpload::parse(short).unwrap_err(),
        PageOpError::ContentMismatch
    );
    let long = [upload.as_slice(), &[0]].concat();
    assert_eq!(
        PageUpload::parse(&long).unwrap_err(),
        PageOpError::ContentMismatch
    );
    // A tampered signature.
    let mut bad = upload.clone();
    bad[4 + 176 + 3] ^= 1;
    assert_eq!(
        PageUpload::parse(&bad).unwrap().verify(),
        Err(PageOpError::Signature(SignatureError::Invalid))
    );
    // op_len that disagrees with the layout.
    let mut off = upload.clone();
    off[3] += 1;
    assert_eq!(
        PageUpload::parse(&off).unwrap_err(),
        PageOpError::Malformed(EncodingError::TrailingBytes { count: 1 })
    );

    // Per-op rules.
    let inconsistent = PageOpError::Inconsistent;
    let bad_ops = [
        (
            PageOp {
                revision: 2,
                ..publish_op()
            },
            inconsistent("revision"),
        ),
        (
            PageOp {
                op: PageOpKind::Republish,
                revision: 1,
                ..publish_op()
            },
            inconsistent("revision"),
        ),
        (
            PageOp {
                expires_at: CREATED_AT,
                ..publish_op()
            },
            inconsistent("expiry"),
        ),
        (
            PageOp {
                expires_at: CREATED_AT + MAX_EXPIRY_MS + 1,
                ..publish_op()
            },
            inconsistent("expiry"),
        ),
        (
            PageOp {
                op: PageOpKind::Republish,
                revision: 2,
                expires_at: CREATED_AT + MAX_EXPIRY_MS + 1,
                ..publish_op()
            },
            inconsistent("expiry"),
        ),
        (
            PageOp {
                content_size: 0,
                ..publish_op()
            },
            inconsistent("content size"),
        ),
        (
            PageOp {
                op: PageOpKind::Unpublish,
                ..publish_op()
            },
            inconsistent("unpublish carries content"),
        ),
        (
            PageOp {
                op: PageOpKind::Unpublish,
                revision: 0,
                expires_at: 0,
                content_size: 0,
                content_hash: [0; 32],
                ..publish_op()
            },
            inconsistent("revision"),
        ),
    ];
    for (op, want) in bad_ops {
        assert_eq!(PageOp::parse(&op.to_bytes()).unwrap_err(), want, "{op:?}");
        assert_eq!(op.sign_upload(&a, content).unwrap_err(), want, "{op:?}");
    }
    // Exactly 30 days is allowed.
    let max = PageOp {
        expires_at: CREATED_AT + MAX_EXPIRY_MS,
        ..publish_op()
    };
    assert!(max.sign_upload(&a, content).is_ok());

    // An unpublish with content.
    let unpublish = PageOp {
        op: PageOpKind::Unpublish,
        expires_at: 0,
        content_size: 0,
        content_hash: [0; 32],
        ..publish_op()
    };
    let up = unpublish.sign_upload(&a, &[]).unwrap();
    PageUpload::parse(&up).unwrap().verify().unwrap();
    assert_eq!(
        unpublish.sign_upload(&a, b"x").unwrap_err(),
        PageOpError::ContentMismatch
    );
    assert_eq!(
        PageUpload::parse(&[up.as_slice(), b"x"].concat()).unwrap_err(),
        PageOpError::ContentMismatch
    );

    // An empty, over-long or non-canonical origin.
    for origin in [
        String::new(),
        format!("https://{}.example", "a".repeat(250)),
    ] {
        let op = PageOp {
            relay_origin: origin,
            ..publish_op()
        };
        assert_eq!(
            PageOp::parse(&op.to_bytes()).unwrap_err(),
            PageOpError::Malformed(EncodingError::Text {
                field: "relay_origin"
            })
        );
        assert_eq!(
            op.sign_upload(&a, content).unwrap_err(),
            inconsistent("relay origin")
        );
    }
    let op = PageOp {
        relay_origin: "https://Relay.example.com/".into(),
        ..publish_op()
    };
    assert_eq!(
        op.sign_upload(&a, content).unwrap_err(),
        inconsistent("relay origin")
    );

    // Unknown op or mode, and a trailing byte.
    let good = publish_op().to_bytes();
    for (at, v, field) in [(27, 4u8, "op"), (27 + 1 + 27 + 16, 3, "mode")] {
        let mut b = good.clone();
        b[at] = v;
        assert_eq!(
            PageOp::parse(&b).unwrap_err(),
            PageOpError::Malformed(EncodingError::UnknownValue {
                field,
                value: u64::from(v)
            })
        );
    }
    assert_eq!(
        PageOp::parse(&[good.as_slice(), &[0]].concat()).unwrap_err(),
        PageOpError::Malformed(EncodingError::TrailingBytes { count: 1 })
    );
    // Debug keeps the page id out.
    assert!(!format!("{:?}", publish_op()).contains("RERE"));
}

#[test]
fn a_sender_other_than_the_validated_one_is_rejected() {
    // D, a real device of another account, signs and wraps an item whose
    // header claims A's account. Step 2 looked up D in its own account.
    let d = device_d();
    let other_account = uuid::Uuid::from_u128(0xd);
    let doc = vector_body().to_bytes().unwrap();
    let claims_a = craft_by(&d, &padded_of(&doc), |_| {}, &CONTENT_KEY);
    let delivery = ItemDelivery::parse(&claims_a).unwrap();
    assert_eq!(delivery.header().sender_account_id, account());
    let d_as_found = SenderDevice::new_for_testing(other_account, ed(&d), x25519(&d));
    let err = delivery
        .open(&device_b(), &origin(), &item_id(), &d_as_found, NOW)
        .unwrap_err();
    assert_eq!(err, OpenError::WrongSender);
    assert_eq!(err.step(), 2);
    // Without the binding it would open: the same item with the header's
    // own account passes every other step.
    let as_header_says = SenderDevice::new_for_testing(account(), ed(&d), x25519(&d));
    assert!(
        delivery
            .open(&device_b(), &origin(), &item_id(), &as_header_says, NOW)
            .is_ok()
    );
    // A's real item, with the caller's lookup naming another device of A.
    let item = vector_item();
    let to_b = ItemDelivery::parse(&delivery_for(&item, &device_b())).unwrap();
    let other_device =
        SenderDevice::new_for_testing(account(), ed(&device_c()), x25519(&device_a()));
    assert_eq!(
        to_b.open(&device_b(), &origin(), &item_id(), &other_device, NOW)
            .map(|_| ()),
        Err(OpenError::WrongSender)
    );
}

#[test]
fn a_body_sealed_under_another_key_fails_to_decrypt() {
    let doc = vector_body().to_bytes().unwrap();
    let bytes = craft_by(&device_a(), &padded_of(&doc), |_| {}, &[0x12; 32]);
    let err = open_as(&bytes, &device_b()).unwrap_err();
    assert_eq!(err, OpenError::BodyDecrypt);
    assert_eq!(err.step(), 7);
}

#[test]
fn retention_ignores_an_unvalidated_expiry() {
    const FIRST_SEEN: u64 = CREATED_AT + 5_000;
    const CAP: u64 = FIRST_SEEN + MAX_EXPIRY_MS;
    let doc = vector_body().to_bytes().unwrap();
    let padded = padded_of(&doc);

    // expires_at = u64::MAX is refused at step 4 and must not keep the
    // record forever.
    let forever = craft(&padded, |h| h.expires_at = u64::MAX);
    let d = ItemDelivery::parse(&forever).unwrap();
    let err = d
        .open(&device_b(), &origin(), &item_id(), &sender_a(), NOW)
        .unwrap_err();
    assert_eq!(err, OpenError::BadExpiry);
    assert_eq!(err.retain_until(Some(d.header()), FIRST_SEEN), CAP);

    // Created in the future, also step 4, with that same expiry.
    let future = craft(&padded, |h| {
        h.created_at = NOW + 10 * SKEW_MS;
        h.expires_at = u64::MAX;
    });
    let d = ItemDelivery::parse(&future).unwrap();
    let err = d
        .open(&device_b(), &origin(), &item_id(), &sender_a(), NOW)
        .unwrap_err();
    assert_eq!(err, OpenError::CreatedInFuture);
    assert_eq!(err.retain_until(Some(d.header()), FIRST_SEEN), CAP);

    // Before step 4, and an item that did not parse.
    assert_eq!(
        OpenError::WrongSender.retain_until(Some(d.header()), FIRST_SEEN),
        CAP
    );
    assert_eq!(
        OpenError::Malformed(EncodingError::TrailingBytes { count: 1 })
            .retain_until(None, FIRST_SEEN),
        CAP
    );
    assert_eq!(
        OpenError::Malformed(EncodingError::TrailingBytes { count: 1 })
            .retain_until(None, u64::MAX),
        u64::MAX
    );

    // Expired and step 5 or later: the validated expiry, with no 30-day
    // cap from the first sighting (it is bounded by created_at already).
    let item = vector_item();
    let to_b = ItemDelivery::parse(&delivery_for(&item, &device_b())).unwrap();
    let late = EXPIRES_AT + SKEW_MS + 1;
    let err = to_b
        .open(&device_b(), &origin(), &item_id(), &sender_a(), late)
        .unwrap_err();
    assert_eq!(err, OpenError::Expired);
    assert_eq!(
        err.retain_until(Some(to_b.header()), FIRST_SEEN),
        EXPIRES_AT + SKEW_MS
    );
    assert_eq!(
        err.retain_until(Some(to_b.header()), CREATED_AT - MAX_EXPIRY_MS),
        EXPIRES_AT + SKEW_MS
    );
    assert_eq!(
        OpenError::BodyDecrypt.retain_until(Some(to_b.header()), FIRST_SEEN),
        EXPIRES_AT + SKEW_MS
    );
    let opened = to_b
        .open(&device_b(), &origin(), &item_id(), &sender_a(), NOW)
        .unwrap();
    assert_eq!(opened.retain_until(), EXPIRES_AT + SKEW_MS);

    // Created 120 s in the recipient's future with the longest expiry: it
    // is accepted, and its record outlives first sight + 30 days by those
    // 120 s plus the expiry grace, as §21.9 says.
    let future = craft(&padded, |h| {
        h.created_at = NOW + SKEW_MS;
        h.expires_at = NOW + SKEW_MS + MAX_EXPIRY_MS;
    });
    let opened = ItemDelivery::parse(&future)
        .unwrap()
        .open(&device_b(), &origin(), &item_id(), &sender_a(), NOW)
        .unwrap();
    assert_eq!(
        opened.retain_until(),
        NOW + SKEW_MS + MAX_EXPIRY_MS + SKEW_MS
    );
    assert!(opened.retain_until() > NOW + MAX_EXPIRY_MS);
}

#[test]
fn sender_device_from_log() {
    let log = log_of_a();
    let a = SenderDevice::from_log(&log, &ed(&device_a())).unwrap();
    assert_eq!(a, sender_a());
    assert_eq!(a.account_id(), account());
    assert_eq!(a.x25519_pub(), &x25519(&device_a()));
    // Not in the log.
    assert!(SenderDevice::from_log(&log, &ed(&device_c())).is_none());
}

#[test]
fn sealing_reports_a_body_that_does_not_fit_and_truncated_tags() {
    let o = origin();
    let one = [recipient(&device_b())];
    let mut body = vector_body();
    body.title = String::new();
    let req = SealRequest {
        relay_origin: &o,
        sender_account_id: account(),
        created_at: CREATED_AT,
        expires_at: EXPIRES_AT,
        recipients: &one,
        body: &body,
    };
    assert_eq!(
        seal_item(&device_a(), &req).unwrap_err(),
        SealError::Body(EncodingError::Text { field: "title" })
    );
    let sealed = seal_item(
        &device_a(),
        &SealRequest {
            body: &vector_body(),
            ..req
        },
    )
    .unwrap();
    assert!(!sealed.tags_truncated());
    let mut many = vector_body();
    many.tags = (0..33).map(|i| format!("t{i}")).collect();
    let sealed = seal_item(&device_a(), &SealRequest { body: &many, ..req }).unwrap();
    assert!(sealed.tags_truncated());
}
