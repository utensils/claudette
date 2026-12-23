//! Build steps scoped to `claudette-egui`: the locale bundle and (macOS)
//! the image and dictation bridges and privacy strings (every profile), and in release
//! builds the link flags below and embedding the
//! documents block kit when it is built.
//!
//! `[profile.release]` is shared by the workspace and `strip`
//! cannot be set per package, so plain `--release` builds of this crate drop
//! local symbols (roughly 5 MB) at link time here to stay under the 30 MB
//! size budget (on macOS the globals go too; see below). The shipping
//! `--profile release-egui` also strips and runs fat LTO; Cargo reports
//! `PROFILE=release` for it (it inherits `release`), so these flags apply
//! to both.

// Use the same std-only process helper as the application. This script
// never uses the separate-console mode.
#[path = "../src/process/standard.rs"]
#[allow(dead_code)]
mod process;

/// The `.exe` icon shortcuts and the taskbar show.
fn windows_icon() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let icon = "assets/packaging/icon.ico";
    println!("cargo:rerun-if-changed={icon}");
    tauri_winres::WindowsResource::new()
        .set_icon(icon)
        .compile()
        .expect("embed the Windows icon");
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    windows_icon();
    println!("cargo:rerun-if-changed=../src/process/standard.rs");
    println!("cargo::rustc-check-cfg=cfg(kit_embedded)");
    bundle_locales();
    bundle_default_fonts();
    macos_bridges();
    if std::env::var("PROFILE").as_deref() != Ok("release") {
        return;
    }
    // The documents block kit (`cd kit && bun run build`), for "Open in browser".
    // Embedded when built; optional for local
    // Rust-only builds, or mandatory when `CLAUDETTE_EGUI_REQUIRE_KIT=1` is set
    // (CI, nightly, and release packaging).
    let kit = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../kit/dist/blocks.js");
    println!("cargo:rerun-if-changed={}", kit.display());
    println!("cargo:rerun-if-env-changed=CLAUDETTE_EGUI_REQUIRE_KIT");
    let require_kit = std::env::var("CLAUDETTE_EGUI_REQUIRE_KIT")
        .is_ok_and(|v| matches!(v.as_str(), "1" | "true" | "yes"));
    match std::fs::read(&kit) {
        Ok(js) if !js.is_empty() => {
            use std::io::Write;
            let out = std::path::PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
            let mut enc =
                flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
            enc.write_all(&js).expect("deflate kit");
            std::fs::write(
                out.join("blocks.js.deflate"),
                enc.finish().expect("deflate kit"),
            )
            .expect("write kit");
            println!("cargo:rustc-cfg=kit_embedded");
        }
        Ok(_) if require_kit => {
            panic!(
                "CLAUDETTE_EGUI_REQUIRE_KIT=1 is set but {} is empty; run `cd kit && bun install && bun run build`",
                kit.display()
            );
        }
        Err(e) if require_kit => {
            panic!(
                "CLAUDETTE_EGUI_REQUIRE_KIT=1 is set but {} could not be read ({e}); run `cd kit && bun install && bun run build`",
                kit.display()
            );
        }
        _ => {}
    }
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    match (os.as_str(), env.as_str()) {
        // ld64 / ld-prime: remove local (non-exported) symbols.
        // `-dead_strip` drops unreferenced sections (rustc passes it too;
        // stating it keeps the budget independent of rustc's defaults).
        //
        // An executable exports nothing anyone links against, so export only
        // the Mach-O header: every other global symbol turns private and
        // `-x` drops it with the locals (about 2.5 MB of symbol table). Panic
        // messages keep their file:line; backtraces lose most frame names.
        ("macos", _) => {
            println!("cargo:rustc-link-arg-bins=-Wl,-x");
            println!("cargo:rustc-link-arg-bins=-Wl,-dead_strip");
            println!("cargo:rustc-link-arg-bins=-Wl,-exported_symbol,__mh_execute_header");
            // Size work: `CLAUDETTE_EGUI_LINK_MAP=/tmp/egui.map` writes ld64's
            // link map (every linked symbol with its size and object file).
            println!("cargo:rerun-if-env-changed=CLAUDETTE_EGUI_LINK_MAP");
            if let Ok(map) = std::env::var("CLAUDETTE_EGUI_LINK_MAP") {
                println!("cargo:rustc-link-arg-bins=-Wl,-map,{map}");
            }
        }
        // GNU ld / lld: drop local symbols and any remaining debug sections.
        ("linux", "gnu") | ("linux", "musl") => {
            println!("cargo:rustc-link-arg-bins=-Wl,--discard-all");
            println!("cargo:rustc-link-arg-bins=-Wl,--strip-debug");
            println!("cargo:rustc-link-arg-bins=-Wl,--gc-sections");
        }
        // MSVC keeps symbols in the separate PDB already.
        _ => {}
    }
}

