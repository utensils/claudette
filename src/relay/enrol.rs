//! Enrolment (`relay/PROTOCOL.md` §6.4, §6.5): building signed log
//! entries and enrolment requests, checking an incoming request on the
//! approving device, and authenticating the account on the new device.
//!
//! The fingerprint comparisons are mandatory and cannot be skipped: an
//! approval needs a [`UserConfirmed`] token, and a new device pins its
//! account only after a QR-carried approver check or the user's
//! confirmation of the account fingerprint.

use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::api::{WireDevice, WireEnrolRequest};
use super::device_log::{
    DeviceKind, DeviceRecord, LogEntry, LogState, RecordBody, RevokeReason, TrustError,
    VerifiedLog, WireEntry, decode_wire,
};
use super::encoding::{RelayOrigin, b64, b64_decode, b64_decode_fixed, parse_uuid};
use super::error::RelayError;
use super::layouts::{EnrolRequest, verify_device_signature};
use crate::device_identity::{DeviceIdentity, fingerprint, verify_binding};

/// Normalise an invite or enrolment code as typed: drop hyphens and
/// whitespace, upper-case, map the Crockford aliases `O` to `0` and
/// `I`/`L` to `1`, and drop `U` (§5.2). The ticket hash is computed over this form, so the new
/// device and the approver agree however the user typed it.
pub fn normalise_code(code: &str) -> String {
    code.chars()
        .filter(|c| *c != '-' && !c.is_whitespace() && !c.eq_ignore_ascii_case(&'u'))
        .map(|c| match c.to_ascii_uppercase() {
            'O' => '0',
            'I' | 'L' => '1',
            other => other,
        })
        .collect()
}

/// `ticket_hash` for a typed code (§6.4).
pub fn code_ticket_hash(code: &str) -> [u8; 32] {
    Sha256::digest(normalise_code(code).as_bytes()).into()
}

/// `ticket_hash` for a QR secret (§6.4).
pub fn secret_ticket_hash(secret: &[u8; 32]) -> [u8; 32] {
    Sha256::digest(secret).into()
}

/// The parsed fragment of an enrolment QR URL
/// (`https://<relay>/enrol#v=1&s=<secret>&d=<device_id>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EnrolQr {
    pub origin: RelayOrigin,
    pub secret: [u8; 32],
    /// The approving device, read from its screen: the new device checks
    /// that this device signed its add record.
    pub approver: [u8; 32],
}

impl EnrolQr {
    pub fn parse(url: &str) -> Result<Self, RelayError> {
        let parsed = url::Url::parse(url)
            .map_err(|_| RelayError::Protocol("not an enrolment link".into()))?;
        if parsed.path() != "/enrol" {
            return Err(RelayError::Protocol("not an enrolment link".into()));
        }
        let origin = RelayOrigin::parse(&parsed.origin().ascii_serialization())?;
        let fragment = parsed
            .fragment()
            .ok_or_else(|| RelayError::Protocol("enrolment link has no fragment".into()))?;
        let (mut v, mut s, mut d) = (None, None, None);
        for (k, val) in url::form_urlencoded::parse(fragment.as_bytes()) {
            match k.as_ref() {
                "v" => v = Some(val.into_owned()),
                "s" => s = Some(val.into_owned()),
                "d" => d = Some(val.into_owned()),
                _ => {}
            }
        }
        if v.as_deref() != Some("1") {
            return Err(RelayError::Protocol(
                "unsupported enrolment link version".into(),
            ));
        }
        let secret = b64_decode_fixed("s", &s.unwrap_or_default())?;
        let approver = b64_decode_fixed("d", &d.unwrap_or_default())?;
        Ok(Self {
            origin,
            secret,
            approver,
        })
    }
}

