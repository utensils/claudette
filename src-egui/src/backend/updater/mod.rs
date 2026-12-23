//! Signed update check and staging.
//!
//! - Check: the `update_channel` setting picks the endpoint (stable, or the
//!   newest nightlies then the static nightly manifest) and the version must
//!   be newer than this build's.
//! - Notify-only for previews: the standard platform keys name the final
//!   bundle, which must never be staged over a `claudette-egui` preview. It
//!   stages only an `<os>-<arch>-egui` entry; without one a newer version is
//!   just announced, with a link to GitHub Releases
//!   (`claudette-egui-preview-*` assets). Under the final binary name the
//!   standard keys count too (`manifest::candidates_for`).
//! - Download & stage: streamed with a size cap into a
//!   private `.part` file under `<data_dir>/updates/<version>/`, minisign
//!   and sha256 verified, then revealed for the user to install. A cached
//!   staged update is re-verified before it is offered. An installable copy
//!   can then be replaced with an explicit restart confirmation (`install`).
//!
//! Release builds check shortly after hydration and every 30 minutes, as
//! the desktop does outside dev builds; this module also drives the boot
//! probation stages from the first painted frame (`os::boot_probation`).

pub(crate) mod install;
pub mod manifest;
pub mod stage;
pub mod verify;

#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use super::{Command, Event, ToastKind, Worker};
use crate::os::boot_probation::{self, BootStage};
use crate::state::AppState;
use manifest::Offer;
use stage::StagedUpdate;

const USER_AGENT: &str = concat!("claudette-updater/", env!("CARGO_PKG_VERSION"));
const MANIFEST_TIMEOUT: Duration = Duration::from_secs(15);
const DISCOVERY_TIMEOUT: Duration = Duration::from_secs(8);
const CHECK_INTERVAL: Duration = Duration::from_secs(30 * 60);
/// The first automatic check waits this long after hydration.
const FIRST_CHECK_DELAY: Duration = Duration::from_secs(5);

#[derive(Debug, Clone)]
pub enum UpdaterCmd {
    Check {
        channel: String,
    },
    Download {
        offer: Box<Offer>,
    },
    Prepare(Box<StagedUpdate>),
    #[cfg(not(target_os = "macos"))]
    Apply(std::sync::Arc<install::Prepared>),
}

#[derive(Debug, Clone)]
pub enum UpdaterUpdate {
    /// `Ok(None)`: up to date.
    Checked {
        channel: String,
        result: Result<Option<(Offer, Option<StagedUpdate>)>, String>,
    },
    Progress {
        done: u64,
        total: Option<u64>,
    },
    Staged(Result<StagedUpdate, String>),
    Prepared(Result<std::sync::Arc<install::Prepared>, String>),
    #[cfg(not(target_os = "macos"))]
    Applied(Result<Box<install::Restart>, String>),
}

#[derive(Debug, Clone, Default)]
pub enum Phase {
    #[default]
    Idle,
    Checking,
    UpToDate,
    Available(Box<Offer>),
    Downloading {
        offer: Box<Offer>,
        done: u64,
        total: Option<u64>,
    },
    Staged(Box<StagedUpdate>),
    Waiting(Box<StagedUpdate>),
    Preparing {
        when_idle: bool,
    },
    /// `download`: the download / verification failed (else the check).
    Failed {
        error: String,
        download: bool,
    },
}

impl Phase {
    pub(crate) fn locks_channel(&self) -> bool {
        self.busy() && !matches!(self, Self::Checking)
    }

    fn busy(&self) -> bool {
        if matches!(self, Self::Preparing { .. } | Self::Waiting(_)) {
            return true;
        }
        matches!(self, Self::Checking | Self::Downloading { .. })
    }

    /// Download progress, 0-100.
    pub fn percent(&self) -> Option<u32> {
        match self {
            Self::Downloading { done, total, .. } => Some(match total {
                Some(t) if *t > 0 => ((done.saturating_mul(100)) / t).min(100) as u32,
                _ => 0,
            }),
            _ => None,
        }
    }

