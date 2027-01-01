//! Which Claude models carry an access-program badge for a signed-in account.
//!
//! Anthropic's verification programs (the Cyber Verification Program is the
//! first) change what a model will do for an account without changing the
//! model id, so "Opus 5.6" alone doesn't say which one a chat gets. Claude
//! Code shows the badge in its startup header and `/access`, but neither
//! exists headless, and `claude auth status`, the `initialize` reply and the
//! statusline JSON don't carry it. This reads the same source the header
//! does: Claude Code's bootstrap endpoint, with the Claude Code login.
//!
//! The badge text is Anthropic's and is shown as it comes: no tier or model
//! is hard-coded here. The endpoint is undocumented, so every failure means
//! "unknown", never "no access". Results are kept per account in
//! `app_settings` and reused for a day, so showing a badge needs neither the
//! network nor the keychain.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;

use super::anthropic_oauth::{
    ANTHROPIC_BETA, claude_code_user_agent, http_client, now_millis, read_credentials,
    unexpired_access_token,
};
use crate::db::Database;

/// The endpoint only reports badges when it is told which client asks and for
/// a model; the model does not narrow the list it returns.
const BOOTSTRAP_URL: &str = "https://api.anthropic.com/api/claude_cli/bootstrap\
     ?entrypoint=cli&model=claude-opus-5-6&program_badges=1";

const SETTING_PREFIX: &str = "claude_model_access:";
const SYSTEM_LOGIN: &str = "system";

/// How long a successful read is reused.
const FRESH_MS: u64 = 24 * 60 * 60 * 1000;
/// How long to wait after a failed read before trying again unasked.
const RETRY_MS: u64 = 5 * 60 * 1000;

/// When to ask Anthropic rather than answer from the stored result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccessRefresh {
    /// Never: no network, no keychain.
    Never,
    /// When the stored result is missing, over a day old, or for another
    /// signed-in user.
    IfStale,
    /// Always (the Refresh button).
    Force,
}

/// What is known about one account's badges.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ClaudeModelAccess {
    /// Concrete model id to Anthropic's badge text, badged models only.
    pub badges: BTreeMap<String, String>,
    /// When `badges` was read, Unix ms. `None`: unknown, so an empty
    /// `badges` says nothing about the account.
    pub checked_at_ms: Option<u64>,
    /// Why the latest read failed or was skipped, when it was.
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredAccess {
    /// Fingerprint of the signed-in user the badges belong to.
    identity: String,
    badges: BTreeMap<String, String>,
    checked_at_ms: u64,
}

/// Held across a read so callers that arrive together share it; remembers
/// recent failures per setting key.
static READS: LazyLock<Mutex<HashMap<String, (u64, String)>>> = LazyLock::new(Mutex::default);

/// Badges for `account_id` (`None`: the system login).
pub async fn get_model_access(
    db_path: &Path,
    account_id: Option<&str>,
    refresh: AccessRefresh,
) -> Result<ClaudeModelAccess, String> {
    let config_dir = match account_id {
        Some(id) => Some(crate::claude_accounts::account_config_dir(id)?),
        None => std::env::var_os("CLAUDE_CONFIG_DIR")
            .filter(|dir| !dir.is_empty())
            .map(PathBuf::from),
    };
    access_for_login(db_path, account_id, config_dir, refresh).await
}

/// [`get_model_access`] for the login kept in `config_dir`.
async fn access_for_login(
    db_path: &Path,
    account_id: Option<&str>,
    config_dir: Option<PathBuf>,
    refresh: AccessRefresh,
) -> Result<ClaudeModelAccess, String> {
    let blocker = crate::agent::model_aliases::anthropic_login_blocker(
        config_dir.as_deref(),
        account_id.is_some(),
    );
    if let Some(key) = blocker {
        return Ok(ClaudeModelAccess {
            error: Some(format!(
                "Claude Code is set to use {key} instead of a Claude login."
            )),
            ..Default::default()
        });
    }
    let read = async || {
        let token = unexpired_access_token(&read_credentials(config_dir.as_deref()).await?)?;
        fetch_badges(BOOTSTRAP_URL, &token).await
    };
    access_with(
        db_path,
        &setting_key(account_id),
        &identity(config_dir.as_deref()),
        refresh,
        read,
    )
    .await
}

