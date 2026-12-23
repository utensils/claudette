use super::*;
use std::cell::RefCell;

/// A throwaway key pair: `minisign -G -W`, used for nothing else.
const PUBKEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXkgQ0I2NTNENkIyREQ0RDAwMgpSV1FDME5RdGF6MWx5L3UwY29IZnBPRFJuaG1wNitUOEpCMTluL1FEWXQyNVNLbkphOWRMcDZsRgo=";
const DEB_SIG: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIG1pbmlzaWduIHNlY3JldCBrZXkKUlVRQzBOUXRhejFseTR1UW5nVXNlZ1JuSmQyYnFxa3JaK1diV3l4bEhQQ291ai92eUR3ZUFyTnBuWXdhczN5dEt5Q2JtQjlVSmE4NHI3bEQvakZWRmxpWnJ3TmhGY3N2M2dNPQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk3OTA1MDE3CWZpbGU6ZGViCWhhc2hlZAowVUlOdFpxYTN5d1Y4NzRMWXBjOWEySWxmSG92THJPTTlmdHJUN1dYZXgwNVhEVTYrWjJqOEsvUXZoUWhCTjFXekJUNHNGbVhGejIzME9LemRzNHJDdz09Cg==";
const EXE_SIG: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IHNpZ25hdHVyZSBmcm9tIG1pbmlzaWduIHNlY3JldCBrZXkKUlVRQzBOUXRhejFseS91aDhwR1lZb3FvdE1qREEzSXpJQkQ2aFhFdFFvY2JaUlJKODFoYzJJaGpNSTZkeGpJSzR0YWtzNFEvM1grMXp6RWF4Tmp5OTRZeXQ2TDFqbGYzcWd3PQp0cnVzdGVkIGNvbW1lbnQ6IHRpbWVzdGFtcDoxNzk3OTA1MDE3CWZpbGU6ZXhlCWhhc2hlZApBbUdwNVk2TDV3YUh0R0JRclVCb3NyN0pHQzE1QTNwdkVNRW4wSzBEV2c2M0ZhemN4aUVvUldjNGl1QzNRVFV6bWU5MGcxc3VSODBhUzQyQUN5VFZEQT09Cg==";
const DEB: &[u8] = b"!<arch>\ndebian-binary   test package\n";
const EXE: &[u8] = b"MZ test setup\n";

fn staged(data: &Path, name: &str, body: &[u8], signature: &str) -> stage::StagedUpdate {
    let version = "999.1.2";
    let dir = stage::stage_dir(data, version);
    fs::create_dir_all(&dir).unwrap();
    let artifact = dir.join(name);
    fs::write(&artifact, body).unwrap();
    stage::StagedUpdate {
        version: version.into(),
        platform_key: manifest::current_candidates()[0].clone(),
        url: format!("https://example.invalid/{name}"),
        sha256: stage::hash_file(&artifact).unwrap(),
        artifact,
        dir,
        extracted: None,
        bytes: body.len() as u64,
        staged_at: String::new(),
        signature: signature.into(),
    }
}

type Call = (String, Vec<String>, Option<String>);

/// Answers each program as scripted and records the calls.
#[derive(Default)]
struct Fake {
    succeeds: Vec<&'static str>,
    calls: RefCell<Vec<Call>>,
}

impl Runner for Fake {
    fn run(
        &self,
        program: &str,
        args: &[&OsStr],
        input: Option<&str>,
    ) -> std::io::Result<(bool, String)> {
        let args = args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        self.calls
            .borrow_mut()
            .push((program.into(), args, input.map(str::to_owned)));
        Ok((self.succeeds.contains(&program), "secret\n".into()))
    }
}

impl Fake {
    fn programs(&self) -> Vec<String> {
        self.calls.borrow().iter().map(|c| c.0.clone()).collect()
    }
}

fn deb(data: &Path) -> Prepared {
    let st = staged(data, "Claudette_999.1.2_amd64.deb", DEB, DEB_SIG);
    prepare_in(&st, Package::Deb, Path::new(DEB_EXECUTABLE), data, PUBKEY).unwrap()
}

fn deb_install_args(file: &str, use_apt: bool) -> Vec<&str> {
    if use_apt {
        vec![
            "apt-get",
            "-o",
            "APT::Sandbox::User=root",
            "install",
            "-y",
            file,
        ]
    } else {
        vec!["dpkg", "-i", file]
    }
}

