//! The updater manifest (`latest.json`, built by
//! `scripts/build-updater-manifest.sh`), its endpoints per channel and the
//! version comparison. A preview build (`claudette-egui`) reads only
//! `<os>-<arch>-egui` keys: the standard ones name the final app, which a
//! preview must not replace. A build under the final name reads both, its own key first.

use std::cmp::Ordering;
use std::collections::HashMap;
use std::path::Path;

use serde::Deserialize;

pub const STABLE_URL: &str =
    "https://github.com/utensils/claudette/releases/latest/download/latest.json";
pub const NIGHTLY_URL: &str =
    "https://github.com/utensils/claudette/releases/download/nightly/latest.json";
pub const GITHUB_RELEASES_API: &str =
    "https://api.github.com/repos/utensils/claudette/releases?per_page=10";
pub const NIGHTLY_CANDIDATE_LIMIT: usize = 3;

/// Release pages the banner links to.
pub fn release_page(channel: &str) -> &'static str {
    if channel == "nightly" {
        "https://github.com/utensils/claudette/releases/tag/nightly"
    } else {
        "https://github.com/utensils/claudette/releases/latest"
    }
}

/// The static `latest.json` shape: `{version, notes, pub_date, platforms}`.
#[derive(Debug, Clone, Deserialize)]
pub struct Manifest {
    pub version: String,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default)]
    pub pub_date: Option<String>,
    pub platforms: HashMap<String, PlatformEntry>,
}

/// One `platforms.<key>` entry. `signature` is the base64 of the `.sig`
/// file (a minisign signature); `sha256` is optional and checked when set.
#[derive(Debug, Clone, Deserialize)]
pub struct PlatformEntry {
    pub signature: String,
    pub url: String,
    #[serde(default)]
    pub sha256: Option<String>,
}

pub fn parse_manifest(body: &[u8]) -> Result<Manifest, String> {
    serde_json::from_slice(body).map_err(|e| format!("invalid update manifest: {e}"))
}

/// Suffix of the only manifest keys an egui preview may stage.
pub const EGUI_KEY_SUFFIX: &str = "-egui";

/// The packaged desktop binary's name (`scripts/package-egui-macos.sh`).
pub const FINAL_BINARY: &str = "claudette-app";

/// Where notify-only offers point: the `claudette-egui-preview-*` assets.
pub const RELEASES_URL: &str = "https://github.com/utensils/claudette/releases";

/// The update a manifest offers. `stageable` is true only when the manifest
/// carries an entry this build may stage; otherwise the offer is notify-only
/// (`platform_key`, `url` and `signature` are empty) and nothing is ever
/// downloaded.
#[derive(Debug, Clone, PartialEq)]
pub struct Offer {
    pub version: String,
    pub notes: Option<String>,
    pub pub_date: Option<String>,
    pub stageable: bool,
    pub platform_key: String,
    pub url: String,
    pub signature: String,
    pub sha256: Option<String>,
}

/// `Ok(None)`: not newer than `current`. The first of `candidates` the
/// manifest has is offered; with none of them the offer is notify-only.
pub fn evaluate(
    m: &Manifest,
    current: &str,
    candidates: &[String],
) -> Result<Option<Offer>, String> {
    let remote = Version::parse(&m.version)
        .ok_or_else(|| format!("manifest version {:?} is not semver", m.version))?;
    let local = Version::parse(current)
        .ok_or_else(|| format!("current version {current:?} is not semver"))?;
    if remote <= local {
        return Ok(None);
    }
    let found = candidates
        .iter()
        .find_map(|k| m.platforms.get(k).map(|e| (k, e)));
    let mut offer = Offer {
        version: m.version.trim_start_matches('v').to_string(),
        notes: m.notes.clone().filter(|n| !n.trim().is_empty()),
        pub_date: m.pub_date.clone(),
        stageable: false,
        platform_key: String::new(),
        url: String::new(),
        signature: String::new(),
        sha256: None,
    };
    if let Some((key, entry)) = found {
        offer.stageable = true;
        offer.platform_key = key.clone();
        offer.url = entry.url.clone();
        offer.signature = entry.signature.clone();
        offer.sha256 = entry.sha256.clone().filter(|s| !s.trim().is_empty());
    }
    Ok(Some(offer))
}

fn platform(os: &str, arch: &str) -> String {
    let os = match os {
        "macos" => "darwin",
        other => other,
    };
    let arch = match arch {
        "arm64" => "aarch64",
        "x86" => "i686",
        other => other,
    };
    format!("{os}-{arch}")
}

/// The egui manifest key for a platform: `{os}-{arch}-egui`.
pub fn platform_candidates(os: &str, arch: &str) -> Vec<String> {
    vec![platform(os, arch) + EGUI_KEY_SUFFIX]
}

