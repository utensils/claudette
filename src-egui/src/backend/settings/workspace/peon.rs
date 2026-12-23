//! The OpenPeon sound-pack registry:
//! fetch the index, download a pack's GitHub archive and hand it to the
//! core installer (`claudette::cesp::install_pack`, which stages, checks
//! the manifest and swaps it into `~/.claudette/packs/<name>`), and delete.
//!
//! Like the desktop app, the index is trusted over HTTPS only: the
//! PeonPing registry publishes no signature.

use claudette::model::cesp::{InstalledPack, RegistryIndex, RegistryPack};

/// `cesp::REGISTRY_URL`.
pub const REGISTRY_URL: &str = "https://peonping.github.io/registry/index.json";
/// `SoundPackBrowser`'s pack page base.
pub const PACK_PAGE_BASE: &str = "https://openpeon.com/packs/";

fn client() -> &'static reqwest::Client {
    static C: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    C.get_or_init(|| {
        reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(120))
            .build()
            .unwrap_or_default()
    })
}

/// `cesp_fetch_registry` against `url`.
pub async fn fetch_registry(url: &str) -> Result<Vec<RegistryPack>, String> {
    let resp = client()
        .get(url)
        .send()
        .await
        .map_err(|e| format!("Failed to fetch registry: {e}"))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(format!("Registry returned HTTP {status}"));
    }
    let index: RegistryIndex = resp
        .json()
        .await
        .map_err(|e| format!("Failed to parse registry: {e}"))?;
    Ok(index.packs)
}

/// `build_pack_archive_url`: `<base>/<owner>/<repo>/archive/<ref>.tar.gz`,
/// each segment percent-encoded.
pub fn pack_archive_url(base: &str, source_repo: &str, source_ref: &str) -> Result<String, String> {
    let mut url =
        reqwest::Url::parse(base).map_err(|e| format!("Failed to construct download URL: {e}"))?;
    let archive = format!("{source_ref}.tar.gz");
    url.path_segments_mut()
        .map_err(|_| "Failed to construct download URL".to_string())?
        .pop_if_empty()
        .extend(source_repo.split('/'))
        .push("archive")
        .push(&archive);
    Ok(url.to_string())
}

/// The pack's page on openpeon.com (`packRegistryUrl`).
pub fn pack_page_url(name: &str) -> String {
    let mut url = reqwest::Url::parse(PACK_PAGE_BASE).expect("static url");
    if let Ok(mut seg) = url.path_segments_mut() {
        seg.pop_if_empty().push(name);
    }
    url.to_string()
}

/// Download a pack archive.
pub async fn download(url: &str) -> Result<Vec<u8>, String> {
    let resp = client()
        .get(url)
        .send()
        .await
        .map_err(|e| format!("Failed to download pack: {e}"))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(format!("Failed to download pack: HTTP {status}"));
    }
    Ok(resp
        .bytes()
        .await
        .map_err(|e| format!("Failed to read pack data: {e}"))?
        .to_vec())
}

/// `cesp_install_pack` / `cesp_update_pack`.
pub async fn install(pack: RegistryPack) -> Result<InstalledPack, String> {
    claudette::cesp::validate_pack_name(&pack.name)?;
    let url = pack_archive_url("https://github.com", &pack.source_repo, &pack.source_ref)?;
    let bytes = download(&url).await?;
    crate::backend::blocking(move || claudette::cesp::install_pack(&pack, &bytes))
        .await
        .map_err(|e| e.to_string())?
}

/// `hasUpdate`: installed from a different ref than the registry's.
pub fn has_update(installed: Option<&InstalledPack>, pack: &RegistryPack) -> bool {
    installed
        .and_then(|p| p.installed_ref.as_deref())
        .is_some_and(|r| r != pack.source_ref)
}

/// The browser's search and language filter.
pub fn filter<'a>(packs: &'a [RegistryPack], query: &str, language: &str) -> Vec<&'a RegistryPack> {
    let q = query.trim().to_lowercase();
    packs
        .iter()
        .filter(|p| language == "all" || p.language.as_deref() == Some(language))
        .filter(|p| {
            q.is_empty()
                || p.display_name.to_lowercase().contains(&q)
                || p.name.to_lowercase().contains(&q)
                || p.description
                    .as_deref()
                    .is_some_and(|d| d.to_lowercase().contains(&q))
                || p.categories.iter().any(|c| c.to_lowercase().contains(&q))
        })
        .collect()
}

/// `formatBytes`.
pub fn format_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.0} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}