    /// The newer version on offer, staged or downloading.
    pub fn version(&self) -> Option<&str> {
        match self {
            Self::Available(o) | Self::Downloading { offer: o, .. } => Some(&o.version),
            Self::Waiting(st) => Some(&st.version),
            Self::Staged(st) => Some(&st.version),
            _ => None,
        }
    }
}

#[derive(Debug, Default)]
struct Boot {
    frames: u32,
    mounted: bool,
    done: bool,
}

#[derive(Debug, Default)]
pub struct UpdaterUi {
    pub phase: Phase,
    pub restart: Option<Box<install::Restart>>,
    /// The channel the last result is for.
    pub channel: Option<String>,
    /// The check in flight was started from Settings.
    manual: bool,
    /// The check in flight is the banner's "Try again": its failure stays
    /// on the banner.
    retrying: bool,
    /// The banner was dismissed this session.
    pub dismissed: bool,
    /// The banner's one-click install: `Some(when_idle)` until the download
    /// it started is verified and handed to the installer.
    pub intent: Option<bool>,
    /// A rollback report from the previous launch: `(title, message)`.
    pub report: Option<(String, String)>,
    boot: Boot,
    next_auto: Option<Instant>,
}

#[derive(Debug, Clone)]
pub enum UpdaterAction {
    Check,
    Download,
    /// Open the staging folder (never the artifact itself).
    Reveal,
    Install,
    InstallWhenIdle,
    CancelWaiting,
    /// Download if needed, verify, then install or queue for idle.
    InstallNow {
        when_idle: bool,
    },
    InstallConfirmed {
        version: String,
        when_idle: bool,
    },
    ViewRelease,
    Dismiss,
    DismissReport,
}

pub fn channel(s: &AppState) -> &'static str {
    match s.settings.get("update_channel").map(String::as_str) {
        Some("nightly") => "nightly",
        _ => "stable",
    }
}

fn start_check(s: &mut AppState, manual: bool) {
    if s.updater.phase.busy() {
        return;
    }
    // Keep a staged result visible through background re-checks.
    if manual || !matches!(s.updater.phase, Phase::Staged(_)) {
        s.updater.phase = Phase::Checking;
    }
    s.updater.manual = manual;
    let channel = channel(s).to_string();
    s.send(Command::Updater(UpdaterCmd::Check { channel }));
}

pub fn apply(s: &mut AppState, a: UpdaterAction) {
    match a {
        UpdaterAction::Check => {
            {
                s.updater.intent = None;
            }
            start_check(s, true)
        }
        UpdaterAction::Download => {
            let offer = match &s.updater.phase {
                // Notify-only: never download, send the user to the release.
                Phase::Available(o) if !o.stageable => {
                    let path = manifest::RELEASES_URL.to_string();
                    s.send(Command::OpenPath { path });
                    return;
                }
                Phase::Available(o) => o.clone(),
                Phase::Failed { download: true, .. } => {
                    // "Try again" re-checks first.
                    s.updater.dismissed = false;
                    start_check(s, true);
                    s.updater.retrying = true;
                    return;
                }
                _ => return,
            };
            s.updater.dismissed = false;
            s.updater.phase = Phase::Downloading {
                offer: offer.clone(),
                done: 0,
                total: None,
            };
            s.send(Command::Updater(UpdaterCmd::Download { offer }));
        }
        UpdaterAction::Install => install::confirm(s, false),
        UpdaterAction::InstallWhenIdle => install::confirm(s, true),
        UpdaterAction::CancelWaiting => install::cancel(s),
        UpdaterAction::InstallNow { when_idle } => install::now(s, when_idle),
        UpdaterAction::InstallConfirmed { version, when_idle } => {
            install::begin(s, &version, when_idle)
        }
        UpdaterAction::Reveal => {
            if let Phase::Staged(st) = &s.updater.phase {
                let path = st.dir.to_string_lossy().into_owned();
                s.send(Command::OpenPath { path });
            }
        }
        UpdaterAction::ViewRelease => {
            let path = match &s.updater.phase {
                Phase::Available(o) if !o.stageable => manifest::RELEASES_URL,
                _ => manifest::release_page(channel(s)),
            }
            .to_string();
            s.send(Command::OpenPath { path });
        }
        UpdaterAction::Dismiss => {
            s.updater.dismissed = true;
            {
                s.updater.intent = None;
            }
            if matches!(s.updater.phase, Phase::Failed { .. }) {
                s.updater.phase = Phase::Idle;
            }
        }
        UpdaterAction::DismissReport => s.updater.report = None,
    }
}

