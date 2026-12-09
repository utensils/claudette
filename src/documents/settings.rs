//! Documents settings, stored in `app_settings`. Readers never fail: a
//! missing, unreadable or invalid value reads as the default.

use crate::db::Database;
use crate::model::{ClaudeArtifactsMode, DocumentsUnavailableReason};

use super::error::DocumentError;

/// `"false"` turns documents off; anything else, or absent, is on.
pub const ENABLED_KEY: &str = "documents_enabled";
/// JSON array of bare hosts, e.g. `["cdn.jsdelivr.net"]`.
pub const CDN_ALLOWLIST_KEY: &str = "documents_cdn_allowlist";
/// `prefer_documents` | `agent_chooses` | `artifacts_off`.
pub const CLAUDE_ARTIFACTS_MODE_KEY: &str = "documents_claude_artifacts_mode";

/// D5's default allowlist.
pub const DEFAULT_CDN_ALLOWLIST: &[&str] =
    &["cdn.jsdelivr.net", "cdnjs.cloudflare.com", "unpkg.com"];

/// At most this many hosts, so the CSP header stays small.
pub const MAX_CDN_HOSTS: usize = 50;

/// Whether the user's toggle is on, ignoring platform availability. **On by
/// default**, like `rich_blocks_enabled`: only the literal `"false"` turns it
/// off, and a read error reads as on. The Settings toggle shows this value.
pub fn documents_switched_on(db: &Database) -> bool {
    !matches!(db.get_app_setting(ENABLED_KEY), Ok(Some(v)) if v == "false")
}

/// Whether agents and the CLI may publish documents: available on this
/// platform and run (D18) **and** switched on in Settings.
pub fn documents_enabled(db: &Database) -> bool {
    available() && documents_switched_on(db)
}

/// Whether documents can run in this process (D18): false on Windows, or
/// after the host called [`mark_unavailable`].
pub fn available() -> bool {
    unavailable_reason().is_none()
}

/// Why documents are unavailable, or `None` when they are available.
pub fn unavailable_reason() -> Option<DocumentsUnavailableReason> {
    if cfg!(windows) {
        return Some(DocumentsUnavailableReason::Platform);
    }
    runtime::get()
}

/// Mark documents unavailable for the rest of this process, e.g. when the
/// macOS webview hardening could not be applied at setup. The latest call
/// wins; there is no way back short of a restart.
pub fn mark_unavailable(reason: DocumentsUnavailableReason) {
    runtime::set(Some(reason));
}

/// Process-wide in the app; per thread under `cfg(test)`, so a test that
/// marks documents unavailable cannot break tests running beside it.
mod runtime {
    use crate::model::DocumentsUnavailableReason;

    fn encode(r: Option<DocumentsUnavailableReason>) -> u8 {
        match r {
            None => 0,
            Some(DocumentsUnavailableReason::Platform) => 1,
            Some(DocumentsUnavailableReason::WebviewHardening) => 2,
        }
    }

    fn decode(v: u8) -> Option<DocumentsUnavailableReason> {
        match v {
            0 => None,
            1 => Some(DocumentsUnavailableReason::Platform),
            _ => Some(DocumentsUnavailableReason::WebviewHardening),
        }
    }

    #[cfg(not(test))]
    static STATE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

    #[cfg(not(test))]
    pub fn get() -> Option<DocumentsUnavailableReason> {
        decode(STATE.load(std::sync::atomic::Ordering::SeqCst))
    }

    #[cfg(not(test))]
    pub fn set(r: Option<DocumentsUnavailableReason>) {
        STATE.store(encode(r), std::sync::atomic::Ordering::SeqCst);
    }

    #[cfg(test)]
    thread_local! {
        static STATE: std::cell::Cell<u8> = const { std::cell::Cell::new(0) };
    }

    #[cfg(test)]
    pub fn get() -> Option<DocumentsUnavailableReason> {
        decode(STATE.with(|s| s.get()))
    }

    #[cfg(test)]
    pub fn set(r: Option<DocumentsUnavailableReason>) {
        STATE.with(|s| s.set(encode(r)));
    }
}