/// egui's default faces (`epaint_default_fonts`) and Claudette's bundled
/// Inter / JetBrains Mono / Silkscreen TTFs, deflated into `OUT_DIR`: about
/// 1.16 MB raw, ~575 KB stored. `theme::fonts` inflates them once at startup.
fn bundle_default_fonts() {
    use std::io::Write;
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    let write_deflated = |name: &str, bytes: &[u8]| {
        let mut enc = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
        enc.write_all(bytes).expect("deflate font");
        let packed = enc.finish().expect("deflate font");
        std::fs::write(out.join(format!("{name}.ttf.deflate")), packed).expect("write font");
    };
    for (name, bytes) in [
        ("Hack-Regular", epaint_default_fonts::HACK_REGULAR),
        ("Ubuntu-Light", epaint_default_fonts::UBUNTU_LIGHT),
        ("egui-icons", epaint_default_fonts::EGUI_ICONS),
    ] {
        write_deflated(name, bytes);
    }
    let fonts_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/fonts");
    for name in [
        "Inter-Regular",
        "Inter-Medium",
        "Inter-SemiBold",
        "Inter-Bold",
        "JetBrainsMono-Regular",
        "JetBrainsMono-Medium",
        "JetBrainsMono-SemiBold",
        "Silkscreen-Regular",
        "Silkscreen-Bold",
    ] {
        let path = fonts_dir.join(format!("{name}.ttf"));
        println!("cargo:rerun-if-changed={}", path.display());
        let bytes = std::fs::read(&path)
            .unwrap_or_else(|e| panic!("read bundled font {}: {e}", path.display()));
        write_deflated(name, &bytes);
    }
}

/// The i18next-shaped catalogs (`assets/ui/locales/<lang>/<ns>.json`),
/// one bundle per language: keys flattened to `ns:key` (nested objects
/// joined with `.`, as i18next resolves them), written as compact JSON and
/// deflated. `i18n.rs` embeds the bundles and inflates only the languages it
/// uses, so all seven cost about as much binary as English alone would raw.
fn bundle_locales() {
    use std::io::Write;
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../assets/ui/locales");
    println!("cargo:rerun-if-changed={}", dir.display());
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    let mut table = String::from("pub const BUNDLES: &[(&str, &[u8])] = &[\n");
    let mut langs: Vec<String> = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("locale catalogs {}: {e}", dir.display()))
        .filter_map(Result::ok)
        .filter(|e| e.path().is_dir())
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    assert!(!langs.is_empty(), "no locales under {}", dir.display());
    langs.sort();
    for lang in langs {
        let lang_dir = dir.join(&lang);
        println!("cargo:rerun-if-changed={}", lang_dir.display());
        let mut flat = serde_json::Map::new();
        let mut files: Vec<_> = std::fs::read_dir(&lang_dir)
            .expect("locale dir")
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "json"))
            .collect();
        files.sort();
        for file in files {
            println!("cargo:rerun-if-changed={}", file.display());
            let ns = file
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or_default();
            let text = std::fs::read_to_string(&file).expect("read locale");
            let value: serde_json::Value =
                serde_json::from_str(&text).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
            flatten(&format!("{ns}:"), &value, &mut flat);
        }
        let json = serde_json::to_vec(&serde_json::Value::Object(flat)).expect("serialize");
        let mut enc = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
        enc.write_all(&json).expect("deflate");
        let bytes = enc.finish().expect("deflate");
        let name = format!("locale-{lang}.deflate");
        std::fs::write(out.join(&name), bytes).expect("write bundle");
        table.push_str(&format!(
            "    ({lang:?}, include_bytes!(concat!(env!(\"OUT_DIR\"), \"/{name}\"))),\n"
        ));
    }
    table.push_str("];\n");
    std::fs::write(out.join("locales.rs"), table).expect("write table");
}

fn flatten(
    prefix: &str,
    value: &serde_json::Value,
    out: &mut serde_json::Map<String, serde_json::Value>,
) {
    match value {
        serde_json::Value::Object(map) => {
            for (k, v) in map {
                let key = if prefix.ends_with(':') {
                    format!("{prefix}{k}")
                } else {
                    format!("{prefix}.{k}")
                };
                flatten(&key, v, out);
            }
        }
        serde_json::Value::String(_) => {
            out.insert(prefix.to_string(), value.clone());
        }
        // Arrays and numbers never appear in the catalogs; keep them as text.
        other => {
            out.insert(
                prefix.to_string(),
                serde_json::Value::String(other.to_string()),
            );
        }
    }
}

