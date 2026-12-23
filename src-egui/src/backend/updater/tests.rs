use std::io::Write;

use base64::Engine;

use super::manifest::{self, Manifest, Offer, Version};
use super::stage::{self, Sink};
use super::verify;
use super::*;

// Throwaway minisign keys made with `minisign -G -W`; only the public
// halves are kept. `artifact.bin.minisig` is a prehashed signature,
// `legacy.bin.minisig` a legacy (`-l`) one over the same bytes.
const TEST_PUB: &str = include_str!("test_fixtures/test.pub");
const OTHER_PUB: &str = include_str!("test_fixtures/other.pub");
const ARTIFACT: &[u8] = include_bytes!("test_fixtures/artifact.bin");
const ARTIFACT_SIG: &str = include_str!("test_fixtures/artifact.bin.minisig");
const LEGACY_SIG: &str = include_str!("test_fixtures/legacy.bin.minisig");

/// Tauri's encoding: base64 of the key / `.minisig` text.
fn b64(text: &str) -> String {
    base64::engine::general_purpose::STANDARD.encode(text)
}

fn sha_hex(bytes: &[u8]) -> String {
    use sha2::Digest;
    hex::encode(sha2::Sha256::digest(bytes))
}

/// The shape `scripts/build-updater-manifest.sh` emits.
fn sample_manifest(version: &str) -> String {
    format!(
        r#"{{
  "version": "{version}",
  "notes": "",
  "pub_date": "2026-12-20T03:00:00.000Z",
  "platforms": {{
    "darwin-aarch64": {{"signature": "c2ln", "url": "https://github.com/utensils/claudette/releases/download/v{version}/Claudette_aarch64.app.tar.gz"}},
    "darwin-aarch64-app": {{"signature": "c2ln", "url": "https://github.com/utensils/claudette/releases/download/v{version}/Claudette_aarch64.app.tar.gz"}},
    "linux-x86_64": {{"signature": "c2ln", "url": "https://example.invalid/claudette_amd64.deb"}},
    "linux-x86_64-deb": {{"signature": "c2ln", "url": "https://example.invalid/claudette_amd64.deb"}},
    "windows-x86_64-nsis": {{"signature": "c2ln", "url": "https://example.invalid/Claudette_x64-setup.exe", "sha256": "ABCD"}},
    "darwin-aarch64-egui": {{"signature": "c2ln", "url": "https://example.invalid/claudette-egui-preview-aarch64.tar.gz", "sha256": "EE"}}
  }}
}}"#
    )
}

fn offer(url: &str, signature: String, sha256: Option<String>) -> Offer {
    Offer {
        version: "0.31.0".into(),
        notes: None,
        pub_date: None,
        stageable: true,
        platform_key: "darwin-aarch64-egui".into(),
        url: url.into(),
        signature,
        sha256,
    }
}

// ---------------------------------------------------------------- manifest

#[test]
fn parses_the_tauri_manifest_shape() {
    let m: Manifest = manifest::parse_manifest(sample_manifest("0.31.0").as_bytes()).unwrap();
    assert_eq!(m.version, "0.31.0");
    assert_eq!(m.platforms.len(), 6);
    assert_eq!(
        m.platforms["windows-x86_64-nsis"].sha256.as_deref(),
        Some("ABCD")
    );
    assert!(m.platforms["darwin-aarch64"].sha256.is_none());
    assert!(manifest::parse_manifest(b"{\"version\": 1}").is_err());
    assert!(manifest::parse_manifest(b"not json").is_err());
}

fn tauri_only_manifest(version: &str) -> Manifest {
    let mut m = manifest::parse_manifest(sample_manifest(version).as_bytes()).unwrap();
    m.platforms.retain(|k, _| !k.ends_with("-egui"));
    m
}

