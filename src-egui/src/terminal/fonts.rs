//! System fallback fonts for terminal glyphs JetBrains Mono lacks: CJK,
//! dingbats (`❯ ✓`), symbols, and Nerd Font icons in shell prompts.
//! egui has no system font fallback, so they are loaded explicitly.
//!
//! Loading happens once, the first time a terminal pane is drawn, on a
//! background thread (never at launch, so idle memory and startup are
//! untouched). Faces are appended at the lowest priority to the mono
//! families only, so UI text metrics do not change.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, Once};

use egui::epaint::text::{FontInsert, FontPriority, InsertFontFamily};
use egui::{FontData, FontFamily};

use crate::theme::fonts::family;

static LOADED: Once = Once::new();
/// What was loaded, to add again when the atlas is replaced.
static FACES: Mutex<Vec<FontInsert>> = Mutex::new(Vec::new());

/// Skip anything larger: a font file is held in memory whole.
const MAX_BYTES: u64 = 32 * 1024 * 1024;

fn candidates() -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = Vec::new();
    // A Nerd Font first: prompts (starship, p10k) use its private-use icons.
    if let Some(nerd) = find_nerd_font() {
        v.push(nerd);
    }
    let fixed: &[&str] = if cfg!(target_os = "macos") {
        &[
            "/System/Library/Fonts/Menlo.ttc",
            "/System/Library/Fonts/Apple Symbols.ttf",
            "/System/Library/Fonts/CJKSymbolsFallback.ttc",
            "/System/Library/Fonts/Hiragino Sans GB.ttc",
        ]
    } else if cfg!(windows) {
        &[
            "C:\\Windows\\Fonts\\consola.ttf",
            "C:\\Windows\\Fonts\\seguisym.ttf",
            "C:\\Windows\\Fonts\\msyh.ttc",
        ]
    } else {
        &[
            "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
            "/usr/share/fonts/TTF/DejaVuSansMono.ttf",
            "/usr/share/fonts/truetype/noto/NotoSansSymbols2-Regular.ttf",
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
        ]
    };
    v.extend(fixed.iter().map(PathBuf::from));
    v
}

/// An installed `*NerdFontMono-Regular` (or Symbols Nerd Font) file.
fn find_nerd_font() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(h) = &home {
        roots.push(h.join("Library/Fonts"));
        roots.push(h.join(".local/share/fonts"));
        roots.push(h.join(".nix-profile/share/fonts"));
    }
    roots.push(PathBuf::from("/Library/Fonts"));
    roots.push(PathBuf::from("/usr/share/fonts"));
    let mut best: Option<(u8, PathBuf)> = None;
    for root in roots {
        walk(&root, 4, &mut |p| {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or_default();
            let rank = if name.starts_with("SymbolsNerdFontMono-Regular") {
                0
            } else if name.contains("NerdFontMono-Regular") {
                1
            } else {
                return;
            };
            if best.as_ref().is_none_or(|(r, _)| rank < *r) {
                best = Some((rank, p.to_path_buf()));
            }
        });
    }
    best.map(|(_, p)| p)
}

fn walk(dir: &Path, depth: u8, f: &mut dyn FnMut(&Path)) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            if depth > 0 {
                walk(&p, depth - 1, f);
            }
        } else if p
            .extension()
            .and_then(|x| x.to_str())
            .is_some_and(|x| matches!(x.to_ascii_lowercase().as_str(), "ttf" | "otf" | "ttc"))
        {
            f(&p);
        }
    }
}

/// Keep the loaded fallbacks when the atlas is replaced.
pub fn extend(defs: &mut egui::FontDefinitions) {
    for face in FACES.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        crate::theme::fonts::append(defs, face);
    }
}

/// Start loading the fallbacks (once per process).
pub fn ensure_fallbacks(ctx: &egui::Context) {
    LOADED.call_once(|| {
        let ctx = ctx.clone();
        let _ = std::thread::Builder::new()
            .name("claudette-terminal-fonts".into())
            .spawn(move || {
                for path in candidates() {
                    let Ok(meta) = std::fs::metadata(&path) else {
                        continue;
                    };
                    if meta.len() > MAX_BYTES {
                        continue;
                    }
                    let Ok(bytes) = std::fs::read(&path) else {
                        continue;
                    };
                    let name = format!("terminal-fallback:{}", path.display());
                    let families = [
                        FontFamily::Monospace,
                        FontFamily::Name(family::MONO_500.into()),
                        FontFamily::Name(family::MONO_600.into()),
                    ]
                    .into_iter()
                    .map(|family| InsertFontFamily {
                        family,
                        priority: FontPriority::Lowest,
                    })
                    .collect();
                    let face = FontInsert::new(&name, FontData::from_owned(bytes), families);
                    FACES
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(face.clone());
                    ctx.add_font(face);
                    tracing::debug!(target: "claudette::terminal", font = %path.display(), "fallback font loaded");
                }
                ctx.request_repaint();
            });
    });
}
