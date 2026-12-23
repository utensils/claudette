use super::*;

fn frame(ctx: &egui::Context, text: &str) {
    let mut out = ctx.run_ui(Default::default(), |ui| {
        ui.label(text);
    });
    out.textures_delta.clear();
}

fn context() -> egui::Context {
    let ctx = egui::Context::default();
    ctx.set_fonts(crate::theme::fonts::definitions());
    install(&ctx);
    ctx
}

fn wanted(text: &str) -> Vec<Wanted> {
    let mut plugin = ScriptFonts::default();
    let mut wanted = Vec::new();
    let ctx = context();
    let mut out = ctx.run_ui(Default::default(), |ui| {
        ui.label(text);
    });
    out.textures_delta.clear();
    for s in &out.shapes {
        plugin.collect(&s.shape, &mut wanted);
    }
    wanted
}

#[test]
fn only_other_scripts_are_looked_up() {
    assert!(wanted("plain — “quoted” naïve · Привет … \u{200d}\u{e0b0}").is_empty());
    let emoji = wanted("🚀").len();
    assert_eq!(emoji, usize::from(cfg!(target_os = "linux")));
    assert_eq!(wanted("سلام").len(), 4);
    if cfg!(target_os = "macos") {
        // Core Text draws these one by one.
        assert!(wanted("你好 한 สวัสดี").is_empty());
        return;
    }
    let han = wanted("你好你");
    assert_eq!(han.len(), 2, "each character once: {han:?}");
    assert!(han.iter().all(|w| !w.japanese));
    assert!(wanted("設定を開く").iter().all(|w| w.japanese));
    assert_eq!(wanted("한").len(), 1);
}

/// A bare Arch or NixOS install may have no font with these. (★ ✓ ✕ ⚠ are in
/// no embedded face.)
#[test]
fn arrows_and_shapes_are_embedded_as_a_last_resort() {
    let missing: String = "•←→⇒↵↻⇧≠≡≤≥≈⋯─│▸▾○◌●◐"
        .chars()
        .filter(|c| embedded(*c).is_none())
        .collect();
    assert_eq!(missing, "");
}

#[test]
fn a_fontconfig_answer_gives_the_file_and_face() {
    assert_eq!(
        parse_match("65538 /usr/share/fonts/Noto Sans CJK.ttc"),
        Some(("/usr/share/fonts/Noto Sans CJK.ttc".into(), 2))
    );
    assert_eq!(parse_match(""), None);
}

/// A variable font would open in its thinnest weight.
#[test]
fn a_variable_face_is_added_in_each_familys_weight() {
    let face = |tables: &[&[u8; 4]]| {
        let mut bytes = vec![0, 1, 0, 0, 0, tables.len() as u8, 0, 0, 0, 0, 0, 0];
        for tag in tables {
            bytes.extend_from_slice(*tag);
            bytes.extend([0; 12]);
        }
        Face {
            path: "/fonts/a.ttf".into(),
            index: 0,
            data: FontData::from_owned(bytes),
            emoji: false,
        }
    };
    assert_eq!(inserts(&face(&[b"cmap", b"glyf"])).len(), 1);
    let fonts = inserts(&face(&[b"cmap", b"fvar"]));
    let weights = [400., 500., 600., 700.];
    assert_eq!(fonts.len(), weights.len());
    for (font, weight) in fonts.iter().zip(weights) {
        let want = VariationCoords::new([(b"wght", weight)]);
        assert_eq!(font.data.tweak.coords, want, "{}", font.name);
    }
    let families: usize = fonts.iter().map(|f| f.families.len()).sum();
    assert_eq!(families, crate::theme::fonts::all_families().len());
}

#[cfg(target_os = "linux")]
#[test]
fn emoji_are_told_from_symbols() {
    let found = wanted("✅ ✓ ⚠ ⚠\u{fe0f} 1\u{fe0f}\u{20e3} ⚡");
    let emoji: String = found.iter().filter(|w| w.emoji).map(|w| w.c).collect();
    assert_eq!(emoji, "✅⚠1⚡");
    assert_eq!(found.iter().filter(|w| !w.emoji).count(), 2);
}

#[test]
fn nothing_is_searched_for_latin_text() {
    let ctx = context();
    frame(&ctx, "Hello, naïve world…");
    let plugin = ctx.plugin::<ScriptFonts>();
    let shared = plugin.lock().shared.clone();
    assert!(!lock(&shared).searching);
    assert!(lock(&shared).faces.is_empty());
}

#[cfg(target_os = "macos")]
#[test]
fn text_in_another_script_gets_a_system_face_that_survives_a_font_change() {
    let ctx = context();
    let text = "مرحبا שלום नमस्ते";
    let font = FontId::proportional(13.);
    let covered = |ctx: &egui::Context| {
        let drawn: String = text.chars().filter(|c| *c != ' ').collect();
        ctx.fonts_mut(|f| f.has_glyphs(&font, &drawn))
    };
    frame(&ctx, text);
    assert!(!covered(&ctx));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while !covered(&ctx) && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(10));
        frame(&ctx, text);
    }
    assert!(covered(&ctx));
    let mut fonts = crate::theme::fonts::definitions();
    extend(&ctx, &mut fonts);
    ctx.set_fonts(fonts);
    frame(&ctx, "");
    assert!(covered(&ctx));
}