#[test]
fn a_deb_installs_through_pkexec_with_the_probation_record_written_first() {
    let d = tempfile::tempdir().unwrap();
    let fake = Fake {
        succeeds: vec!["pkexec"],
        ..Default::default()
    };
    let ready = deb(d.path());
    let restart = apply_with(&ready, &fake, vec![]).unwrap();
    assert!(restart.installed());
    let calls = fake.calls.borrow();
    let file = ready.file.to_string_lossy().into_owned();
    let use_apt = Path::new("/usr/bin/apt-get").is_file();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].1, deb_install_args(&file, use_apt));
    let record: BootProbation = serde_json::from_slice(
        &fs::read(boot_probation::sentinel_path(&ready.record.data_dir)).unwrap(),
    )
    .unwrap();
    assert_eq!(record.install_kind, InstallKind::LinuxAppImage);
    assert_eq!(record.executable_path, Path::new(DEB_EXECUTABLE));
    assert!(record.backup_path.is_none() && record.backup_error.is_some());
}

#[test]
fn a_refused_pkexec_falls_back_to_a_password_box_then_plain_sudo() {
    let d = tempfile::tempdir().unwrap();
    let fake = Fake {
        succeeds: vec!["kdialog", "sudo"],
        ..Default::default()
    };
    let ready = deb(d.path());
    let file = ready.file.to_string_lossy().into_owned();
    apply_with(&ready, &fake, vec![]).unwrap();
    assert_eq!(fake.programs(), ["pkexec", "zenity", "kdialog", "sudo"]);
    let calls = fake.calls.borrow();
    let use_apt = Path::new("/usr/bin/apt-get").is_file();
    let mut expected = vec!["-S"];
    expected.extend(deb_install_args(&file, use_apt));
    assert_eq!(calls[3].1, expected);
    assert_eq!(calls[3].2.as_deref(), Some("secret"));
}

#[test]
fn a_failed_install_leaves_no_probation_record() {
    let d = tempfile::tempdir().unwrap();
    let ready = deb(d.path());
    let fake = Fake::default();
    let error = apply_with(&ready, &fake, vec![]).unwrap_err();
    let expected_hint = if Path::new("/usr/bin/apt-get").is_file() {
        "sudo apt-get install"
    } else {
        "sudo dpkg -i"
    };
    assert!(error.contains(expected_hint), "{error}");
    assert_eq!(fake.programs(), ["pkexec", "zenity", "kdialog", "sudo"]);
    assert!(!boot_probation::sentinel_path(&ready.record.data_dir).exists());
}

#[test]
fn install_deb_with_covers_both_apt_get_and_dpkg_paths() {
    let file = Path::new("/tmp/Claudette_999.1.2_amd64.deb");
    for use_apt in [true, false] {
        let ok = Fake {
            succeeds: vec!["pkexec"],
            ..Default::default()
        };
        install_deb_with(&ok, file, use_apt).unwrap();
        assert_eq!(
            ok.calls.borrow()[0].1,
            deb_install_args(file.to_str().unwrap(), use_apt)
        );

        let fail = Fake::default();
        let err = install_deb_with(&fail, file, use_apt).unwrap_err();
        let hint = if use_apt {
            "sudo apt-get install"
        } else {
            "sudo dpkg -i"
        };
        assert!(err.contains(hint), "{err}");
    }
}

#[test]
fn the_setup_is_run_later_with_the_updater_flags_and_the_folder_is_backed_up() {
    let d = tempfile::tempdir().unwrap();
    let data = d.path().join("data");
    let folder = d.path().join("Claudette");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("uninstall.exe"), "u").unwrap();
    fs::write(folder.join("claudette-app.exe"), "old").unwrap();
    let st = staged(&data, "Claudette_999.1.2_x64-setup.exe", EXE, EXE_SIG);
    let exe = folder.join("claudette-app.exe");
    let ready = prepare_in(&st, Package::Nsis, &exe, &data, PUBKEY).unwrap();
    let fake = Fake::default();
    let restart = apply_with(&ready, &fake, vec!["--no-background".into()]).unwrap();
    assert!(fake.programs().is_empty());
    assert!(!restart.installed());
    let (setup, args) = restart.installer.clone().unwrap();
    assert_eq!(args, ["/P", "/R", "/UPDATE", "/ARGS", "--no-background"]);
    let record = restart.record.clone();
    assert_eq!(record.install_kind, InstallKind::WindowsInstallDir);
    assert!(boot_probation::owns(&record, &exe));
    let backup = record.backup_path.clone().unwrap();
    assert_eq!(
        fs::read_to_string(backup.join("claudette-app.exe")).unwrap(),
        "old"
    );
    ready.keep();
    assert!(setup.is_file() && backup.is_dir());
    clean_previous(&record.data_dir, &record);
    assert!(!backup.exists());
}