/// The self-signed root add record for an empty log (§6.4).
pub fn root_entry(
    identity: &DeviceIdentity,
    account_id: Uuid,
    kind: DeviceKind,
    name: &str,
    created_at: u64,
) -> Result<LogEntry, RelayError> {
    let me = identity.public_identity();
    let rec = DeviceRecord {
        account_id,
        seq: 0,
        prev_hash: [0; 32],
        created_at,
        signer: me.ed25519_public,
        subject: me.ed25519_public,
        body: RecordBody::Add {
            x25519_pub: me.x25519_public,
            binding_sig: me.binding_signature,
            kind,
            name: name.to_string(),
        },
    };
    let entry = rec.sign(identity);
    // Self-check: never send an entry our own verifier would refuse.
    LogState::empty(account_id).apply(&entry)?;
    Ok(entry)
}

/// The next entry of `state`, signed by `signer`, checked against `state`
/// before it is returned.
fn next_entry(
    signer: &DeviceIdentity,
    state: &LogState,
    subject: [u8; 32],
    body: RecordBody,
    created_at: u64,
) -> Result<LogEntry, RelayError> {
    let (seq, prev_hash) = match state.head() {
        Some((head_seq, head_hash)) => (head_seq + 1, head_hash),
        None => return Err(RelayError::Protocol("log has no root".into())),
    };
    let rec = DeviceRecord {
        account_id: state.account_id(),
        seq,
        prev_hash,
        created_at,
        signer: signer.public_identity().ed25519_public,
        subject,
        body,
    };
    let entry = rec.sign(signer);
    state.clone().apply(&entry)?;
    Ok(entry)
}

/// A revoke record for `subject` (§6.5).
pub fn revoke_entry(
    signer: &DeviceIdentity,
    state: &LogState,
    subject: [u8; 32],
    reason: RevokeReason,
    created_at: u64,
) -> Result<LogEntry, RelayError> {
    next_entry(
        signer,
        state,
        subject,
        RecordBody::Revoke { reason },
        created_at,
    )
}

/// How the new device names what it enrols into.
#[derive(Debug, Clone)]
pub enum EnrolTarget {
    /// A ticket code, typed.
    Code(String),
    /// A QR secret.
    Secret([u8; 32]),
    /// Sign-in enrolment into this account (§6.4, OIDC).
    Account(Uuid),
}

/// The new device's signed enrolment request (§6.4).
pub fn build_enrol_request(
    identity: &DeviceIdentity,
    origin: &RelayOrigin,
    target: &EnrolTarget,
    kind: DeviceKind,
    name: &str,
    issued_at: u64,
) -> Result<WireEnrolRequest, RelayError> {
    if name.is_empty() || name.len() > 64 {
        return Err(RelayError::Protocol(
            "device name must be 1 to 64 bytes".into(),
        ));
    }
    let me = identity.public_identity();
    let (account_id, ticket_hash) = match target {
        EnrolTarget::Code(c) => (Uuid::nil(), code_ticket_hash(c)),
        EnrolTarget::Secret(s) => (Uuid::nil(), secret_ticket_hash(s)),
        EnrolTarget::Account(a) => (*a, [0; 32]),
    };
    let req = EnrolRequest {
        relay_origin: origin.as_str().to_string(),
        issued_at,
        account_id,
        ticket_hash,
        device_id: me.ed25519_public,
        x25519_pub: me.x25519_public,
    };
    let bytes = req.to_bytes();
    let signature = identity.sign(&bytes);
    Ok(WireEnrolRequest {
        device: WireDevice {
            device_id: me.device_id(),
            x25519_pub: b64(&me.x25519_public),
            binding_sig: b64(&me.binding_signature),
            device_kind: kind,
            name: name.to_string(),
        },
        request: b64(&bytes),
        signature: b64(&signature),
    })
}

/// A request pushed to the approving device (`enrol_request`, §6.4).
#[derive(Debug, Clone, serde::Deserialize)]
pub struct EnrolRequestPush {
    pub enrolment_id: String,
    pub via: String,
    #[serde(default)]
    pub ticket_id: Option<String>,
    pub device: WireDevice,
    pub request: String,
    pub signature: String,
    #[serde(default)]
    pub expires_in: u64,
}

