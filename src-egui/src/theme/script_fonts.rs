//! System faces for scripts the bundled fonts do not cover.
//!
//! Inter and JetBrains Mono are Latin subsets, so a Japanese file name or a
//! Korean answer would draw as boxes on Linux and Windows. A web view asks the system for a face
//! per character; this does the same: after each frame it looks for
//! characters on screen that no loaded face has, finds an installed face
//! for them on a background thread, and adds it behind every family.
//! Nothing is read until such a character appears.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};

use egui::epaint::text::{
    FontDefinitions, FontInsert, FontPriority, Fonts, InsertFontFamily, TextOptions,
    VariationCoords, has_emoji_presentation,
};
use egui::{FontData, FontFamily, FontId, Shape};

/// A face is held in memory whole.
const MAX_BYTES: u64 = 64 * 1024 * 1024;
/// Characters looked up at a time.
const BATCH: usize = 64;
/// What [`prewarm`] looks for.
const SYMBOLS: &str = "→←⇒↵↻▸▾●○◌◐≡⋯✓✕✗★⚠✦⌘";

/// Register with `ctx`, once at startup.
pub fn install(ctx: &egui::Context) {
    ctx.add_plugin(ScriptFonts::default());
}

/// Linux: find a face for the symbols the app itself draws (list markers, task
/// states, check marks) before a view needs it.
pub fn prewarm(ctx: &egui::Context) {
    let symbols = super::fonts::SYSTEM_SYMBOL_FONTS;
    if !cfg!(target_os = "linux") || symbols.iter().any(|p| Path::new(p).exists()) {
        return;
    }
    let shared = ctx.plugin::<ScriptFonts>().lock().shared.clone();
    let wanted = SYMBOLS.chars().map(Wanted::plain);
    search(ctx.clone(), shared, wanted.collect());
}

/// Keep the faces found so far when the atlas is replaced.
pub fn extend(ctx: &egui::Context, defs: &mut FontDefinitions) {
    if let Some(plugin) = ctx.plugin_opt::<ScriptFonts>() {
        let found = plugin.lock().shared.clone();
        for font in lock(&found).faces.iter().flat_map(inserts) {
            super::fonts::append(defs, &font);
        }
    }
}

#[derive(Default)]
struct ScriptFonts {
    /// Characters already looked at since the last face was added.
    checked: HashSet<(char, bool)>,
    round: u32,
    shared: Arc<Mutex<Shared>>,
}

#[derive(Default)]
struct Shared {
    searching: bool,
    /// Bumped whenever a face was added.
    round: u32,
    faces: Vec<Face>,
}

#[derive(Clone)]
struct Face {
    path: PathBuf,
    index: u32,
    data: FontData,
    /// The system's colour emoji.
    emoji: bool,
}

/// A character to find a face for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Wanted {
    c: char,
    /// Han characters are drawn differently in Japanese text.
    japanese: bool,
    /// Shown as an emoji (✅, or ⚠ with U+FE0F after it), not as a symbol (✓).
    emoji: bool,
}

impl Wanted {
    fn plain(c: char) -> Self {
        Self {
            c,
            japanese: false,
            emoji: false,
        }
    }
}

fn lock(shared: &Mutex<Shared>) -> MutexGuard<'_, Shared> {
    shared.lock().unwrap_or_else(|e| e.into_inner())
}

impl egui::Plugin for ScriptFonts {
    fn debug_name(&self) -> &'static str {
        "script fonts"
    }

    fn output_hook(&mut self, ctx: &egui::Context, output: &mut egui::FullOutput) {
        let emoji_found = {
            let shared = lock(&self.shared);
            if shared.searching {
                return;
            }
            if shared.round != self.round {
                self.round = shared.round;
                self.checked.clear();
            }
            shared.faces.iter().any(|f| f.emoji)
        };
        let mut wanted = Vec::new();
        for clipped in &output.shapes {
            self.collect(&clipped.shape, &mut wanted);
        }
        if wanted.is_empty() {
            return;
        }
        let font = FontId::proportional(13.);
        ctx.fonts_mut(|fonts| {
            wanted.retain(|w| (w.emoji && !emoji_found) || !fonts.has_glyph(&font, w.c));
        });
        wanted.truncate(BATCH);
        if !wanted.is_empty() {
            search(ctx.clone(), self.shared.clone(), wanted);
        }
    }
}