/// The keys the binary at `exe` may stage, in order. Under the final name
/// also the ones `tauri-plugin-updater` looks up:
/// `{os}-{arch}-{installer}`, then `{os}-{arch}`.
pub fn candidates_for(exe: &Path, os: &str, arch: &str, appimage: bool) -> Vec<String> {
    let mut keys = platform_candidates(os, arch);
    if exe.file_stem().is_some_and(|n| n == FINAL_BINARY) {
        let installer = match os {
            "macos" => "app",
            "windows" => "nsis",
            _ if appimage => "appimage",
            _ => "deb",
        };
        let base = platform(os, arch);
        keys.extend([format!("{base}-{installer}"), base]);
    }
    keys
}

/// This build's candidates.
pub fn current_candidates() -> Vec<String> {
    let exe = std::env::current_exe().unwrap_or_default();
    let appimage = std::env::var_os("APPIMAGE").is_some();
    use std::env::consts::{ARCH, OS};
    candidates_for(&exe, OS, ARCH, appimage)
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    published_at: Option<String>,
}

/// Newest published `nightly` / `nightly-*` prereleases' manifests,
/// never `nightly-staging`.
pub fn nightly_candidate_urls(body: &str, limit: usize) -> Vec<String> {
    let Ok(releases) = serde_json::from_str::<Vec<GhRelease>>(body) else {
        return Vec::new();
    };
    let mut nightlies: Vec<GhRelease> = releases
        .into_iter()
        .filter(|r| {
            !r.draft
                && r.prerelease
                && r.tag_name != "nightly-staging"
                && (r.tag_name == "nightly" || r.tag_name.starts_with("nightly-"))
        })
        .collect();
    nightlies.sort_by(|a, b| b.published_at.cmp(&a.published_at));
    let mut urls: Vec<String> = Vec::new();
    for r in nightlies {
        let url = format!(
            "https://github.com/utensils/claudette/releases/download/{}/latest.json",
            r.tag_name
        );
        if urls.len() >= limit {
            break;
        }
        if !urls.contains(&url) {
            urls.push(url);
        }
    }
    urls
}

/// Endpoints in try order: discovered nightlies, then the static URL.
pub fn endpoints(channel: &str, discovered: Vec<String>) -> Vec<String> {
    if channel != "nightly" {
        return vec![STABLE_URL.to_string()];
    }
    let mut out = discovered;
    if !out.iter().any(|u| u == NIGHTLY_URL) {
        out.push(NIGHTLY_URL.to_string());
    }
    out
}

/// SemVer 2.0 ordering (`MAJOR.MINOR.PATCH[-pre][+build]`, build ignored).
/// Nightlies are `X.Y.0-dev.<commits>.g<sha>`, so a release outranks every
/// nightly of its version and nightlies order by commit count.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Version {
    core: [u64; 3],
    pre: Vec<Ident>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Ident {
    Num(u64),
    Alpha(String),
}

impl Ord for Ident {
    fn cmp(&self, other: &Self) -> Ordering {
        match (self, other) {
            (Self::Num(a), Self::Num(b)) => a.cmp(b),
            (Self::Num(_), Self::Alpha(_)) => Ordering::Less,
            (Self::Alpha(_), Self::Num(_)) => Ordering::Greater,
            (Self::Alpha(a), Self::Alpha(b)) => a.cmp(b),
        }
    }
}

impl PartialOrd for Ident {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Version {
    pub fn parse(raw: &str) -> Option<Self> {
        let raw = raw.trim().trim_start_matches('v');
        let raw = raw.split_once('+').map_or(raw, |(v, _)| v);
        let (core, pre) = match raw.split_once('-') {
            Some((c, p)) => (c, Some(p)),
            None => (raw, None),
        };
        let mut parts = core.split('.');
        let mut nums = [0u64; 3];
        for n in &mut nums {
            let p = parts.next()?;
            if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            *n = p.parse().ok()?;
        }
        if parts.next().is_some() {
            return None;
        }
        let pre = match pre {
            None => Vec::new(),
            Some(p) => p
                .split('.')
                .map(|id| {
                    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                    {
                        None
                    } else if id.bytes().all(|b| b.is_ascii_digit()) {
                        id.parse().ok().map(Ident::Num)
                    } else {
                        Some(Ident::Alpha(id.to_string()))
                    }
                })
                .collect::<Option<Vec<_>>>()?,
        };
        Some(Self { core: nums, pre })
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        self.core
            .cmp(&other.core)
            .then_with(|| match (self.pre.is_empty(), other.pre.is_empty()) {
                (true, true) => Ordering::Equal,
                (true, false) => Ordering::Greater,
                (false, true) => Ordering::Less,
                (false, false) => self.pre.cmp(&other.pre),
            })
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}
