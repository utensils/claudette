use std::path::Path;

use claudette::remote_access::{CallerContext, Role};
use rand::Rng;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Generate a cryptographically random token encoded as URL-safe base64.
pub fn generate_token() -> String {
    let mut bytes = [0u8; 32]; // 256 bits
    rand::thread_rng().fill(&mut bytes);
    base64::Engine::encode(&base64::engine::general_purpose::URL_SAFE_NO_PAD, bytes)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerConfig {
    pub server: ServerSection,
    pub auth: AuthSection,
    #[serde(default)]
    pub sessions: Vec<SessionEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerSection {
    pub name: String,
    pub port: u16,
    pub bind: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthSection {
    pub pairing_token: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionEntry {
    pub token: String,
    pub name: String,
    pub created_at: String,
    pub last_seen: String,
    /// What this device may do. Sessions saved before roles existed have
    /// none and load as Owner, so they keep full access.
    #[serde(default)]
    pub role: SessionRole,
}

/// A session's stored role. A role this build doesn't know (written by a
/// newer version) is kept as written, so saving doesn't erase it, and the
/// session is refused rather than the whole config failing to load.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum SessionRole {
    Known(Role),
    Unrecognized(String),
}

impl Default for SessionRole {
    fn default() -> Self {
        SessionRole::Known(Role::legacy_default())
    }
}

impl SessionEntry {
    /// Stable, non-secret id for this session: a SHA-256 prefix of the
    /// token, so logs and caller contexts never carry the token itself.
    pub fn id(&self) -> String {
        let digest = Sha256::digest(self.token.as_bytes());
        digest[..8].iter().map(|b| format!("{b:02x}")).collect()
    }

    /// The caller context for a connection authenticated as this session,
    /// or `None` when its role is one this build doesn't know.
    pub fn caller(&self) -> Option<CallerContext> {
        match &self.role {
            SessionRole::Known(role) => Some(CallerContext::paired_session(
                self.id(),
                self.name.clone(),
                *role,
            )),
            SessionRole::Unrecognized(role) => {
                tracing::warn!(
                    target: "claudette::ws",
                    session = %self.id(),
                    role = %role,
                    "refusing a session with an unrecognized role"
                );
                None
            }
        }
    }
}

impl ServerConfig {
    pub fn load_or_create(path: &Path) -> Result<Self, Box<dyn std::error::Error>> {
        if path.exists() {
            let content = std::fs::read_to_string(path)?;
            let config: Self = toml::from_str(&content)?;
            Ok(config)
        } else {
            let hostname = gethostname::gethostname().to_string_lossy().to_string();
            let config = Self {
                server: ServerSection {
                    name: hostname,
                    port: crate::DEFAULT_PORT,
                    bind: "0.0.0.0".to_string(),
                },
                auth: AuthSection {
                    pairing_token: generate_token(),
                },
                sessions: Vec::new(),
            };
            config.save(path)?;
            Ok(config)
        }
    }

    pub fn save(&self, path: &Path) -> Result<(), Box<dyn std::error::Error>> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let content = toml::to_string_pretty(self)?;
        std::fs::write(path, content)?;
        Ok(())
    }

    pub fn regenerate_token(&mut self) {
        self.auth.pairing_token = generate_token();
        self.sessions.clear();
    }

    /// Validate a pairing token and issue a new session token.
    pub fn pair(&mut self, pairing_token: &str, client_name: &str) -> Option<String> {
        if self.auth.pairing_token != pairing_token {
            return None;
        }
        let session_token = generate_token();
        let now = now_iso();
        self.sessions.push(SessionEntry {
            token: session_token.clone(),
            name: client_name.to_string(),
            created_at: now.clone(),
            last_seen: now,
            // Choosing a role at pairing time arrives with role management;
            // until then a newly paired device has today's full access.
            role: SessionRole::default(),
        });
        Some(session_token)
    }

    /// Forget a session token. Returns whether it existed.
    pub fn revoke_session(&mut self, session_token: &str) -> bool {
        let before = self.sessions.len();
        self.sessions.retain(|s| s.token != session_token);
        self.sessions.len() != before
    }

    /// Whether a session token is currently valid (without touching `last_seen`).
    pub fn has_session(&self, session_token: &str) -> bool {
        self.sessions.iter().any(|s| s.token == session_token)
    }

    /// The caller context for a session token, without touching `last_seen`.
    pub fn session_caller(&self, session_token: &str) -> Option<CallerContext> {
        self.sessions
            .iter()
            .find(|s| s.token == session_token)
            .and_then(SessionEntry::caller)
    }

    /// Validate an existing session token. Returns true and updates last_seen if valid.
    pub fn validate_session(&mut self, session_token: &str) -> bool {
        if let Some(session) = self.sessions.iter_mut().find(|s| s.token == session_token) {
            session.last_seen = now_iso();
            true
        } else {
            false
        }
    }
}

fn now_iso() -> String {
    let dur = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    // Simple ISO-8601 timestamp.
    let secs = dur.as_secs();
    let days = secs / 86400;
    let time_secs = secs % 86400;
    let hours = time_secs / 3600;
    let minutes = (time_secs % 3600) / 60;
    let seconds = time_secs % 60;

    // Approximate date from epoch days (good enough for last_seen timestamps).
    let (year, month, day) = epoch_days_to_date(days);
    format!("{year:04}-{month:02}-{day:02}T{hours:02}:{minutes:02}:{seconds:02}Z")
}

fn epoch_days_to_date(days: u64) -> (u64, u64, u64) {
    // Algorithm from http://howardhinnant.github.io/date_algorithms.html
    let z = days + 719468;
    let era = z / 146097;
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    (y, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `server.toml` written before roles existed.
    const LEGACY_CONFIG: &str = r#"
[server]
name = "studio"
port = 7683
bind = "0.0.0.0"

[auth]
pairing_token = "pair-me"

[[sessions]]
token = "old-session-token"
name = "Old phone"
created_at = "2026-01-01T00:00:00Z"
last_seen = "2026-01-02T00:00:00Z"
"#;

    #[test]
    fn a_session_saved_before_roles_existed_loads_as_owner() {
        let config: ServerConfig = toml::from_str(LEGACY_CONFIG).unwrap();
        assert_eq!(config.sessions[0].role, SessionRole::Known(Role::Owner));
        let caller = config.session_caller("old-session-token").unwrap();
        assert_eq!(caller.role, Role::Owner);
        assert_eq!(caller.client_name, "Old phone");
        // Saved back, the role is written out and survives a reload.
        let saved = toml::to_string_pretty(&config).unwrap();
        assert!(saved.contains("role = \"owner\""), "{saved}");
        let reloaded: ServerConfig = toml::from_str(&saved).unwrap();
        assert_eq!(reloaded.sessions[0].role, SessionRole::Known(Role::Owner));
    }

    #[test]
    fn a_session_with_an_unknown_role_is_refused_alone_and_kept_on_save() {
        let mut config: ServerConfig =
            toml::from_str(&format!("{LEGACY_CONFIG}role = \"admin\"\n")).unwrap();
        let other = config.pair("pair-me", "laptop").unwrap();
        assert!(config.session_caller("old-session-token").is_none());
        assert_eq!(config.session_caller(&other).unwrap().role, Role::Owner);
        let saved = toml::to_string_pretty(&config).unwrap();
        assert!(saved.contains("role = \"admin\""), "{saved}");
    }

    #[test]
    fn the_caller_session_id_never_carries_the_token() {
        let mut config: ServerConfig = toml::from_str(LEGACY_CONFIG).unwrap();
        let token = config.pair("pair-me", "laptop").unwrap();
        let caller = config.session_caller(&token).unwrap();
        assert!(!caller.session_id.contains(&token));
        assert_eq!(caller.session_id.len(), 16);
        assert_eq!(caller.role, Role::Owner);
        assert!(config.session_caller("not-a-session").is_none());
    }
}
