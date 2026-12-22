//! Relay tokens (`relay/PROTOCOL.md` §5.1, §5.4): storage in the OS
//! keychain beside the device identity, single-flight refresh with
//! rotation, and recovery with the device key when a refresh fails.
//!
//! Tokens are only ever kept in memory and in the keychain item named by
//! [`token_account`]; never SQLite, settings, files or logs. [`Secret`]'s
//! `Debug` is redacted.

use std::fmt;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::{Mutex, MutexGuard};
use uuid::Uuid;
use zeroize::Zeroizing;

use super::api::{RelayApi, WireTokens};
use super::encoding::{RelayOrigin, b64, b64_decode_fixed, now_ms, parse_uuid};
use super::error::{ErrorCode, RelayError};
use super::http::Secret;
use super::layouts::{TokenOpKind, token_op};
use crate::device_identity::{DeviceIdentity, KEYCHAIN_ACCOUNT_PREFIX, SecretStore};

/// Refresh this long before the access token expires.
const REFRESH_MARGIN_MS: u64 = 60_000;

/// Keychain account for this instance's tokens on `origin`:
/// `relay-tokens:<instance>:<origin>`, where `<instance>` is the hex
/// suffix of the device identity's account (so instances never share
/// tokens, D32) and `<origin>` is the first 8 bytes of SHA-256 of the
/// canonical origin, in hex.
pub fn token_account(identity_account: &str, origin: &RelayOrigin) -> String {
    let instance = identity_account
        .strip_prefix(KEYCHAIN_ACCOUNT_PREFIX)
        .and_then(|s| s.strip_prefix(':'))
        .unwrap_or(identity_account);
    let digest = Sha256::digest(origin.as_str().as_bytes());
    format!("relay-tokens:{instance}:{}", hex::encode(&digest[..8]))
}

/// A token pair with absolute expiry times.
#[derive(Clone, PartialEq, Eq)]
pub struct TokenSet {
    pub account_id: Uuid,
    /// `None` for a pre-enrolment pair.
    pub device_id: Option<[u8; 32]>,
    pub access: Secret,
    pub access_expires_at_ms: u64,
    pub refresh: Secret,
    pub refresh_expires_at_ms: u64,
}

impl fmt::Debug for TokenSet {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TokenSet")
            .field("account_id", &self.account_id)
            .field("device_bound", &self.device_id.is_some())
            .field("access_expires_at_ms", &self.access_expires_at_ms)
            .finish_non_exhaustive()
    }
}

impl TokenSet {
    pub fn from_wire(w: WireTokens, now: u64) -> Result<Self, RelayError> {
        Ok(Self {
            account_id: parse_uuid("account_id", &w.account_id)?,
            device_id: w
                .device_id
                .as_deref()
                .map(|d| b64_decode_fixed::<32>("device_id", d))
                .transpose()?,
            access: w.access_token,
            access_expires_at_ms: now.saturating_add(w.access_expires_in.saturating_mul(1000)),
            refresh: w.refresh_token,
            refresh_expires_at_ms: now.saturating_add(w.refresh_expires_in.saturating_mul(1000)),
        })
    }

    fn access_usable(&self, now: u64) -> bool {
        now.saturating_add(REFRESH_MARGIN_MS) < self.access_expires_at_ms
    }

    fn refresh_usable(&self, now: u64) -> bool {
        now < self.refresh_expires_at_ms
    }
}

#[derive(Serialize, Deserialize)]
struct StoredTokens {
    v: u8,
    account_id: String,
    device_id: Option<String>,
    access_token: Secret,
    access_expires_at_ms: u64,
    refresh_token: Secret,
    refresh_expires_at_ms: u64,
}

/// The keychain item holding one relay's tokens.
#[derive(Clone)]
pub struct TokenVault {
    store: Arc<dyn SecretStore>,
    account: String,
}

impl fmt::Debug for TokenVault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TokenVault")
            .field("account", &self.account)
            .finish_non_exhaustive()
    }
}

