#!/usr/bin/env python3
"""Independent generator for the phase 3 test vectors in relay/PROTOCOL.md section 19.

This is a second implementation, separate from the Rust envelope module (#1279)
and the relay (#1280, #1281), so the vectors do not just echo one codebase. It
uses only the Python standard library and the `cryptography` package:

    python3 -I relay/test/vectors/phase3_vectors.py

(checked with Python 3.12 and `cryptography` 45.0.6). If `cryptography` is not
installed, use a throwaway virtualenv rather than installing it globally.

Noise_K_25519_ChaChaPoly_BLAKE2s is implemented by hand from the Noise
specification (revision 34), on top of cryptography's X25519 and
ChaCha20Poly1305 and hashlib's BLAKE2s. Before printing anything the script
checks that implementation against the published cacophony vector for that
exact protocol name (the one snow's own test suite runs), and re-derives the
existing section 19 keys and binding signatures, so a wrong Noise or key
convention fails loudly instead of producing plausible bytes.

It also prints a negative vector, a wrap with the all-zero ephemeral, which a
recipient MUST reject with the 4.1 low-order check before Noise's read_message.

Every key and random value below is a fixed, test-only constant. None of them
is, or may ever be used as, a real secret.
"""

import base64
import hashlib
import hmac
import struct
import sys

from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey
from cryptography.hazmat.primitives.asymmetric.x25519 import (
    X25519PrivateKey,
    X25519PublicKey,
)
from cryptography.hazmat.primitives.ciphers.aead import AESGCM, ChaCha20Poly1305

# ---------------------------------------------------------------------------
# Encodings (PROTOCOL.md 2.1, 2.2)


def b64(b: bytes) -> str:
    return base64.urlsafe_b64encode(b).rstrip(b"=").decode()


def prefix(label: str) -> bytes:
    return b"claudette-relay\x00" + label.encode() + b"\x00v1\x00"


def u8(n: int) -> bytes:
    return struct.pack(">B", n)


def u16(n: int) -> bytes:
    return struct.pack(">H", n)


def u32(n: int) -> bytes:
    return struct.pack(">I", n)


def u64(n: int) -> bytes:
    return struct.pack(">Q", n)


def str16(s: str) -> bytes:
    b = s.encode("utf-8")
    return u16(len(b)) + b


def uuid(s: str) -> bytes:
    return bytes.fromhex(s.replace("-", ""))


def sha256(b: bytes) -> bytes:
    return hashlib.sha256(b).digest()


def wrapped_hex(b: bytes, width: int = 64) -> str:
    h = b.hex()
    return "\n".join(h[i : i + width] for i in range(0, len(h), width))


# ---------------------------------------------------------------------------
# Noise, revision 34, for exactly Noise_K_25519_ChaChaPoly_BLAKE2s.
# Pattern K:   -> s
#              <- s
#              ...
#              -> e, es, ss


def _hash(b: bytes) -> bytes:
    return hashlib.blake2s(b).digest()


def _hmac(key: bytes, data: bytes) -> bytes:
    return hmac.new(key, data, hashlib.blake2s).digest()


def _hkdf(ck: bytes, ikm: bytes):
    temp = _hmac(ck, ikm)
    o1 = _hmac(temp, b"\x01")
    o2 = _hmac(temp, o1 + b"\x02")
    return o1, o2


def _nonce(n: int) -> bytes:
    return b"\x00" * 4 + struct.pack("<Q", n)


def _x_pub(secret: bytes) -> bytes:
    return X25519PrivateKey.from_private_bytes(secret).public_key().public_bytes_raw()


def _dh(secret: bytes, public: bytes) -> bytes:
    return X25519PrivateKey.from_private_bytes(secret).exchange(
        X25519PublicKey.from_public_bytes(public)
    )


