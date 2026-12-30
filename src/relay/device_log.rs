//! The account device log (`relay/PROTOCOL.md` §6): record layout,
//! validation rules (§6.3), pinning and rollback/fork/identity-change
//! detection (§6.6), and trust decisions (§6.7).
//!
//! Nothing in here trusts the relay. A log is accepted only if every
//! entry passes [`LogState::apply`]; a log for a pinned account must also
//! extend the pin ([`Pin::advance`]).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::encoding::{
    EncodingError, LayoutReader, LayoutWriter, b64, b64_decode, b64_decode_fixed,
};
use super::layouts::{SignatureError, verify_device_signature};
use crate::device_identity::{BindingError, DeviceIdentity, fingerprint, verify_binding};

pub const DEVICE_RECORD_LABEL: &str = "device-record";

const MAX_NAME_LEN: usize = 64;

/// What kind of device an add record enrols (§6.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeviceKind {
    Desktop,
    Mobile,
    Server,
}

impl DeviceKind {
    pub fn to_u8(self) -> u8 {
        match self {
            Self::Desktop => 1,
            Self::Mobile => 2,
            Self::Server => 3,
        }
    }

    pub fn from_u8(n: u8) -> Option<Self> {
        match n {
            1 => Some(Self::Desktop),
            2 => Some(Self::Mobile),
            3 => Some(Self::Server),
            _ => None,
        }
    }
}

/// Why a device was revoked (§6.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RevokeReason {
    Retired,
    Lost,
    Compromised,
}

impl RevokeReason {
    pub fn to_u8(self) -> u8 {
        match self {
            Self::Retired => 1,
            Self::Lost => 2,
            Self::Compromised => 3,
        }
    }

    pub fn from_u8(n: u8) -> Option<Self> {
        match n {
            1 => Some(Self::Retired),
            2 => Some(Self::Lost),
            3 => Some(Self::Compromised),
            _ => None,
        }
    }
}

/// The type-specific part of a record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordBody {
    Add {
        x25519_pub: [u8; 32],
        binding_sig: [u8; 64],
        kind: DeviceKind,
        name: String,
    },
    Revoke {
        reason: RevokeReason,
    },
}

/// One parsed device-log record (§6.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceRecord {
    pub account_id: Uuid,
    pub seq: u64,
    pub prev_hash: [u8; 32],
    pub created_at: u64,
    pub signer: [u8; 32],
    pub subject: [u8; 32],
    pub body: RecordBody,
}

impl DeviceRecord {
    pub fn to_bytes(&self) -> Vec<u8> {
        let record_type = match &self.body {
            RecordBody::Add { .. } => 1u8,
            RecordBody::Revoke { .. } => 2u8,
        };
        let w = LayoutWriter::new(DEVICE_RECORD_LABEL)
            .u8(record_type)
            .uuid(&self.account_id)
            .u64(self.seq)
            .bytes(&self.prev_hash)
            .u64(self.created_at)
            .bytes(&self.signer)
            .bytes(&self.subject);
        match &self.body {
            RecordBody::Add {
                x25519_pub,
                binding_sig,
                kind,
                name,
            } => w
                .bytes(x25519_pub)
                .bytes(binding_sig)
                .u8(kind.to_u8())
                .str16(name)
                .finish(),
            RecordBody::Revoke { reason } => w.u8(reason.to_u8()).finish(),
        }
    }

    /// Rule 1 of §6.3: the record parses exactly.
    pub fn parse(bytes: &[u8]) -> Result<Self, EncodingError> {
        let mut r = LayoutReader::new(bytes, DEVICE_RECORD_LABEL)?;
        let record_type = r.u8("record_type")?;
        if !matches!(record_type, 1 | 2) {
            return Err(EncodingError::UnknownValue {
                field: "record_type",
                value: u64::from(record_type),
            });
        }
        let account_id = r.uuid("account_id")?;
        let seq = r.u64("seq")?;
        let prev_hash = r.array("prev_hash")?;
        let created_at = r.u64("created_at")?;
        let signer = r.array("signer_device_id")?;
        let subject = r.array("subject_device_id")?;
        let body = if record_type == 1 {
            let x25519_pub = r.array("x25519_pub")?;
            let binding_sig = r.array("binding_sig")?;
            let kind_byte = r.u8("device_kind")?;
            let kind = DeviceKind::from_u8(kind_byte).ok_or(EncodingError::UnknownValue {
                field: "device_kind",
                value: u64::from(kind_byte),
            })?;
            let name = r.str16("name", 1, MAX_NAME_LEN)?;
            RecordBody::Add {
                x25519_pub,
                binding_sig,
                kind,
                name,
            }
        } else {
            let reason_byte = r.u8("reason")?;
            let reason = RevokeReason::from_u8(reason_byte).ok_or(EncodingError::UnknownValue {
                field: "reason",
                value: u64::from(reason_byte),
            })?;
            RecordBody::Revoke { reason }
        };
        r.finish()?;
        Ok(Self {
            account_id,
            seq,
            prev_hash,
            created_at,
            signer,
            subject,
            body,
        })
    }

