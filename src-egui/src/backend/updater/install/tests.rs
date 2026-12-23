use super::*;

const EXECUTABLE: &str = "Contents/MacOS/claudette-egui";

fn offer(data: &Path) -> stage::StagedUpdate {
    let version = "999.1.2";
    let dir = stage::stage_dir(data, version);
    stage::StagedUpdate {
        version: version.into(),
        platform_key: manifest::current_candidates()[0].clone(),
        url: "https://example.invalid/Native.app.tar.gz".into(),
        artifact: dir.join("Native.app.tar.gz"),
        dir,
        extracted: None,
        sha256: "untrusted".into(),
        bytes: 7,
        staged_at: String::new(),
        signature: "invalid".into(),
    }
}

fn staged_fixture(data: &Path) -> Prepared {
    let app = data.join("Current.app");
    let slot = tempfile::tempdir_in(data).unwrap();
    let backup = tempfile::Builder::new()
        .prefix(BACKUP_PREFIX)
        .tempdir_in(data)
        .unwrap();
    let previous = backup.path().join("Previous.app");
    let candidate = slot.path().join("Next.app");
    for (folder, version) in [(&app, "old"), (&candidate, "new"), (&previous, "old")] {
        fs::create_dir_all(folder.join("Contents/MacOS")).unwrap();
        fs::write(folder.join(EXECUTABLE), version).unwrap();
    }
    let record = BootProbation {
        status: ProbationStatus::Pending,
        failed_version: "999.1.2".into(),
        previous_version: BUILD.into(),
        download_url: offer(data).url,
        install_kind: InstallKind::MacApp,
        executable_path: app.join(EXECUTABLE),
        target_path: app.clone(),
        backup_path: Some(previous),
        backup_error: None,
        attempts: 0,
        data_dir: data.into(),
        created_at: chrono::Utc::now().to_rfc3339(),
        latest_stage: None,
        probation_secs: None,
        log_tail: None,
    };
    Prepared {
        _slot: slot,
        backup,
        installed_id: identity(&app).unwrap(),
        incoming_id: identity(&candidate).unwrap(),
        candidate,
        probation: record,
    }
}

#[test]
fn native_install_swaps_only_the_prepared_bundle_and_can_restore_it() {
    let d = tempfile::tempdir().unwrap();
    let mut record = staged_fixture(d.path()).activate().unwrap();
    assert_eq!(fs::read_to_string(&record.executable_path).unwrap(), "new");
    assert_eq!(
        fs::read_to_string(record.backup_path.as_ref().unwrap().join(EXECUTABLE)).unwrap(),
        "old"
    );
    assert!(boot_probation::owns(&record, &record.executable_path));
    assert!(boot_probation::sentinel_path(d.path()).is_file());
    record.status = ProbationStatus::RollbackInProgress;
    boot_probation::restore_backup(&record).unwrap();
    assert_eq!(fs::read_to_string(&record.executable_path).unwrap(), "old");
}

#[test]
fn previous_probation_and_changed_targets_are_never_overwritten() {
    let d = tempfile::tempdir().unwrap();
    let ready = staged_fixture(d.path());
    let sentinel = boot_probation::sentinel_path(d.path());
    fs::write(&sentinel, "other app").unwrap();
    assert!(ready.activate().is_err());
    assert_eq!(fs::read_to_string(sentinel).unwrap(), "other app");
    assert_eq!(
        fs::read_to_string(d.path().join("Current.app").join(EXECUTABLE)).unwrap(),
        "old"
    );
    let other = tempfile::tempdir().unwrap();
    let ready = staged_fixture(other.path());
    let current = other.path().join("Current.app");
    fs::rename(&current, other.path().join("Moved.app")).unwrap();
    fs::create_dir(&current).unwrap();
    assert!(ready.activate().is_err());
    assert!(!boot_probation::sentinel_path(other.path()).exists());
}

#[test]
fn installation_requires_current_platform_newer_version_and_fresh_signature() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path();
    let mut st = offer(p);
    assert!(eligible(&st));
    let mut disk = serde_json::to_value(&st).unwrap();
    disk["signature"] = "do not trust a cached signature".into();
    assert!(!eligible(&serde_json::from_value(disk).unwrap()));
    st.platform_key = "darwin-aarch64".into();
    assert!(!eligible(&st));
    st = offer(p);
    st.version = BUILD.into();
    assert!(!eligible(&st));
    st = offer(p);
    st.artifact = p.join("Preview.dmg");
    assert!(!eligible(&st));
    let st = offer(p);
    fs::create_dir_all(&st.dir).unwrap();
    fs::write(&st.artifact, "invalid").unwrap();
    let old = staged_fixture(p);
    let exe = &old.probation.executable_path;
    assert!(prepare_in(&st, exe, p, verify::UPDATER_PUBKEY).is_err());
    assert_eq!(fs::read_to_string(exe).unwrap(), "old");
    assert!(!boot_probation::sentinel_path(p).exists());
    for name in ["claudette-egui", "claudette-app"] {
        let exe = Path::new("/Applications/X.app/Contents/MacOS").join(name);
        assert_eq!(bundle(&exe), Some(Path::new("/Applications/X.app")));
    }
    assert!(bundle(Path::new("/Applications/X.app/Contents/MacOS/claudette")).is_none());
    assert!(bundle(Path::new("/tmp/claudette-egui")).is_none());
}

