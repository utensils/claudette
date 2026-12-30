//! What the control keeps per relay origin (#1176, D68): the per-relay
//! settings swapped when the relay URL changes, whether this device has an
//! account on the configured relay, and what leaving a relay deletes.
//! Database only, except where the keychain items are named.

use super::super::encoding::RelayOrigin;
use super::super::grants::SETTING_ASK_BEFORE_JOIN;
use super::super::identities;
use super::super::tokens::token_account;
use super::super::{RelayError, SETTING_DIRECT, SETTING_URL};
use crate::db::Database;

/// The settings that belong to one relay. The configured relay's values
/// live in `app_settings` under these keys; other relays' are parked in
/// `relay_origin_settings` (`Database::relay_switch_origin`).
/// `relay_enabled` and `relay_url` are not here: they choose the relay.
pub const PER_RELAY_SETTINGS: &[&str] = &[SETTING_DIRECT, SETTING_ASK_BEFORE_JOIN];

fn db_err(e: rusqlite::Error) -> RelayError {
    RelayError::Db(e.to_string())
}

fn parse(url: &str) -> Option<RelayOrigin> {
    RelayOrigin::parse(url).ok()
}

/// Whether two saved relay URLs, in any spelling, name the same relay (or
/// both none).
pub fn same_relay(a: &str, b: &str) -> bool {
    a == b || matches!((parse(a), parse(b)), (Some(a), Some(b)) if a.as_str() == b.as_str())
}

/// Save the relay URL (canonical, or empty to unset) and swap the
/// per-relay settings from the old relay (`old_url`) to the new one.
pub fn switch_url(db: &Database, old_url: &str, new_url: &str) -> Result<(), RelayError> {
    let old = parse(old_url);
    let new = parse(new_url);
    db.relay_switch_origin(
        SETTING_URL,
        new_url,
        old.as_ref().map(RelayOrigin::as_str),
        new.as_ref().map(RelayOrigin::as_str),
        PER_RELAY_SETTINGS,
    )
    .map_err(db_err)
}

/// Whether this device holds own-account data for the configured relay
/// `url`, so "Remove relay from this device" applies to it, even with the
/// relay off. With no relay URL saved, any relay's own account counts.
pub fn has_local_account(db: &Database, url: &str) -> Result<bool, RelayError> {
    let own = db.relay_own_pins().map_err(db_err)?;
    Ok(match parse(url) {
        Some(origin) => own.iter().any(|(o, _)| o == origin.as_str()),
        None => !own.is_empty(),
    })
}

/// What leaving relays deletes: the relays, and the keychain items (device
/// keys and tokens) to delete first.
pub struct Departure {
    pub origins: Vec<RelayOrigin>,
    pub keychain_items: Vec<String>,
}

/// The relays "Remove relay from this device" and Sign out leave (D91):
/// the configured relay only, since each relay has its own key. With no
/// relay URL saved, every relay this instance knows: each one with a pin,
/// and each one with a recorded device key ([`identities::known_origins`]:
/// every relay a client started with, enrolled or not). Their tokens and
/// device keys go ([`identities::identity_items_to_retire`]); with no URL
/// saved, the instance's pre-#1176 key goes too, whatever still names it.
/// `instance_account` is `None` when the keychain could not be opened: the
/// relays are left all the same, and no item is named.
pub fn departure(
    db: &Database,
    instance_account: Option<&str>,
    url: &str,
) -> Result<Departure, RelayError> {
    let configured = parse(url);
    let origins: Vec<RelayOrigin> = match &configured {
        Some(origin) => vec![origin.clone()],
        None => {
            let mut all: Vec<String> = db
                .relay_pin_origins()
                .map_err(db_err)?
                .iter()
                .filter_map(|o| parse(o))
                .chain(identities::known_origins(db)?)
                .map(|o| o.as_str().to_string())
                .collect();
            all.sort();
            all.dedup();
            all.iter().filter_map(|o| parse(o)).collect()
        }
    };
    let Some(instance_account) = instance_account else {
        return Ok(Departure {
            origins,
            keychain_items: Vec::new(),
        });
    };
    let mut keychain_items: Vec<String> = origins
        .iter()
        .map(|o| token_account(instance_account, o))
        .collect();
    keychain_items.extend(identities::identity_items_to_retire(
        db,
        instance_account,
        &origins,
    )?);
    if configured.is_none() && !keychain_items.iter().any(|i| i == instance_account) {
        keychain_items.push(instance_account.to_string());
    }
    Ok(Departure {
        origins,
        keychain_items,
    })
}

/// Once the departure's keychain items were deleted, or the keychain
/// refused to (`items_left`): forget the relays' pins, trust and teams, and
/// their pre-#1176 key; with `reset_settings`, also their parked per-relay
/// settings. Relays with items left stay recorded, so a later removal with
/// no relay URL saved finds those items again.
pub fn forget(
    db: &Database,
    departure: &Departure,
    reset_settings: bool,
    items_left: bool,
) -> Result<(), RelayError> {
    for origin in &departure.origins {
        db.relay_forget_origin(origin.as_str()).map_err(db_err)?;
        if reset_settings {
            db.relay_origin_settings_forget(origin.as_str())
                .map_err(db_err)?;
        }
    }
    identities::forget_identities(db, &departure.origins)?;
    if items_left {
        for origin in &departure.origins {
            db.relay_identity_record_own(origin.as_str())
                .map_err(db_err)?;
        }
    }
    Ok(())
}
