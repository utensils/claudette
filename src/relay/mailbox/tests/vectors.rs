//! Every phase 3 vector of `relay/PROTOCOL.md` §19, byte for byte.

use sha2::{Digest, Sha256};
use snow::Builder;

use super::*;
use crate::device_identity::fingerprint;
use crate::relay::encoding::{b64, b64_decode};
use crate::relay::mailbox::body;
use crate::relay::mailbox::header::{body_aad, wrap_prologue};
use crate::relay::mailbox::item::{ItemDelivery, ItemUpload, OpenError};
use crate::relay::mailbox::pages::{
    self, LinkKey, PageId, PageMode, PageOp, PageOpKind, PageUpload, link_aad, open_link,
    parse_link_fragment, private_link_url,
};
use crate::relay::mailbox::wrap::{NOISE_K_PARAMS, WrapError};

const PROLOGUE_B: &str = "
636c617564657474652d72656c6179006d61696c626f782d7772617000763100
001968747470733a2f2f72656c61792e6578616d706c652e636f6d0190f5a800
007000800000000000000103a107bff3ce10be1d70dd18e74bc09967e4d6309b
a50d5f1ddc8664125531b82543b92ff1095511476adc8369db6ddc933665a119
78dda1404ee1066ca9559de233994c9408c928c78613979508d3f7122b8a431d
cdc792de402233a26fb142";
const WRAP_B: &str = "0faa684ed28867b97f4a6a2dee5df8ce974e76b7018e3f22a1c4cf2678570f2023216578ff4f899dcb17fb70a36f1664207ebdb05a1cb62ac2d8a49cc53e4146d460e259e404a6acb5518dc9126f9ec7";
const WRAP_C: &str = "7b0d47d93427f8311160781c7c733fd89f88970aef490d8aa0ee19a4cb8a1b149d777a97e252447372be699278a67f6caf939fd9489a2912d763b164295b8e7d8af1e584eb388a833406fb0c1e25260f";
pub(super) const NEGATIVE_WRAP_B: &str = "0000000000000000000000000000000000000000000000000000000000000000fb0214339f4ceaaea936b4dd9f788812ff6c83d5ae32e99ac429345b6dac753cb748d1ab2b9bb0c77faa0f9dbb72336d";

/// The D77 spike, kept as the first test: snow 0.10.3 runs a one-way
/// `K` handshake with our keys and reproduces both §19 wraps, and a bare
/// `read_message` opens the negative wrap (why §21.4 checks `e` first).
#[test]
fn spike_snow_one_way_k_reproduces_the_vector_wraps() {
    let a = device_a();
    let c_prologue = {
        let mut p = h(PROLOGUE_B);
        p[32 + 2 + 25 + 16 + 32..][..32].copy_from_slice(&ed(&device_c()));
        p
    };
    for (to, prologue, eph, wrap, hash) in [
        (
            device_b(),
            h(PROLOGUE_B),
            [0x22; 32],
            WRAP_B,
            "580e73cf532121729a23e1eb27011cb0f343681aab93cf7a03fd122e12b84452",
        ),
        (
            device_c(),
            c_prologue,
            [0x33; 32],
            WRAP_C,
            "3d79731f47fba6e46d5743233c517cf276b3d908cdb598bfd2c0b1962baac8a4",
        ),
    ] {
        let mut init = a
            .with_x25519_secret(|s| {
                Builder::new(NOISE_K_PARAMS.parse().unwrap())
                    .local_private_key(s)?
                    .remote_public_key(&x25519(&to))?
                    .prologue(&prologue)?
                    .fixed_ephemeral_key_for_testing_only(&eph)
                    .build_initiator()
            })
            .unwrap();
        let mut msg = [0u8; 80];
        assert_eq!(init.write_message(&CONTENT_KEY, &mut msg).unwrap(), 80);
        assert_eq!(hex::encode(msg), wrap);
        assert_eq!(hex::encode(init.get_handshake_hash()), hash);

        let mut resp = to
            .with_x25519_secret(|s| {
                Builder::new(NOISE_K_PARAMS.parse().unwrap())
                    .local_private_key(s)?
                    .remote_public_key(&x25519(&a))?
                    .prologue(&prologue)?
                    .build_responder()
            })
            .unwrap();
        let mut out = [0u8; 80];
        assert_eq!(resp.read_message(&msg, &mut out).unwrap(), 32);
        assert_eq!(out[..32], CONTENT_KEY);
        assert_eq!(hex::encode(resp.get_handshake_hash()), hash);
    }

    // snow alone accepts the all-zero ephemeral.
    let b = device_b();
    let mut resp = b
        .with_x25519_secret(|s| {
            Builder::new(NOISE_K_PARAMS.parse().unwrap())
                .local_private_key(s)?
                .remote_public_key(&x25519(&a))?
                .prologue(&h(PROLOGUE_B))?
                .build_responder()
        })
        .unwrap();
    let mut out = [0u8; 80];
    assert_eq!(
        resp.read_message(&h(NEGATIVE_WRAP_B), &mut out).unwrap(),
        32
    );
    assert_eq!(out[..32], CONTENT_KEY);
}

