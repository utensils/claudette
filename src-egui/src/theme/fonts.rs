//! Bundled typefaces (Inter, JetBrains Mono, Silkscreen) and the `--type-*`
//! scale from `theme.css`.
//!
//! The TTFs in `assets/fonts/` are static instances cut from the
//! `@fontsource` woff2 files (Latin subsets). egui has no font-weight axis,
//! so each weight is
//! registered as its own named family.

use std::sync::Arc;

use egui::{FontData, FontDefinitions, FontFamily, FontId};

/// The UI face, for pages drawn by the web view (inflated once on demand).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn sans_bytes() -> &'static [u8] {
    static SANS: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    SANS.get_or_init(|| inflate(INTER_400).unwrap_or_default())
}

const INTER_400: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/Inter-Regular.ttf.deflate"));
const INTER_500: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/Inter-Medium.ttf.deflate"));
const INTER_600: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/Inter-SemiBold.ttf.deflate"));
const INTER_700: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/Inter-Bold.ttf.deflate"));
const MONO_400: &[u8] = include_bytes!(concat!(
    env!("OUT_DIR"),
    "/JetBrainsMono-Regular.ttf.deflate"
));
const MONO_500: &[u8] = include_bytes!(concat!(
    env!("OUT_DIR"),
    "/JetBrainsMono-Medium.ttf.deflate"
));
const MONO_600: &[u8] = include_bytes!(concat!(
    env!("OUT_DIR"),
    "/JetBrainsMono-SemiBold.ttf.deflate"
));
const SILK_400: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/Silkscreen-Regular.ttf.deflate"));
const SILK_700: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/Silkscreen-Bold.ttf.deflate"));

/// Font weights the design system uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Weight {
    Regular,
    Medium,
    SemiBold,
    Bold,
}

/// Family names registered with egui.
pub mod family {
    pub const BUNDLED_SANS: &str = "bundled-sans";
    pub const BUNDLED_MONO: &str = "bundled-mono";
    pub const SANS_500: &str = "inter-500";
    pub const SANS_600: &str = "inter-600";
    pub const SANS_700: &str = "inter-700";
    pub const MONO_500: &str = "mono-500";
    pub const MONO_600: &str = "mono-600";
    pub const DISPLAY: &str = "display";
    pub const DISPLAY_700: &str = "display-700";
}

pub fn sans(size: f32, weight: Weight) -> FontId {
    let family = match weight {
        Weight::Regular => FontFamily::Proportional,
        Weight::Medium => FontFamily::Name(family::SANS_500.into()),
        Weight::SemiBold => FontFamily::Name(family::SANS_600.into()),
        Weight::Bold => FontFamily::Name(family::SANS_700.into()),
    };
    FontId::new(size, family)
}

pub fn mono(size: f32, weight: Weight) -> FontId {
    let family = match weight {
        Weight::Regular => FontFamily::Monospace,
        Weight::Medium => FontFamily::Name(family::MONO_500.into()),
        Weight::SemiBold | Weight::Bold => FontFamily::Name(family::MONO_600.into()),
    };
    FontId::new(size, family)
}

#[allow(
    dead_code,
    reason = "--font-display token; no shipped surface uses it yet"
)]
pub fn display(size: f32, bold: bool) -> FontId {
    let name = if bold {
        family::DISPLAY_700
    } else {
        family::DISPLAY
    };
    FontId::new(size, FontFamily::Name(name.into()))
}

/// The `--type-*` styles. "Use these and nothing in between; the floor is 11px."
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Type {
    Micro,
    Caption,
    Body,
    BodyStrong,
    Title,
    TitleLg,
    Metric,
    Code,
    Meta,
}

impl Type {
    /// Font size in px.
    pub fn size(self) -> f32 {
        match self {
            Type::Micro => 11.0,
            Type::Caption => 12.0,
            Type::Body | Type::BodyStrong => 13.0,
            Type::Title => 15.0,
            Type::TitleLg => 22.0,
            Type::Metric => 28.0,
            Type::Code => 12.5,
            Type::Meta => 11.5,
        }
    }

    /// Line height in px.
    pub fn line_height(self) -> f32 {
        match self {
            Type::Micro => 14.0,
            Type::Caption | Type::Meta => 16.0,
            Type::Body | Type::BodyStrong | Type::Code => 20.0,
            Type::Title => 22.0,
            Type::TitleLg => 28.0,
            Type::Metric => 32.0,
        }
    }