    /// Sign this record with `signer`, giving a log entry. The caller is
    /// responsible for `signer` matching [`DeviceRecord::signer`].
    pub fn sign(&self, signer: &DeviceIdentity) -> LogEntry {
        let record = self.to_bytes();
        let signature = signer.sign(&record);
        LogEntry {
            seq: self.seq,
            record,
            signature,
        }
    }
}

/// One log entry: the record bytes and the signer's signature.
#[derive(Clone, PartialEq, Eq)]
pub struct LogEntry {
    /// The `seq` the wire JSON claims. Checked against the record.
    pub seq: u64,
    pub record: Vec<u8>,
    pub signature: [u8; 64],
}

impl fmt::Debug for LogEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LogEntry")
            .field("seq", &self.seq)
            .field("hash", &b64(&self.hash()))
            .finish()
    }
}

impl LogEntry {
    /// `entry_hash = SHA-256(record || signature)` (§6.2).
    pub fn hash(&self) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(&self.record);
        h.update(self.signature);
        h.finalize().into()
    }

    pub fn from_wire(w: &WireEntry) -> Result<Self, EncodingError> {
        Ok(Self {
            seq: w.seq,
            record: b64_decode("record", &w.record)?,
            signature: b64_decode_fixed("signature", &w.signature)?,
        })
    }

    pub fn to_wire(&self) -> WireEntry {
        WireEntry {
            seq: self.seq,
            record: b64(&self.record),
            signature: b64(&self.signature),
        }
    }
}

/// An entry as JSON (§6.2). Convenience fields the relay adds are ignored.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireEntry {
    pub seq: u64,
    pub record: String,
    pub signature: String,
}

/// `{"seq", "hash"}` as the relay reports a log head.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WireHead {
    pub seq: u64,
    pub hash: String,
}

/// Why a device log is invalid (§6.3). One variant per rule, so tests can
/// tell which rule fired. Every variant is reported to the user as
/// `device_log_invalid`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LogError {
    /// Rule 1: the record or its base64 does not parse exactly.
    Malformed { seq: u64, error: EncodingError },
    /// The JSON `seq` differs from the `seq` inside the record.
    SeqFieldMismatch { json: u64, record: u64 },
    /// Rule 2: the record names another account.
    WrongAccount { seq: u64 },
    /// Rule 2: `seq` is not the entry's index.
    WrongSeq { expected: u64, found: u64 },
    /// Rule 3: `prev_hash` does not chain.
    PrevHashMismatch { seq: u64 },
    /// Rule 4: the signature does not verify under `signer_device_id`.
    BadSignature { seq: u64, error: SignatureError },
    /// Rule 5: entry 0 is not an add.
    RootNotAdd,
    /// Rule 5: entry 0 is not self-signed.
    RootNotSelfSigned,
    /// Rule 6: the signer is not active at that point.
    SignerNotActive { seq: u64, signer: [u8; 32] },
    /// Rule 7: the subject appeared before (a revoked key cannot return).
    SubjectReused { seq: u64 },
    /// Rule 7: the binding signature or a key is bad.
    BadBinding { seq: u64, error: BindingError },
    /// Rule 8: the revoked device is not active.
    RevokeSubjectNotActive { seq: u64 },
    /// Rule 8: the revoke would leave no active device.
    RevokeLeavesNoDevice { seq: u64 },
    /// The log has no entries.
    Empty,
}

impl LogError {
    /// The protocol error code (§16).
    pub fn code(&self) -> &'static str {
        "device_log_invalid"
    }
}

