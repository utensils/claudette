//! Installed system fonts for the Appearance font settings
//! (`font_family_sans` / `font_family_mono`).
//!
//! A chosen family goes in front of the bundled stack, so a missing one
//! silently falls back. egui
//! itself has no font database, so this module finds the family itself: it scans
//! the platform font directories (plus `fc-list` on Linux), reads only the
//! `name` and `OS/2` tables of each TTF / OTF / TTC face (seeking, not
//! loading whole files), and picks the upright faces nearest 400 / 500 /
//! 600 / 700. The chosen faces become the primary faces of their family
//! with Inter / JetBrains Mono kept as fallbacks (`fonts::definitions_with`).
//!
//! All IO runs on a background thread; [`sync`] is called every frame and
//! only rebuilds the font atlas (`Context::set_fonts`) when a selection
//! changes and its load finishes.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use egui::FontData;

pub mod catalog;

/// Upright weights the shell draws with.
pub const WEIGHTS: [u16; 4] = [400, 500, 600, 700];

/// The names (and weight) of one face in a font file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FaceInfo {
    pub path: PathBuf,
    /// Face index inside a collection (`0` for a plain TTF / OTF).
    pub index: u32,
    /// Name ID 1.
    pub family: String,
    /// Name ID 16 (typographic family), when present.
    pub typographic_family: Option<String>,
    /// Name ID 2.
    pub subfamily: String,
    /// `OS/2.usWeightClass` (400 when the table is missing).
    pub weight: u16,
    pub italic: bool,
}

impl FaceInfo {
    /// Whether the face belongs to `family` (case-insensitive, on either
    /// the typographic or the legacy family name).
    pub fn is_family(&self, family: &str) -> bool {
        let want = family.trim();
        self.typographic_family
            .as_deref()
            .is_some_and(|f| f.eq_ignore_ascii_case(want))
            || self.family.eq_ignore_ascii_case(want)
    }
}

// ------------------------------------------------------------- sfnt parsing

fn be16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes([*b.get(at)?, *b.get(at + 1)?]))
}

fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes([
        *b.get(at)?,
        *b.get(at + 1)?,
        *b.get(at + 2)?,
        *b.get(at + 3)?,
    ]))
}

fn read_at(r: &mut (impl Read + Seek), offset: u64, len: usize) -> Option<Vec<u8>> {
    r.seek(SeekFrom::Start(offset)).ok()?;
    let mut buf = vec![0; len];
    r.read_exact(&mut buf).ok()?;
    Some(buf)
}

/// The `name` table strings that matter, in platform preference order:
/// Windows English (US), any Windows, Unicode, then Mac Roman.
#[derive(Debug, Default)]
struct Names {
    family: Option<(u8, String)>,
    subfamily: Option<(u8, String)>,
    typographic_family: Option<(u8, String)>,
}

fn decode_name(platform: u16, encoding: u16, raw: &[u8]) -> Option<String> {
    let s = match platform {
        0 | 3 => {
            let units: Vec<u16> = raw
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&c| u16::from_be_bytes(c))
                .collect();
            String::from_utf16(&units).ok()?
        }
        // Mac Roman: the ASCII half is all a family name realistically uses.
        1 if encoding == 0 => raw.iter().map(|&b| b as char).collect(),
        _ => return None,
    };
    let s = s.trim().to_string();
    (!s.is_empty()).then_some(s)
}

fn parse_name_table(t: &[u8]) -> Names {
    let mut names = Names::default();
    let (Some(count), Some(storage)) = (be16(t, 2), be16(t, 4)) else {
        return names;
    };
    for i in 0..usize::from(count) {
        let rec = 6 + i * 12;
        let (Some(platform), Some(encoding), Some(language), Some(id), Some(len), Some(off)) = (
            be16(t, rec),
            be16(t, rec + 2),
            be16(t, rec + 4),
            be16(t, rec + 6),
            be16(t, rec + 8),
            be16(t, rec + 10),
        ) else {
            break;
        };
        let rank = match (platform, language) {
            (3, 0x0409) => 4,
            (3, _) => 3,
            (0, _) => 2,
            (1, 0) => 1,
            _ => continue,
        };
        let slot = match id {
            1 => &mut names.family,
            2 => &mut names.subfamily,
            16 => &mut names.typographic_family,
            _ => continue,
        };
        if slot.as_ref().is_some_and(|(r, _)| *r >= rank) {
            continue;
        }
        let start = usize::from(storage) + usize::from(off);
        let Some(raw) = t.get(start..start + usize::from(len)) else {
            continue;
        };
        if let Some(s) = decode_name(platform, encoding, raw) {
            *slot = Some((rank, s));
        }
    }
    names
}