pub fn apply_update(s: &mut AppState, u: UpdaterUpdate) {
    let ui = &mut s.updater;
    match u {
        UpdaterUpdate::Prepared(result) => install::finish(s, result),
        #[cfg(not(target_os = "macos"))]
        UpdaterUpdate::Applied(result) => install::applied(s, result.map(|r| *r)),
        UpdaterUpdate::Checked { channel, result } => {
            if matches!(ui.phase, Phase::Preparing { .. } | Phase::Waiting(_)) {
                return;
            }
            let manual = std::mem::take(&mut ui.manual);
            let retrying = std::mem::take(&mut ui.retrying);
            ui.channel = Some(channel);
            if matches!(ui.phase, Phase::Downloading { .. }) {
                return;
            }
            ui.phase = match result {
                Ok(None) => Phase::UpToDate,
                Ok(Some((_, Some(staged)))) => Phase::Staged(Box::new(staged)),
                Ok(Some((offer, None))) => match &ui.phase {
                    Phase::Staged(st) if st.version == offer.version => return,
                    _ => Phase::Available(Box::new(offer)),
                },
                Err(_) if retrying => Phase::Failed {
                    error: crate::i18n::t("modals", "update_check_failed").to_string(),
                    download: true,
                },
                // Settings → General shows this failure in place.
                Err(error) if manual => Phase::Failed {
                    error,
                    download: false,
                },
                Err(error) => {
                    tracing::warn!(target: "claudette::updater", %error, "background update check failed");
                    match &ui.phase {
                        Phase::Checking => Phase::Idle,
                        other => other.clone(),
                    }
                }
            };
            if retrying {
                install::carry_on(s);
            }
        }
        UpdaterUpdate::Progress { done, total } => {
            if let Phase::Downloading {
                done: d, total: t, ..
            } = &mut ui.phase
            {
                *d = done;
                *t = total;
            }
        }
        UpdaterUpdate::Staged(Ok(staged)) => {
            s.toasts.push(
                ToastKind::Success,
                format!("Claudette v{} downloaded and verified.", staged.version),
            );
            ui.phase = Phase::Staged(Box::new(staged));
            install::carry_on(s);
        }
        UpdaterUpdate::Staged(Err(error)) => {
            ui.dismissed = false;
            ui.phase = Phase::Failed {
                error,
                download: true,
            };
        }
    }
}

/// Per painted frame: boot probation stages, then the automatic checks.
pub fn frame(ctx: &egui::Context, s: &mut AppState) {
    boot_frame(s);
    install::run_waiting(s);
    if s.hydrated && !s.updater.phase.busy() {
        // A channel switch re-checks against the new endpoint.
        if s.updater
            .channel
            .as_deref()
            .is_some_and(|c| c != channel(s))
        {
            s.updater.channel = None;
            s.updater.phase = Phase::Idle;
            {
                s.updater.intent = None;
            }
            start_check(s, false);
        }
    }
    if cfg!(debug_assertions) || !s.hydrated {
        return;
    }
    let now = Instant::now();
    let due = *s.updater.next_auto.get_or_insert(now + FIRST_CHECK_DELAY);
    if now >= due {
        s.updater.next_auto = Some(now + CHECK_INTERVAL);
        if !matches!(s.updater.phase, Phase::Staged(_)) {
            start_check(s, false);
        }
    } else {
        ctx.request_repaint_after(due - now);
    }
}