impl fmt::Display for LogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "device log is invalid: ")?;
        match self {
            Self::Malformed { seq, error } => write!(f, "entry {seq}: {error}"),
            Self::SeqFieldMismatch { json, record } => {
                write!(f, "entry claims seq {json} but its record says {record}")
            }
            Self::WrongAccount { seq } => write!(f, "entry {seq} names another account"),
            Self::WrongSeq { expected, found } => {
                write!(f, "expected entry {expected}, found {found}")
            }
            Self::PrevHashMismatch { seq } => write!(f, "entry {seq} does not chain"),
            Self::BadSignature { seq, error } => write!(f, "entry {seq}: {error}"),
            Self::RootNotAdd => f.write_str("entry 0 is not an add record"),
            Self::RootNotSelfSigned => f.write_str("entry 0 is not self-signed"),
            Self::SignerNotActive { seq, .. } => {
                write!(f, "entry {seq} is signed by a device that is not active")
            }
            Self::SubjectReused { seq } => write!(f, "entry {seq} re-adds a known key"),
            Self::BadBinding { seq, error } => write!(f, "entry {seq}: {error}"),
            Self::RevokeSubjectNotActive { seq } => {
                write!(f, "entry {seq} revokes a device that is not active")
            }
            Self::RevokeLeavesNoDevice { seq } => {
                write!(f, "entry {seq} would leave no active device")
            }
            Self::Empty => f.write_str("no entries"),
        }
    }
}

impl std::error::Error for LogError {}

/// An active device in a verified log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ActiveDevice {
    #[serde(serialize_with = "super::encoding::serialize_b64")]
    pub device_id: [u8; 32],
    #[serde(serialize_with = "super::encoding::serialize_b64")]
    pub x25519_pub: [u8; 32],
    pub kind: DeviceKind,
    pub name: String,
    pub added_seq: u64,
}

impl ActiveDevice {
    pub fn fingerprint(&self) -> String {
        fingerprint(&self.device_id)
    }

    pub fn device_id_b64(&self) -> String {
        b64(&self.device_id)
    }
}

/// The state derived from a verified prefix of a log: what rules 6 to 8
/// need, plus the head.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogState {
    account_id: Uuid,
    root: Option<[u8; 32]>,
    len: u64,
    head_hash: [u8; 32],
    active: BTreeMap<[u8; 32], ActiveDevice>,
    ever_seen: BTreeSet<[u8; 32]>,
}

impl LogState {
    /// The state before entry 0.
    pub fn empty(account_id: Uuid) -> Self {
        Self {
            account_id,
            root: None,
            len: 0,
            head_hash: [0; 32],
            active: BTreeMap::new(),
            ever_seen: BTreeSet::new(),
        }
    }

    pub fn account_id(&self) -> Uuid {
        self.account_id
    }

    /// The root device (subject of entry 0), once there is one.
    pub fn root(&self) -> Option<[u8; 32]> {
        self.root
    }

    /// Number of entries applied.
    pub fn len(&self) -> u64 {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// `(seq, entry_hash)` of the last entry, if any.
    pub fn head(&self) -> Option<(u64, [u8; 32])> {
        (self.len > 0).then(|| (self.len - 1, self.head_hash))
    }

    pub fn active(&self) -> impl Iterator<Item = &ActiveDevice> {
        self.active.values()
    }

    pub fn active_device(&self, device_id: &[u8; 32]) -> Option<&ActiveDevice> {
        self.active.get(device_id)
    }

    /// The account fingerprint (§4.3): the root device's fingerprint.
    pub fn account_fingerprint(&self) -> Option<String> {
        self.root.as_ref().map(fingerprint)
    }

    /// Validate `entry` as the next entry (rules 1 to 8 of §6.3) and, only
    /// if it passes, apply it. On error the state is unchanged.
    pub fn apply(&mut self, entry: &LogEntry) -> Result<(), LogError> {
        let seq = self.len;
        // Rule 1.
        let rec = DeviceRecord::parse(&entry.record)
            .map_err(|error| LogError::Malformed { seq, error })?;
        if entry.seq != rec.seq {
            return Err(LogError::SeqFieldMismatch {
                json: entry.seq,
                record: rec.seq,
            });
        }
        // Rule 2.
        if rec.account_id != self.account_id {
            return Err(LogError::WrongAccount { seq });
        }
        if rec.seq != seq {
            return Err(LogError::WrongSeq {
                expected: seq,
                found: rec.seq,
            });
        }
        // Rule 3.
        let expected_prev = if seq == 0 { [0u8; 32] } else { self.head_hash };
        if rec.prev_hash != expected_prev {
            return Err(LogError::PrevHashMismatch { seq });
        }
        // Rule 4.
        verify_device_signature(&rec.signer, &entry.record, &entry.signature)
            .map_err(|error| LogError::BadSignature { seq, error })?;
        if seq == 0 {
            // Rule 5.
            if !matches!(rec.body, RecordBody::Add { .. }) {
                return Err(LogError::RootNotAdd);
            }
            if rec.signer != rec.subject {
                return Err(LogError::RootNotSelfSigned);
            }
        } else if !self.active.contains_key(&rec.signer) {
            // Rule 6.
            return Err(LogError::SignerNotActive {
                seq,
                signer: rec.signer,
            });
        }
        match &rec.body {
            RecordBody::Add {
                x25519_pub,
                binding_sig,
                kind,
                name,
            } => {
                // Rule 7.
                if self.ever_seen.contains(&rec.subject) {
                    return Err(LogError::SubjectReused { seq });
                }
                verify_binding(&rec.subject, x25519_pub, binding_sig)
                    .map_err(|error| LogError::BadBinding { seq, error })?;
                self.ever_seen.insert(rec.subject);
                self.active.insert(
                    rec.subject,
                    ActiveDevice {
                        device_id: rec.subject,
                        x25519_pub: *x25519_pub,
                        kind: *kind,
                        name: name.clone(),
                        added_seq: seq,
                    },
                );
                if seq == 0 {
                    self.root = Some(rec.subject);
                }
            }
            RecordBody::Revoke { .. } => {
                // Rule 8.
                if !self.active.contains_key(&rec.subject) {
                    return Err(LogError::RevokeSubjectNotActive { seq });
                }
                if self.active.len() == 1 {
                    return Err(LogError::RevokeLeavesNoDevice { seq });
                }
                self.active.remove(&rec.subject);
            }
        }
        self.len += 1;
        self.head_hash = entry.hash();
        Ok(())
    }
}

/// A log whose every entry passed [`LogState::apply`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedLog {
    state: LogState,
    entries: Vec<LogEntry>,
}

