//! Persisted pins (`relay/PROTOCOL.md` §6.6) on top of
//! [`crate::db::Database`]. Every load re-verifies the stored log, and
//! every update is a compare-and-set on the stored head, so a pin can only
//! move forward along a verified chain.

use std::path::PathBuf;

use uuid::Uuid;

use super::device_log::{Advance, LogEntry, Pin, TrustError, VerifiedLog};
use super::encoding::{RelayOrigin, b64};
use super::error::RelayError;
use crate::db::{BindOutcome, Database, RelayPinEntryRow, RelayPinRow, RelayTrustRow};

/// How another account's pin was confirmed (§12.3): an invite link's
/// fingerprint matched its log, the user compared the fingerprint out of
/// band, or it was pinned on first use through a team (§6.7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum VerifiedBy {
    Link,
    Compared,
    FirstUse,
}

impl VerifiedBy {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Link => "link",
            Self::Compared => "compared",
            Self::FirstUse => "first_use",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "link" => Some(Self::Link),
            "compared" => Some(Self::Compared),
            "first_use" => Some(Self::FirstUse),
            _ => None,
        }
    }
}

/// How many times [`PinStore::check`] re-reads after losing a race.
const CAS_ATTEMPTS: usize = 5;

/// The result of checking a served log against what is stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PinCheck {
    /// The account is pinned and the log is consistent with the pin; the
    /// returned pin is the stored one, extended and saved if the log had
    /// new entries.
    Pinned(Pin),
    /// The account is not pinned. The log is valid on its own; the caller
    /// decides whether to trust it (TOFU prompt, invite fingerprint, own
    /// enrolment) and then calls [`PinStore::pin_first`].
    Unpinned(VerifiedLog),
}

/// An account seen for the first time (§6.7). Holds the exact verified
/// log whose fingerprint the user is shown, so accepting it pins that log
/// and not whatever the relay serves later. Only this module and the
/// client construct one.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct FirstContact {
    #[serde(serialize_with = "super::encoding::serialize_uuid")]
    pub account_id: Uuid,
    pub account_fingerprint: String,
    /// The name the relay or the peer claims (unauthenticated).
    pub display_name: Option<String>,
    #[serde(skip)]
    log: VerifiedLog,
}

impl FirstContact {
    pub(crate) fn new(log: VerifiedLog, display_name: Option<String>) -> Self {
        Self {
            account_id: log.account_id(),
            account_fingerprint: log.account_fingerprint(),
            display_name,
            log,
        }
    }

    pub fn log(&self) -> &VerifiedLog {
        &self.log
    }
}

/// A pinned account whose served log has a different root (§6.7, "loud
/// new root"). Holds the new verified log the user is shown, so a
/// re-verification pins exactly that log.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct IdentityChange {
    #[serde(serialize_with = "super::encoding::serialize_uuid")]
    pub account_id: Uuid,
    pub pinned_fingerprint: String,
    pub new_fingerprint: String,
    pub is_own: bool,
    #[serde(skip)]
    log: VerifiedLog,
}

impl IdentityChange {
    pub fn log(&self) -> &VerifiedLog {
        &self.log
    }
}

/// Pins for one relay, stored in the app database.
#[derive(Debug, Clone)]
pub struct PinStore {
    db_path: PathBuf,
    origin: RelayOrigin,
}

impl PinStore {
    pub fn new(db_path: PathBuf, origin: RelayOrigin) -> Self {
        Self { db_path, origin }
    }

    pub fn db_path(&self) -> &std::path::Path {
        &self.db_path
    }

    fn open(&self) -> Result<Database, RelayError> {
        Database::open(&self.db_path).map_err(|e| RelayError::Db(e.to_string()))
    }

    /// Load and re-verify the pin for `account_id`.
    pub fn load(&self, account_id: Uuid) -> Result<Option<Pin>, RelayError> {
        let db = self.open()?;
        load_with(&db, &self.origin, account_id)
    }