/// First frame: surface a rollback report. After a frame has painted, the
/// interface is up; once hydration succeeded the boot is healthy.
fn boot_frame(s: &mut AppState) {
    if s.updater.boot.done {
        return;
    }
    let data_dir = claudette::path::data_dir();
    if s.updater.boot.frames == 0 {
        s.updater.report = boot_probation::take_pending_report(&data_dir);
    }
    s.updater.boot.frames = s.updater.boot.frames.saturating_add(1);
    if s.updater.boot.frames < 2 {
        return;
    }
    let exe = std::env::current_exe().unwrap_or_default();
    let record = |stage, detail| {
        if let Err(e) = boot_probation::record_boot_stage(&data_dir, &exe, stage, detail) {
            tracing::warn!(target: "claudette::updater", error = %e, "could not record boot stage");
        }
    };
    if !s.updater.boot.mounted {
        s.updater.boot.mounted = true;
        record(BootStage::ReactMounted, None);
        if !s.hydrated {
            record(BootStage::InitialDataLoading, None);
        }
    }
    if !s.hydrated {
        return;
    }
    s.updater.boot.done = true;
    match &s.hydrate_error {
        Some(e) => record(BootStage::InitialDataFailed, Some(e.clone())),
        None => {
            if let Err(e) = boot_probation::acknowledge_boot(&data_dir, &exe) {
                tracing::warn!(target: "claudette::updater", error = %e, "could not clear boot probation");
            }
        }
    }
}

// ------------------------------------------------------------------ worker

pub async fn dispatch(w: &Worker, cmd: UpdaterCmd) {
    match cmd {
        #[cfg(not(target_os = "macos"))]
        UpdaterCmd::Apply(ready) => {
            let result = super::blocking(move || {
                std::sync::Arc::try_unwrap(ready)
                    .map_err(|_| "An update is already being processed.".to_string())
                    .and_then(install::apply)
                    .map(Box::new)
            })
            .await
            .map_err(|e| e.to_string())
            .and_then(|v| v);
            w.emitter
                .emit(Event::Updater(Box::new(UpdaterUpdate::Applied(result))));
        }
        UpdaterCmd::Prepare(st) => {
            let result = super::blocking(move || install::prepare(&st))
                .await
                .map_err(|e| e.to_string())
                .and_then(|v| v)
                .map(std::sync::Arc::new);
            w.emitter
                .emit(Event::Updater(Box::new(UpdaterUpdate::Prepared(result))));
        }
        UpdaterCmd::Check { channel } => {
            let data_dir = claudette::path::data_dir();
            let result = check(&channel).await.map(|offer| {
                offer.map(|o| {
                    let staged = stage::load_staged(&data_dir, &o, verify::UPDATER_PUBKEY);
                    (o, staged)
                })
            });
            w.emitter
                .emit(Event::Updater(Box::new(UpdaterUpdate::Checked {
                    channel,
                    result,
                })));
        }
        UpdaterCmd::Download { offer } => {
            let result = download(w, &offer, claudette::path::data_dir()).await;
            if let Err(e) = &result {
                tracing::warn!(target: "claudette::updater", error = %e, version = %offer.version, "update download failed");
            }
            w.emitter
                .emit(Event::Updater(Box::new(UpdaterUpdate::Staged(result))));
        }
    }
}

fn client() -> Result<&'static reqwest::Client, String> {
    static C: std::sync::OnceLock<Result<reqwest::Client, String>> = std::sync::OnceLock::new();
    C.get_or_init(|| {
        reqwest::Client::builder()
            .user_agent(USER_AGENT)
            .connect_timeout(Duration::from_secs(15))
            .read_timeout(Duration::from_secs(60))
            .redirect(reqwest::redirect::Policy::custom(|attempt| {
                if attempt.url().scheme() != "https" {
                    attempt.error("refusing a non-HTTPS redirect")
                } else if attempt.previous().len() > 10 {
                    attempt.stop()
                } else {
                    attempt.follow()
                }
            }))
            .build()
            .map_err(|e| e.to_string())
    })
    .as_ref()
    .map_err(Clone::clone)
}

/// Read a body, refusing more than `cap` bytes.
async fn read_capped(mut resp: reqwest::Response, cap: usize) -> Result<Vec<u8>, String> {
    let mut body = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| e.to_string())? {
        if body.len() + chunk.len() > cap {
            return Err("update manifest is too large".into());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(body)
}

/// `Ok(None)` for a missing manifest (any non-success status): the
/// desktop treats it as "no update" rather than an error.
async fn fetch_manifest(url: &str) -> Result<Option<Vec<u8>>, String> {
    let url = stage::checked_url(url)?;
    let resp = client()?
        .get(url)
        .timeout(MANIFEST_TIMEOUT)
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        tracing::info!(target: "claudette::updater", status = %resp.status(), "release manifest unavailable");
        return Ok(None);
    }
    read_capped(resp, stage::MAX_MANIFEST_BYTES).await.map(Some)
}