/// The face at `offset` (an sfnt header), or `None` if it isn't one.
fn parse_face(r: &mut (impl Read + Seek), offset: u64) -> Option<(Names, u16, bool)> {
    let head = read_at(r, offset, 12)?;
    if !matches!(&head[0..4], [0, 1, 0, 0] | b"OTTO" | b"true") {
        return None;
    }
    let tables = usize::from(be16(&head, 4)?).min(512);
    let dir = read_at(r, offset + 12, tables * 16)?;
    let mut name = None;
    let mut os2 = None;
    for i in 0..tables {
        let rec = i * 16;
        let (off, len) = (be32(&dir, rec + 8)?, be32(&dir, rec + 12)?);
        match &dir[rec..rec + 4] {
            b"name" => name = Some((off, len)),
            b"OS/2" => os2 = Some((off, len)),
            _ => {}
        }
    }
    let (off, len) = name?;
    let table = read_at(r, u64::from(off), (len as usize).min(1 << 20))?;
    let names = parse_name_table(&table);
    let (weight, italic_bit) = os2
        .and_then(|(off, len)| read_at(r, u64::from(off), (len as usize).min(64)))
        .map(|t| {
            (
                be16(&t, 4).unwrap_or(400),
                be16(&t, 62).is_some_and(|s| s & 1 != 0),
            )
        })
        .unwrap_or((400, false));
    Some((names, weight, italic_bit))
}

/// Every face in a TTF / OTF / TTC file.
pub fn read_faces(r: &mut (impl Read + Seek), path: &Path) -> Vec<FaceInfo> {
    let Some(head) = read_at(r, 0, 12) else {
        return Vec::new();
    };
    let offsets: Vec<u64> = if &head[0..4] == b"ttcf" {
        let n = be32(&head, 8).unwrap_or(0).min(64) as usize;
        read_at(r, 12, n * 4)
            .map(|b| {
                (0..n)
                    .filter_map(|i| be32(&b, i * 4).map(u64::from))
                    .collect()
            })
            .unwrap_or_default()
    } else {
        vec![0]
    };
    offsets
        .into_iter()
        .enumerate()
        .filter_map(|(index, off)| {
            let (names, weight, italic_bit) = parse_face(r, off)?;
            let family = names.family?.1;
            let subfamily = names.subfamily.map(|(_, s)| s).unwrap_or_default();
            let lower = subfamily.to_ascii_lowercase();
            Some(FaceInfo {
                path: path.to_path_buf(),
                index: index as u32,
                family,
                typographic_family: names.typographic_family.map(|(_, s)| s),
                italic: italic_bit || lower.contains("italic") || lower.contains("oblique"),
                subfamily,
                weight,
            })
        })
        .collect()
}

// ---------------------------------------------------------------- discovery

/// Font directories for this platform, most specific first.
pub fn font_dirs() -> Vec<PathBuf> {
    let home = dirs::home_dir();
    let mut out = Vec::new();
    if cfg!(target_os = "macos") {
        if let Some(h) = &home {
            out.push(h.join("Library/Fonts"));
        }
        out.push("/Library/Fonts".into());
        out.push("/System/Library/Fonts".into());
    } else if cfg!(windows) {
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            out.push(PathBuf::from(local).join("Microsoft\\Windows\\Fonts"));
        }
        let windir = std::env::var_os("WINDIR").unwrap_or_else(|| "C:\\Windows".into());
        out.push(PathBuf::from(windir).join("Fonts"));
    } else {
        if let Some(h) = &home {
            out.push(h.join(".local/share/fonts"));
            out.push(h.join(".fonts"));
        }
        out.push("/usr/local/share/fonts".into());
        out.push("/usr/share/fonts".into());
    }
    out
}

fn is_font_file(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "ttf" | "otf" | "ttc"))
}

/// Font files under `dirs` (depth-limited, symlink loops impossible).
pub fn font_files(dirs: &[PathBuf]) -> Vec<PathBuf> {
    fn walk(dir: &Path, depth: u8, out: &mut Vec<PathBuf>) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in rd.flatten() {
            let Ok(ft) = entry.file_type() else { continue };
            let p = entry.path();
            if ft.is_dir() && depth < 4 {
                walk(&p, depth + 1, out);
            } else if (ft.is_file() || ft.is_symlink()) && is_font_file(&p) {
                out.push(p);
            }
        }
    }
    let mut out = Vec::new();
    for d in dirs {
        walk(d, 0, &mut out);
    }
    out
}