    /// Check `served` (a log from `seq = 0`, or a `since_seq` page at or
    /// below the pinned head + 1) against the pin, saving any new entries.
    /// Without a pin, `served` must start at 0 and is only verified.
    pub fn check(&self, account_id: Uuid, served: &[LogEntry]) -> Result<PinCheck, RelayError> {
        let db = self.open()?;
        for _ in 0..CAS_ATTEMPTS {
            let Some(pin) = load_with(&db, &self.origin, account_id)? else {
                let log = VerifiedLog::verify(account_id, served).map_err(TrustError::from)?;
                return Ok(PinCheck::Unpinned(log));
            };
            match pin.advance(served)? {
                Advance::Unchanged => return Ok(PinCheck::Pinned(pin)),
                Advance::Extended(next) => {
                    let (old_seq, old_hash) = pin.head();
                    let (new_seq, new_hash) = next.head();
                    let new_entries: Vec<RelayPinEntryRow> = next.log().entries()
                        [(old_seq as usize + 1)..]
                        .iter()
                        .map(entry_row)
                        .collect();
                    let stored = db
                        .relay_pin_advance(
                            self.origin.as_str(),
                            &account_id.to_string(),
                            old_seq,
                            &b64(&old_hash),
                            new_seq,
                            &b64(&new_hash),
                            &new_entries,
                        )
                        .map_err(|e| RelayError::Db(e.to_string()))?;
                    if stored {
                        return Ok(PinCheck::Pinned(next));
                    }
                    // Another writer moved the head; re-check against it.
                }
            }
        }
        Err(RelayError::Db(
            "the device-log pin kept changing while it was being updated".into(),
        ))
    }

    /// Pin an account for the first time, after the caller authenticated
    /// it (own enrolment, TOFU accepted by the user, or a matching invite
    /// fingerprint). If someone pinned it meanwhile, `log` is checked
    /// against that pin instead, so a first pin can never replace another.
    pub fn pin_first(
        &self,
        log: &VerifiedLog,
        is_own: bool,
        display_name: Option<&str>,
    ) -> Result<Pin, RelayError> {
        let db = self.open()?;
        let row = pin_row(&self.origin, log, is_own, display_name);
        if db
            .relay_pin_insert(&row)
            .map_err(|e| RelayError::Db(e.to_string()))?
        {
            return Ok(Pin::new(log.clone(), is_own));
        }
        drop(db);
        match self.check(log.account_id(), log.entries())? {
            // An own enrolment into an account first pinned as a teammate:
            // `log` extends that pin (the check passed), so it becomes the
            // own pin. A teammate's pin never demotes an own one.
            PinCheck::Pinned(pin) if is_own && !pin.is_own => {
                self.open()?
                    .relay_pin_set_own(self.origin.as_str(), &log.account_id().to_string())
                    .map_err(|e| RelayError::Db(e.to_string()))?;
                Ok(Pin::new(pin.log().clone(), true))
            }
            PinCheck::Pinned(pin) => Ok(pin),
            PinCheck::Unpinned(_) => Err(RelayError::Db("pin vanished while pinning".into())),
        }
    }

    /// Compare a full served log (from `seq = 0`) with the pin. Returns
    /// the change when its root differs; `None` when the pin still holds
    /// (or there is no pin).
    pub fn identity_change(
        &self,
        account_id: Uuid,
        served: &[LogEntry],
    ) -> Result<Option<IdentityChange>, RelayError> {
        let Some(pin) = self.load(account_id)? else {
            return Ok(None);
        };
        let log = VerifiedLog::verify(account_id, served).map_err(TrustError::from)?;
        if log.root() == pin.root() {
            return Ok(None);
        }
        Ok(Some(IdentityChange {
            account_id,
            pinned_fingerprint: pin.log().account_fingerprint(),
            new_fingerprint: log.account_fingerprint(),
            is_own: pin.is_own,
            log,
        }))
    }

