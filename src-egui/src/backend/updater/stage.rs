//! Download, verify and stage an update under `<data_dir>/updates/<version>/`.
//!
//! The artifact streams into `<name>.part` with a size cap and a running
//! sha256, then its minisign signature (and the manifest's sha256, when it
//! has one) is checked before the file is renamed into place. A macOS
//! `.app.tar.gz` is also unpacked next to it. Nothing downloaded is ever
//! executed, opened or installed from here.

use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::manifest::Offer;
use super::verify;

/// Largest artifact accepted (the macOS bundle is well under this).
pub const MAX_ARTIFACT_BYTES: u64 = 768 * 1024 * 1024;
/// Largest `latest.json` accepted.
pub const MAX_MANIFEST_BYTES: usize = 1024 * 1024;
/// `staged.json`: what was staged and its digest.
const RECORD_FILE: &str = "staged.json";
/// Tauri keeps rollback backups in `<claudette_home>/updates/previous/`;
/// never prune it should the data dir point there.
const RESERVED: &str = "previous";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StagedUpdate {
    pub version: String,
    pub platform_key: String,
    pub url: String,
    pub dir: PathBuf,
    pub artifact: PathBuf,
    #[serde(default)]
    pub extracted: Option<PathBuf>,
    pub sha256: String,
    pub bytes: u64,
    pub staged_at: String,
    /// Always from a live offer. An on-disk record cannot authorize installation.
    #[serde(skip)]
    pub signature: String,
}

pub fn updates_root(data_dir: &Path) -> PathBuf {
    data_dir.join("updates")
}

/// One path segment: unsafe characters become `_`, and `.` / `..` / the
/// reserved backup directory can't be produced.
pub fn sanitize_segment(value: &str) -> String {
    let s: String = value
        .chars()
        .map(|ch| {
            if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '-' | '_') {
                ch
            } else {
                '_'
            }
        })
        .collect();
    if s.is_empty() || s.chars().all(|c| c == '.') || s == RESERVED {
        format!("_{s}")
    } else {
        s
    }
}

pub fn stage_dir(data_dir: &Path, version: &str) -> PathBuf {
    updates_root(data_dir).join(sanitize_segment(version))
}

/// The artifact's file name from its URL's last segment.
pub fn artifact_name(url: &str) -> String {
    reqwest::Url::parse(url)
        .ok()
        .and_then(|u| {
            u.path_segments()
                .and_then(|mut s| s.next_back().map(str::to_string))
        })
        .filter(|s| !s.is_empty())
        .map(|s| sanitize_segment(&s))
        .unwrap_or_else(|| "update.bin".to_string())
}

/// Only HTTPS downloads.
pub fn checked_url(url: &str) -> Result<reqwest::Url, String> {
    let u = reqwest::Url::parse(url).map_err(|e| format!("invalid update URL {url:?}: {e}"))?;
    if u.scheme() != "https" {
        return Err(format!("refusing non-HTTPS update URL {url}"));
    }
    Ok(u)
}

/// A unique private `.part` path inside `dir` (pid, clock and a counter).
pub fn part_path(dir: &Path, artifact: &str) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static N: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    dir.join(format!(
        "{artifact}.{}.{nanos:x}.{}.part",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ))
}