#[test]
fn tauri_only_manifest_is_notify_only() {
    let m = tauri_only_manifest("0.31.0");
    for (os, arch) in [
        ("macos", "aarch64"),
        ("linux", "x86_64"),
        ("windows", "x86_64"),
    ] {
        let c = manifest::platform_candidates(os, arch);
        let o = manifest::evaluate(&m, "0.30.0", &c).unwrap().unwrap();
        assert!(!o.stageable, "{os}");
        assert!(o.url.is_empty() && o.signature.is_empty() && o.platform_key.is_empty());
        assert_eq!(o.version, "0.31.0");
    }
    // A preview binary never looks at Tauri's keys.
    for exe in ["Claudette-egui.app/Contents/MacOS/claudette-egui", ""] {
        let c = manifest::candidates_for(exe.as_ref(), "macos", "aarch64", false);
        assert_eq!(c, ["darwin-aarch64-egui"]);
    }
    // This build's own candidates are egui keys only.
    assert!(
        manifest::current_candidates()
            .iter()
            .all(|k| k.ends_with("-egui"))
    );
}

#[test]
fn egui_key_enables_staging() {
    let m = manifest::parse_manifest(sample_manifest("0.31.0").as_bytes()).unwrap();
    let mac = manifest::platform_candidates("macos", "arm64");
    assert_eq!(mac, ["darwin-aarch64-egui"]);
    let o = manifest::evaluate(&m, "0.30.0", &mac).unwrap().unwrap();
    assert!(o.stageable);
    assert_eq!(o.platform_key, "darwin-aarch64-egui");
    assert!(o.url.contains("claudette-egui-preview"));
    assert_eq!(o.sha256.as_deref(), Some("EE"));
    assert!(o.notes.is_none(), "empty notes are dropped");
    // No egui entry for this platform: notify-only, not an error.
    let o = manifest::evaluate(
        &m,
        "0.30.0",
        &manifest::platform_candidates("linux", "x86_64"),
    )
    .unwrap()
    .unwrap();
    assert!(!o.stageable);
}

/// The final binary also reads the keys installed Tauri apps read, in their order
/// (`tauri-plugin-updater`), behind this shell's own.
#[test]
fn the_final_binary_reads_the_standard_keys_after_its_own() {
    let keys = |exe: &str, os, appimage| {
        manifest::candidates_for(exe.as_ref(), os, "x86_64", appimage).join(" ")
    };
    let mac = "/Applications/Claudette.app/Contents/MacOS/claudette-app";
    assert_eq!(
        keys(mac, "macos", false),
        "darwin-x86_64-egui darwin-x86_64-app darwin-x86_64"
    );
    assert_eq!(
        keys("/usr/bin/claudette-app", "linux", false),
        "linux-x86_64-egui linux-x86_64-deb linux-x86_64"
    );
    assert_eq!(
        keys("claudette-app", "linux", true),
        "linux-x86_64-egui linux-x86_64-appimage linux-x86_64"
    );
    assert_eq!(
        keys("claudette-app.exe", "windows", false),
        "windows-x86_64-egui windows-x86_64-nsis windows-x86_64"
    );

    let c = manifest::candidates_for(mac.as_ref(), "macos", "aarch64", false);
    let picked = |m: &Manifest| {
        let o = manifest::evaluate(m, "0.30.0", &c).unwrap().unwrap();
        assert!(o.stageable && !o.url.is_empty());
        o.platform_key
    };
    let mut m = manifest::parse_manifest(sample_manifest("0.31.0").as_bytes()).unwrap();
    assert_eq!(picked(&m), "darwin-aarch64-egui");
    m.platforms.remove("darwin-aarch64-egui");
    assert_eq!(picked(&m), "darwin-aarch64-app");
    m.platforms.remove("darwin-aarch64-app");
    assert_eq!(picked(&m), "darwin-aarch64");
}

#[test]
fn evaluate_is_none_when_not_newer() {
    let m = manifest::parse_manifest(sample_manifest("0.30.0").as_bytes()).unwrap();
    let c = manifest::platform_candidates("linux", "x86_64");
    assert_eq!(manifest::evaluate(&m, "0.30.0", &c).unwrap(), None);
    assert_eq!(manifest::evaluate(&m, "0.31.0", &c).unwrap(), None);
    // No platform entry is needed to say "up to date".
    assert_eq!(manifest::evaluate(&m, "0.30.0", &[]).unwrap(), None);
    assert!(manifest::evaluate(&m, "garbage", &c).is_err());
}