/// Linux: the files fontconfig maps `family` to (fast path; the directory
/// scan still runs when this finds nothing).
fn fontconfig_files(family: &str) -> Vec<PathBuf> {
    if !cfg!(target_os = "linux") {
        return Vec::new();
    }
    let Ok(out) = claudette::process::std_command("fc-list")
        .arg(format!(":family={family}"))
        .arg("file")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
    else {
        return Vec::new();
    };
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|l| l.trim().strip_suffix(':').map(PathBuf::from))
        .filter(|p| is_font_file(p))
        .collect()
}

/// The faces of `family` found in `files`.
pub fn faces_of(family: &str, files: &[PathBuf]) -> Vec<FaceInfo> {
    let mut out = Vec::new();
    for f in files {
        let Ok(mut file) = std::fs::File::open(f) else {
            continue;
        };
        out.extend(
            read_faces(&mut file, f)
                .into_iter()
                .filter(|face| face.is_family(family)),
        );
    }
    out
}

/// The upright face nearest each of [`WEIGHTS`] (italics only when the
/// family has nothing upright).
pub fn pick_weights(faces: &[FaceInfo]) -> Option<[FaceInfo; 4]> {
    let upright: Vec<&FaceInfo> = faces.iter().filter(|f| !f.italic).collect();
    let pool: Vec<&FaceInfo> = if upright.is_empty() {
        faces.iter().collect()
    } else {
        upright
    };
    if pool.is_empty() {
        return None;
    }
    let nearest = |target: u16| -> FaceInfo {
        (*pool
            .iter()
            .min_by_key(|f| (f.weight.abs_diff(target), f.weight))
            .expect("pool is not empty"))
        .clone()
    };
    Some(WEIGHTS.map(nearest))
}

/// Find `family` among the installed fonts.
pub fn find_family(family: &str, dirs: &[PathBuf]) -> Option<[FaceInfo; 4]> {
    let family = family.trim();
    if family.is_empty() {
        return None;
    }
    let fc = fontconfig_files(family);
    if !fc.is_empty()
        && let Some(found) = pick_weights(&faces_of(family, &fc))
    {
        return Some(found);
    }
    pick_weights(&faces_of(family, &font_files(dirs)))
}

/// A user family's faces, ready for `FontDefinitions` (one shared blob per
/// file, so a collection is read once).
#[derive(Clone)]
pub struct LoadedFamily {
    pub name: String,
    /// Faces for 400 / 500 / 600 / 700.
    pub faces: [FontData; 4],
    pub path: PathBuf,
}

impl std::fmt::Debug for LoadedFamily {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoadedFamily")
            .field("name", &self.name)
            .field("path", &self.path)
            .finish()
    }
}

/// Read the chosen faces from disk.
pub fn load(family: &str, picked: &[FaceInfo; 4]) -> Option<LoadedFamily> {
    let mut blobs: Vec<(PathBuf, egui::epaint::text::Blob)> = Vec::new();
    let mut faces = Vec::with_capacity(4);
    for face in picked {
        let blob = match blobs.iter().find(|(p, _)| *p == face.path) {
            Some((_, b)) => b.clone(),
            None => {
                let bytes = std::fs::read(&face.path).ok()?;
                let blob: egui::epaint::text::Blob = Arc::new(bytes);
                blobs.push((face.path.clone(), blob.clone()));
                blob
            }
        };
        faces.push(FontData::from_blob(blob, face.index));
    }
    Some(LoadedFamily {
        name: family.trim().to_string(),
        faces: faces.try_into().ok()?,
        path: picked[0].path.clone(),
    })
}

/// Whether egui can draw with `data`. epaint panics on a face it cannot
/// parse when the family is first used, so every face is probed in a
/// throwaway `Fonts` (on the loader thread) before it reaches the atlas.
pub fn parses(data: &FontData) -> bool {
    use egui::epaint::text::{FontDefinitions, Fonts, TextOptions};
    let mut defs = FontDefinitions::empty();
    defs.font_data
        .insert("probe".into(), Arc::new(data.clone()));
    defs.families
        .insert(egui::FontFamily::Proportional, vec!["probe".into()]);
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        Fonts::new(TextOptions::default(), defs).has_glyph(&egui::FontId::proportional(12.0), 'a')
    }))
    .unwrap_or(false)
}

/// Drop faces egui cannot draw with: a bad weight borrows the regular face;
/// a bad regular face loses the whole family (the bundled one is used).
pub fn validated(
    mut family: LoadedFamily,
    parses: impl Fn(&FontData) -> bool,
) -> Option<LoadedFamily> {
    if !parses(&family.faces[0]) {
        tracing::warn!(target: "claudette::egui", family = %family.name, path = %family.path.display(), "system font cannot be parsed; using the bundled face");
        return None;
    }
    let regular = family.faces[0].clone();
    for face in family.faces.iter_mut().skip(1) {
        if !parses(face) {
            *face = regular.clone();
        }
    }
    Some(family)
}