    /// Replace another account's pin after the user explicitly
    /// re-verified the identity change out of band (§6.7). Never called
    /// automatically. The stored pin keeps `is_own = false`.
    pub fn replace_other_after_reverification(
        &self,
        change: &IdentityChange,
        display_name: Option<&str>,
    ) -> Result<Pin, RelayError> {
        if change.is_own {
            return Err(RelayError::Mismatch(
                "identity change is for the own account",
            ));
        }
        self.replace(&change.log, false, display_name)
    }

    /// Replace the own account's pin after re-verification. The caller
    /// (the client) has checked this device is active in the new log.
    pub(crate) fn replace_own_after_reverification(
        &self,
        change: &IdentityChange,
    ) -> Result<Pin, RelayError> {
        if !change.is_own {
            return Err(RelayError::Mismatch(
                "identity change is not for the own account",
            ));
        }
        self.replace(&change.log, true, None)
    }

    fn replace(
        &self,
        log: &VerifiedLog,
        is_own: bool,
        display_name: Option<&str>,
    ) -> Result<Pin, RelayError> {
        let db = self.open()?;
        db.relay_pin_replace(
            &pin_row(&self.origin, log, is_own, display_name),
            &log.account_fingerprint(),
        )
        .map_err(|e| RelayError::Db(e.to_string()))?;
        Ok(Pin::new(log.clone(), is_own))
    }

    // ---- What else is known about other accounts and teams (§12.3, D71) ----

    fn db<T>(
        &self,
        f: impl FnOnce(&Database) -> Result<T, rusqlite::Error>,
    ) -> Result<T, RelayError> {
        let db = self.open()?;
        f(&db).map_err(|e| RelayError::Db(e.to_string()))
    }

    pub fn trust(&self, account_id: Uuid) -> Result<RelayTrustRow, RelayError> {
        Ok(self
            .db(|db| db.relay_trust_load(self.origin.as_str(), &account_id.to_string()))?
            .unwrap_or_default())
    }

    /// Bind the account fingerprint an invite link named for `account_id`:
    /// a later first-use pin of it must have it. The binding is tentative
    /// until [`Self::confirm_fingerprint`] (a redeem whose checks passed):
    /// a later link may replace a tentative one, so a made-up link cannot
    /// lock out the genuine one (#1256). A confirmed binding to another
    /// fingerprint is never replaced: [`RelayError::FingerprintBound`].
    pub fn expect_fingerprint(
        &self,
        account_id: Uuid,
        fingerprint: &str,
    ) -> Result<(), RelayError> {
        let outcome = self.db(|db| {
            db.relay_trust_set_expected(self.origin.as_str(), &account_id.to_string(), fingerprint)
        })?;
        match outcome {
            BindOutcome::Bound => Ok(()),
            BindOutcome::Conflict { bound } => Err(RelayError::FingerprintBound {
                bound: super::device_log::format_fingerprint(&bound),
                link: super::device_log::format_fingerprint(fingerprint),
            }),
        }
    }

    /// A redeem whose checks passed confirmed `fingerprint` for
    /// `account_id`: the binding is no longer replaceable.
    pub fn confirm_fingerprint(
        &self,
        account_id: Uuid,
        fingerprint: &str,
    ) -> Result<(), RelayError> {
        self.db(|db| {
            db.relay_trust_confirm_expected(
                self.origin.as_str(),
                &account_id.to_string(),
                fingerprint,
            )
        })
        .map(|_| ())
    }

    /// Drop the fingerprint bound to `account_id`, confirmed or not. A
    /// refusal, the pin and `verified_by` are kept: only
    /// [`Self::trust_compared`] lifts a refusal (D74). Returns whether one
    /// was bound.
    pub(in crate::relay) fn forget_binding(&self, account_id: Uuid) -> Result<bool, RelayError> {
        self.db(|db| db.relay_trust_forget_expected(self.origin.as_str(), &account_id.to_string()))
    }