    pub fn font(self) -> FontId {
        match self {
            Type::Micro | Type::Caption | Type::BodyStrong => sans(self.size(), Weight::Medium),
            Type::Body => sans(self.size(), Weight::Regular),
            Type::Title | Type::TitleLg => sans(self.size(), Weight::SemiBold),
            Type::Metric => mono(self.size(), Weight::Medium),
            Type::Code | Type::Meta => mono(self.size(), Weight::Regular),
        }
    }
}

/// True when `bytes` starts with a TrueType/OpenType signature.
pub fn looks_like_font(bytes: &[u8]) -> bool {
    matches!(
        bytes.get(0..4),
        Some([0x00, 0x01, 0x00, 0x00]) | Some(b"OTTO") | Some(b"true")
    )
}

/// egui's default faces, deflated by `build.rs` (eframe's `default_fonts`
/// feature is off so they are not linked raw as well).
const PACKED_DEFAULTS: [(&str, &[u8], f32); 3] = [
    (
        "Hack",
        include_bytes!(concat!(env!("OUT_DIR"), "/Hack-Regular.ttf.deflate")),
        1.0,
    ),
    (
        "Ubuntu-Light",
        include_bytes!(concat!(env!("OUT_DIR"), "/Ubuntu-Light.ttf.deflate")),
        1.0,
    ),
    // The handful of icons in `egui::special_emojis`; egui draws it at 0.9.
    (
        "egui-icons",
        include_bytes!(concat!(env!("OUT_DIR"), "/egui-icons.ttf.deflate")),
        0.90,
    ),
];

fn inflate(packed: &[u8]) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut out = Vec::with_capacity(packed.len() * 2);
    flate2::read::DeflateDecoder::new(packed)
        .read_to_end(&mut out)
        .ok()?;
    Some(out)
}

/// Hack: arrows and shapes for a system without a symbol font.
pub fn hack() -> Option<FontData> {
    let bytes = inflate(PACKED_DEFAULTS[0].1).filter(|b| looks_like_font(b))?;
    Some(FontData::from_owned(bytes))
}

/// `FontDefinitions::default()` as egui builds it with `default_fonts`
/// (without the opt-in emoji faces): Ubuntu Light for proportional text,
/// Hack then Ubuntu Light for monospace, egui-icons as the last resort.
pub fn egui_defaults() -> FontDefinitions {
    let mut defs = FontDefinitions::empty();
    let mut loaded = Vec::new();
    for (name, packed, scale) in PACKED_DEFAULTS {
        match inflate(packed).filter(|b| looks_like_font(b)) {
            Some(bytes) => {
                let data = FontData::from_owned(bytes).tweak(egui::FontTweak {
                    scale,
                    ..Default::default()
                });
                defs.font_data.insert(name.to_string(), Arc::new(data));
                loaded.push(name);
            }
            None => {
                tracing::warn!(target: "claudette::egui", font = name, "default font failed to inflate")
            }
        }
    }
    let family = |names: &[&str]| -> Vec<String> {
        names
            .iter()
            .chain(&["egui-icons"])
            .filter(|n| loaded.contains(n))
            .map(|n| n.to_string())
            .collect()
    };
    defs.families
        .insert(FontFamily::Monospace, family(&["Hack", "Ubuntu-Light"]));
    defs.families
        .insert(FontFamily::Proportional, family(&["Ubuntu-Light"]));
    defs
}

/// Build the font definitions: bundled faces first, egui's defaults as
/// fallbacks (symbols, emoji, CJK-less coverage beyond the Latin subset).
pub fn definitions() -> FontDefinitions {
    definitions_with(&super::system_fonts::UserFonts::default())
}