impl ScriptFonts {
    fn collect(&mut self, shape: &Shape, wanted: &mut Vec<Wanted>) {
        match shape {
            Shape::Vec(shapes) => shapes.iter().for_each(|s| self.collect(s, wanted)),
            Shape::Text(text) => {
                let text: &str = &text.galley.job.text;
                if text.is_ascii() {
                    return;
                }
                let mut japanese = None;
                let mut chars = text.chars().peekable();
                while let Some(c) = chars.next() {
                    let emoji = emoji(c, chars.peek().copied());
                    if (emoji || foreign(c)) && self.checked.insert((c, emoji)) {
                        let japanese = *japanese.get_or_insert_with(|| {
                            crate::i18n::language() == "ja" || text.chars().any(kana)
                        });
                        wanted.push(Wanted { c, japanese, emoji });
                    }
                }
            }
            _ => {}
        }
    }
}

fn kana(c: char) -> bool {
    matches!(c, '\u{3040}'..='\u{30ff}' | '\u{31f0}'..='\u{31ff}')
}

/// Linux, where `epaint` is built with colour fonts.
fn emoji(c: char, next: Option<char>) -> bool {
    cfg!(target_os = "linux")
        && c != '\u{fe0f}'
        && (next == Some('\u{fe0f}') || has_emoji_presentation(c.encode_utf8(&mut [0; 4])))
}

/// Worth asking the system for: another script, a symbol or (on Linux, where
/// `epaint` is built with colour fonts) an emoji, but no control, joiner or
/// private-use character.
///
/// On macOS `glyph.rs` already draws characters no face has, one cluster at
/// a time. Scripts that run right to left or join across clusters still
/// need a real face there.
fn foreign(c: char) -> bool {
    let shaped = matches!(c,
        '\u{590}'..='\u{dff}' | '\u{fb1d}'..='\u{fdff}' | '\u{fe70}'..='\u{fefc}');
    if cfg!(target_os = "macos") {
        return shaped;
    }
    shaped
        || matches!(c,
            '\u{530}'..='\u{1fff}' | '\u{2100}'..='\u{2bff}' | '\u{2e80}'..='\u{d7ff}'
            | '\u{f900}'..='\u{fb1c}' | '\u{fe30}'..='\u{fe4f}' | '\u{ff01}'..='\u{ffee}'
            | '\u{20000}'..='\u{3ffff}')
        || cfg!(target_os = "linux") && matches!(c, '\u{1f000}'..='\u{1faff}')
}

fn search(ctx: egui::Context, shared: Arc<Mutex<Shared>>, wanted: Vec<Wanted>) {
    lock(&shared).searching = true;
    let worker = shared.clone();
    let spawned = std::thread::Builder::new()
        .name("claudette-script-fonts".into())
        .spawn(move || {
            let known: Vec<_> = lock(&worker).faces.iter().map(Face::key).collect();
            let found = find(&wanted, known);
            for face in &found {
                tracing::debug!(target: "claudette::egui", font = %face.path.display(), "script font loaded");
                inserts(face).into_iter().for_each(|font| ctx.add_font(font));
            }
            let mut shared = lock(&worker);
            shared.searching = false;
            if !found.is_empty() {
                shared.round += 1;
                shared.faces.extend(found);
                ctx.request_repaint();
            }
        });
    if let Err(e) = spawned {
        tracing::warn!(target: "claudette::egui", error = %e, "script font thread failed");
        lock(&shared).searching = false;
    }
}

impl Face {
    fn key(&self) -> (PathBuf, u32) {
        (self.path.clone(), self.index)
    }
}

/// `face` behind every family. A variable font opens in its thinnest weight,
/// so each family asks for its own.
fn inserts(face: &Face) -> Vec<FontInsert> {
    // `vendor/epaint` draws emoji with a face of this name.
    let kind = if face.emoji { "emoji" } else { "script" };
    let name = format!("{kind}:{}:{}", face.path.display(), face.index);
    let font = |name: &str, data: FontData, families: Vec<FontFamily>| {
        let families = families.into_iter().map(|family| InsertFontFamily {
            family,
            priority: FontPriority::Lowest,
        });
        FontInsert::new(name, data, families.collect())
    };
    let mut families = super::fonts::all_families();
    if !variable(face.data.bytes(), face.index) {
        return vec![font(&name, face.data.clone(), families)];
    }
    families.sort_by_key(super::fonts::weight);
    families
        .chunk_by(|a, b| super::fonts::weight(a) == super::fonts::weight(b))
        .map(|families| {
            let weight = super::fonts::weight(&families[0]);
            let mut data = face.data.clone();
            data.tweak.coords = VariationCoords::new([(b"wght", f32::from(weight))]);
            font(&format!("{name}:{weight}"), data, families.to_vec())
        })
        .collect()
}