impl TokenVault {
    pub fn new(store: Arc<dyn SecretStore>, account: String) -> Self {
        Self { store, account }
    }

    /// Read the stored tokens. An empty item (a tombstone written by a
    /// store without delete) means none.
    pub async fn load(&self) -> Result<Option<TokenSet>, RelayError> {
        let store = Arc::clone(&self.store);
        let account = self.account.clone();
        let bytes = tokio::task::spawn_blocking(move || store.get(&account))
            .await
            .map_err(|e| RelayError::Keychain(e.to_string()))?
            .map_err(|e| RelayError::Keychain(e.to_string()))?;
        let Some(bytes) = bytes.filter(|b| !b.is_empty()) else {
            return Ok(None);
        };
        // A corrupt item is reported, not silently replaced: a later save
        // overwrites it once the user signs in or the device re-issues.
        let s: StoredTokens = serde_json::from_slice(&bytes)
            .map_err(|_| RelayError::Keychain("stored relay tokens are unreadable".into()))?;
        if s.v != 1 {
            return Err(RelayError::Keychain(format!(
                "unsupported relay token item version {}",
                s.v
            )));
        }
        Ok(Some(TokenSet {
            account_id: parse_uuid("account_id", &s.account_id)?,
            device_id: s
                .device_id
                .as_deref()
                .map(|d| b64_decode_fixed::<32>("device_id", d))
                .transpose()?,
            access: s.access_token,
            access_expires_at_ms: s.access_expires_at_ms,
            refresh: s.refresh_token,
            refresh_expires_at_ms: s.refresh_expires_at_ms,
        }))
    }

    pub async fn save(&self, t: &TokenSet) -> Result<(), RelayError> {
        let stored = StoredTokens {
            v: 1,
            account_id: t.account_id.to_string(),
            device_id: t.device_id.as_ref().map(|d| b64(d)),
            access_token: t.access.clone(),
            access_expires_at_ms: t.access_expires_at_ms,
            refresh_token: t.refresh.clone(),
            refresh_expires_at_ms: t.refresh_expires_at_ms,
        };
        let bytes = Zeroizing::new(serde_json::to_vec(&stored).expect("serialisable"));
        let store = Arc::clone(&self.store);
        let account = self.account.clone();
        tokio::task::spawn_blocking(move || store.set(&account, &bytes))
            .await
            .map_err(|e| RelayError::Keychain(e.to_string()))?
            .map_err(|e| RelayError::Keychain(e.to_string()))
    }

    pub async fn clear(&self) -> Result<(), RelayError> {
        let store = Arc::clone(&self.store);
        let account = self.account.clone();
        tokio::task::spawn_blocking(move || store.delete(&account))
            .await
            .map_err(|e| RelayError::Keychain(e.to_string()))?
            .map_err(|e| RelayError::Keychain(e.to_string()))
    }
}

/// Clock in Unix milliseconds; injectable for tests.
pub type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;

/// Owns this device's tokens for one relay.
///
/// Every use and rotation of the refresh token happens under one async
/// lock, so concurrent callers never present the same refresh token twice
/// (which the relay treats as theft, §5.1, and answers by revoking the
/// whole family).
pub struct TokenManager {
    api: RelayApi,
    vault: TokenVault,
    identity: Arc<DeviceIdentity>,
    state: Mutex<TokenState>,
    now: Clock,
}

#[derive(Default)]
struct TokenState {
    tokens: Option<TokenSet>,
    /// The account this device is enrolled in, once known (from its own
    /// pin). Lets it recover tokens with its device key (§5.4).
    enrolled_account: Option<Uuid>,
}

impl fmt::Debug for TokenManager {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TokenManager")
            .field("vault", &self.vault)
            .finish_non_exhaustive()
    }
}

impl TokenManager {
    /// Load stored tokens from the keychain.
    pub async fn load(
        api: RelayApi,
        vault: TokenVault,
        identity: Arc<DeviceIdentity>,
        now: Option<Clock>,
    ) -> Result<Self, RelayError> {
        let tokens = vault.load().await?;
        Ok(Self {
            api,
            vault,
            identity,
            state: Mutex::new(TokenState {
                tokens,
                enrolled_account: None,
            }),
            now: now.unwrap_or_else(|| Arc::new(now_ms)),
        })
    }