/// An ad-hoc signed bundle; `version` is the key only this shell's has.
fn signed_app(app: &Path, binary: &str, version: Option<&str>) {
    fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
    let native = version.map_or(String::new(), |v| {
        format!("<key>ClaudetteEguiVersion</key><string>{v}</string>")
    });
    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><plist version="1.0"><dict>
<key>CFBundleExecutable</key><string>{binary}</string>
<key>CFBundleIdentifier</key><string>com.claudette.app</string>
<key>CFBundlePackageType</key><string>APPL</string>{native}</dict></plist>"#
    );
    fs::write(app.join("Contents/Info.plist"), plist).unwrap();
    fs::copy("/usr/bin/true", app.join("Contents/MacOS").join(binary)).unwrap();
    run(tool("/usr/bin/codesign")
        .args(["--force", "--sign", "-"])
        .arg(app))
    .unwrap();
}

#[test]
fn an_update_may_rename_the_binary_but_never_be_the_tauri_app() {
    let d = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(d.path()).unwrap();
    let [preview, renamed, tauri, other] =
        ["Preview.app", "Final.app", "Tauri.app", "Other.app"].map(|n| root.join(n));
    signed_app(&preview, "claudette-egui", Some("999.1.1"));
    signed_app(&renamed, "claudette-app", Some("999.1.2"));
    signed_app(&tauri, "claudette-app", None);
    signed_app(&other, "something-else", Some("999.1.2"));

    let id = Ok("com.claudette.app".to_string());
    assert_eq!(check_incoming(&preview, &renamed, "999.1.2"), id);
    assert_eq!(check_incoming(&renamed, &preview, "999.1.1"), id);
    assert!(check_incoming(&preview, &renamed, "999.1.3").is_err());
    assert!(check_incoming(&preview, &tauri, "999.1.2").is_err());
    assert!(check_incoming(&preview, &other, "999.1.2").is_err());

    // Once swapped in, the renamed binary is the one to start.
    let mut record = staged_fixture(&root).probation;
    record.executable_path = preview.join(EXECUTABLE);
    record.target_path = preview.clone();
    assert_eq!(launch_path(&record), preview.join(EXECUTABLE));
    exchange(&preview, &renamed).unwrap();
    assert_eq!(
        launch_path(&record),
        preview.join("Contents/MacOS/claudette-app")
    );
}

/// `scripts/test-package-egui-macos.sh` runs this on the archives it packs.
#[test]
#[ignore = "needs PACKAGED_ARCHIVE and PACKAGED_PUBKEY"]
fn a_packaged_archive_passes_this_updater_and_unpacks_like_tauris() {
    let path = |k| PathBuf::from(std::env::var_os(k).expect(k));
    let archive = path("PACKAGED_ARCHIVE");
    let key = fs::read_to_string(path("PACKAGED_PUBKEY")).unwrap();
    let sig = fs::read_to_string(format!("{}.sig", archive.display())).unwrap();
    verify::verify_file(&key, &sig, &archive, stage::MAX_ARTIFACT_BYTES).unwrap();
    assert!(
        verify::verify_file(
            verify::UPDATER_PUBKEY,
            &sig,
            &archive,
            stage::MAX_ARTIFACT_BYTES
        )
        .is_err()
    );

    let d = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(d.path()).unwrap();
    let ours = stage::extract_app_tarball(&archive, &root.join("ours")).unwrap();
    check_incoming(&ours, &ours, BUILD).unwrap();
    assert_eq!(fs::read_dir(root.join("ours")).unwrap().count(), 1);

    // `tauri-plugin-updater`'s macOS `install_inner`: drop the first
    // component and unpack each entry.
    let theirs = root.join("theirs.app");
    fs::create_dir(&theirs).unwrap();
    let gz = flate2::read::GzDecoder::new(fs::File::open(&archive).unwrap());
    for entry in tar::Archive::new(gz).entries().unwrap() {
        let mut entry = entry.unwrap();
        let to: PathBuf = entry.path().unwrap().iter().skip(1).collect();
        let to = theirs.join(to);
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        entry.unpack(&to).unwrap();
    }
    check_incoming(&theirs, &ours, BUILD).unwrap();
}