/// The newest nightlies via the GitHub Releases API; empty on any failure.
async fn discover_nightlies() -> Vec<String> {
    let Ok(c) = client() else {
        return Vec::new();
    };
    let resp = c
        .get(manifest::GITHUB_RELEASES_API)
        .header("Accept", "application/vnd.github+json")
        .timeout(DISCOVERY_TIMEOUT)
        .send()
        .await;
    let body = match resp {
        Ok(r) if r.status().is_success() => read_capped(r, stage::MAX_MANIFEST_BYTES).await,
        Ok(r) => Err(r.status().to_string()),
        Err(e) => Err(e.to_string()),
    };
    match body {
        Ok(b) => manifest::nightly_candidate_urls(
            &String::from_utf8_lossy(&b),
            manifest::NIGHTLY_CANDIDATE_LIMIT,
        ),
        Err(e) => {
            tracing::warn!(target: "claudette::updater", error = %e, "nightly discovery failed; using the static manifest");
            Vec::new()
        }
    }
}

/// The first endpoint that answers with a parseable manifest decides.
async fn check(channel: &str) -> Result<Option<Offer>, String> {
    let discovered = if channel == "nightly" {
        discover_nightlies().await
    } else {
        Vec::new()
    };
    let mut last_err = None;
    for url in manifest::endpoints(channel, discovered) {
        match fetch_manifest(&url).await {
            Ok(Some(body)) => match manifest::parse_manifest(&body) {
                Ok(m) => {
                    return manifest::evaluate(
                        &m,
                        crate::app::VERSION,
                        &manifest::current_candidates(),
                    );
                }
                Err(e) => last_err = Some(e),
            },
            Ok(None) => {}
            Err(e) => last_err = Some(e),
        }
    }
    last_err.map_or(Ok(None), Err)
}

async fn download(w: &Worker, offer: &Offer, data_dir: PathBuf) -> Result<StagedUpdate, String> {
    if !offer.stageable {
        return Err("this update is notify-only; nothing is downloaded".into());
    }
    let url = stage::checked_url(&offer.url)?;
    let dir = stage::stage_dir(&data_dir, &offer.version);
    std::fs::create_dir_all(&dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    stage::remove_stale_parts(&dir);
    let part = stage::part_path(&dir, &stage::artifact_name(&offer.url));
    let streamed = stream_to(w, url, &part).await;
    let (bytes, sha) = match streamed {
        Ok(v) => v,
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            return Err(e);
        }
    };
    let offer = offer.clone();
    super::blocking(move || {
        stage::finalize(
            &data_dir,
            &offer,
            &part,
            bytes,
            &sha,
            verify::UPDATER_PUBKEY,
        )
    })
    .await
    .map_err(|_| "update staging was interrupted".to_string())?
}

async fn stream_to(
    w: &Worker,
    url: reqwest::Url,
    part: &std::path::Path,
) -> Result<(u64, String), String> {
    let mut resp = client()?
        .get(url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|e| format!("download failed: {e}"))?;
    let total = resp.content_length();
    if total.is_some_and(|t| t > stage::MAX_ARTIFACT_BYTES) {
        return Err("update is larger than the size limit".into());
    }
    let mut sink = stage::Sink::create(part, stage::MAX_ARTIFACT_BYTES)?;
    let mut reported = 0u64;
    while let Some(chunk) = resp
        .chunk()
        .await
        .map_err(|e| format!("download failed: {e}"))?
    {
        sink.write(&chunk)?;
        let done = sink.written();
        // About every 1% (or 4 MB without a length).
        let step = total.map_or(4 << 20, |t| (t / 100).max(256 << 10));
        if done - reported >= step {
            reported = done;
            w.emitter
                .emit(Event::Updater(Box::new(UpdaterUpdate::Progress {
                    done,
                    total,
                })));
        }
    }
    sink.finish()
}