    /// Record that this device is enrolled in `account_id` (its own pin
    /// has it as active).
    pub async fn set_enrolled_account(&self, account_id: Uuid) {
        self.state.lock().await.enrolled_account = Some(account_id);
    }

    /// The account and bound device of the current tokens, if any.
    pub async fn binding(&self) -> Option<(Uuid, Option<[u8; 32]>)> {
        let g = self.state.lock().await;
        g.tokens.as_ref().map(|t| (t.account_id, t.device_id))
    }

    /// Store a fresh pair from sign-in or enrolment (persisted first).
    pub async fn install(&self, wire: WireTokens) -> Result<TokenSet, RelayError> {
        let t = TokenSet::from_wire(wire, (self.now)())?;
        self.check_binding(&t)?;
        let mut g = self.state.lock().await;
        self.vault.save(&t).await?;
        g.tokens = Some(t.clone());
        Ok(t)
    }

    /// A usable access token, refreshing (or re-issuing with the device
    /// key) if needed.
    pub async fn access_token(&self) -> Result<Secret, RelayError> {
        let mut g = self.state.lock().await;
        let now = (self.now)();
        match &g.tokens {
            Some(t) if t.access_usable(now) => Ok(t.access.clone()),
            Some(_) => self.refresh_locked(&mut g).await,
            None => self.reissue_or_sign_in(&mut g).await,
        }
    }

    /// Call after the relay rejected `used` with a token error. Refreshes
    /// once; if another caller already rotated, returns the newer token.
    pub async fn after_unauthorized(&self, used: &Secret) -> Result<Secret, RelayError> {
        let mut g = self.state.lock().await;
        match &g.tokens {
            Some(t) if t.access != *used => Ok(t.access.clone()),
            Some(_) => self.refresh_locked(&mut g).await,
            None => self.reissue_or_sign_in(&mut g).await,
        }
    }

    async fn refresh_locked(
        &self,
        g: &mut MutexGuard<'_, TokenState>,
    ) -> Result<Secret, RelayError> {
        let Some(current) = g.tokens.clone() else {
            return self.reissue_or_sign_in(g).await;
        };
        if current.refresh_usable((self.now)()) {
            match self.api.refresh(&current.refresh).await {
                Ok(wire) => {
                    let next = TokenSet::from_wire(wire, (self.now)())?;
                    if next.account_id != current.account_id {
                        return Err(RelayError::Protocol(
                            "refreshed tokens are for another account".into(),
                        ));
                    }
                    self.check_binding(&next)?;
                    // The old refresh token is consumed now. Keep the new
                    // pair in memory even if the keychain write fails, so
                    // this process does not reuse the consumed token.
                    g.tokens = Some(next.clone());
                    self.vault.save(&next).await?;
                    return Ok(next.access);
                }
                Err(RelayError::Remote(e)) if e.status == Some(401) => {
                    // refresh_reused, or the family/tokens were revoked:
                    // the pair is dead (§5.1). Discard it.
                    // A code this client does not know is the relay's free
                    // text: log the status instead, so nothing the relay
                    // chose (a page id, D83) reaches the log.
                    let code = match &e.code {
                        ErrorCode::Other(_) => format!("http_{}", e.status.unwrap_or(0)),
                        known => known.as_str().to_string(),
                    };
                    tracing::warn!(
                        target: "claudette::relay",
                        %code,
                        "relay refused the refresh token; discarding tokens"
                    );
                }
                Err(e) => return Err(e),
            }
        }
        self.discard_locked(g).await?;
        if current.device_id.is_some() {
            g.enrolled_account.get_or_insert(current.account_id);
        }
        self.reissue_or_sign_in(g).await
    }

    async fn reissue_or_sign_in(
        &self,
        g: &mut MutexGuard<'_, TokenState>,
    ) -> Result<Secret, RelayError> {
        match g.enrolled_account {
            Some(account_id) => self.reissue_locked(g, account_id).await,
            None => Err(RelayError::SignInRequired),
        }
    }