#[test]
fn installing_needs_confirmation_and_rechecks_activity_before_swapping() {
    let d = tempfile::tempdir().unwrap();
    let mut s = AppState::default();
    s.updater.phase = Phase::Staged(Box::new(offer(d.path())));
    confirm(&mut s, false);
    assert!(matches!(
        s.confirm.take().unwrap().action,
        Action::Updater(UpdaterAction::InstallConfirmed {
            when_idle: false,
            ..
        })
    ));
    begin(&mut s, "other-version", false);
    assert!(s.outbox.is_empty());
    begin(&mut s, "999.1.2", false);
    assert!(matches!(
        s.outbox.last(),
        Some(crate::backend::Command::Updater(UpdaterCmd::Prepare(_)))
    ));
    s.remote.host.running = true;
    finish(&mut s, Ok(std::sync::Arc::new(staged_fixture(d.path()))));
    assert!(s.updater.restart.is_none());
    assert!(matches!(s.updater.phase, Phase::Failed { .. }));
    assert!(!boot_probation::sentinel_path(d.path()).exists());
    assert_eq!(
        fs::read_to_string(d.path().join("Current.app").join(EXECUTABLE)).unwrap(),
        "old"
    );
}

#[test]
fn one_click_downloads_verifies_and_installs_without_a_second_prompt() {
    let d = tempfile::tempdir().unwrap();
    let mut s = AppState::default();
    let available = crate::backend::updater::manifest::Offer {
        version: "999.1.2".into(),
        notes: None,
        pub_date: None,
        stageable: true,
        platform_key: manifest::current_candidates()[0].clone(),
        url: "https://example.invalid/Native.app.tar.gz".into(),
        signature: String::new(),
        sha256: None,
    };
    s.updater.phase = Phase::Available(Box::new(available));
    now(&mut s, false);
    assert!(s.confirm.is_none());
    assert!(matches!(s.updater.phase, Phase::Downloading { .. }));
    crate::backend::updater::apply_update(
        &mut s,
        crate::backend::updater::UpdaterUpdate::Staged(Ok(offer(d.path()))),
    );
    assert!(matches!(
        s.updater.phase,
        Phase::Preparing { when_idle: false }
    ));
    assert_eq!(s.updater.intent, None);

    // Busy: "Install Now" says why and downloads nothing; idle queues.
    s.updater.phase = Phase::Staged(Box::new(offer(d.path())));
    s.remote.host.running = true;
    now(&mut s, false);
    assert!(matches!(s.updater.phase, Phase::Staged(_)));
    now(&mut s, true);
    assert!(matches!(s.updater.phase, Phase::Waiting(_)));
}

#[test]
fn successful_boot_cleans_only_the_matching_private_backup() {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().canonicalize().unwrap();
    let record = staged_fixture(&root).activate().unwrap();
    let old = record.backup_path.as_ref().unwrap();
    let dir = old.parent().unwrap();
    let marker = dir.join(".claudette-egui");
    let extra = dir.join("unrelated");
    fs::write(&extra, "keep").unwrap();
    clean_previous(&root, &record);
    assert!(old.exists());
    fs::write(&marker, &record.created_at).unwrap();
    clean_previous(&root.join("Current.app"), &record);
    assert!(old.exists());
    let link = root.join(".claudette-previous-abcdef");
    std::os::unix::fs::symlink(dir, &link).unwrap();
    let mut other = record.clone();
    other.backup_path = Some(link.join("Previous.app"));
    clean_previous(&root, &other);
    assert!(old.exists());
    fs::remove_file(&link).unwrap();
    clean_previous(&root, &record);
    assert!(!old.exists() && !marker.exists());
    assert_eq!(fs::read_to_string(extra).unwrap(), "keep");
    assert_eq!(fs::read_to_string(record.executable_path).unwrap(), "new");
}

#[test]
fn idle_installation_can_be_cancelled_and_only_begins_once() {
    let d = tempfile::tempdir().unwrap();
    let mut s = AppState {
        hydrated: true,
        ..Default::default()
    };
    s.updater.phase = Phase::Staged(Box::new(offer(d.path())));
    s.updater.channel = Some("stable".into());
    s.remote.host.running = true;
    confirm(&mut s, false);
    assert!(s.confirm.is_none());
    confirm(&mut s, true);
    assert!(matches!(
        s.confirm.take().unwrap().action,
        Action::Updater(UpdaterAction::InstallConfirmed {
            when_idle: true,
            ..
        })
    ));
    begin(&mut s, "999.1.2", true);
    assert!(matches!(s.updater.phase, Phase::Waiting(_)));
    assert!(s.updater.phase.locks_channel());
    assert!(s.outbox.is_empty());
    cancel(&mut s);
    s.remote.host.running = false;
    run_waiting(&mut s);
    assert!(matches!(s.updater.phase, Phase::Staged(_)));
    assert!(!s.updater.phase.locks_channel());
    assert!(s.outbox.is_empty());
    s.remote.host.running = true;
    begin(&mut s, "999.1.2", true);
    s.remote.host.running = false;
    s.settings.insert("update_channel".into(), "nightly".into());
    run_waiting(&mut s);
    assert!(s.outbox.is_empty());
    assert!(matches!(s.updater.phase, Phase::Staged(_)));
    s.settings.clear();
    begin(&mut s, "999.1.2", true);
    run_waiting(&mut s);
    assert_eq!(s.outbox.len(), 1);
    assert!(matches!(
        s.updater.phase,
        Phase::Preparing { when_idle: true }
    ));
}