    /// The user typed `fingerprint`, read out by the person, and it is the
    /// fingerprint of the log the relay serves for `account_id` now (D74):
    /// lift a refusal, bind that fingerprint as confirmed in place of any
    /// other, and record the account as compared.
    ///
    /// One transaction (#1298): no other connection ever sees the account
    /// unbound in between, so a concurrent sync cannot pin it on first use.
    pub fn trust_compared(&self, account_id: Uuid, fingerprint: &str) -> Result<(), RelayError> {
        let digits = super::device_log::fingerprint_digits(fingerprint);
        self.db(|db| {
            db.relay_trust_compared(
                self.origin.as_str(),
                &account_id.to_string(),
                &digits,
                VerifiedBy::Compared.as_str(),
            )
        })
    }

    /// Replace the fingerprint a link bound to `account_id`, if one is
    /// bound, with `fingerprint`, confirmed: the user accepted it after
    /// comparing it out of band (an accepted identity change, #1268), so
    /// the old binding must not refuse the person's next genuine link. An
    /// account no link bound stays unbound. A refusal is never lifted here.
    pub fn rebind_confirmed(&self, account_id: Uuid, fingerprint: &str) -> Result<(), RelayError> {
        if self.trust(account_id)?.expected_fingerprint.is_none() {
            return Ok(());
        }
        let digits = super::device_log::fingerprint_digits(fingerprint);
        self.forget_binding(account_id)?;
        self.expect_fingerprint(account_id, &digits)?;
        self.confirm_fingerprint(account_id, &digits)
    }

    /// Remember teams this account was seen in (#1268).
    pub fn remember_teams(
        &self,
        teams: &std::collections::HashSet<Uuid>,
    ) -> Result<(), RelayError> {
        let ids: Vec<String> = teams.iter().map(Uuid::to_string).collect();
        self.db(|db| db.relay_known_teams_add(self.origin.as_str(), &ids))
    }

    /// Forget a known team, and its unconfirmed leave: the user left it.
    pub fn forget_known_team(&self, team_id: Uuid) -> Result<(), RelayError> {
        self.db(|db| db.relay_known_team_remove(self.origin.as_str(), &team_id.to_string()))
    }

    /// The user asked to leave `team_id`; the relay has not confirmed it.
    pub fn record_leave(&self, team_id: Uuid) -> Result<(), RelayError> {
        self.db(|db| db.relay_unconfirmed_leave_add(self.origin.as_str(), &team_id.to_string()))
    }

    /// That leave is over without the account having left.
    pub fn clear_leave(&self, team_id: Uuid) -> Result<(), RelayError> {
        self.db(|db| db.relay_unconfirmed_leave_remove(self.origin.as_str(), &team_id.to_string()))
    }

    /// No unconfirmed leave counts any more.
    pub fn clear_leaves(&self) -> Result<(), RelayError> {
        self.db(|db| db.relay_unconfirmed_leaves_clear(self.origin.as_str()))
    }

    /// The leaves the relay never confirmed, from this run or an earlier
    /// one.
    pub fn unconfirmed_leaves(&self) -> Result<std::collections::HashSet<Uuid>, RelayError> {
        Ok(self
            .db(|db| db.relay_unconfirmed_leaves_list(self.origin.as_str()))?
            .iter()
            .filter_map(|t| Uuid::parse_str(t).ok())
            .collect())
    }

    /// The teams this account was seen in, minus those it left or that
    /// were quarantined.
    pub fn known_teams(&self) -> Result<std::collections::HashSet<Uuid>, RelayError> {
        Ok(self
            .db(|db| db.relay_known_teams_list(self.origin.as_str()))?
            .iter()
            .filter_map(|t| Uuid::parse_str(t).ok())
            .collect())
    }

