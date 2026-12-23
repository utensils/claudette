use super::*;

/// A minimal sfnt with only `name` (Windows English UTF-16 strings) and
/// `OS/2` tables: enough for discovery, not for rendering.
fn synthetic_font(
    family: &str,
    typo: Option<&str>,
    sub: &str,
    weight: u16,
    italic: bool,
) -> Vec<u8> {
    let mut strings: Vec<(u16, Vec<u8>)> = vec![(1, utf16(family)), (2, utf16(sub))];
    if let Some(t) = typo {
        strings.push((16, utf16(t)));
    }
    let count = strings.len() as u16;
    let storage = 6 + 12 * count;
    let mut name = Vec::new();
    name.extend(0u16.to_be_bytes());
    name.extend(count.to_be_bytes());
    name.extend(storage.to_be_bytes());
    let mut blob: Vec<u8> = Vec::new();
    for (id, s) in &strings {
        for v in [3u16, 1, 0x0409, *id, s.len() as u16, blob.len() as u16] {
            name.extend(v.to_be_bytes());
        }
        blob.extend(s);
    }
    name.extend(blob);
    let mut os2 = vec![0u8; 64];
    os2[4..6].copy_from_slice(&weight.to_be_bytes());
    os2[62..64].copy_from_slice(&u16::from(italic).to_be_bytes());
    sfnt(&[(*b"OS/2", os2), (*b"name", name)])
}

fn utf16(s: &str) -> Vec<u8> {
    s.encode_utf16().flat_map(u16::to_be_bytes).collect()
}

fn sfnt(tables: &[([u8; 4], Vec<u8>)]) -> Vec<u8> {
    sfnt_at(tables, 0)
}

/// An sfnt whose table offsets assume it starts at `base` in its file.
fn sfnt_at(tables: &[([u8; 4], Vec<u8>)], base: usize) -> Vec<u8> {
    let mut out = vec![0, 1, 0, 0];
    out.extend((tables.len() as u16).to_be_bytes());
    out.extend([0u8; 6]);
    let mut offset = base + 12 + 16 * tables.len();
    let mut body: Vec<u8> = Vec::new();
    for (tag, data) in tables {
        out.extend(tag);
        out.extend(0u32.to_be_bytes());
        out.extend((offset as u32).to_be_bytes());
        out.extend((data.len() as u32).to_be_bytes());
        body.extend(data);
        offset += data.len();
    }
    out.extend(body);
    out
}

fn faces(bytes: &[u8]) -> Vec<FaceInfo> {
    read_faces(&mut std::io::Cursor::new(bytes), Path::new("x.ttf"))
}

#[test]
fn name_and_os2_tables_parse() {
    let f = faces(&synthetic_font(
        "Fira Code",
        Some("Fira Code"),
        "Medium",
        500,
        false,
    ));
    assert_eq!(f.len(), 1);
    assert_eq!(f[0].family, "Fira Code");
    assert_eq!(f[0].subfamily, "Medium");
    assert_eq!(f[0].weight, 500);
    assert!(!f[0].italic);
    assert!(f[0].is_family("fira code"));
    assert!(!f[0].is_family("Fira"));

    let it = faces(&synthetic_font(
        "Fira Code",
        None,
        "Bold Italic",
        700,
        false,
    ));
    assert!(it[0].italic, "italic from the subfamily name");
    let bit = faces(&synthetic_font("X", None, "Regular", 400, true));
    assert!(bit[0].italic, "italic from fsSelection");
}

#[test]
fn garbage_and_truncated_files_yield_nothing() {
    assert!(faces(b"not a font at all").is_empty());
    assert!(faces(&[]).is_empty());
    let mut f = synthetic_font("A", None, "Regular", 400, false);
    f.truncate(40);
    assert!(faces(&f).is_empty());
}

