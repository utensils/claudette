//! macOS installation consumes a fresh private copy of an authenticated
//! native archive. Never execute the extraction in the revealable stage.

use super::*;
use std::ffi::CString;
use std::io::Write;
use std::os::unix::{
    ffi::OsStrExt,
    fs::{MetadataExt, PermissionsExt},
    process::CommandExt,
};
use std::process::Command;

/// The GUI binary's preview and final names. An update may change one into
/// the other, so an app's own `Info.plist` says which it has.
const NAMES: [&str; 2] = ["claudette-egui", manifest::FINAL_BINARY];

pub(super) fn eligible(st: &stage::StagedUpdate) -> bool {
    compatible(st) && stage::is_app_tarball(&st.artifact)
}

fn tool(program: impl AsRef<std::ffi::OsStr>) -> Command {
    let mut cmd = claudette::process::std_command(program);
    claudette::env::enriched_env().apply_std(&mut cmd);
    cmd
}

fn run(cmd: &mut Command) -> Result<String, String> {
    let out = cmd.output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(format!(
            "{} failed. {}",
            cmd.get_program().to_string_lossy(),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn field(app: &Path, key: &str) -> Result<String, String> {
    run(tool("/usr/bin/plutil")
        .args(["-extract", key, "raw", "-o", "-", "--"])
        .arg(app.join("Contents/Info.plist")))
}

fn bundle(exe: &Path) -> Option<&Path> {
    let app = exe.ancestors().nth(3)?;
    (app.is_absolute()
        && app.extension().is_some_and(|v| v == "app")
        && NAMES
            .iter()
            .any(|n| app.join("Contents/MacOS").join(n) == exe))
    .then_some(app)
}

/// The GUI binary `app` declares, under either name.
fn executable(app: &Path) -> Result<PathBuf, String> {
    let name = field(app, "CFBundleExecutable")?;
    if !NAMES.contains(&name.as_str()) {
        return Err("Expected a native Claudette application.".into());
    }
    Ok(app.join("Contents/MacOS").join(name))
}

fn inspect(app: &Path) -> Result<String, String> {
    let exe = executable(app)?;
    if fs::canonicalize(&exe).ok().as_ref() != Some(&exe)
        || !exe
            .metadata()
            .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    {
        return Err("Expected a native Claudette application.".into());
    }
    run(tool("/usr/bin/codesign")
        .args(["--verify", "--deep", "--strict"])
        .arg(app))?;
    let ident = field(app, "CFBundleIdentifier")?;
    if ident.is_empty() {
        return Err("Missing app identifier.".into());
    }
    Ok(ident)
}

/// `incoming` may replace `app`: a signed native build of the same product
/// at `version`. The Tauri app shares the bundle id and the final binary
/// name, but never has `ClaudetteEguiVersion`.
fn check_incoming(app: &Path, incoming: &Path, version: &str) -> Result<String, String> {
    let identifier = inspect(app)?;
    if inspect(incoming)? != identifier || field(incoming, "ClaudetteEguiVersion")? != version {
        return Err("The signed application does not match this product and version.".into());
    }
    Ok(identifier)
}

fn identity(path: &Path) -> Result<(u64, u64), String> {
    let m = path.symlink_metadata().map_err(|e| e.to_string())?;
    if !m.is_dir() {
        return Err("Expected an application folder.".into());
    }
    Ok((m.dev(), m.ino()))
}

#[derive(Debug)]
pub struct Prepared {
    _slot: TempDir,
    backup: TempDir,
    candidate: PathBuf,
    installed_id: (u64, u64),
    incoming_id: (u64, u64),
    probation: BootProbation,
}

pub(crate) fn prepare(st: &stage::StagedUpdate) -> Result<Prepared, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let data = claudette::path::data_dir();
    prepare_in(st, &exe, &data, verify::UPDATER_PUBKEY)
}

fn prepare_in(
    st: &stage::StagedUpdate,
    exe: &Path,
    data: &Path,
    public_key: &str,
) -> Result<Prepared, String> {
    let dir = stage::stage_dir(data, &st.version);
    if !eligible(st)
        || st.dir != dir
        || st.artifact != dir.join(stage::artifact_name(&st.url))
        || !st.artifact.symlink_metadata().is_ok_and(|m| {
            m.is_file() && m.len() == st.bytes && st.bytes <= stage::MAX_ARTIFACT_BYTES
        })
    {
        return Err("This release has no compatible signed native macOS archive.".into());
    }
    let app = bundle(exe).ok_or("Install the update from a packaged Claudette app.")?;
    let installed_id = identity(app)?;
    let parent = app
        .parent()
        .ok_or("The application has no installation folder.")?;
    if boot_probation::sentinel_path(data)
        .try_exists()
        .map_err(|e| e.to_string())?
    {
        return Err("The previous update has not finished its startup check.".into());
    }
    let slot = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .prefix(".claudette-install-")
        .tempdir_in(parent)
        .map_err(|e| format!("Cannot write alongside the application. {e}"))?;
    let archive = slot.path().join("release.app.tar.gz");
    fs::copy(&st.artifact, &archive).map_err(|e| e.to_string())?;
    verify::verify_file(
        public_key,
        &st.signature,
        &archive,
        stage::MAX_ARTIFACT_BYTES,
    )?;
    verify::check_digest(&st.sha256, &stage::hash_file(&archive)?)?;
    let incoming = stage::extract_app_tarball(&archive, &slot.path().join("candidate"))?;
    let _ = fs::remove_file(&archive);
    let incoming_id = identity(&incoming)?;
    let identifier = check_incoming(app, &incoming, &st.version)?;
    let canonical_data = fs::canonicalize(data).map_err(|e| e.to_string())?;
    let backup = tempfile::Builder::new()
        .permissions(fs::Permissions::from_mode(0o700))
        .prefix(BACKUP_PREFIX)
        .tempdir_in(canonical_data)
        .map_err(|e| e.to_string())?;
    let copy = backup.path().join("Previous.app");
    run(tool("/usr/bin/ditto").arg(app).arg(&copy))?;
    if inspect(&copy)? != identifier {
        return Err("Could not verify the previous application backup.".into());
    }
    let probation = BootProbation {
        status: ProbationStatus::Pending,
        failed_version: st.version.clone(),
        previous_version: BUILD.into(),
        download_url: st.url.clone(),
        install_kind: InstallKind::MacApp,
        target_path: app.to_owned(),
        executable_path: exe.to_owned(),
        backup_path: Some(copy),
        backup_error: None,
        attempts: 0,
        data_dir: data.to_owned(),
        created_at: chrono::Utc::now().to_rfc3339(),
        latest_stage: None,
        probation_secs: None,
        log_tail: None,
    };
    fs::write(backup.path().join(".claudette-egui"), &probation.created_at)
        .map_err(|e| e.to_string())?;
    Ok(Prepared {
        _slot: slot,
        backup,
        candidate: incoming,
        installed_id,
        incoming_id,
        probation,
    })
}

fn exchange(a: &Path, b: &Path) -> Result<(), String> {
    let a = CString::new(a.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
    let b = CString::new(b.as_os_str().as_bytes()).map_err(|e| e.to_string())?;
    // SAFETY: both C strings live through the call. RENAME_SWAP is atomic
    // and leaves the running app in place if the filesystem refuses.
    if unsafe { libc::renamex_np(a.as_ptr(), b.as_ptr(), libc::RENAME_SWAP) } != 0 {
        return Err(format!(
            "Could not install the update. {}",
            std::io::Error::last_os_error()
        ));
    }
    Ok(())
}

impl Prepared {
    pub(super) fn activate(self) -> Result<BootProbation, String> {
        let record = self.probation;
        if identity(&record.target_path)? != self.installed_id
            || identity(&self.candidate)? != self.incoming_id
        {
            return Err("The application changed while preparing the update.".into());
        }
        let sentinel = boot_probation::sentinel_path(&record.data_dir);
        let mut tmp =
            tempfile::NamedTempFile::new_in(&record.data_dir).map_err(|e| e.to_string())?;
        let bytes = serde_json::to_vec(&record).map_err(|e| e.to_string())?;
        tmp.write_all(&bytes)
            .and_then(|()| tmp.as_file().sync_all())
            .map_err(|e| e.to_string())?;
        tmp.persist_noclobber(&sentinel)
            .map_err(|e| format!("Could not record update recovery information. {e}"))?;
        if let Err(e) = exchange(&record.target_path, &self.candidate) {
            let _ = fs::remove_file(&sentinel);
            return Err(e);
        }
        let _ = self.backup.keep();
        Ok(record)
    }
}

/// What to run at the install target now: the record names the binary the
/// app had before, which an update may have renamed.
fn launch_path(record: &BootProbation) -> PathBuf {
    executable(&record.target_path).unwrap_or_else(|_| record.executable_path.clone())
}

/// Re-enter the app only after IPC shutdown. The existing profile overrides
/// remain in the process environment. Do not replay file-open requests.
pub(crate) fn restart(record: BootProbation) {
    let start = || {
        let mut cmd = tool(launch_path(&record));
        for key in [
            "CLAUDETTE_HOME",
            "CLAUDETTE_LOG_DIR",
            "CLAUDETTE_DATA_DIR",
            "CLAUDE_CONFIG_DIR",
        ] {
            match std::env::var_os(key) {
                Some(value) => cmd.env(key, value),
                None => cmd.env_remove(key),
            };
        }
        if !crate::os::background::enabled() {
            cmd.env("CLAUDETTE_EGUI_NO_BACKGROUND", "1")
                .arg("--no-background");
        }
        cmd.exec()
    };
    let error = start();
    tracing::error!(%error,"cannot start update, restoring previous application");
    if let Err(e) = boot_probation::restore_backup(&record) {
        tracing::error!(%e,"could not restore previous application");
        return;
    }
    let _ = fs::remove_file(boot_probation::sentinel_path(&record.data_dir));
    clean_previous(&record.data_dir, &record);
    let error = start();
    tracing::error!(%error,"cannot start restored application");
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;