#[test]
fn current_candidates_are_egui_keys() {
    let c = manifest::current_candidates();
    let last = c.last().unwrap();
    assert!(
        ["darwin-", "linux-", "windows-"]
            .iter()
            .any(|p| last.starts_with(p))
            && last.ends_with("-egui"),
        "{last}"
    );
}

#[test]
fn channels_map_to_endpoints() {
    assert_eq!(
        manifest::endpoints("stable", vec!["x".into()]),
        [manifest::STABLE_URL]
    );
    assert_eq!(manifest::endpoints("bogus", vec![]), [manifest::STABLE_URL]);
    assert_eq!(
        manifest::endpoints("nightly", vec!["https://a/latest.json".into()]),
        ["https://a/latest.json", manifest::NIGHTLY_URL]
    );
    assert_eq!(
        manifest::endpoints("nightly", vec![manifest::NIGHTLY_URL.into()]),
        [manifest::NIGHTLY_URL]
    );
}

#[test]
fn nightly_discovery_filters_and_orders_releases() {
    let body = r#"[
      {"tag_name":"v0.30.0","draft":false,"prerelease":false,"published_at":"2026-12-01T00:00:00Z"},
      {"tag_name":"nightly-staging","draft":false,"prerelease":true,"published_at":"2026-12-20T00:00:00Z"},
      {"tag_name":"nightly","draft":false,"prerelease":true,"published_at":"2026-12-19T00:00:00Z"},
      {"tag_name":"nightly-2026-12-18","draft":true,"prerelease":true,"published_at":"2026-12-18T12:00:00Z"},
      {"tag_name":"nightly-2026-12-17","draft":false,"prerelease":true,"published_at":"2026-12-17T00:00:00Z"},
      {"tag_name":"nightly-undated","draft":false,"prerelease":true,"published_at":null}
    ]"#;
    let urls = manifest::nightly_candidate_urls(body, 3);
    let tags: Vec<&str> = urls.iter().map(|u| u.rsplit('/').nth(1).unwrap()).collect();
    assert_eq!(tags, ["nightly", "nightly-2026-12-17", "nightly-undated"]);
    assert_eq!(manifest::nightly_candidate_urls(body, 1).len(), 1);
    assert!(manifest::nightly_candidate_urls(body, 0).is_empty());
    assert!(manifest::nightly_candidate_urls("nope", 3).is_empty());
}

// ------------------------------------------------------------------ semver

fn v(s: &str) -> Version {
    Version::parse(s).unwrap_or_else(|| panic!("{s} should parse"))
}

#[test]
fn semver_orders_releases_and_nightlies() {
    assert!(v("0.31.0") > v("0.30.9"));
    assert!(v("1.0.0") > v("0.99.99"));
    assert!(v("0.30.10") > v("0.30.9"));
    assert_eq!(v("v0.30.0"), v("0.30.0"));
    assert_eq!(v("0.30.0+build.5"), v("0.30.0"));
    // Nightlies: `<next-minor>-dev.<commits>.g<sha>` (nightly.yml).
    assert!(v("0.31.0") > v("0.31.0-dev.4123.gabc1234"));
    assert!(v("0.31.0-dev.4123.gabc1234") > v("0.30.0"));
    assert!(v("0.31.0-dev.4124.g0000000") > v("0.31.0-dev.4123.gfffffff"));
    // Numeric identifiers compare numerically, not as text.
    assert!(v("0.31.0-dev.10.ga") > v("0.31.0-dev.9.ga"));
    // SemVer §11: numeric < alphanumeric; a longer prefix-equal list wins.
    assert!(v("1.0.0-alpha.beta") > v("1.0.0-alpha.1"));
    assert!(v("1.0.0-alpha.1") > v("1.0.0-alpha"));
    assert!(v("1.0.0-rc.1") > v("1.0.0-beta.11"));
}

