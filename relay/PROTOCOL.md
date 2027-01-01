# Claudette relay protocol, version 1

Status: **v1, amended to match phases 0 to 2 as built** (issue #1115, tracking #1111). [Section 20](#20-changelog) lists every amendment since the first draft. This is the contract that the Phoenix relay in `relay/`, the Rust clients (desktop app, `claudette-server`, CLI) and the mobile app are built against. When code and this document disagree, the document wins until it is amended by a reviewed PR.

Sections marked **(phase 2)**, **(phase 3)** or **(phase 4)** describe later work. They are specified here so that v1 leaves room for them. The relay side of phase 2 (section 12) is built; its clients are not yet. Phase 3 (sections 21 and 22: the mailbox and pages) is specified ahead of its code (#1278); the relay, envelope and client issues (#1279 to #1283) build against it. Implementations of phase 1 may skip them, but must not reuse their names for something else.

The key words MUST, MUST NOT, SHOULD and MAY are used as in RFC 2119.

## Contents

1. [Overview](#1-overview)
2. [Conventions and encodings](#2-conventions-and-encodings)
3. [Versioning and capability handshake](#3-versioning-and-capability-handshake)
4. [Device keys](#4-device-keys)
5. [Accounts and sign-in](#5-accounts-and-sign-in)
6. [Device log: enrolment, revocation and verification](#6-device-log-enrolment-revocation-and-verification)
7. [Realtime control (Phoenix Channels)](#7-realtime-control-phoenix-channels)
8. [Connect sequence](#8-connect-sequence)
9. [Blind pipe](#9-blind-pipe)
10. [End-to-end session inside the pipe (Noise)](#10-end-to-end-session-inside-the-pipe-noise)
11. [Direct upgrade and logical sessions](#11-direct-upgrade-and-logical-sessions)
12. [Teams and invites (phase 2)](#12-teams-and-invites-phase-2)
13. [Push wake (phase 4)](#13-push-wake-phase-4)
14. [iroh (phase 4, optional)](#14-iroh-phase-4-optional)
15. [Limits, timeouts and rate limits](#15-limits-timeouts-and-rate-limits)
16. [Error codes](#16-error-codes)
17. [Threat model](#17-threat-model)
18. [Libraries](#18-libraries)
19. [Test vectors](#19-test-vectors)
20. [Changelog](#20-changelog)
21. [Mailbox (phase 3)](#21-mailbox-phase-3)
22. [Pages (phase 3)](#22-pages-phase-3)

---

## 1. Overview

The relay is an optional, self-hosted service. With no relay configured Claudette behaves exactly as it does without this document: direct WSS, mDNS and QR pairing are unchanged (B13).

The relay provides:

| Part | Transport | What it does |
|---|---|---|
| Discovery | `GET /.well-known/claudette-relay` | Protocol versions, feature flags, limits. |
| Accounts | HTTPS JSON, `/api/v1/...` | Invite-code and OIDC sign-in, tokens, enrolment redemption. |
| Control | Phoenix Channels, `/socket/v1/websocket` | Own-device presence, device log distribution, enrolment approval, connect signalling. |
| Blind pipe | Plain binary WebSocket, `/pipe/v1` | Pairs two authenticated sockets and forwards opaque binary frames. |
| Mailbox (phase 3) | HTTPS binary, `/api/v1/mailbox/...` | Stores end-to-end encrypted document versions for a set of devices until they fetch them (21). |
| Pages (phase 3) | HTTPS on a separate content origin; `/api/v1/pages` | Public pages and encrypted private links at unguessable addresses (22). |

A relayed session runs like this. A guest device sends a connect request, signed with its device key, to a host device. The relay delivers it. The host checks the guest's identity and role and answers. The relay issues one pipe ticket to each side. Both sides open the pipe and run a Noise `KK` handshake between their device keys. The existing Claudette JSON-RPC envelope then flows inside Noise. If the host has a direct WSS listener, it sends its addresses and a one-time upgrade token inside the encrypted session. The guest moves the session to the first address that answers, and the pipe closes.

The relay never sees RPC content, never enforces roles (B12), and cannot impersonate a device without being detected (see [section 17](#17-threat-model)).

## 2. Conventions and encodings

### 2.1 Byte strings in JSON

- **Keys, signatures, hashes, nonces, tokens and canonical records** are encoded as **base64url without padding** (RFC 4648 section 5). This is the encoding `claudette-server` already uses for tokens (`src-server/src/auth.rs`, `URL_SAFE_NO_PAD`). A 32-byte value is 43 characters, and a 64-byte value is 86. Decoders MUST reject padding, characters outside the base64url alphabet, and non-canonical trailing bits. They MUST also reject a decoded length that differs from the field's fixed length.
- **The TLS certificate fingerprint** keeps its existing format: lowercase hex SHA-256 of the DER certificate, 64 characters (`src/transport/ws.rs`, `FingerprintCapturingVerifier`). Inside signed structures it appears as its 32 raw bytes.
- **16-byte identifiers** are carried in JSON as lowercase hyphenated UUID strings (`0190f5a2-7c3e-7b1a-9d2e-3f4a5b6c7d8e`). This covers `account_id`, `team_id`, `request_id`, `session_id`, `pipe_id`, `enrolment_id`, `ticket_id`, `invite_id`, and in phase 3 `item_id` and `share_id`. In signed structures they appear as the 16 bytes of the UUID in network order. The relay generates account, team, pipe, enrolment and ticket ids. Clients generate `request_id`. The inviter's device generates `invite_id` and signs it inside the invite record (12.3). The host generates `session_id`. The sending device generates `item_id` and `share_id` (21.1). Client-generated ids MUST be UUIDv4 or UUIDv7 drawn from a CSPRNG (at least 122 random bits for v4, at least 74 for v7).
- **A device id** is the device's Ed25519 public key, base64url without padding (43 characters). It is safe in Phoenix topic names and URLs.
- **A page id** (phase 3) is 16 random bytes generated by the publishing device, base64url without padding (22 characters). It is not a UUID, and it is a secret (22.1).

### 2.2 Canonical signed structures

Every signed or hashed structure is a **fixed binary layout**, never JSON. JSON is never canonicalized for signing. Each layout starts with a domain-separation prefix:

```
prefix(label) = "claudette-relay" 0x00 label 0x00 "v1" 0x00
```

The prefix is ASCII with NUL separators. For example, `prefix("x25519-binding")` is the 34 bytes `636c617564657474652d72656c6179 00 7832353531392d62696e64696e67 00 7631 00`.

Field encodings inside layouts:

| Notation | Encoding |
|---|---|
| `u8`, `u16`, `u32`, `u64` | Unsigned integer, big-endian. (`u32` is used only by the phase 3 layouts.) |
| `bytes[n]` | Exactly `n` raw bytes. |
| `str16` | `u16` byte length, then that many UTF-8 bytes. No NUL terminator. The maximum is given per field. |
| `uuid` | `bytes[16]`. |
| `ts_ms` | `u64` milliseconds since the Unix epoch, UTC. |

Each label is used for exactly one layout:

| Label | Prefix length | Used for | Section |
|---|---|---|---|
| `x25519-binding` | 34 | Ed25519 signature binding the X25519 key | 4.2 |
| `fingerprint` | 31 | Hash input for the human fingerprint | 4.3 |
| `device-record` | 33 | Device log entries (add, revoke) | 6.2 |
| `socket-auth` | 31 | Control socket authentication | 7.2 |
| `connect-request` | 35 | Guest's connect request | 8.2 |
| `connect-response` | 36 | Host's accept or deny | 8.3 |
| `noise-prologue` | 34 | Noise prologue | 10.2 |
| `direct-upgrade` | 34 | Direct WSS upgrade proof | 11.2 |
| `team-invite` | 31 | Team invite record (phase 2) | 12.3 |
| `iroh-binding` | 32 | iroh EndpointId binding (phase 4) | 14.2 |
| `token-op` | 28 | Device-signed token issue and revoke-all | 5.4 |
| `enrol-request` | 33 | New device's signed enrolment request | 6.4 |
| `mailbox-item` | 32 | Mailbox item header (phase 3) | 21.2 |
| `mailbox-body` | 32 | Associated data of a mailbox body (phase 3) | 21.2 |
| `mailbox-wrap` | 32 | Noise `K` prologue of a mailbox key wrap (phase 3) | 21.4 |
| `page-op` | 27 | Publish, republish and unpublish of a page (phase 3) | 22.5 |
| `page-link` | 29 | Associated data of a private-link blob (phase 3) | 22.4 |

In the phase 3 layouts (21, 22), `relay_origin` is at most 255 bytes; a parser rejects a longer one.

A new protocol version that changes any layout MUST use `v2` in the prefix, so a v1 signature can never verify as v2.

### 2.3 Signatures

All signatures are Ed25519 (RFC 8032, pure Ed25519, no prehash, no context string), 64 bytes. Clients MUST use strict verification, `ed25519_dalek::VerifyingKey::verify_strict`, which rejects small-order keys, small-order `R` and non-canonical `s`. The relay verifies every signature it stores or forwards, to keep junk out, with Erlang `:crypto.verify(:eddsa, :none, msg, sig, [pub, :ed25519])` after applying the weak-key checks in [section 4.1](#41-keys). The exact `Key` list form of that call is not stated verbatim in the OTP docs; the relay's tests against the vectors in section 19 (`vectors_test.exs`) confirm it. That check may accept a few edge-case signatures that `verify_strict` rejects. This is harmless, because clients MUST NOT trust the relay's check and MUST verify everything again themselves.

### 2.4 Relay origin

`relay_origin` is the relay's canonical origin: the lowercase scheme, `://`, the lowercase host, then `:port` only when the port is not the scheme's default (443 for `https`, 80 for `http`), with no path and no trailing slash. Examples: `https://relay.example.com`, `https://10.0.0.5:4443`, `http://localhost:4000`. A plain `http://` origin is allowed only when the relay runs on localhost for development, and clients MUST show it as insecure. The relay takes its origin from `RELAY_ORIGIN` when set, otherwise `https://` + `PHX_HOST`. Operators set `RELAY_ORIGIN` when the public URL has a port or differs from `PHX_HOST`. Clients build the origin from the URL the user configured, normalised by these rules. Signed structures include the origin so a signature made for one relay cannot be replayed against another.

### 2.5 Clocks

Timestamps from clients are checked against the verifier's clock with an allowed skew of **±120 seconds** unless a section says otherwise. A client whose clock is off by more than that gets `clock_skew` errors and MUST show them to the user as such.

## 3. Versioning and capability handshake

### 3.1 Discovery document

```
GET /.well-known/claudette-relay
```

No authentication. The response is `200`, `Content-Type: application/json`, `Cache-Control: max-age=300`:

```json
{
  "protocol": "claudette-relay",
  "versions": [1],
  "server_version": "0.1.0",
  "features": {
    "pipe": true,
    "direct_wss": true,
    "iroh": false,
    "push": false,
    "teams": false,
    "oidc": true,
    "invite_codes": true,
    "mailbox": false,
    "pages": false
  },
  "limits": {
    "pipe_max_bytes": 1073741824,
    "pipe_max_seconds": 14400,
    "pipe_frame_max_bytes": 65535,
    "account_daily_pipe_bytes": 10737418240,
    "mailbox_item_max_bytes": 8388608,
    "mailbox_max_recipients": 256,
    "mailbox_max_expiry_seconds": 2592000,
    "mailbox_account_stored_bytes": 268435456,
    "mailbox_pending_per_device": 500,
    "page_max_bytes": 8388608,
    "page_max_expiry_seconds": 2592000,
    "account_live_pages": 100,
    "account_page_bytes": 268435456
  }
}
```

| Field | Type | Meaning |
|---|---|---|
| `protocol` | string | Always `"claudette-relay"`. A client MUST refuse any other value. |
| `versions` | integer array, ascending | Protocol versions the relay serves. Version `n` is served under `/api/v{n}`, `/socket/v{n}` and `/pipe/v{n}`. |
| `server_version` | string | The relay's release version (its own release-please line, B2). Informational only. |
| `features` | object of booleans | See 3.2. A missing key means `false`. Unknown keys are ignored. |
| `limits` | object of integers | Limits in bytes, seconds or counts. Pipe byte limits are metered with a per-frame overhead (9.2). The defaults are shown above. A missing key means the default in [section 15](#15-limits-timeouts-and-rate-limits). `pipe_frame_max_bytes` is **fixed** at 65535, the Noise message maximum, and is listed for information only. The others are operator-configurable. |

When a feature that has its own settings is on, the document gains an object of the same name next to `features`. For example, `"oidc": {"display_name": "Acme SSO"}` (5.3), `"push": {"platforms": ["apns", "fcm"]}` (13.1), `"iroh": {"relay_url": "https://iroh.example.com"}` (14.1) and `"pages": {"content_origin": "https://pages.example.net"}` (22.2). Clients ignore unknown top-level keys.

### 3.2 Feature flags and degradation

| Flag | When `false`, the client... |
|---|---|
| `pipe` | Cannot open remote sessions through this relay. It still shows sign-in, own-device presence and enrolment. |
| `direct_wss` | Does not attempt the direct upgrade (section 11) and stays on the pipe. Advisory: the relay never sees candidates, so this is the operator's recommendation, for example for networks where direct paths are never reachable. |
| `iroh` | Never offers or accepts iroh candidates (section 14). |
| `push` | Hides push registration and asks for no wakes. Offline devices are shown as offline. |
| `teams` | Hides teams, team presence and invites. Only own devices are visible. |
| `oidc` | Hides the "Sign in with SSO" option. |
| `mailbox` (phase 3) | Hides sharing a document with people or other devices, and never fetches items. Received copies already stored stay readable. |
| `pages` (phase 3) | Hides public pages and private links. Off by default (22). Also treated as off when discovery has no valid `pages.content_origin` (22.2). Pages already published stay listed locally but cannot be republished or unpublished until it is on again. |
| `invite_codes` | Hides the invite-code field. If both `oidc` and `invite_codes` are `false`, new accounts cannot be created; existing devices keep working, and new devices can still join by enrolment ticket. |

An HTTP endpoint or Channels event that belongs to a feature switched off here returns `404 feature_disabled` (HTTP), or the error `feature_disabled` (Channels). `oidc` and `push` are reported `true` only when they are switched on **and** configured: `push` needs APNs or FCM credentials from the operator (13.1).

### 3.3 Version selection and compatibility window

- A client picks the highest version present both in `versions` and in its own supported set. If there is none, it shows "This relay is not compatible with this version of Claudette" and disables relay features. Nothing else changes (B13).
- **Additive changes** keep the version number: new optional JSON fields, new events, new error codes, new feature flags, new top-level discovery keys. Receivers MUST ignore unknown JSON fields and unknown Channels events. They MUST treat an unknown error code as a generic failure.
- **Breaking changes** need a new version: a changed binary layout, a removed or renamed field or event, changed semantics. The new version uses new paths and new domain-separation prefixes.
- **Window:** a relay MUST keep serving protocol version `n` for at least **12 months** after the first relay release that serves `n+1`. Client releases MUST keep support for `n` over the same 12 months, so that any client released in the last year works with any relay released in the last year. The CI skew job (B4) runs the current client against the last released relay.
- Clients re-fetch the discovery document at startup when a relay is configured, on every socket reconnect after a failure, and when a request fails with `unsupported_version`.

## 4. Device keys

### 4.1 Keys

Each install has one device identity (B11), created lazily when the user first enables a relay, and stored only in the OS keychain (implemented in `src/device_identity/`, issue #1114):

| Key | Algorithm | Public part on the wire |
|---|---|---|
| Signing key | Ed25519 | `device_id`, 32 bytes as base64url (43 characters) |
| Key-agreement key | X25519 | `x25519_pub`, 32 bytes as base64url |

The X25519 key is used only as a Noise static key: in the `KK` session of section 10 and, phase 3, as the sender's and the recipient's static key in the one-way `K` mailbox wraps of 21.4. The two uses have different Noise protocol names, which start Noise's handshake hash and chaining key and so feed every key it derives, and different prologue prefixes, so a message of one can never be taken for the other. The Ed25519 key signs everything else. The two keys MUST be generated independently. X25519 is not derived from the Ed25519 key.

Every client verifier MUST reject:

- An Ed25519 public key that is small-order (`VerifyingKey::is_weak()`).
- An X25519 public key that is **non-contributory**: X25519 of a fixed non-zero test scalar with that key gives the all-zero output. In `x25519-dalek`, that means `SharedSecret::was_contributory()` returns `false`. This covers all zeros and every low-order point. #1114 implements this check in its binding verification.

Clients reject such keys when they verify a record, not only at the Noise handshake. The relay applies the same two checks (Ed25519 small-order: decompress and test whether multiplying by the cofactor 8 gives the identity; X25519: the all-zero-output test) with whatever primitive the relay issue chooses. Clients do not rely on the relay doing so.

**What counts as one install.** On the desktop and `claudette-server`, an install is a data directory: the keychain item is named `relay-device-identity:<16 hex>`, from a hash of the canonical data directory path, so a dev or cloned instance never shares a key with another (D32). Moving the data directory therefore gives a new device (D34). On iOS the container path can change across app updates, so the item is named `relay-device-identity:install-<32 hex>` instead, from a random install id kept in the app's own relay database (D60). Updates keep the id. An uninstall removes it while the keychain item survives, so a reinstall makes a new key; reusing the old one would be refused by rule 7 of 6.3. The old key stays listed in the account until another device revokes it. iOS items use `AfterFirstUnlockThisDeviceOnly`, so they are never restored from a backup onto another phone. Platforms without a supported keychain (Android, for now) have no relay identity and no file fallback (B11).

### 4.2 X25519 binding signature

The Ed25519 key signs the X25519 public key over exactly 98 bytes:

```
binding_msg = prefix("x25519-binding")   bytes[34]
            || ed25519_pub                bytes[32]
            || x25519_pub                 bytes[32]
binding_sig = Ed25519-Sign(ed25519_secret, binding_msg)     bytes[64]
```

Wherever a device's keys are published (device log records, enrolment requests), `binding_sig` travels with them. A verifier MUST check it before it uses `x25519_pub` for anything. This layout is the one implemented in #1114.

### 4.3 Fingerprint

A short human fingerprint for comparing a device out of band:

```
H = SHA-256( prefix("fingerprint") || ed25519_pub )        prefix is 31 bytes
for i in 0..6:
    g_i = (big-endian u40 of H[5i .. 5i+5]) mod 100000
fingerprint = format("%05d %05d %05d %05d %05d %05d", g_0 .. g_5)
```

The result is six groups of five decimal digits, about 99.7 bits, for example `80550 84038 13966 57820 24000 48639`. In a URL fragment it is written without spaces (30 digits, `fp=805508403813966578202400048639`).

The **account fingerprint** is the fingerprint of the account's root device: the subject of device log entry `seq = 0` (section 6). It names the account and stays the same when devices are added or revoked.

### 4.4 Key lifetime

Device keys are never rotated in place. A new key is a new device: it is enrolled with a new add record, and the old device is revoked. This keeps every published key covered by exactly one signed add record.

## 5. Accounts and sign-in

### 5.1 Accounts and tokens

An **account** is a relay-side record: `account_id` (UUID), `display_name` (1 to 64 UTF-8 bytes, chosen by the user and not authenticated), an optional OIDC link (`iss`, `sub`), and the account's device log (section 6).

Tokens are **opaque** random strings, not `Phoenix.Token`. The relay stores only `SHA-256(token)`, so it can revoke a token immediately and a database leak does not leak usable tokens. `Phoenix.Token` is stateless, so revoking it would need a server-side lookup anyway, and an opaque token makes that lookup the only check.

| Token | Format | Lifetime | Use |
|---|---|---|---|
| Access token | `cra_` + base64url(32 random bytes) (47 characters) | 1 hour | `Authorization: Bearer` on `/api/v1`. Control-socket auth token (7.2). |
| Refresh token | `crr_` + base64url(32 random bytes) | 60 days from issue, renewed on each rotation | `POST /api/v1/tokens/refresh` only. |

The prefixes let secret scanners recognise leaked tokens. Clients treat tokens as opaque. They store them in the OS keychain next to the device identity, never in SQLite, settings or logs.

Every token pair is bound to an `account_id` and, once the device is enrolled, to a `device_id`. A pair issued before enrolment (5.2, 5.3) is **pre-enrolment**. It may call only `GET /api/v1/account`, `POST /api/v1/devices/root`, `POST /api/v1/enrolments`, `POST /api/v1/tokens/refresh` and `POST /api/v1/tokens/revoke` with `this_device`. The control socket rejects it. (`POST /api/v1/enrolments/poll` and `/enrolments/redeem` take no token; the poll is authorised by its `poll_secret`.) When the device is enrolled, the relay rebinds the pair to the new `device_id`, in the transaction that appends the device, together with the pair of every other sign-in enrolment (6.4) it still holds for that device.

**Token responses.** Every endpoint that issues tokens returns this object (named `tokens` below):

```json
{
  "account_id": "0190f5a2-7c3e-7b1a-9d2e-3f4a5b6c7d8e",
  "device_id": null,
  "access_token": "cra_9h4N1y2Q8m6Jw0xLkQyQ1cXH3pYb4R8tVZr0n6c2aQo",
  "access_expires_in": 3600,
  "refresh_token": "crr_K2mH8dT0q1zW7yP3vXc9bN4aL6sE5rU1oI8uY2tR0wQ",
  "refresh_expires_in": 5184000
}
```

The token values here and throughout this document are illustrative.

**Refresh** rotates the pair:

```
POST /api/v1/tokens/refresh
{"refresh_token": "crr_..."}
→ 200 tokens
```

The old refresh token is consumed. Presenting a consumed refresh token again is treated as theft: the relay revokes every token in that refresh family (all pairs descended from the same sign-in), closes that device's control sockets with WebSocket close code `4010` and reason `token_revoked`, and returns `401 refresh_reused`. Two refreshes sent concurrently with the same refresh token count as reuse (D38). There is no grace window. Clients MUST therefore serialize refreshes: at most one refresh in flight per device, with every caller waiting for its result. A client that gets `401` on refresh MUST discard its tokens. An **enrolled** device then gets fresh tokens with its device key (5.4). It never needs to sign in again or re-enrol. A device that is not yet enrolled signs in again.

**Revocation of this device's tokens** needs only the access token:

```
POST /api/v1/tokens/revoke
Authorization: Bearer cra_...
{"scope": "this_device"}
→ 200 {"revoked": 2}
```

**Revoking every device's tokens** (`"scope": "all_devices"`) additionally needs a device signature (5.4, op 2), so a stolen access token alone cannot log every device out:

```
POST /api/v1/tokens/revoke
Authorization: Bearer cra_...            (device-bound)
{"scope": "all_devices", "nonce": "<from /tokens/nonce>", "signature": "<b64url over token_op, op = 2>"}
→ 200 {"revoked": 7}
→ 403 signature_invalid | nonce_invalid    (a missing nonce or signature is 403 nonce_invalid)
```

The requesting device's own tokens are revoked too. It gets new ones through 5.4.

Revoking a device in the device log (6.5) also revokes every token bound to that device. **Every** revocation, whether by this endpoint, refresh reuse, a revoke record or recovery, closes the affected control sockets with close code `4010`, reason `token_revoked`. No token outlives its device: the relay re-checks that the device is active, in the same transaction, whenever it issues tokens. It also re-checks when a token is **used**, so a revoke whose clean-up failed still holds: a bearer token whose device is not active is refused with `401 token_revoked` (the mailbox answers `403 device_revoked`, 21.6), a join or a `device:` event on a control socket still open is answered `device_revoked` and the socket is closed with `4010`, and a pipe ticket of such a device closes the pipe with `4010`; the second end to arrive has both devices checked. A control socket that only listens is re-checked every 5 minutes, give or take a minute, and closed with `4010` if its device is no longer active; until then it may still receive pushes. A re-check that cannot run (the relay's database is unavailable) changes nothing and is tried again at the next one. One case still depends on the clean-up alone: a pipe already paired runs until its caps (9.3).

### 5.2 Invite-code sign-in

The operator creates invite codes with `mix relay.invite.create`, or `bin/invite` (`bin/invite.bat`) in a release. Both take `--uses <n>`, `--expires-in 7d|12h|30m|<seconds>` and `--recover <account_id>`, and print the code. A code is 16 characters of Crockford base32 (80 bits), shown grouped `XXXX-XXXX-XXXX-XXXX`.

**Code canonicalisation** applies to invite codes and enrolment codes alike. Before a client sends a code or hashes it:

1. Remove hyphens and all whitespace.
2. Upper-case the result.
3. Map `O` to `0`, and `I` and `L` to `1`.
4. Drop `U`. Crockford base32 never emits it.

The client sends the canonical form, and the relay canonicalises again on receipt. Every hash of a code (6.4 `ticket_hash`, the relay's stored hashes) is over the canonical ASCII form. A code has a use count (default 1) and an expiry (default 7 days).

```
POST /api/v1/login/invite
{"code": "7K3M9Q2XJ4PRAV8W", "display_name": "Sean"}
→ 200 {"tokens": {...pre-enrolment tokens...}, "account": {"account_id": "...", "display_name": "Sean", "created": true}}
→ 400 invalid_invite | 410 invite_expired | 429 rate_limited
```

Each successful redeem creates a **new account**. An invite code never signs into an existing account. Existing accounts gain devices by enrolment (6.3, 6.4) or OIDC (5.3).

**Recovery codes.** An operator can create an invite bound to an existing account, for a user who has lost every device (`mix relay.invite.create --recover <account_id>`). Redeeming it returns pre-enrolment tokens for that account and **starts a new device log** (a new root, `seq = 0`). At the same moment, the relay:

- archives the old log (it is no longer served);
- treats every device in the old log as revoked;
- revokes all of the account's tokens except the new pre-enrolment pair;
- pushes `device_revoked` to those devices, then closes their control sockets (close code `4010`, reason `token_revoked`, as for every revocation in 5.1) and their pipes (close code `4010`, reason `revoked`, 9.3).

Every peer that pinned the old root sees an identity change (6.7) and refuses until the user verifies the new fingerprint. Recovery is deliberately loud.

### 5.3 OIDC sign-in (browser flow, app polls)

The relay is the OIDC **relying party**: a confidential client using the authorization code flow with PKCE `S256` (RFC 7636) and a `nonce` (OIDC Core 1.0). The operator configures issuer, client id and client secret. The app never handles OIDC tokens and needs no custom URL scheme. It opens a relay URL in the system browser and polls for the result with a secret it never shows.

**Step 1.** The app starts a login:

```
POST /api/v1/login/oidc
{"device_name": "Studio Mac"}
→ 200 {
  "login_id": "0190f5a4-1b2c-7d3e-8f40-516273849abc",
  "poll_secret": "Qm9sbC1zZWNyZXQtZXhhbXBsZS0zMi1ieXRlcy1oZXI",
  "browser_url": "https://relay.example.com/login/oidc/0190f5a4-1b2c-7d3e-8f40-516273849abc",
  "user_code": "482-913",
  "expires_in": 600,
  "interval": 2
}
```

`poll_secret` is 32 random bytes, base64url. The relay stores only its SHA-256. `user_code` is six random decimal digits.

**Step 2.** The app opens `browser_url` and shows `user_code`. The **first** `GET` of `browser_url` binds the login to that browser. Every later load of the same URL, from any browser, gets a `410` page saying "This sign-in link was already opened". On that first load, the relay page:

1. Generates `state` (32 random bytes), `nonce` (32 random bytes) and a PKCE `code_verifier` (32 random bytes, base64url, 43 characters, within RFC 7636's 43 to 128 limit). It stores them server-side against `login_id`, and sets `state` in a `SameSite=Lax`, `HttpOnly`, `Secure` cookie scoped to `/login/oidc`.
2. Redirects to the issuer's authorization endpoint (from its discovery document) with `response_type=code`, `scope=openid profile email`, `client_id`, `redirect_uri=<relay_origin>/login/oidc/callback`, `state`, `nonce`, `code_challenge=BASE64URL(SHA256(ASCII(code_verifier)))` and `code_challenge_method=S256`.

**Step 3.** On `GET /login/oidc/callback?code=...&state=...`, the relay:

1. Checks that `state` matches both the stored value and the cookie, and that the login is unexpired and unused. The login becomes used whatever the outcome.
2. Exchanges `code` at the token endpoint with `code_verifier` and client authentication.
3. Validates the ID token as in OIDC Core section 3.1.3.7: signature against the issuer's JWKS, `iss` exactly equal to the configured issuer, `aud` containing `client_id`, `azp` equal to `client_id` when present, `exp` in the future, `iat` within 5 minutes, and `nonce` equal to the stored nonce.
4. Shows a confirmation page: "Sign in to Claudette on **Studio Mac**? Check that this code matches the one in the app: **482-913**", with **Approve** and **Cancel** buttons. The approve form carries a CSRF token. This step defeats a phishing pattern in which an attacker starts a login and sends the victim the `browser_url`.
5. On approve, finds or creates the account linked to (`iss`, `sub`). A new account takes `display_name` from the `name` claim, else `preferred_username`, else `email`, truncated to 64 bytes. The relay then marks the login `complete`.

**Step 4.** The app polls every `interval` seconds:

```
POST /api/v1/login/poll
{"login_id": "0190f5a4-...", "poll_secret": "Qm9s..."}
→ 200 {"status": "pending"}
→ 200 {"status": "complete", "tokens": {...pre-enrolment...}, "account": {"account_id": "...", "display_name": "...", "created": false}}
→ 200 {"status": "denied"}             // the user pressed Cancel, or the IdP returned an error
→ 410 login_expired
→ 429 slow_down                        // the app polled faster than interval; add 5 s to it
```

A `complete` result is returned exactly once. After that, the login is deleted.

OIDC sign-in **always** returns pre-enrolment tokens. If the account's log is empty, the app posts its root (6.4). Otherwise it sends an enrolment request (6.4): the OIDC sign-in proves the person, and an enrolled device must still approve the new key. A device that is **already enrolled** and has lost its tokens never uses OIDC for that. It uses 5.4.

### 5.4 Device-signed token operations

An active device can always get fresh device-bound tokens with its device key alone. This covers lost or expired refresh tokens, a refresh family revoked for reuse, and a restored keychain. The same signature format authorises revoking every device's tokens (5.1).

```
POST /api/v1/tokens/nonce
{"account_id": "0190f5a2-7c3e-7b1a-9d2e-3f4a5b6c7d8e", "device_id": "JUO5L_EJVRFHatyDadtt3JM2ZaEZeN2hQE7hBmypVZ0"}
→ 200 {"nonce": "u7u7u7u7u7u7u7u7u7u7u7u7u7u7u7u7u7u7u7u7u7s", "expires_in": 60}
```

No token is needed. The nonce is 32 random bytes, single use, valid for 60 s, and bound to (`account_id`, `device_id`). The relay keeps at most **4** outstanding nonces per (`account_id`, `device_id`) and evicts the oldest when a fifth is issued. Requesting nonces therefore never uses up the device's budget, and a flood can only displace other nonces, which the real device re-requests. The relay answers with a nonce even for an unknown or inactive device, so this endpoint does not reveal which devices exist. The later call then fails.

```
token_op = prefix("token-op")   bytes[28]
         || op                  u8         1 = issue tokens, 2 = revoke all devices' tokens
         || relay_origin        str16
         || nonce               bytes[32]
         || account_id          uuid
         || device_id           bytes[32]
signature = Ed25519-Sign(device_secret, token_op)
```

```
POST /api/v1/tokens/device
{"account_id": "0190f5a2-...", "device_id": "JUO5...", "nonce": "u7u7...", "signature": "<b64url over token_op, op = 1>"}
→ 200 tokens                            (device-bound, a new refresh family)
→ 403 device_revoked | nonce_invalid | signature_invalid
→ 429 rate_limited
```

The relay consumes the nonce first. It then checks that the device is active in the account's current log, and verifies the signature over `token_op` built with its own origin. Issuing tokens this way revokes every other refresh family bound to that device, on the assumption that the old tokens were lost. Rate limits:

- `/tokens/nonce`: per IP only (30 per hour).
- `/tokens/device`: per IP (30 per hour), plus a per-device limit (10 per hour) that counts **only calls whose signature verifies**. An attacker who knows a public `device_id` cannot use up the real device's budget.

A client does not repeat a refused request without bound: `signature_invalid` and `nonce_invalid` count towards the slow retry of 7.2.

## 6. Device log: enrolment, revocation and verification

### 6.1 Model

Each account has one **device log**: an append-only, hash-chained list of signed records. Entry `seq = 0` is the root device's self-signed add record. Every later entry is signed by a device that is **active** at that point (added and not yet revoked). The relay stores and serves the log but cannot write to it: every entry needs a device signature.

### 6.2 Record layout

```
record = prefix("device-record")     bytes[33]
       || record_type                u8         1 = add, 2 = revoke
       || account_id                 uuid
       || seq                        u64        0, 1, 2, ...
       || prev_hash                  bytes[32]  32 zero bytes when seq = 0
       || created_at                 ts_ms      signer's clock; informational, not checked for skew
       || signer_device_id           bytes[32]  Ed25519 public key of the signer
       || subject_device_id          bytes[32]  Ed25519 public key of the device added or revoked
       || body

body (add)    = x25519_pub           bytes[32]
              || binding_sig         bytes[64]  section 4.2, by subject_device_id
              || device_kind         u8         1 = desktop, 2 = mobile, 3 = server
              || name                str16      1 to 64 bytes of UTF-8

body (revoke) = reason               u8         1 = retired, 2 = lost, 3 = compromised

signature  = Ed25519-Sign(signer_secret, record)
entry_hash = SHA-256(record || signature)
```

The common header is 162 bytes. An add record is 261 bytes plus the name's byte length (271 for `Studio Mac`). A revoke record is 163 bytes.

On the wire an entry is:

```json
{"seq": 0, "record": "<base64url of record>", "signature": "<base64url, 86 chars>"}
```

`seq` repeats the value inside `record` for convenience. Clients MUST parse every field from `record` and MUST reject an entry whose JSON `seq` differs from its parsed `seq`. The relay MAY add convenience fields (`"name"`, `"device_kind"`, `"revoked"`), and clients MUST ignore them.

### 6.3 Validation rules

A client validates a log from `seq = 0` (or from its stored head, 6.6) by checking every entry:

1. The record parses exactly: the right prefix, a known `record_type`, no trailing bytes, and `name` valid UTF-8 within limits.
2. `account_id` equals the account being verified, and `seq` equals the entry's index.
3. `prev_hash` is 32 zero bytes for `seq = 0`, and otherwise equals `entry_hash` of entry `seq - 1`.
4. `signature` verifies strictly under `signer_device_id`.
5. For `seq = 0`: the record is an add, and `signer_device_id == subject_device_id` (self-signed root).
6. For `seq > 0`: `signer_device_id` is active after applying entries `0 .. seq-1`.
7. For an add: `subject_device_id` has never appeared as a subject before, so a revoked key can never return. `binding_sig` verifies (4.2), and neither key is weak (4.1).
8. For a revoke: `subject_device_id` is active. A device may revoke itself. A revoke that would leave the account with no active device is invalid. The relay rejects it, and clients treat a log containing one as invalid.

A log that fails any check is invalid as a whole. The client MUST NOT use any key from it, and MUST show the error (`device_log_invalid`).

The relay applies the same rules when it receives an entry, and it rejects an entry whose `seq` is not exactly the current length (`seq_conflict`). Two devices that race to append get one success and one `seq_conflict`, and the loser re-reads the log and retries.

### 6.4 Enrolment

**First device (root).** After invite or OIDC sign-in on an account with an empty log:

```
POST /api/v1/devices/root
Authorization: Bearer cra_...            (pre-enrolment)
{"entry": {"seq": 0, "record": "...", "signature": "..."}}
→ 200 {"tokens": {...device-bound...}, "head": {"seq": 0, "hash": "<entry_hash b64url>"}}
→ 400 device_log_invalid               (malformed entry, or one that fails 6.3)
→ 409 log_not_empty | seq_conflict      (seq_conflict: a concurrent root post won)
→ 429 rate_limited                      (10 per hour per account)
```

**Ticket enrolment** (QR or short code). An enrolled device E creates a ticket on its `device:<E>` channel (section 7):

```json
["4", "12", "device:A6EHv_POEL4dcN0Y50vAmWfk1jCbpQ1fHdyGZBJVMbg", "enrol_ticket_create", {"kind": "device"}]
```

The reply:

```json
["4", "12", "device:A6EHv_POEL4dcN0Y50vAmWfk1jCbpQ1fHdyGZBJVMbg", "phx_reply",
 {"status": "ok", "response": {
   "ticket_id": "0190f5a5-0000-7000-8000-00000000000a",
   "code": "K7QM-2XPA-9DRT",
   "secret": "c2VjcmV0LWZvci1xci1jb2RlLTMyLWJ5dGVzLXh4eHg",
   "expires_in": 600}}]
```

- `kind` is `"device"` (TTL 10 minutes) or `"server"` (TTL 60 minutes, for headless `claudette-server`).
- `code` is 12 Crockford base32 characters (60 bits), for typing.
- `secret` is 32 random bytes, for the QR code. The relay stores SHA-256 of both values.
- An account may have at most 5 open tickets. A sixth `enrol_ticket_create` fails with `too_many_tickets`.

E shows the code and a QR code with the content:

```
https://relay.example.com/enrol#v=1&s=<secret>&d=<E device_id>
```

The fragment never reaches the relay over HTTP. If a phone camera opens the URL, the relay page only tells the user to scan from inside Claudette. A device that scans the QR code learns E's `device_id`, so it can later check that E signed its add record.

The new device N signs an **enrolment request** with its new key. This proves N holds the key, and binds the request to this ticket (or to this account, for sign-in enrolment), so the relay cannot replay it elsewhere:

```
enrol_request = prefix("enrol-request")   bytes[33]
              || relay_origin             str16
              || issued_at                ts_ms
              || account_id               uuid       the account, for sign-in enrolment; 16 zero bytes when redeeming a ticket
              || ticket_hash              bytes[32]  SHA-256 of the canonical ASCII code (5.2), which is also the form sent, or of the raw 32 secret bytes; 32 zero bytes for sign-in enrolment
              || device_id                bytes[32]
              || x25519_pub               bytes[32]
```

N then redeems the ticket with no token:

```
POST /api/v1/enrolments/redeem
{
  "code": "K7QM2XPA9DRT",                  // or "secret": "..."; exactly one of the two
  "device": {
    "device_id": "JUO5L_EJVRFHatyDadtt3JM2ZaEZeN2hQE7hBmypVZ0",
    "x25519_pub": "Z13VdO13iTELPS52gfN5C0ZsdzsVIf7PNld5WDcepS8",
    "binding_sig": "IUuo1fzmaL-VxOIlFaMOQLOR_DHopGbyGdShsOb2NVJOKPfpO_OtPxwmbss5Z9ZkCXbHexhn6IZdrdy9nwupAQ",
    "device_kind": "mobile",
    "name": "Pixel"
  },
  "request": "<base64url of enrol_request>",
  "signature": "<base64url, by device_id>"
}
→ 200 {"enrolment_id": "0190f5a5-...", "poll_secret": "...", "expires_in": 600}
→ 400 invalid_ticket | 400 signature_invalid | 410 ticket_expired | 409 device_known | 429 rate_limited
```

The relay checks `binding_sig`, the request signature, that the request's fields equal `device` and the ticket's hash, and `issued_at` within ±120 s. A stale `issued_at` gets `400 clock_skew`, and a bad request signature `400 signature_invalid`. `device_known` is checked across **all** accounts: a device key belongs to at most one account. Approvers do not check `issued_at`. Freshness comes from the single-use ticket. It then consumes the ticket (single use) and pushes `enrol_request` to E, and only to the ticket's creator:

```json
[null, null, "device:A6EHv_POEL4dcN0Y50vAmWfk1jCbpQ1fHdyGZBJVMbg", "enrol_request",
 {"enrolment_id": "0190f5a5-...", "via": "ticket", "ticket_id": "0190f5a5-0000-7000-8000-00000000000a",
  "device": {"device_id": "JUO5...", "x25519_pub": "Z13V...", "binding_sig": "IUuo...", "device_kind": "mobile", "name": "Pixel"},
  "request": "<base64url of enrol_request>", "signature": "<base64url>",
  "expires_in": 600}]
```

E MUST verify `binding_sig` and the request signature. It MUST check that the request's `device_id` and `x25519_pub` equal `device`, and that `ticket_hash` equals SHA-256 of the code E was given or of its secret. For a sign-in request, it checks that `account_id` is E's own account. E MUST then show N's fingerprint (4.3) and require the user to confirm that it matches the fingerprint N displays. N displays its own fingerprint while it waits. This comparison is what stops a relay from substituting N's key: the code and secret only route the request. On confirmation, E appends the add record:

```json
["4", "13", "device:A6EH...", "enrol_approve",
 {"enrolment_id": "0190f5a5-...", "entry": {"seq": 1, "record": "...", "signature": "..."}}]
```

For a ticket enrolment, **only the ticket's creator** may approve, and the add record MUST be signed by that device. A sign-in enrolment may be approved by any active device of the account. Before it appends the entry, the relay checks that it is an add record whose `subject_device_id`, `x25519_pub` and `binding_sig` equal those of the enrolment's device, and that its signer is the approving socket's device. Otherwise it rejects with `enrolment_mismatch`. The relay replies `{"status": "ok", "response": {"head": {"seq": 1, "hash": "..."}}}`, or an error (`seq_conflict`, `enrolment_expired`, `enrolment_mismatch`, `device_log_invalid`). On a deny, E sends `enrol_deny` with `{"enrolment_id": "..."}`.

**The approver binds its decision to the device it showed.** The relay delivers `enrol_request`, so it must not be able to change a request between the user's fingerprint comparison and the user's answer. An approving client therefore keys each waiting request by `enrolment_id` **and** the device data it showed (`device_id`, `x25519_pub`, `binding_sig`, kind, name and both fingerprints). A repeat of a known `enrolment_id` with the same data refreshes it. A repeat with any different field withdraws the request, so neither version can be approved, and the client shows the user that the request changed; it never swaps the new one in silently. The user's approve or deny names both the `enrolment_id` and the `device_id` on screen, and the client refuses it if they no longer match. The wire messages are unchanged: the relay's own `enrolment_mismatch` check (above) still applies.

**The approver's view of a ticket expires.** On receiving the `enrol_ticket_create` reply, the creating client turns `expires_in` into an absolute expiry time. At that time it stops showing the code and QR code and forgets the ticket, its secret included. It forgets it also once it has approved or denied a request made with it. An `enrol_request` naming a forgotten ticket is refused, because its `ticket_hash` can no longer be checked. The QR URL carries the ticket secret, so clients do not offer it as a link to copy. The wire reply still carries only `expires_in`.

N polls, with no token, authorised by `poll_secret`:

```
POST /api/v1/enrolments/poll
{"enrolment_id": "...", "poll_secret": "..."}
→ 200 {"status": "pending"}
→ 200 {"status": "approved", "tokens": {...device-bound...}, "log": [ {entry}, ... ]}
→ 200 {"status": "denied"}
→ 410 enrolment_expired
```

The `approved` result, with its tokens, is returned **exactly once**. The enrolment is then deleted, and later polls get `410 enrolment_expired`. If N loses that response, it is already enrolled, and it gets tokens through 5.4.

On `approved`, N validates the whole log (6.3) and checks that the last entry adds N's own key. N then needs to **authenticate the account**, not just the log, before it pins anything. Otherwise a malicious relay could give N a log of its own making, and N would treat the relay's devices as its own (Owner).

- **QR flow:** N checks that the signer of its add record is the `d` device from the fragment. That is enough, because `d` came from E's screen and not from the relay.
- **Code flow and sign-in flow:** while E (or whichever device approves) shows the fingerprint comparison, it also shows the **account fingerprint** (4.3). After `approved`, N shows the account fingerprint computed from the log it received, and the user MUST confirm that the two match. Only then does N pin the account and finish. If the user rejects the match, N discards the tokens, calls `POST /api/v1/tokens/revoke`, and reports `identity_changed`.
- **Headless server:** `claudette-server relay enrol` prints the account fingerprint from the log and requires either `--account-fingerprint "<30 digits>"` matching it, or an interactive `y` confirmation. It never pins without one of the two.

N then pins the account (6.6).

**Sign-in enrolment.** A device that signed in with OIDC to an account that already has devices (5.3) calls:

```
POST /api/v1/enrolments
Authorization: Bearer cra_...            (pre-enrolment)
{"device": {...as above...}, "request": "<enrol_request with account_id set, ticket_hash zero>", "signature": "..."}
→ 200 {"enrolment_id": "...", "poll_secret": "...", "expires_in": 600}
→ 400 invalid_request                     (this request was already taken; sign a new one)
→ 429 rate_limited                       (3 open sign-in enrolments per account; 10 per hour per account)
```

**A sign-in request is taken once.** The relay pushes it to every active device of the account and it does not name the tokens it was posted with, so another device could post a copy with a pre-enrolment token of its own and have that pair bound to the new device on approval (5.1). The relay therefore refuses a request it already took for that account and device with `invalid_request`, whichever token posts it, denied requests included. A client that lost the reply signs a new request, with a new `issued_at`.

The relay pushes `enrol_request` with `"via": "sign_in"` to every online active device of the account. Any of them may approve, with the same mandatory fingerprint comparison. The first approval wins; the relay answers the rest with `enrolment_closed`.

**Headless server enrolment.** On an enrolled device the user creates a ticket with `kind: "server"`. On the server, `claudette-server relay enrol --relay https://relay.example.com --code K7QM-2XPA-9DRT` creates the device identity, prints its fingerprint, redeems the ticket and polls. The approving device shows the server's fingerprint, and the user compares it with the server's console output. The CLI subcommand is defined by the server's relay issue; this document fixes only the exchange.

### 6.5 Revocation

Any active device can revoke any active device of the same account, including itself, by appending a revoke record. `device_log_append` accepts **revoke records only**: add records arrive only through `enrol_approve` or the root post, so every add is tied to an enrolment the relay checked. An add record sent here fails with `invalid_request`.

```json
["4", "20", "device:A6EH...", "device_log_append", {"entry": {"seq": 2, "record": "...", "signature": "..."}}]
```

When the relay accepts a revoke, it revokes all tokens bound to the subject, sends `device_revoked` on `device:<subject>`, closes the subject's control sockets and pipes (close code `4010`), and broadcasts `device_log_updated` (7.4).

When a device revokes **itself**, the relay sends the reply to `device_log_append` (`{"head"}`: the `seq` and `entry_hash` of the accepted entry) **before** it does any of that, so the device receives the reply on the socket the relay is about to close (#1421). For any other subject the reply comes after the tokens are revoked.

**The relay's word is not enough to forget an account.** A `device_revoked` push, a `4010` close, or a refused token is a hint from the relay, not a verified fact. A client MUST NOT forget its account, its pins or its key on any of these alone. It forgets only when its verified own log (6.6) shows this device revoked. Otherwise it goes offline, shows `device_revoked` as the reason, and keeps its pin (D63). In practice the relay revokes a revoked device's tokens and closes its sockets first, so that device usually cannot fetch the log that would confirm it (7.2 refuses it with `device_revoked`, and so does 5.4).

**A device that revokes itself** cannot fetch the log afterwards, for the same reason, so it cannot verify its own revocation in a served log. What it has is the reply to its own append, which is the relay's unauthenticated claim that it appended the entry. The device checks two things and no more: that the reply is `ok` with `head.seq` and `head.hash` equal to the `seq` and `entry_hash` of the exact entry it signed, and that this entry extends its pin as a served one would (6.3, 6.6). It then advances its pin with the entry and forgets the account. An error reply, a reply naming another head, a closed socket, a `device_revoked` push or no reply at all leaves the pin unchanged and the account in place. If the reply is lost on the way, the device cannot tell whether its entry was accepted, and it falls back to local removal (below). **Accepted limit:** a relay that sends this reply without appending the entry leaves the device wiped while the account's log still lists it as active. The device's key is destroyed, so nobody can act as that device; the cost is a stale active entry, which any other device of the account can revoke. The pin is advanced before anything is deleted. If the client then stops before its local deletion begins, signing out again while it still runs finishes from the pin with no relay round trip. Once the deletion has begun and failed, or after a restart (the client takes no own account from a pin in which this device is not active), local removal clears what is left.

**Local removal.** For that reason a client always offers a user-confirmed, local "remove the relay from this device" action that needs no relay round trip (D63). It stops the client, deletes this install's device key and tokens for the relay, deletes its pins for that relay, and resets its relay settings. The keychain delete runs first. If the keychain refuses, the removal still does the rest, and the client MUST tell the user that the key or tokens may remain; it never reports them as deleted. A later enrolment makes a new key, as rule 7 of 6.3 requires, unless the old one was left behind: the client then finds it again, the relay refuses it (`device_known`, or `device_log_invalid` for a root post), and the client offers this action again. The old device stays listed in the account's log until another device revokes it. A successful sign-out (a self-revoke) also replaces the key in the same way, keeping the settings; if the keychain refuses there, nothing else is deleted, signing out again in the same run retries only the deletion, and this action is offered. The client also offers it outright when its own pin shows this device revoked and when the relay says so without the pin showing it. A relay-triggered event never runs this action: the user confirms it.

### 6.6 Fetching, pinning and rollback detection

```json
["4", "21", "device:A6EH...", "device_log_get", {"account_id": "0190f5a2-...", "since_seq": 2}]
→ {"status": "ok", "response": {"account_id": "...", "entries": [ ... ], "head": {"seq": 3, "hash": "..."}}}
```

`since_seq` is optional (default 0) and returns entries from that `seq` onwards, **at most 1000 entries per reply**. `head` is always the log's current head. While the last returned entry's `seq` is below `head.seq`, the client asks again with `since_seq` = that `seq` + 1. A request for a log this device may not read fails with `unauthorized`. A client may read its own account's log. It may read another account's log only if one of these holds:

- it shares a team with that account (phase 2);
- a device of that account sent it a connect offer within the last 24 hours;
- it sent a device of that account a connect request that was accepted within the last 24 hours;
- **(phase 3)** that account sent an item with a pending delivery to this device (21.6), so a recipient can always check the sender;
- **(phase 3)** this device's account may address that account under the relay's rule of 21.8. That rule is evaluated **per account**: an accepted connect between any device of either account counts for every device of both, not only for the two devices that took part. A sender can therefore always fetch the logs of the recipients it may address.

The two phase 3 rules apply only while `mailbox` is on (3.2). With it off, log reads follow the earlier rules alone. Posting an item never gives the sender read access to a recipient's log; only the recipient gains access to the sender's, through its pending delivery.

A client keeps a **pin** for its own account and for every account it has accepted, stored in its local database:

```
pin = { account_id, root_device_id, head_seq, head_hash,
        entries }   -- every verified entry (seq, record, signature), 0 .. head_seq
```

Pins are public data, not secrets. Keeping the verified entries is what lets the client validate only new entries: rules 6 and 7 of 6.3 need the active set and every subject ever seen. A client MAY store instead the derived state `{active: {device_id → x25519_pub, device_kind, name}, ever_seen: set of device_id}` beside the head, as long as it is updated only from verified entries. When it receives a log for a pinned account, the client MUST check:

- Entry `0`'s subject equals `root_device_id`. Otherwise this is an **identity change** (6.7).
- The log has at least `head_seq + 1` entries, and `entry_hash(head_seq) == head_hash`. Otherwise the relay is serving a **rollback or fork**: the client refuses the log, keeps its pin, and shows `device_log_rollback`.
- It then validates the new entries (`seq > head_seq`) against the stored state, and stores them with the new head.

**Updates across accounts.** When the relay appends an entry to an account's log, it sends `device_log_updated` (7.4) on `user:<account_id>`. It **also** sends it on `device:<id>` for every device of another account that, within the last 24 hours, had a connect request accepted with a device of this account, in either direction. A host therefore learns about a guest's revocation without polling. Hosts additionally re-validate guest logs (11.5).

The pin catches a relay that shows a client an older list than one the client has already seen. A relay can still withhold new entries, such as a fresh revocation, from a client that has never seen them. To narrow that gap, the two ends of every Noise session exchange their own log heads in `hello` (10.5). A peer that learns a newer head than its pin fetches the log again. A peer that learns a head the relay will not serve treats it as a rollback.

**Checking a reported head.** A peer's `hello` head (10.5) is checked against the pin of the peer's account:

- At or behind the pin with the same entry at that `seq`: current.
- Newer than the pin: the peer fetches the log, validates it, and advances its pin. A host then re-checks every live session of that account against the advanced pin before it serves the new one (11.5). A guest checks that the host device is still active in its advanced own log.
- The relay serves a log that does not reach the reported head, or serves another entry at that `seq` (after one refetch): **rollback** (`device_log_rollback`).
- The fetch shows a different root: identity change (6.7). The host treats it as a **rollback**: **every** live session of that account ends with `device_log_rollback`, and the host sets the floor described below, so a relay cannot get around it by serving a made-up root. The reason is not `access_revoked`, because only the untrusted relay says so: agents the guest started keep running.
- The fetched log fails validation (6.3), for example an add record not signed by an active device: treated as a **rollback** (fail closed): the account's sessions end and the floor is set, as below. The same holds for entries that do not reach back to the pinned head, so that they cannot be checked against it.
- The log cannot be fetched at all (network or transport failure): `device_log_unavailable`. Missing log data never grants anything, but nothing else is concluded about the relay (D54).

**What a host does with a rollback.** A rollback seen through a guest's `hello` ends **every** live session of that account, not only the connecting one, with `device_log_rollback` (D53). The head comes over a Noise-authenticated channel from a device of that same account, so the relay is shown to be withholding that account's log. The host also keeps the reported head in memory as a **rollback floor** for that account, for as long as its acceptor runs. While its pin does not contain that entry (same `seq`, same hash), offers from the account go unanswered (8.4 times them out) and no session of the account is served. The floor clears once the pin reaches it; stale data the relay sends again cannot clear it. It also clears when the user re-verifies the account and so pins a log with **another root**: the floor was about the log that the user replaced. Re-verifying the same root does not clear it. A restart of the host clears it too. The cost is accepted: a buggy or compromised device of an account can lock that account out of a host this way until the relay serves the log or the host restarts. It gains nothing by it, since it already has its own account's access. `device_log_unavailable` refuses only the connecting session; other sessions continue, and the usual re-checks retry (11.5).

**Incremental fetches and identity changes.** A client that fetches only from its pinned head (`since_seq`) never sees entry 0, so a rewritten root (an operator recovery, 5.2, or a substitution) shows up as a log that no longer reaches its pinned head, or has another entry there. The root check above still applies, so before it reports a rollback, a client MUST fetch from `seq = 0` and compare entry 0's subject with `root_device_id`. A different root, in a log that passes 6.3 in full, is an identity change (6.7), which the user can re-verify. Anything else is reported as the rollback it looked like: the same root, a full log that fails validation, or a fetch that fails. The same rule holds when the first fetch already starts at `seq = 0` (a pin of one entry): another subject in entry 0 of a log that does not verify is an invalid log. Every page MUST start at the `since_seq` asked for; one that does not is refused, and says nothing about the root. A client bounds each fetch as a whole: by default 30 s, and 10 s for the second one, so that a relay trickling pages cannot delay ending sessions.

**Teams and log access.** Read access through a shared team (phase 2) ends when the accounts no longer share a team. Access through a recent connect is independent of teams: for 24 hours after an offer or an accepted request it survives a team removal. `device_log_updated` is not pushed to teammates. They see a moved `head` in `team_list` (12.2) and fetch then.

### 6.7 Trust decisions

| Situation | Client behaviour |
|---|---|
| Own account, valid chain from the pinned root | Trust every active device. |
| Another account, first contact through a team (team join or invite) | Pin the account from its verified log. Link invites carry the expected fingerprint (12.3), and a mismatch is a hard failure. Targeted invites and team joins carry none; the member's fingerprint is shown for optional comparison. Pinning grants nothing: trust is conferred only when the host user grants the account a role, and the grant UI shows the account's fingerprint for comparison (8.2 step 4). |
| Another account, connect offer from an unpinned account | **No prompt and no answer** (D66). The host does not pin it and does not ask the user; the relay times the request out (8.4). Another account is trusted only through team membership, pinned through its log, and host grants. |
| Pinned account, new devices added by a valid chain | Trust them, because they were signed by a pinned chain. No prompt. |
| Pinned account, root changed (recovery or substitution) | **Refuse**. Show "<name>'s identity changed" with the old and new fingerprints. The user must explicitly re-verify out of band and accept before any connection. |
| Pinned account, rollback or fork | **Refuse** and show `device_log_rollback`. No user override in v1. A host that learns of it through a `hello` also ends the account's live sessions and keeps a rollback floor until its pin catches up or the user re-verifies the account under a new root (6.6). |
| Device revoked in a valid chain | Refuse new sessions from it and end its existing sessions, relayed or direct (11.5). |

The **acceptance test** for key substitution is: a relay that serves a log whose root differs from the pin, or whose new key is not signed by an active device in the pinned chain, MUST cause the client to refuse to connect.

## 7. Realtime control (Phoenix Channels)

### 7.1 Socket and frames

- URL: `wss://<relay>/socket/v1/websocket?vsn=2.0.0&device_id=<id>&nonce=<b64url>&sig=<b64url>`.
- Serializer: `Phoenix.Socket.V2.JSONSerializer` (Phoenix 1.8.x). Text frames only. Every frame is a JSON array:

  ```
  [join_ref, ref, topic, event, payload]
  ```

  - **Client to relay:** `join_ref` is the string ref of the current join of that topic (required on `phx_join`, sent with every later push on the topic). `ref` is a unique string per message.
  - **Replies:** `[join_ref, ref, topic, "phx_reply", {"status": "ok" | "error", "response": {...}}]`.
  - **Relay pushes** carry the topic's `join_ref`. Broadcasts carry `null` for both refs, for example `[null, null, topic, event, payload]`. Clients MUST accept both forms.
  - **Built-in events:** `phx_join`, `phx_leave`, `phx_reply`, `phx_error` (the channel crashed; rejoin with backoff) and `phx_close` (the channel closed; do not rejoin unless told).
- **Heartbeat:** `[null, "<ref>", "phoenix", "heartbeat", {}]` every **30 s**. The relay closes a socket that sends nothing for **60 s** (Phoenix's default websocket `:timeout`).
- **Frame cap:** the relay configures websocket `max_frame_size: 1_048_576`. Phoenix's default is unlimited. Control payloads are small; device logs over 1 MiB are paged with `since_seq`.
- Binary frames are not used on the control socket.
- **Reconnect** uses exponential backoff from 1 s up to 60 s, with full jitter. Each attempt needs a fresh nonce (7.2). The backoff starts again only once every topic of the socket has joined, not when the socket opens: a relay that cannot check a join lets the socket open and then closes it with `1013` (7.3).

### 7.2 Socket authentication

`Phoenix.Socket.connect/3` runs before the server can send anything, so a challenge cannot be issued on the socket itself. Instead the client fetches a single-use nonce over HTTPS first:

```
POST /api/v1/socket/nonce
Authorization: Bearer cra_...            (device-bound)
→ 200 {"nonce": "qqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqo", "expires_in": 60}
```

The nonce is 32 random bytes, valid for 60 s, single use, and bound to the token's `account_id` and `device_id`. The client signs:

```
socket_auth = prefix("socket-auth")   bytes[31]
            || relay_origin           str16
            || nonce                  bytes[32]
            || account_id             uuid
            || device_id              bytes[32]
sig = Ed25519-Sign(device_secret, socket_auth)
```

It then opens the socket:

- The **access token** goes in the `Sec-WebSocket-Protocol` header using Phoenix's `auth_token` mechanism (`socket "/socket/v1", ..., auth_token: true` in the endpoint). This keeps it out of URLs and access logs. The Phoenix JS client's encoding, which the Rust client MUST reproduce, is `Sec-WebSocket-Protocol: phoenix, base64url.bearer.phx.<B>`, where `<B>` is the standard base64 encoding (`btoa`, alphabet `+/`) of the token string with `=` padding removed. Relay tokens are ASCII, so this is well defined. Phoenix (`lib/phoenix/transports/websocket.ex`) accepts exactly one entry with that prefix, decodes it with `Base.decode64(_, padding: false)` (standard alphabet; a `-` or `_` in `<B>` gets HTTP 400), and echoes `Sec-WebSocket-Protocol: phoenix` in the response. The Rust client MUST offer both entries and accept the `phoenix` echo. The relay reads the token from `connect_info[:auth_token]`.
- `device_id`, `nonce` and `sig` go in the query string. They are not secret, and a captured triple is useless because the nonce is consumed.

The relay accepts the socket only if every check passes:

1. The token is valid, unexpired and device-bound.
2. The token's `device_id` equals the query `device_id`, and that device is active in the account's log.
3. The nonce exists, is unexpired, is unused and is bound to this token. It is consumed now, whether or not the remaining checks pass.
4. `sig` verifies over `socket_auth`, built with the relay's own origin.

Otherwise `connect/3` returns `{:error, reason}`, and the endpoint's websocket `error_handler` answers HTTP `403` with `{"error": {"code": "<reason>", "message": "..."}}`. The reasons are `token_invalid`, `token_expired`, `device_revoked`, `nonce_invalid` and `signature_invalid`.

**Why a server nonce rather than a timestamp:** a timestamp alone allows replay within the skew window, unless the relay keeps a replay cache of every signature it has seen, which is state anyway. A single-use server nonce makes replay impossible and costs one HTTPS round trip per connect, which is acceptable for a long-lived socket. Signing the token's `account_id` and the relay origin stops a signature from being used against another account or relay. A stolen access token without the device key cannot open a socket.

A socket lives on after its access token expires. Revocation closes it actively (6.5, 5.1).

**When a client stops reconnecting.** Most failures are retried with the backoff in 7.1. A client stops for good, and tells the user why, only when retrying cannot help:

| Stop reason | Cause |
|---|---|
| `device_revoked` | The socket was refused with `403 device_revoked`, or 5.4 refused the device. 6.5 says what the client then keeps. |
| `sign_in_required` | The relay refused the tokens (a `401` on refresh discards them, 5.1) and the device is not known to be enrolled, so 5.4 is not available. Only a new sign-in helps. |
| `not_enrolled` | The device has no own-account pin for this relay. |
| `incompatible` | No protocol version in common (3.3). |
| `other` | Any further fatal failure. |

Token failures (`token_invalid`, `token_expired`, `token_revoked`) first trigger a refresh or 5.4 and a retry. The app's own shutdown is not a stop reason the user sees.

**When the relay keeps refusing.** Other refusals are retried with the backoff of 7.1. After **10** consecutive refusals of the socket, or of the tokens it needs (`/tokens/device`, 5.4), with the same code, `signature_invalid` or `nonce_invalid`, a client goes to a **slow retry**: one attempt about every **15 minutes**, with jitter (12 to 18 minutes), and it tells the user that the relay keeps refusing the device instead of showing "Reconnecting" forever. With the backoff of 7.1 the ten attempts take 2 to 3 minutes on average and about 5 minutes at most, so a relay restart, or a nonce lost to one, recovers before that.

- Only a `403` with one of those two codes counts, from the socket and from `/tokens/device` alike. A socket that opens, another code (one the client does not know included), a refusal without a code, a `429` or `5xx`, and a network failure all start the count again and, in the slow retry, return the client to the backoff of 7.1.
- A client MUST NOT stop for good because of these refusals. The cause is usually at the relay (for example a wrong public origin), so the devices have to come back by themselves once it is repaired, and a host that stopped would never learn that a live session's guest was revoked (11.5).
- The device keeps its keys, tokens and pins. Starting the client again (turning the relay off and on) tries again at once.

### 7.3 Topics

| Topic | Who may join | Purpose |
|---|---|---|
| `device:<device_id>` | Only a socket authenticated as that device | Point-to-point delivery to this device: connect offers and answers, pipe tickets, enrolment requests, revocation. Also the channel for this device's requests to the relay. |
| `user:<account_id>` | Any socket of an active device of that account | Presence of the account's own devices, and device-log update notices. |
| `team:<team_id>` **(phase 2)** | Sockets of member accounts | Team presence for devices their owners chose to share (B8). |

Joining any other topic fails with `{"status": "error", "response": {"code": "unauthorized_topic"}}`. That includes a `team:` topic of a team the account is not in, or with a malformed id. When `teams` is off, a `team:` join fails with `feature_disabled` instead. A join on a socket whose device is no longer active fails with `device_revoked`, and the socket is closed (5.1). When the relay cannot check the device, or the account's team membership for a `team:` join (its database is unavailable), a join or a `device:` event gets no reply and the socket is closed with `1013`: this is not a revocation, and the client reconnects with the backoff of 7.1 and joins again. A `team:` channel that ends because the account left or was removed gets `phx_close`, and the client MUST NOT rejoin it unless `team_list` shows the team again (12.2). A client joins `device:<self>` and `user:<own account>` right after connecting. **Readiness:** a client MUST NOT push any event on `device:<self>` until it has received the `ok` reply to that join. The relay delivers pushes to a device only through a joined `device:` topic. Pushes missed while a device was not joined (`connect_offer`, `enrol_request`, `pipe_ready`) are **not re-delivered** in v1. The guest's request times out (8.4), and the user retries. On every rejoin, a client re-fetches its own log and presence. Join payloads are `{}`, except where a section below says otherwise (`user:` in 7.5, `team:` in 12.2).

### 7.4 Events

**On `device:<id>`, client to relay** (each push gets a `phx_reply`):

| Event | Payload | Reply `response` on ok | Section |
|---|---|---|---|
| `connect_request` | `{"to_device_id", "request", "signature"}` | `{"request_id"}` | 8.2 |
| `connect_response` | `{"request_id", "response", "signature"}` | `{}` | 8.3 |
| `connect_cancel` | `{"request_id"}` | `{}` | 8.4 |
| `enrol_ticket_create` | `{"kind"}` | `{"ticket_id", "code", "secret", "expires_in"}` | 6.4 |
| `enrol_ticket_revoke` | `{"ticket_id"}` | `{}` | 6.4 |
| `enrol_approve` | `{"enrolment_id", "entry"}` | `{"head"}` | 6.4 |
| `enrol_deny` | `{"enrolment_id"}` | `{}` | 6.4 |
| `device_log_append` | `{"entry"}` | `{"head"}` | 6.5 |
| `device_log_get` | `{"account_id", "since_seq"?}` | `{"account_id", "entries", "head"}` | 6.6 |
| `presence_update` | `{"connectable"}` | `{}` | 7.5 |
| `push_register` **(phase 4)** | 13.1 | `{}` | 13 |
| `push_wake` **(phase 4)** | `{}` | `{}` | 13 |
| `iroh_register` **(phase 4)** | 14.2 | `{}` | 14 |
| `team_*` **(phase 2)** | 12 | 12 | 12 |

**On `device:<id>`, relay to client:**

| Event | Payload | Section |
|---|---|---|
| `connect_offer` | 8.2 | 8.2 |
| `connect_answer` | 8.3 | 8.3 |
| `connect_cancelled` | `{"request_id", "reason"}` | 8.4 |
| `pipe_ready` | 8.5 | 8.5 |
| `enrol_request` | 6.4 | 6.4 |
| `enrol_closed` | `{"enrolment_id", "reason": "approved_elsewhere" \| "denied"}`. Expiry sends no event: the approver learns of it on its next action (`enrolment_expired`), and the new device on its next poll. | 6.4 |
| `device_revoked` | `{"device_id"}` | 6.5 |
| `device_log_updated` | `{"account_id", "head"}`, for another account this device has a recent session with | 6.6 |
| `team_invited`, `team_member_joined`, `team_member_left`, `team_renamed` **(phase 2)** | 12.2 | 12.2 |
| `mailbox_item` **(phase 3)** | `{"item_id", "sender_account_id", "sender_device_id", "padded_size", "expires_at"}` | 21.7 |

**On `user:<account_id>`, relay to client:** `presence_state` and `presence_diff` (standard `Phoenix.Presence`, 7.5), and `device_log_updated` with `{"account_id", "head": {"seq", "hash"}}`. A client that receives `device_log_updated` fetches with `device_log_get` and `since_seq = its pinned head_seq`, then validates. A client also fetches its own account's log after each join, and offers and accepts nothing until that check passed. If the fetch fails for a passing reason (no reply, a relay error, `rate_limited`), it asks again on the same socket with the backoff of 7.1, and that repeat comes no sooner than a `retry_after` allows. This holds for the repeat only: a `device_log_updated` or a new join asks at once, whatever is due. The client does not repeat a check whose log it refused.

### 7.5 Presence

Presence is keyed by `device_id`. Meta, set by the relay from the socket and the last `presence_update`:

```json
{"device_id": "A6EH...", "online_at": 1765300000000, "connectable": true, "app_version": "0.31.0"}
```

`connectable` is `true` when the device accepts connect requests, that is, a host with relay sharing enabled. `app_version` comes from the join payload of `user:<account_id>`: `{"app_version": "0.31.0"}`. The device name and kind come from the verified device log, never from presence. The relay MUST NOT put anything else in presence. A client keeps the current presence of each topic (the last `presence_state`, with every later `presence_diff` applied) and hands it to any part of the app that starts listening later, so a screen opened after the join does not start from an empty list. Standard Phoenix Presence frames:

```json
[null, null, "user:0190f5a2-...", "presence_diff",
 {"joins": {"A6EH...": {"metas": [{"phx_ref": "F1x...", "device_id": "A6EH...", "online_at": 1765300000000, "connectable": true, "app_version": "0.31.0"}]}},
  "leaves": {}}]
```

### 7.6 Examples of the remaining control events

The topic `device:A6EH...` is shortened below. The full id is 43 characters.

```json
["4", "32", "device:JUO5...", "connect_cancel", {"request_id": "0190f5a3-0000-7000-8000-000000000001"}]
["4", "32", "device:JUO5...", "phx_reply", {"status": "ok", "response": {}}]

[null, null, "device:A6EH...", "connect_cancelled", {"request_id": "0190f5a3-0000-7000-8000-000000000001", "reason": "guest_cancelled"}]

["4", "14", "device:A6EH...", "enrol_ticket_revoke", {"ticket_id": "0190f5a5-0000-7000-8000-00000000000a"}]
["4", "14", "device:A6EH...", "phx_reply", {"status": "ok", "response": {}}]

["4", "15", "device:A6EH...", "enrol_deny", {"enrolment_id": "0190f5a5-0000-7000-8000-00000000000b"}]
["4", "15", "device:A6EH...", "phx_reply", {"status": "ok", "response": {}}]

[null, null, "device:A6EH...", "enrol_closed", {"enrolment_id": "0190f5a5-0000-7000-8000-00000000000b", "reason": "approved_elsewhere"}]

[null, null, "device:JUO5...", "device_revoked", {"device_id": "JUO5L_EJVRFHatyDadtt3JM2ZaEZeN2hQE7hBmypVZ0"}]

[null, null, "user:0190f5a2-7c3e-7b1a-9d2e-3f4a5b6c7d8e", "device_log_updated",
 {"account_id": "0190f5a2-7c3e-7b1a-9d2e-3f4a5b6c7d8e", "head": {"seq": 2, "hash": "<entry_hash b64url>"}}]

["5", "1", "user:0190f5a2-7c3e-7b1a-9d2e-3f4a5b6c7d8e", "phx_join", {"app_version": "0.31.0"}]
["5", "1", "user:0190f5a2-7c3e-7b1a-9d2e-3f4a5b6c7d8e", "phx_reply", {"status": "ok", "response": {}}]

["4", "16", "device:A6EH...", "presence_update", {"connectable": true}]
["4", "16", "device:A6EH...", "phx_reply", {"status": "ok", "response": {}}]

["4", "17", "device:A6EH...", "connect_request", {"to_device_id": "...", "request": "...", "signature": "..."}]
["4", "17", "device:A6EH...", "phx_reply", {"status": "error", "response": {"code": "device_offline", "message": "The device is not online"}}]
```

The account endpoint, usable with a pre-enrolment or a device-bound token:

```
GET /api/v1/account
Authorization: Bearer cra_...
→ 200 {"account_id": "0190f5a2-...", "display_name": "Sean", "device_id": null,
       "head": {"seq": 1, "hash": "px5M..."}, "oidc_linked": true}
```

`head` is `null` while the log is empty. `device_id` is the token's bound device, or `null` before enrolment.

## 8. Connect sequence

### 8.1 Summary

```
Guest G                          Relay                           Host H
  | connect_request (signed) ---->|                                 |
  |<---- reply {request_id} ------|---- connect_offer ------------->|
  |                               |      H verifies G's log + sig,  |
  |                               |      checks role (B12)          |
  |                               |<--- connect_response (signed) --|
  |<---- connect_answer ----------|                                 |
  |<---- pipe_ready (initiator) --|---- pipe_ready (responder) ---->|
  |==== /pipe/v1 =================|==== /pipe/v1 ===================|
  |---- Noise KK msg 1 ------------------------------------------->|
  |<--- Noise KK msg 2 --------------------------------------------|
  |<==== hello / JSON-RPC (encrypted) ============================>|
  |<--- direct_candidates + upgrade_token (encrypted) -------------|
  |---- WSS authenticate(relay_upgrade) -------------------------->|  (section 11)
```

### 8.2 Connect request

G builds:

```
connect_request = prefix("connect-request")   bytes[35]
                || relay_origin               str16
                || request_id                 uuid       fresh, random
                || issued_at                  ts_ms
                || guest_account_id           uuid
                || guest_device_id            bytes[32]
                || host_device_id             bytes[32]
                || resume_session_id          uuid       16 zero bytes for a new session (11.4)
```

and pushes it:

```json
["4", "30", "device:JUO5L_EJVRFHatyDadtt3JM2ZaEZeN2hQE7hBmypVZ0", "connect_request",
 {"to_device_id": "A6EHv_POEL4dcN0Y50vAmWfk1jCbpQ1fHdyGZBJVMbg",
  "request": "<base64url of connect_request>", "signature": "<base64url>"}]
```

The relay verifies the signature, checks that `guest_device_id` equals the socket's device, and checks that the guest's account may reach the host. That holds if both are the same account, or (phase 2) if the accounts share a team in which the host device is shared. It then checks that the host is online and `connectable`, and applies rate limits. It replies `{"request_id": "..."}`, or an error: `device_offline`, `not_reachable`, `rate_limited`, `too_many_pending`, `too_many_pipes` or `quota_exceeded`. The last two are checked against the **guest's** account (9.2). **Pending** connect requests count toward `too_many_pipes` alongside live pipes, so a guest cannot queue past the cap. A `request_id` the relay has already seen gets `invalid_request`. The relay does not check `issued_at` skew. The host does (step 2). It then delivers:

```json
[null, null, "device:A6EHv_POEL4dcN0Y50vAmWfk1jCbpQ1fHdyGZBJVMbg", "connect_offer",
 {"request": "<base64url>", "signature": "<base64url>",
  "guest": {"account_id": "0190f5a2-...", "display_name": "Sean", "head": {"seq": 1, "hash": "px5M..."}}}]
```

`display_name` is relay-supplied and unauthenticated, so it is shown only next to the verified fingerprint.

The host MUST:

1. Parse `request`, verify `signature` under `guest_device_id`, and check that `host_device_id` is its own id and `relay_origin` is its configured relay.
2. Check `issued_at` within ±120 s, and that `request_id` has not been seen in the last 10 minutes. It keeps a replay cache for that long.
3. Obtain the guest account's log (its own account, or `device_log_get`), validate it against its pin (6.6, 6.7), and confirm that `guest_device_id` is active in it.
4. Decide the role from its local grants (B12; roles are defined by the roles issue, not here). Every active device of the host's **own** account (its own pinned log) gets **Owner** over the whole machine. Another pinned account gets the role and scope (workspaces, repositories, or the whole machine) of its person grant. A host may cap the role a scope narrower than the whole machine carries: Claudette caps it at Viewer until agents and terminals can be confined to a workspace, and applies a stored grant above the cap as the cap. Trust in another account is conferred only when the host user grants it a role: the grant UI MUST show that account's fingerprint (4.3) for the user to compare out of band, and the grant is bound to the fingerprint the user compared, so a grant given to another identity of the account does not apply. Another pinned account with no grant is denied with `no_access`, without prompting the user. If the host user has turned on "ask me before anyone joins", a connect from an account that holds a grant also waits for the user's approval, which shows the account fingerprint, and is denied with `user_declined` (3) if refused or unanswered within 25 s (the host must answer within 30 s, 8.4). A host with nobody to ask denies it. An unpinned account is never prompted for: its offer fails step 3 and gets no answer (below, D66).
5. Apply its own per-guest-account budget: at most **4** concurrent logical sessions per guest account. The host's own account is exempt. Beyond that it denies with `busy` (2). The relay's pipe limits are charged to the guest (9.2), so this budget is the host's protection against one guest account holding many sessions open.

An offer that fails steps 1 to 3 (bad signature, replay, clock, an unpinned account, a log that does not validate) gets **no answer**, and the host never prompts its user about it (D66). The host cannot sign a response to a request it could not verify, and the relay times it out (8.4). An offer from an account in rollback (6.6) also goes unanswered. A pinned account with no grant gets a signed `no_access`. A host verifies at most **16** offers at once and drops the rest unanswered rather than queuing them.

Wherever the host shows who is connected or who may connect (session lists, the grant UI), it uses the guest device's **name from the verified device log** and the account fingerprint. It never uses `client_name` from `hello`, or the relay's `display_name`, on their own.

### 8.3 Connect response

```
connect_response = prefix("connect-response")   bytes[36]
                 || relay_origin                str16
                 || request_id                  uuid
                 || issued_at                   ts_ms
                 || host_device_id              bytes[32]
                 || guest_device_id             bytes[32]
                 || decision                    u8      1 = accept, 2 = deny
                 || deny_reason                 u8      0 when accepted; 1 = no_access, 2 = busy, 3 = user_declined, 4 = resume_unknown
                 || session_id                  uuid    logical session id (11.3); 16 zero bytes when denied
```

```json
["4", "31", "device:A6EH...", "connect_response",
 {"request_id": "0190f5a3-0000-7000-8000-000000000001",
  "response": "<base64url of connect_response>", "signature": "<base64url>"}]
```

The relay forwards it unchanged to the guest:

```json
[null, null, "device:JUO5...", "connect_answer",
 {"request_id": "0190f5a3-...", "response": "<base64url>", "signature": "<base64url>"}]
```

The guest verifies the signature under the host's key from the verified log, and checks that `request_id`, both device ids, `relay_origin` and `issued_at` (±120 s) match. A deny is shown with its reason. The relay cannot forge either answer, so a forged deny shows up as a missing or invalid answer.

### 8.4 Cancellation and timeouts

- The host must answer within **30 s** of the offer. Otherwise the relay sends `connect_cancelled` `{"request_id", "reason": "timeout"}` to both sides.
- The guest may push `connect_cancel` `{"request_id"}` at any time before `pipe_ready`. The relay then sends `connect_cancelled` with `"reason": "guest_cancelled"` to the host.
- If either device's socket drops before `pipe_ready`, the relay cancels with `"reason": "peer_offline"`.

### 8.5 Pipe tickets

When it forwards an accept, the relay creates a pipe and sends each side a ticket:

```json
[null, null, "device:JUO5...", "pipe_ready",
 {"request_id": "0190f5a3-0000-7000-8000-000000000001",
  "pipe_id": "0190f5a3-0000-7000-8000-000000000003",
  "url": "wss://relay.example.com/pipe/v1",
  "ticket": "<base64url, 32 random bytes>",
  "role": "initiator",
  "expires_in": 60}]
```

The guest is always `initiator` and the host `responder`. Each ticket is single use, valid for **60 s**, and bound to (`pipe_id`, `device_id`, `role`). The relay stores SHA-256 of the ticket. A ticket alone does not authenticate a peer: the Noise handshake does that, so a ticket the relay misdirects only produces a failed handshake.

## 9. Blind pipe

### 9.1 Opening

`GET /pipe/v1` is a WebSocket upgrade over TLS. It is a plain endpoint, not Channels (B10).

1. Within **10 s** of the upgrade, the client sends exactly one **text** frame:

   ```json
   {"v": 1, "ticket": "<base64url>"}
   ```

   The ticket goes in the first frame, not the URL, to keep it out of access logs.
2. The relay validates and consumes the ticket, then answers with a text frame: `{"status": "waiting"}` if the other end has not arrived, then `{"status": "paired", "pipe_id": "..."}` once both are present. If both are already present, it sends only `paired`.
3. The first end waits at most **30 s** for the second. Otherwise it is closed with `4003`.
4. After `paired`, **only binary frames** are allowed in both directions. The relay forwards each binary frame unchanged and in order to the other end. Each frame is one Noise message (section 10). The relay never inspects, merges or splits frames.

WebSocket ping and pong frames are answered by the relay on each hop and are not forwarded. Clients ping every **15 s** to keep their hop to the relay open. A relay pong proves only that the relay is alive, not the peer. So **end-to-end liveness** counts only decrypted Noise frames from the peer: a session that has decrypted nothing for **45 s** is dead (the existing `liveness` default in `src/transport/ws.rs`). To keep an idle session alive, each side sends `CONTROL {"type": "keepalive"}` once it has sent nothing for **30 s** (10.5). The relay closes a pipe after **120 s** with no binary frame in either direction (`4011`), which keepalives prevent.

### 9.2 Caps and quota

| Limit | Default | Effect when reached |
|---|---|---|
| Frame size | 65535 bytes (`pipe_frame_max_bytes`, fixed, not configurable) | Close `4008`. |
| Bytes per pipe, both directions | 1 GiB (`pipe_max_bytes`), metered | Close `4005`. |
| Pipe duration | 4 h (`pipe_max_seconds`) | Close `4006`. The client reconnects with `resume_session_id` (11.4). |
| Bytes per account per UTC day | 10 GiB (`account_daily_pipe_bytes`), metered | Close `4007`. New tickets are refused with `quota_exceeded` until 00:00 UTC. |
| Concurrent pipes per account | 8 | `connect_request` is refused with `too_many_pipes`. |

**Attribution.** Pipe concurrency and bytes are charged to the **initiator's** (guest's) account only. `too_many_pipes` counts the pipes in which the requesting guest's account is the initiator. `account_daily_pipe_bytes` counts bytes in both directions of those pipes. A guest therefore cannot use up a host account's quota or pipe slots: the host account is charged only for pipes it initiates as a guest elsewhere. Hosts protect themselves against a busy guest with their per-guest-account session budget (8.2 step 5) and by denying.

**Metering.** The relay charges each binary frame its payload **plus 64 bytes**, in both directions (D46). That metered size counts toward `pipe_max_bytes`, toward `account_daily_pipe_bytes`, and toward the in-flight limit of the flow control in 9.3. The overhead keeps a flood of empty or tiny frames from queuing without limit or from moving data for free. The two byte limits are therefore reached slightly before that many payload bytes have passed: a pipe of full 65535-byte frames carries about 0.1 % less payload than the limit. The bytes delivered are unchanged.

### 9.3 Close codes

When one end closes or fails, the relay closes the other end with the code below and a short reason string. When an end **breaks a rule** (`4008`, `4009`), that end gets the code, and its peer gets `4004` at once, without waiting for the offender's close handshake. When a **cap** is hit (`4005`, `4006`, `4007`, `4010`, `4011`), both ends get the same code.

**Backpressure.** Per direction, when 1 MiB (`pipe_inflight_bytes`, metered as in 9.2) is queued at the relay for one end, the relay stops reading the sending end's socket until the queue drains to half that. TCP backpressure then reaches the sender. Delivered bytes are unchanged. A reader that never reads cannot grow relay memory: it eventually hits the idle or time cap. When both directions are full at once, a waiting end writes its peer's queued frames, in order, instead of reading more input, so the two ends cannot deadlock.

| Code | Name | Meaning |
|---|---|---|
| 1000 | normal | An end closed normally. The other end receives `4004`. |
| 1001 | going_away | The relay is shutting down. |
| 4001 | bad_ticket | Unknown, expired, used or malformed ticket, or a bad first frame. |
| 4002 | auth_timeout | No ticket frame within 10 s. |
| 4003 | peer_timeout | The other end did not arrive within 30 s. |
| 4004 | peer_closed | The other end closed or dropped. |
| 4005 | byte_cap | `pipe_max_bytes` reached. |
| 4006 | time_cap | `pipe_max_seconds` reached. |
| 4007 | quota_exceeded | The account's daily quota was reached. |
| 1009 | message_too_big | Frame over 1 MiB, the WebSocket transport cap, refused before the pipe handler sees it. |
| 4008 | frame_too_large | Frame over `pipe_frame_max_bytes` (65535) and up to 1 MiB. |
| 4009 | protocol_violation | A text frame after `paired`, a second ticket frame, or any data frame sent while waiting for the peer (before `paired`). The ticket frame itself ignores unknown JSON fields. |
| 4010 | revoked | A device or account in this pipe was revoked. |
| 4011 | idle | No binary frame for 120 s. |

## 10. End-to-end session inside the pipe (Noise)

### 10.1 Pattern

`Noise_KK_25519_ChaChaPoly_BLAKE2s`, implemented with `snow` 0.10 in Rust.

- **Why KK:** both sides already know each other's static X25519 key from the verified device log, so neither key travels in the handshake. Both are authenticated by the handshake itself. It completes in one round trip. `XX` would send statics that are already known and add a round trip. `IK` would leave the responder's identity check until after the first message, for no benefit here.
- **Static keys:** each side's `x25519` secret from the keychain. The remote static is the `x25519_pub` from the peer's add record, and it is used only after the peer's log validates and the peer device is active.
- **Roles:** the guest is the Noise initiator.

### 10.2 Prologue

```
prologue = prefix("noise-prologue")   bytes[34]
         || pipe_id                   uuid
         || request_id                uuid
         || session_id                uuid
         || guest_device_id           bytes[32]
         || host_device_id            bytes[32]
```

The prologue is 146 bytes. The protocol version is bound by the `v1` in the prefix. A relay that alters `pipe_id` or cross-wires two connect requests makes the handshake fail.

### 10.3 Handshake

Each handshake message is one binary pipe frame.

1. Initiator to responder: `-> e, es, ss`, with an **empty payload**. 48 bytes.
2. Responder to initiator: `<- e, ee, se`, with an **empty payload**. 48 bytes.

Payloads are empty because message 1 has no forward secrecy for its payload. Everything is sent after the handshake. Both sides then switch to transport mode (`into_transport_mode()`). The handshake must complete within **15 s** of `paired`. Otherwise the side that is waiting closes the pipe with 1000 and reports `handshake_timeout`. Any decryption failure, during the handshake or after it, ends the session at once with no retry on that pipe.

### 10.4 Framing inside Noise

Each binary pipe frame after the handshake is exactly one Noise transport message: ciphertext of at most **65535** bytes, so plaintext of at most **65519** bytes (snow's `MAXMSGLEN` minus the 16-byte tag). Each plaintext is:

```
plaintext = frame_type   u8
          || body        bytes[0 .. 65518]
```

| `frame_type` | Name | Body |
|---|---|---|
| `0x01` | `RPC_FINAL` | The last (or only) chunk of one JSON message, UTF-8. |
| `0x02` | `RPC_MORE` | A non-final chunk of one JSON message. |
| `0x03` | `CONTROL` | One complete JSON control object (10.5). It must fit in one frame. |
| `0x04` | `REKEY` | Empty. See 10.6. |

- **JSON messages** are exactly the existing envelopes, byte for byte as `claudette-server` reads and writes them today. Requests are `{"id": n, "method": "...", "params": {...}}`. Responses are `{"id": n, "result": ...}` or `{"id": n, "error": {"code": c, "message": "..."}}`. Events are `{"event": "...", "payload": {...}}`, including `server-events-dropped`.
- **Chunking:** a sender splits a JSON message into chunks of at most 65518 bytes: zero or more `RPC_MORE` frames, then one `RPC_FINAL`. The chunks of one message are contiguous in that direction. `CONTROL` and `REKEY` frames MAY be interleaved between them. The receiver concatenates the chunks and parses the result. A reassembled message larger than **16 MiB** (16777216 bytes) is a protocol error: the receiver sends `CONTROL {"type": "error", "code": "message_too_large"}` and closes.
- Unknown `frame_type`: the receiver sends an error control with `"code": "unknown_frame"` and closes.
- Clients MUST NOT send `authenticate` or `revoke_session` inside a pipe session. The Noise session is the authentication. The host answers either with `{"code": -1, "message": "not available on relayed sessions"}`. A guest ends a session by closing the pipe.

### 10.5 Control messages

All control messages are JSON objects with a `type` field. Unknown types are ignored.

**`hello`**: the first transport message from each side. The host sends its hello as soon as the handshake completes. The guest sends its hello at the same time. Neither side sends RPC traffic before it has received the peer's hello.

Guest to host:

```json
{"type": "hello", "v": 1, "app_version": "0.31.0", "client_name": "Pixel",
 "head": {"account_id": "0190f5a2-...", "seq": 1, "hash": "px5MxQeJYVaSG_fmMs3gSI914JyTNfdHGzR4Jq3O3No"},
 "features": ["direct_wss"]}
```

Host to guest:

```json
{"type": "hello", "v": 1, "app_version": "0.31.0", "server_name": "Studio Mac",
 "head": {"account_id": "0190f5a2-...", "seq": 1, "hash": "px5MxQeJYVaSG_fmMs3gSI914JyTNfdHGzR4Jq3O3No"},
 "session_id": "0190f5a3-0000-7000-8000-000000000002", "resumed": false,
 "role": "operator", "features": ["direct_wss"]}
```

- `head` is the sender's own account log head (6.6), and it is **required**. A `hello` without a `head` object, or whose `head.account_id` is not the sender's verified account, is a protocol error: the receiver sends `CONTROL {"type": "error", "code": "protocol_error"}` (the host) or fails the connect (the guest), and closes. Each side checks the other's head as described in 6.6 before any request is served; a peer log that fails validation counts as a rollback (6.6). A sender MUST NOT send a `null` head: a device with no own-account pin does not start a session: as a guest it sends no connect request, and as a host it closes the pipe without a `hello`.
- Each side waits at most **15 s** for the peer's `hello`.
- Instead of its `hello`, the host may send `session_ended` as the first control message, when the session ended before its transport arrived (for example the guest device was revoked between the answer and the pipe). The guest then fails the connect with that reason.
- `role` is informational for the guest UI. The host enforces roles on every call (B12).
- `features` lists the optional in-session features the sender supports, so that the two ends' versions can differ (`direct_wss`, `iroh`). A host lists `direct_wss` only when it can offer a direct listener (11.1); the list may be empty.
- `server_name` plays the role of the `server_name` returned by today's `authenticate`.
- `client_name` and `server_name` are self-asserted and are used for logs only. Both UIs show the peer device's name from its verified device log (8.2).

Other control messages:

| `type` | Direction | Fields | Section |
|---|---|---|---|
| `direct_candidates` | host to guest | `candidates`, `cert_fingerprint`, `upgrade_token`, `expires_in` | 11.1 |
| `transport_moved` | host to guest, on the pipe | `to` (`"direct"` or `"iroh"`) | 11.3 |
| `keepalive` | either | none: `{"type": "keepalive"}` | 9.1 |
| `session_ended` | host to guest | `reason`: `"access_revoked"`, `"device_revoked"`, `"ended_by_host"`, `"device_log_rollback"`, `"device_log_unavailable"`; the host then closes the transport. Internal causes (a grace period that ran out, a protocol error) are sent as `ended_by_host`. | 6.6, 11.5 |
| `role_changed` | host to guest | `role` | 11.5 |
| `iroh_candidates` **(phase 4)** | host to guest | 14.3 | 14.3 |
| `error` | either | `code`, `message` | 10.4 |

### 10.6 Rekeying

Each side rekeys its **sending** direction after **65536** transport messages sent since the last rekey, or after **30 minutes** since the last rekey, whichever comes first. To do so, it:

1. Sends a `REKEY` frame encrypted under the current key.
2. Calls `TransportState::rekey_outgoing()`.

When a receiver decrypts a `REKEY` frame, it calls `rekey_incoming()` before decrypting the next frame. WebSocket delivers frames in order, so the two ends stay in step. Noise nonces are never reused, and with this schedule the 64-bit nonce cannot run out.

## 11. Direct upgrade and logical sessions

### 11.1 Candidates and token

If the host offers direct connections, it sends this after both hellos, if both hellos list `direct_wss` and the relay advertised `direct_wss`. The listener is a **relay-mode** WSS listener of its own, not the "Share this machine" server: it binds only when a session first gets this offer (never at launch), binds only the addresses it offers (never the wildcard), each on its own port (ephemeral by default), and stops once no session holds a live upgrade token or a direct connection. It runs no mDNS and no pairing, and accepts only `relay_upgrade` (11.2).

```json
{"type": "direct_candidates",
 "candidates": [{"host": "192.168.1.20", "port": 7683}, {"host": "studio.local", "port": 7683}, {"host": "fd12:3456::20", "port": 7683}],
 "cert_fingerprint": "b00724f2cdfd2ddab21a9963967f35eaf8268c48360a4b656bce4d11a20a5afb",
 "upgrade_token": "VVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVU",
 "expires_in": 120}
```

- Candidates travel **inside Noise**, not through the relay. The relay learns no LAN addresses, and cannot substitute an address or certificate fingerprint to send the guest, and its upgrade token, to a listener it controls.
- There are at most 8 candidates, in the host's preference order. `host` is an IP literal or a DNS name. The current host offers only IPv4 LAN literals, private ranges first, with no loopback or link-local addresses.
- The guest drops any candidate that cannot be another machine before probing (loopback, link-local, unspecified and multicast IP literals, IPv4-mapped forms included, and `localhost` names), so a host cannot point its guest at the guest's own services.
- `upgrade_token` is 32 random bytes, single use, valid for `expires_in` seconds (120), and bound by the host to (`session_id`, `guest_device_id`). The host keeps only its SHA-256. Sending a new `direct_candidates` message invalidates the previous token. The host sends one offer per pipe attachment (each connect or resume); re-offering after a network change is not implemented yet (11.4).

### 11.2 Upgrade authentication on the WSS listener

The guest probes every candidate in parallel. Each probe has a **5 s** connect timeout, and the whole attempt is capped at **10 s**. A probe connects to `wss://host:port` and requires that the certificate fingerprint equals `cert_fingerprint`, with the existing TOFU-capturing verifier. The first probe to pass the fingerprint check wins, and the others are closed. The winner sends the existing `authenticate` method with a new, additive parameter:

```
direct_upgrade = prefix("direct-upgrade")   bytes[34]
               || upgrade_token             bytes[32]
               || session_id                uuid
               || guest_device_id           bytes[32]
               || host_device_id            bytes[32]
               || cert_fingerprint          bytes[32]   raw SHA-256 of the certificate the guest saw
```

```json
{"id": 0, "method": "authenticate",
 "params": {"relay_upgrade": {
   "v": 1,
   "token": "VVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVVU",
   "session_id": "0190f5a3-0000-7000-8000-000000000002",
   "device_id": "JUO5L_EJVRFHatyDadtt3JM2ZaEZeN2hQE7hBmypVZ0",
   "signature": "mk7owXgCylC84Rjf1KOLrHSyWR8wGB9agEkfyJ5fH6ktoIXG19Ru8pIq0zTZDPp9kHGnmbOtPfgjSWsZfLWoCw"}}}
```

The host accepts only if:

- the token is known, unexpired and unused. It is consumed when first presented, **before** the checks below, so a failed attempt also uses it up;
- `session_id` and `device_id` match the token's binding, as the host recorded it for its own live session. The request's `device_id` is only compared, never trusted;
- the guest device is still active and still has a role;
- `signature` verifies over `direct_upgrade`, built with the host's **own** certificate fingerprint. A guest that was sent to a different certificate fails here, even if the token leaked.

The guest signs the fingerprint of the certificate from its own TLS handshake, not the one it was sent; once pinning passed the two are equal, and the proof binds what the guest actually saw.

On success it replies:

```json
{"id": 0, "result": {"server_name": "Studio Mac", "session_id": "0190f5a3-0000-7000-8000-000000000002", "resumed": true}}
```

This is additive to `src-server/src/ws.rs`. The `session_token` and `pairing_token` paths and their error codes are unchanged. The relay-mode listener refuses `session_token` and `pairing_token` with the same `-2`, and the Share server (which has no relay context) answers `relay_upgrade` as an older server does. An older server that does not know `relay_upgrade` finds neither token and returns the existing `{"code": -2, "message": "Authentication failed (1/3)"}`. The guest treats **any** error, timeout or fingerprint mismatch as "no direct path" and stays on the pipe. A relay-upgraded connection issues no `session_token` and does not appear in the server's paired-sessions list. Its lifetime is the logical session's.

### 11.3 Logical session and cutover

A **logical session** is identified by `session_id`. It is chosen by the host in the connect response and outlives any single transport. It owns everything the existing server ties to a connection: the event subscription, the opened PTYs (today `serve_authenticated` in `src-server/src/ws.rs` closes them when the socket ends), and the caller identity and role. Pending permission prompts are **not** per connection. They belong to the agent session (`AgentSessionState::pending_permissions`) and are visible to every authorised client, so a transport swap does not touch them. Exactly one transport carries the session's events at a time.

Cutover from pipe to direct:

1. The upgrade succeeds on the direct socket. **Before** it sends the `authenticate` result, the host makes the direct socket the session's event transport and sends `CONTROL {"type": "transport_moved", "to": "direct"}` on the pipe. That message is the last event the pipe carries. The pipe then hands its own event subscription to the direct socket, exactly once, so no event is lost or sent twice; if nothing is handed over within 5 s (or no transport was attached), the direct socket subscribes afresh and reports the gap as `server-events-dropped`. If `transport_moved` cannot be queued, the host aborts the pipe, and the guest takes the pipe-lost path in step 3. The direct socket sends `relay-role-changed` with the current role when it starts (11.5), since a role change during the cutover reaches neither transport otherwise.
2. Responses to requests that arrived on the pipe are still sent on the pipe.
3. The guest sends all new requests on the direct socket after the `authenticate` result. It buffers events that arrive on the direct socket until it has read `transport_moved` from the pipe, then processes the pipe's remaining frames, then the buffer. This preserves event order. If the pipe dies before `transport_moved` arrives, the guest cannot know whether events were lost between the last pipe frame and the cutover. It then processes the buffered direct events immediately, treats the gap as `server-events-dropped` (resyncs from snapshots as it does today), and continues on the direct socket. The buffer is capped at 4096 events, the same as the host's event channel. Overflow is handled the same way.
4. The guest closes the pipe (WebSocket 1000) once `transport_moved` has arrived and no pipe request is outstanding, or after **30 s** (the drain window). Requests still outstanding then get up to one request timeout more; whatever is left after that fails with the existing "connection closed, the request may still have completed" error (`-3`). The host applies the same rule to a moved pipe on its side: it answers the requests the pipe carried for the drain window, extended while any is still running by at most one request timeout, reading nothing new in the extension, then closes it.
5. A moved transport stops at once when the session ends, whether or not the guest closed it, and a request that arrives after the end is refused (`-1`, "the relayed session ended").
6. If the pipe dies before the guest has the `authenticate` result, the guest drops the direct socket and the logical transport closes; the caller resumes (11.4). A guest that reads `transport_moved` with no direct socket and no attempt in flight (the result was lost) closes the pipe at once and resumes, rather than waiting on a silent pipe.

### 11.4 Resume and fallback

- When every transport of a logical session is gone, the host keeps the session for a **60 s grace period**. After that, it closes the session's PTYs and drops it, which matches today's per-connection behaviour, with a delay.
- **Fallback.** If the direct socket drops, the guest sends a new `connect_request` with `resume_session_id = session_id`. If the host still holds that session for this guest device **and** this guest account, it accepts with the **same** `session_id`, and its hello carries `"resumed": true`. If the session ended because access went away (`access_revoked` or `device_revoked`), the host denies with `no_access` (1), so the guest does not start a new session only to be refused. Otherwise it denies with `resume_unknown` (4), and the guest starts a new session. The host remembers why a session ended for 10 minutes after dropping it, and tells only that session's own guest. On resume, the host sends `server-events-dropped` first, so the client resyncs from snapshots as it does today. The current host does not buffer events per detached session, so it always sends it on resume. A new direct upgrade may follow.
- **The re-check on resume** (11.5) is part of the resume itself. Verifying the offer fetches the guest's log against the pin (8.2 step 3). The guest's `hello` head is then checked (6.6). Just before serving, the host checks the session against its pin **as it is at that moment**: the guest device must still be active, and the account must have no rollback floor. The last check also covers a new session whose offer was verified against an older pin. A session that fails it ends with `device_revoked` or `device_log_rollback`.
- Direct probing is retried when new `direct_candidates` arrive or the guest's network changes, and at most once per 60 s. The current host sends candidates once per pipe attachment and does not yet re-send them after its own network changes; a resume brings a fresh offer.
- Without a relay, or with a host that does not run the WSS listener, sessions stay on the pipe. This is fully functional, only slower.

### 11.5 Access changes reach live sessions

The host is the authority (B12), so it MUST apply access changes to **every live logical session** of the affected guest, whether it is on the pipe, on direct WSS or (phase 4) on iroh. It does so at once, not at the next connect.

- **Role change** (grant edited): the host re-applies the new role to the session's caller from the next request on, and sends `role_changed` `{"role": "viewer"}`. Requests already running finish under the old role. A changed scope applies the same way, with no notice of its own (the guest re-reads its data on the next `load_initial_data`); terminals the session opened in workspaces outside the new scope are closed.
- **Grant removed**, guest device revoked in a verified log, or guest account identity changed: the host sends `session_ended` with the matching reason (`access_revoked`, `device_revoked` or, for a changed identity, `device_log_rollback`), closes every transport of the session, and closes its PTYs at once with no 60 s grace. It also refuses resume.
- **On direct WSS** there is no Noise control channel, so the same notices are sent as ordinary events: `{"event": "relay-session-ended", "payload": {"reason": "access_revoked"}}` and `{"event": "relay-role-changed", "payload": {"role": "viewer"}}`. Older clients ignore unknown events, and the host closes the socket anyway. A direct socket also sends `relay-role-changed` once when it starts, with the role at that moment (11.3 step 1); a guest treats a role equal to the one it holds as no change.
- **Over a real relay, a revoked guest learns why from the relay.** The relay closes a revoked device's control socket and pipes with `4010` (6.5), usually before the host's `session_ended` can reach it, so the guest names the reason itself (D58). It reports `device_revoked` when the pipe that carries the session closes with `4010` **and** its own control socket said so too: it closed with `4010`, received `device_revoked` for this device, or was refused with `device_revoked` when it tried to reconnect (the stop reason of 7.2). What the control socket said stands until the same client opens a socket again. A session does not follow a client started later (the relay turned off and on), so there it stands until the session ends. The pipe's `4010` alone is not enough, because both ends get it when the host is the revoked device; the control socket's `4010` alone is not enough either, because revoking only a device's tokens (5.1) sends it too. The two closes travel on separate connections, so after a pipe `4010` the guest waits up to 2 s for its control socket. A pipe that closes with no usable code counts only together with the `device_revoked` push. A device whose own user is signing it out, or removing the relay from it, reports no reason. A `session_ended` from the host always wins, and a session that moved to direct WSS is not judged by its pipe. This reason is the relay's word: it is shown to the user and nothing more. Forgetting the account still takes the verified log (6.5).
- **Detecting revocation:** the host re-validates the guest's log (6.6) when it receives `device_log_updated` for the guest account or `device_revoked` for one of its devices, on every resume (11.4, which describes how), whenever a fetch made while verifying an offer moved the account's pin, after it has missed relay events, whenever its control socket is back and both its topics are joined (the relay does not repeat what it broadcast meanwhile), and at least every **10 minutes** while any session of that account is live. This matters most on direct transports, which the relay no longer sees. If the host cannot fetch the log, for example because the relay is down, existing sessions continue and the check is retried, with no limit on how long. That includes a host whose own socket the relay keeps refusing (7.2): its re-checks keep running and failing, and the first one after a slow retry got through ends the session of a revoked guest. Missing log data never grants access: a new session or resume whose `hello` head cannot be checked is refused with `device_log_unavailable` (6.6).
- **Session list:** the host keeps a list of live logical sessions (guest account, device name from the log, fingerprint, role, transport (`pipe` or `direct`), start time) that its UI can show. The user can end any session from it (reason `ended_by_host`).
- **Implementation note:** the role code (#1112) resolves the caller once, at authentication. Hosts MUST make the caller's role in a live session updatable, for example through a shared per-session cell that each dispatch reads, so that these rules hold.

### 11.6 Attribution and workspace presence (phase 2)

Both run inside the session as ordinary RPC and events, the same on the pipe, on direct WSS and on a paired (non-relay) connection. The relay sees neither.

**Attribution.** The host records the author of every `send_chat_message`, `send_chat_photos`, `steer_queued_chat_message`, `submit_agent_answer`, `submit_agent_approval` and `submit_plan_approval` that a guest sends. The author is the session's caller, never a request field: for a relayed session the guest's account id, the account fingerprint of its pinned log (6.3, the identity), the device id and device name from that log, and the account name from the connect offer, kept as an unverified label only; for a paired device the name it paired with. An action from the host's own user records nothing, so anything without a record, including history from before attribution, is the host user's. A `rename_chat_session` is recorded the same way, and refused when it cannot be, unless it comes from a device of the host's own account or a paired device with the Owner role. Each record also keeps whether its author held the Owner role over the whole machine at the time. That does not make another account's words the owner's: a factory lead is not given them as the owner's, whatever role the account held (D101). Nor is it given prompts the host sent by itself (scheduled tasks, review notes, agent events), since the host does not keep who asked for them. A title that the agent of another chat set is recorded too, as an `agent`'s, and is not the owner's either. The host also records who called `factory_owner_action_complete`, `factory_review_loop_answer`, `factory_task_request_changes` and `factory_task_create`, in the factory's own log: each event the call writes carries `data.decided_by`, `{"author": …, "is_owner": bool}`, with `author` as on a chat message. No `decided_by` means the host's own user. `is_owner` is true for a device of the host's own account and a paired device with the Owner role, and the lead is told that the owner answered only then; another account's Owner may answer, and the answer counts, but as that person's. A fork copies the messages with their records under the new message ids, and with the answers and verdicts up to the last copied message; the source's records, and so the answers to a repeated `message_id`, stay as they are. A fork from before authors were copied has none: what it copied is not given to a factory lead as the owner's, though history still shows it without an `author`.

- The host gives every prompt and steer a `message_id` before the role check: the client's (`message_id`, or `messageId`) when it sent a non-empty one, a fresh UUID otherwise. It records the author against that id **before** the host writes the message, so the message never exists without its author. If the call fails and the message was never written, the record is dropped; a host may queue a steer and write it later, so a call that succeeded keeps it. A host that gives up on a queued message (a stop, a reset, a dead agent, or a sender who may not prompt the chat any more when its turn comes) drops the record too, so the `message_id` can be sent again.
- A `create_review_workspace` from a guest records its author against the prompt the host writes for it.
- `attachments` of a `send_chat_message` or a steer is a list of `{filename, media_type, data_base64}`. Before it records or stores anything, the host refuses the whole message (`Attachment <n>: …`, code -1) unless there are at most 20 and every one passes: a supported type (PNG, JPEG, GIF, WebP, SVG, PDF, plain text, CSV, Markdown, JSON) within its size cap, content that matches the claimed type (the signature for a binary type, an `<svg>` root element, UTF-8 for text), and a `filename` that is a name of at most 255 bytes, without `/`, `\` or control characters. Other fields are ignored. This holds for every remote caller, whatever its role (D104). A headless server checks them too but does not hand attachments to the agent.
- A guest that got no reply sends again under the same `message_id`. The host answers a `message_id` it has seen before it runs the call. "The same sender" is the same pairing, or the same account, fingerprint and device over the relay (any session). The three error texts are wire format: released clients match on them.

  | The `message_id` is | `send_chat_message` | `send_chat_photos` |
  |---|---|---|
  | stored in this chat by the same sender | error `UNIQUE constraint failed: chat_messages.id`; the guest reads it as sent | `{"ok": true, "duplicate": true}` |
  | the same sender's send to this chat that is still running (for `send_chat_message`: and has not stored its message) | error `A send with this message_id is still in progress; retry in a moment`; the guest keeps the id and retries | the same error, also once the message is stored, since a failed photo send removes it |
  | recorded for the same sender and chat, but no message was written and nothing is running (the host quit, or the call was cancelled) | runs | runs |
  | of another chat or another sender, the host's user included | error `That message id is already in use`, without saying whose, so a guest cannot claim someone else's message or learn of it | the same error |

  A steer's record is never taken over, since the host may still hold the steer in its queue: a repeat of an unwritten steer is refused as in the last row. A guest MUST NOT read any text but the first as sent.

  A headless server that already accepted a `send_chat_message` and has not stored it yet, because it waits in its queue or is just being sent from there, answers a repeat from the same sender as it answered the first. It neither queues nor sends it again, and keeps its record.
- Answers and approvals are recorded against `(chat, tool_use_id)` once they succeeded.
- Chat history (`load_chat_history`, `get_chat_snapshot`, the desktop's history pages) carries an `author` on each message that has one: `{"kind": "relay", "account_id", "account_fingerprint", "device_id", "device_name", "display_name"?, "own_account"}` or `{"kind": "paired_device", "device_name"}`. Older clients ignore it. A message without `author` is the host user's, except one the guest sent itself; a guest that does not know whether the host records authors (it has not answered `presence.update`) keeps showing unattributed messages as its own, as before attribution. Clients MUST accept an `author.kind` they do not know and show it as another device: `agent` and `factory` are reserved for messages of later releases. Device and account names are stored without control or Unicode format characters (bidi controls, zero-width characters) and at most 64 characters.
- With the host setting `relay_name_authors_for_agent` on (off by default; a `relay_` setting, so no remote caller can write it), the prompt the agent receives starts with one line naming a remote author. Names in it are reduced to printable text without brackets, quotes or newlines, and at most 48 characters, and a relay-supplied name is called unverified. A line of the prompt that starts with `[Claudette:` (any case, ignoring leading whitespace, format characters such as zero-width or bidi controls, and full-width forms such as `［`) is prefixed with `(quoted by the sender)`, so only the host's line reads as one. The stored message stays as sent.

**Workspace presence.** Who is viewing a workspace, typing in one of its chats, or in one of its terminals. It is small, frequent and droppable.

| Method | Minimum role | Scope | Params | Result |
|---|---|---|---|---|
| `presence.update` | Viewer | `workspace_id` in scope | `workspace_id`, `chat_session_id`?, `typing`?, `in_terminal`? | `{"you": <key>, "presence": <workspace-presence>}` |
| `presence.leave` | Viewer | none | `{}` | `{"ok": true}` |

- A report lasts **30 s**; clients report every **10 s** while they show a workspace, at once on a chat switch, when typing starts (at most every 2.5 s) and when a terminal gains or loses focus. "Typing" lasts **6 s** after the report that set it. A participant is in one workspace at a time.
- The host drops `typing` from a caller below Collaborator and `in_terminal` below Operator, and drops a `chat_session_id` that is not a chat of `workspace_id`, for its own user's reports too. It refuses a report whose `workspace_id` is not a workspace it holds, or whose ids are longer than 128 bytes.
- One participant causes at most one `workspace-presence` event per **250 ms**, counting both reports and leaves; a change that comes sooner is published with the host's next sweep (every 2 s).
- The participant key is opaque (`p-` and 16 hex digits derived from the session id), so one guest never learns another's session id. The host's own user is `"local"`. The host forgets a participant when it sends `presence.leave`, when its session ends or its paired socket closes, and otherwise when its report runs out.
- Whenever what a workspace shows changes, the host publishes `workspace-presence` with `{"workspace_id", "participants": [{"key", "author", "chat_session_id", "typing", "in_terminal"}]}`, `author` as in history and `null` for the host's user. Its minimum role is Viewer, and it carries `workspace_id`, so a caller with a narrower scope receives it only for workspaces in its scope. Participants carry flags and names only, never terminal content.
- A transport whose guest falls behind drops `workspace-presence` events without counting them toward `server-events-dropped`: the next report replaces them.
- A host without presence answers `Unknown method`; guests ignore errors from both methods.

## 12. Teams and invites (phase 2)

### 12.1 What the relay stores

Teams are for visibility and reachability only. Roles stay on the host (B12). The relay stores:

- `team(team_id, name, created_by_account_id, owner_account_id, created_at)`
- `membership(team_id, account_id, joined_at)`
- `shared_device(team_id, device_id, account_id)`: devices whose owner chose to show them to the team. The default is none. A row hangs off its account's membership.
- `invite(invite_id, team_id, inviter_account_id, inviter_device_id, target_account_id?, secret_hash?, expires_at, used_at, used_by_account_id, declined_at)` plus the signed invite record. Exactly one of `target_account_id` and `secret_hash` is set. A row hangs off its inviter's membership.

The relay can see team names, membership, the owner, which devices are shared, invites (who invited whom, used or declined), and when members are online. It cannot see what members do in sessions.

**Owner (D50).** The creator starts as the team's owner. Only the owner may rename the team or remove members, and the owner cannot remove itself. Any member may invite and may share its own devices. An owner who leaves hands the team to the longest-standing member (earliest `joined_at`). The last member to leave deletes the team. Ownership controls relay-side membership and visibility only. It is not a host role and grants nothing on any device (B12): hosts still decide every session by their own grants.

**Leaving and removal (D51).** One transaction deletes the membership, and with it the member's shared devices and the invites the member created. Unused invites addressed to the member go too. A removal also deletes every unused link invite of the team, since the removed member may hold another member's link. From that commit on, the former member has no team presence, no `team_list` entry, no team-based log reads (6.6) and no team-based reachability (8.2). The relay does **not** cancel pending connect requests or close live pipes between the former member and team devices. The host is the authority (11.5), and the former member may still reach some of those devices through another team.

**Invite life.** A successful redeem deletes the joiner's other unused targeted invites to that team. An invite is void once its inviter device is no longer active in the inviter's current log epoch (revoked, or the account recovered, 5.2). Such invites are not deleted, but a redeem refuses them and they neither count toward the open-invite caps (15) nor appear in `team_list`. Expired invites are kept one more day, so a late redeem still gets `invite_expired`, then deleted.

### 12.2 Events on `device:<id>`

| Event | Payload | Reply | Who may send it |
|---|---|---|---|
| `team_create` | `{"name"}` (1 to 64 bytes) | `{"team_id"}` | Any device. The caller's account becomes owner and only member. |
| `team_rename` | `{"team_id", "name"}` (1 to 64 bytes) | `{}` | The owner. |
| `team_invite_create` | `{"team_id", "target_account_id"?, "invite": "<record b64url>", "signature"}` | `{"invite_id"}` | A member's device; the record's inviter device is the sender. |
| `team_invite_redeem` | `{"invite_id", "secret"?}` | `{"team_id", "name", "invite": {...}, "inviter": {"account_id", "display_name"}}` | The holder of the link secret, or the invite's target. |
| `team_invite_decline` | `{"invite_id"}` | `{}` | The invite's target. |
| `team_leave` | `{"team_id"}` | `{}` | A member. |
| `team_remove_member` | `{"team_id", "account_id"}` | `{}` | The owner, for another member. |
| `team_share_device` | `{"team_id", "shared": true \| false}` | `{}` | A member's device, for itself. |
| `team_list` | `{}` | `{"teams": [{"team_id", "name", "owner_account_id", "members": [{"account_id", "display_name", "head"}], "shared_devices": [{"account_id", "device_id"}]}], "invites": [{"invite_id", "team_id", "name", "inviter": {"account_id", "display_name"}}]}` | Any device. |

`team_list` returns only the caller's teams. `shared_devices` lists only devices active in their account's current log epoch. A member's `head` is `null` when that account's log is empty, for example right after a recovery and before the new root is posted. `invites` lists the caller's pending targeted invites: unused, undeclined, unexpired and not void (12.1). Pushes are not re-delivered (7.3), so a client re-reads `team_list` on every (re)connect to see invites it missed.

Relay pushes:

- `team_invited` `{"invite_id", "team_id", "name", "inviter": {"account_id", "display_name"}}` goes to every active device of a targeted invite's account.
- `team_member_joined` `{"team_id", "account_id", "display_name", "head"}` and `team_renamed` `{"team_id", "name"}` go to every active device of every member.
- `team_member_left` `{"team_id", "account_id", "reason", "owner_account_id"}` goes to every active device of every remaining member **and** of the former member. `reason` is `left` or `removed`. `owner_account_id` is the owner after the change, so a hand-over reaches the new owner and every client, or `null` when the last member left and the team was deleted.

Errors, besides `feature_disabled` (3.2) and `rate_limited` (15):

- A team id that is unknown, malformed or not the caller's team is `unauthorized`, so team ids cannot be probed. (`team_invite_create` answers a malformed team id with `invalid_request`.) So is an owner-only action by another member, a share by a non-member, and removing an account that is not a member. Removing oneself, or any malformed field, is `invalid_request`.
- `team_create` and `team_invite_redeem` refuse with `too_many_teams` past the per-account cap (15).
- `team_invite_create` checks, in this order of concern: the record parses exactly (12.3); its origin, team, inviter account and inviter device match the socket and payload; exactly one of target and secret hash is set, and the target matches `target_account_id`; `expires_at` is in the future and at most 7 days ahead (with the 120 s skew allowance of 2.5); the signature verifies under the sending device; the sender is a member; a target exists and is not yet a member (`already_member`); the team's open-invite cap, one open invite per (team, target), and the per-target cap across teams (all `too_many_invites`); the `invite_id` is not already stored. A record that does not match, an unknown target, an `invite_id` already stored or an expiry too far ahead is `invalid_request`; a bad signature is `signature_invalid`.
- `team_invite_redeem` first requires the caller to hold the link secret (SHA-256 match) or be the target, before anything about the invite is revealed; otherwise, and for an unknown `invite_id`, it is `invalid_invite`. A targeted invite redeemed **with** a `secret` is refused the same way. Then, in order: used or declined is `invalid_invite`; expired is `invite_expired`; an inviter device no longer active (12.1) is `invalid_invite`; then `already_member`, `team_full` and `too_many_teams`, none of which use up the invite. Redeeming is exactly once.
- `team_invite_decline` of an invite that is not the caller's, or is used, declined or expired, is `invalid_invite`.

Examples:

```json
["4", "50", "device:A6EH...", "team_create", {"name": "Platform"}]
["4", "50", "device:A6EH...", "phx_reply", {"status": "ok", "response": {"team_id": "0190f5a6-0000-7000-8000-000000000001"}}]

["4", "51", "device:A6EH...", "team_invite_create",
 {"team_id": "0190f5a6-0000-7000-8000-000000000001", "target_account_id": null,
  "invite": "<base64url of team_invite>", "signature": "<base64url>"}]
["4", "51", "device:A6EH...", "phx_reply", {"status": "ok", "response": {"invite_id": "0190f5a6-0000-7000-8000-000000000004"}}]

[null, null, "device:JUO5...", "team_invited",
 {"invite_id": "0190f5a6-0000-7000-8000-000000000004", "team_id": "0190f5a6-0000-7000-8000-000000000001", "name": "Platform",
  "inviter": {"account_id": "0190f5a2-...", "display_name": "Sean"}}]

["4", "52", "device:JUO5...", "team_invite_redeem", {"invite_id": "0190f5a6-0000-7000-8000-000000000004", "secret": "<base64url>"}]
["4", "52", "device:JUO5...", "phx_reply",
 {"status": "ok", "response": {"team_id": "0190f5a6-0000-7000-8000-000000000001", "name": "Platform",
  "invite": {"record": "<base64url of team_invite>", "signature": "<base64url>"},
  "inviter": {"account_id": "0190f5a2-...", "display_name": "Sean"}}}]

[null, null, "device:A6EH...", "team_member_joined",
 {"team_id": "0190f5a6-0000-7000-8000-000000000001", "account_id": "0190f5a7-...", "display_name": "Kim",
  "head": {"seq": 0, "hash": "<entry_hash b64url>"}}]

[null, null, "device:A6EH...", "team_member_left",
 {"team_id": "0190f5a6-0000-7000-8000-000000000001", "account_id": "0190f5a7-...", "reason": "left",
  "owner_account_id": "0190f5a2-7c3e-7b1a-9d2e-3f4a5b6c7d8e"}]

["4", "57", "device:A6EH...", "team_rename", {"team_id": "0190f5a6-0000-7000-8000-000000000001", "name": "Platform team"}]
["4", "57", "device:A6EH...", "phx_reply", {"status": "ok", "response": {}}]

[null, null, "device:A6EH...", "team_renamed", {"team_id": "0190f5a6-0000-7000-8000-000000000001", "name": "Platform team"}]

["4", "58", "device:A6EH...", "team_remove_member",
 {"team_id": "0190f5a6-0000-7000-8000-000000000001", "account_id": "0190f5a7-0000-7000-8000-000000000009"}]
["4", "58", "device:A6EH...", "phx_reply", {"status": "ok", "response": {}}]

["4", "60", "device:JUO5...", "team_invite_decline", {"invite_id": "0190f5a6-0000-7000-8000-000000000004"}]
["4", "60", "device:JUO5...", "phx_reply", {"status": "ok", "response": {}}]

["4", "53", "device:A6EH...", "team_share_device", {"team_id": "0190f5a6-0000-7000-8000-000000000001", "shared": true}]
["4", "53", "device:A6EH...", "phx_reply", {"status": "ok", "response": {}}]

["4", "55", "device:A6EH...", "team_share_device", {"team_id": "0190f5a6-0000-7000-8000-000000000001", "shared": false}]
["4", "55", "device:A6EH...", "phx_reply", {"status": "ok", "response": {}}]

["4", "56", "device:A6EH...", "team_list", {}]
["4", "56", "device:A6EH...", "phx_reply",
 {"status": "ok", "response": {"teams": [
   {"team_id": "0190f5a6-0000-7000-8000-000000000001", "name": "Platform",
    "owner_account_id": "0190f5a2-7c3e-7b1a-9d2e-3f4a5b6c7d8e",
    "members": [
      {"account_id": "0190f5a2-7c3e-7b1a-9d2e-3f4a5b6c7d8e", "display_name": "Sean", "head": {"seq": 1, "hash": "px5MxQeJYVaSG_fmMs3gSI914JyTNfdHGzR4Jq3O3No"}},
      {"account_id": "0190f5a7-0000-7000-8000-000000000009", "display_name": "Kim", "head": {"seq": 0, "hash": "<entry_hash b64url>"}}],
    "shared_devices": [
      {"account_id": "0190f5a2-7c3e-7b1a-9d2e-3f4a5b6c7d8e", "device_id": "A6EHv_POEL4dcN0Y50vAmWfk1jCbpQ1fHdyGZBJVMbg"}]}],
   "invites": []}}]

["4", "54", "device:A6EH...", "team_leave", {"team_id": "0190f5a6-0000-7000-8000-000000000001"}]
["4", "54", "device:A6EH...", "phx_reply", {"status": "ok", "response": {}}]

["6", "1", "team:0190f5a6-0000-7000-8000-000000000001", "phx_join", {"app_version": "0.31.0"}]
["6", "1", "team:0190f5a6-0000-7000-8000-000000000001", "phx_reply", {"status": "ok", "response": {}}]

["6", "6", "team:0190f5a6-0000-7000-8000-000000000001", "phx_close", {}]
```

`team_share_device` applies to the sending device. In `team_list`, `display_name` and `head` are relay-supplied hints. Clients fetch and validate each member's log (6.6) before trusting any device, and use `head` only to notice that a pinned log has moved. The limit of that shortcut: while the relay keeps reporting the pinned head, the client does not re-read the log, so a relay that hides a revocation can keep a revoked device of a teammate listed in a team for as long as it likes. Connecting to a contact's device (phase 2) always re-reads the log and checks that the device is active in it, so the shortcut never lets a revoked device in. A targeted invite has `target_account_id` set and is redeemed without `secret`.

Team presence on `team:<team_id>` uses the same Phoenix Presence frames as 7.5, keyed by `device_id`, plus `account_id` in the meta. It contains only shared devices. Any socket of a member account may join, and a client joins `team:<id>` for each of its teams to appear in team presence. The join payload may carry `{"app_version": "0.31.0"}`, as on `user:` (7.5); without it, `app_version` is `null`. `connectable` follows the device's `presence_update`. Unsharing drops the device from the team's presence at once, and the channel stays. Leaving or removal stops every `team:<id>` channel of that account with `phx_close` (7.3), which drops its presence.

### 12.3 Invite record and link

```
team_invite = prefix("team-invite")    bytes[31]
            || relay_origin            str16
            || invite_id               uuid      generated by the inviter
            || team_id                 uuid
            || inviter_account_id      uuid
            || inviter_device_id       bytes[32]
            || target_account_id       uuid      16 zero bytes for a link invite
            || secret_hash             bytes[32] SHA-256 of the link secret; 32 zero bytes for a targeted invite
            || expires_at              ts_ms
```

The inviter's device signs it. Every invite, link or targeted, is single use and expires in at most 7 days (the relay allows the 120 s skew of 2.5 on top). The client refuses a redeemed record whose `expires_at` plus 120 s has passed, whatever the relay accepted. A **link invite** looks like:

```
https://relay.example.com/i/0190f5a6-0000-7000-8000-000000000004#v=2&k=<secret b64url>&fp=805508403813966578202400048639&a=0190f5a2-7c3e-7b1a-9d2e-3f4a5b6c7d8e&t=0190f5a6-0000-7000-8000-000000000001
```

The fragment never reaches the relay over HTTP. Its fields: `v` = link version (`2`), `k` = 32-byte secret, `fp` = inviter account fingerprint without spaces, `a` = inviter account id, `t` = team id. Version 2 is the only link format (D72): a link without `v=2`, or without `a` or `t`, is malformed and refused. (An earlier `#k=..&fp=..` form never shipped.) If the link is opened in a browser, `GET /i/<invite_id>` shows a page that only tells the user to paste it into Claudette, and says nothing about the invite or the team. With `teams` off it returns `404 feature_disabled` (3.2) instead. There is no browser guest (B9). The recipient's app:

0. Before sending anything, binds `fp` to account `a` and persists it (per relay origin and account): from then on, `a` is pinned on first use, through this redeem or any team, only if its root has that fingerprint. The binding is **tentative** until a redeem of a link with that fingerprint passes every check below, which **confirms** it. A later link for `a` with another fingerprint replaces a tentative binding. Nothing the relay answers drops or weakens a binding, an error reply such as `invalid_invite` included: the relay chooses which failure the client sees, so a binding dropped on one of its answers would let it turn a link back into trust on first use (D74). A link naming `a` with a made-up secret and a wrong `fp` therefore blocks `a` on that device until the user recovers it as below. A confirmed binding is never replaced: a link with another fingerprint for `a` is refused (`fingerprint_bound`, client-side) before anything is sent. The user may forget a binding on their own device only by typing the fingerprint `a` reads out to them over another channel (D74). The client fetches and verifies `a`'s log and acts only when the typed fingerprint is the fingerprint of that log: it then lifts a refusal of `a` (which only a contradicted link causes), binds that fingerprint, confirmed, and records `a` as verified by comparison. If the typed fingerprint is instead the binding's own, the relay is serving a different key than the link, and nothing changes (`served_key_differs`, client-side); any other fingerprint also changes nothing. A refusal of `a` is lifted only by this typed comparison or by a later redeem whose link fingerprint `a`'s served log matches and which passes every check; replacing or forgetting a binding never lifts one. While `a` is pinned, the typed comparison runs against the pin, so an identity change of `a` fails it and is recovered through the identity-change flow (below), and a pin of `a` still checks every redeem. Accepting an identity change of `a` after an out-of-band comparison replaces a binding for `a` with the new fingerprint, confirmed. It also notes the teams this account is in now: those `team_list` lists now, those in the client's cached list, and every team known on this device (below; persisted, and forgotten only when the user leaves the team on this device or it is quarantined; a leave whose reply was lost, or that was refused with `unauthorized`, counts only if the first `team_list` read after it with no redeem running no longer lists the team, and a rejoin in between voids it, as does accepting any targeted invite whose checks could not run; the leave is persisted from before it is sent, so that list may be the first one after a restart), so a relay that hides a team, from that one read or for longer, cannot make it look new.
1. Redeems with `secret`, and checks that the record and the reply name account `a` and team `t`, and that the record has not expired.
2. Fetches the inviter's log, and checks that the root's fingerprint equals `fp`. It **fails hard** if it does not.
3. Verifies the invite signature under `inviter_device_id`, which must be active in that log, and checks `SHA-256(secret) == secret_hash`.
4. Pins the inviter's account, recorded as verified by the link.

If any step fails, or its outcome cannot be read (the relay unreachable mid-way included), the app **quarantines** every team listed now that was not listed before the redeem, and team `t` unless it was listed before (whether or not the relay lists or names it now): it persists them, never shows them, never pins a member through them on first use, and leaves them (again at each sync while the relay lists them). If `a`'s log contradicted `fp`, it also refuses `a`, persistently, for first-use pins; a later link with the same fingerprint whose checks pass lifts that refusal.

**Nothing that only the reply or its record names is refused or quarantined.** A team or an inviter that appears only in the record or the reply (a rewritten reply can name an innocent account, or one of the user's own teams) is neither refused nor left; only `a`, `t` and the teams that really appeared are acted on. Accepting a targeted invite follows the same rule, with the team the pending invite was shown for in place of `t`. The client accepts only an invite the relay lists, and a reply that names another team is a failed check. If a check of the reply fails, that team (unless the account was in it before) and the teams that appeared since the redeem began are quarantined and left, and no account is refused. If the relay refuses the redeem itself (`team_full`, say), only teams that appeared are: the user may yet accept on another device, and quarantining the invite's team here would take the account out of it again. An error that only means a check could not be run (a lost reply, the relay unreachable mid-way, `rate_limited`, a local database error) is not a failed check for a targeted invite: the membership is kept and the inviter is pinned on first use at the next sync, as for any teammate, since a targeted invite carries no fingerprint to protect (6.7).

When the team list cannot be read after a failure, the next sync does the comparison. What the client can name by then is quarantined at once, whether or not the relay lists it then or later: team `t`, or the targeted invite's, and any team a sync showed while the redeem ran. The pending comparison itself is kept in memory only and ends with the first list a settled sync reads; a team the client could not name (the relay listed the invite as one into another team, say) that is first listed after that looks like one joined on another device: it is not quarantined, but unconfirmed (below). While a comparison is pending, every team outside it is treated as quarantined, by sharing (21.8) and contact sessions too; a mailbox item received from a member of such a team is held rather than dropped, since the comparison may yet clear the team (21.9). While it is pending, or a redeem runs, the client refuses to create a team (`team_check_pending`, client-side), since the new team would look like the suspect one. Redeems run one at a time for the same reason: a redeem, by link or targeted invite, notes the teams the account is in only once an earlier one, its checks and its cleanup are over. The team of a redeem that passed its checks is known on this device at once, not when a later sync lists it. The lock on redeems is released before the teams a failed one quarantined are left, and taken again for each of them, so a relay that answers no leave holds up the next redeem by one leave at most. Nothing is quarantined or left while a redeem runs, so a later redeem can rejoin a quarantined team, and lifts its quarantine on success.

**Teams a device does not recognise (D105, client-side).** Being listed makes no team known. A team is **known** on a device, persistently per relay origin, once a `team_create` of this device returned it, a redeem of an invite into it passed its checks here, a targeted invite shown for it was accepted here and only the check of the reply could not be run (not if the relay refused the redeem, `rate_limited` included), or the user confirmed it. If the reply to a `team_create` was lost, the first list read after it stands in for the reply: a team in it that the client had not seen, with that name, owned by this account and with no other member, is the one created. (Builds before D105 persisted every team a settled sync listed; those stay known.) It stops being known when the user leaves it on this device, it is quarantined, or the device's data for the relay is removed. A `team_create` reply that names a team the client has seen or quarantined is refused.

Any other listed team is **unconfirmed**: the client names it and its owner, as the relay gives them, in one place of its settings, where the user confirms or leaves it (and is told what leaving does to a team this account owns, 12.1), and does nothing else with it. It does not look up, pin or show the members, join the team's topic, share, invite, show a device or ask for a contact session through it, and it holds mailbox items from its members (21.9). A team first listed while a redeem runs or a team is created is not offered until that has settled. A device that knows no team at all may offer the whole first list as one confirmation. Only a team that was offered can be confirmed, and neither confirming nor leaving is available to a remote caller. If the client cannot read which teams it knows, it shows no listed team at all. A headless server does nothing with teams, and the mobile app has no team screens.

This does not stop a relay from adding members to a known team, or from changing the name an unconfirmed one is shown under: the user decides by name.

Each pinned teammate records how it was confirmed (`verified_by`): `link` (a link's fingerprint matched), `compared` (the user compared the fingerprint out of band, or re-verified an identity change), or `first_use` (6.7).

The inviter pins the new member on `team_member_joined` from the member's verified log (6.7) and shows the member's fingerprint for optional comparison.

**Confirming a proposed grant (host side).** An invite may carry a role and scope proposed for the inviter's machine (11.5), stored with the invite's team and, for a targeted invite, its target. A link names nobody and the relay alone says who redeemed it, so the host stores the team's members when it creates a link and confirms its proposal only for an account that the team lists now (a fresh `team_list`) and that was not among those members. A targeted invite's proposal is confirmed only for its target, once the team lists it. A link proposal stored without the members is confirmed for nobody. In every case the host user types the account fingerprint the person reads out, and nothing is granted unless it matches the pinned account.

**Operator note on logs.** The relay filters the `invite` parameter from its logs, like `record` and `entry`, although the record is not secret. Phoenix filters by substring, so every parameter whose name contains `invite` (`invite_id` included) also shows as `[FILTERED]` in request and channel logs.

## 13. Push wake (phase 4)

A content-free push that brings a sleeping phone back online when an agent on one of its account's machines needs the user. It carries nothing: the phone learns what is waiting by connecting and opening its session, as at any other time.

### 13.1 Registration

```json
["4", "40", "device:A6EH...", "push_register",
 {"platform": "apns", "token": "<platform push token>", "environment": "production"}]
```

- `platform` is `apns` or `fcm`. `environment` is `production` (the default) or `sandbox`, and applies to APNs only. `token` is 16 to 4096 characters of `A-Z a-z 0-9 _ - : .`. Anything else is `invalid_request`.
- A device registers **only itself**: the relay takes the device from the socket, never from the payload. Only an enrolled, active device has a socket (7.2), so only such a device can register. The relay stores at most one registration per device, and a new one replaces it. Sending `{"platform": null}` removes it.
- Under the account's share lock, as for token issuance (5.1), the relay re-checks that the device is active. A device revoked meanwhile gets `device_revoked`.
- **One token belongs to one device.** Registering a token that another device of the **same account** holds moves it (a phone that enrolled again under a new key). A token held by an **active device of another account** is refused with `unauthorized` and stays where it is: only the phone knows its token, so another account presenting it must not take that phone's wakes. Once the holder is no longer active, the token is free. Registrations of one token, and of one account, are serialised, so two at once cannot both win.
- **At most 10 devices of an account hold a registration** (15). Registering one more device gets `too_many_push_registrations`; replacing a device's own token, or removing one, is always allowed.
- **Revocation and recovery delete the device's registration** (6.5, 5.2). The sweeper also drops any registration of a device that is no longer active.
- A platform the operator did not configure is `feature_disabled`. The discovery document lists the configured ones in `"push": {"platforms": [...]}` (3.1).
- The operator supplies APNs and FCM credentials in relay configuration. Without any, `push` is reported `false`. CI and the end-to-end harness use a test adapter that sends nothing. Real delivery to APNs and FCM is unverified (#1132).
- Clients register only after the user turned wake-ups on. Asking the platform for notification permission happens then, never at launch. Turning the relay off or removing it from the device removes the registration first.

### 13.2 Host wake

When an agent needs the user (a question, a plan to approve, a tool to approve), a host pushes:

```json
["4", "42", "device:A6EH...", "push_wake", {}]
```

The payload is empty, and the reply is `{}` whatever was woken. The relay then wakes each device that is:

- in the **sender's own account**, and active in its current log epoch;
- not the sender;
- registered (13.1);
- offline, with no joined `device:` topic. A device that is online needs no wake.

**Only the sender's own account.** The relay never wakes another account's device: not a teammate's, not a device shared with a team both are in (12), and not the device of someone the host granted access to. A host has no way to name a target. A wake therefore tells nobody outside the account that a workspace exists, that a grant covers it, or that anything happened in it (17.1).

Each woken device gets one **content-free** push:

- **APNs:** a background notification with exactly `{"aps": {"content-available": 1}}`, sent with `apns-push-type: background`, `apns-priority: 5`, `apns-collapse-id: wake`, the operator's topic and a 300 s expiry.
- **FCM:** a data message with exactly `"data": {"t": "wake"}`, Android priority `high`, TTL `300s` and collapse key `wake`.

The push carries no device, account, session, workspace, host or guest identifier, and no hint of which machine asked.

**Limits (15).** A device is woken at most once per 60 s; a target over its limit is skipped silently. An account may send 30 `push_wake` per hour, and gets `rate_limited` past that. A host client asks at most once per 60 s on its own side. A token the platform reports dead (APNs `Unregistered`, `BadDeviceToken` or `DeviceTokenNotForTopic`; FCM `UNREGISTERED`) is deleted. Other delivery failures keep the token and are logged without it.

**On a wake,** the phone connects its control socket, so it is online and gets no more wakes. If the machine it used last is online, it reopens a session to it, then fetches as on any connect.

### 13.3 Connect wake (not built)

An earlier draft of this section had the relay hold a `connect_request` for up to 30 s and wake an offline **target**, replying `{"request_id", "waking": true}`. No v1 relay does this: phones are the devices that sleep, and phones never host. A `connect_request` to an offline device fails with `device_offline`, as in 8.2. A relay that adds it later must advertise it with a new feature flag.

## 14. iroh (phase 4, optional)

Behind the client cargo feature `iroh` and the relay flag `features.iroh`. Both are off by default. This section is provisional until the phase 4 spike confirms the binary-size and cold-start budgets (#1111).

### 14.1 Discovery

When it is on, the discovery document carries `"iroh": {"relay_url": "https://iroh.example.com"}`, the operator's stock `iroh-relay`.

### 14.2 Endpoint key and access callout

- Each device has a **separate** Ed25519 key for its iroh endpoint. Its public key is the iroh `EndpointId`. `iroh::endpoint::Builder::secret_key(SecretKey)` accepts a caller-supplied key, and `SecretKey::from_bytes(&[u8; 32])` builds one, so the key can live in the keychain beside the device identity. Reusing the device signing key as the iroh key is an **open question**. This document chooses a separate key so that iroh's TLS handshake signatures and Claudette's signatures never share a key.
- The device binds it to its device key:

  ```
  iroh_binding = prefix("iroh-binding")   bytes[32]
               || device_id               bytes[32]
               || endpoint_id             bytes[32]
  ```

  It then registers the binding:

  ```json
  ["4", "41", "device:A6EH...", "iroh_register",
   {"endpoint_id": "<base64url>", "signature": "<base64url over iroh_binding>"}]
  ```

- `iroh-relay` is configured with `access.http.url = "<relay_origin>/internal/iroh/access"` and `access.http.bearer_token` (or `IROH_RELAY_HTTP_BEARER_TOKEN`). For each connection, iroh-relay sends `POST` with no body, the header `X-Iroh-Endpoint-Id: <endpoint id>`, and `Authorization: Bearer <token>`. The Phoenix relay checks the bearer token in constant time. It answers `200` with body `true` if the endpoint id is registered to an **active** device whose account has had a socket connected within the last 30 days. It answers `403` with body `false` otherwise. Per the iroh-relay README, any response other than `200` with body `true` denies the connection.
- The header's encoding is **unconfirmed**: the README's example shows 64 lowercase hex characters. The relay decodes it as hex, and is to be confirmed against `iroh-relay` 1.x in the spike. The deprecated `X-Iroh-NodeId` header is ignored.

### 14.3 Candidate exchange

Inside Noise, the host sends:

```json
{"type": "iroh_candidates", "endpoint_id": "<base64url>", "relay_url": "https://iroh.example.com",
 "direct_addrs": ["192.168.1.20:51820"], "upgrade_token": "<base64url>", "expires_in": 120}
```

The guest connects with iroh to that `EndpointId`. iroh authenticates the endpoint key, and the Noise channel authenticated `endpoint_id`. On the first stream, the guest sends the same `authenticate` / `relay_upgrade` message as in 11.2, with `cert_fingerprint` replaced by 32 zero bytes in the signed layout. Cutover and fallback follow 11.3 and 11.4 with `"to": "iroh"`. The ALPN string is `claudette/relay-iroh/1`.

## 15. Limits, timeouts and rate limits

All values are defaults, and the operator may change those marked as `limits` in discovery.

| Item | Value |
|---|---|
| Access token lifetime | 1 h |
| Refresh token lifetime | 60 days, rotating |
| Socket nonce | 60 s, single use |
| OIDC login request | 600 s; poll interval 2 s |
| Enrolment ticket | 600 s (`device`), 3600 s (`server`); 5 open per account |
| Enrolment request (after redeem) | 600 s |
| Clock skew for signed timestamps | ±120 s |
| Connect request replay cache (host) | 10 min |
| Host answer to an offer | 30 s |
| Pipe ticket | 60 s, single use |
| Pipe first frame | 10 s |
| Wait for the other pipe end | 30 s |
| Noise handshake | 15 s |
| Peer `hello` after the handshake | 15 s |
| Offers a host verifies at once | 16 (the rest are dropped unanswered) |
| Pipe in flight per direction (relay flow control) | 1 MiB, metered at payload + 64 bytes per frame |
| Pipe idle | 120 s |
| WebSocket ping to relay (clients) | 15 s |
| End-to-end liveness (decrypted frames) / keepalive after idle sending | 45 s / 30 s |
| Host re-validation of guest logs during live sessions | every 10 min |
| Concurrent logical sessions per guest account (host) | 4 |
| Channels heartbeat / server timeout | 30 s / 60 s |
| Relay re-check that an open control socket's device is active | every 5 min (4 to 6) |
| Socket refusals with the same code before a client retries slowly | 10 in a row |
| Slow retry while the relay keeps refusing the socket | about every 15 min (12 to 18) |
| Control socket frame | 1 MiB |
| Pipe frame | 65535 bytes |
| Reassembled RPC message | 16 MiB |
| Pipe bytes / duration | 1 GiB (metered, 9.2) / 4 h |
| Account daily pipe bytes | 10 GiB (metered, 9.2) |
| Concurrent pipes per account | 8 |
| Upgrade token | 120 s, single use |
| Direct probe | 5 s per candidate, 10 s total |
| Cutover drain | 30 s, plus at most one request timeout while requests the moved pipe carried are still running |
| Direct listener idle check | 30 s (stops when no session holds a live upgrade token or a direct connection) |
| Logical session grace | 60 s (none after access removal or revocation) |
| Why a session ended, remembered by the host for resume | 10 min |
| Team invite (link or targeted) | at most 7 days, plus the 120 s skew allowance |
| Token nonce (`/tokens/nonce`) | 60 s, single use |
| Rekey | 65536 messages or 30 min per direction |
| Mailbox item expiry (phase 3) | at most 30 days after `created_at`; client default 7 days (21.10) |
| Mailbox body buckets (phase 3) | powers of two from 64 KiB to 8 MiB (21.2) |
| Mailbox caps (phase 3) | 256 recipients per item; 256 MiB stored per sender account; 500 pending deliveries per device, 50 per (sender account, device) (21.10) |
| Page expiry (phase 3) | at most 30 days after the publishing operation; app default 7 days (22.6) |
| Page caps (phase 3) | 8 MiB per page; 100 live pages and 256 MiB per account (22.7) |

**Rate limits** (relay; exceeding one returns HTTP `429` or Channels error `rate_limited`, with `retry_after` in seconds):

| Action | Limit |
|---|---|
| `POST /api/v1/login/*` (except `/login/poll`), `/enrolments/redeem` | 10 per minute per IP; 100 per hour per IP |
| `POST /api/v1/login/poll` | Exempt from the per-IP login limit. It is paced by `slow_down` (5.3) and authorised by its poll secret. |
| `POST /api/v1/tokens/refresh` | 60 per minute per IP |
| `POST /api/v1/enrolments/poll` | 120 per minute per IP |
| `/pipe/v1` upgrades | 60 per minute per IP |
| `POST /api/v1/devices/root` | 10 per hour per account |
| Failed invite codes or enrolment codes | 20 per hour per IP, then a 1 h block |
| `POST /api/v1/socket/nonce` | 30 per minute per device |
| `connect_request` | 30 per minute per device; 5 pending per guest device; 20 pending per host device |
| `enrol_ticket_create` | 10 per hour per account |
| `POST /api/v1/enrolments` (sign-in enrolment) | 3 open per account; 10 per hour per account |
| `POST /api/v1/tokens/nonce` | 30 per hour per IP; at most 4 outstanding nonces per (account, device), oldest evicted |
| `POST /api/v1/tokens/device` | 30 per hour per IP; 10 per hour per device, counting only calls whose signature verifies |
| `device_log_get` | 60 per minute per device |
| `push_register` | 30 per hour per device; at most 10 devices per account with a registration (`too_many_push_registrations`) |
| `push_wake` | 30 per hour per account (`rate_limited`); each target device is woken at most once per 60 s (skipped silently) |
| `team_create` | 10 per hour per account |
| `team_invite_create` | 30 per hour per account |
| `team_invite_redeem` | 30 per hour per device |
| Every other `team_*` event (`team_list`, `team_share_device`, `team_leave`, `team_rename`, `team_remove_member`, `team_invite_decline`) | 60 per minute per device |
| `POST /api/v1/mailbox/items` (phase 3) | 60 per hour per account |
| `GET /api/v1/mailbox/items` and `/mailbox/sent` (phase 3) | 60 per minute per device |
| Mailbox fetch and ack (phase 3) | 600 per minute per device each, so a full inbox of 500 drains within a minute; at most 3 fetches per (item, device), then `fetch_limit` (21.6) |
| Mailbox withdraw (phase 3) | 60 per minute per device |
| `POST /api/v1/pages` (phase 3; publish, republish and unpublish together) | 30 per hour per account |
| `GET /api/v1/pages` (phase 3) | 60 per minute per device |
| Content host page loads (phase 3): every request to a `/p/<page_id>` or `/l/<page_id>` path, its document, blob, shell and report paths included; not `/_/` assets or `/robots.txt` | 300 per minute per IP |
| Page reports (phase 3) | 10 per hour per IP; per page, counts always kept and the first 50 and newest 50 stored (22.6) |

**Team caps** (relay, phase 2):

| Cap | Value | Error |
|---|---|---|
| Teams per account | 50, exact (create and redeem lock the account) | `too_many_teams` |
| Members per team | 100 | `team_full` |
| Open (unused, undeclined, unexpired and not void, 12.1) invites per team | 50 | `too_many_invites` |
| Open targeted invites per (team, target) | 1 | `too_many_invites` |
| Open targeted invites per target account, across teams (`open_invites_per_target`) | 20, **best effort**: counted without a lock on the target, so concurrent invites from different teams can exceed it slightly | `too_many_invites` |

**Keying.** IPv4 clients are keyed by address, and IPv6 clients by their /64 prefix. The relay uses `X-Forwarded-For` only when the socket peer is in `RELAY_TRUSTED_PROXIES`, and otherwise the socket peer. Counters are fixed windows and may reset when the relay restarts.

**Retention.** The relay keeps expired rows long enough that a late request still gets the precise code: expired tickets for 1 more day (`ticket_expired`, not `invalid_ticket`), and expired or revoked tokens for 60 more days, one refresh lifetime (`token_expired` or `token_revoked` rather than `token_invalid`, and refresh reuse is still detected). Expired team invites are kept 1 more day (`invite_expired`, not `invalid_invite`). Mailbox items are deleted at expiry (21.10). Page content is deleted at unpublish, takedown or expiry; the page row is kept until its last signed `expires_at`, so its id is not reused and a taken-down page keeps answering `410`, and is then deleted with the page's stored reports and counts (22.6). Nonces, login requests, enrolments and the 24 h connect records are deleted once expired.

## 16. Error codes

HTTP errors use the status code shown and this body:

```json
{"error": {"code": "invalid_ticket", "message": "Human-readable text", "retry_after": 30}}
```

`retry_after` is present only with `429`. `device_ids`, an array of device ids, is present only with `not_reachable` and `mailbox_full` on `POST /api/v1/mailbox/items` (21.6). Channels errors are `phx_reply` frames with `{"status": "error", "response": {"code": "...", "message": "..."}}`. Pipe errors are close codes (9.3). Noise-session errors are `CONTROL {"type": "error", "code", "message"}`.

| Code | Where | Meaning |
|---|---|---|
| `unsupported_version` | HTTP 404 on an unknown `/api/vN` | Re-fetch discovery. |
| `not_found` | HTTP 404 | An unknown path under a supported `/api/v1`. On mailbox and page operations (phase 3), also an unknown, expired, withdrawn or acknowledged item, or one not addressed to the caller; and an unknown, expired or unpublished page, another account's, or one of another mode (21.6, 22.5). |
| `feature_disabled` | HTTP 404, Channels, Channels join | The endpoint, event or topic (`team:`, 7.3) belongs to a feature that is off in discovery (3.2). |
| `unauthorized` | Channels | The device may not perform this action, for example `device_log_get` for a log it may not read (6.6), a team the caller is not in, an owner-only team action (12.2), or a push token held by another account's active device (13.1). |
| `too_many_tickets` | Channels | 6.4 |
| `too_many_push_registrations` | Channels: `push_register` | 13.1, 15 |
| `invalid_request` | HTTP 400, Channels | Malformed JSON, a bad base64url value, or a wrong length. |
| `invalid_invite`, `invite_expired` | HTTP 400 / 410 | 5.2 |
| `invalid_invite`, `invite_expired` | Channels: `team_invite_redeem`; `invalid_invite` also for `team_invite_decline` | 12.2 |
| `already_member`, `too_many_teams`, `team_full`, `too_many_invites` | Channels | 12.2, 15. `too_many_invites` covers the per-team cap, a second open invite to one target in one team, and the per-target cap; its `message` names which one was hit. The code is the same for all three, and clients do not parse the message. |
| `login_expired`, `slow_down` | HTTP 410 / 429 | 5.3 |
| `token_invalid`, `token_expired`, `token_revoked` | HTTP 401, socket 403 | 5.1 |
| `refresh_reused` | HTTP 401 | 5.1 |
| `pre_enrolment_only` | HTTP 403 | A pre-enrolment token was used where a device-bound one is required. |
| `log_not_empty` | HTTP 409 | 6.4 |
| `device_log_invalid`, `seq_conflict` on the root post | HTTP 400 / 409 | 6.4 |
| `clock_skew` on redeem | HTTP 400 | 6.4 |
| `token_revoked` | WebSocket close `4010` on control sockets | 5.1 |
| `invalid_ticket`, `ticket_expired`, `device_known` | HTTP 400 / 410 / 409 | 6.4 |
| `enrolment_mismatch` | Channels | 6.4 |
| `access_revoked`, `device_revoked`, `ended_by_host`, `device_log_rollback`, `device_log_unavailable` (session end reasons) | Noise control `session_ended`, direct event `relay-session-ended` | 6.6, 10.5, 11.5 |
| `enrolment_expired`, `enrolment_closed` | HTTP 410, Channels | 6.4 |
| `seq_conflict` | Channels | 6.3 |
| `device_log_invalid` | Channels, client | 6.3 |
| `device_log_rollback` | client | 6.6 |
| `identity_changed` | client | 6.7 |
| `device_revoked` | socket 403, Channels, HTTP 403 | 6.5, 5.4 |
| `nonce_invalid`, `signature_invalid` | HTTP 403, socket 403, Channels; `signature_invalid` is HTTP 400 on `/enrolments/redeem` and `POST /enrolments` | 7.2, 5.4, 6.4 |
| `clock_skew` | Channels, client | 2.5 |
| `unauthorized_topic` | Channels join | 7.3 |
| `device_offline`, `not_reachable`, `too_many_pending`, `too_many_pipes` | Channels | 8.2, 9.2 |
| `quota_exceeded` | Channels | 9.2 |
| `rate_limited` | HTTP 429, Channels | 15 |
| `fetch_limit` | HTTP 429 on `GET /api/v1/mailbox/items/<item_id>` | This device has used its 3 fetches of the item (21.6). `retry_after` is the time until the item expires; the count never resets, so the client does not retry. |
| `handshake_timeout`, `message_too_large`, `unknown_frame` | client, Noise control | 10 |
| `protocol_error` | Noise control | Any other session protocol violation, including a `hello` with a missing or wrong `head` (10.5). |
| `device_log_unavailable` | client | 6.6 |
| `not_reachable` | HTTP 403 on `POST /api/v1/mailbox/items` | One or more recipients are not addressable (21.8); `device_ids` lists every one. |
| `quota_exceeded` | HTTP 403 on `POST /api/v1/mailbox/items` | The sender account's stored mailbox bytes are at the cap (21.10). |
| `mailbox_full` | HTTP 409 | One or more recipient devices have too many pending deliveries (21.10); `device_ids` lists every one. |
| `item_too_large`, `page_too_large` | HTTP 413 | 21.5, 21.10, 22.5 |
| `revision_conflict`, `too_many_pages` | HTTP 409 | 22.5, 22.7 |
| `invalid_request` | HTTP 405 on `HEAD /api/v1/mailbox/items/<item_id>` | A fetch is counted (21.6), so `HEAD` is refused, with `Allow: GET`, and not counted. |
| `page_taken_down` | HTTP 410 | 22.5, 22.6. The content host answers `410` with an HTML page, not this JSON body. |

## 17. Threat model

### 17.1 What the relay learns

- **Accounts:** display names, OIDC `iss`, `sub` and the claims used for the display name, and the IP addresses and times of every HTTP and socket connection.
- **Devices:** public keys, names, kinds, enrolment and revocation history (the log is public to anyone allowed to read it), app versions and online times.
- **Connections:** who tried to connect to which device and when, accept and deny decisions with reasons, and per-pipe byte counts, timing and frame sizes. That is traffic analysis, not content.
- **Teams (phase 2):** names, owners, membership, shared devices, and invites (who invited whom, and whether it was used or declined).
- **Push (phase 4):** each registered device's platform push token and platform, and when a host asked to wake its account's devices. Not why: the wake request is empty, and the push it sends carries only a wake marker (13.2). Apple or Google see a push to a token of the operator's app, with no content.
- **Mailbox (phase 3):** every item's header: sender account and device, recipient devices, creation and expiry times, the padded size bucket and the ciphertext hash; and when each recipient lists, fetches and acknowledges, and from which IP. Not the share thread, the version number, the title, tags, description or HTML, which are only in the encrypted body (D86). Timing and recipient sets can still suggest which items belong together.
- **Pages (phase 3):** the full content of every **public page**, and its publisher. For a **private link**: the publisher, the blob's size, and when and from which IPs it is loaded, but not the content or the key. Reports and their text.
- **Never:** RPC content, chat, diffs, terminal output, LAN addresses or certificate fingerprints of hosts (they travel inside Noise), private keys, or role grants.

### 17.2 What a malicious relay can and cannot do

| Attack | Result |
|---|---|
| Read or modify session traffic | **Cannot.** Noise KK with the device logs' X25519 keys; any tampering fails AEAD and ends the session. |
| Substitute a device key in a log | **Detected.** The add record must be signed by an active device in the pinned chain (6.3). A new root is an identity change, and the client refuses (6.7). This is the acceptance test. |
| Substitute the new device's key during enrolment | **Detected** by the mandatory comparison of the new device's fingerprint on the approving device (6.4). |
| Give a new device a fake account during enrolment | **Detected** by the QR `d` check, or by the mandatory account-fingerprint confirmation on the new device for the code, sign-in and headless flows (6.4). A user who confirms without comparing defeats it. |
| Roll back a log to hide a revocation | **Detected** against a client's own pin (6.6). A relay that refuses to serve a guest's log does not end that guest's existing sessions: a host that cannot fetch the log keeps them and retries (11.5). It refuses new sessions and resumes until the log validates. Withholding an entry from a client that has never seen it is **only partly detectable**: through the `hello` head exchange and through any other device that has seen it. Once a host sees it through a `hello`, it ends every live session of that account and refuses the account until its pin catches up (6.6). Revocation therefore also relies on the relay cutting the revoked device's sockets, which an honest relay does. |
| Forge a connect request or answer | **Cannot.** Both are signed. A forged offer is rejected before the host acts on it. |
| Replay a connect request | **Rejected** by the host's request-id cache and the ±120 s window. The relay-origin binding stops cross-relay replay. |
| Redirect the direct upgrade to its own listener | **Cannot.** Candidates and certificate fingerprint arrive inside Noise. The upgrade proof signs the certificate fingerprint the guest saw. |
| Bridge two unrelated connects | **Fails.** The prologue binds `pipe_id`, `request_id`, `session_id` and both device ids. |
| Downgrade the protocol or features | Versions are in the URL path, and the `v1` prefix is in every signature. A relay that hides `direct_wss` or `iroh` only keeps traffic on the pipe. Clients do not weaken cryptography because of a flag. No flag disables Noise or signature checks. |
| Deny service: drop messages, refuse pipes, lie about presence | **Can.** The client shows the failure, and B13 direct pairing still works. |
| Impersonate a user to a person who has never pinned them | **Can**, at first contact through a targeted invite or team join, unless the user compares fingerprints. Invite links carry the expected fingerprint, which closes this for link invites. A connect offer from an unpinned account is never shown to the user (D66), so it cannot be used for this. |
| Learn metadata (17.1) | **Can.** It is inherent to a rendezvous service. |
| Steal sign-in via an OIDC link sent to a victim | Mitigated by the `user_code` confirmation page (5.3). |
| Forge a mailbox item (phase 3) | **Cannot.** The header is signed by the sender device, whose key comes from the sender's validated log (21.9). A wrap made by someone holding a recipient's X25519 key (key-compromise impersonation, which `K` allows) still needs a header signed with the sender's Ed25519 key. |
| Move a mailbox item: deliver it to another device, change its recipients, or graft a wrap or body onto another header | **Detected.** The recipient set is signed and the recipient must find itself in it; each wrap's prologue binds the item, sender, recipient and header hash; the body is bound by the signed `body_hash` and by its associated data. |
| Substitute a key for a mailbox item | **Detected**, as for sessions: the sender wraps only to X25519 keys from validated logs and the recipient opens only with the sender key from a validated log, each checked against its binding signature (4.2, 6.3). |
| Replay, withhold or delay a mailbox item | Replays are **rejected**: recipients remember accepted and dropped item ids until expiry, and expired items fail (21.9). Withholding or delaying an item **can** go unnoticed: version numbers are the document's, so a gap is not evidence. |
| Keep mailbox ciphertext after expiry, withdraw or acknowledgement | **Can.** Expiry and withdraw are enforced by the relay alone. Reading a retained item still needs a recipient's X25519 secret. |
| Read retained items after a recipient's key leaks | **Can.** A `K` wrap has no forward secrecy against the recipient's static key: whoever holds a recipient's X25519 secret and a retained item can read it, even after that device is revoked. The sender's static key alone is not enough, because the wrap key also depends on `es`. Accepted for v1 (D77). |
| Serve a dishonest reader page for a private link | **Can.** The reader page and its script come from the relay's content host. An operator, or anyone controlling that host, can serve a script that sends the fragment's key and the plaintext elsewhere. A private link protects its content only while the relay serves an honest reader page (D83). The app shows this when it makes a link. |
| Serve an older blob of a private link, or keep serving a page after unpublish or expiry | **Can**, even with an honest reader page. The relay, its database or its backups can keep any blob or page and serve it later, and the link's AAD has no revision (22.4), so the reader cannot tell an older version from the latest. Unpublish and expiry are enforced by the relay alone. |
| Let a public page open popups | **Can**, accepted. The document sandbox allows `allow-popups` (D5), so a page on the content origin can open new windows, for example a phishing form. The separate registrable domain, the publisher bar, `noindex`, Report and takedown limit it. |
| Read, change or take down a public page | **Can.** A public page is stored readable and served by the relay; browsers check no signature. The app tells the user before publishing one (22). |
| Probe page ids or mailbox item ids | **Fails.** Page ids are 128 random bits, unknown and expired ids answer identically, and loads are rate limited (15). Item ids reach only their recipients. |

### 17.3 Other attackers

- **Stolen access token:** it cannot open a control socket or revoke other devices' tokens without the device key (7.2, 5.1). It expires within 1 h. It cannot post a mailbox item or change a page either, since both are signed with the device key (21.2, 22.5), but it can list, fetch (as ciphertext) and acknowledge the device's pending items, list and withdraw items its account sent, and list the account's page ids (`GET /api/v1/pages`), which lets its holder read every public page of the account and fetch the ciphertext, not the key, of each private link.
- **Lost tokens:** an enrolled device recovers with its device key alone (5.4). No sign-in and no re-enrolment are needed.
- **Stolen refresh token:** reuse detection revokes the family (5.1).
- **Stolen device:** another device revokes it (6.5). Hosts end its sessions. The reverse holds too: any active device can revoke all the others, so a thief with an unlocked device can lock the owner out. Recovery then needs an operator recovery code (5.2), and every peer sees an identity change. v1 accepts this; a quorum or delay for revocations is a possible later change.
- **Network attacker:** everything uses TLS. Pipe content is additionally protected by Noise.
- **Guessing codes:** invite codes have 80 bits, enrolment codes 60 bits with a 10-minute TTL, and tickets 256 bits, all rate-limited (15). A guessed enrolment code still needs the fingerprint approval.
- **Malicious guest with a valid role:** bounded by host-side roles (B12). A remote caller can never write `relay_*` settings or role grants, and the captured shell environment is never sent to a guest (#1111). Three consequences of roles to keep in mind:
  - An approval can outlast the prompt it answers. `submit_agent_approval` takes an ACP `option_id`, so an Approver can choose an `allow_always` option. The agent then runs that tool for the rest of its session without asking, including on later prompts from a Collaborator, who could not have approved it. Without a usable `option_id` the host selects only an option of kind `allow_once` (kinds compare without regard to case); when the agent offers none it refuses the approval with `approval_option_required: …`, which names the options, and the prompt stays open (D103). A `permission_options` entry in the Inbox feed carries the option's `name` in that case, and `kind` may be empty. An empty `permission_options` list means the agent offered nothing to choose, so the request can only be denied; the key is absent when no ACP agent asks. The host matches an `option_id` exactly first, then without outer spaces on either side. An option's name is the agent's own text, so a client says in its own words that an option may last and shows the name after that.
  - Some ACP agents ask a permission as a question, which `submit_agent_answer` answers. A Collaborator may answer it, also with an `allow_once` option, but an answer that selects any other option that grants (`allow_always`, an unknown kind or none) needs an Approver: the host refuses it with `Forbidden: …` before it takes the prompt down, so an Approver can still answer. Such a question's options carry `option_id` and `kind` in the Inbox feed (`optionId` and `kind` in the prompt's input; options that share an id all carry the widest of their kinds, which is how the host judges the answer), and `submit_agent_answer` takes the chosen `option_id`. Without one, from an older client, the host matches the answer to the options' names and ids, and refuses one that fits more than one option (`answer_ambiguous: …`). An `option_id` the agent does not offer is refused too (`answer_option_unknown: …`).
  - Only an Owner of the whole machine acts as the host user for factory side effects (a lead's held wakes, D34), decided from the authorized role and never from a param. Host cleanup after a revoke never does. When a guest session's access is revoked, or narrowed below the whole machine, the host stops the factory runs that session started, as it stops the agents it prompted (#1210). Before that, in the same transaction as the change of the grant, the host pauses every active factory whose latest starter is that person. The starter is whoever created or last resumed the factory. The host stores it from the authenticated caller, as the relay origin, account id and account fingerprint the grant is given to, so it does not depend on an open session, and a resume that races the change is either paused by it or refused. Lowering the role over the whole machine does neither. Runs the factory started on its own go on.
  - What a person starts is also stored with the host, not only with the session (#1487): the agents of chats they prompt or steer, factory runs, and routines. The change of the grant asks for the stop of those agents and runs, and disables the routines, in its own transaction, so it reaches work from a session that ended long ago and is carried out after a restart. A start checks the grant in the transaction that records it, and is refused once the access is gone. The host user's own prompt or resume makes the work theirs, and a later removal leaves it alone. A host whose user confirms a new identity for a guest's account (6.7) treats the old identity as removed. The relay's word alone, or a log that does not match the pin, ends sessions but stops no agent. A stop ends the agent with its background commands, and counts as done only once the agent is gone; a run that is merely settled is not enough. A directly paired device whose session is no longer in the host's config is treated the same way: at once when the host itself revoked it, otherwise once a second look at the config misses it too. A config that is missing, cannot be parsed or has no list of sessions revokes nobody.

### 17.4 DoS considerations

The relay limits every unauthenticated endpoint per IP, and every authenticated action per device and account (15). Pipes are capped per pipe, per account and per day. The relay caps pending offers per host device (20, 15). A host verifies at most 16 offers at once, drops the rest unanswered, and drops offers from unpinned accounts unanswered and never prompts for them (8.2, D66). The relay meters every pipe frame with a 64-byte overhead (9.2), so floods of tiny frames are charged too. Signature verification happens only after cheap checks (lengths, rate limits, socket identity). Mailbox and page uploads are refused by length before they are read, and are capped per item, per recipient device, per sender account and per account's pages (21.10, 22.7). Mailbox egress is bounded by at most 3 fetches of each item per recipient device (21.6); mailbox fetches do not count against `account_daily_pipe_bytes`, which meters pipes only, so the per-item fetch cap and the per-device fetch rate are their only bound; page reports are capped per IP and per page (15).

## 18. Libraries

Versions were checked against crates.io, hex.pm and the projects' current docs on 2026-12-09.

| Use | Library | Version checked | Notes |
|---|---|---|---|
| Ed25519 | `ed25519-dalek` | 3.0.0 | `SigningKey`, `VerifyingKey::from_bytes`, `verify_strict`, `is_weak`. #1114 implements it. |
| X25519 | `x25519-dalek` | 3.0.0 | `StaticSecret` (feature `static_secrets`), `PublicKey`, zeroize on drop (default feature `zeroize`). |
| Noise | `snow` | 0.10.3 | `Builder::new("Noise_KK_25519_ChaChaPoly_BLAKE2s".parse()?)`, `.local_private_key(..)?`, `.remote_public_key(..)?`, `.prologue(..)?`. Each setter returns `Result` in 0.10. Then `build_initiator()` / `build_responder()`, `into_transport_mode()`, `rekey_outgoing()` / `rekey_incoming()`. `MAXMSGLEN` is 65535 with a 16-byte tag. KK is in snow's supported patterns. The default resolver provides 25519, ChaChaPoly and BLAKE2s. |
| SHA-256, base64url, hex | `sha2` 0.10, `base64` 0.22, `hex` 0.4 | already in the workspace | |
| Relay framework | Phoenix | 1.8.17 | Channels with `Phoenix.Socket.V2.JSONSerializer` (`vsn=2.0.0`). Socket `auth_token: true` (token in `Sec-WebSocket-Protocol`, read from `connect_info[:auth_token]`). Websocket `max_frame_size` and `error_handler` options. `Phoenix.Presence`. `Phoenix.Token` is **not** used for account tokens (5.1). |
| Relay crypto | Erlang/OTP `:crypto` | OTP in mise (B3) | `:crypto.verify(:eddsa, :none, msg, sig, [pub, :ed25519])` and `:crypto.hash(:sha256, ...)`. The relay verifies but never signs device structures. |
| OIDC (relay) | `oidcc` (OpenID-certified, Erlang Ecosystem Foundation) | 3.9.2 (`~> 3.9`) | Discovery, JWKS, PKCE `S256` and nonce. The relay also checks `iss` and `iat` itself. The checks required are listed in 5.3. |
| Push (relay, phase 4) | `pigeon` | 2.1.0 (`~> 2.1`, checked on hex.pm 2026-12-10) | `Pigeon.APNS` with token (JWT, `.p8`) auth, one dispatcher per APNs environment; `Pigeon.FCM` (HTTP v1) with a `Goth` 1.4 worker for the service account. Wakes are built as `Pigeon.APNS.Notification` and `Pigeon.FCM.Notification` structs and encoded by Pigeon. |
| iroh (phase 4) | `iroh`, `iroh-relay` | 1.6.0 | `Builder::secret_key`, `SecretKey::from_bytes`. HTTP access callout as in 14.2. The header encoding is unconfirmed. |
| Rust Channels client | small owned client, or a vetted crate (B10) | n/a | It must speak exactly the frames in 7.1. |
| Mailbox key wrap (phase 3) | `snow` | 0.10.3 | `Noise_K_25519_ChaChaPoly_BLAKE2s`: `HandshakePattern::K` is listed on docs.rs, and snow's `vector-tests` run the cacophony vectors, one-way patterns included. In review of #1293 both wraps in 19 were reproduced byte for byte with `snow` =0.10.3, so one-way `K` works with our keys; #1279 keeps its spike as the first test (D77). One `write_message` / `read_message`, no transport mode. `read_message` does **not** reject a non-contributory ephemeral: the recipient MUST run the 4.1 test on the wrap's first 32 bytes first (21.4; the §4.1 check in `src/device_identity/`, a private helper that #1279 must expose as `pub(crate)`). Tests may pin the ephemeral with the `#[doc(hidden)]` `Builder::fixed_ephemeral_key_for_testing_only` to reproduce 19's wraps. Fallback if the spike fails: HPKE Auth mode, by lead decision (D77). |
| Mailbox body (phase 3) | `chacha20poly1305` | 0.11.0 (in `Cargo.lock` through `snow`) | RFC 8439 ChaCha20-Poly1305 with a 12-byte nonce. A direct dependency at the same version adds no crate tree. |
| Private-link seal (phase 3, app) | `ring` 0.17.14 or `aws-lc-rs` 1.16.2 | both in `claudette-tauri`'s tree through `rustls` (`cargo tree -i`, 2026-12-10) | `AES_256_GCM`. #1279 picks one and records the size delta (D83). |
| Private-link open (phase 3, browser) | WebCrypto `SubtleCrypto.decrypt` | browser built-in | `{name: "AES-GCM", iv, additionalData, tagLength: 128}`. No third-party script on the content host. |
| Relay mailbox and pages (phase 3) | Erlang/OTP `:crypto` | OTP in mise (B3) | `:crypto.hash(:sha256, ...)` for `body_hash` and `content_hash`, and the Ed25519 check of 2.3. The relay never decrypts. |
| Vector generator (phase 3) | Python `cryptography` | 45.0.6 | `relay/test/vectors/phase3_vectors.py`: X25519, Ed25519, ChaCha20Poly1305, AESGCM; Noise `K` written by hand from the Noise specification and checked against the cacophony vector before it prints anything. |

## 19. Test vectors

Implementations MUST reproduce these bytes exactly. They were computed with Python `cryptography` 45.0.6 (Ed25519 is deterministic). The keys are test-only.

**Keys.** Device A: the Ed25519 seed is bytes `0x00..0x1f`, and the X25519 secret is bytes `0x20..0x3f`. Device B: the Ed25519 seed is `0x40..0x5f`, and the X25519 secret is `0x60..0x7f`.

| | Device A | Device B |
|---|---|---|
| Ed25519 public (hex) | `03a107bff3ce10be1d70dd18e74bc09967e4d6309ba50d5f1ddc8664125531b8` | `2543b92ff1095511476adc8369db6ddc933665a11978dda1404ee1066ca9559d` |
| `device_id` | `A6EHv_POEL4dcN0Y50vAmWfk1jCbpQ1fHdyGZBJVMbg` | `JUO5L_EJVRFHatyDadtt3JM2ZaEZeN2hQE7hBmypVZ0` |
| X25519 public (hex) | `358072d6365880d1aeea329adf9121383851ed21a28e3b75e965d0d2cd166254` | `675dd574ed7789310b3d2e7681f3790b466c773b1521fecf36577958371ea52f` |
| `binding_sig` | `THSQEDdmJERKvySlZOuUdqY_t7Mas2r2EnAiVX3L6GPdEdYammH2126AB5WhA3fTjCHRRJL_Wa9Qe63vKZcOAw` | `IUuo1fzmaL-VxOIlFaMOQLOR_DHopGbyGdShsOb2NVJOKPfpO_OtPxwmbss5Z9ZkCXbHexhn6IZdrdy9nwupAQ` |
| Fingerprint | `80550 84038 13966 57820 24000 48639` | `19509 52531 81339 81854 79436 48391` |

**Binding message for A** (98 bytes, hex):

```
636c617564657474652d72656c6179007832353531392d62696e64696e6700763100
03a107bff3ce10be1d70dd18e74bc09967e4d6309ba50d5f1ddc8664125531b8
358072d6365880d1aeea329adf9121383851ed21a28e3b75e965d0d2cd166254
```

**Device log** for `account_id` `0190f5a2-7c3e-7b1a-9d2e-3f4a5b6c7d8e`:

Entry 0 is A's self-signed root: `created_at` = 1765300000000, `device_kind` = 1, `name` = `Studio Mac`. It is 271 bytes. Hex, wrapped:

```
636c617564657474652d72656c6179006465766963652d7265636f72640076310001
0190f5a27c3e7b1a9d2e3f4a5b6c7d8e
0000000000000000
0000000000000000000000000000000000000000000000000000000000000000
0000019b04145500
03a107bff3ce10be1d70dd18e74bc09967e4d6309ba50d5f1ddc8664125531b8
03a107bff3ce10be1d70dd18e74bc09967e4d6309ba50d5f1ddc8664125531b8
358072d6365880d1aeea329adf9121383851ed21a28e3b75e965d0d2cd166254
4c749010376624444abf24a564eb9476a63fb7b31ab36af6127022557dcbe863dd11d61a9a61f6d76e800795a10377d38c21d14492ff59af507badef29970e03
01
000a53747564696f204d6163
```

- `signature`: `T5iDBpFsjAJ5nM0Oc3FFhRyVl0L2YOAgJnE-CN7q4WVt2GVDAgicZ8YGr82wpzvLlDbUCW-KvwW--pw7Y5I-Bw`
- `entry_hash`: `iGCRtWvTCMqXT75w-7KPjvt76ZNqSNFPw8YaOfKrcME`

Entry 1 is A adding B: `prev_hash` = entry 0's hash, `created_at` = 1765300060000, `device_kind` = 2, `name` = `Pixel`. It is 266 bytes.

- `record`: `Y2xhdWRldHRlLXJlbGF5AGRldmljZS1yZWNvcmQAdjEAAQGQ9aJ8PnsanS4_SltsfY4AAAAAAAAAAYhgkbVr0wjKl0--cPuyj477e-mTakjRT8PGGjnyq3DBAAABmwQVP2ADoQe_884Qvh1w3RjnS8CZZ-TWMJulDV8d3IZkElUxuCVDuS_xCVURR2rcg2nbbdyTNmWhGXjdoUBO4QZsqVWdZ13VdO13iTELPS52gfN5C0ZsdzsVIf7PNld5WDcepS8hS6jV_OZov5XE4iUVow5As5H8MeikZvIZ1KGw5vY1Uk4o9-k7860_HCZuyzln1mQJdsd7GGfohl2t3L2fC6kBAgAFUGl4ZWw`
- `signature`: `l4aLgaMXkg1mcqMW06tQv2N09CiakMleb6L-8i7CrZZhNcrqmXdmuhbmF1ar9ubIvPiVrpFQGCshafH62vP6BQ`
- `entry_hash`: `px5MxQeJYVaSG_fmMs3gSI914JyTNfdHGzR4Jq3O3No`

**Socket auth by B** (`relay_origin` `https://relay.example.com`, nonce = 32 bytes of `0xaa`). It is 138 bytes:

```
636c617564657474652d72656c617900736f636b65742d617574680076310000
1968747470733a2f2f72656c61792e6578616d706c652e636f6d
aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
0190f5a27c3e7b1a9d2e3f4a5b6c7d8e
2543b92ff1095511476adc8369db6ddc933665a11978dda1404ee1066ca9559d
```

- `sig`: `LQacl20T-8BCyNADvJR_eAinUEocbGYyqfYNo_YKKU9aFJz_txSXMGbK_fe-Fe4BgCHBuHE2J5e2inOL4tu_Ag`

**Connect request from B to A** (`request_id` `0190f5a3-0000-7000-8000-000000000001`, `issued_at` 1765300120000, no resume). It is 182 bytes:

- `request`: `Y2xhdWRldHRlLXJlbGF5AGNvbm5lY3QtcmVxdWVzdAB2MQAAGWh0dHBzOi8vcmVsYXkuZXhhbXBsZS5jb20BkPWjAABwAIAAAAAAAAABAAABmwQWKcABkPWifD57Gp0uP0pbbH2OJUO5L_EJVRFHatyDadtt3JM2ZaEZeN2hQE7hBmypVZ0DoQe_884Qvh1w3RjnS8CZZ-TWMJulDV8d3IZkElUxuAAAAAAAAAAAAAAAAAAAAAA`
- `signature`: `5D5ixMS2JO_YnohsABCyeOpiQXD7-CBxU2IVLfCre522a3wp4H2ZhxoJvLMPC8dj0EY27ggdH1oNjpmtVWIUCA`

**Connect response from A** (accept, `issued_at` 1765300125000, `session_id` `0190f5a3-0000-7000-8000-000000000002`). It is 169 bytes:

- `response`: `Y2xhdWRldHRlLXJlbGF5AGNvbm5lY3QtcmVzcG9uc2UAdjEAABlodHRwczovL3JlbGF5LmV4YW1wbGUuY29tAZD1owAAcACAAAAAAAAAAQAAAZsEFj1IA6EHv_POEL4dcN0Y50vAmWfk1jCbpQ1fHdyGZBJVMbglQ7kv8QlVEUdq3INp223ckzZloRl43aFATuEGbKlVnQEAAZD1owAAcACAAAAAAAAAAg`
- `signature`: `glRdCDRUeqXU6B9ASD1qfU-0LLHBGZJQIiAxlPxEylAk1H3jIX6qOpqqu9_QoGWQ3oAmN_zk4XAluEoxaYGDAQ`

**Noise prologue** (`pipe_id` `0190f5a3-0000-7000-8000-000000000003`). It is 146 bytes:

```
636c617564657474652d72656c6179006e6f6973652d70726f6c6f67756500763100
0190f5a3000070008000000000000003
0190f5a3000070008000000000000001
0190f5a3000070008000000000000002
2543b92ff1095511476adc8369db6ddc933665a11978dda1404ee1066ca9559d
03a107bff3ce10be1d70dd18e74bc09967e4d6309ba50d5f1ddc8664125531b8
```

**Token operation by B** (op = 1, issue; nonce = 32 bytes of `0xbb`). It is 136 bytes:

```
636c617564657474652d72656c617900746f6b656e2d6f7000763100
01
001968747470733a2f2f72656c61792e6578616d706c652e636f6d
bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb
0190f5a27c3e7b1a9d2e3f4a5b6c7d8e
2543b92ff1095511476adc8369db6ddc933665a11978dda1404ee1066ca9559d
```

- `signature`: `hDOpABcNISqrXOxPR1_LXEg1-s3okE3dQwkqtBuAkBBk4czmkaFyzHZ6ju0Tz6rbZpTKYlkncJzhBlVt92cYCw`
- The same layout with op = 2 (same origin, nonce `0xbb`×32 and account, `device_id` = A's), signed by A: `RAYWBq0T6cVMin0G9HgBBfYZ7H6nbvzzad6uXGf28bOoCr5NeSKi1JKuX7zbn-SKQn8xvqcPmkP6YBbaPhJPDg`

**Enrolment request by B** (redeeming code `K7QM2XPA9DRT`, `issued_at` 1765300030000, `account_id` zero). `ticket_hash` = SHA-256(`"K7QM2XPA9DRT"`) = `8cecfea36189e33632a31f7d2360ead4c568d6ffd8edc33a31d177910dd9512d`. It is 180 bytes:

- `request`: `Y2xhdWRldHRlLXJlbGF5AGVucm9sLXJlcXVlc3QAdjEAABlodHRwczovL3JlbGF5LmV4YW1wbGUuY29tAAABmwQUyjAAAAAAAAAAAAAAAAAAAAAAjOz-o2GJ4zYyox99I2Dq1MVo1v_Y7cM6MdF3kQ3ZUS0lQ7kv8QlVEUdq3INp223ckzZloRl43aFATuEGbKlVnWdd1XTtd4kxCz0udoHzeQtGbHc7FSH-zzZXeVg3HqUv`
- `signature`: `fVa0UnZhYxvrsIiJ4QDlpUv6vv8up-h8ZhzbOkIvmRq8JP9Pj7VxpcIzL5vzNZCncVx0hA0U3BkZWMsUzV3MAA`

**Direct upgrade proof by B** (token = 32 bytes of `0x55`, `session_id` `0190f5a3-0000-7000-8000-000000000002`, guest = B, host = A, certificate fingerprint `b00724f2cdfd2ddab21a9963967f35eaf8268c48360a4b656bce4d11a20a5afb`, the SHA-256 of the ASCII bytes `example cert`). It is 178 bytes:

- `signature`: `mk7owXgCylC84Rjf1KOLrHSyWR8wGB9agEkfyJ5fH6ktoIXG19Ru8pIq0zTZDPp9kHGnmbOtPfgjSWsZfLWoCw`

**Team invite by A** (12.3; a link invite, `invite_id` `0190f5a6-0000-7000-8000-000000000004`, `team_id` `0190f5a6-0000-7000-8000-000000000001`, inviter account `0190f5a2-7c3e-7b1a-9d2e-3f4a5b6c7d8e`, no target, link secret = 32 bytes of `0xcc`, `expires_at` 1765904920000). `secret_hash` = SHA-256 of the secret = `c2f480d4dda9f4522b9f6d590011636d904accfe59f12f9d66a0221c2558e3a2`. It is 194 bytes:

```
636c617564657474652d72656c6179007465616d2d696e7669746500763100
001968747470733a2f2f72656c61792e6578616d706c652e636f6d
0190f5a6000070008000000000000004
0190f5a6000070008000000000000001
0190f5a27c3e7b1a9d2e3f4a5b6c7d8e
03a107bff3ce10be1d70dd18e74bc09967e4d6309ba50d5f1ddc8664125531b8
00000000000000000000000000000000
c2f480d4dda9f4522b9f6d590011636d904accfe59f12f9d66a0221c2558e3a2
0000019b2822adc0
```

- `signature`: `k9VqkETpDtlr8S1rk4F5K3Z513P7t-EL2k3MoLdOCrxuQkn5QN1hOj-kXBYFCJhHqFPDrYHM8nB1BhqE8PbuDQ`
- The link for it (`k` = the secret as base64url, `fp` = A's account fingerprint, A being the account's root):

  ```
  https://relay.example.com/i/0190f5a6-0000-7000-8000-000000000004#v=2&k=zMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMzMw&fp=805508403813966578202400048639&a=0190f5a2-7c3e-7b1a-9d2e-3f4a5b6c7d8e&t=0190f5a6-0000-7000-8000-000000000001
  ```

### Phase 3 vectors

These were computed by `relay/test/vectors/phase3_vectors.py` (`python3 -I relay/test/vectors/phase3_vectors.py`, Python `cryptography` 45.0.6), an implementation independent of the Rust and Elixir code. Before printing, the script checks its hand-written Noise `K` against the published cacophony vector for `Noise_K_25519_ChaChaPoly_BLAKE2s` and re-derives devices A and B above. Every key, nonce and ephemeral secret here is a fixed test value. Implementations MUST reproduce the signatures, layouts, hashes and the link blob, MUST open the wraps, and MUST reject the negative wrap; reproducing the wraps byte for byte needs the stated ephemeral secrets (21.4). The Noise `K` pattern is the one in section 7.4 of the Noise specification, revision 34.

**Device C** (a third test device, new in phase 3): the Ed25519 seed is `0x80..0x9f`, and the X25519 secret is `0xa0..0xbf`.

| | Device C |
|---|---|
| Ed25519 public (hex) | `cd14b37f956e953194ff7fb73b3d81dcc561d61a7538094b7c3e1a643ee5f3aa` |
| `device_id` | `zRSzf5VulTGU_3-3Oz2B3MVh1hp1OAlLfD4aZD7l86o` |
| X25519 public (hex) | `605a725d2a4adfeeb1a29e17edd621c1b7593ee8cdbc44ac6c4ab6e2f805d23c` |
| `binding_sig` | `rc9bV4tzXODkq5IkGu9t333PDeET5fsGQExgnW5e0mzOIuul9Kt1cBmIqGBlTcl9gCNPcfy5taZ3KJWuugbGBA` |
| Fingerprint | `18471 19525 54650 81840 12110 65973` |

**Mailbox item from A to B and C** (21): `relay_origin` `https://relay.example.com`, `item_id` `0190f5a8-0000-7000-8000-000000000001`, `content_kind` 1, sender account `0190f5a2-7c3e-7b1a-9d2e-3f4a5b6c7d8e` and device A, `created_at` 1765300200000, `expires_at` 1765905000000 (7 days later), content key = 32 bytes of `0x11`. In the encrypted body: `share_id` `0190f5a8-0000-7000-8000-000000000002` and `doc_version` 3.

The document: title `Weekly report`, description `Numbers for the week.`, tags `report` and `weekly`, and this 94-byte HTML:

```
<!DOCTYPE html><html><head><title>Weekly report</title></head><body><p>Hello</p></body></html>
```

`content_hash` = `024dd07b14e95feb9eceb34c961364913d9b39db113a812dea243081c5745022`. `document_body` is 205 bytes:

```
0190f5a800007000800000000000000200000003000d5765656b6c7920726570
6f727400154e756d6265727320666f7220746865207765656b2e020006726570
6f727400067765656b6c79024dd07b14e95feb9eceb34c961364913d9b39db11
3a812dea243081c57450220000005e3c21444f43545950452068746d6c3e3c68
746d6c3e3c686561643e3c7469746c653e5765656b6c79207265706f72743c2f
7469746c653e3c2f686561643e3c626f64793e3c703e48656c6c6f3c2f703e3c
2f626f64793e3c2f68746d6c3e
```

It pads to the 64 KiB bucket: `padded_plaintext` is `000000cd`, the body, then zero bytes to 65520 bytes, and the ciphertext is 65536 bytes. `body_aad` is 107 bytes:

```
636c617564657474652d72656c6179006d61696c626f782d626f647900763100
001968747470733a2f2f72656c61792e6578616d706c652e636f6d0190f5a800
007000800000000000000103a107bff3ce10be1d70dd18e74bc09967e4d6309b
a50d5f1ddc8664125531b8
```

- Ciphertext, first 32 bytes: `a5bc975b780966f1c74238026a2f173ea13130040c390df33b659d0354f27ec2`
- Ciphertext, last 16 bytes (the tag): `1997385a105e0e804c2a81f1776ea238`
- `body_hash`: `2a283c6792b89444e95590d3339faa168356c3beabf45755d87c4fda60555980`

The header is 242 bytes (B's id sorts before C's):

```
636c617564657474652d72656c6179006d61696c626f782d6974656d00763100
001968747470733a2f2f72656c61792e6578616d706c652e636f6d0190f5a800
0070008000000000000001010190f5a27c3e7b1a9d2e3f4a5b6c7d8e03a107bf
f3ce10be1d70dd18e74bc09967e4d6309ba50d5f1ddc8664125531b80000019b
041762400000019b2823e640000100002a283c6792b89444e95590d3339faa16
8356c3beabf45755d87c4fda6055598000022543b92ff1095511476adc8369db
6ddc933665a11978dda1404ee1066ca9559dcd14b37f956e953194ff7fb73b3d
81dcc561d61a7538094b7c3e1a643ee5f3aa
```

- `signature` (A): `Hgjqmh7ViMb1xvrPCixCrctx4ypBvi5nyxAcDgJ5SosenoIizsMArY2Wg-BzlWkz8EwGQ7M4iWZ-WumpeSqjCw`
- `header_hash`: `e233994c9408c928c78613979508d3f7122b8a431dcdc792de402233a26fb142`

**Wrap to B** (A's X25519 static, B's X25519 public, ephemeral secret = 32 bytes of `0x22`, payload = the content key). The prologue is 171 bytes:

```
636c617564657474652d72656c6179006d61696c626f782d7772617000763100
001968747470733a2f2f72656c61792e6578616d706c652e636f6d0190f5a800
007000800000000000000103a107bff3ce10be1d70dd18e74bc09967e4d6309b
a50d5f1ddc8664125531b82543b92ff1095511476adc8369db6ddc933665a119
78dda1404ee1066ca9559de233994c9408c928c78613979508d3f7122b8a431d
cdc792de402233a26fb142
```

- Wrap (80 bytes): `0faa684ed28867b97f4a6a2dee5df8ce974e76b7018e3f22a1c4cf2678570f2023216578ff4f899dcb17fb70a36f1664207ebdb05a1cb62ac2d8a49cc53e4146d460e259e404a6acb5518dc9126f9ec7`
- Handshake hash: `580e73cf532121729a23e1eb27011cb0f343681aab93cf7a03fd122e12b84452`

**Wrap to C** (ephemeral secret = 32 bytes of `0x33`). Its prologue is B's with C's `device_id` (`cd14b37f...e5f3aa`) in place of B's.

- Wrap (80 bytes): `7b0d47d93427f8311160781c7c733fd89f88970aef490d8aa0ee19a4cb8a1b149d777a97e252447372be699278a67f6caf939fd9489a2912d763b164295b8e7d8af1e584eb388a833406fb0c1e25260f`
- Handshake hash: `3d79731f47fba6e46d5743233c517cf276b3d908cdb598bfd2c0b1962baac8a4`

**Negative: a wrap to B with the all-zero ephemeral.** A recipient MUST reject it (21.4). It uses B's prologue above and `e` = 32 zero bytes, so `es` is 32 zero bytes; `ss` and the payload are as above. Only a holder of A's X25519 secret can make it. A reader that skips the 4.1 check on `e` (snow's `read_message` on its own, for one) opens it and gets the content key.

- Wrap (80 bytes): `0000000000000000000000000000000000000000000000000000000000000000fb0214339f4ceaaea936b4dd9f788812ff6c83d5ae32e99ac429345b6dac753cb748d1ab2b9bb0c77faa0f9dbb72336d`

**Private link** (22.4): `page_id` = 16 bytes of `0x44` (`RERERERERERERERERERERA`), `link_key` = 32 bytes of `0x66`, nonce = 12 bytes of `0x77`, plaintext = the 94-byte HTML above (a real export also carries the byte order mark and meta policy; the vector does not, to stay short). The AAD is 46 bytes: `636c617564657474652d72656c617900706167652d6c696e6b007631000144444444444444444444444444444444`. `link_blob` is 123 bytes:

```
01777777777777777777777777e12bef0484f3ce459dc6adb9f233a63e610a07
7d063c72f32ac6d4095176c74f5491bd78af61557505858e893fb2ef5a903a1f
e5a5ee5a81cb4d0d66b142325c13f1ccd629e1a221f400f647e502e345c55de2
6f1f54b5de2a8ddfe1c4fe804681ce4ee6b8fba4e1fcb756646800
```

- SHA-256 of the blob: `535f13d2d7439d03832d169555ef79628c069ead5f91bf46258583e1d8b983a4`
- The link, with an example content origin (a test key only):

  ```
  https://pages.example.net/l/RERERERERERERERERERERA#v=1&k=ZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmZmY
  ```

**Publishing that link, by A** (22.5; op 1, mode 2, revision 1, `issued_at` 1765300300000, `expires_at` 1765905100000, content = the blob). It is 176 bytes:

```
636c617564657474652d72656c617900706167652d6f70007631000100196874
7470733a2f2f72656c61792e6578616d706c652e636f6d444444444444444444
44444444444444020190f5a27c3e7b1a9d2e3f4a5b6c7d8e03a107bff3ce10be
1d70dd18e74bc09967e4d6309ba50d5f1ddc8664125531b80000019b0418e8e0
000000010000019b28256ce00000007b535f13d2d7439d03832d169555ef7962
8c069ead5f91bf46258583e1d8b983a4
```

- `signature`: `HgKfQzjidJTefXLZ2VCYR_VLKpnQjw4_7I29-74Gnon570egBqfTQCx74FloXpR1DUwnn7mBnVfJO25GVQi4Cg`

**Unpublishing it, by A** (op 3, mode 2, revision 1, `issued_at` 1765300360000; `expires_at`, `content_size` and `content_hash` zero). It is 176 bytes:

```
636c617564657474652d72656c617900706167652d6f70007631000300196874
7470733a2f2f72656c61792e6578616d706c652e636f6d444444444444444444
44444444444444020190f5a27c3e7b1a9d2e3f4a5b6c7d8e03a107bff3ce10be
1d70dd18e74bc09967e4d6309ba50d5f1ddc8664125531b80000019b0419d340
0000000100000000000000000000000000000000000000000000000000000000
00000000000000000000000000000000
```

- `signature`: `4zCsAySyWkVc82piCurNjk88JXwhU-Ptb3P0aN_LMpXk1rnM_-al-8nS5v15M_fFpk1cEG735lB6TLD_cF6tCg`

## 20. Changelog

Amendments since the first reviewed draft (#1135), each made to match the code as built and merged on `feat/relay`. "D" numbers are lead decisions recorded on #1111.

| Amendment | Sections | Source |
|---|---|---|
| Errors and close codes for disabled features, ticket cap, redeem clock skew, root post, reused `request_id`, data before `paired` (`4009`) and oversize frames (`1009`); revoked control sockets close with `4010 token_revoked`; `/login/poll` exempt from the login limit; extra per-IP and per-account rate limits keyed on IPv6 /64; canonical code form for ticket hashes; pipe backpressure; sweeper retention; serialized refreshes (D38); readiness and no re-delivery of missed pushes (D44, D45) | 3.2, 5.1, 5.2, 6.4, 7.3, 8.2, 9.1, 9.3, 15, 16 | #1139 and #1140, folded into #1135 before it merged (D44); listed for completeness |
| Pipe frames are metered at payload + 64 bytes against `pipe_max_bytes`, the daily quota and the in-flight limit (D46); the both-full flow-control rule | 3.1, 9.2, 9.3, 15, 17.4 | #1139 |
| Recovery closes sockets with reason `token_revoked` and pipes with `revoked`, after pushing `device_revoked` | 5.2 | #1139 (code), editorial |
| `:crypto.verify` key form confirmed by the vector tests; OIDC library is `oidcc` 3.9 | 2.3, 18 | #1139 |
| `hello` `head` is required; a missing head or one naming another account is `protocol_error`; peer `hello` timeout 15 s; `session_ended` may come instead of the host's `hello` | 10.5, 15, 16 | #1143 |
| How a reported head is checked; `session_ended` reasons `device_log_rollback` and `device_log_unavailable` (D54) | 6.6, 10.5, 11.5, 16 | #1143 |
| A rollback seen through a `hello` ends every live session of the account (D53), plus the in-memory rollback floor | 6.6, 6.7, 17.2 | #1143 |
| A resume of a session that ended for `access_revoked` or `device_revoked` is denied `no_access`; resume matches device and account; end reasons remembered 10 min; `server-events-dropped` always sent on resume | 11.4, 15 | #1143 |
| The re-check on resume is the offer's log fetch, the `hello` head check and a check against the pin just before serving | 11.4, 11.5 | #1143 |
| Offers that fail verification, or come from an account in rollback, get no answer; at most 16 offers verified at once | 8.2, 15, 17.4 | #1143 |
| A host lists `direct_wss` in `hello` only when it can offer a direct listener | 10.5 | #1143, #1150 |
| Direct upgrade: relay-mode listener, IPv4 candidates, guest candidate filter, drain extension, `transport_moved` without a direct socket, `transport` in the session list, role on a new direct socket | 11.1 to 11.5, 15 | #1150 (amended there; checked for consistency here) |
| Presence is kept for consumers that start listening later | 7.5 | #1146 |
| A rewritten root must be told apart from a rollback by refetching from `seq = 0`; at `hello` it ends every session of the account with `device_log_rollback`, without stopping agents, and sets the rollback floor; pages must start where asked, and a whole fetch is bounded | 6.6, 11.5 | #1146, #1149 |
| Over a real relay a revoked guest derives `device_revoked` from the `4010` close of its pipe together with its own control socket's `4010` or `device_revoked` push; the reason is display only (D58) | 11.5 | #1146, #1148 |
| When a client stops reconnecting, with typed stop reasons | 7.2 | #1145, #1153 |
| The approver binds approve and deny to the `enrolment_id` and the device it showed; a changed re-push withdraws the request | 6.4 | #1153 |
| The approver turns `expires_in` into an absolute expiry, forgets the ticket at expiry or once answered, and does not offer the QR link for copying | 6.4 | #1153 |
| A `device_revoked` push, `4010` or refused token never makes a client forget its account without the verified log; local, user-confirmed removal (D63); sign-out replaces the key | 6.5 | #1153 |
| What one install is: data directory on desktop and server (D32, D34), per-install id on iOS with `AfterFirstUnlockThisDeviceOnly` (D60) | 4.1 | #1145 |
| Events `team_rename`, `team_remove_member`, `team_invite_decline`; push `team_renamed`; who may send each event | 7.4, 12.2 | #1166 |
| `owner_account_id` in `team_list` and `team_member_left`; `invites` in `team_list`; `head` may be `null`; `reason` in `team_member_left`, which also reaches the former member | 12.2 | #1166 |
| No rejoin after `phx_close` on `team:`; `feature_disabled` as a `team:` join error; optional `app_version` in the `team:` join | 7.3, 12.2, 16 | #1166 |
| Store fields (`owner_account_id`, `inviter_account_id`, `used_by_account_id`, `declined_at`, the shared device's account); owner rules (D50); removal scope (D51); invite life | 12.1, 17.1 | #1166 |
| Team errors and check order; `invalid_invite` and `invite_expired` as Channels codes; new codes `already_member`, `too_many_teams`, `team_full`, `too_many_invites` | 12.2, 16 | #1166 |
| Team rate limits and caps, with the best-effort `open_invites_per_target`; invite retention; targeted invites also limited to 7 days | 12.3, 15 | #1166 |
| `/i/<invite_id>` page, and `404 feature_disabled` with teams off; the `invite` log filter note | 12.3 | #1166 |
| Team log access ends with the shared team, recent-connect access does not; no `device_log_updated` to teammates | 6.6 | #1166 |
| `team-invite` test vector | 19 | #1166 (`team_invite_test.exs`), checked independently with Python `cryptography` 45.0.6 |
| The rate-limit table in 15 was split by the Keying and Retention paragraphs; rows moved back into the table | 15 | editorial |
| Connect offers from unpinned accounts get no answer and no prompt; the TOFU prompt for them is removed; other accounts are trusted only through team membership (pinned via their logs) and host grants (D66) | 6.7, 8.2, 12.3, 17.2, 17.4 | lead decision on #1167 |
| An invalid peer log at `hello` counts as a rollback (fail closed) | 6.6, 10.5 | #1168, lead decision on #1167 |
| Non-token socket refusals stop after N consecutive attempts with the typed stop reason `relay_refused`; client gap tracked in #1169 | 7.2 | lead decision on #1167 |
| Replaces the row above: after 10 consecutive socket refusals with the same code, `signature_invalid` or `nonce_invalid`, a client retries only about every 15 minutes and says why. It does not stop, and there is no `relay_refused` stop reason: a host that stopped could not learn of revocations | 7.2, 11.5, 15 | #1169 (security review) |
| A sender MUST NOT send a `null` hello head; `too_many_invites` must name the cap hit; both tracked in #1170 | 10.5, 16 | lead decision on #1167 |
| Both as built: a guest with no own pin sends no connect request, a host with none closes the pipe without a `hello`; each `too_many_invites` cap has its own message | 10.5, 16 | #1170 |
| Team invites may expire up to 7 days plus the 120 s skew allowance, as intended | 12.3, 15 | lead decision on #1167 |
| Only link invites carry the expected fingerprint; trust in another account is conferred by a host grant, and the grant UI shows the account's fingerprint; leftover prompt wording removed | 6.7, 8.2, 17.2 | review of #1167 |
| Attribution of prompts, steers, answers and approvals, and workspace presence (`presence.update`, `presence.leave`, `workspace-presence`) | 11.6 | #1127 |
| A repeat of a prompt that waits in a headless server's queue is answered as the first was and not queued again | 11.6 | #1464 |
| Link version 2 (`v`, `a`, `t` in the fragment): the link's fingerprint is bound to the inviter account before the redeem and persisted; a failed or unresolved link redeem quarantines the teams that appeared; pins record `verified_by`; the client checks invite expiry itself; §19 gains the link; the limit of the `head` shortcut is stated (D71) | 12.2, 12.3, 19 | review of #1227 |
| Version 2 is the only link format, a link without `v=2`, `a` or `t` is malformed; a bound fingerprint is never replaced; on a failed redeem only `t` and the teams that appeared are quarantined, and only `a`, when its log contradicts `fp`, is refused: nothing the relay alone named is (D72) | 12.3, 19 | review of #1227 |
| Push wake: `push_register` rules (own device only, re-checked active under the account share lock, one device per token, deleted on revoke and recovery, platforms in discovery); host wake `push_wake` to the sender's own account only, never another account, team or grantee, and no target can be named; exact APNs and FCM payloads and headers; limits per device and per account; dead tokens dropped; the held-connect wake of the earlier draft is not built (13.3) | 3.1, 3.2, 7.4, 13, 15, 17.1, 18 | #1132. PROTOCOL did not say whom a host may wake, so wakes are limited to the own account |
| Push wake, after review: a token held by another account's active device is refused (`unauthorized`), not moved; at most 10 devices per account hold a registration (`too_many_push_registrations`); registrations of one token and of one account are serialised | 13.1, 15, 16 | #1132 (review of #1269) |
| Phase 3, additive: the mailbox (21) with its signed header (`share_id` and `doc_version` in the encrypted body, D86), desktop-only recipients (D85), padded body, Noise `K` key wraps, endpoints, `mailbox_item` event, addressing rule and caps (D76 to D78, D81); pages (22) with the content host, public pages, private links, signed page operations, reports and takedown, `pages` off by default (D83); the `mailbox` and `pages` flags and limits; `u32` notation and five labels; the X25519 key's second use in `K` wraps; threat rows; libraries; phase 3 vectors with device C | 1, 2.1, 2.2, 3.1, 3.2, 4.1, 7.4, 15, 16, 17, 18, 19, 21, 22 | #1278, ahead of the code (#1279 to #1283); vectors from `relay/test/vectors/phase3_vectors.py` |
| Phase 3, after review of #1293: log reads for mailbox senders and addressable accounts, per account (6.6); a recipient that cannot read the sender's log drops the item unless its pin suffices (21.9); `device_ids` in `not_reachable` and `mailbox_full`, and the one-reseal retry rule; the relay refuses non-desktop recipients (D85); the 4.1 check before `read_message`, with a negative vector; idempotent re-posts and publish retries; a sent-items list; fetch and ack limits; the link version in its AAD; strict fragment parsing; report counts with first and newest reports kept; taken-down pages keep their slot; private links are republished in place only when the old link is pasted back (D85) | 6.6, 15, 16, 17, 18, 19, 21, 22 | review of #1293 |
| Mailbox, as built: feature checked before the token on every mailbox endpoint (D88); `device_revoked` for an inactive calling device; check order of a post written out, with the codes for a wrong origin, a sender mismatch and a `body_hash` mismatch (`invalid_request`) and an inactive sender (`device_revoked`); the stored-header idempotency check moved before the time and addressing checks; re-posts count against the post limit; addressing re-checked under locks; `retry_after` on the fetch cap is not a backoff; `HEAD` on a fetch refused; a lost body deletes its item; `next` is `null` when `more` is `false`; `405` on `HEAD` in 16 | 16, 21.6 | #1280 (review of #1296) |
| Envelope, as built: a header with more than 256 recipients is refused as the protocol maximum, a relay's lower cap being the relay's to enforce; an item is expired only when the clock is after `expires_at` + 120 s; title, description and tag limits count Unicode scalar values; a fragment without `v` is malformed, nothing in it is percent-decoded, and the browser reader applies the same rules; clients refuse phase 3 features on an origin over 255 bytes; an item refused at step 4 for anything but expiry keeps its replay record 30 days from first sight, and an item whose expiry was validated keeps it until `expires_at` + 120 s with no other cap | 21, 21.2, 21.9, 22.1, 22.2 | #1279 (review of #1299) |
| The phase 3 log-read rules apply only while `mailbox` is on, and posting gives the sender no read access to a recipient's log | 6.6 | #1280 (review of #1296) |
| Mailbox fetches do not count against `account_daily_pipe_bytes` | 17.4 | #1280 (review of #1296) |
| A link's fingerprint binding is tentative until a passing redeem confirms it, and a later link replaces a tentative one; the local "forget this binding"; the pre-redeem team snapshot includes the cached list; a targeted accept keeps its membership when a check could not be run (transport errors, `rate_limited`, local database errors) | 12.3 | #1256 |
| An accepted identity change rebinds; the pre-redeem snapshot adds every team a settled sync listed; a proposed grant is confirmed only for its target, or for a link only for someone who joined after it was created | 12.3 | #1268 |
| No relay answer drops or weakens a link's fingerprint binding; forgetting a binding takes the fingerprint the person reads out and acts only when it is the one the relay serves now, then lifts a refusal and binds that fingerprint confirmed, verified by comparison (a refusal is otherwise lifted only by a passing redeem whose link fingerprint matches the served log); typing the link's fingerprint while the relay serves another key changes nothing (`served_key_differs`) | 12.3 | D74, #1268 |
| Pages, as built (#1297): the feature flag before the `Accept` and token checks (D88); `403 pre_enrolment_only`; a token/op mismatch as `invalid_request`; a retried publish's answer may be stale; unpublishing a taken-down page changes nothing; report `400` and `403` with the same-origin rule; reports deleted with their page; "page loads" defined; the content host serves only its own `Host`; numeric IPv4 hosts compared canonically | 15, 22 | #1281, review of #1297 |
| Receiving, as built (#1282): a recipient that cannot verify the sender's current log (refused, unreachable, invalid, rolled back, or an identity change) holds the item instead of falling back to its pin (D93); the per-item fetch cap answers `429 fetch_limit`, apart from the fetch rate's `rate_limited` | 15, 16, 21.6, 21.9 | #1282, review of #1304 |
| The relay answers a self-revoking `device_log_append` before the revoke's side effects, so that device receives the reply before its socket closes; that device advances its pin from a reply that names exactly the entry it signed, and from nothing else; the reply is the relay's claim, and a relay that lies leaves a wiped device listed as active (accepted) | 6.5 | #1421 |
| The relay re-checks that the device is active when a token, an open control socket or a pipe ticket is used, not only when tokens are issued: `401 token_revoked` on bearer routes (the mailbox keeps `403 device_revoked`), `device_revoked` on joins and `device:` events followed by close `4010`, close `4010` on a pipe ticket; a join or event the relay cannot check closes the socket with `1013`; a mailbox post by an inactive device does not count against the account | 5.1, 7.3, 21.6, 22.5 | #1426 |
| Local removal finishes when the keychain refuses to delete, and says what may remain; the client offers it outright after a half-finished sign-out and when the relay says the device was revoked, and never runs it without the user (client-side; nothing on the wire changes) | 6.5 | #1417, #1426 |
| The reconnect backoff starts again only once every topic has joined, not when the socket opens (client-side) | 7.1 | #1426 |
| Void invites (inviter device no longer active) do not count toward the per-team, per-(team, target) and per-target open-invite caps, and `team_list` does not list them | 12.1, 12.2, 15 | #1171 |
| A leave whose reply was lost, or that was refused with `unauthorized`, forgets the team if the first `team_list` read after it with no redeem running no longer lists it, unless the account rejoined in between; what a failed redeem may have joined is hidden at once, before a sync quarantines it (client-side; nothing on the wire changes) | 12.3 | #1374 |
| An open control socket that only listens is re-checked every 5 minutes and closed with `4010` if its device is no longer active; a `team:` join whose membership lookup fails closes the socket with `1013` instead of answering an error; the tokens of a device's sign-in enrolments are bound to it in the transaction that appends it, and a sign-in enrolment racing that append gets `device_known`; a sign-in request is taken once, and a copy gets `invalid_request` | 5.1, 6.4, 7.3, 15 | #1426 |
| A targeted invite whose reply fails a check quarantines the team the invite was listed for, whether or not `team_list` has it (amends D72), and is refused if the reply names another; an invite the relay does not list is not redeemed; sharing and contact sessions treat a team pending quarantine as quarantined; no team is created while a redeem runs or a comparison is pending; an unconfirmed leave survives a restart; a log read refused with `rate_limited` is retried, not held against the account (client-side; nothing on the wire changes) | 12.3, 21.8, 21.9 | #1374, #1473 |
| Redeems run one at a time; the team of a redeem that passed its checks is known at once; an item from a sender known only through a team pending quarantine is held, not dropped and acknowledged (client-side; nothing on the wire changes) | 12.3, 21.9 | #1473 |
| A client repeats an own-log check that failed for a passing reason, on the same socket and with backoff; a host re-checks live peers once its socket is back; re-verifying an account under a new root clears its rollback floor (client-side) | 6.6, 6.7, 7.4, 11.5 | #1488, #1465 |
| An item is also held while its sender is about to be pinned, and while `team_list` cannot be read; the teams a failed redeem quarantined are left without holding up the next redeem (client-side; nothing on the wire changes) | 12.3, 21.9 | #1473 |
| A listed team that was not created, joined or confirmed on this device is unconfirmed: only named for the user to confirm or leave, and items from its members are held (amends D71 and D72; client-side; nothing on the wire changes) | 12.3, 21.8, 21.9 | D105, #1542 |
| Tokens refused with `signature_invalid` or `nonce_invalid` at `/tokens/device` count towards the slow retry like refusals of the socket; a host re-checks live peers also when its client dropped relay events (client-side) | 5.4, 7.2, 11.5 | #1465 |

## 21. Mailbox (phase 3)

The mailbox carries a document version from one device to a set of other devices, encrypted end to end, whether or not the recipients are online (D76). The relay stores each item as ciphertext until every recipient has acknowledged it, the sender withdraws it, or it expires. It can read the header (who sent what size to whom, and when) but never the document. A client whose relay origin is longer than 255 bytes (2.2) offers neither the mailbox nor pages on that relay. Sections 21.2 to 21.5 are what the envelope module (#1279) implements; 21.6 to 21.10 are what the relay (#1280) and the client (#1282) implement.

### 21.1 Model

- An **item** is one sealed document version addressed to 1 to `mailbox_max_recipients` recipient **devices**. It has a client-generated `item_id` (2.1), one signed header, one Ed25519 signature, one 80-byte key wrap per recipient (21.4) and one body ciphertext (21.2).
- Every item has its own **content key**: 32 bytes from a CSPRNG, used to seal exactly one body and never stored by the sender after the item is sent. The body is sealed once and the key wrapped once per recipient.
- A **share** is a thread of items from one sender account: the sender picks a random `share_id` (a UUID, 2.1) when the user first shares a document with a set of people, and reuses it for every later version shared in that thread (D80, D81). It is never the local document id. A share whose eligible recipient devices exceed `mailbox_max_recipients` is sent as several items with the same `share_id` and `doc_version`, each with its own `item_id` and content key and a disjoint recipient set.
- A **delivery** is the relay's record that one recipient device has not yet acknowledged one item.

### 21.2 Layouts

**Header.** The sender's device signs this layout:

```
mailbox_header = prefix("mailbox-item")       bytes[32]
               || relay_origin                str16      at most 255 bytes
               || item_id                     uuid
               || content_kind                u8         1 = document version; no other value is defined
               || sender_account_id           uuid
               || sender_device_id            bytes[32]
               || created_at                  ts_ms
               || expires_at                  ts_ms
               || padded_size                 u32        length of the body ciphertext, a bucket (below)
               || body_hash                   bytes[32]  SHA-256 of the body ciphertext
               || recipient_count             u16        1 .. mailbox_max_recipients
               || recipient_device_ids        bytes[32] × recipient_count
signature   = Ed25519-Sign(sender_device_secret, mailbox_header)
header_hash = SHA-256(mailbox_header)
```

The header is 153 bytes plus the origin's byte length plus 32 bytes per recipient (242 bytes for the vector in 19, with a 25-byte origin and two recipients). `recipient_device_ids` are sorted in ascending order of their raw bytes (unsigned, lexicographic) and contain no duplicates. A parser MUST reject a header with a trailing byte, an unknown `content_kind`, a `recipient_count` of 0 or over 256, or recipients out of order or repeated. 256 is the protocol maximum; a relay that advertises a lower `mailbox_max_recipients` enforces it itself when an item is posted (21.6), and a client parsing a header uses 256.

**Document body.** For `content_kind = 1` the plaintext body is:

```
document_body = share_id       uuid       21.1
              || doc_version   u32        the document's version number, 1 or more
              || title         str16      1 .. 800 bytes of UTF-8, at most 200 characters
              || description   str16      0 .. 8000 bytes, at most 2000 characters
              || tag_count     u8         0 .. 32
              || tags          str16 × tag_count, each 1 .. 160 bytes, at most 40 characters
              || content_hash  bytes[32]  SHA-256 of html
              || html_len      u32        1 .. 5000000
              || html          bytes[html_len]   UTF-8
```

The character limits count Unicode scalar values, as the app's document rules do (`src/documents/rules.rs`), and the recipient applies its own rules again (D82). The body carries nothing else (D81): no repository, workspace, chat or harness name, no local document id, and no provenance. The sender's account and device are in the header. `share_id`, `doc_version` and `content_hash` are inside the body, not the header (D86): none of the relay's checks uses them, and in the header they would let the relay group items into threads, count a document's versions, or match a shared version with a public page of the same HTML. They are still covered by the signature, through `body_hash`. A sender with more than 32 tags sends the first 32.

**Padding (D81).** The body is padded to a **bucket**: the smallest power of two that is at least 65536 (64 KiB) and at least `4 + len(document_body) + 16`. The largest bucket is 8388608 (8 MiB), so the buckets are 64 KiB, 128 KiB, 256 KiB, 512 KiB, 1 MiB, 2 MiB, 4 MiB and 8 MiB. A body that needs more than 8 MiB cannot be sent.

```
padded_plaintext = body_len         u32        len(document_body)
                 || document_body   bytes[body_len]
                 || zero bytes      until len(padded_plaintext) = bucket - 16
```

`padded_size` in the header is the bucket, which is the length of the ciphertext (the padded plaintext plus the 16-byte tag), not of the plaintext.

**Body encryption.** ChaCha20-Poly1305 (RFC 8439, the IETF variant: 12-byte nonce, 16-byte tag):

```
body_aad   = prefix("mailbox-body")   bytes[32]
           || relay_origin            str16
           || item_id                 uuid
           || sender_device_id        bytes[32]
ciphertext = ChaCha20-Poly1305-Seal(key = content_key, nonce = 12 zero bytes,
                                    aad = body_aad, plaintext = padded_plaintext)
```

The all-zero nonce is safe only because every content key seals exactly one body. A sender MUST NOT seal two bodies, or the same body twice, under one content key.

### 21.3 Sealing an item

The sender performs these steps in this order. Nothing an earlier step takes as input depends on a later one:

1. Build `document_body` and `padded_plaintext` (21.2).
2. Draw `content_key` (32 bytes) and `item_id` from a CSPRNG.
3. Seal the body: `ciphertext` (21.2). `padded_size = len(ciphertext)`.
4. `body_hash = SHA-256(ciphertext)`.
5. Build `mailbox_header` with the sorted recipient set, and sign it.
6. `header_hash = SHA-256(mailbox_header)`.
7. For each recipient, in header order, build its `wrap_prologue` and its wrap (21.4).
8. Erase `content_key` and every ephemeral secret.

The signature covers the header only. The wraps cannot be signed, because each wrap's prologue includes `header_hash`, and the body is covered through `body_hash`. Each wrap is authenticated to the recipient by the Noise `ss` term (the sender's static key) and bound to this header by its prologue.

### 21.4 Key wrap (Noise `K`)

Each recipient device gets the content key in one Noise **one-way** handshake message, pattern `K`, protocol name:

```
Noise_K_25519_ChaChaPoly_BLAKE2s
```

The name is exactly 32 bytes, so Noise's initial `h` is the name itself with no padding and no hashing. Pattern `K` (Noise specification, revision 34, section 7.4) is:

```
K:
  -> s
  <- s
  ...
  -> e, es, ss
```

- **Initiator:** the sender. Its static key is its X25519 key (4.1). The remote static is the recipient's `x25519_pub` from the recipient's add record in a log the sender has just fetched and validated (6.3, 21.8), with its binding signature checked (4.2).
- **Responder:** the recipient. Its static key is its own X25519 key. The remote static is the sender device's `x25519_pub` from the sender account's validated log.
- **Prologue:**

  ```
  wrap_prologue = prefix("mailbox-wrap")   bytes[32]
                || relay_origin            str16
                || item_id                 uuid
                || sender_device_id        bytes[32]
                || recipient_device_id     bytes[32]
                || header_hash             bytes[32]
  ```

  It is 171 bytes with the 25-byte example origin.
- **Payload:** exactly the 32-byte `content_key`. The ephemeral key is fresh for every wrap.
- **Wrap:** the single handshake message, exactly **80 bytes**: the ephemeral public key (32), then the encrypted payload (32) and its tag (16).

The handshake is not continued: neither side calls `into_transport_mode()`, and no transport messages exist. Before it reads the message, the recipient MUST apply the X25519 test of 4.1 to the wrap's first 32 bytes (the ephemeral key) and reject a non-contributory one. `read_message` alone does not satisfy this: snow 0.10.3 accepts an all-zero `es` output and opens such a wrap (the negative vector in 19). In this repository that is the §4.1 check in `src/device_identity/` (`is_low_order_x25519`, today a private helper, which #1279 must expose as `pub(crate)`). The recipient then reads the message with `read_message` and MUST reject a payload that is not exactly 32 bytes. Any failure is fatal for the item.

The sender's `es` and `ss` terms use the X25519 key that also serves as the Noise `KK` static key (10.1). The distinct protocol name (it is Noise's initial handshake hash and chaining key, so every derived key depends on it) and the `mailbox-wrap` prologue keep the two uses apart (4.1).

**Implementation note.** `snow` 0.10.3 lists `K` among its `HandshakePattern` variants, and its vector tests (`tests/vectors.rs`, behind its `vector-tests` feature) run every cacophony vector, one-way patterns included, which covers `Noise_K_25519_ChaChaPoly_BLAKE2s`. That harness pins the ephemeral with `Builder::fixed_ephemeral_key_for_testing_only`, a `#[doc(hidden)]` method with no feature gate; an implementation may use it in tests only, to reproduce the wraps in 19, and MUST NOT call it outside tests. In review of #1293 both wraps in 19 were reproduced byte for byte with `snow` =0.10.3 and that method, so one-way `K` works with our keys; the envelope issue (#1279) still keeps its spike as the first test (D77). At minimum an implementation MUST open the wraps in 19 and reject the negative one.

### 21.5 Upload and delivery framing

Items cross HTTP as one binary body, never as base64 in JSON. Content type `application/vnd.claudette.mailbox-item`.

```
item_upload   = header_len   u32
              || header      bytes[header_len]    mailbox_header
              || signature   bytes[64]
              || wraps       bytes[80] × recipient_count, in the header's recipient order
              || ciphertext  bytes[padded_size]

item_delivery = header_len   u32
              || header      bytes[header_len]
              || signature   bytes[64]
              || wrap        bytes[80]            the fetching device's wrap only
              || ciphertext  bytes[padded_size]
```

Both are parsed exactly: a short or long body, or a `header_len` that disagrees with the header's own length, is `invalid_request`. The largest upload is 4 + 8600 + 64 + 80 × 256 + 8388608 bytes with the default caps; the relay refuses a request body over `mailbox_item_max_bytes` + 65536 bytes with `413 item_too_large` before reading the rest of it.

### 21.6 Endpoints

Every mailbox endpoint is on the relay origin. The relay checks the feature first: with `mailbox` off (3.2) every mailbox endpoint returns `404 feature_disabled`, whether or not the request carries a token, valid or not (D88). Then it checks the token: a missing or bad one is `401` (5.1), a pre-enrolment one `403 pre_enrolment_only`, and a token whose device is no longer active in its account's current log epoch `403 device_revoked`. For a post, that device check is step 5 of the order below; on every other endpoint it comes right after the token.

**Post an item.**

```
POST /api/v1/mailbox/items
Authorization: Bearer cra_...
Content-Type: application/vnd.claudette.mailbox-item
<item_upload>
→ 201 {"item_id": "0190f5a8-0000-7000-8000-000000000001", "expires_at": 1765905000000, "recipients": 2}
→ 400 invalid_request | clock_skew
→ 403 signature_invalid | device_revoked | not_reachable | quota_exceeded
→ 409 mailbox_full
→ 413 item_too_large
→ 429 rate_limited
```

The relay checks, in this order:

1. The body length (`413 item_too_large`), before the content type and before reading the body.
2. The content type and the post rate limit (15). The limit counts every post, an identical re-post included. A post by a device that is no longer active counts against that device, not against the account.
3. The framing and header parse exactly (21.2, 21.5) (`invalid_request`).
4. `relay_origin` is its own (`invalid_request`).
5. `sender_account_id` and `sender_device_id` are the token's (`invalid_request`), and that device is active (`403 device_revoked`).
6. No item with this `item_id` is currently stored. A re-post of the identical header (same `header_hash`) of an item still stored returns the same `201` and changes nothing, so a client can retry a post whose answer it lost even after its clock skew allowance has passed or a recipient has stopped being addressable. Any other reuse is `invalid_request`. An expired item no longer counts as stored.
7. `created_at` within ±120 s of its clock (2.5), read when the request's headers arrived, so upload time does not count (`clock_skew`).
8. `expires_at` is after `created_at` and at most `mailbox_max_expiry_seconds` after it (`invalid_request`).
9. `padded_size` is a bucket (`invalid_request`) not above `mailbox_item_max_bytes` (`413 item_too_large`) and equals the ciphertext's length.
10. `SHA-256(ciphertext) == body_hash` (`invalid_request`).
11. The signature verifies under `sender_device_id` (2.3) (`403 signature_invalid`).
12. Every recipient is addressable (21.8), else `not_reachable`.
13. The caps of 21.10, `quota_exceeded` before `mailbox_full`.

The relay checks addressing again, and the stored-id rule, under locks that serialise the post with a revocation or recovery of the sender's or any recipient's account, so a post never leaves a delivery to a device revoked before it committed. For `not_reachable` and `mailbox_full` the relay checks **every** recipient and lists each failing one in the error's `device_ids` (21.6). It then stores the item, creates one delivery per recipient, and pushes `mailbox_item` (21.7). The relay never opens a wrap or the ciphertext; its signature check only keeps junk out, and recipients verify everything again (21.9).

`not_reachable` and `mailbox_full` carry the failing devices in the error object (16):

```json
{"error": {"code": "not_reachable", "message": "2 recipients cannot be addressed",
           "device_ids": ["zRSzf5VulTGU_3-3Oz2B3MVh1hp1OAlLfD4aZD7l86o", "JUO5L_EJVRFHatyDadtt3JM2ZaEZeN2hQE7hBmypVZ0"]}}
```

**Retry rule.** On either error the client removes the listed devices from the recipient set and, if any recipient is left, seals a new item once (a new `item_id`, content key and signature; 21.3). If that post fails too, it stops and tells the user which recipients it could not reach. It never retries a `not_reachable` device for the same send.

**List sent items** of the caller's account that are still stored, newest first:

```
GET /api/v1/mailbox/sent?before=<cursor>
→ 200 {"items": [{"item_id": "0190f5a8-...", "sender_device_id": "A6EH...", "created_at": 1765300200000,
                  "expires_at": 1765905000000, "padded_size": 65536,
                  "pending_device_ids": ["JUO5...", "zRSz..."]}],
       "more": true, "next": "1765300200000.0190f5a8-0000-7000-8000-000000000001"}
```

Items are ordered by (`created_at`, `item_id`) descending, the `item_id` compared as its 16 bytes. At most 1000 items per reply. `more` says whether older items remain; when it is `false`, `next` is `null`. When it is `true`, `next` is an opaque cursor (currently `<created_at>.<item_id>`) to pass as `before`, which returns the items strictly after that position in this order, so items with the same `created_at` are neither skipped nor repeated. Without `before` the list starts at the newest item. `pending_device_ids` are the recipients that have not acknowledged. The list holds no `share_id` or title, which only the sender's own records know (D86).

**List pending items** for the calling device, oldest first:

```
GET /api/v1/mailbox/items
→ 200 {"items": [{"item_id": "0190f5a8-...", "sender_account_id": "0190f5a2-...",
                  "sender_device_id": "A6EH...", "created_at": 1765300200000,
                  "expires_at": 1765905000000, "padded_size": 65536}]}
```

The list holds every unexpired, unacknowledged delivery to this device, at most `mailbox_pending_per_device` entries. Its fields are relay-supplied hints: the client takes every value it acts on from the verified header.

**Fetch one item.**

```
GET /api/v1/mailbox/items/<item_id>
→ 200 Content-Type: application/vnd.claudette.mailbox-item
      <item_delivery>
→ 404 not_found
```

`not_found` covers an unknown, expired, withdrawn or acknowledged item and one not addressed to this device, so ids cannot be probed. Fetching does not acknowledge. Each device may fetch each item at most **3** times; a further fetch gets `429 fetch_limit`, so re-fetching an 8 MiB item cannot be used for unlimited egress (the relay, #1280, MUST enforce this). Its `retry_after` is the time until the item expires, not a backoff: the count never resets, and a client does not retry the fetch; it drops the item as unreadable and acknowledges it. `fetch_limit` is distinct from the per-device fetch rate (15), which answers `429 rate_limited` with a short `retry_after` after which the fetch may be retried. A relay from before this change answers the cap with `rate_limited` too; a client tells them apart by its own count of fetches of the item, or by a `retry_after` longer than 300 s. `HEAD` on this path is refused (`405`) and not counted. If the relay has lost an item's body, it deletes the item and answers `not_found`. A client that has fetched an item keeps it until it has acknowledged it.

**Acknowledge** after the item is stored locally or deliberately dropped (21.9):

```
POST /api/v1/mailbox/items/<item_id>/ack
→ 200 {}
→ 404 not_found
```

The relay deletes this device's delivery. When an item has no delivery left, it deletes the item.

**Withdraw** an item the caller's account sent:

```
DELETE /api/v1/mailbox/items/<item_id>
→ 200 {"pending": 1}
→ 404 not_found
```

Any active device of the sender's account may withdraw. The relay deletes the item and every remaining delivery at once; `pending` is how many deliveries it deleted. A device learns the ids of items its account's other devices sent from the sent list below. A withdraw cannot recall a copy a recipient has already fetched: the client says so (#1282). An item of another account, or an unknown one, is `not_found`.

### 21.7 The `mailbox_item` event

When it stores an item, the relay pushes to every recipient device on `device:<id>`:

```json
[null, null, "device:JUO5...", "mailbox_item",
 {"item_id": "0190f5a8-0000-7000-8000-000000000001", "sender_account_id": "0190f5a2-7c3e-7b1a-9d2e-3f4a5b6c7d8e",
  "sender_device_id": "A6EHv_POEL4dcN0Y50vAmWfk1jCbpQ1fHdyGZBJVMbg", "padded_size": 65536, "expires_at": 1765905000000}]
```

The payload is a hint, like the list. Pushes are not re-delivered (7.3), so a client lists pending items (21.6) after every `ok` reply to its `device:<self>` join, as well as on each `mailbox_item`. Nothing in the mailbox runs at app launch unless the relay client has been started (#1282).

### 21.8 Who may address whom

**The relay's rule.** Each recipient device MUST be active in its account's current log epoch and be a desktop (`device_kind = 1` in its add record, D85), and its account MUST be one of:

- the sender's own account;
- an account that shares a team with the sender's account (only while `teams` is on; the device need not be shared to the team, 12.1);
- an account with which the sender's account had a connect request **accepted** within the last 24 hours: a device of either account sent a device of the other a connect request, and the host accepted it (8.3). This is per account, not per device, and unlike the log-read rule of 6.6 an offer that was not accepted does not count.

Otherwise the post fails with `not_reachable`, listing every failing device (21.6). The rule limits who can be sent unsolicited ciphertext; it is not a trust decision. Phones and servers therefore never have a delivery, and never list, fetch or acknowledge mailbox items.

**The client's rule (D78)** is stricter, and the relay cannot check it. A sender includes only:

- its own account's other **desktop** devices (`device_kind = 1`), not itself;
- desktop devices of another account whose pin was confirmed by `link` or `compared` (12.3). A `first_use` account must be compared first. A refused account, or one known only through teams that are quarantined, pending quarantine or unconfirmed (12.3), cannot receive.

Phones (`device_kind = 2`) and servers (`device_kind = 3`) are not addressed: they have no document viewer (D85), and the relay refuses them. The recipient keys come from logs fetched and validated (6.3, 6.6) while sending, never from a cached pin alone. A team share is addressed to the eligible members' desktops at send time; a member who joins later gets nothing sent earlier.

### 21.9 Opening an item

A recipient that fetches an item MUST, in this order:

1. Parse `item_delivery` and the header exactly (21.2, 21.5). Check that `relay_origin` is its configured relay, `item_id` is the one it fetched, and its own `device_id` is in `recipient_device_ids`.
2. Check the sender. The sender account is its own, or a pinned account that is not refused and not known only through quarantined teams (12.3); it fetches and validates that account's log (6.6), and `sender_device_id` MUST be active in it **now**. Otherwise it drops the item unopened and acknowledges it (D82). An item whose sender device has since been revoked is dropped the same way. A recipient may always read the sender's log (6.6). If the relay still refuses it (`unauthorized`), cannot be reached, serves a log that fails validation or rolls back the pin (`device_log_invalid`, `device_log_rollback`), or serves one that shows an identity change (6.7), the client **holds** the item: it does not fetch, open, store or acknowledge it (D93). It also holds an item from another account, pinned or not, that is known only through withheld teams (12.3) of which at least one is still pending quarantine or unconfirmed: the first `team_list` a settled sync reads, or the user, decides. It holds one whose sender is not pinned yet although one of the sender's teams is fine, since the next sync that can read the sender's log pins it; and, on a relay with teams, every item from another account while `team_list` cannot be read, whatever the state of the teams, since only that list says which teams a sender is in. While items wait for one of these, the client lists its pending items again after every sync, and after the `retry_after` (a minute if there is none) when `team_list` or the pending list could not be read. A failed read of `team_list` that would have shown a confirmed or joined team is repeated likewise. If every team of the sender was quarantined, or the sender is not pinned and in no team, the item is dropped and acknowledged as above; a pinned sender in no team is heard, as someone this device trusts. A team that is quarantined or pending quarantine still counts for a sender it no longer lists, if the sender was in it when its item was held, since the client leaves a team it quarantines. That memory covers at most 256 senders that still have an item pending, and does not survive a restart: afterwards a sender is judged by the list alone, so the held item of an unpinned sender who is in no team by then is dropped. A client that has listed but not yet fetched the item skips the fetch by the sender in the pending list (21.6), so a held item spends none of its 3 fetches. It tries again on a later listing, and the item stays held until the sender's log verifies against the pin, the user accepts a new identity (6.7; an item whose `sender_device_id` is not active in the accepted log is then dropped and acknowledged as above), or the item expires. The client never falls back to its stored pin to open an item whose sender's current log it could not verify. A held item keeps its pending slot (21.10) until then. This is client policy: the relay's behaviour is unchanged.
3. Verify `signature` under `sender_device_id` with `verify_strict` (2.3).
4. Check the times: `created_at` at most 120 s in its future, `expires_at` after `created_at` and at most 30 days after it, and not expired: the item is rejected when the recipient's clock is after `expires_at` + 120 s, so a clock exactly at `expires_at` + 120 s still accepts it.
5. Check `padded_size` is a bucket, equals the ciphertext's length, and `SHA-256(ciphertext) == body_hash`.
6. Read the wrap (21.4) with its own X25519 key, the sender device's `x25519_pub` from step 2 and the prologue rebuilt from the verified header. The payload is the 32-byte content key.
7. Open the body (21.2). Check `body_len ≤ padded_size − 20`, and that every padding byte is zero.
8. Parse `document_body` exactly, check `SHA-256(html) == content_hash`, and apply its own document rules (D82).

Any failure in steps 1 or 3 to 8 discards the item; the client acknowledges it so the relay can delete it, and records the failure locally without the item's contents. A client never shows any part of an item that failed a step.

**Replays and versions.** The client keeps every `item_id` it has accepted or dropped. When step 4 has validated `expires_at` (an accepted item, or one dropped as expired or at a later step), it keeps it until `expires_at` + 120 s, with no further cap: step 4 already bounds that to 30 days after `created_at`, and `created_at` to 120 s past the client's clock. An item dropped before step 4 validated its times, including one refused at step 4 for a future `created_at` or an invalid `expires_at`, is kept until 30 days after the client first saw it. The client acknowledges and ignores a repeat. Within one share (`sender_account_id`, `share_id`), the highest `doc_version` is the latest. A second item with a `doc_version` already held but a different `content_hash` is discarded, and the share is marked as having conflicting versions. The relay can still withhold or delay an item (17.2). Recipients of one item are not promised the same plaintext: ChaCha20-Poly1305 does not commit to its key, so a malicious sender can make wraps under which the one ciphertext opens to different documents for different recipients. Each recipient's check is only that the sender signed what it received.

### 21.10 Caps, expiry and retention

| Cap | Default | Discovery key | Error |
|---|---|---|---|
| Body ciphertext (largest bucket) | 8388608 bytes; the operator may lower it to a smaller bucket | `mailbox_item_max_bytes` | `413 item_too_large` |
| Recipients per item | 256 | `mailbox_max_recipients` | `400 invalid_request` |
| Expiry after `created_at` | at most 30 days; the client's default is 7 days (D81). The operator may lower it, never raise it; clients always refuse more than 30 days (21.9) | `mailbox_max_expiry_seconds` (2592000) | `400 invalid_request` |
| Stored bytes per sender account (`padded_size` of its items with a pending delivery, each item counted once) | 268435456 (256 MiB) | `mailbox_account_stored_bytes` | `403 quota_exceeded` |
| Pending deliveries per recipient device | 500 | `mailbox_pending_per_device` | `409 mailbox_full` |
| Pending deliveries per (sender account, recipient device) | 50 | none | `409 mailbox_full` |

`mailbox_full` lists the full recipient devices in `device_ids` (21.6). The relay deletes an item at `expires_at`, on withdraw, or when its last delivery is acknowledged, whichever is first. It deletes the deliveries to a device when that device is revoked, and every delivery of an account when it is recovered (5.2); an item whose last delivery goes this way is deleted too. It SHOULD delete items whose sender device is revoked, which recipients would drop anyway. A deleted `item_id` is `not_found` everywhere. Received copies on the recipient stay until the user deletes them, labelled with the expiry (D81). The relay keeps no expired item for a late request.

## 22. Pages (phase 3)

A page is a snapshot of one document version at an unguessable address on a **content host**, a second origin the relay serves (D83). There are two modes:

- **Public page.** The relay stores the HTML and serves it inside a fixed publisher frame. The relay can read it, which lets the operator take abuse down. The app MUST get the user's explicit confirmation that the relay operator can read the page before it publishes one.
- **Private link.** The app encrypts the HTML with a random key that appears only in the link's `#` fragment. The relay stores ciphertext and serves a fixed reader page that decrypts it in the browser. The protection holds only while the relay serves an honest reader page (17.2).

Publishing needs an account and a device key. Nothing is followed automatically: a new version reaches a page only when its owner republishes it (D80). The app's commands are local-only (D79). The `pages` flag is **off by default**: a relay reports it `true` only when the operator switches it on and configures a valid content host (22.2).

### 22.1 Page id and URLs

`page_id` is **16 random bytes** from the publishing client's CSPRNG, carried as base64url without padding (22 characters). It is not a UUID. It is a capability: whoever has a public page's URL can read the page. Clients and the relay treat page ids, page URLs and link fragments as secrets: never in logs, events, errors, PRs, screenshots or test output (D83). The relay never logs a page operation's body or a page id, and the content host logs requests without their path.

| Mode | URL |
|---|---|
| Public page | `<content_origin>/p/<page_id>` |
| Private link | `<content_origin>/l/<page_id>#v=1&k=<key>` |

The private-link fragment has exactly two fields: `v`, the link version (`1`), and `k`, the 32-byte AES key as base64url (43 characters). The fragment after `#` is split on `&` into `name=value` pairs; their order does not matter. It is malformed, and the reader refuses it without fetching anything, when a pair has no `=`, a name appears twice, a name other than `v` and `k` appears, `v` is not exactly `1`, or `k` is missing or fails the strict base64url decode of 2.1 (padding, characters outside the alphabet, non-canonical trailing bits, or a decoded length other than 32). A missing `v` is malformed too. Names and values are compared as they appear, with no percent-decoding. The browser reader and the app apply exactly these rules. The fragment never reaches the relay over HTTP.

### 22.2 The content host

- **Origin.** The operator sets `CONTENT_HOST`. Discovery then carries `"pages": {"content_origin": "https://pages.example.net"}` next to `features` (3.1), canonical as in 2.4 and at most 255 bytes, like `relay_origin` (2.2). The relay refuses to turn `pages` on when the content host is the relay's own host, and logs a warning when the two share a registrable domain. Operators SHOULD use a separate registrable domain (like `githubusercontent.com`). An IPv4 address is accepted only as a dotted quad, and the two hosts are compared in canonical form: `127.1`, `2130706433`, `0x7f000001` and `0177.0.0.1` all name `127.0.0.1`, so the relay refuses a content host whose last label is all digits or hexadecimal in any form but a dotted quad, and compares the dotted quad of any numeric relay host. IPv6 literals are refused. A client treats `pages` as off when `content_origin` is missing, is longer than 255 bytes, has the relay's host, or is not `https` (a plain `http` origin is allowed only on localhost for development, as in 2.4).
- **No state.** The content host has no session and no API. It never sends `Set-Cookie` and ignores `Cookie`. It serves only the paths below, and only for requests whose `Host` is the content origin's host (any port); anything else is `404` with `Content-Security-Policy: default-src 'none'`. Only `/robots.txt` is served for any `Host`. The relay origin serves none of these paths: `GET <relay_origin>/p/<page_id>` is `404`.
- **Headers on every response:** `X-Robots-Tag: noindex, nofollow, noarchive`, `Referrer-Policy: no-referrer`, `X-Content-Type-Options: nosniff`, `Cache-Control: private, no-store` (so unpublish and takedown take effect at once), `Cross-Origin-Resource-Policy: same-origin`, the `Permissions-Policy` of the document sandbox (`camera=(), microphone=(), geolocation=(), usb=(), payment=(), clipboard-read=()`), and `Strict-Transport-Security: max-age=31536000` over `https`. `GET /robots.txt` returns `User-agent: *` and `Disallow: /`.

| Path | Serves |
|---|---|
| `GET /p/<page_id>` | Publisher frame of a public page (22.3) |
| `GET /p/<page_id>/doc` | The public page's HTML (22.3) |
| `GET /l/<page_id>` | Reader page of a private link, the same bytes for every link (22.4) |
| `GET /l/<page_id>/blob` | The private link's ciphertext (22.4), `Content-Type: application/octet-stream` |
| `GET /l/<page_id>/frame` | The sandbox shell the reader renders into (22.4) |
| `GET`, `POST /p/<page_id>/report` and `/l/<page_id>/report` | Report form and submission (22.6) |
| `GET /_/reader.js`, `GET /_/page.css` | Static assets of the frame and reader pages |
| `GET /robots.txt` | As above |

For an unknown, expired or unpublished page every page path is `404`, identical in each case, so ids cannot be probed. A taken-down page is `410` (22.6). A relay with `pages` off binds no content port, so nothing answers on the content host. Only while a content host is running with `pages` off does every content-host path except `/robots.txt` answer `404 feature_disabled` (as a plain page). `/api/v1/pages` on the relay origin answers `404 feature_disabled` whenever `pages` is off (3.2). Stored pages are not served until it is on again.

**The document policy.** Wherever a page's HTML runs (`/p/<page_id>/doc` and `/l/<page_id>/frame`), the response carries the document sandbox's header policy (D5, `src/documents/csp.rs` `header_policy`) built from the relay's `PAGES_CDN_HOSTS` (default: the app's default allowlist) with `frame-ancestors <content_origin>`, and so ending in `sandbox allow-scripts allow-popups`. The `sandbox` directive gives the document an opaque origin even when the URL is opened directly. The app also inserts the meta policy (D10, `with_meta_csp`) with the publisher's own allowlist before uploading, so a page runs under the intersection of the two.

### 22.3 Public pages

`GET /p/<page_id>` returns a relay-built HTML page with the policy `default-src 'none'; style-src 'self'; img-src 'self'; frame-src 'self'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'`. It has a fixed bar the page cannot cover or script, then the document:

- The bar names the publisher: the account's `display_name`, labelled as self-chosen and unverified (5.1), and the account fingerprint (4.3) of the publishing account's root. It says the page was published through this relay and that the relay did not check it, gives the expiry date, and links to **Report** (`/p/<page_id>/report`).
- The document is `<iframe sandbox="allow-scripts allow-popups" referrerpolicy="no-referrer" src="/p/<page_id>/doc">`.

`GET /p/<page_id>/doc` returns the stored HTML byte for byte, `Content-Type: text/html; charset=utf-8`, with the document policy (22.2). The relay never rewrites it. A request whose `Sec-Fetch-Dest` header is present and is not `iframe` (the URL opened directly) gets `303` to `/p/<page_id>`, so a browser always shows the publisher bar. A client that sends no `Sec-Fetch-Dest` gets the HTML without the bar; it still runs under the `sandbox` directive.

### 22.4 Private links

**Blob.**

```
link_blob = version      u8          1
          || nonce       bytes[12]   random, fresh for every seal
          || ciphertext  bytes[n + 16]
ciphertext = AES-256-GCM-Seal(key = link_key, nonce = nonce,
                              aad = link_aad, plaintext = html)

link_aad  = prefix("page-link")   bytes[29]
          || version              u8          1, the blob's first byte
          || page_id              bytes[16]
```

`link_key` is 32 bytes from a CSPRNG, made for one page. `html` is the document exactly as the app exports it (D10: a byte order mark, the meta policy, then the stored HTML), `n` bytes of UTF-8. The tag is 16 bytes. The AAD (46 bytes) binds the blob to its format version and its page; it holds no origin because the reader page cannot learn the relay origin, and the key is already unique to the page. It holds no revision either, so the relay can serve an older blob of the same link (17.2). A blob is at most `page_max_bytes`.

**Reader page.** `GET /l/<page_id>` returns a static page with the policy `default-src 'none'; script-src 'self'; style-src 'self'; connect-src 'self'; frame-src 'self'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'`. Its only script, `/_/reader.js`:

1. Parses the fragment (22.1). If it is malformed, it says the link is incomplete and fetches nothing.
2. Fetches `/l/<page_id>/blob` (same origin, `credentials: "omit"`, `referrerPolicy: "no-referrer"`). A `404` or `410` is shown as such.
3. Checks the version byte, then decrypts with WebCrypto `AES-GCM` (`iv` = nonce, `additionalData` = the AAD, `tagLength` 128). A failure says the link is damaged or changed and renders nothing.
4. Decodes the plaintext with `TextDecoder("utf-8", {fatal: true})`, which fails on invalid bytes and drops the leading byte order mark.
5. Creates `<iframe sandbox="allow-scripts allow-popups" referrerpolicy="no-referrer" src="/l/<page_id>/frame">` and, once it has loaded, posts it exactly one message `{"type": "claudette-page", "html": "<the plaintext>"}` with target origin `"*"` (a sandboxed frame's origin is opaque).

The reader never writes the key into a URL, storage, a cookie or a message, and sends nothing to any host but its own. It shows the same Report link as a public page.

**Sandbox shell.** `GET /l/<page_id>/frame` returns a fixed page under the document policy (22.2). Its inline script accepts the first message whose `source` is `window.parent` and whose `type` is `claudette-page`, ignores every other message, then replaces itself with the HTML (`document.open()`, `document.write(html)`, `document.close()`). The document then runs under the shell's header policy and its own meta policy. A frame with an opaque origin cannot read the reader page's fragment.

### 22.5 Publish, republish and unpublish

Every change to a page is signed by a device of the publishing account:

```
page_op = prefix("page-op")     bytes[27]
        || op                   u8         1 = publish, 2 = republish, 3 = unpublish
        || relay_origin         str16
        || page_id              bytes[16]
        || mode                 u8         1 = public page, 2 = private link
        || account_id           uuid
        || device_id            bytes[32]
        || issued_at            ts_ms
        || revision             u32        1 on publish; the new revision on republish; the current one on unpublish
        || expires_at           ts_ms      0 on unpublish
        || content_size         u32        length of the content; 0 on unpublish
        || content_hash         bytes[32]  SHA-256 of the content; 32 zero bytes on unpublish
signature = Ed25519-Sign(device_secret, page_op)
```

`page_op` is 151 bytes plus the origin's length (176 with the example origin). The **content** is the HTML (UTF-8) for a public page and `link_blob` for a private link. All three operations use one endpoint on the relay origin, with a device-bound token, and a binary body (content type `application/vnd.claudette.page-op`):

```
page_upload = op_len       u32
            || page_op     bytes[op_len]
            || signature   bytes[64]
            || content     bytes[content_size]

POST /api/v1/pages
Authorization: Bearer cra_...
→ 200 {"url": "https://pages.example.net/l/RERERERERERERERERERERA", "revision": 1, "expires_at": 1765905100000}
→ 200 {}                                         (unpublish)
→ 400 invalid_request | clock_skew
→ 401 token_invalid | token_expired | token_revoked
→ 403 signature_invalid | device_revoked | pre_enrolment_only
→ 404 not_found | feature_disabled
→ 409 revision_conflict | too_many_pages
→ 410 page_taken_down
→ 413 page_too_large
→ 429 rate_limited
```

`url` never includes a fragment; the app appends `#v=1&k=...` itself for a private link and shows the link once. The page id travels only inside the signed body, never in an API path, so it stays out of relay access logs. Both `/api/v1/pages` routes check, in this order (D88): the feature flag, so with `pages` off the answer is `404 feature_disabled` whatever the `Accept` header or token; then the token, which must be device-bound (a pre-enrolment token is `403 pre_enrolment_only`) and whose device must be active (`401 token_revoked`, 5.1). For a post, the relay then checks, in this order: the body length (at most `page_max_bytes` + 65536, else `413 page_too_large`); the framing and `page_op` parse exactly; `relay_origin` is its own; `account_id` and `device_id` are the token's (else `invalid_request`), and the device is still active (else `device_revoked`: it was revoked after the token check); `issued_at` within ±120 s of the time the request's headers arrived; then by `op`:

- **Publish (1):** the `page_id` is not stored, including unpublished and taken-down ids until their last signed `expires_at` (`invalid_request`), except that a retry of the identical publish (the same `page_op` bytes) of a page still live returns the same `200` and changes nothing (the answer to that publish: revision 1 and its `expires_at`, which are stale if the page was republished since); `revision` is 1; `expires_at` is after `issued_at` and at most `page_max_expiry_seconds` after it; `content_size` is 1 to `page_max_bytes` and equals the content's length, and its SHA-256 equals `content_hash`; a public page is valid UTF-8, and a private link's first byte is 1 and its length at least 29; the account is under `account_live_pages` and `account_page_bytes` (`too_many_pages`). Taken-down pages count toward `account_live_pages` until their last signed `expires_at`, with zero bytes, so a takedown does not free a slot.
- **Republish (2):** the page exists, belongs to `account_id` and has the same `mode` (else `not_found`); it is not taken down (`410 page_taken_down`); `revision` is exactly the stored revision + 1 (`409 revision_conflict`); the expiry and content rules of publish. The new content replaces the old atomically, and the URL does not change. A private link must be resealed under the **same** `link_key` with a fresh nonce, or links already handed out stop working. The app never stores the key (D83, D85), so it republishes a private link in place only when the person pastes the old link back; otherwise republishing makes a new link, which the app offers to show alongside unpublishing the old one.
- **Unpublish (3):** the page exists, belongs to `account_id` and has the same `mode` (else `not_found`), and `revision` equals the stored revision (`409 revision_conflict`); `expires_at`, `content_size` and `content_hash` are zero. The relay deletes the content at once. The content host then answers `404`. Unpublishing a taken-down page answers `200 {}` and changes nothing: it stays `taken_down`, keeps answering `410`, is listed, and counts toward `account_live_pages` until its last signed `expires_at`.

The signature is checked last, under `device_id` (2.3). Any active device of the account may republish or unpublish a page another of its devices published. `issued_at`, the exact revision and the single-use page id make a captured operation useless later.

**Listing** the account's pages:

```
GET /api/v1/pages
→ 200 {"pages": [{"page_id": "RERERERERERERERERERERA", "mode": "private_link", "revision": 1,
                  "expires_at": 1765905100000, "state": "live", "device_id": "A6EH..."}]}
```

It lists every unexpired page of the account that is not unpublished, live or taken down. Both count toward `account_live_pages`, so the list has at most that many entries. `state` is `live` or `taken_down`; `mode` is `public` or `private_link`; `device_id` is the device that last published or republished it.

### 22.6 Expiry, reports and takedown

**Expiry.** Every page expires at its last signed `expires_at`: at most 30 days after the operation that set it; the app's default is 7 days. The relay deletes the content then, and every path of the page is `404`. **Retention:** content is deleted at unpublish, takedown or expiry; the page row (id, account, mode, revision, state, last signed `expires_at`, report counts) and its stored reports are kept until that `expires_at`, so the id is never reused while a link to it may still circulate and a taken-down page keeps answering `410`; then the row and its reports are deleted.

**Reports.** The Report link opens `GET <content_origin>/<p|l>/<page_id>/report`, a form under the frame page's policy. It submits:

```
POST <content_origin>/<p|l>/<page_id>/report
Content-Type: application/x-www-form-urlencoded
reason=phishing&details=...
→ 200 (a page that thanks the reporter)
→ 400 (the form again: a `reason` outside the list, `details` over 2000 bytes or not UTF-8, or another content type)
→ 403 (a submission from another origin, below)
→ 429 (a page that says to try later)
```

A submission must come from the content host's own form: when the request carries `Sec-Fetch-Site` it must be `same-origin`; otherwise an `Origin` header, when present, must equal the content origin. Anything else is `403` and is not counted. A request with neither header (not a browser) is accepted, under the rate limit.

`reason` is one of `spam`, `phishing`, `malware`, `illegal`, `abuse` and `other`; `details` is 0 to 2000 bytes of UTF-8. No sign-in, cookie or token is needed or used. For every page the relay always keeps a total and a count per `reason`, however many reports arrive. It stores the full report (page id, reason, details, time) for the first 50 reports of a page and for the newest 50, replacing older ones among the newest; when reports were dropped between the two sets it marks the page `reports_capped`, which the operator's report listing shows. The reporter gets the same answer either way. Nothing about the reporter is stored beyond the rate-limit counter. A report about a private link never carries the key: the form neither reads nor sends the fragment, so the operator can act on the page id but cannot read the page.

**Takedown.** The operator takes a page down by id, with a release command (`bin/...` `eval`) or a mix task; there is no admin surface yet (D83). The relay deletes the content and keeps the page row in state `taken_down` until its last signed `expires_at`. Every path of the page, the report form included, then answers `410` with a fixed page saying the relay operator removed it, and nothing of the publisher's content. Republishing it is `410 page_taken_down`; `GET /api/v1/pages` shows `taken_down`.

### 22.7 Limits

| Cap | Default | Discovery key | Error |
|---|---|---|---|
| Content per page (HTML, or link blob) | 8388608 bytes | `page_max_bytes` | `413 page_too_large` |
| Expiry after the publishing operation | at most 30 days (2592000 s); the app's default is 7 days. The operator may lower it, never raise it | `page_max_expiry_seconds` | `400 invalid_request` |
| Live pages per account | 100 | `account_live_pages` | `409 too_many_pages` |
| Stored page bytes per account | 268435456 (256 MiB) | `account_page_bytes` | `409 too_many_pages` |
