//! The Linux and Windows packages (`scripts/package-egui-*`): an installed
//! Tauri version is upgraded by them, so the names and paths are contracts.

use std::path::{Path, PathBuf};
use std::process::Stdio;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

/// The members of an `ar` archive with the short headers `dpkg` reads.
fn ar_members(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut rest = bytes.strip_prefix(b"!<arch>\n").expect("ar magic");
    let mut members = Vec::new();
    while !rest.is_empty() {
        let (header, body) = rest.split_at(60);
        assert_eq!(&header[58..], b"`\n");
        let field = |r: std::ops::Range<usize>| std::str::from_utf8(&header[r]).unwrap().trim_end();
        let size: usize = field(48..58).parse().unwrap();
        members.push((field(0..16).to_owned(), body[..size].to_vec()));
        rest = &body[size + size % 2..];
    }
    members
}

async fn run(command: &mut tokio::process::Command) -> String {
    let out = command.stdin(Stdio::null()).output().await.unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

#[tokio::test]
async fn the_deb_keeps_the_tauri_packages_name_and_paths() {
    let d = tempfile::tempdir().unwrap();
    for name in ["claudette-egui", "claudette", "claudette-voice"] {
        std::fs::write(d.path().join(name), name).unwrap();
    }
    let mut script = claudette::process::command("bash");
    script
        .arg(repo().join("scripts/package-egui-linux.sh"))
        .args(["--no-build", "--arch", "arm64", "--bin-dir"])
        .arg(d.path())
        .arg("--out")
        .arg(d.path());
    let deb = run(&mut script).await;
    let deb = Path::new(deb.trim());
    assert!(deb.to_string_lossy().ends_with("_arm64.deb"), "{deb:?}");
    let members = ar_members(&std::fs::read(deb).unwrap());
    let names: Vec<_> = members.iter().map(|m| m.0.as_str()).collect();
    assert_eq!(names, ["debian-binary", "control.tar.gz", "data.tar.xz"]);
    assert_eq!(members[0].1, b"2.0\n");

    let unpack = d.path().join("unpacked");
    std::fs::create_dir(&unpack).unwrap();
    for (name, body) in &members[1..] {
        let archive = d.path().join(name);
        std::fs::write(&archive, body).unwrap();
        let mut tar = claudette::process::command("tar");
        run(tar.arg("-xf").arg(archive).arg("-C").arg(&unpack)).await;
    }
    let read = |path: &str| std::fs::read_to_string(unpack.join(path)).unwrap();
    let control = read("control");
    assert!(control.starts_with("Package: claudette\n"), "{control}");
    assert!(control.contains("\nArchitecture: arm64\n"));
    assert!(control.contains("libasound2") && !control.contains("webkit"));
    assert_eq!(read("usr/bin/claudette-app"), "claudette-egui");
    assert_eq!(read("usr/bin/claudette"), "claudette");
    assert_eq!(read("usr/bin/claudette-voice"), "claudette-voice");
    let desktop = read("usr/share/applications/Claudette.desktop");
    assert!(desktop.contains("\nExec=claudette-app\n"), "{desktop}");
    for size in ["32x32", "128x128", "256x256@2"] {
        let icon = format!("usr/share/icons/hicolor/{size}/apps/claudette-app.png");
        assert!(unpack.join(icon).is_file(), "{size}");
    }
}

#[test]
fn the_windows_setup_keeps_tauris_folder_keys_and_updater_flags() {
    let nsi =
        std::fs::read_to_string(repo().join("scripts/package-egui-windows/installer.nsi")).unwrap();
    for contract in [
        r#"!define PRODUCTNAME "Claudette""#,
        r#"!define MANUFACTURER "claudette""#,
        r#"!define MAINBINARY "claudette-app.exe""#,
        r"Software\Microsoft\Windows\CurrentVersion\Uninstall\${PRODUCTNAME}",
        r"$LOCALAPPDATA\${PRODUCTNAME}",
        "RequestExecutionLevel user",
        r#""/P""#,
        r#""/R""#,
        r#""/UPDATE""#,
        r#""/ARGS""#,
        "claudette-voice.exe",
    ] {
        assert!(nsi.contains(contract), "missing {contract}");
    }
}

/// The shipped binaries keep frame/rendering/text/terminal hot paths at
/// `opt-level = 3`, avoid sizing the whole profile down, and no package script
/// overrides the profile's opt-level.
#[test]
fn shipping_builds_optimise_for_speed() {
    let read = |file: &str| std::fs::read_to_string(repo().join(file)).unwrap();
    let manifest = read("Cargo.toml");
    let profile = manifest
        .split_once("\n[profile.release-egui]\n")
        .map(|(_, rest)| rest.split("\n[").next().unwrap_or(rest))
        .expect("the release-egui profile");
    assert!(
        profile.contains("\nopt-level = 2\n") || profile.contains("\nopt-level = 3\n"),
        "{profile}"
    );
    assert!(profile.contains("\nlto = \"fat\"\n"), "{profile}");
    for hot in [
        "egui",
        "epaint",
        "eframe",
        "libghostty-vt-sys",
        "similar",
        "pulldown-cmark",
    ] {
        let section = format!("[profile.release-egui.package.{hot}]\nopt-level = 3");
        assert!(manifest.contains(&section), "missing {section}");
    }
    for file in [
        "scripts/package-egui-linux.sh",
        "scripts/package-egui-windows/build.sh",
        "scripts/package-egui-macos.sh",
        "scripts/build-win.sh",
        "flake.nix",
    ] {
        assert!(
            !read(file).contains("CARGO_PROFILE_RELEASE_EGUI_OPT_LEVEL"),
            "{file}"
        );
    }
}