/// Whether face `index` of a font file has an `fvar` table.
fn variable(bytes: &[u8], index: u32) -> bool {
    let u32_at = |at: usize| {
        let b = bytes.get(at..at + 4)?;
        Some(u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize)
    };
    let start = if bytes.starts_with(b"ttcf") {
        u32_at(12 + 4 * index as usize)
    } else {
        Some(0)
    };
    let Some(start) = start else { return false };
    let tables = u32_at(start + 4).map_or(0, |n| n >> 16);
    (0..tables).any(|i| {
        let at = start + 12 + 16 * i;
        bytes.get(at..at + 4) == Some(b"fvar")
    })
}

/// The faces that cover `wanted`, each read once. `tried` are the faces
/// already in use.
fn find(wanted: &[Wanted], mut tried: Vec<(PathBuf, u32)>) -> Vec<Face> {
    let mut found: Vec<(Face, Fonts)> = Vec::new();
    for w in wanted {
        let suits = |face: &Face| face.emoji || !w.emoji;
        if found
            .iter_mut()
            .any(|(face, fonts)| suits(face) && has(fonts, w.c))
        {
            continue;
        }
        if w.emoji
            && let Some((path, index)) = colour_emoji(w.c)
            && !tried.contains(&(path.clone(), index))
            && let Some(face) = load(path, index, w.c, true)
        {
            tried.push(face.0.key());
            found.push(face);
            continue;
        }
        let fixed = candidates(*w).iter().map(|(p, i)| (PathBuf::from(p), *i));
        let before = found.len();
        for (path, index) in fontconfig(*w).into_iter().chain(fixed) {
            if tried.contains(&(path.clone(), index)) {
                continue;
            }
            if let Some(face) = load(path, index, w.c, false) {
                tried.push(face.0.key());
                found.push(face);
                break;
            }
        }
        let hack_used = tried.contains(&(HACK.into(), 0));
        if found.len() == before
            && !hack_used
            && let Some(face) = embedded(w.c)
        {
            tried.push(face.0.key());
            found.push(face);
        }
    }
    found.into_iter().map(|(face, _)| face).collect()
}

fn load(path: PathBuf, index: u32, c: char, emoji: bool) -> Option<(Face, Fonts)> {
    if !readable(&path) {
        return None;
    }
    let data = FontData::from_blob(Arc::new(std::fs::read(&path).ok()?), index);
    let fonts = open(&data, c)?;
    let face = Face {
        path,
        index,
        data,
        emoji,
    };
    Some((face, fonts))
}

/// Not a path: Hack, from the binary.
const HACK: &str = "embedded:Hack";

fn embedded(c: char) -> Option<(Face, Fonts)> {
    let data = super::fonts::hack()?;
    let fonts = open(&data, c)?;
    let face = Face {
        path: HACK.into(),
        index: 0,
        data,
        emoji: false,
    };
    Some((face, fonts))
}

fn readable(path: &Path) -> bool {
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() <= MAX_BYTES)
}

/// `data` alone, or `None` when it lacks `c` or egui cannot parse it, which
/// panics in epaint. A face for another script may have no Latin letters.
fn open(data: &FontData, c: char) -> Option<Fonts> {
    let mut defs = FontDefinitions::empty();
    defs.font_data.insert("face".into(), Arc::new(data.clone()));
    defs.families
        .insert(FontFamily::Proportional, vec!["face".into()]);
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut fonts = Fonts::new(TextOptions::default(), defs);
        has(&mut fonts, c).then_some(fonts)
    }))
    .ok()
    .flatten()
}

fn has(fonts: &mut Fonts, c: char) -> bool {
    fonts.has_glyph(&FontId::proportional(13.), c)
}

/// Linux: the face fontconfig would use, wherever the distribution keeps
/// its fonts.
fn fontconfig(w: Wanted) -> Option<(PathBuf, u32)> {
    let lang = if w.japanese { ":lang=ja" } else { "" };
    // Its arrows, marks and shapes are clear at text sizes.
    let symbols = if matches!(w.c, '\u{2100}'..='\u{2bff}') {
        "DejaVu Sans,"
    } else {
        ""
    };
    let pattern = format!("{symbols}sans-serif{lang}:charset={:x}", w.c as u32);
    parse_match(&fc_match(&pattern, "%{index} %{file}")?)
}

/// The colour emoji font, when one is installed.
fn colour_emoji(c: char) -> Option<(PathBuf, u32)> {
    let pattern = format!("emoji:color=true:charset={:x}", c as u32);
    let found = fc_match(&pattern, "%{color} %{index} %{file}")?;
    parse_match(found.strip_prefix("True ")?)
}