#[test]
fn semver_rejects_malformed_versions() {
    for bad in [
        "",
        "1",
        "1.2",
        "1.2.3.4",
        "1.x.3",
        "1.2.3-",
        "1.2.3-a..b",
        "-1.2.3",
        "1.2.3-a$",
    ] {
        assert!(Version::parse(bad).is_none(), "{bad:?} should not parse");
    }
}

// --------------------------------------------------------------- signatures

#[test]
fn the_release_pubkey_decodes() {
    verify::decode_pubkey(verify::UPDATER_PUBKEY).expect("tauri.conf.json pubkey");
    let raw = base64::engine::general_purpose::STANDARD
        .decode(verify::UPDATER_PUBKEY)
        .unwrap();
    assert!(String::from_utf8(raw).unwrap().contains("256D0ABDCDDDEC9B"));
}

fn write_tmp(dir: &std::path::Path, bytes: &[u8]) -> std::path::PathBuf {
    let p = dir.join("artifact.part");
    std::fs::write(&p, bytes).unwrap();
    p
}

#[test]
fn prehashed_and_legacy_signatures_verify() {
    let tmp = tempfile::tempdir().unwrap();
    let p = write_tmp(tmp.path(), ARTIFACT);
    verify::verify_file(&b64(TEST_PUB), &b64(ARTIFACT_SIG), &p, 1 << 20).unwrap();
    verify::verify_file(&b64(TEST_PUB), &b64(LEGACY_SIG), &p, 1 << 20).unwrap();
}

#[test]
fn signature_failures_are_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    let mut tampered = ARTIFACT.to_vec();
    tampered[0] ^= 1;
    let p = write_tmp(tmp.path(), &tampered);
    for sig in [ARTIFACT_SIG, LEGACY_SIG] {
        let err = verify::verify_file(&b64(TEST_PUB), &b64(sig), &p, 1 << 20).unwrap_err();
        assert!(err.contains("signature verification failed"), "{err}");
    }
    let good = write_tmp(tmp.path(), ARTIFACT);
    // Signed by a different key.
    assert!(verify::verify_file(&b64(OTHER_PUB), &b64(ARTIFACT_SIG), &good, 1 << 20).is_err());
    // The production key didn't sign the fixture.
    assert!(
        verify::verify_file(verify::UPDATER_PUBKEY, &b64(ARTIFACT_SIG), &good, 1 << 20).is_err()
    );
    // Not base64 / not a signature.
    assert!(verify::verify_file(&b64(TEST_PUB), "%%%", &good, 1 << 20).is_err());
    assert!(verify::verify_file(&b64(TEST_PUB), &b64("junk"), &good, 1 << 20).is_err());
    // A legacy signature is read whole, so the cap applies.
    let err = verify::verify_file(&b64(TEST_PUB), &b64(LEGACY_SIG), &good, 4).unwrap_err();
    assert!(err.contains("size limit"), "{err}");
}

#[test]
fn digests_compare_case_insensitively() {
    let hex = sha_hex(ARTIFACT);
    verify::check_digest(&hex.to_uppercase(), &hex).unwrap();
    verify::check_digest(&format!("sha256:{hex}"), &hex).unwrap();
    assert!(
        verify::check_digest(&"0".repeat(64), &hex)
            .unwrap_err()
            .contains("sha256 mismatch")
    );
}

// ------------------------------------------------------------------ staging

#[test]
fn sink_enforces_the_size_cap_and_hashes() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("x.part");
    let mut sink = Sink::create(&path, 10).unwrap();
    sink.write(b"hello").unwrap();
    sink.write(b"world").unwrap();
    let err = sink.write(b"!").unwrap_err();
    assert!(err.contains("limit"), "{err}");
    assert_eq!(sink.written(), 10);
    let (n, hex) = sink.finish().unwrap();
    assert_eq!(n, 10);
    assert_eq!(hex, sha_hex(b"helloworld"));
    assert_eq!(std::fs::read(&path).unwrap(), b"helloworld");
}

