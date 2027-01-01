use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, State};
use tauri_plugin_updater::{Update, UpdaterExt};
use url::Url;

use crate::boot_probation;
use crate::quit_guard::Consent;
use crate::state::AppState;

const STABLE_URL: &str =
    "https://github.com/utensils/claudette/releases/latest/download/latest.json";
const NIGHTLY_URL: &str =
    "https://github.com/utensils/claudette/releases/download/nightly/latest.json";

const GITHUB_RELEASES_API: &str =
    "https://api.github.com/repos/utensils/claudette/releases?per_page=10";
const NIGHTLY_CANDIDATE_LIMIT: usize = 3;
const USER_AGENT: &str = concat!("claudette-updater/", env!("CARGO_PKG_VERSION"));
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(8);

/// Subset of [`tauri_plugin_updater::Update`] that we expose across the IPC boundary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UpdateInfo {
    pub version: String,
    pub current_version: String,
    pub body: Option<String>,
    pub date: Option<String>,
}

impl UpdateInfo {
    fn of(update: &Update) -> Self {
        Self {
            version: update.version.clone(),
            current_version: update.current_version.clone(),
            body: update.body.clone(),
            date: update.date.map(|d| d.to_string()),
        }
    }
}

fn endpoint_for(channel: &str) -> &'static str {
    match channel {
        "stable" => STABLE_URL,
        "nightly" => NIGHTLY_URL,
        other => {
            tracing::warn!(target: "claudette::updater", channel = %other, "unknown channel — falling back to stable");
            STABLE_URL
        }
    }
}

fn http_client() -> &'static reqwest::Client {
    static CLIENT: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    CLIENT.get_or_init(reqwest::Client::new)
}

/// Subset of the GitHub Releases API payload we filter on.
#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    published_at: Option<String>,
}

/// Parse a GitHub Releases API response and return the top `limit` candidate
/// `latest.json` URLs for the nightly channel, newest first. Pure function so
/// the filtering/sorting logic is unit-testable without HTTP.
fn nightly_candidate_urls_from_json(body: &str, limit: usize) -> Vec<Url> {
    if limit == 0 {
        return Vec::new();
    }
    let releases: Vec<GhRelease> = match serde_json::from_str(body) {
        Ok(v) => v,
        Err(_) => return Vec::new(),
    };

    let mut filtered: Vec<GhRelease> = releases
        .into_iter()
        .filter(|r| {
            !r.draft
                && r.prerelease
                && r.tag_name != "nightly-staging"
                && (r.tag_name == "nightly" || r.tag_name.starts_with("nightly-"))
        })
        .collect();

    // Newest first. ISO-8601 Z-suffixed timestamps sort correctly as strings.
    // Releases with no published_at sort last (treated as oldest).
    filtered.sort_by(|a, b| b.published_at.cmp(&a.published_at));

    let mut urls: Vec<Url> = Vec::new();
    for r in filtered {
        let raw = format!(
            "https://github.com/utensils/claudette/releases/download/{}/latest.json",
            r.tag_name
        );
        if let Ok(url) = Url::parse(&raw)
            && !urls.contains(&url)
        {
            urls.push(url);
            if urls.len() >= limit {
                break;
            }
        }
    }
    urls
}

/// Discover nightly `latest.json` candidate URLs by querying the GitHub
/// Releases API. Always returns a (possibly empty) vec; transport, HTTP,
/// or parse failures are logged and downgrade to "no candidates," letting
/// the caller fall back to the static [`NIGHTLY_URL`].
async fn discover_nightly_endpoints() -> Vec<Url> {
    let resp = match http_client()
        .get(GITHUB_RELEASES_API)
        .header("User-Agent", USER_AGENT)
        .header("Accept", "application/vnd.github+json")
        .timeout(DISCOVERY_TIMEOUT)
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            tracing::warn!(
                target: "claudette::updater",
                error = %e,
                "nightly discovery request failed — falling back to static URL"
            );
            return Vec::new();
        }
    };

    let status = resp.status();
    if !status.is_success() {
        tracing::warn!(
            target: "claudette::updater",
            status = %status,
            "nightly discovery returned non-success HTTP status — falling back to static URL"
        );
        return Vec::new();
    }

    let body = match resp.text().await {
        Ok(b) => b,
        Err(e) => {
            tracing::warn!(
                target: "claudette::updater",
                error = %e,
                "nightly discovery body read failed — falling back to static URL"
            );
            return Vec::new();
        }
    };

    nightly_candidate_urls_from_json(&body, NIGHTLY_CANDIDATE_LIMIT)
}