    /// Never pin `account_id` on first use, until a link whose fingerprint
    /// matches its log lifts this.
    pub fn refuse(&self, account_id: Uuid, reason: &str) -> Result<(), RelayError> {
        self.db(|db| {
            db.relay_trust_set_refused(self.origin.as_str(), &account_id.to_string(), Some(reason))
        })
    }

    pub fn lift_refusal(&self, account_id: Uuid) -> Result<(), RelayError> {
        self.db(|db| {
            db.relay_trust_set_refused(self.origin.as_str(), &account_id.to_string(), None)
        })
    }

    pub fn set_verified_by(&self, account_id: Uuid, how: VerifiedBy) -> Result<(), RelayError> {
        self.db(|db| {
            db.relay_trust_set_verified_by(
                self.origin.as_str(),
                &account_id.to_string(),
                how.as_str(),
            )
        })
    }

    pub fn quarantine(&self, team_id: Uuid) -> Result<(), RelayError> {
        self.db(|db| db.relay_quarantine_add(self.origin.as_str(), &team_id.to_string()))
    }

    pub fn unquarantine(&self, team_id: Uuid) -> Result<(), RelayError> {
        self.db(|db| db.relay_quarantine_remove(self.origin.as_str(), &team_id.to_string()))
    }

    pub fn quarantined(&self) -> Result<std::collections::HashSet<Uuid>, RelayError> {
        Ok(self
            .db(|db| db.relay_quarantine_list(self.origin.as_str()))?
            .iter()
            .filter_map(|t| Uuid::parse_str(t).ok())
            .collect())
    }

    pub fn forget(&self, account_id: Uuid) -> Result<(), RelayError> {
        self.open()?
            .relay_pin_delete(self.origin.as_str(), &account_id.to_string())
            .map_err(|e| RelayError::Db(e.to_string()))
    }
}

fn entry_row(e: &LogEntry) -> RelayPinEntryRow {
    RelayPinEntryRow {
        seq: e.seq,
        record: e.record.clone(),
        signature: e.signature.to_vec(),
    }
}

fn pin_row(
    origin: &RelayOrigin,
    log: &VerifiedLog,
    is_own: bool,
    display_name: Option<&str>,
) -> RelayPinRow {
    let (head_seq, head_hash) = log.head();
    RelayPinRow {
        relay_origin: origin.as_str().to_string(),
        account_id: log.account_id().to_string(),
        root_device_id: b64(&log.root()),
        head_seq,
        head_hash: b64(&head_hash),
        is_own,
        display_name: display_name.map(str::to_string),
        entries: log.entries().iter().map(entry_row).collect(),
    }
}

fn load_with(
    db: &Database,
    origin: &RelayOrigin,
    account_id: Uuid,
) -> Result<Option<Pin>, RelayError> {
    let Some(row) = db
        .relay_pin_load(origin.as_str(), &account_id.to_string())
        .map_err(|e| RelayError::Db(e.to_string()))?
    else {
        return Ok(None);
    };
    let corrupt = |m: &str| RelayError::Db(format!("stored pin for {account_id} is corrupt: {m}"));
    let entries = row
        .entries
        .iter()
        .map(|e| {
            let signature: [u8; 64] = e
                .signature
                .as_slice()
                .try_into()
                .map_err(|_| corrupt("signature length"))?;
            Ok(LogEntry {
                seq: e.seq,
                record: e.record.clone(),
                signature,
            })
        })
        .collect::<Result<Vec<_>, RelayError>>()?;
    let log = VerifiedLog::verify(account_id, &entries).map_err(|e| corrupt(&e.to_string()))?;
    let (head_seq, head_hash) = log.head();
    if head_seq != row.head_seq
        || b64(&head_hash) != row.head_hash
        || b64(&log.root()) != row.root_device_id
    {
        return Err(corrupt("head or root does not match the stored entries"));
    }
    Ok(Some(Pin::new(log, row.is_own)))
}