#[test]
fn collections_list_every_face() {
    let a_tables = |w: u16, sub: &str| {
        let font = synthetic_font("Coll", None, sub, w, false);
        // Re-cut the tables out of the standalone font.
        let n = u16::from_be_bytes([font[4], font[5]]) as usize;
        (0..n)
            .map(|i| {
                let rec = 12 + i * 16;
                let tag: [u8; 4] = font[rec..rec + 4].try_into().unwrap();
                let off = u32::from_be_bytes(font[rec + 8..rec + 12].try_into().unwrap()) as usize;
                let len = u32::from_be_bytes(font[rec + 12..rec + 16].try_into().unwrap()) as usize;
                (tag, font[off..off + len].to_vec())
            })
            .collect::<Vec<_>>()
    };
    let first = sfnt_at(&a_tables(400, "Regular"), 20);
    let second_base = 20 + first.len();
    let second = sfnt_at(&a_tables(700, "Bold"), second_base);
    let mut ttc = b"ttcf".to_vec();
    ttc.extend(0x0001_0000u32.to_be_bytes());
    ttc.extend(2u32.to_be_bytes());
    ttc.extend(20u32.to_be_bytes());
    ttc.extend((second_base as u32).to_be_bytes());
    ttc.extend(first);
    ttc.extend(second);
    let f = faces(&ttc);
    assert_eq!(f.len(), 2);
    assert_eq!((f[0].index, f[0].weight), (0, 400));
    assert_eq!((f[1].index, f[1].weight), (1, 700));
}

#[test]
fn bundled_inter_reads_as_inter() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/fonts/Inter-Regular.ttf");
    let mut file = std::fs::File::open(&path).unwrap();
    let f = read_faces(&mut file, &path);
    assert_eq!(f.len(), 1);
    assert!(f[0].is_family("Inter"), "{f:?}");
    assert!(!f[0].italic);
}

fn write(dir: &Path, name: &str, bytes: &[u8]) {
    std::fs::write(dir.join(name), bytes).unwrap();
}

#[test]
fn family_lookup_picks_nearest_upright_weights_from_a_font_dir() {
    let dir = tempfile::tempdir().unwrap();
    let nested = dir.path().join("fam");
    std::fs::create_dir(&nested).unwrap();
    write(
        &nested,
        "Fam-Regular.ttf",
        &synthetic_font("Fam", None, "Regular", 400, false),
    );
    write(
        &nested,
        "Fam-Bold.otf",
        &synthetic_font("Fam", None, "Bold", 700, false),
    );
    write(
        &nested,
        "Fam-Italic.ttf",
        &synthetic_font("Fam", None, "Italic", 400, true),
    );
    write(
        dir.path(),
        "FamSemi.TTF",
        &synthetic_font("Fam SemiBold", Some("Fam"), "SemiBold", 600, false),
    );
    write(
        dir.path(),
        "Other.ttf",
        &synthetic_font("Other", None, "Regular", 400, false),
    );
    write(dir.path(), "notes.txt", b"Fam");

    let dirs = vec![dir.path().to_path_buf()];
    let picked = find_family(" fam ", &dirs).expect("found");
    let names: Vec<(u16, &str)> = picked
        .iter()
        .map(|f| (f.weight, f.subfamily.as_str()))
        .collect();
    assert_eq!(
        names,
        vec![
            (400, "Regular"),
            (400, "Regular"),
            (600, "SemiBold"),
            (700, "Bold")
        ]
    );
    let loaded = load("Fam", &picked).unwrap();
    assert_eq!(loaded.name, "Fam");
    assert_eq!(
        loaded.faces[3].bytes(),
        std::fs::read(&picked[3].path).unwrap()
    );
    // 400 and 500 come from the same file: one shared blob.
    assert!(Arc::ptr_eq(&loaded.faces[0].font, &loaded.faces[1].font));
}

#[test]
fn missing_family_falls_back() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "Other.ttf",
        &synthetic_font("Other", None, "Regular", 400, false),
    );
    let dirs = vec![dir.path().to_path_buf()];
    assert!(find_family("Nope", &dirs).is_none());
    assert!(resolve("Nope", &dirs).is_none());
    assert!(find_family("  ", &dirs).is_none());
    assert!(find_family("Other", &[dir.path().join("missing")]).is_none());
}

#[test]
fn italics_are_used_only_without_an_upright_face() {
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "I.ttf",
        &synthetic_font("Slanty", None, "Italic", 400, true),
    );
    let picked = find_family("Slanty", &[dir.path().to_path_buf()]).unwrap();
    assert!(picked.iter().all(|f| f.italic));
    assert!(pick_weights(&[]).is_none());
}

fn bundled_family(name: &str) -> LoadedFamily {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/fonts/Inter-Regular.ttf");
    let data = FontData::from_owned(std::fs::read(&path).unwrap());
    LoadedFamily {
        name: name.into(),
        faces: [data.clone(), data.clone(), data.clone(), data],
        path,
    }
}