/// Build the ordered endpoint list to feed to the Tauri updater plugin. The
/// plugin tries each in order and stops at the first one that fetches +
/// parses, so a broken `latest.json` from the most recent nightly silently
/// fails over to the previous one.
async fn endpoints_for(channel: &str) -> Result<Vec<Url>, String> {
    if channel == "nightly" {
        let mut endpoints = discover_nightly_endpoints().await;
        let static_fallback: Url = NIGHTLY_URL
            .parse()
            .map_err(|e: url::ParseError| e.to_string())?;
        if !endpoints.contains(&static_fallback) {
            endpoints.push(static_fallback);
        }
        return Ok(endpoints);
    }

    let url: Url = endpoint_for(channel)
        .parse()
        .map_err(|e: url::ParseError| e.to_string())?;
    Ok(vec![url])
}

/// Classifies an updater error: `Ok(())` means "downgrade to no update
/// available", `Err(...)` is a real transport/parse failure that should
/// bubble up to the UI.
///
/// `Error::ReleaseNotFound` covers two situations:
///   1. HTTP 404 on `latest.json` — the manifest does not exist (or is hidden
///      behind a draft release, as happens during an in-progress nightly build).
///   2. Any other non-success HTTP status (e.g. 5xx) where the response was
///      received but parsed nothing — the upstream plugin maps these to the
///      same variant.
///
/// Both are benign from the user's standpoint: their currently-installed build
/// is still working; the catalog is just temporarily uninformative. Surfacing a
/// red error banner for either is more alarming than the situation warrants.
/// True transport failures (DNS, TLS, connect) reach us as `Reqwest`/`Network`
/// variants and continue to error.
fn classify_check_error(err: tauri_plugin_updater::Error) -> Result<(), String> {
    match err {
        tauri_plugin_updater::Error::ReleaseNotFound => Ok(()),
        other => Err(other.to_string()),
    }
}

/// Check the configured channel's release feed for an update.
///
/// On success, the resulting [`tauri_plugin_updater::Update`] is stashed in
/// [`AppState::pending_update`] so that [`install_pending_update`] can hand it
/// off to the platform installer. The serializable [`UpdateInfo`] is returned
/// to JS so the UI can render the version banner.
#[tauri::command]
pub async fn check_for_updates_with_channel(
    app: AppHandle,
    state: State<'_, AppState>,
    channel: String,
) -> Result<Option<UpdateInfo>, String> {
    let endpoints = endpoints_for(&channel).await?;

    let result = app
        .updater_builder()
        .endpoints(endpoints)
        .map_err(|e| e.to_string())?
        .build()
        .map_err(|e| e.to_string())?
        .check()
        .await;

    let update = match result {
        Ok(u) => u,
        Err(e) => match classify_check_error(e) {
            Ok(()) => {
                tracing::info!(
                    target: "claudette::updater",
                    channel = %channel,
                    "release manifest unavailable — treating as no update available"
                );
                None
            }
            Err(msg) => return Err(msg),
        },
    };

    let found = update.as_ref().map(UpdateInfo::of);
    *state.pending_update.lock().await = update;
    let installed = state.installed_update.lock().unwrap().clone();
    Ok(offered(installed, found))
}

/// The update to name in the window. Once one is installed, the restart leads
/// to that one, and what was released since is found from there: the way back
/// that was kept is the one from the installed update.
fn offered(installed: Option<UpdateInfo>, found: Option<UpdateInfo>) -> Option<UpdateInfo> {
    installed.or(found)
}

/// How an install ended that did not restart the app.
#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum InstallOutcome {
    /// Changes in the window are not saved: the update waits.
    Held,
}