impl VerifiedLog {
    /// Validate a whole log from `seq = 0`.
    pub fn verify(account_id: Uuid, entries: &[LogEntry]) -> Result<Self, LogError> {
        if entries.is_empty() {
            return Err(LogError::Empty);
        }
        let mut state = LogState::empty(account_id);
        for e in entries {
            state.apply(e)?;
        }
        Ok(Self {
            state,
            entries: entries.to_vec(),
        })
    }

    /// Decode wire entries, then [`VerifiedLog::verify`].
    pub fn verify_wire(account_id: Uuid, wire: &[WireEntry]) -> Result<Self, LogError> {
        let entries = decode_wire(wire)?;
        Self::verify(account_id, &entries)
    }

    pub fn state(&self) -> &LogState {
        &self.state
    }

    pub fn entries(&self) -> &[LogEntry] {
        &self.entries
    }

    pub fn account_id(&self) -> Uuid {
        self.state.account_id
    }

    /// The root device. A verified log is never empty.
    pub fn root(&self) -> [u8; 32] {
        self.state.root.expect("verified log has a root")
    }

    pub fn head(&self) -> (u64, [u8; 32]) {
        self.state.head().expect("verified log is not empty")
    }

    pub fn account_fingerprint(&self) -> String {
        fingerprint(&self.root())
    }

    /// The parsed last record. Its bytes passed validation.
    pub fn last_record(&self) -> DeviceRecord {
        let last = self.entries.last().expect("verified log is not empty");
        DeviceRecord::parse(&last.record).expect("verified record parses")
    }
}

/// Decode wire entries, reporting a bad one as [`LogError::Malformed`].
pub fn decode_wire(wire: &[WireEntry]) -> Result<Vec<LogEntry>, LogError> {
    wire.iter()
        .map(|w| LogEntry::from_wire(w).map_err(|error| LogError::Malformed { seq: w.seq, error }))
        .collect()
}