#[test]
fn part_files_are_exclusive_private_and_unique() {
    let tmp = tempfile::tempdir().unwrap();
    let a = stage::part_path(tmp.path(), "a.bin");
    let b = stage::part_path(tmp.path(), "a.bin");
    assert_ne!(a, b);
    assert!(a.to_string_lossy().ends_with(".part"));
    assert!(
        a.to_string_lossy()
            .contains(&std::process::id().to_string())
    );

    let sink = Sink::create(&a, 10).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&a).unwrap().permissions().mode();
        assert_eq!(mode & 0o077, 0, "part is private: {mode:o}");
    }
    drop(sink);

    // A stale file is replaced, not appended to.
    std::fs::write(&b, b"stale").unwrap();
    let mut sink = Sink::create(&b, 10).unwrap();
    sink.write(b"x").unwrap();
    sink.finish().unwrap();
    assert_eq!(std::fs::read(&b).unwrap(), b"x");

    // A planted symlink is unlinked, never written through.
    #[cfg(unix)]
    {
        let victim = tmp.path().join("victim");
        std::fs::write(&victim, b"keep").unwrap();
        let c = stage::part_path(tmp.path(), "a.bin");
        std::os::unix::fs::symlink(&victim, &c).unwrap();
        let mut sink = Sink::create(&c, 10).unwrap();
        sink.write(b"new").unwrap();
        sink.finish().unwrap();
        assert_eq!(std::fs::read(&victim).unwrap(), b"keep");
        assert!(
            !std::fs::symlink_metadata(&c)
                .unwrap()
                .file_type()
                .is_symlink()
        );
    }

    stage::remove_stale_parts(tmp.path());
    assert!(!a.exists() && !b.exists());
}

#[test]
fn staging_paths_are_confined_to_the_updates_dir() {
    let d = std::path::Path::new("/data");
    assert_eq!(
        stage::stage_dir(d, "0.31.0-dev.12.gabc"),
        std::path::Path::new("/data/updates/0.31.0-dev.12.gabc")
    );
    for hostile in ["..", ".", "", "previous", "../../etc", "a/b"] {
        let dir = stage::stage_dir(d, hostile);
        assert_eq!(dir.parent().unwrap(), std::path::Path::new("/data/updates"));
        let name = dir.file_name().unwrap().to_str().unwrap();
        assert!(
            !name.chars().all(|c| c == '.') && name != "previous" && !name.contains('/'),
            "{hostile:?} -> {name:?}"
        );
    }
    assert_eq!(
        stage::artifact_name("https://x.test/dl/v1/Claudette_aarch64.app.tar.gz?a=1"),
        "Claudette_aarch64.app.tar.gz"
    );
    assert_eq!(stage::artifact_name("https://x.test/"), "update.bin");
    assert_eq!(stage::artifact_name("not a url"), "update.bin");
    assert!(stage::checked_url("http://x.test/a").is_err());
    assert!(stage::checked_url("https://x.test/a").is_ok());
}

fn stage_part(data: &std::path::Path, o: &Offer, bytes: &[u8]) -> std::path::PathBuf {
    let dir = stage::stage_dir(data, &o.version);
    std::fs::create_dir_all(&dir).unwrap();
    let part = dir.join(format!("{}.part", stage::artifact_name(&o.url)));
    std::fs::write(&part, bytes).unwrap();
    part
}