    /// §5.4: fresh device-bound tokens from the device key alone.
    async fn reissue_locked(
        &self,
        g: &mut MutexGuard<'_, TokenState>,
        account_id: Uuid,
    ) -> Result<Secret, RelayError> {
        let device_id = self.identity.public_identity().ed25519_public;
        let nonce = self.api.token_nonce(&account_id, &device_id).await?;
        let msg = token_op(
            TokenOpKind::IssueTokens,
            self.api.origin(),
            &nonce,
            &account_id,
            &device_id,
        );
        let sig = self.identity.sign(&msg);
        let wire = match self
            .api
            .token_device(&account_id, &device_id, &nonce, &sig)
            .await
        {
            Ok(w) => w,
            Err(e) if e.remote_code() == Some(&ErrorCode::DeviceRevoked) => {
                return Err(RelayError::DeviceRevoked);
            }
            Err(e) => return Err(e),
        };
        let t = TokenSet::from_wire(wire, (self.now)())?;
        if t.account_id != account_id || t.device_id != Some(device_id) {
            return Err(RelayError::Protocol(
                "re-issued tokens are not bound to this device".into(),
            ));
        }
        g.tokens = Some(t.clone());
        self.vault.save(&t).await?;
        Ok(t.access)
    }

    /// Get new tokens with the device key (§5.4), for an enrolled device
    /// that lost its tokens.
    pub async fn reissue_with_device_key(&self, account_id: Uuid) -> Result<Secret, RelayError> {
        let mut g = self.state.lock().await;
        g.enrolled_account = Some(account_id);
        self.reissue_locked(&mut g, account_id).await
    }

    /// Revoke this device's tokens at the relay, then forget them.
    pub async fn revoke_this_device(&self) -> Result<(), RelayError> {
        let mut g = self.state.lock().await;
        if let Some(t) = g.tokens.clone() {
            match self.api.revoke_this_device(&t.access).await {
                Ok(_) => {}
                // An expired or revoked access token cannot revoke, and
                // needs no revoking from us either.
                Err(RelayError::Remote(e)) if e.status == Some(401) => {}
                Err(e) => return Err(e),
            }
        }
        self.discard_locked(&mut g).await
    }

    /// Revoke every device's tokens (§5.1, op 2), then re-issue this
    /// device's with its key.
    pub async fn revoke_all_devices(&self) -> Result<u64, RelayError> {
        let access = self.access_token().await?;
        let mut g = self.state.lock().await;
        let t = g.tokens.clone().ok_or(RelayError::SignInRequired)?;
        let device_id = t.device_id.ok_or(RelayError::NotEnrolled)?;
        let nonce = self.api.token_nonce(&t.account_id, &device_id).await?;
        let msg = token_op(
            TokenOpKind::RevokeAllDevices,
            self.api.origin(),
            &nonce,
            &t.account_id,
            &device_id,
        );
        let sig = self.identity.sign(&msg);
        let n = self.api.revoke_all_devices(&access, &nonce, &sig).await?;
        self.discard_locked(&mut g).await?;
        g.enrolled_account = Some(t.account_id);
        self.reissue_locked(&mut g, t.account_id).await?;
        Ok(n)
    }

    /// Forget the tokens locally (memory and keychain).
    pub async fn discard(&self) -> Result<(), RelayError> {
        let mut g = self.state.lock().await;
        self.discard_locked(&mut g).await
    }

    async fn discard_locked(&self, g: &mut MutexGuard<'_, TokenState>) -> Result<(), RelayError> {
        g.tokens = None;
        self.vault.clear().await
    }

    fn check_binding(&self, t: &TokenSet) -> Result<(), RelayError> {
        match t.device_id {
            Some(d) if d != self.identity.public_identity().ed25519_public => Err(
                RelayError::Protocol("tokens are bound to another device".into()),
            ),
            _ => Ok(()),
        }
    }
}