#[test]
fn a_portable_copys_folder_is_never_backed_up_or_restored_over() {
    let d = tempfile::tempdir().unwrap();
    let portable = d.path().join("portable");
    let local_app = d.path().join("LocalAppData");
    fs::create_dir_all(&portable).unwrap();
    let st = staged(d.path(), "Claudette_999.1.2_x64-setup.exe", EXE, EXE_SIG);
    let exe = portable.join("claudette-app.exe");
    let prev = std::env::var_os("LOCALAPPDATA");
    // SAFETY: scoped test-only env restore.
    unsafe { std::env::set_var("LOCALAPPDATA", &local_app) };
    let ready = prepare_in(&st, Package::Nsis, &exe, d.path(), PUBKEY).unwrap();
    unsafe {
        match prev {
            Some(v) => std::env::set_var("LOCALAPPDATA", v),
            None => std::env::remove_var("LOCALAPPDATA"),
        }
    }
    assert!(ready.record.backup_path.is_none());
    let expected_dir = local_app.join("Claudette");
    assert_eq!(ready.record.target_path, expected_dir);
    let installed_exe = expected_dir.join("claudette-app.exe");
    assert_eq!(ready.record.executable_path, installed_exe);
    assert!(boot_probation::owns(&ready.record, &installed_exe));
}

#[test]
fn the_registry_names_the_installed_copys_folder() {
    let line = |v: &str| {
        format!("\r\nHKEY_CURRENT_USER\\...\\Claudette\r\n    UninstallString    {v}\r\n")
    };
    for value in [
        "REG_SZ    \"/apps/My Claudette/uninstall.exe\"",
        "REG_SZ    /apps/My Claudette/uninstall.exe",
        "REG_EXPAND_SZ    \"/apps/My Claudette/uninstall.exe\"",
    ] {
        assert_eq!(
            parse_uninstall_dir(&line(value)).as_deref(),
            Some(Path::new("/apps/My Claudette")),
            "{value}"
        );
    }
    assert_eq!(parse_uninstall_dir("ERROR: not found"), None);
}

#[test]
fn apt_deb_install_passes_root_sandbox_flag_for_private_slot() {
    let d = tempfile::tempdir().unwrap();
    let ready = deb(d.path());
    let fake = Fake {
        succeeds: vec!["pkexec"],
        ..Default::default()
    };
    install_deb_with(&fake, &ready.file, true).unwrap();
    let calls = fake.calls.borrow();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].1,
        [
            "apt-get",
            "-o",
            "APT::Sandbox::User=root",
            "install",
            "-y",
            &ready.file.to_string_lossy()
        ]
    );
}

#[test]
fn only_a_signed_installer_of_this_platform_is_prepared() {
    let d = tempfile::tempdir().unwrap();
    let data = d.path();
    let exe = Path::new(DEB_EXECUTABLE);
    let prepare = |st: &stage::StagedUpdate| prepare_in(st, Package::Deb, exe, data, PUBKEY);
    let good = staged(data, "a.deb", DEB, DEB_SIG);
    assert!(eligible(&good, Package::Deb));
    assert!(!eligible(&good, Package::Nsis));
    // Changed after it was staged, then signed for another file.
    fs::write(&good.artifact, b"!<arch>\ndebian-binary   evil package\n").unwrap();
    assert!(prepare(&good).is_err());
    assert!(prepare(&staged(data, "a.deb", DEB, EXE_SIG)).is_err());
    // Signed, but not a package.
    let wrong = prepare(&staged(data, "a.deb", EXE, EXE_SIG)).unwrap_err();
    assert!(wrong.contains("not an installer"), "{wrong}");
    assert!(!boot_probation::sentinel_path(data).exists());
}

#[test]
fn only_the_copy_dpkg_installed_counts_as_a_package_install() {
    let d = tempfile::tempdir().unwrap();
    let list = d.path().join("claudette.list");
    assert!(!deb_install(Path::new(DEB_EXECUTABLE), &list));
    fs::write(&list, "").unwrap();
    assert!(deb_install(Path::new(DEB_EXECUTABLE), &list));
    assert!(!deb_install(Path::new("/opt/claudette-egui"), &list));
}