#[test]
fn device_c_keys_binding_and_fingerprint() {
    let c = device_c();
    let p = c.public_identity();
    assert_eq!(
        hex::encode(p.ed25519_public),
        "cd14b37f956e953194ff7fb73b3d81dcc561d61a7538094b7c3e1a643ee5f3aa"
    );
    assert_eq!(p.device_id(), "zRSzf5VulTGU_3-3Oz2B3MVh1hp1OAlLfD4aZD7l86o");
    assert_eq!(
        hex::encode(p.x25519_public),
        "605a725d2a4adfeeb1a29e17edd621c1b7593ee8cdbc44ac6c4ab6e2f805d23c"
    );
    assert_eq!(
        b64(&p.binding_signature),
        "rc9bV4tzXODkq5IkGu9t333PDeET5fsGQExgnW5e0mzOIuul9Kt1cBmIqGBlTcl9gCNPcfy5taZ3KJWuugbGBA"
    );
    assert_eq!(
        fingerprint(&p.ed25519_public),
        "18471 19525 54650 81840 12110 65973"
    );
}

#[test]
fn document_body_and_padding() {
    assert_eq!(
        hex::encode(Sha256::digest(HTML.as_bytes())),
        "024dd07b14e95feb9eceb34c961364913d9b39db113a812dea243081c5745022"
    );
    let doc = vector_body().to_bytes().unwrap();
    let want = h("
        0190f5a800007000800000000000000200000003000d5765656b6c7920726570
        6f727400154e756d6265727320666f7220746865207765656b2e020006726570
        6f727400067765656b6c79024dd07b14e95feb9eceb34c961364913d9b39db11
        3a812dea243081c57450220000005e3c21444f43545950452068746d6c3e3c68
        746d6c3e3c686561643e3c7469746c653e5765656b6c79207265706f72743c2f
        7469746c653e3c2f686561643e3c626f64793e3c703e48656c6c6f3c2f703e3c
        2f626f64793e3c2f68746d6c3e");
    assert_eq!(doc.len(), 205);
    assert_eq!(*doc, want);
    assert_eq!(DocumentBody::parse(&doc).unwrap(), vector_body());

    let padded = body::pad(&doc).unwrap();
    assert_eq!(padded.len(), 65520);
    assert_eq!(padded[..4], [0, 0, 0, 0xcd]);
    assert_eq!(padded[4..209], want[..]);
    assert!(padded[209..].iter().all(|b| *b == 0));
    assert_eq!(body::unpad(&padded).unwrap(), &want[..]);
}

#[test]
fn body_aad_ciphertext_and_hash() {
    let aad = body_aad(origin().as_str(), &item_id(), &ed(&device_a()));
    assert_eq!(
        aad,
        h("
        636c617564657474652d72656c6179006d61696c626f782d626f647900763100
        001968747470733a2f2f72656c61792e6578616d706c652e636f6d0190f5a800
        007000800000000000000103a107bff3ce10be1d70dd18e74bc09967e4d6309b
        a50d5f1ddc8664125531b8")
    );
    assert_eq!(aad.len(), 107);
    let item = vector_item();
    assert_eq!(item.ciphertext().len(), 65536);
    assert_eq!(
        hex::encode(&item.ciphertext()[..32]),
        "a5bc975b780966f1c74238026a2f173ea13130040c390df33b659d0354f27ec2"
    );
    assert_eq!(
        hex::encode(&item.ciphertext()[65520..]),
        "1997385a105e0e804c2a81f1776ea238"
    );
    assert_eq!(
        hex::encode(item.header().body_hash),
        "2a283c6792b89444e95590d3339faa168356c3beabf45755d87c4fda60555980"
    );
}

#[test]
fn header_signature_and_hash() {
    let item = vector_item();
    let want = h("
        636c617564657474652d72656c6179006d61696c626f782d6974656d00763100
        001968747470733a2f2f72656c61792e6578616d706c652e636f6d0190f5a800
        0070008000000000000001010190f5a27c3e7b1a9d2e3f4a5b6c7d8e03a107bf
        f3ce10be1d70dd18e74bc09967e4d6309ba50d5f1ddc8664125531b80000019b
        041762400000019b2823e640000100002a283c6792b89444e95590d3339faa16
        8356c3beabf45755d87c4fda6055598000022543b92ff1095511476adc8369db
        6ddc933665a11978dda1404ee1066ca9559dcd14b37f956e953194ff7fb73b3d
        81dcc561d61a7538094b7c3e1a643ee5f3aa");
    assert_eq!(item.header_bytes().len(), 242);
    assert_eq!(item.header_bytes(), want);
    assert_eq!(
        b64(item.signature()),
        "Hgjqmh7ViMb1xvrPCixCrctx4ypBvi5nyxAcDgJ5SosenoIizsMArY2Wg-BzlWkz8EwGQ7M4iWZ-WumpeSqjCw"
    );
    assert_eq!(
        hex::encode(item.header_hash()),
        "e233994c9408c928c78613979508d3f7122b8a431dcdc792de402233a26fb142"
    );
    assert_eq!(
        crate::relay::mailbox::MailboxHeader::parse(&want).unwrap(),
        *item.header()
    );
}

#[test]
fn wraps_and_prologues() {
    let item = vector_item();
    let prologue = wrap_prologue(
        origin().as_str(),
        &item_id(),
        &ed(&device_a()),
        &ed(&device_b()),
        item.header_hash(),
    );
    assert_eq!(prologue.len(), 171);
    assert_eq!(prologue, h(PROLOGUE_B));
    assert_eq!(item.wraps().len(), 2);
    assert_eq!(hex::encode(item.wraps()[0]), WRAP_B);
    assert_eq!(hex::encode(item.wraps()[1]), WRAP_C);
}

#[test]
fn recipients_open_the_vector_item() {
    let item = vector_item();
    let upload = ItemUpload::parse(&item.upload_bytes()).unwrap();
    assert_eq!(&upload.header, item.header());
    for to in [device_b(), device_c()] {
        let bytes = upload.delivery_bytes(&ed(&to)).unwrap();
        let d = ItemDelivery::parse(&bytes).unwrap();
        d.check_addressed(&origin(), &item_id(), &ed(&to)).unwrap();
        assert_eq!(d.header().sender_device_id, ed(&device_a()));
        let opened = d
            .open(&to, &origin(), &item_id(), &sender_a(), CREATED_AT + 1_000)
            .unwrap();
        assert_eq!(opened.body, vector_body());
        assert_eq!(&opened.header_hash, item.header_hash());
    }
    assert!(upload.delivery_bytes(&ed(&device_d())).is_none());
}

#[test]
fn negative_zero_ephemeral_wrap_is_rejected() {
    let item = vector_item();
    let upload = ItemUpload::parse(&item.upload_bytes()).unwrap();
    let mut bytes = upload.delivery_bytes(&ed(&device_b())).unwrap();
    let at = 4 + item.header_bytes().len() + 64;
    bytes[at..at + 80].copy_from_slice(&h(NEGATIVE_WRAP_B));
    let d = ItemDelivery::parse(&bytes).unwrap();
    let err = d
        .open(&device_b(), &origin(), &item_id(), &sender_a(), CREATED_AT)
        .unwrap_err();
    assert_eq!(err, OpenError::Wrap(WrapError::WeakEphemeralKey));
    assert_eq!(err.step(), 6);
}

const LINK_BLOB: &str = "
01777777777777777777777777e12bef0484f3ce459dc6adb9f233a63e610a07
7d063c72f32ac6d4095176c74f5491bd78af61557505858e893fb2ef5a903a1f
e5a5ee5a81cb4d0d66b142325c13f1ccd629e1a221f400f647e502e345c55de2
6f1f54b5de2a8ddfe1c4fe804681ce4ee6b8fba4e1fcb756646800";

#[test]
fn private_link_blob_and_url() {
    let page_id = PageId::from_bytes([0x44; 16]);
    assert_eq!(page_id.to_b64(), "RERERERERERERERERERERA");
    let key = LinkKey::from_bytes([0x66; 32]);
    let aad = link_aad(&page_id);
    assert_eq!(aad.len(), 46);
    assert_eq!(
        hex::encode(&aad),
        "636c617564657474652d72656c617900706167652d6c696e6b007631000144444444444444444444444444444444"
    );
    let blob = pages::seal_link_with_nonce(&key, &page_id, HTML.as_bytes(), [0x77; 12]).unwrap();
    assert_eq!(blob.len(), 123);
    assert_eq!(blob, h(LINK_BLOB));
    assert_eq!(
        hex::encode(Sha256::digest(&blob)),
        "535f13d2d7439d03832d169555ef79628c069ead5f91bf46258583e1d8b983a4"
    );
    assert_eq!(
        &**open_link(&key, &page_id, &blob).unwrap(),
        HTML.as_bytes()
    );

    let content = RelayOrigin::parse("https://pages.example.net").unwrap();
    let url = private_link_url(&content, &page_id, &key).unwrap();
    assert_eq!(
        url.as_str(),
        "https://pages.example.net/l/RERERERERERERERERERERA#v=1&k=ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY"
    );
    let fragment = url.split_once('#').unwrap().1;
    assert_eq!(
        parse_link_fragment(fragment).unwrap().as_bytes(),
        key.as_bytes()
    );
    let (pid, pkey) = pages::parse_private_link(&content, &url).unwrap();
    assert_eq!(pid, page_id);
    assert_eq!(pkey.as_bytes(), key.as_bytes());
    let other = RelayOrigin::parse("https://pages.example.org").unwrap();
    assert!(pages::parse_private_link(&other, &url).is_none());
    let public = pages::public_page_url(&content, &page_id).unwrap();
    assert_eq!(
        public.as_str(),
        "https://pages.example.net/p/RERERERERERERERERERERA"
    );
    assert!(pages::parse_private_link(&content, &public).is_none());
    let no_fragment = url.split_once('#').unwrap().0;
    assert!(pages::parse_private_link(&content, no_fragment).is_none());

    // A content origin over 255 bytes is refused (§2.2).
    let long = RelayOrigin::parse(&format!("https://{}.example", "a".repeat(250))).unwrap();
    assert!(private_link_url(&long, &page_id, &key).is_none());
    assert!(pages::public_page_url(&long, &page_id).is_none());
    let long_link = format!(
        "{}/l/{}#{}",
        long.as_str(),
        page_id.to_b64(),
        key.fragment().as_str()
    );
    assert!(pages::parse_private_link(&long, &long_link).is_none());
}

fn vector_page_op(op: PageOpKind) -> PageOp {
    let (content_size, content_hash) = PageOp::content_fields(&h(LINK_BLOB)).unwrap();
    let publish = op == PageOpKind::Publish;
    PageOp {
        op,
        relay_origin: origin().as_str().into(),
        page_id: PageId::from_bytes([0x44; 16]),
        mode: PageMode::PrivateLink,
        account_id: account(),
        device_id: ed(&device_a()),
        issued_at: if publish {
            1_765_300_300_000
        } else {
            1_765_300_360_000
        },
        revision: 1,
        expires_at: if publish { 1_765_905_100_000 } else { 0 },
        content_size: if publish { content_size } else { 0 },
        content_hash: if publish { content_hash } else { [0; 32] },
    }
}

#[test]
fn page_op_publish_and_unpublish() {
    let a = device_a();
    let cases = [
        (
            PageOpKind::Publish,
            "
            636c617564657474652d72656c617900706167652d6f70007631000100196874
            7470733a2f2f72656c61792e6578616d706c652e636f6d444444444444444444
            44444444444444020190f5a27c3e7b1a9d2e3f4a5b6c7d8e03a107bff3ce10be
            1d70dd18e74bc09967e4d6309ba50d5f1ddc8664125531b80000019b0418e8e0
            000000010000019b28256ce00000007b535f13d2d7439d03832d169555ef7962
            8c069ead5f91bf46258583e1d8b983a4",
            "HgKfQzjidJTefXLZ2VCYR_VLKpnQjw4_7I29-74Gnon570egBqfTQCx74FloXpR1DUwnn7mBnVfJO25GVQi4Cg",
            h(LINK_BLOB),
        ),
        (
            PageOpKind::Unpublish,
            "
            636c617564657474652d72656c617900706167652d6f70007631000300196874
            7470733a2f2f72656c61792e6578616d706c652e636f6d444444444444444444
            44444444444444020190f5a27c3e7b1a9d2e3f4a5b6c7d8e03a107bff3ce10be
            1d70dd18e74bc09967e4d6309ba50d5f1ddc8664125531b80000019b0419d340
            0000000100000000000000000000000000000000000000000000000000000000
            00000000000000000000000000000000",
            "4zCsAySyWkVc82piCurNjk88JXwhU-Ptb3P0aN_LMpXk1rnM_-al-8nS5v15M_fFpk1cEG735lB6TLD_cF6tCg",
            Vec::new(),
        ),
    ];
    for (kind, layout, sig, content) in cases {
        let op = vector_page_op(kind);
        let bytes = op.to_bytes();
        assert_eq!(bytes.len(), 176);
        assert_eq!(bytes, h(layout));
        assert_eq!(PageOp::parse(&bytes).unwrap(), op);
        assert_eq!(b64(&a.sign(&bytes)), sig);

        let upload = op.sign_upload(&a, &content).unwrap();
        let parsed = PageUpload::parse(&upload).unwrap();
        assert_eq!(parsed.op, op);
        assert_eq!(parsed.signature.to_vec(), b64_decode("s", sig).unwrap());
        assert_eq!(parsed.content, content);
        parsed.verify().unwrap();
    }
}