/// Download and install the pending update, then restart the app.
///
/// Emits `updater://progress` (u32, 0–100) as bytes arrive so the UI can drive
/// its progress bar. Returns an error if no update is pending.
///
/// `automatic` is for an update that installs by itself. It never does while
/// there are unsaved changes, also not when they are made during the download.
/// One that somebody asked for asks them first.
#[tauri::command]
pub async fn install_pending_update(
    app: AppHandle,
    state: State<'_, AppState>,
    automatic: Option<bool>,
) -> Result<InstallOutcome, String> {
    let mut install = Install {
        consent: Consent::new(automatic.unwrap_or(false)),
        app: &app,
        state: &state,
    };
    match advance(&mut install).await? {
        Next::Held => Ok(InstallOutcome::Held),
        // `AppHandle::restart` returns `!` (it ends the process), so it
        // satisfies the return type without an explicit value.
        Next::Restart => app.restart(),
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Next {
    Held,
    Restart,
}

/// What an install does, apart from the order it is done in.
trait InstallSteps {
    type Download;
    /// Whether nothing is lost, or somebody agreed to lose it.
    async fn may_go_on(&mut self) -> bool;
    /// Installed before, and then held.
    fn is_installed(&self) -> bool;
    async fn download(&mut self) -> Result<Self::Download, String>;
    async fn put_back(&mut self, download: Self::Download);
    /// On Windows the installer ends this process.
    fn install(&mut self, download: Self::Download) -> Result<(), String>;
}

/// Changes can be made at any time, so ask before each step that ends the app.
async fn advance(steps: &mut impl InstallSteps) -> Result<Next, String> {
    if !steps.may_go_on().await {
        return Ok(Next::Held);
    }
    if !steps.is_installed() {
        let download = steps.download().await?;
        if !steps.may_go_on().await {
            steps.put_back(download).await;
            return Ok(Next::Held);
        }
        steps.install(download)?;
        if !steps.may_go_on().await {
            return Ok(Next::Held);
        }
    }
    Ok(Next::Restart)
}

struct Install<'a> {
    consent: Consent,
    app: &'a AppHandle,
    state: &'a AppState,
}

impl InstallSteps for Install<'_> {
    type Download = (Update, Vec<u8>);

    async fn may_go_on(&mut self) -> bool {
        self.consent.holds(self.app).await
    }

    fn is_installed(&self) -> bool {
        self.state.installed_update.lock().unwrap().is_some()
    }

    async fn download(&mut self) -> Result<Self::Download, String> {
        let update = self
            .state
            .pending_update
            .lock()
            .await
            .take()
            .ok_or_else(|| "No pending update".to_string())?;
        let bytes = back_up_and_download(self.app, &update).await?;
        Ok((update, bytes))
    }

    async fn put_back(&mut self, (update, _): Self::Download) {
        // Nothing was replaced, so the next launch has nothing to prove.
        let sentinel = boot_probation::sentinel_path(&claudette::path::data_dir());
        let _ = std::fs::remove_file(sentinel);
        // A check may have found a newer one meanwhile.
        let mut pending = self.state.pending_update.lock().await;
        pending.get_or_insert(update);
    }

    fn install(&mut self, (update, bytes): Self::Download) -> Result<(), String> {
        update.install(bytes).map_err(|e| e.to_string())?;
        *self.state.installed_update.lock().unwrap() = Some(UpdateInfo::of(&update));
        Ok(())
    }
}