class _Symmetric:
    def __init__(self, protocol_name: bytes, prologue: bytes):
        if len(protocol_name) <= 32:
            self.h = protocol_name + b"\x00" * (32 - len(protocol_name))
        else:
            self.h = _hash(protocol_name)
        self.ck = self.h
        self.k = None
        self.n = 0
        self.mix_hash(prologue)

    def mix_hash(self, data: bytes) -> None:
        self.h = _hash(self.h + data)

    def mix_key(self, ikm: bytes) -> None:
        self.ck, self.k = _hkdf(self.ck, ikm)
        self.n = 0

    def encrypt_and_hash(self, pt: bytes) -> bytes:
        assert self.k is not None
        ct = ChaCha20Poly1305(self.k).encrypt(_nonce(self.n), pt, self.h)
        self.n += 1
        self.mix_hash(ct)
        return ct

    def decrypt_and_hash(self, ct: bytes) -> bytes:
        assert self.k is not None
        pt = ChaCha20Poly1305(self.k).decrypt(_nonce(self.n), ct, self.h)
        self.n += 1
        self.mix_hash(ct)
        return pt

    def split(self) -> bytes:
        c1, _c2 = _hkdf(self.ck, b"")
        return c1


NOISE_K = b"Noise_K_25519_ChaChaPoly_BLAKE2s"


def noise_k_write(prologue, s_secret, rs_pub, e_secret, payload):
    """Initiator: returns (message, handshake_hash, transport key c1)."""
    st = _Symmetric(NOISE_K, prologue)
    st.mix_hash(_x_pub(s_secret))  # pre-message -> s
    st.mix_hash(rs_pub)  # pre-message <- s
    e_pub = _x_pub(e_secret)
    st.mix_hash(e_pub)  # e
    st.mix_key(_dh(e_secret, rs_pub))  # es
    st.mix_key(_dh(s_secret, rs_pub))  # ss
    msg = e_pub + st.encrypt_and_hash(payload)
    return msg, st.h, st.split()


def noise_k_read(prologue, s_secret, rs_pub, msg):
    """Responder: s_secret is the responder's static, rs_pub the initiator's."""
    st = _Symmetric(NOISE_K, prologue)
    st.mix_hash(rs_pub)  # pre-message -> s (initiator's static)
    st.mix_hash(_x_pub(s_secret))  # pre-message <- s (own static)
    e_pub = msg[:32]
    st.mix_hash(e_pub)
    st.mix_key(_dh(s_secret, e_pub))  # es
    st.mix_key(_dh(s_secret, rs_pub))  # ss
    return st.decrypt_and_hash(msg[32:]), st.h


def check_noise_against_cacophony() -> None:
    """The cacophony vector for Noise_K_25519_ChaChaPoly_BLAKE2s, as shipped in
    snow's tests/vectors/cacophony.txt (v0.10.0). Message 0 is the handshake;
    messages 1 to 5 are one-way transport messages under the first split key."""
    v = {
        "prologue": "4a6f686e2047616c74",
        "init_static": "e61ef9919cde45dd5f82166404bd08e38bceb5dfdfded0a34c8df7ed542214d1",
        "init_ephemeral": "893e28b9dc6ca8d611ab664754b8ceb7bac5117349a4439a6b0569da977c464a",
        "resp_static": "4a3acbfdb163dec651dfa3194dece676d437029c62a408b4c5ea9114246e4893",
        "handshake_hash": "5bc4f2a41423bc4ca48bfa47151056389a9e0a19087aba0d73152239b0febb6a",
        "messages": [
            ("4c756477696720766f6e204d69736573",
             "ca35def5ae56cec33dc2036731ab14896bc4c75dbb07a61f879f8e3afa4c7944"
             "3ab57eb07c96791ebddff95c2ed2ccfe412d87270c753c0a5b5fe46164087647"),
            ("4d757272617920526f746862617264",
             "3e7b4d83fa0cca62cc0b6d202da416c0b59289e518982742851e534f1916f8"),
            ("462e20412e20486179656b",
             "d52fe3eee4de396b592afea7eb632020587aa4384200ed9bca9585"),
            ("4361726c204d656e676572",
             "51476b0e939b9901d9c265533d2845591813dcca1ce834090f977d"),
            ("4a65616e2d426170746973746520536179",
             "24848a58c0cf7be87fb648166f3ac49cb6e76d08a353d4c4836006d48bc40275f1"),
            ("457567656e2042f6686d20766f6e2042617765726b",
             "95f88b7496841fd0df89d5834b31640bddc9ca51d4b466c929a8833d263c2771d19720a5df"),
        ],
    }
    pro = bytes.fromhex(v["prologue"])
    i_s = bytes.fromhex(v["init_static"])
    i_e = bytes.fromhex(v["init_ephemeral"])
    r_s = bytes.fromhex(v["resp_static"])
    pt0, ct0 = (bytes.fromhex(x) for x in v["messages"][0])
    msg, h, c1 = noise_k_write(pro, i_s, _x_pub(r_s), i_e, pt0)
    assert msg == ct0, "Noise K handshake message differs from cacophony"
    assert h.hex() == v["handshake_hash"], "Noise K handshake hash differs"
    got, h2 = noise_k_read(pro, r_s, _x_pub(i_s), msg)
    assert got == pt0 and h2 == h, "Noise K responder read failed"
    for n, (pt, ct) in enumerate(v["messages"][1:]):
        out = ChaCha20Poly1305(c1).encrypt(_nonce(n), bytes.fromhex(pt), b"")
        assert out.hex() == ct, f"Noise K transport message {n + 1} differs"