pub fn set_documents_enabled(db: &Database, enabled: bool) -> Result<(), DocumentError> {
    db.set_app_setting(ENABLED_KEY, if enabled { "true" } else { "false" })?;
    Ok(())
}

pub fn default_cdn_allowlist() -> Vec<String> {
    DEFAULT_CDN_ALLOWLIST
        .iter()
        .map(|s| s.to_string())
        .collect()
}

/// The CDN allowlist. Absent or unparseable reads as the default; invalid
/// entries in a stored list are skipped. An empty stored list is honoured.
pub fn cdn_allowlist(db: &Database) -> Vec<String> {
    let Ok(Some(raw)) = db.get_app_setting(CDN_ALLOWLIST_KEY) else {
        return default_cdn_allowlist();
    };
    match serde_json::from_str::<Vec<String>>(&raw) {
        Ok(hosts) => normalize_hosts(&hosts)
            .into_iter()
            .filter(|h| is_valid_host(h))
            .collect(),
        Err(_) => default_cdn_allowlist(),
    }
}

/// Validate and store the allowlist. Hosts are trimmed, lowercased and
/// deduplicated; any invalid host rejects the whole list and nothing is
/// saved. Returns the list as stored.
pub fn set_cdn_allowlist(db: &Database, hosts: &[String]) -> Result<Vec<String>, DocumentError> {
    let hosts = validate_cdn_allowlist(hosts)?;
    let json = serde_json::to_string(&hosts)
        .map_err(|e| DocumentError::invalid("cdn_allowlist", e.to_string()))?;
    db.set_app_setting(CDN_ALLOWLIST_KEY, &json)?;
    Ok(hosts)
}

/// Remove the stored list so the default applies again.
pub fn reset_cdn_allowlist(db: &Database) -> Result<(), DocumentError> {
    db.delete_app_setting(CDN_ALLOWLIST_KEY)?;
    Ok(())
}

/// Normalize and check a proposed allowlist without saving it.
pub fn validate_cdn_allowlist(hosts: &[String]) -> Result<Vec<String>, DocumentError> {
    let hosts = normalize_hosts(hosts);
    if let Some(bad) = hosts.iter().find(|h| !is_valid_host(h)) {
        return Err(DocumentError::invalid(
            "cdn_allowlist",
            format!("\"{bad}\" is not a host name like cdn.example.com"),
        ));
    }
    if hosts.len() > MAX_CDN_HOSTS {
        return Err(DocumentError::invalid(
            "cdn_allowlist",
            format!("at most {MAX_CDN_HOSTS} hosts"),
        ));
    }
    Ok(hosts)
}

fn normalize_hosts(hosts: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for h in hosts {
        let h = h.trim().to_ascii_lowercase();
        if !h.is_empty() && !out.contains(&h) {
            out.push(h);
        }
    }
    out
}

/// D5: `^[a-z0-9.-]+\.[a-z]{2,}$`.
pub fn is_valid_host(host: &str) -> bool {
    let Some((head, tld)) = host.rsplit_once('.') else {
        return false;
    };
    !head.is_empty()
        && head
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'.' || b == b'-')
        && tld.len() >= 2
        && tld.bytes().all(|b| b.is_ascii_lowercase())
}

/// How documents coexist with Claude Code's own artifacts. Defaults to
/// [`ClaudeArtifactsMode::PreferDocuments`]; unknown values read as default.
pub fn claude_artifacts_mode(db: &Database) -> ClaudeArtifactsMode {
    match db.get_app_setting(CLAUDE_ARTIFACTS_MODE_KEY) {
        Ok(Some(v)) => ClaudeArtifactsMode::parse(&v).unwrap_or_default(),
        _ => ClaudeArtifactsMode::default(),
    }
}

pub fn set_claude_artifacts_mode(
    db: &Database,
    mode: ClaudeArtifactsMode,
) -> Result<(), DocumentError> {
    db.set_app_setting(CLAUDE_ARTIFACTS_MODE_KEY, mode.as_str())?;
    Ok(())
}