/// [`definitions`] with the Appearance font selection (installed system
/// faces) in front of Inter / JetBrains Mono, which stay as fallbacks.
pub fn definitions_with(user: &super::system_fonts::UserFonts) -> FontDefinitions {
    let mut defs = egui_defaults();
    let mut fallbacks: Vec<String> = defs
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    // The bundled Inter / JetBrains Mono subsets have no ⌘ ⇧ ⌥ ⌃ (keycaps,
    // "⌘+/– to adjust"), so borrow them from the platform's symbol font when
    // it exists.
    if let Some(bytes) = system_symbols() {
        defs.font_data.insert(
            "system-symbols".into(),
            Arc::new(FontData::from_owned(bytes)),
        );
        fallbacks.insert(0, "system-symbols".into());
    }
    if let Some(bytes) = system_keys() {
        defs.font_data
            .insert("system-keys".into(), Arc::new(FontData::from_owned(bytes)));
        fallbacks.insert(0, "system-keys".into());
    }

    // `ui-monospace` in the CSS stack: arrows and shapes JetBrains Mono's
    // subset lacks, one cell wide.
    if let Some(bytes) = system_mono() {
        let data = FontData::from_owned(bytes).tweak(egui::FontTweak {
            coords: egui::epaint::text::VariationCoords::new([(b"wght", 400.)]),
            ..Default::default()
        });
        defs.font_data.insert("system-mono".into(), Arc::new(data));
    }
    let system_mono = defs.font_data.contains_key("system-mono");

    let faces: [(&str, &'static [u8]); 9] = [
        ("Inter-400", INTER_400),
        ("Inter-500", INTER_500),
        ("Inter-600", INTER_600),
        ("Inter-700", INTER_700),
        ("JetBrainsMono-400", MONO_400),
        ("JetBrainsMono-500", MONO_500),
        ("JetBrainsMono-600", MONO_600),
        ("Silkscreen-400", SILK_400),
        ("Silkscreen-700", SILK_700),
    ];
    let mut loaded = std::collections::HashSet::new();
    for (name, packed) in faces {
        if let Some(bytes) = inflate(packed).filter(|b| looks_like_font(b)) {
            defs.font_data
                .insert(name.to_string(), Arc::new(FontData::from_owned(bytes)));
            loaded.insert(name);
        } else {
            tracing::warn!(target: "claudette::egui", font = name, "bundled font is not a TTF; falling back");
        }
    }

    // User faces: `user-sans-400` … `user-mono-700`.
    let mut user_faces = std::collections::HashSet::new();
    for (prefix, family) in [("user-sans", &user.sans), ("user-mono", &user.mono)] {
        let Some(family) = family else { continue };
        for (weight, data) in super::system_fonts::WEIGHTS.iter().zip(&family.faces) {
            let name = format!("{prefix}-{weight}");
            defs.font_data.insert(name.clone(), Arc::new(data.clone()));
            user_faces.insert(name);
        }
    }
    let chain = |primary: &[&str]| -> Vec<String> {
        // `Inter-500` → `user-sans-500`, `JetBrainsMono-600` → `user-mono-600`.
        let user_first = primary.first().and_then(|p| {
            let (face, weight) = p.split_once('-')?;
            let prefix = match face {
                "Inter" => "user-sans",
                "JetBrainsMono" => "user-mono",
                _ => return None,
            };
            Some(format!("{prefix}-{weight}")).filter(|n| user_faces.contains(n))
        });
        let is_mono = primary.first().is_some_and(|p| p.starts_with("JetBrains"));
        let mut rest = fallbacks.clone();
        if is_mono && system_mono {
            let keys = usize::from(rest.first().is_some_and(|f| f == "system-keys"));
            rest.insert(keys, "system-mono".into());
        }
        user_first
            .into_iter()
            .chain(
                primary
                    .iter()
                    .filter(|n| loaded.contains(*n))
                    .map(|n| n.to_string()),
            )
            .chain(rest)
            .collect()
    };

    defs.families
        .insert(FontFamily::Proportional, chain(&["Inter-400"]));
    let mut mono_chain = chain(&["JetBrainsMono-400"]);
    // Hack has its own small ⇧, so the system's keys come before it too.
    let keys = usize::from(defs.font_data.contains_key("system-keys"));
    let mono_primary = usize::from(user.mono.is_some()) + 1 + keys + usize::from(system_mono);
    if let Some(hack) = defs
        .families
        .get(&FontFamily::Monospace)
        .and_then(|f| f.first())
    {
        mono_chain.insert(mono_chain.len().min(mono_primary), hack.clone());
    }
    defs.families.insert(FontFamily::Monospace, mono_chain);
    // Font selector previews should not inherit the current custom font.
    for (family, face) in [
        (family::BUNDLED_SANS, "Inter-400"),
        (family::BUNDLED_MONO, "JetBrainsMono-400"),
    ] {
        let faces = chain(&[face])
            .into_iter()
            .filter(|f| !user_faces.contains(f))
            .collect();
        defs.families.insert(FontFamily::Name(family.into()), faces);
    }
    let named: [(&str, &[&str]); 7] = [
        (family::SANS_500, &["Inter-500", "Inter-400"]),
        (family::SANS_600, &["Inter-600", "Inter-400"]),
        (family::SANS_700, &["Inter-700", "Inter-400"]),
        (
            family::MONO_500,
            &["JetBrainsMono-500", "JetBrainsMono-400"],
        ),
        (
            family::MONO_600,
            &["JetBrainsMono-600", "JetBrainsMono-400"],
        ),
        (family::DISPLAY, &["Silkscreen-400", "Inter-400"]),
        (family::DISPLAY_700, &["Silkscreen-700", "Inter-700"]),
    ];
    for (name, primary) in named {
        defs.families
            .insert(FontFamily::Name(name.into()), chain(primary));
    }
    defs
}

/// Symbol fallback candidates, first existing wins (under 1 MB each).
pub const SYSTEM_SYMBOL_FONTS: &[&str] = &[
    "/System/Library/Fonts/Apple Symbols.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    "/usr/share/fonts/TTF/DejaVuSans.ttf",
    "C:\\Windows\\Fonts\\seguisym.ttf",
];

/// The Mac's modifier keys as tall as its system font draws them; Apple
/// Symbols has them at half the height.
const SYSTEM_KEY_FONT: &str = "/System/Library/Fonts/Keyboard.ttf";

fn system_keys() -> Option<Vec<u8>> {
    std::fs::read(SYSTEM_KEY_FONT)
        .ok()
        .filter(|b| looks_like_font(b))
}

fn system_mono() -> Option<Vec<u8>> {
    std::fs::read("/System/Library/Fonts/SFNSMono.ttf")
        .ok()
        .filter(|b| looks_like_font(b))
}

fn system_symbols() -> Option<Vec<u8>> {
    SYSTEM_SYMBOL_FONTS
        .iter()
        .find_map(|p| std::fs::read(p).ok())
        .filter(|b| looks_like_font(b))
}

// ------------------------------------------------------------------ CJK

/// The bundled faces are Latin subsets and egui's defaults have no CJK
/// glyphs, so Japanese and Simplified Chinese borrow a system face, loaded
/// on demand (never embedded: binary budget) and appended as the lowest
/// fallback of every family.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CjkScript {
    Japanese,
    SimplifiedChinese,
}