# ---------------------------------------------------------------------------
# Test devices (PROTOCOL.md 19). C is new in phase 3.


class Device:
    def __init__(self, ed_seed: bytes, x_secret: bytes):
        self.ed = Ed25519PrivateKey.from_private_bytes(ed_seed)
        self.ed_pub = self.ed.public_key().public_bytes_raw()
        self.x_secret = x_secret
        self.x_pub = _x_pub(x_secret)

    def sign(self, msg: bytes) -> bytes:
        return self.ed.sign(msg)

    def binding_sig(self) -> bytes:
        return self.sign(prefix("x25519-binding") + self.ed_pub + self.x_pub)


A = Device(bytes(range(0x00, 0x20)), bytes(range(0x20, 0x40)))
B = Device(bytes(range(0x40, 0x60)), bytes(range(0x60, 0x80)))
C = Device(bytes(range(0x80, 0xA0)), bytes(range(0xA0, 0xC0)))


def check_existing_keys() -> None:
    assert A.ed_pub.hex() == "03a107bff3ce10be1d70dd18e74bc09967e4d6309ba50d5f1ddc8664125531b8"
    assert A.x_pub.hex() == "358072d6365880d1aeea329adf9121383851ed21a28e3b75e965d0d2cd166254"
    assert b64(A.binding_sig()) == (
        "THSQEDdmJERKvySlZOuUdqY_t7Mas2r2EnAiVX3L6GPdEdYammH2126AB5WhA3fTjCHRRJL_Wa9Qe63vKZcOAw"
    )
    assert B.ed_pub.hex() == "2543b92ff1095511476adc8369db6ddc933665a11978dda1404ee1066ca9559d"
    assert B.x_pub.hex() == "675dd574ed7789310b3d2e7681f3790b466c773b1521fecf36577958371ea52f"
    assert b64(B.binding_sig()) == (
        "IUuo1fzmaL-VxOIlFaMOQLOR_DHopGbyGdShsOb2NVJOKPfpO_OtPxwmbss5Z9ZkCXbHexhn6IZdrdy9nwupAQ"
    )


def fingerprint(ed_pub: bytes) -> str:
    h = sha256(prefix("fingerprint") + ed_pub)
    groups = [int.from_bytes(h[5 * i : 5 * i + 5], "big") % 100000 for i in range(6)]
    return " ".join(f"{g:05d}" for g in groups)


# ---------------------------------------------------------------------------
# Section 21: mailbox item