/// Unlink leftover `.part` files from interrupted downloads (links are
/// removed, never followed).
pub fn remove_stale_parts(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        if e.file_name().to_string_lossy().ends_with(".part") {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// A size-capped file writer that hashes as it goes.
pub struct Sink {
    file: std::fs::File,
    hasher: Sha256,
    written: u64,
    cap: u64,
}

impl Sink {
    /// Creates `path` exclusively (`create_new`, 0600 on Unix). A stale
    /// entry is unlinked first (never followed, so a planted symlink is
    /// removed rather than written through) and creation retried once.
    pub fn create(path: &Path, cap: u64) -> Result<Self, String> {
        let open = || {
            let mut o = std::fs::OpenOptions::new();
            o.write(true).create_new(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
            o.open(path)
        };
        let file = match open() {
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => std::fs::remove_file(path)
                .and_then(|_| open())
                .map_err(|e| format!("create {}: {e}", path.display()))?,
            other => other.map_err(|e| format!("create {}: {e}", path.display()))?,
        };
        Ok(Self {
            file,
            hasher: Sha256::new(),
            written: 0,
            cap,
        })
    }

    pub fn write(&mut self, chunk: &[u8]) -> Result<(), String> {
        let next = self.written.saturating_add(chunk.len() as u64);
        if next > self.cap {
            return Err(format!(
                "update is larger than the {} MB limit",
                self.cap / (1024 * 1024)
            ));
        }
        self.file
            .write_all(chunk)
            .map_err(|e| format!("write update: {e}"))?;
        self.hasher.update(chunk);
        self.written = next;
        Ok(())
    }

    pub fn written(&self) -> u64 {
        self.written
    }

    /// Flush to disk: `(bytes, sha256 hex)`.
    pub fn finish(mut self) -> Result<(u64, String), String> {
        self.file
            .flush()
            .and_then(|_| self.file.sync_all())
            .map_err(|e| format!("flush update: {e}"))?;
        Ok((self.written, hex::encode(self.hasher.finalize())))
    }
}

/// Verify a finished `.part` download and stage it. Removes the part file
/// on any failure.
pub fn finalize(
    data_dir: &Path,
    offer: &Offer,
    part: &Path,
    bytes: u64,
    sha256: &str,
    pubkey: &str,
) -> Result<StagedUpdate, String> {
    let checked =
        verify::verify_file(pubkey, &offer.signature, part, MAX_ARTIFACT_BYTES).and_then(|_| {
            match &offer.sha256 {
                Some(want) => verify::check_digest(want, sha256),
                None => Ok(()),
            }
        });
    if let Err(e) = checked {
        let _ = std::fs::remove_file(part);
        return Err(e);
    }
    let dir = stage_dir(data_dir, &offer.version);
    let artifact = dir.join(artifact_name(&offer.url));
    std::fs::rename(part, &artifact).map_err(|e| {
        let _ = std::fs::remove_file(part);
        format!("stage {}: {e}", artifact.display())
    })?;
    let extracted = if is_app_tarball(&artifact) {
        Some(extract_app_tarball(&artifact, &dir.join("extracted"))?)
    } else {
        None
    };
    let staged = StagedUpdate {
        version: offer.version.clone(),
        platform_key: offer.platform_key.clone(),
        url: offer.url.clone(),
        dir: dir.clone(),
        artifact,
        extracted,
        sha256: sha256.to_string(),
        bytes,
        staged_at: chrono::Utc::now().to_rfc3339(),
        signature: offer.signature.clone(),
    };
    let body = serde_json::to_vec_pretty(&staged).map_err(|e| e.to_string())?;
    std::fs::write(dir.join(RECORD_FILE), body).map_err(|e| format!("write {RECORD_FILE}: {e}"))?;
    prune_others(data_dir, &dir);
    Ok(staged)
}

/// A previously staged update for `offer`, re-verified before it is
/// offered: the record must match the offer, the artifact must be a regular
/// file in the stage dir, and its minisign signature and sha256 (the
/// recorded one, and the manifest's when it has one) must hold against the
/// bytes on disk. Any failure discards the staged directory.
pub fn load_staged(data_dir: &Path, offer: &Offer, pubkey: &str) -> Option<StagedUpdate> {
    if !offer.stageable {
        return None;
    }
    let dir = stage_dir(data_dir, &offer.version);
    let raw = std::fs::read(dir.join(RECORD_FILE)).ok()?;
    let verified = serde_json::from_slice::<StagedUpdate>(&raw)
        .map_err(|e| e.to_string())
        .and_then(|st| revalidate(&dir, offer, pubkey, st));
    match verified {
        Ok(st) => Some(st),
        Err(e) => {
            tracing::warn!(target: "claudette::updater", version = %offer.version, error = %e, "discarding a staged update that failed re-verification");
            let _ = std::fs::remove_dir_all(&dir);
            None
        }
    }
}

fn revalidate(
    dir: &Path,
    offer: &Offer,
    pubkey: &str,
    mut st: StagedUpdate,
) -> Result<StagedUpdate, String> {
    if st.version != offer.version || st.url != offer.url || st.platform_key != offer.platform_key {
        return Err("staged record does not match the offer".into());
    }
    if st.dir != dir
        || st.artifact != dir.join(artifact_name(&offer.url))
        || st.extracted.as_ref().is_some_and(|x| !x.starts_with(dir))
    {
        return Err("staged paths are outside the stage directory".into());
    }
    let meta = std::fs::symlink_metadata(&st.artifact).map_err(|e| e.to_string())?;
    if !meta.is_file() {
        return Err("staged artifact is not a regular file".into());
    }
    verify::verify_file(pubkey, &offer.signature, &st.artifact, MAX_ARTIFACT_BYTES)?;
    let actual = hash_file(&st.artifact)?;
    verify::check_digest(&st.sha256, &actual)?;
    if let Some(want) = &offer.sha256 {
        verify::check_digest(want, &actual)?;
    }
    st.signature = offer.signature.clone();
    Ok(st)
}

pub(super) fn hash_file(path: &Path) -> Result<String, String> {
    use std::io::Read;
    let mut f = std::fs::File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = f
            .read(&mut buf)
            .map_err(|e| format!("read {}: {e}", path.display()))?;
        if n == 0 {
            return Ok(hex::encode(h.finalize()));
        }
        h.update(&buf[..n]);
    }
}

pub(super) fn is_app_tarball(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.ends_with(".app.tar.gz"))
}

/// Unpack a verified `.app.tar.gz` into `dest` (replacing it) and return
/// the `.app` it contains. Uses the system `tar` (bsdtar on macOS and
/// Windows, GNU tar on Linux), which refuses absolute paths and `..`
/// entries by default, rather than linking an archive crate for this one
/// step. No shell is involved; paths go as separate arguments.
pub fn extract_app_tarball(archive: &Path, dest: &Path) -> Result<PathBuf, String> {
    if dest.exists() {
        std::fs::remove_dir_all(dest).map_err(|e| format!("clear {}: {e}", dest.display()))?;
    }
    std::fs::create_dir_all(dest).map_err(|e| format!("create {}: {e}", dest.display()))?;
    // An absolute path on macOS, so a `tar` earlier on PATH can't stand in.
    let program = if cfg!(target_os = "macos") {
        "/usr/bin/tar"
    } else {
        "tar"
    };
    let out = claudette::process::std_command(program)
        .arg("-xzf")
        .arg(archive)
        .arg("-C")
        .arg(dest)
        .output()
        .map_err(|e| format!("run tar: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "unpack {}: {}",
            archive.display(),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    std::fs::read_dir(dest)
        .map_err(|e| format!("read {}: {e}", dest.display()))?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.is_dir() && p.extension().is_some_and(|x| x == "app"))
        .ok_or_else(|| "the update archive holds no .app bundle".to_string())
}

/// Drop every other staged version (one staged update at a time).
fn prune_others(data_dir: &Path, keep: &Path) {
    let Ok(entries) = std::fs::read_dir(updates_root(data_dir)) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path == keep || entry.file_name() == RESERVED || !path.is_dir() {
            continue;
        }
        if let Err(e) = std::fs::remove_dir_all(&path) {
            tracing::warn!(target: "claudette::updater", path = %path.display(), error = %e, "could not prune a stale staged update");
        }
    }
}