/// What the approving device knows about a ticket it created: the code and
/// secret the relay gave it (normalised code; raw secret bytes).
#[derive(Debug, Clone)]
pub struct IssuedTicket {
    pub ticket_id: Uuid,
    pub code: String,
    pub secret: [u8; 32],
}

/// An incoming enrolment request that passed every check the approving
/// device can make on its own. Approving needs the user's fingerprint
/// comparison: see [`PendingEnrolment::approve`].
#[derive(Debug, Clone, serde::Serialize)]
pub struct PendingEnrolment {
    #[serde(serialize_with = "super::encoding::serialize_uuid")]
    pub enrolment_id: Uuid,
    #[serde(serialize_with = "super::encoding::serialize_b64")]
    pub device_id: [u8; 32],
    #[serde(skip)]
    pub x25519_pub: [u8; 32],
    #[serde(skip)]
    pub binding_sig: [u8; 64],
    pub kind: DeviceKind,
    pub name: String,
    /// The new device's fingerprint, for the user to compare with the one
    /// the new device shows.
    pub device_fingerprint: String,
    /// This account's fingerprint, shown beside it so the new device's
    /// user can compare it too (code and sign-in flows).
    pub account_fingerprint: String,
}

/// Proof that the user compared fingerprints on the approving device and
/// said they match. Only the UI should construct it, on the user's click.
#[derive(Debug, Clone, Copy)]
pub struct UserConfirmed(());

impl UserConfirmed {
    /// The user confirmed that the fingerprints match.
    pub fn fingerprints_match() -> Self {
        Self(())
    }
}

/// Check a pushed `enrol_request` on the approving device (§6.4): binding
/// signature, request signature, request fields equal to `device`, origin,
/// and the ticket hash (ticket flow) or own account (sign-in flow).
///
/// `ticket` is the ticket this device issued under `push.ticket_id`; it
/// must be supplied for `via: "ticket"`.
pub fn verify_enrol_request(
    push: &EnrolRequestPush,
    origin: &RelayOrigin,
    own_log: &VerifiedLog,
    ticket: Option<&IssuedTicket>,
) -> Result<PendingEnrolment, RelayError> {
    let device_id = b64_decode_fixed::<32>("device_id", &push.device.device_id)?;
    let x25519_pub = b64_decode_fixed::<32>("x25519_pub", &push.device.x25519_pub)?;
    let binding_sig = b64_decode_fixed::<64>("binding_sig", &push.device.binding_sig)?;
    verify_binding(&device_id, &x25519_pub, &binding_sig)
        .map_err(|_| RelayError::Mismatch("enrolment binding signature"))?;
    let request_bytes = b64_decode("request", &push.request)?;
    let signature = b64_decode_fixed::<64>("signature", &push.signature)?;
    verify_device_signature(&device_id, &request_bytes, &signature)?;
    let req = EnrolRequest::parse(&request_bytes)?;
    if req.device_id != device_id || req.x25519_pub != x25519_pub {
        return Err(RelayError::Mismatch("enrolment request keys"));
    }
    if req.relay_origin != origin.as_str() {
        return Err(RelayError::Mismatch("enrolment request relay origin"));
    }
    if push.device.name.is_empty() || push.device.name.len() > 64 {
        return Err(RelayError::Mismatch("enrolment device name"));
    }
    match push.via.as_str() {
        "ticket" => {
            let ticket = ticket.ok_or(RelayError::Mismatch("enrolment ticket unknown"))?;
            let pushed_id = push
                .ticket_id
                .as_deref()
                .map(|t| parse_uuid("ticket_id", t))
                .transpose()?;
            if pushed_id != Some(ticket.ticket_id) {
                return Err(RelayError::Mismatch("enrolment ticket id"));
            }
            if !req.account_id.is_nil()
                || (req.ticket_hash != code_ticket_hash(&ticket.code)
                    && req.ticket_hash != secret_ticket_hash(&ticket.secret))
            {
                return Err(RelayError::Mismatch("enrolment ticket hash"));
            }
        }
        "sign_in" => {
            if req.account_id != own_log.account_id() || req.ticket_hash != [0; 32] {
                return Err(RelayError::Mismatch("sign-in enrolment account"));
            }
        }
        _ => return Err(RelayError::Protocol("unknown enrolment kind".into())),
    }
    if own_log.state().active_device(&device_id).is_some()
        || own_log
            .entries()
            .iter()
            .any(|e| DeviceRecord::parse(&e.record).is_ok_and(|r| r.subject == device_id))
    {
        return Err(RelayError::Mismatch(
            "device is already known to this account",
        ));
    }
    Ok(PendingEnrolment {
        enrolment_id: parse_uuid("enrolment_id", &push.enrolment_id)?,
        device_id,
        x25519_pub,
        binding_sig,
        kind: push.device.device_kind,
        name: push.device.name.clone(),
        device_fingerprint: fingerprint(&device_id),
        account_fingerprint: own_log.account_fingerprint(),
    })
}

