//! Settings › Community, network half (`community_registry_fetch`,
//! `community_install`):
//!
//! 1. Fetch `registry.json` and its detached `registry.json.sig` together.
//! 2. Verify the minisign signature against the public key embedded in the
//!    core (`claudette::community::verify_registry_signature`), then parse.
//! 3. Install: download the tarball pinned to the signed `source.sha`, and
//!    let `claudette::community::install` check its content hash and write
//!    it under `~/.claudette/{plugins,themes}`.

use std::time::Duration;

use claudette::community::{
    self, ContributionKind, ContributionSource, InstallPlan, InstallRoots, Registry,
};

pub const REGISTRY_URL: &str =
    "https://raw.githubusercontent.com/utensils/claudette-community/main/registry.json";
pub const REGISTRY_SIG_URL: &str =
    "https://raw.githubusercontent.com/utensils/claudette-community/main/registry.json.sig";
const COMMUNITY_REPO: &str = "utensils/claudette-community";

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(60))
        .user_agent(format!("claudette/{}", env!("CARGO_PKG_VERSION")))
        .build()
        .map_err(|e| format!("http client: {e}"))
}

async fn fetch_bytes(client: &reqwest::Client, url: &str, label: &str) -> Result<Vec<u8>, String> {
    let resp = client
        .get(url)
        .send()
        .await
        .map_err(|e| format!("{label} fetch: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("{label} fetch returned {}: {url}", resp.status()));
    }
    Ok(resp
        .bytes()
        .await
        .map_err(|e| format!("{label} body: {e}"))?
        .to_vec())
}

/// Verify `json` against `sig`, then parse it. Nothing is parsed before
/// the signature checks out.
pub fn verify_and_parse(json: &[u8], sig: &[u8]) -> Result<Registry, String> {
    community::verify_registry_signature(json, sig)
        .map_err(|e| format!("registry signature: {e}"))?;
    serde_json::from_slice(json).map_err(|e| format!("registry parse: {e}"))
}

/// `community_registry_fetch` against explicit URLs.
pub async fn fetch_registry_from(json_url: &str, sig_url: &str) -> Result<Registry, String> {
    let c = client()?;
    let (json, sig) = tokio::try_join!(
        fetch_bytes(&c, json_url, "registry"),
        fetch_bytes(&c, sig_url, "registry signature"),
    )?;
    verify_and_parse(&json, &sig)
}

pub async fn fetch_registry() -> Result<Registry, String> {
    fetch_registry_from(REGISTRY_URL, REGISTRY_SIG_URL).await
}

/// The commit-pinned tarball URL (`fetch_tarball`): codeload for in-tree
/// contributions, the raw mirror path for external ones.
pub fn tarball_url(source: &ContributionSource, registry_sha: &str) -> String {
    match source {
        ContributionSource::InTree { .. } => {
            format!("https://codeload.github.com/{COMMUNITY_REPO}/tar.gz/{registry_sha}")
        }
        ContributionSource::External { mirror_path, .. } => {
            format!(
                "https://raw.githubusercontent.com/{COMMUNITY_REPO}/{registry_sha}/{mirror_path}"
            )
        }
    }
}

/// The plan `community_install` builds from a registry entry.
pub fn plan_for(registry: &Registry, kind: &str, ident: &str) -> Result<InstallPlan, String> {
    let k = ContributionKind::from_wire(kind)
        .ok_or_else(|| format!("unknown contribution kind: {kind}"))?;
    let entry = registry
        .lookup(k, ident)
        .ok_or_else(|| format!("{kind} {ident} not found in registry"))?;
    Ok(InstallPlan {
        kind: k,
        ident: entry.ident().to_string(),
        source: entry.source().clone(),
        version: entry.version().to_string(),
        granted_capabilities: entry.capabilities(),
        registry_sha: registry.source.sha.clone(),
    })
}

/// `community_install`: re-fetches (and re-verifies) the registry so the
/// install is bound to what the signature attests right now.
pub async fn install(kind: &str, ident: &str, roots: InstallRoots) -> Result<(), String> {
    let registry = fetch_registry().await?;
    let plan = plan_for(&registry, kind, ident)?;
    let url = tarball_url(&plan.source, &registry.source.sha);
    let tarball = fetch_bytes(&client()?, &url, "tarball").await?;
    crate::backend::blocking(move || {
        std::fs::create_dir_all(&roots.plugins_dir)
            .map_err(|e| format!("create plugins dir: {e}"))?;
        std::fs::create_dir_all(&roots.themes_dir)
            .map_err(|e| format!("create themes dir: {e}"))?;
        community::install(&plan, &tarball, &roots)
            .map(|_| ())
            .map_err(|e| format!("install: {e}"))
    })
    .await
    .map_err(|e| format!("install task: {e}"))?
}

/// One Browse row (`flattenRegistry`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrowseEntry {
    pub kind: String,
    pub ident: String,
    pub display_name: String,
    pub description: String,
    pub version: String,
    pub author: String,
    pub license: String,
    pub required_clis: Vec<String>,
    /// Themes: the registry's accent (validated before drawing).
    pub accent: Option<String>,
}

/// `flattenRegistry`: themes, then SCM, env-provider and grammar plugins.
pub fn flatten(reg: &Registry) -> Vec<BrowseEntry> {
    let mut out: Vec<BrowseEntry> = reg
        .themes
        .iter()
        .map(|t| BrowseEntry {
            kind: ContributionKind::Theme.wire(),
            ident: t.id.clone(),
            display_name: t.name.clone(),
            description: t.description.clone(),
            version: t.version.clone(),
            author: t.author.clone(),
            license: t.license.clone(),
            required_clis: Vec::new(),
            accent: Some(t.accent_preview.clone()),
        })
        .collect();
    for list in [
        &reg.plugins.scm,
        &reg.plugins.env_provider,
        &reg.plugins.language_grammar,
    ] {
        out.extend(list.iter().map(|p| BrowseEntry {
            kind: ContributionKind::Plugin(p.kind).wire(),
            ident: p.name.clone(),
            display_name: p.display_name.clone(),
            description: p.description.clone(),
            version: p.version.clone(),
            author: p.author.clone(),
            license: p.license.clone(),
            required_clis: p.required_clis.clone(),
            accent: None,
        }));
    }
    out
}

/// `isSafeHexColor`: `#rrggbb` or `#rrggbbaa` only.
pub fn safe_hex(c: &str) -> Option<egui::Color32> {
    let h = c.strip_prefix('#')?;
    if !(h.len() == 6 || h.len() == 8) || !h.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let b = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
    let a = if h.len() == 8 { b(6)? } else { 255 };
    Some(egui::Color32::from_rgba_unmultiplied(
        b(0)?,
        b(2)?,
        b(4)?,
        a,
    ))
}