/// Prepare the way back for the boot probation, and fetch the update.
async fn back_up_and_download(app: &AppHandle, update: &Update) -> Result<Vec<u8>, String> {
    let app_for_cb = app.clone();
    let mut total: u64 = 0;
    let mut downloaded: u64 = 0;

    // Emit a "preparing" pre-state before the rollback backup runs.
    // On macOS where the install is a 200-300 MB `.app` bundle, the
    // recursive copy can take several seconds — without this event the
    // UI sits silent between "Install update" being clicked and the
    // download progress bar starting to fill. Frontends that don't
    // listen for it simply see the existing `updater://progress`
    // sequence as before.
    //
    // The recursive copy is synchronous std::fs work and would block
    // the tokio worker handling this command for the full duration of
    // the backup — measurably bad on a 200-300 MB .app bundle.
    // `spawn_blocking` hands the work to the dedicated blocking pool
    // so other commands and event listeners stay responsive while the
    // backup is created.
    let _ = app.emit("updater://preparing", "backup");
    let data_dir = claudette::path::data_dir();
    let current_version = update.current_version.clone();
    let next_version = update.version.clone();
    let download_url = update.download_url.as_str().to_string();
    tokio::task::spawn_blocking(move || {
        boot_probation::prepare_for_update(
            &data_dir,
            &current_version,
            &next_version,
            &download_url,
        )
    })
    .await
    .map_err(|e| format!("boot probation prepare task panicked: {e}"))??;
    let _ = app.emit("updater://preparing", "downloading");

    update
        .download(
            move |chunk_len, content_len| {
                if let Some(c) = content_len {
                    total = c;
                }
                downloaded += chunk_len as u64;
                let pct = downloaded
                    .checked_mul(100)
                    .and_then(|v| v.checked_div(total))
                    .unwrap_or(0)
                    .min(100) as u32;
                let _ = app_for_cb.emit("updater://progress", pct);
            },
            || {},
        )
        .await
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An install that stops being allowed at the given question.
    struct Fake {
        refused_at: usize,
        installed: bool,
        log: Vec<&'static str>,
    }

    impl InstallSteps for Fake {
        type Download = ();
        async fn may_go_on(&mut self) -> bool {
            self.log.push("ask");
            self.log.iter().filter(|s| **s == "ask").count() != self.refused_at
        }
        fn is_installed(&self) -> bool {
            self.installed
        }
        async fn download(&mut self) -> Result<(), String> {
            self.log.push("download");
            Ok(())
        }
        async fn put_back(&mut self, _: ()) {
            self.log.push("put back");
        }
        fn install(&mut self, _: ()) -> Result<(), String> {
            self.log.push("install");
            self.installed = true;
            Ok(())
        }
    }

    #[tokio::test]
    async fn an_install_ends_where_it_is_not_allowed_to_go_on() {
        let run = async |refused_at, installed| {
            let mut fake = Fake {
                refused_at,
                installed,
                log: vec![],
            };
            let next = advance(&mut fake).await.unwrap();
            (next, fake.log.join(", "))
        };
        let held = |log: &str| (Next::Held, log.to_string());
        let restart = |log: &str| (Next::Restart, log.to_string());
        let all = "ask, download, ask, install, ask";
        assert_eq!(run(1, false).await, held("ask"));
        assert_eq!(run(2, false).await, held("ask, download, ask, put back"));
        assert_eq!(run(3, false).await, held(all));
        assert_eq!(run(0, false).await, restart(all));
        // Only the restart was left.
        assert_eq!(run(1, true).await, held("ask"));
        assert_eq!(run(0, true).await, restart("ask"));
    }

    #[test]
    fn an_installed_update_is_offered_before_a_newer_one() {
        let update = |version: &str| {
            Some(UpdateInfo {
                version: version.into(),
                current_version: "1".into(),
                body: None,
                date: None,
            })
        };
        assert_eq!(offered(None, update("3")), update("3"));
        assert_eq!(offered(update("2"), update("3")), update("2"));
        assert_eq!(offered(update("2"), None), update("2"));
        assert_eq!(offered(None, None), None);
    }

    #[test]
    fn release_not_found_is_treated_as_no_update() {
        let result = classify_check_error(tauri_plugin_updater::Error::ReleaseNotFound);
        assert!(matches!(result, Ok(())));
    }

    #[test]
    fn other_errors_bubble_up_as_strings() {
        // Pick any non-ReleaseNotFound variant the upstream enum exposes.
        let err = tauri_plugin_updater::Error::EmptyEndpoints;
        let expected = err.to_string();
        match classify_check_error(err) {
            Err(msg) => assert_eq!(msg, expected),
            Ok(_) => panic!("EmptyEndpoints should not be downgraded"),
        }
    }

    #[test]
    fn endpoint_for_known_channels() {
        assert_eq!(endpoint_for("stable"), STABLE_URL);
        assert_eq!(endpoint_for("nightly"), NIGHTLY_URL);
        // Unknown channels fall back to stable (and log a warning).
        assert_eq!(endpoint_for("garbage"), STABLE_URL);
    }

    fn release_json(
        tag: &str,
        draft: bool,
        prerelease: bool,
        published_at: Option<&str>,
    ) -> String {
        let pa = match published_at {
            Some(s) => format!("\"{s}\""),
            None => "null".to_string(),
        };
        format!(
            "{{\"tag_name\":\"{tag}\",\"draft\":{draft},\"prerelease\":{prerelease},\"published_at\":{pa}}}"
        )
    }

    fn url(tag: &str) -> Url {
        Url::parse(&format!(
            "https://github.com/utensils/claudette/releases/download/{tag}/latest.json"
        ))
        .unwrap()
    }

    #[test]
    fn parses_and_filters_top_three_nightlies() {
        let body = format!(
            "[{},{},{},{},{}]",
            release_json("v0.19.0", false, false, Some("2026-04-25T00:00:00Z")),
            release_json("nightly-staging", true, true, Some("2026-04-26T18:00:00Z")),
            release_json("nightly", false, true, Some("2026-04-26T15:00:00Z")),
            release_json(
                "nightly-2026-04-25",
                false,
                true,
                Some("2026-04-25T12:00:00Z")
            ),
            release_json(
                "nightly-2026-04-24",
                false,
                true,
                Some("2026-04-24T12:00:00Z")
            ),
        );
        let got = nightly_candidate_urls_from_json(&body, NIGHTLY_CANDIDATE_LIMIT);
        assert_eq!(
            got,
            vec![
                url("nightly"),
                url("nightly-2026-04-25"),
                url("nightly-2026-04-24"),
            ]
        );
    }

    #[test]
    fn excludes_drafts() {
        let body = format!(
            "[{}]",
            release_json("nightly", true, true, Some("2026-04-26T15:00:00Z"))
        );
        assert!(nightly_candidate_urls_from_json(&body, NIGHTLY_CANDIDATE_LIMIT).is_empty());
    }

    #[test]
    fn excludes_nightly_staging_even_when_published() {
        let body = format!(
            "[{}]",
            release_json("nightly-staging", false, true, Some("2026-04-26T15:00:00Z"))
        );
        assert!(nightly_candidate_urls_from_json(&body, NIGHTLY_CANDIDATE_LIMIT).is_empty());
    }

    #[test]
    fn excludes_non_prerelease() {
        let body = format!(
            "[{}]",
            release_json("nightly", false, false, Some("2026-04-26T15:00:00Z"))
        );
        assert!(nightly_candidate_urls_from_json(&body, NIGHTLY_CANDIDATE_LIMIT).is_empty());
    }

    #[test]
    fn malformed_json_returns_empty() {
        assert!(nightly_candidate_urls_from_json("not json", NIGHTLY_CANDIDATE_LIMIT).is_empty());
    }

    #[test]
    fn limit_zero_returns_empty() {
        let body = format!(
            "[{}]",
            release_json("nightly", false, true, Some("2026-04-26T15:00:00Z"))
        );
        assert!(nightly_candidate_urls_from_json(&body, 0).is_empty());
    }

    #[test]
    fn respects_limit() {
        let body = format!(
            "[{},{},{}]",
            release_json("nightly", false, true, Some("2026-04-26T15:00:00Z")),
            release_json(
                "nightly-2026-04-25",
                false,
                true,
                Some("2026-04-25T12:00:00Z")
            ),
            release_json(
                "nightly-2026-04-24",
                false,
                true,
                Some("2026-04-24T12:00:00Z")
            ),
        );
        let got = nightly_candidate_urls_from_json(&body, 1);
        assert_eq!(got, vec![url("nightly")]);
    }

    #[test]
    fn missing_published_at_sorts_last() {
        let body = format!(
            "[{},{}]",
            release_json("nightly-undated", false, true, None),
            release_json("nightly", false, true, Some("2026-04-26T15:00:00Z")),
        );
        let got = nightly_candidate_urls_from_json(&body, NIGHTLY_CANDIDATE_LIMIT);
        assert_eq!(got, vec![url("nightly"), url("nightly-undated")]);
    }
}