ORIGIN = "https://relay.example.com"
ACCOUNT = "0190f5a2-7c3e-7b1a-9d2e-3f4a5b6c7d8e"
MIN_BUCKET = 65536
MAX_BUCKET = 8388608
TAG = 16


def bucket_for(body_len: int) -> int:
    need = 4 + body_len + TAG
    b = MIN_BUCKET
    while b < need:
        b *= 2
    if b > MAX_BUCKET:
        raise ValueError("body too large for the largest bucket")
    return b


def document_body(share_id, version, title, description, tags, html: bytes) -> bytes:
    out = share_id + u32(version) + str16(title) + str16(description) + u8(len(tags))
    for t in tags:
        out += str16(t)
    return out + sha256(html) + u32(len(html)) + html


def pad(body: bytes) -> bytes:
    size = bucket_for(len(body))
    plain = u32(len(body)) + body
    return plain + b"\x00" * (size - TAG - len(plain))


def body_aad(item_id: bytes, sender: bytes) -> bytes:
    return prefix("mailbox-body") + str16(ORIGIN) + item_id + sender


def mailbox_header(item_id, kind, sender_account, sender_device,
                   created_at, expires_at, padded_size, body_hash, recipients):
    out = (
        prefix("mailbox-item")
        + str16(ORIGIN)
        + item_id
        + u8(kind)
        + sender_account
        + sender_device
        + u64(created_at)
        + u64(expires_at)
        + u32(padded_size)
        + body_hash
        + u16(len(recipients))
    )
    for r in recipients:
        out += r
    return out


def wrap_prologue(item_id, sender_device, recipient_device, header_hash) -> bytes:
    return (
        prefix("mailbox-wrap")
        + str16(ORIGIN)
        + item_id
        + sender_device
        + recipient_device
        + header_hash
    )


# ---------------------------------------------------------------------------
# Section 22: pages


def page_op(op, page_id, mode, account, device, issued_at, revision, expires_at,
            content_size, content_hash) -> bytes:
    return (
        prefix("page-op")
        + u8(op)
        + str16(ORIGIN)
        + page_id
        + u8(mode)
        + account
        + device
        + u64(issued_at)
        + u32(revision)
        + u64(expires_at)
        + u32(content_size)
        + content_hash
    )


LINK_VERSION = 1


def link_aad(page_id: bytes) -> bytes:
    return prefix("page-link") + u8(LINK_VERSION) + page_id


def is_low_order_x25519(pub: bytes) -> bool:
    """The 4.1 test: X25519 of a fixed non-zero scalar with `pub` is all zero.
    cryptography raises ValueError on an all-zero shared secret."""
    try:
        _dh(b"\x5a" * 32, pub)
        return False
    except ValueError:
        return True


def noise_k_read_unchecked(prologue, s_secret, rs_pub, msg):
    """A responder that, like snow's read_message, accepts an all-zero DH
    output instead of refusing it. Used only to show that the negative vector
    opens without the 4.1 check."""
    def dh0(secret, public):
        try:
            return _dh(secret, public)
        except ValueError:
            return b"\x00" * 32
    st = _Symmetric(NOISE_K, prologue)
    st.mix_hash(rs_pub)
    st.mix_hash(_x_pub(s_secret))
    e_pub = msg[:32]
    st.mix_hash(e_pub)
    st.mix_key(dh0(s_secret, e_pub))
    st.mix_key(dh0(s_secret, rs_pub))
    return st.decrypt_and_hash(msg[32:])


def noise_k_write_zero_ephemeral(prologue, s_secret, rs_pub, payload):
    """A forged wrap whose ephemeral is the all-zero point, so es is all zero.
    Only someone holding the sender's static X25519 secret can make it; it
    tests that recipients apply the 4.1 check before read_message."""
    st = _Symmetric(NOISE_K, prologue)
    st.mix_hash(_x_pub(s_secret))
    st.mix_hash(rs_pub)
    e_pub = b"\x00" * 32
    st.mix_hash(e_pub)
    st.mix_key(b"\x00" * 32)  # es with the zero point
    st.mix_key(_dh(s_secret, rs_pub))  # ss
    return e_pub + st.encrypt_and_hash(payload)