impl PendingEnrolment {
    /// The add record approving this device, signed by `approver`. Needs
    /// the user's fingerprint confirmation.
    pub fn approve(
        &self,
        _confirmed: UserConfirmed,
        approver: &DeviceIdentity,
        own_log: &VerifiedLog,
        created_at: u64,
    ) -> Result<LogEntry, RelayError> {
        next_entry(
            approver,
            own_log.state(),
            self.device_id,
            RecordBody::Add {
                x25519_pub: self.x25519_pub,
                binding_sig: self.binding_sig,
                kind: self.kind,
                name: self.name.clone(),
            },
            created_at,
        )
    }
}

/// How the new device authenticates the account it was enrolled into.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountCheck {
    /// QR flow: the approver id from the QR fragment.
    QrApprover([u8; 32]),
    /// Code, sign-in and headless flows: the user must confirm the account
    /// fingerprint ([`ApprovedLog::account_fingerprint`]).
    UserConfirmsFingerprint,
}

/// The log an approved enrolment returned, verified and checked to end
/// with this device's add record. Not yet trusted: see
/// [`ApprovedLog::authenticate`].
#[derive(Debug, Clone)]
pub struct ApprovedLog {
    log: VerifiedLog,
    check: AccountCheck,
}

impl ApprovedLog {
    /// Verify the whole log (§6.3) and that its last entry adds this
    /// device's own keys.
    pub fn verify(
        identity: &DeviceIdentity,
        account_id: Uuid,
        wire: &[WireEntry],
        check: AccountCheck,
    ) -> Result<Self, RelayError> {
        let entries = decode_wire(wire)?;
        let log = VerifiedLog::verify(account_id, &entries)?;
        let me = identity.public_identity();
        match log.last_record() {
            DeviceRecord {
                subject,
                body: RecordBody::Add { x25519_pub, .. },
                ..
            } if subject == me.ed25519_public && x25519_pub == me.x25519_public => {}
            _ => return Err(RelayError::Mismatch("log does not end with this device")),
        }
        Ok(Self { log, check })
    }

    /// The account fingerprint to show (and, without a QR, to have the
    /// user compare with the approving device).
    pub fn account_fingerprint(&self) -> String {
        self.log.account_fingerprint()
    }

    pub fn log(&self) -> &VerifiedLog {
        &self.log
    }

    /// Authenticate the account: with a QR, the approver must have signed
    /// this device's add record; otherwise the user must have confirmed
    /// the account fingerprint (`user_confirmed` is `Some`).
    /// Returns the log to pin as own.
    pub fn authenticate(
        self,
        user_confirmed: Option<UserConfirmed>,
    ) -> Result<VerifiedLog, RelayError> {
        match self.check {
            AccountCheck::QrApprover(approver) => {
                if self.log.last_record().signer != approver {
                    return Err(TrustError::FingerprintMismatch {
                        expected: fingerprint(&approver),
                        actual: fingerprint(&self.log.last_record().signer),
                    }
                    .into());
                }
            }
            AccountCheck::UserConfirmsFingerprint => {
                if user_confirmed.is_none() {
                    return Err(RelayError::NotConfirmed);
                }
            }
        }
        Ok(self.log)
    }
}