/// [`get_model_access`] with the read passed in, so the caching rules can be
/// tested without a login or a network.
async fn access_with(
    db_path: &Path,
    key: &str,
    identity: &str,
    refresh: AccessRefresh,
    read: impl AsyncFnOnce() -> Result<BTreeMap<String, String>, String>,
) -> Result<ClaudeModelAccess, String> {
    let settled = |stored: &Option<StoredAccess>| {
        refresh == AccessRefresh::Never
            || (refresh == AccessRefresh::IfStale
                && stored
                    .as_ref()
                    .is_some_and(|s| now_millis().saturating_sub(s.checked_at_ms) < FRESH_MS))
    };
    let stored = load(db_path, key, identity)?;
    if settled(&stored) {
        return Ok(report(stored, None));
    }
    let mut failures = READS.lock().await;
    // Another caller may have read it while this one waited.
    let stored = load(db_path, key, identity)?;
    if settled(&stored) {
        return Ok(report(stored, None));
    }
    let attempt = format!("{key}|{identity}");
    if refresh == AccessRefresh::IfStale
        && let Some((at, error)) = failures.get(&attempt)
        && now_millis().saturating_sub(*at) < RETRY_MS
    {
        return Ok(report(stored, Some(error.clone())));
    }
    match read().await {
        Ok(badges) => {
            failures.remove(&attempt);
            let fresh = StoredAccess {
                identity: identity.to_string(),
                badges,
                checked_at_ms: now_millis(),
            };
            save(db_path, key, &fresh)?;
            Ok(report(Some(fresh), None))
        }
        Err(error) => {
            failures.insert(attempt, (now_millis(), error.clone()));
            Ok(report(stored, Some(error)))
        }
    }
}

/// Drop what is stored for a removed account.
pub fn forget_account(db: &Database, account_id: &str) -> Result<(), rusqlite::Error> {
    db.delete_app_setting(&setting_key(Some(account_id)))
}

fn setting_key(account_id: Option<&str>) -> String {
    format!("{SETTING_PREFIX}{}", account_id.unwrap_or(SYSTEM_LOGIN))
}

fn report(stored: Option<StoredAccess>, error: Option<String>) -> ClaudeModelAccess {
    match stored {
        Some(s) => ClaudeModelAccess {
            badges: s.badges,
            checked_at_ms: Some(s.checked_at_ms),
            error,
        },
        None => ClaudeModelAccess {
            error,
            ..Default::default()
        },
    }
}

/// The stored result, unless it belongs to a different signed-in user or an
/// older build wrote something this one can't read.
fn load(db_path: &Path, key: &str, identity: &str) -> Result<Option<StoredAccess>, String> {
    let db = Database::open(db_path).map_err(|e| e.to_string())?;
    let raw = db.get_app_setting(key).map_err(|e| e.to_string())?;
    Ok(raw
        .and_then(|json| serde_json::from_str::<StoredAccess>(&json).ok())
        .filter(|stored| stored.identity == identity))
}

fn save(db_path: &Path, key: &str, access: &StoredAccess) -> Result<(), String> {
    let json = serde_json::to_string(access).map_err(|e| e.to_string())?;
    Database::open(db_path)
        .and_then(|db| db.set_app_setting(key, &json))
        .map_err(|e| e.to_string())
}

/// A fingerprint of who is signed in, from the profile Claude Code keeps in
/// `.claude.json`, so signing in as someone else drops the old badges. Hashed:
/// the database has no use for the ids themselves.
fn identity(config_dir: Option<&Path>) -> String {
    let path = match config_dir {
        Some(dir) => Some(dir.join(".claude.json")),
        None => dirs::home_dir().map(|home| home.join(".claude.json")),
    };
    path.and_then(|path| std::fs::read_to_string(path).ok())
        .map(|json| identity_of(&json))
        .unwrap_or_default()
}

fn identity_of(claude_json: &str) -> String {
    let Ok(root) = serde_json::from_str::<serde_json::Value>(claude_json) else {
        return String::new();
    };
    let field = |name: &str| root["oauthAccount"][name].as_str().unwrap_or_default();
    let (account, org) = (field("accountUuid"), field("organizationUuid"));
    if account.is_empty() && org.is_empty() {
        return String::new();
    }
    hex::encode(&Sha256::digest(format!("{account}|{org}"))[..8])
}

async fn fetch_badges(url: &str, access_token: &str) -> Result<BTreeMap<String, String>, String> {
    let response = http_client()
        .get(url)
        .header("Authorization", format!("Bearer {access_token}"))
        .header("anthropic-beta", ANTHROPIC_BETA)
        .header("User-Agent", claude_code_user_agent())
        .timeout(std::time::Duration::from_secs(10))
        .send()
        .await
        .map_err(|e| format!("Couldn't reach Anthropic: {}", e.without_url()))?;
    // The body is left out of the error: it can describe the account.
    if !response.status().is_success() {
        return Err(format!("Anthropic answered {}", response.status()));
    }
    let body: serde_json::Value = response
        .json()
        .await
        .map_err(|_| "Anthropic's answer was not valid JSON".to_string())?;
    badges_from_bootstrap(&body)
}