/// [`find_family`] + [`load`] + [`validated`].
pub fn resolve(family: &str, dirs: &[PathBuf]) -> Option<LoadedFamily> {
    validated(load(family, &find_family(family, dirs)?)?, parses)
}

/// User faces to put in front of the bundled ones.
#[derive(Debug, Clone, Default)]
pub struct UserFonts {
    pub sans: Option<LoadedFamily>,
    pub mono: Option<LoadedFamily>,
}

// ----------------------------------------------------------------- live sync

/// Where a font selection stands, for the Appearance hint.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum FontStatus {
    /// No custom family: the bundled face.
    #[default]
    Default,
    Loading,
    Loaded(PathBuf),
    /// Not installed (or unreadable): the bundled face is used.
    Missing,
}

#[derive(Default)]
struct Sync {
    wanted: Option<(String, String)>,
    /// Whether the atlas currently carries user faces.
    has_user: bool,
    pending: Option<Arc<Mutex<Option<UserFonts>>>>,
    sans: FontStatus,
    mono: FontStatus,
}

fn state(ctx: &egui::Context) -> Arc<Mutex<Sync>> {
    ctx.data_mut(|d| {
        d.get_temp_mut_or_default::<Arc<Mutex<Sync>>>(egui::Id::unique("claudette-user-fonts"))
            .clone()
    })
}

/// Apply the `font_family_sans` / `font_family_mono` selection. Cheap when
/// nothing changed, so it runs every frame.
pub fn sync(ctx: &egui::Context, sans: &str, mono: &str) {
    let wanted = (sans.trim().to_string(), mono.trim().to_string());
    let st = state(ctx);
    let mut st = st.lock().unwrap_or_else(|e| e.into_inner());
    if st.wanted.as_ref() != Some(&wanted) {
        st.wanted = Some(wanted.clone());
        let status = |name: &str| {
            if name.is_empty() {
                FontStatus::Default
            } else {
                FontStatus::Loading
            }
        };
        st.sans = status(&wanted.0);
        st.mono = status(&wanted.1);
        if wanted.0.is_empty() && wanted.1.is_empty() && !st.has_user {
            // Startup with the defaults: nothing to load or rebuild.
            st.pending = None;
            return;
        }
        let slot = Arc::new(Mutex::new(None));
        st.pending = Some(slot.clone());
        let ctx = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("claudette-user-fonts".into())
            .spawn(move || {
                let dirs = font_dirs();
                let pick = |name: &str| (!name.is_empty()).then(|| resolve(name, &dirs)).flatten();
                let fonts = UserFonts {
                    sans: pick(&wanted.0),
                    mono: pick(&wanted.1),
                };
                *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(fonts);
                ctx.request_repaint();
            });
        if let Err(e) = spawned {
            tracing::warn!(target: "claudette::egui", error = %e, "font loader thread failed");
            st.pending = None;
        }
        return;
    }
    let Some(ready) = st
        .pending
        .as_ref()
        .and_then(|slot| slot.lock().unwrap_or_else(|e| e.into_inner()).take())
    else {
        return;
    };
    st.pending = None;
    let outcome = |name: &str, loaded: &Option<LoadedFamily>| match loaded {
        _ if name.is_empty() => FontStatus::Default,
        Some(f) => FontStatus::Loaded(f.path.clone()),
        None => FontStatus::Missing,
    };
    let names = st.wanted.clone().unwrap_or_default();
    st.sans = outcome(&names.0, &ready.sans);
    st.mono = outcome(&names.1, &ready.mono);
    let has_user = ready.sans.is_some() || ready.mono.is_some();
    if !has_user && !st.has_user {
        return;
    }
    st.has_user = has_user;
    for (which, f) in [("sans", &ready.sans), ("mono", &ready.mono)] {
        if let Some(f) = f {
            tracing::info!(target: "claudette::egui", which, family = %f.name, path = %f.path.display(), "using system font");
        }
    }
    let mut fonts = super::fonts::definitions_with(&ready);
    crate::terminal::fonts::extend(&mut fonts);
    super::script_fonts::extend(ctx, &mut fonts);
    ctx.set_fonts(fonts);
    // `set_fonts` replaced the atlas: re-add the lazily loaded CJK faces.
    super::fonts::forget_cjk(ctx);
}

/// The status of the interface (`mono = false`) or monospace selection.
pub fn status(ctx: &egui::Context, mono: bool) -> FontStatus {
    let st = state(ctx);
    let st = st.lock().unwrap_or_else(|e| e.into_inner());
    if mono {
        st.mono.clone()
    } else {
        st.sans.clone()
    }
}

#[cfg(test)]
#[path = "system_fonts_tests.rs"]
mod tests;