#[test]
fn finalize_stages_a_verified_artifact_and_records_it() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path();
    // A stale staged version and Tauri's backup root.
    std::fs::create_dir_all(data.join("updates/0.30.5")).unwrap();
    std::fs::create_dir_all(data.join("updates/previous/0.30.0")).unwrap();

    let sha = sha_hex(ARTIFACT);
    let o = offer(
        "https://x.test/Claudette_aarch64.bin",
        b64(ARTIFACT_SIG),
        Some(sha.clone()),
    );
    let part = stage_part(data, &o, ARTIFACT);
    let st = stage::finalize(data, &o, &part, ARTIFACT.len() as u64, &sha, &b64(TEST_PUB)).unwrap();
    assert_eq!(
        st.artifact,
        data.join("updates/0.31.0/Claudette_aarch64.bin")
    );
    assert_eq!(std::fs::read(&st.artifact).unwrap(), ARTIFACT);
    assert!(!part.exists());
    assert_eq!(st.sha256, sha);
    assert!(st.extracted.is_none());
    assert!(!data.join("updates/0.30.5").exists(), "stale stage pruned");
    assert!(
        data.join("updates/previous/0.30.0").exists(),
        "backups kept"
    );

    let pk = b64(TEST_PUB);
    assert_eq!(stage::load_staged(data, &o, &pk), Some(st.clone()));
    let mut other = o.clone();
    other.version = "0.32.0".into();
    assert_eq!(stage::load_staged(data, &other, &pk), None);
    std::fs::remove_file(&st.artifact).unwrap();
    assert_eq!(stage::load_staged(data, &o, &pk), None);
}

fn staged_fixture(data: &std::path::Path) -> (Offer, StagedUpdate) {
    let sha = sha_hex(ARTIFACT);
    let o = offer("https://x.test/a.bin", b64(ARTIFACT_SIG), Some(sha.clone()));
    let part = stage_part(data, &o, ARTIFACT);
    let st = stage::finalize(data, &o, &part, ARTIFACT.len() as u64, &sha, &b64(TEST_PUB)).unwrap();
    (o, st)
}

#[test]
fn cached_staged_update_is_reverified() {
    let pk = b64(TEST_PUB);
    // Tampered bytes: signature fails, the stage is discarded.
    let tmp = tempfile::tempdir().unwrap();
    let (o, st) = staged_fixture(tmp.path());
    assert!(stage::load_staged(tmp.path(), &o, &pk).is_some());
    let mut bad = ARTIFACT.to_vec();
    bad[3] ^= 0x20;
    std::fs::write(&st.artifact, bad).unwrap();
    assert_eq!(stage::load_staged(tmp.path(), &o, &pk), None);
    assert!(!st.dir.exists(), "tampered stage is discarded");

    // Wrong key: signature rejected.
    let tmp = tempfile::tempdir().unwrap();
    let (o, st) = staged_fixture(tmp.path());
    assert_eq!(stage::load_staged(tmp.path(), &o, &b64(OTHER_PUB)), None);
    assert!(!st.dir.exists());

    // Valid signature but a record whose digest was edited.
    let tmp = tempfile::tempdir().unwrap();
    let (o, st) = staged_fixture(tmp.path());
    let mut rec = st.clone();
    rec.sha256 = "0".repeat(64);
    std::fs::write(
        st.dir.join("staged.json"),
        serde_json::to_vec(&rec).unwrap(),
    )
    .unwrap();
    assert_eq!(stage::load_staged(tmp.path(), &o, &pk), None);
    assert!(!st.dir.exists());

    // Notify-only offers never load a stage.
    let tmp = tempfile::tempdir().unwrap();
    let (mut o, st) = staged_fixture(tmp.path());
    o.stageable = false;
    assert_eq!(stage::load_staged(tmp.path(), &o, &pk), None);
    assert!(st.dir.exists());
}

#[test]
fn finalize_rejects_bad_signatures_and_digests() {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path();
    let sha = sha_hex(ARTIFACT);

    let mut tampered = ARTIFACT.to_vec();
    tampered[3] ^= 0x20;
    let o = offer("https://x.test/a.bin", b64(ARTIFACT_SIG), None);
    let part = stage_part(data, &o, &tampered);
    let err = stage::finalize(data, &o, &part, 0, &sha_hex(&tampered), &b64(TEST_PUB)).unwrap_err();
    assert!(err.contains("signature"), "{err}");
    assert!(!part.exists(), "a rejected download is deleted");

    // Good signature, wrong manifest digest.
    let o = offer(
        "https://x.test/a.bin",
        b64(ARTIFACT_SIG),
        Some("0".repeat(64)),
    );
    let part = stage_part(data, &o, ARTIFACT);
    let err = stage::finalize(data, &o, &part, 0, &sha, &b64(TEST_PUB)).unwrap_err();
    assert!(err.contains("sha256 mismatch"), "{err}");
    assert!(!part.exists());
    assert!(!stage::stage_dir(data, "0.31.0").join("a.bin").exists());
}