/// macOS image previews and composer dictation (`backend/voice/macos.rs`), every profile:
///
/// - Embeds `native/Info.plist` (the microphone and speech usage strings)
///   as the binary's `__TEXT,__info_plist` section. The
///   shell is not a `.app` yet, and TCC kills a process that asks for the
///   microphone without them; `Bundle.main` reads the section.
/// - Compiles the on-demand image and speech bridges into a static library.
///   Without a Swift toolchain the shell retains its PNG decoder and reports
///   dictation as unavailable.
fn macos_bridges() {
    use std::path::PathBuf;

    println!("cargo::rustc-check-cfg=cfg(claudette_speech_bridge)");
    println!("cargo::rustc-check-cfg=cfg(claudette_image_bridge)");
    println!("cargo::rustc-check-cfg=cfg(claudette_glyph_bridge)");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    let native = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("native");
    let plist = native.join("Info.plist");
    let source = native.join("LiveSpeech.swift");
    let image_source = native.join("ImagePreview.swift");
    let glyph_source = native.join("Glyph.swift");
    let modifiers = native.join("Modifiers.swift");
    println!("cargo:rerun-if-changed={}", modifiers.display());
    println!("cargo:rerun-if-changed={}", glyph_source.display());
    println!("cargo:rerun-if-changed={}", image_source.display());
    println!("cargo:rerun-if-changed={}", plist.display());
    println!("cargo:rerun-if-changed={}", source.display());
    println!(
        "cargo:rustc-link-arg-bins=-Wl,-sectcreate,__TEXT,__info_plist,{}",
        plist.display()
    );

    let stdout = |args: &[&str]| -> Option<String> {
        let out = process::std_command("xcrun").args(args).output().ok()?;
        out.status
            .success()
            .then(|| String::from_utf8_lossy(&out.stdout).trim().to_string())
    };
    let (Some(swiftc), Some(sdk)) = (
        stdout(&["--find", "swiftc"]),
        stdout(&["--sdk", "macosx", "--show-sdk-path"]),
    ) else {
        println!(
            "cargo:warning=swiftc not found; building claudette-egui without Apple speech and image bridges"
        );
        return;
    };
    let target = std::env::var("TARGET").unwrap_or_default();
    let arch = if target.starts_with("x86_64") {
        "x86_64"
    } else {
        "arm64"
    };
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    let library = out_dir.join("libclaudette_egui_speech.a");
    let status = process::std_command("xcrun")
        .args(["swiftc", "-parse-as-library", "-O", "-swift-version", "5"])
        .args(["-emit-library", "-static", "-sdk", &sdk])
        .args(["-target", &format!("{arch}-apple-macosx11.0")])
        .arg(&source)
        .arg(&image_source)
        .arg(&glyph_source)
        .arg(&modifiers)
        .arg("-o")
        .arg(&library)
        .status()
        .expect("invoke swiftc for the macOS bridges");
    assert!(status.success(), "swiftc failed for macOS bridges");

    // The toolchain's `lib/swift/macosx` holds the back-deploy shims the
    // Swift objects autolink (`swiftCompatibility*`).
    let runtime = PathBuf::from(&swiftc)
        .parent()
        .and_then(|bin| bin.parent())
        .map(|usr| usr.join("lib/swift/macosx"));
    println!("cargo:rustc-link-search=native={}", out_dir.display());
    if let Some(runtime) = runtime {
        println!("cargo:rustc-link-search=native={}", runtime.display());
    }
    println!("cargo:rustc-link-search=native={sdk}/usr/lib/swift");
    println!("cargo:rustc-link-search=framework={sdk}/System/Library/Frameworks");
    println!("cargo:rustc-link-lib=static=claudette_egui_speech");
    println!("cargo:rustc-link-lib=framework=ImageIO");
    println!("cargo:rustc-link-lib=framework=CoreText");
    println!("cargo:rustc-cfg=claudette_glyph_bridge");
    println!("cargo:rustc-cfg=claudette_image_bridge");
    println!("cargo:rustc-link-lib=framework=Speech");
    println!("cargo:rustc-link-lib=framework=AVFoundation");
    println!("cargo:rustc-link-lib=framework=Foundation");
    println!("cargo:rustc-cfg=claudette_speech_bridge");
}