impl CjkScript {
    /// The script a UI language needs, if any.
    pub fn for_language(lang: &str) -> Option<Self> {
        match lang {
            "ja" => Some(Self::Japanese),
            "zh-CN" => Some(Self::SimplifiedChinese),
            _ => None,
        }
    }

    fn font_name(self) -> &'static str {
        match self {
            Self::Japanese => "cjk-fallback-ja",
            Self::SimplifiedChinese => "cjk-fallback-zh",
        }
    }

    fn index(self) -> usize {
        match self {
            Self::Japanese => 0,
            Self::SimplifiedChinese => 1,
        }
    }
}

/// Target OS for [`cjk_candidates`] (a parameter so tests cover all three).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    Mac,
    Linux,
    Windows,
}

impl Os {
    pub fn current() -> Self {
        if cfg!(target_os = "macos") {
            Self::Mac
        } else if cfg!(windows) {
            Self::Windows
        } else {
            Self::Linux
        }
    }
}

/// System CJK faces in preference order: `(path, face index in the
/// collection)`. Noto Sans CJK collections order their faces JP, KR, SC,
/// TC, HK.
pub fn cjk_candidates(script: CjkScript, os: Os) -> Vec<(&'static str, u32)> {
    use CjkScript::*;
    match (os, script) {
        (Os::Mac, Japanese) => vec![
            ("/System/Library/Fonts/ヒラギノ角ゴシック W3.ttc", 0),
            ("/System/Library/Fonts/Hiragino Sans GB.ttc", 0),
            ("/System/Library/Fonts/STHeiti Light.ttc", 0),
            ("/System/Library/Fonts/Supplemental/Arial Unicode.ttf", 0),
        ],
        (Os::Mac, SimplifiedChinese) => vec![
            ("/System/Library/Fonts/PingFang.ttc", 0),
            ("/System/Library/Fonts/Hiragino Sans GB.ttc", 0),
            ("/System/Library/Fonts/STHeiti Light.ttc", 0),
            ("/System/Library/Fonts/Supplemental/Songti.ttc", 0),
            ("/System/Library/Fonts/Supplemental/Arial Unicode.ttf", 0),
        ],
        (Os::Linux, s) => {
            let (ttc, otf) = match s {
                Japanese => (
                    0,
                    "/usr/share/fonts/opentype/noto/NotoSansCJKjp-Regular.otf",
                ),
                SimplifiedChinese => (
                    2,
                    "/usr/share/fonts/opentype/noto/NotoSansCJKsc-Regular.otf",
                ),
            };
            vec![
                (
                    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
                    ttc,
                ),
                ("/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc", ttc),
                (
                    "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc",
                    ttc,
                ),
                ("/usr/share/fonts/noto/NotoSansCJK-Regular.ttc", ttc),
                (otf, 0),
                ("/usr/share/fonts/truetype/wqy/wqy-microhei.ttc", 0),
                (
                    "/usr/share/fonts/wenquanyi/wqy-microhei/wqy-microhei.ttc",
                    0,
                ),
                (
                    "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf",
                    0,
                ),
            ]
        }
        (Os::Windows, Japanese) => vec![
            ("C:\\Windows\\Fonts\\YuGothM.ttc", 0),
            ("C:\\Windows\\Fonts\\meiryo.ttc", 0),
            ("C:\\Windows\\Fonts\\msgothic.ttc", 0),
            ("C:\\Windows\\Fonts\\msyh.ttc", 0),
        ],
        (Os::Windows, SimplifiedChinese) => vec![
            ("C:\\Windows\\Fonts\\msyh.ttc", 0),
            ("C:\\Windows\\Fonts\\simsun.ttc", 0),
            ("C:\\Windows\\Fonts\\YuGothM.ttc", 0),
        ],
    }
}