/// Why a log for a pinned (or to-be-pinned) account is refused (§6.6,
/// §6.7). The relay can cause every one of these; none can be overridden
/// by the relay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrustError {
    /// The log breaks a §6.3 rule. This is also how a substituted key
    /// shows up: an add record not signed by an active device of the
    /// pinned chain is [`LogError::SignerNotActive`], a key swapped inside
    /// a record is [`LogError::BadSignature`].
    Invalid(LogError),
    /// Entry 0's subject is not the pinned root: account recovery or a
    /// substituted account (`identity_changed`). The user must re-verify.
    IdentityChanged {
        account_id: Uuid,
        pinned_fingerprint: String,
        served_fingerprint: String,
    },
    /// The relay served fewer entries than the pinned head
    /// (`device_log_rollback`).
    Rollback {
        pinned_seq: u64,
        served_seq: Option<u64>,
    },
    /// The relay served a different entry at a seq the pin covers
    /// (`device_log_rollback`).
    Fork { seq: u64 },
    /// The served entries do not reach back to the pin, so they cannot be
    /// checked against it.
    Gap { pinned_seq: u64, first_served: u64 },
    /// The device is not active in the verified log.
    DeviceNotActive { device_id: [u8; 32] },
    /// A fingerprint the user (or an invite, or `--account-fingerprint`)
    /// expected does not match.
    FingerprintMismatch { expected: String, actual: String },
    /// The log is for another account than the one asked for.
    WrongAccount,
}

impl TrustError {
    /// The protocol error code (§16) to show.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Invalid(_) | Self::Gap { .. } | Self::WrongAccount => "device_log_invalid",
            Self::IdentityChanged { .. } | Self::FingerprintMismatch { .. } => "identity_changed",
            Self::Rollback { .. } | Self::Fork { .. } => "device_log_rollback",
            Self::DeviceNotActive { .. } => "device_revoked",
        }
    }
}

impl fmt::Display for TrustError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(e) => e.fmt(f),
            Self::IdentityChanged {
                pinned_fingerprint,
                served_fingerprint,
                ..
            } => write!(
                f,
                "identity changed: pinned {pinned_fingerprint}, relay now serves {served_fingerprint}"
            ),
            Self::Rollback {
                pinned_seq,
                served_seq,
            } => match served_seq {
                Some(s) => write!(
                    f,
                    "device log rolled back: pinned up to {pinned_seq}, relay served up to {s}"
                ),
                None => write!(
                    f,
                    "device log rolled back: pinned up to {pinned_seq}, relay served nothing"
                ),
            },
            Self::Fork { seq } => write!(f, "device log forked at entry {seq}"),
            Self::Gap {
                pinned_seq,
                first_served,
            } => write!(
                f,
                "device log skips entries: pinned up to {pinned_seq}, relay served from {first_served}"
            ),
            Self::DeviceNotActive { .. } => f.write_str("device is not active in its account log"),
            Self::FingerprintMismatch { expected, actual } => {
                write!(f, "fingerprint mismatch: expected {expected}, got {actual}")
            }
            Self::WrongAccount => f.write_str("device log is for another account"),
        }
    }
}

impl std::error::Error for TrustError {}

impl From<LogError> for TrustError {
    fn from(e: LogError) -> Self {
        Self::Invalid(e)
    }
}

/// A pinned account (§6.6): the verified entries, the root and the head.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pin {
    log: VerifiedLog,
    /// This install's own account (every active device gets Owner).
    pub is_own: bool,
}

/// What [`Pin::advance`] found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Advance {
    /// Nothing new.
    Unchanged,
    /// New entries extend the pin; store the returned pin.
    Extended(Pin),
}

impl Pin {
    pub fn new(log: VerifiedLog, is_own: bool) -> Self {
        Self { log, is_own }
    }

    pub fn log(&self) -> &VerifiedLog {
        &self.log
    }

    pub fn account_id(&self) -> Uuid {
        self.log.account_id()
    }

    pub fn root(&self) -> [u8; 32] {
        self.log.root()
    }

    pub fn head(&self) -> (u64, [u8; 32]) {
        self.log.head()
    }