#[test]
fn user_faces_lead_their_family_and_keep_bundled_fallbacks() {
    use crate::theme::fonts::{definitions, definitions_with, family};
    use egui::FontFamily;
    let user = UserFonts {
        sans: Some(bundled_family("Custom")),
        mono: Some(bundled_family("CustomMono")),
    };
    let defs = definitions_with(&user);
    // The Mac's key symbols and monospace shapes have faces of their own.
    let fam = |f: FontFamily| {
        let mut faces = defs.families[&f].clone();
        faces.retain(|n| n != "system-keys" && n != "system-mono");
        faces
    };
    assert_eq!(
        &fam(FontFamily::Proportional)[..2],
        ["user-sans-400", "Inter-400"]
    );
    assert_eq!(
        &fam(FontFamily::Name(family::SANS_600.into()))[..2],
        ["user-sans-600", "Inter-600"]
    );
    assert_eq!(
        &fam(FontFamily::Monospace)[..3],
        ["user-mono-400", "JetBrainsMono-400", "Hack"]
    );
    assert_eq!(
        fam(FontFamily::Name(family::MONO_600.into()))[0],
        "user-mono-600"
    );
    assert_eq!(
        fam(FontFamily::Name(family::DISPLAY.into()))[0],
        "Silkscreen-400",
        "the display face is not a user font"
    );
    for faces in defs.families.values() {
        for f in faces {
            assert!(defs.font_data.contains_key(f), "{f}");
        }
    }
    // Only the mono family chosen: sans untouched.
    let mono_only = definitions_with(&UserFonts {
        sans: None,
        mono: Some(bundled_family("M")),
    });
    assert_eq!(
        mono_only.families[&FontFamily::Proportional],
        definitions().families[&FontFamily::Proportional]
    );
}

#[test]
fn sync_is_idle_for_defaults_and_reports_missing_fonts() {
    let ctx = egui::Context::default();
    sync(&ctx, "", "");
    assert_eq!(status(&ctx, false), FontStatus::Default);
    assert_eq!(status(&ctx, true), FontStatus::Default);
    sync(&ctx, "No Such Family 7f3a", "");
    assert_eq!(status(&ctx, false), FontStatus::Loading);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while status(&ctx, false) == FontStatus::Loading {
        assert!(
            std::time::Instant::now() < deadline,
            "loader never finished"
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
        sync(&ctx, "No Such Family 7f3a", "");
    }
    assert_eq!(status(&ctx, false), FontStatus::Missing);
    assert_eq!(status(&ctx, true), FontStatus::Default);
}

/// Menlo and Helvetica Neue ship with every macOS (both are collections).
#[cfg(target_os = "macos")]
#[test]
fn finds_installed_macos_families() {
    let dirs = font_dirs();
    let menlo = find_family("Menlo", &dirs).expect("Menlo");
    assert!(menlo[0].path.to_string_lossy().contains("Menlo"));
    assert_eq!(menlo[0].weight, 400);
    assert!(menlo[3].weight >= 600, "{:?}", menlo[3]);
    let helvetica = find_family("helvetica neue", &dirs).expect("Helvetica Neue");
    assert!(helvetica.iter().all(|f| !f.italic));
    assert!(resolve("Menlo", &dirs).is_some());
}

#[test]
fn faces_egui_cannot_parse_never_reach_the_atlas() {
    let inter = bundled_family("Inter");
    assert!(parses(&inter.faces[0]));
    let junk = FontData::from_owned(synthetic_font("Junk", None, "Regular", 400, false));
    assert!(!parses(&junk), "the probe catches epaint's parse panic");

    // A bad bold borrows the regular face; a bad regular drops the family.
    let mut mixed = bundled_family("Mixed");
    mixed.faces[3] = junk.clone();
    let ok = validated(mixed, parses).unwrap();
    assert!(Arc::ptr_eq(&ok.faces[3].font, &ok.faces[0].font));
    let mut broken = bundled_family("Broken");
    broken.faces[0] = junk;
    assert!(validated(broken, parses).is_none());

    // End to end: an unparseable installed family reads as missing.
    let dir = tempfile::tempdir().unwrap();
    write(
        dir.path(),
        "Junk.ttf",
        &synthetic_font("Junk", None, "Regular", 400, false),
    );
    let dirs = vec![dir.path().to_path_buf()];
    assert!(find_family("Junk", &dirs).is_some());
    assert!(resolve("Junk", &dirs).is_none());
}