def main() -> int:
    check_noise_against_cacophony()
    check_existing_keys()
    out = []
    p = out.append

    p("# Self-checks passed: Noise K cacophony vector, section 19 keys A and B.")
    p("")
    p("## Prefix lengths")
    for label in ("mailbox-item", "mailbox-wrap", "mailbox-body", "page-op", "page-link"):
        p(f"{label}: {len(prefix(label))}")
    p("")
    p("## Device C (Ed25519 seed 0x80..0x9f, X25519 secret 0xa0..0xbf)")
    p(f"ed25519 public: {C.ed_pub.hex()}")
    p(f"device_id: {b64(C.ed_pub)}")
    p(f"x25519 public: {C.x_pub.hex()}")
    p(f"binding_sig: {b64(C.binding_sig())}")
    p(f"fingerprint: {fingerprint(C.ed_pub)}")
    p("")

    # --- mailbox item ---
    item_id = uuid("0190f5a8-0000-7000-8000-000000000001")
    share_id = uuid("0190f5a8-0000-7000-8000-000000000002")
    created_at = 1765300200000
    expires_at = created_at + 7 * 24 * 3600 * 1000
    content_key = b"\x11" * 32
    html = b"<!DOCTYPE html><html><head><title>Weekly report</title></head><body><p>Hello</p></body></html>"
    body = document_body(share_id, 3, "Weekly report", "Numbers for the week.", ["report", "weekly"], html)
    padded = pad(body)
    padded_size = len(padded) + TAG
    ciphertext = ChaCha20Poly1305(content_key).encrypt(
        b"\x00" * 12, padded, body_aad(item_id, A.ed_pub)
    )
    assert len(ciphertext) == padded_size
    body_hash = sha256(ciphertext)
    recipients = sorted([C.ed_pub, B.ed_pub])
    header = mailbox_header(item_id, 1, uuid(ACCOUNT), A.ed_pub,
                            created_at, expires_at, padded_size, body_hash, recipients)
    signature = A.sign(header)
    header_hash = sha256(header)

    p("## Mailbox item from A to B and C")
    p("item_id 0190f5a8-0000-7000-8000-000000000001, kind 1,")
    p(f"created_at {created_at}, expires_at {expires_at}")
    p("in the body: share_id 0190f5a8-0000-7000-8000-000000000002, doc_version 3")
    p(f"content_key: 32 bytes of 0x11")
    p(f"html ({len(html)} bytes): {html.decode()}")
    p(f"content_hash (SHA-256 of html): {sha256(html).hex()}")
    p(f"document body ({len(body)} bytes):")
    p(wrapped_hex(body))
    p(f"padded plaintext length: {len(padded)}; padded_size (ciphertext): {padded_size}")
    p(f"body aad ({len(body_aad(item_id, A.ed_pub))} bytes):")
    p(wrapped_hex(body_aad(item_id, A.ed_pub)))
    p(f"ciphertext first 32 bytes: {ciphertext[:32].hex()}")
    p(f"ciphertext last 16 bytes (tag): {ciphertext[-16:].hex()}")
    p(f"body_hash: {body_hash.hex()}")
    p(f"header ({len(header)} bytes):")
    p(wrapped_hex(header))
    p(f"signature: {b64(signature)}")
    p(f"header_hash: {header_hash.hex()}")
    p("")

    for dev, name, eph in ((B, "B", b"\x22" * 32), (C, "C", b"\x33" * 32)):
        pro = wrap_prologue(item_id, A.ed_pub, dev.ed_pub, header_hash)
        wrap, h, _ = noise_k_write(pro, A.x_secret, dev.x_pub, eph, content_key)
        assert len(wrap) == 80
        got, h2 = noise_k_read(pro, dev.x_secret, A.x_pub, wrap)
        assert got == content_key and h2 == h
        # A wrap read with any other prologue must fail.
        try:
            noise_k_read(wrap_prologue(item_id, A.ed_pub, dev.ed_pub, b"\x00" * 32),
                         dev.x_secret, A.x_pub, wrap)
            raise AssertionError("wrap opened under a different header hash")
        except Exception as e:  # cryptography raises InvalidTag
            if isinstance(e, AssertionError):
                raise
        p(f"## Wrap for {name} (ephemeral secret 32 bytes of 0x{eph[0]:02x})")
        p(f"prologue ({len(pro)} bytes):")
        p(wrapped_hex(pro))
        p(f"wrap (80 bytes): {wrap.hex()}")
        p(f"handshake hash: {h.hex()}")
        p("")

    # Negative vector: a wrap to B with the all-zero ephemeral.
    pro_b = wrap_prologue(item_id, A.ed_pub, B.ed_pub, header_hash)
    bad = noise_k_write_zero_ephemeral(pro_b, A.x_secret, B.x_pub, content_key)
    assert is_low_order_x25519(bad[:32])
    assert noise_k_read_unchecked(pro_b, B.x_secret, A.x_pub, bad) == content_key
    try:
        noise_k_read(pro_b, B.x_secret, A.x_pub, bad)
        raise AssertionError("checked reader accepted a zero ephemeral")
    except ValueError:
        pass
    p("## Negative: wrap to B with the all-zero ephemeral (MUST be rejected)")
    p("same prologue as the wrap to B; es = 32 zero bytes; ss and payload as above")
    p(f"wrap (80 bytes): {bad.hex()}")
    p("")

    # Opening the body again, as a recipient would.
    opened = ChaCha20Poly1305(content_key).decrypt(b"\x00" * 12, ciphertext, body_aad(item_id, A.ed_pub))
    n = struct.unpack(">I", opened[:4])[0]
    assert opened[4 : 4 + n] == body and set(opened[4 + n :]) <= {0}

    # --- pages: private link ---
    page_id = b"\x44" * 16
    link_key = b"\x66" * 32
    link_nonce = b"\x77" * 12
    link_html = html
    link_ct = AESGCM(link_key).encrypt(link_nonce, link_html, link_aad(page_id))
    blob = u8(1) + link_nonce + link_ct
    assert AESGCM(link_key).decrypt(blob[1:13], blob[13:], link_aad(page_id)) == link_html
    p("## Private link (page_id 16 bytes of 0x44, key 32 bytes of 0x66, nonce 12 bytes of 0x77)")
    p(f"page_id: {b64(page_id)}")
    p(f"aad ({len(link_aad(page_id))} bytes): {link_aad(page_id).hex()}")
    p(f"plaintext: the html above ({len(link_html)} bytes)")
    p(f"blob ({len(blob)} bytes):")
    p(wrapped_hex(blob))
    p(f"blob SHA-256: {sha256(blob).hex()}")
    p(f"link: https://pages.example.net/l/{b64(page_id)}#v=1&k={b64(link_key)}")
    p("")

    issued_at = 1765300300000
    p_expires = issued_at + 7 * 24 * 3600 * 1000
    op = page_op(1, page_id, 2, uuid(ACCOUNT), A.ed_pub, issued_at, 1, p_expires,
                 len(blob), sha256(blob))
    p(f"## Page op: publish the private link (op 1, mode 2, revision 1, issued_at {issued_at}, expires_at {p_expires})")
    p(f"page_op ({len(op)} bytes):")
    p(wrapped_hex(op))
    p(f"signature (A): {b64(A.sign(op))}")
    p("")

    un = page_op(3, page_id, 2, uuid(ACCOUNT), A.ed_pub, issued_at + 60000, 1, 0, 0, b"\x00" * 32)
    p(f"## Page op: unpublish (op 3, revision 1, issued_at {issued_at + 60000})")
    p(f"page_op ({len(un)} bytes):")
    p(wrapped_hex(un))
    p(f"signature (A): {b64(A.sign(un))}")

    print("\n".join(out))
    return 0


if __name__ == "__main__":
    sys.exit(main())