    /// Check a log the relay served for this account (from `seq = 0`, or
    /// from `since_seq <= head_seq + 1`) against the pin, and return the
    /// extended pin if it has new entries. The pin itself never changes
    /// here; the caller stores the [`Advance::Extended`] result.
    ///
    /// The checks, in order (§6.6):
    /// 1. If entry 0 is served, its subject is the pinned root. If not,
    ///    the whole served log is verified: [`TrustError::IdentityChanged`]
    ///    when it holds under that other root, [`TrustError::Invalid`]
    ///    when it does not.
    /// 2. The served log reaches the pinned head, else
    ///    [`TrustError::Rollback`].
    /// 3. Every served entry at or below the head is byte-identical to the
    ///    pinned one (so its hash is the pinned head hash), else
    ///    [`TrustError::Fork`].
    /// 4. Entries above the head pass §6.3 against the pinned state.
    pub fn advance(&self, served: &[LogEntry]) -> Result<Advance, TrustError> {
        let (head_seq, _) = self.head();
        let Some(first) = served.first() else {
            return Err(TrustError::Rollback {
                pinned_seq: head_seq,
                served_seq: None,
            });
        };
        if first.seq == 0 {
            let rec = DeviceRecord::parse(&first.record)
                .map_err(|error| LogError::Malformed { seq: 0, error })?;
            if rec.subject != self.root() {
                // Only a log that passes §6.3 whole, under that other
                // root, shows a changed identity; anything can be claimed
                // in an entry nobody checked.
                VerifiedLog::verify(self.account_id(), served)?;
                return Err(TrustError::IdentityChanged {
                    account_id: self.account_id(),
                    pinned_fingerprint: self.log.account_fingerprint(),
                    served_fingerprint: fingerprint(&rec.subject),
                });
            }
        }
        // Served entries must be contiguous: entry i claims first.seq + i.
        for (i, e) in served.iter().enumerate() {
            // A relay-chosen seq near u64::MAX must not overflow.
            let Some(expected) = first.seq.checked_add(i as u64) else {
                return Err(LogError::WrongSeq {
                    expected: u64::MAX,
                    found: e.seq,
                }
                .into());
            };
            if e.seq != expected {
                return Err(LogError::WrongSeq {
                    expected,
                    found: e.seq,
                }
                .into());
            }
        }
        let last_seq = served.last().map(|e| e.seq).unwrap_or(first.seq);
        if last_seq < head_seq {
            return Err(TrustError::Rollback {
                pinned_seq: head_seq,
                served_seq: Some(last_seq),
            });
        }
        if first.seq > head_seq.saturating_add(1) {
            return Err(TrustError::Gap {
                pinned_seq: head_seq,
                first_served: first.seq,
            });
        }
        for e in served.iter().filter(|e| e.seq <= head_seq) {
            let pinned = &self.log.entries[e.seq as usize];
            if pinned != e {
                return Err(TrustError::Fork { seq: e.seq });
            }
        }
        let new: Vec<&LogEntry> = served.iter().filter(|e| e.seq > head_seq).collect();
        if new.is_empty() {
            return Ok(Advance::Unchanged);
        }
        let mut log = self.log.clone();
        for e in new {
            log.state.apply(e)?;
            log.entries.push(e.clone());
        }
        Ok(Advance::Extended(Pin {
            log,
            is_own: self.is_own,
        }))
    }

    /// Check a head a peer reported (for example in a Noise `hello`,
    /// §10.5) against the pin. A head at or below the pin must match the
    /// pinned entry; a newer head means the caller should fetch the log.
    pub fn check_reported_head(&self, seq: u64, hash: &[u8; 32]) -> Result<bool, TrustError> {
        let (head_seq, _) = self.head();
        if seq > head_seq {
            return Ok(true);
        }
        if self.log.entries[seq as usize].hash() != *hash {
            return Err(TrustError::Fork { seq });
        }
        Ok(false)
    }

    /// The active device `device_id`, or [`TrustError::DeviceNotActive`].
    pub fn require_active(&self, device_id: &[u8; 32]) -> Result<&ActiveDevice, TrustError> {
        self.log
            .state
            .active_device(device_id)
            .ok_or(TrustError::DeviceNotActive {
                device_id: *device_id,
            })
    }
}

/// Normalise a fingerprint as typed or as in a URL fragment: digits only.
pub fn fingerprint_digits(fp: &str) -> String {
    fp.chars().filter(|c| c.is_ascii_digit()).collect()
}

/// A fingerprint written as six groups of five digits (§4.3), from its
/// digits with or without spaces.
pub fn format_fingerprint(fp: &str) -> String {
    let digits = fingerprint_digits(fp);
    digits
        .as_bytes()
        .chunks(5)
        .map(|c| String::from_utf8_lossy(c).into_owned())
        .collect::<Vec<_>>()
        .join(" ")
}

/// Compare a fingerprint the user supplied (spaces optional, as in
/// `--account-fingerprint` or an invite's `fp=`) with the actual one.
pub fn check_fingerprint(expected: &str, actual: &str) -> Result<(), TrustError> {
    let e = fingerprint_digits(expected);
    if e.len() != 30 || e != fingerprint_digits(actual) {
        return Err(TrustError::FingerprintMismatch {
            expected: expected.to_string(),
            actual: actual.to_string(),
        });
    }
    Ok(())
}

/// The fingerprint written for display, from a device id (§4.3).
pub fn display_fingerprint(device_id: &[u8; 32]) -> String {
    fingerprint(device_id)
}