/// The first candidate `exists` accepts.
pub fn pick_cjk_font<'a>(
    candidates: &[(&'a str, u32)],
    exists: impl Fn(&std::path::Path) -> bool,
) -> Option<(&'a str, u32)> {
    candidates
        .iter()
        .copied()
        .find(|(p, _)| exists(std::path::Path::new(p)))
}

/// Put a face that was added on demand into a new set of definitions.
/// `Context::add_font` cannot follow `set_fonts`: it skips a face the atlas
/// being replaced already has.
pub fn append(defs: &mut FontDefinitions, face: &egui::epaint::text::FontInsert) {
    defs.font_data
        .insert(face.name.clone(), Arc::new(face.data.clone()));
    for to in &face.families {
        let chain = defs.families.entry(to.family.clone()).or_default();
        chain.push(face.name.clone());
    }
}

/// The `wght` a family is drawn in.
pub(super) fn weight(family: &FontFamily) -> u16 {
    let FontFamily::Name(name) = family else {
        return 400;
    };
    match &**name {
        family::SANS_500 | family::MONO_500 => 500,
        family::SANS_600 | family::MONO_600 => 600,
        family::SANS_700 | family::DISPLAY_700 => 700,
        _ => 400,
    }
}

/// Every family the shell draws with, so CJK text renders in any weight.
pub(super) fn all_families() -> Vec<FontFamily> {
    let mut out = vec![FontFamily::Proportional, FontFamily::Monospace];
    for name in [
        family::SANS_500,
        family::SANS_600,
        family::SANS_700,
        family::MONO_500,
        family::MONO_600,
        family::DISPLAY,
        family::DISPLAY_700,
    ] {
        out.push(FontFamily::Name(name.into()));
    }
    out
}

/// The face for `script`, read from disk at most once per process.
fn cjk_face(script: CjkScript) -> Option<FontData> {
    static FACES: [std::sync::OnceLock<Option<FontData>>; 2] =
        [const { std::sync::OnceLock::new() }; 2];
    FACES[script.index()]
        .get_or_init(|| {
            let candidates = cjk_candidates(script, Os::current());
            let (path, index) = pick_cjk_font(&candidates, |p| p.is_file())?;
            match std::fs::read(path) {
                Ok(bytes) if looks_like_font(&bytes) || bytes.starts_with(b"ttcf") => {
                    Some(FontData::from_blob(Arc::new(bytes), index))
                }
                Ok(_) => {
                    tracing::warn!(target: "claudette::egui", path, "CJK font is not a TTF/OTF");
                    None
                }
                Err(e) => {
                    tracing::warn!(target: "claudette::egui", path, error = %e, "could not read CJK font");
                    None
                }
            }
        })
        .clone()
}

/// Register a system CJK fallback for `script` with `ctx` once. Cheap after
/// the first call, so it can run every frame.
pub fn ensure_cjk(ctx: &egui::Context, script: CjkScript) {
    let flag = egui::Id::unique(("claudette-cjk-font", script.font_name()));
    if ctx.data(|d| d.get_temp::<bool>(flag)).is_some() {
        return;
    }
    let face = cjk_face(script);
    ctx.data_mut(|d| d.insert_temp(flag, face.is_some()));
    let Some(data) = face else {
        return;
    };
    let families = all_families()
        .into_iter()
        .map(|family| egui::epaint::text::InsertFontFamily {
            family,
            priority: egui::epaint::text::FontPriority::Lowest,
        })
        .collect();
    ctx.add_font(egui::epaint::text::FontInsert::new(
        script.font_name(),
        data,
        families,
    ));
}

/// Forget which CJK faces were registered, after `set_fonts` replaced the
/// atlas, so the next [`ensure_cjk`] adds them again (the faces themselves
/// stay cached).
pub fn forget_cjk(ctx: &egui::Context) {
    for script in [CjkScript::Japanese, CjkScript::SimplifiedChinese] {
        let flag = egui::Id::unique(("claudette-cjk-font", script.font_name()));
        ctx.data_mut(|d| d.remove_temp::<bool>(flag));
    }
}

/// [`ensure_cjk`] for the active UI language (no-op for Latin languages).
pub fn ensure_for_language(ctx: &egui::Context, lang: &str) {
    if let Some(script) = CjkScript::for_language(lang) {
        ensure_cjk(ctx, script);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(target_os = "macos")]
    #[test]
    fn modifier_keys_are_as_tall_as_capitals() {
        let ctx = egui::Context::default();
        ctx.set_fonts(definitions());
        let height = |font: egui::FontId, text: &str| {
            let mut h = 0.;
            let mut out = ctx.run_ui(Default::default(), |ui| {
                let g =
                    ui.painter()
                        .layout_no_wrap(text.into(), font.clone(), egui::Color32::WHITE);
                h = g.mesh_bounds.height();
            });
            out.textures_delta.clear();
            h
        };
        for font in [sans(26., Weight::Regular), mono(26., Weight::Regular)] {
            let capital = height(font.clone(), "Z");
            for key in ["⌘", "⇧", "⌥"] {
                let h = height(font.clone(), key);
                assert!((h / capital - 1.).abs() < 0.2, "{key} {h} vs {capital}");
            }
        }
    }

    #[test]
    fn bundled_fonts_are_truetype() {
        for packed in [
            INTER_400, INTER_500, INTER_600, INTER_700, MONO_400, MONO_500, MONO_600, SILK_400,
            SILK_700,
        ] {
            let bytes = inflate(packed).expect("bundled font inflates");
            assert!(looks_like_font(&bytes));
        }
    }

    #[test]
    fn every_family_resolves_to_loaded_faces() {
        let defs = definitions();
        for (fam, faces) in &defs.families {
            assert!(!faces.is_empty(), "{fam:?} has no faces");
            for f in faces {
                assert!(
                    defs.font_data.contains_key(f),
                    "{fam:?} names missing face {f}"
                );
            }
        }
        for name in [family::SANS_500, family::DISPLAY, family::MONO_600] {
            assert!(defs.families.contains_key(&FontFamily::Name(name.into())));
        }
    }

    /// The deflated faces rebuild exactly what egui's `default_fonts`
    /// feature provides (enabled for tests through the dev-dependency).
    #[test]
    fn packed_defaults_match_egui_default_fonts() {
        let ours = egui_defaults();
        let egui = FontDefinitions::default();
        assert_eq!(ours.families, egui.families);
        assert_eq!(
            ours.font_data.keys().collect::<Vec<_>>(),
            egui.font_data.keys().collect::<Vec<_>>()
        );
        for (name, data) in &egui.font_data {
            let mine = &ours.font_data[name];
            let (a, b): (&[u8], &[u8]) = ((*mine.font).as_ref(), (*data.font).as_ref());
            assert!(a == b, "{name} bytes differ");
            assert_eq!(mine.tweak.scale, data.tweak.scale, "{name} tweak");
        }
    }

    #[cfg(claudette_glyph_bridge)]
    #[test]
    fn macos_resolves_missing_color_and_text_glyphs() {
        let ctx = egui::Context::default();
        ctx.set_fonts(definitions());
        crate::theme::glyph::install(&ctx);
        let mut out = ctx.run_ui(Default::default(), |ui| {
            for (sample, color) in [
                ("📂", true),
                ("🐢", true),
                ("🧑‍💻", true),
                ("日", false),
                ("한", false),
            ] {
                let g = ui.painter().layout_no_wrap(
                    sample.to_owned(),
                    Type::Body.font(),
                    egui::Color32::WHITE,
                );
                let glyph = &g.rows[0].row.glyphs[0];
                assert_eq!(glyph.is_color, color, "{sample}");
                assert!(
                    g.size().x >= 9. && g.size().x <= 21.,
                    "{sample}: {:?}",
                    g.size()
                );
                assert!(g.size().y <= 20., "{sample}: {:?}", g.size());
            }
        });
        out.textures_delta.clear();
    }
    #[test]
    fn type_scale_matches_theme_css() {
        assert_eq!(Type::Body.size(), 13.0);
        assert_eq!(Type::Body.line_height(), 20.0);
        assert_eq!(Type::Metric.size(), 28.0);
        assert_eq!(Type::Code.size(), 12.5);
        assert_eq!(Type::Meta.size(), 11.5);
    }

    #[test]
    fn cjk_font_is_only_needed_for_cjk_languages() {
        assert_eq!(CjkScript::for_language("ja"), Some(CjkScript::Japanese));
        assert_eq!(
            CjkScript::for_language("zh-CN"),
            Some(CjkScript::SimplifiedChinese)
        );
        for lang in ["en", "es", "pt-BR", "de", "fr", "xx"] {
            assert_eq!(CjkScript::for_language(lang), None);
        }
    }

    #[test]
    fn cjk_font_picks_the_first_existing_candidate() {
        let mac_ja = cjk_candidates(CjkScript::Japanese, Os::Mac);
        // Hiragino Kaku Gothic missing: falls through to Hiragino Sans GB.
        let only_gb = |p: &std::path::Path| p.ends_with("Hiragino Sans GB.ttc");
        assert_eq!(
            pick_cjk_font(&mac_ja, only_gb),
            Some(("/System/Library/Fonts/Hiragino Sans GB.ttc", 0))
        );
        // Preference order wins when several exist.
        assert_eq!(pick_cjk_font(&mac_ja, |_| true), Some(mac_ja[0]));
        assert_eq!(pick_cjk_font(&mac_ja, |_| false), None);

        // Noto CJK collections: JP is face 0, SC face 2.
        let linux_zh = cjk_candidates(CjkScript::SimplifiedChinese, Os::Linux);
        let noto = |p: &std::path::Path| p.ends_with("noto-cjk/NotoSansCJK-Regular.ttc");
        assert_eq!(
            pick_cjk_font(&linux_zh, noto),
            Some(("/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc", 2))
        );
        let linux_ja = cjk_candidates(CjkScript::Japanese, Os::Linux);
        assert_eq!(pick_cjk_font(&linux_ja, noto).map(|c| c.1), Some(0));

        let win_zh = cjk_candidates(CjkScript::SimplifiedChinese, Os::Windows);
        assert_eq!(
            pick_cjk_font(&win_zh, |p| p.to_string_lossy().ends_with("msyh.ttc")),
            Some(("C:\\Windows\\Fonts\\msyh.ttc", 0))
        );
        assert!(
            cjk_candidates(CjkScript::Japanese, Os::Windows)
                .iter()
                .any(|(p, _)| p.ends_with("YuGothM.ttc"))
        );
    }
}