fn badges_from_bootstrap(body: &serde_json::Value) -> Result<BTreeMap<String, String>, String> {
    // Missing is not empty: without the list nothing was said about access.
    let models = body["program_badge_models"]
        .as_array()
        .filter(|models| !models.is_empty())
        .ok_or("Anthropic didn't report access programs for this account")?;
    Ok(models
        .iter()
        .filter_map(|model| {
            let id = model["id"].as_str()?.trim();
            let badge = model["program_badge"]["message"].as_str()?.trim();
            (!id.is_empty() && !badge.is_empty()).then(|| (id.to_string(), badge.to_string()))
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::anthropic_oauth::tests::fake_usage_api;
    use serde_json::json;

    fn badges(text: &str) -> BTreeMap<String, String> {
        BTreeMap::from([("claude-opus-5-6".to_string(), text.to_string())])
    }

    fn temp_db() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("test.db");
        Database::open(&path).unwrap();
        (dir, path)
    }

    async fn get(
        db: &Path,
        key: &str,
        who: &str,
        refresh: AccessRefresh,
        answer: Result<BTreeMap<String, String>, &str>,
    ) -> (ClaudeModelAccess, bool) {
        let mut asked = false;
        let access = access_with(db, key, who, refresh, async || {
            asked = true;
            answer.map_err(str::to_string)
        })
        .await
        .unwrap();
        (access, asked)
    }

    /// The live shape, trimmed. Fable is listed without a badge.
    #[test]
    fn reads_badged_models_only() {
        let body = json!({"program_badge_models": [
            {"id": "claude-fable-5-2", "section": "main"},
            {"id": "claude-opus-5-6", "section": "main",
             "program_badge": {"message": "CVP: Defense Access", "variant": "neutral"}},
            {"id": "claude-sonnet-5-6", "program_badge": null},
        ]});
        assert_eq!(
            badges_from_bootstrap(&body).unwrap(),
            badges("CVP: Defense Access")
        );
        // Listed models with no badge is an answer: none are badged.
        let none = json!({"program_badge_models": [{"id": "claude-opus-5-6"}]});
        assert!(badges_from_bootstrap(&none).unwrap().is_empty());
    }

    #[test]
    fn a_missing_list_is_unknown_not_unbadged() {
        for body in [
            json!({}),
            json!({"program_badge_models": null}),
            json!({"program_badge_models": []}),
        ] {
            assert!(badges_from_bootstrap(&body).is_err(), "{body}");
        }
    }

    #[tokio::test]
    async fn stored_result_is_reused_for_a_day() {
        let (_dir, db) = temp_db();
        let key = "claude_model_access:reuse";
        let (first, asked) = get(&db, key, "a", AccessRefresh::IfStale, Ok(badges("Tier 1"))).await;
        assert!(asked && first.checked_at_ms.is_some());
        let (again, asked) = get(&db, key, "a", AccessRefresh::IfStale, Ok(badges("Tier 2"))).await;
        assert!(!asked);
        assert_eq!(again, first);
        let (forced, asked) = get(&db, key, "a", AccessRefresh::Force, Ok(badges("Tier 2"))).await;
        assert!(asked);
        assert_eq!(forced.badges, badges("Tier 2"));

        let old = StoredAccess {
            identity: "a".into(),
            badges: badges("Tier 2"),
            checked_at_ms: now_millis() - FRESH_MS,
        };
        save(&db, key, &old).unwrap();
        let (_, asked) = get(&db, key, "a", AccessRefresh::IfStale, Ok(badges("x"))).await;
        assert!(asked);
    }

    #[tokio::test]
    async fn never_only_reads_what_is_stored() {
        let (_dir, db) = temp_db();
        let key = "claude_model_access:never";
        let (access, asked) = get(&db, key, "a", AccessRefresh::Never, Ok(badges("x"))).await;
        assert!(!asked);
        assert_eq!(access, ClaudeModelAccess::default());
    }

    #[tokio::test]
    async fn another_user_does_not_inherit_badges() {
        let (_dir, db) = temp_db();
        let key = "claude_model_access:identity";
        get(&db, key, "a", AccessRefresh::Force, Ok(badges("Tier 1"))).await;
        let (other, _) = get(&db, key, "b", AccessRefresh::Never, Ok(badges("x"))).await;
        assert_eq!(other, ClaudeModelAccess::default());
    }

    #[tokio::test]
    async fn a_failure_keeps_the_last_badges_and_backs_off() {
        let (_dir, db) = temp_db();
        let key = "claude_model_access:failure";
        get(&db, key, "a", AccessRefresh::Force, Ok(badges("Tier 1"))).await;
        let (kept, _) = get(&db, key, "a", AccessRefresh::Force, Err("expired")).await;
        assert_eq!(kept.badges, badges("Tier 1"));
        assert_eq!(kept.error.as_deref(), Some("expired"));

        // Nothing stored: unknown, and not asked again straight away.
        let key = "claude_model_access:failure2";
        let (unknown, asked) = get(&db, key, "a", AccessRefresh::IfStale, Err("down")).await;
        assert!(asked);
        assert_eq!(unknown.checked_at_ms, None);
        let (again, asked) = get(&db, key, "a", AccessRefresh::IfStale, Ok(badges("x"))).await;
        assert!(!asked);
        assert_eq!(again.error.as_deref(), Some("down"));
        let (forced, asked) = get(&db, key, "a", AccessRefresh::Force, Ok(badges("x"))).await;
        assert!(asked && forced.error.is_none());
    }

    #[tokio::test]
    async fn asks_anthropic_with_the_claude_login() {
        let (url, served) = fake_usage_api(
            "200 OK",
            r#"{"program_badge_models": [
                {"id": "claude-opus-5-6", "program_badge": {"message": "Tier 1"}}]}"#,
        )
        .await;
        assert_eq!(fetch_badges(&url, "tok").await.unwrap(), badges("Tier 1"));
        let request = served.await.unwrap().to_ascii_lowercase();
        assert!(request.contains("authorization: bearer tok"), "{request}");
        assert!(request.contains("user-agent: claude-code/"), "{request}");
    }

    #[tokio::test]
    async fn a_failed_answer_is_an_error_without_its_body() {
        let (url, _served) = fake_usage_api("403 Forbidden", r#"{"email":"a@b.c"}"#).await;
        let err = fetch_badges(&url, "tok").await.unwrap_err();
        assert!(err.contains("403") && !err.contains("a@b.c"), "{err}");

        let (url, _served) = fake_usage_api("200 OK", "<html>").await;
        let err = fetch_badges(&url, "tok").await.unwrap_err();
        assert!(err.contains("not valid JSON"), "{err}");

        // A port that was just closed.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let err = fetch_badges(&format!("http://{address}/"), "tok")
            .await
            .unwrap_err();
        assert!(err.contains("Couldn't reach Anthropic"), "{err}");
        assert!(!err.contains(&address.to_string()), "{err}");
    }

    /// Without a Claude login in use, stored badges would be about the wrong
    /// credential, so access is unknown and nothing is asked.
    #[tokio::test]
    async fn a_login_that_is_not_used_reports_unknown() {
        let (_dir, db) = temp_db();
        let config = tempfile::tempdir().unwrap();
        std::fs::write(
            config.path().join("settings.json"),
            r#"{"env":{"CLAUDE_CODE_USE_BEDROCK":"1"}}"#,
        )
        .unwrap();
        get(
            &db,
            &setting_key(Some("acct")),
            &identity(Some(config.path())),
            AccessRefresh::Force,
            Ok(badges("Tier 1")),
        )
        .await;

        let access = access_for_login(
            &db,
            Some("acct"),
            Some(config.path().to_path_buf()),
            AccessRefresh::Force,
        )
        .await
        .unwrap();
        assert!(access.badges.is_empty());
        assert_eq!(access.checked_at_ms, None);
        let error = access.error.unwrap();
        assert!(error.contains("CLAUDE_CODE_USE_BEDROCK"), "{error}");
    }

    #[tokio::test]
    async fn removing_an_account_forgets_only_its_badges() {
        let (_dir, db) = temp_db();
        let (one, two) = (setting_key(Some("one")), setting_key(Some("two")));
        for key in [&one, &two] {
            get(&db, key, "a", AccessRefresh::Force, Ok(badges("Tier 1"))).await;
        }
        forget_account(&Database::open(&db).unwrap(), "one").unwrap();
        assert!(load(&db, &one, "a").unwrap().is_none());
        assert!(load(&db, &two, "a").unwrap().is_some());
    }

    #[test]
    fn identity_is_read_from_the_config_dir() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(identity(Some(dir.path())), "", "never signed in");
        let profile = r#"{"oauthAccount":{"accountUuid":"one","organizationUuid":"org"}}"#;
        std::fs::write(dir.path().join(".claude.json"), profile).unwrap();
        assert_eq!(identity(Some(dir.path())), identity_of(profile));
        assert_ne!(identity_of(profile), "");
    }

    #[test]
    fn identity_follows_the_signed_in_user() {
        let profile = |account: &str| {
            json!({"oauthAccount": {"accountUuid": account, "organizationUuid": "org"}}).to_string()
        };
        assert_eq!(identity_of(&profile("one")), identity_of(&profile("one")));
        assert_ne!(identity_of(&profile("one")), identity_of(&profile("two")));
        assert!(!identity_of(&profile("one")).contains("one"));
        assert_eq!(identity_of("{}"), "");
        assert_eq!(identity_of("not json"), "");
    }
}