fn fc_match(pattern: &str, format: &str) -> Option<String> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let out = claudette::process::std_command("fc-match")
        // A Nix shell's or an AppImage's libraries are for this process; the
        // system's tool fails to start with an older fontconfig among them.
        .env_remove("LD_LIBRARY_PATH")
        .args(["-f", format, pattern])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn parse_match(line: &str) -> Option<(PathBuf, u32)> {
    let (index, path) = line.trim().split_once(' ')?;
    // The high half names an instance of a variable font.
    let index = index.parse::<u32>().ok()? & 0xffff;
    Some((path.into(), index))
}

type Candidates = &'static [(&'static str, u32)];

/// Where each system keeps a face for the script of `w`, best first.
#[cfg(target_os = "macos")]
fn candidates(w: Wanted) -> Candidates {
    const UNICODE: (&str, u32) = ("/System/Library/Fonts/Supplemental/Arial Unicode.ttf", 0);
    match w.c {
        '\u{590}'..='\u{5ff}' | '\u{fb1d}'..='\u{fb4f}' => &[
            ("/System/Library/Fonts/SFHebrew.ttf", 0),
            ("/System/Library/Fonts/ArialHB.ttc", 0),
        ],
        '\u{600}'..='\u{8ff}' | '\u{fb50}'.. => &[
            ("/System/Library/Fonts/SFArabic.ttf", 0),
            ("/System/Library/Fonts/GeezaPro.ttc", 0),
        ],
        '\u{900}'..='\u{97f}' => &[("/System/Library/Fonts/Kohinoor.ttc", 0), UNICODE],
        '\u{980}'..='\u{9ff}' => &[("/System/Library/Fonts/KohinoorBangla.ttc", 0), UNICODE],
        '\u{a00}'..='\u{a7f}' => &[("/System/Library/Fonts/MuktaMahee.ttc", 0), UNICODE],
        '\u{a80}'..='\u{aff}' => &[("/System/Library/Fonts/KohinoorGujarati.ttc", 0), UNICODE],
        '\u{b00}'..='\u{b7f}' => &[("/System/Library/Fonts/NotoSansOriya.ttc", 0), UNICODE],
        '\u{c00}'..='\u{c7f}' => &[("/System/Library/Fonts/KohinoorTelugu.ttc", 0), UNICODE],
        '\u{c80}'..='\u{cff}' => &[("/System/Library/Fonts/NotoSansKannada.ttc", 0), UNICODE],
        _ => &[UNICODE],
    }
}

#[cfg(windows)]
fn candidates(w: Wanted) -> Candidates {
    const YAHEI: (&str, u32) = ("C:\\Windows\\Fonts\\msyh.ttc", 0);
    const YU: (&str, u32) = ("C:\\Windows\\Fonts\\YuGothM.ttc", 0);
    const UI: (&str, u32) = ("C:\\Windows\\Fonts\\segoeui.ttf", 0);
    match w.c {
        '\u{900}'..='\u{dff}' => &[
            ("C:\\Windows\\Fonts\\Nirmala.ttc", 0),
            ("C:\\Windows\\Fonts\\Nirmala.ttf", 0),
        ],
        '\u{e00}'..='\u{eff}' => &[("C:\\Windows\\Fonts\\LeelawUI.ttf", 0)],
        '\u{1000}'..='\u{109f}' => &[("C:\\Windows\\Fonts\\mmrtext.ttf", 0)],
        '\u{1100}'..='\u{11ff}' | '\u{3130}'..='\u{318f}' | '\u{ac00}'..='\u{d7ff}' => {
            &[("C:\\Windows\\Fonts\\malgun.ttf", 0)]
        }
        '\u{2100}'..='\u{2bff}' => &[("C:\\Windows\\Fonts\\seguisym.ttf", 0)],
        '\u{2e80}'..='\u{faff}' | '\u{fe30}'..='\u{fe4f}' | '\u{ff01}'.. if w.japanese => {
            &[YU, YAHEI]
        }
        '\u{2e80}'..='\u{faff}' | '\u{fe30}'..='\u{fe4f}' | '\u{ff01}'.. => &[YAHEI, YU],
        _ => &[UI, ("C:\\Windows\\Fonts\\seguisym.ttf", 0)],
    }
}

/// For a system without fontconfig's tools.
#[cfg(not(any(target_os = "macos", windows)))]
fn candidates(w: Wanted) -> Candidates {
    match w.c {
        '\u{2e80}'.. if w.japanese => &[
            ("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc", 0),
            ("/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc", 0),
        ],
        '\u{2e80}'.. => &[
            ("/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc", 2),
            ("/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc", 2),
            ("/usr/share/fonts/truetype/wqy/wqy-microhei.ttc", 0),
        ],
        _ => &[
            ("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf", 0),
            ("/usr/share/fonts/TTF/DejaVuSans.ttf", 0),
        ],
    }
}

#[cfg(test)]
#[path = "script_fonts_tests.rs"]
mod tests;