#[test]
fn app_tarballs_unpack_to_the_bundle() {
    let tmp = tempfile::tempdir().unwrap();
    let archive = tmp.path().join("Claudette_aarch64.app.tar.gz");
    {
        let gz = flate2::write::GzEncoder::new(
            std::fs::File::create(&archive).unwrap(),
            flate2::Compression::fast(),
        );
        let mut tar = tar::Builder::new(gz);
        let body = b"#!/bin/sh\n";
        let mut h = tar::Header::new_gnu();
        h.set_size(body.len() as u64);
        h.set_mode(0o755);
        h.set_cksum();
        tar.append_data(
            &mut h,
            "Claudette.app/Contents/MacOS/claudette-app",
            &body[..],
        )
        .unwrap();
        tar.into_inner().unwrap().finish().unwrap().flush().unwrap();
    }
    let dest = tmp.path().join("extracted");
    let app = stage::extract_app_tarball(&archive, &dest).unwrap();
    assert_eq!(app, dest.join("Claudette.app"));
    assert!(app.join("Contents/MacOS/claudette-app").is_file());
    // Re-extracting replaces the previous copy.
    stage::extract_app_tarball(&archive, &dest).unwrap();

    let empty = tmp.path().join("empty.app.tar.gz");
    {
        let gz = flate2::write::GzEncoder::new(
            std::fs::File::create(&empty).unwrap(),
            flate2::Compression::fast(),
        );
        tar::Builder::new(gz)
            .into_inner()
            .unwrap()
            .finish()
            .unwrap();
    }
    assert!(stage::extract_app_tarball(&empty, &tmp.path().join("e2")).is_err());
}

// ---------------------------------------------------------------- UI state

fn available() -> Offer {
    offer("https://x.test/a.bin", "c2ln".into(), None)
}

#[test]
fn check_and_download_flow() {
    let mut s = AppState::default();
    apply(&mut s, UpdaterAction::Check);
    assert!(matches!(s.updater.phase, Phase::Checking));
    assert!(matches!(
        s.outbox.last(),
        Some(Command::Updater(UpdaterCmd::Check { channel })) if channel == "stable"
    ));
    // A second click while checking sends nothing.
    let sent = s.outbox.len();
    apply(&mut s, UpdaterAction::Check);
    assert_eq!(s.outbox.len(), sent);

    apply_update(
        &mut s,
        UpdaterUpdate::Checked {
            channel: "stable".into(),
            result: Ok(Some((available(), None))),
        },
    );
    assert_eq!(s.updater.phase.version(), Some("0.31.0"));
    apply(&mut s, UpdaterAction::Download);
    assert!(matches!(
        s.outbox.last(),
        Some(Command::Updater(UpdaterCmd::Download { .. }))
    ));
    apply_update(
        &mut s,
        UpdaterUpdate::Progress {
            done: 50,
            total: Some(200),
        },
    );
    assert_eq!(s.updater.phase.percent(), Some(25));
    // A background check mid-download doesn't interrupt it.
    apply_update(
        &mut s,
        UpdaterUpdate::Checked {
            channel: "stable".into(),
            result: Ok(None),
        },
    );
    assert!(matches!(s.updater.phase, Phase::Downloading { .. }));

    apply_update(&mut s, UpdaterUpdate::Staged(Err("sha256 mismatch".into())));
    assert!(matches!(
        s.updater.phase,
        Phase::Failed { download: true, .. }
    ));
    apply(&mut s, UpdaterAction::Dismiss);
    assert!(matches!(s.updater.phase, Phase::Idle));
    assert!(s.updater.dismissed);
}