/// Everything the Settings → Agents → Documents section shows, in one read.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct DocumentsSettingsView {
    /// The user's toggle (see [`documents_switched_on`]).
    pub enabled: bool,
    /// False where documents cannot run (D18); the toggle is then disabled.
    pub available: bool,
    pub unavailable_reason: Option<DocumentsUnavailableReason>,
    pub cdn_allowlist: Vec<String>,
    pub default_cdn_allowlist: Vec<String>,
    pub claude_artifacts_mode: ClaudeArtifactsMode,
}

pub fn settings_view(db: &Database) -> DocumentsSettingsView {
    DocumentsSettingsView {
        enabled: documents_switched_on(db),
        available: available(),
        unavailable_reason: unavailable_reason(),
        cdn_allowlist: cdn_allowlist(db),
        default_cdn_allowlist: default_cdn_allowlist(),
        claude_artifacts_mode: claude_artifacts_mode(db),
    }
}

/// Whether Claudette should set `CLAUDE_CODE_ARTIFACT=1` for Claude Code.
///
/// `false` only when documents are enabled **and** the mode is
/// [`ClaudeArtifactsMode::ArtifactsOff`]. With documents off or unavailable
/// the stored mode is ignored, so the environment is exactly what it was
/// before documents existed.
pub fn claude_artifact_opt_in(db: &Database) -> bool {
    !(documents_enabled(db) && claude_artifacts_mode(db) == ClaudeArtifactsMode::ArtifactsOff)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_when_absent() {
        let db = Database::open_in_memory().unwrap();
        assert!(documents_switched_on(&db));
        assert_eq!(cdn_allowlist(&db), default_cdn_allowlist());
        assert_eq!(
            claude_artifacts_mode(&db),
            ClaudeArtifactsMode::PreferDocuments
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn enabled_only_false_turns_off() {
        let db = Database::open_in_memory().unwrap();
        set_documents_enabled(&db, false).unwrap();
        assert!(!documents_enabled(&db));
        db.set_app_setting(ENABLED_KEY, "0").unwrap();
        assert!(documents_enabled(&db));
    }

    #[cfg(not(windows))]
    #[test]
    fn runtime_unavailable_overrides_the_toggle() {
        let db = Database::open_in_memory().unwrap();
        assert!(available());
        assert!(documents_enabled(&db));
        mark_unavailable(DocumentsUnavailableReason::WebviewHardening);
        assert!(!available());
        assert_eq!(
            unavailable_reason(),
            Some(DocumentsUnavailableReason::WebviewHardening)
        );
        assert!(!documents_enabled(&db));
        assert!(documents_switched_on(&db), "the toggle itself is untouched");
        assert_eq!(
            serde_json::to_value(unavailable_reason()).unwrap(),
            serde_json::json!("webview_hardening")
        );
    }

    #[cfg(windows)]
    #[test]
    fn unavailable_on_windows() {
        let db = Database::open_in_memory().unwrap();
        assert!(!available());
        assert_eq!(
            unavailable_reason(),
            Some(DocumentsUnavailableReason::Platform)
        );
        assert!(documents_switched_on(&db));
        assert!(!documents_enabled(&db));
    }

    #[test]
    fn host_rule_matches_d5() {
        for ok in ["cdn.jsdelivr.net", "a-b.c0.io", "x.co"] {
            assert!(is_valid_host(ok), "{ok}");
        }
        for bad in [
            "localhost",
            "CDN.example.com",
            "https://cdn.example.com",
            "cdn.example.com/x",
            "cdn.example.c",
            "cdn.example.c0m",
            "*.example.com",
            ".com",
            "cdn.example.com:443",
        ] {
            assert!(!is_valid_host(bad), "{bad}");
        }
    }

    #[test]
    fn set_allowlist_normalizes_and_rejects_invalid() {
        let db = Database::open_in_memory().unwrap();
        let stored = set_cdn_allowlist(
            &db,
            &[" Unpkg.com ".into(), "unpkg.com".into(), "esm.sh".into()],
        )
        .unwrap();
        assert_eq!(stored, vec!["unpkg.com", "esm.sh"]);
        assert_eq!(cdn_allowlist(&db), stored);

        let err = set_cdn_allowlist(&db, &["esm.sh".into(), "not a host".into()]).unwrap_err();
        assert_eq!(err.code(), "invalid");
        assert_eq!(cdn_allowlist(&db), stored, "nothing saved on rejection");

        set_cdn_allowlist(&db, &[]).unwrap();
        assert!(cdn_allowlist(&db).is_empty(), "empty list is honoured");
        reset_cdn_allowlist(&db).unwrap();
        assert_eq!(cdn_allowlist(&db), default_cdn_allowlist());
    }

    #[test]
    fn unknown_mode_reads_default() {
        let db = Database::open_in_memory().unwrap();
        set_claude_artifacts_mode(&db, ClaudeArtifactsMode::ArtifactsOff).unwrap();
        assert_eq!(
            claude_artifacts_mode(&db),
            ClaudeArtifactsMode::ArtifactsOff
        );
        db.set_app_setting(CLAUDE_ARTIFACTS_MODE_KEY, "bogus")
            .unwrap();
        assert_eq!(
            claude_artifacts_mode(&db),
            ClaudeArtifactsMode::PreferDocuments
        );
    }

    #[test]
    fn settings_view_reads_each_setting_and_an_invalid_save_changes_nothing() {
        let db = Database::open_in_memory().unwrap();
        let v = settings_view(&db);
        assert!(v.enabled);
        assert_eq!(v.cdn_allowlist, default_cdn_allowlist());
        assert_eq!(
            v.claude_artifacts_mode,
            ClaudeArtifactsMode::PreferDocuments
        );
        set_documents_enabled(&db, false).unwrap();
        set_cdn_allowlist(&db, &["https://x.example.com".to_string()]).unwrap_err();
        set_cdn_allowlist(&db, &["Cdn.Example.com".to_string()]).unwrap();
        set_claude_artifacts_mode(&db, ClaudeArtifactsMode::AgentChooses).unwrap();
        let v = settings_view(&db);
        assert!(
            !v.enabled,
            "the toggle shows the stored switch, not availability"
        );
        assert_eq!(v.cdn_allowlist, vec!["cdn.example.com".to_string()]);
        assert_eq!(v.default_cdn_allowlist, default_cdn_allowlist());
        assert_eq!(v.claude_artifacts_mode, ClaudeArtifactsMode::AgentChooses);
        let json = serde_json::to_value(&v).unwrap();
        assert_eq!(json["claude_artifacts_mode"], "agent_chooses");
    }

    #[cfg(not(windows))]
    #[test]
    fn artifact_opt_in_follows_mode_only_while_documents_are_enabled() {
        let db = Database::open_in_memory().unwrap();
        for (mode, expected) in [
            (ClaudeArtifactsMode::PreferDocuments, true),
            (ClaudeArtifactsMode::AgentChooses, true),
            (ClaudeArtifactsMode::ArtifactsOff, false),
        ] {
            set_claude_artifacts_mode(&db, mode).unwrap();
            assert_eq!(claude_artifact_opt_in(&db), expected, "{mode:?}");
        }
        // Documents off: the stored mode no longer matters.
        set_documents_enabled(&db, false).unwrap();
        assert!(claude_artifact_opt_in(&db));
        // Documents unavailable: same.
        set_documents_enabled(&db, true).unwrap();
        mark_unavailable(DocumentsUnavailableReason::WebviewHardening);
        assert!(claude_artifact_opt_in(&db));
    }

    /// Every spawn site must read the stored mode. A hard-coded `true` would
    /// silently ignore `artifacts_off` there.
    #[test]
    fn spawn_sites_derive_claude_artifact_opt_in_from_settings() {
        for (name, src) in [
            (
                "send.rs",
                include_str!("../../src-tauri/src/commands/chat/send.rs"),
            ),
            (
                "remote_control.rs",
                include_str!("../../src-tauri/src/commands/chat/remote_control.rs"),
            ),
            (
                "handler.rs",
                include_str!("../../src-server/src/handler.rs"),
            ),
        ] {
            assert!(
                src.contains("documents::settings::claude_artifact_opt_in("),
                "{name} must compute claude_artifact_opt_in from settings"
            );
            assert!(
                !src.contains("claude_artifact_opt_in: true"),
                "{name} hard-codes claude_artifact_opt_in"
            );
        }
    }
}