#[test]
fn background_check_errors_stay_quiet() {
    let mut s = AppState::default();
    start_check(&mut s, false);
    apply_update(
        &mut s,
        UpdaterUpdate::Checked {
            channel: "stable".into(),
            result: Err("offline".into()),
        },
    );
    assert!(matches!(s.updater.phase, Phase::Idle));
    assert!(s.toasts.is_empty());

    apply(&mut s, UpdaterAction::Check);
    apply_update(
        &mut s,
        UpdaterUpdate::Checked {
            channel: "stable".into(),
            result: Err("offline".into()),
        },
    );
    assert!(matches!(
        s.updater.phase,
        Phase::Failed {
            download: false,
            ..
        }
    ));
    // Reported in place on Settings → General (see `check_failure`), not as a toast.
    assert!(s.toasts.is_empty());
}

fn notify_only() -> Offer {
    Offer {
        stageable: false,
        platform_key: String::new(),
        url: String::new(),
        signature: String::new(),
        ..available()
    }
}

#[test]
fn notify_only_offer_never_downloads() {
    let mut s = AppState::default();
    apply_update(
        &mut s,
        UpdaterUpdate::Checked {
            channel: "stable".into(),
            result: Ok(Some((notify_only(), None))),
        },
    );
    assert!(matches!(s.updater.phase, Phase::Available(_)));
    let sent = s.outbox.len();
    apply(&mut s, UpdaterAction::Download);
    assert!(matches!(s.updater.phase, Phase::Available(_)));
    assert_eq!(s.outbox.len(), sent + 1);
    assert!(matches!(
        s.outbox.last(),
        Some(Command::OpenPath { path }) if path == manifest::RELEASES_URL
    ));
    apply(&mut s, UpdaterAction::ViewRelease);
    assert!(matches!(
        s.outbox.last(),
        Some(Command::OpenPath { path }) if path == manifest::RELEASES_URL
    ));
    assert!(
        !s.outbox
            .iter()
            .any(|c| matches!(c, Command::Updater(UpdaterCmd::Download { .. })))
    );
}

#[test]
fn nightly_channel_and_reveal() {
    let mut s = AppState::default();
    s.settings.insert("update_channel".into(), "nightly".into());
    apply(&mut s, UpdaterAction::Check);
    assert!(matches!(
        s.outbox.last(),
        Some(Command::Updater(UpdaterCmd::Check { channel })) if channel == "nightly"
    ));
    let tmp = tempfile::tempdir().unwrap();
    let staged = StagedUpdate {
        version: "0.31.0".into(),
        platform_key: "darwin-aarch64-egui".into(),
        url: "https://x.test/a".into(),
        dir: tmp.path().to_path_buf(),
        artifact: tmp.path().join("a"),
        extracted: None,
        sha256: String::new(),
        bytes: 0,
        staged_at: String::new(),
        signature: String::new(),
    };
    apply_update(
        &mut s,
        UpdaterUpdate::Checked {
            channel: "nightly".into(),
            result: Ok(Some((available(), Some(staged)))),
        },
    );
    assert!(matches!(s.updater.phase, Phase::Staged(_)));
    apply(&mut s, UpdaterAction::Reveal);
    assert!(matches!(
        s.outbox.last(),
        Some(Command::OpenPath { path }) if *path == tmp.path().to_string_lossy()
    ));
    apply(&mut s, UpdaterAction::ViewRelease);
    assert!(matches!(
        s.outbox.last(),
        Some(Command::OpenPath { path }) if path.ends_with("/releases/tag/nightly")
    ));
}

#[test]
fn a_failed_retry_check_keeps_the_banner() {
    let mut s = AppState::default();
    s.updater.phase = Phase::Failed {
        error: "disk full".into(),
        download: true,
    };
    apply(&mut s, UpdaterAction::Download);
    apply_update(
        &mut s,
        UpdaterUpdate::Checked {
            channel: "stable".into(),
            result: Err("offline".into()),
        },
    );
    assert!(matches!(
        &s.updater.phase,
        Phase::Failed { download: true, error } if error == crate::i18n::t("modals", "update_check_failed")
    ));
}
