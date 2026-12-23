//! The system font list and menu previews. Start on the Appearance page,
//! never at launch. Keep the preview faces out of the application's atlas.
use super::{FaceInfo, font_dirs, font_files, read_faces};
use egui::{Color32, ColorImage, Context, FontId, TextureHandle};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    sync::{Arc, OnceLock, mpsc},
};

#[derive(Debug)]
pub struct Family {
    pub name: String,
    pub lower: String,
    pub mono: bool,
    face: Option<FaceInfo>,
}

/// This only affects group order. Both selectors
/// offer the entire list, including proportional fonts for the editor.
fn looks_mono(lower: &str) -> bool {
    const MARKERS: &[&str] = &[
        "mono",
        "code",
        "consol",
        "courier",
        "menlo",
        "monaco",
        "terminal",
        "fixed",
        "hack",
        "iosevka",
        "pragmata",
        "victor",
        "jetbrains",
        "cascadia",
        "inconsolata",
        "fantasque",
        "monaspace",
        "0xproto",
        "monocraft",
        "firacode",
        "sourcecode",
        "sfmono",
        "droidsansmono",
        "ubuntumono",
        "robotomono",
        "ibmplexmono",
        "notosansmono",
        "liberationmono",
        "anonymouspro",
        "commitmono",
        "geistmono",
        "maplemono",
        "intelonemono",
    ];
    lower
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .any(|word| MARKERS.contains(&word))
        || lower.contains("anonymous pro")
}

#[cfg(target_os = "macos")]
fn appkit_families() -> Vec<String> {
    use objc2_app_kit::NSFontManager;
    let Some(mtm) = objc2_foundation::MainThreadMarker::new() else {
        return Vec::new();
    };
    NSFontManager::sharedFontManager(mtm)
        .availableFontFamilies()
        .iter()
        .map(|s| s.to_string())
        .collect()
}

fn collect(names: Vec<String>, faces: impl Iterator<Item = FaceInfo>) -> Vec<Family> {
    let mut by_name = BTreeMap::<String, FaceInfo>::new();
    for face in faces {
        for name in std::iter::once(&face.family).chain(face.typographic_family.as_ref()) {
            let nearest = |f: &FaceInfo| (f.italic, f.weight.abs_diff(400));
            if by_name
                .get(name)
                .is_none_or(|old| nearest(&face) < nearest(old))
            {
                by_name.insert(name.clone(), face.clone());
            }
        }
    }
    let names = if names.is_empty() {
        by_name
            .values()
            .map(|f| f.typographic_family.as_ref().unwrap_or(&f.family).clone())
            .collect()
    } else {
        names
    };
    names
        .into_iter()
        .map(|name| name.trim().to_owned())
        .filter(|name| !name.is_empty() && !name.starts_with(['.', '#']))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .map(|name| {
            let lower = name.to_lowercase();
            Family {
                mono: looks_mono(&lower),
                face: by_name.remove(&name),
                name,
                lower,
            }
        })
        .collect()
}

fn discover(names: Vec<String>) -> Vec<Family> {
    #[cfg(target_os = "linux")]
    let names = claudette::process::std_command("fc-list")
        .args([":", "family"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .split([',', '\n'])
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or(names);
    let files = font_files(&font_dirs());
    let faces = files.iter().flat_map(|path| {
        std::fs::File::open(path)
            .map(|mut file| read_faces(&mut file, path))
            .unwrap_or_default()
    });
    collect(names, faces)
}

/// Cached. AppKit only supplies names on the main
/// thread. Reading font metadata and rendering samples run on workers.
pub fn families(ctx: &Context) -> Option<&'static [Family]> {
    static NAMES: OnceLock<Vec<Family>> = OnceLock::new();
    static START: std::sync::Once = std::sync::Once::new();
    START.call_once(|| {
        #[cfg(target_os = "macos")]
        let names = appkit_families();
        #[cfg(not(target_os = "macos"))]
        let names = Vec::new();
        let ctx = ctx.clone();
        if std::thread::Builder::new()
            .name("font-catalog".into())
            .spawn(move || {
                let _ = NAMES.set(discover(names));
                ctx.request_repaint();
            })
            .is_err()
        {
            let _ = NAMES.set(Vec::new());
        }
    });
    NAMES.get().map(Vec::as_slice)
}

/// A single sample at its final device scale. Only copy the shaped ink,
/// not the whole font file or the temporary atlas, to the preview cache.
fn preview(label: &str, face: &FaceInfo, px: u32) -> Option<ColorImage> {
    use egui::epaint::text::{FontData, FontDefinitions, Fonts, TextOptions};
    use std::io::Read;
    const MAX_BYTES: u64 = 64 * 1024 * 1024;
    let file = std::fs::File::open(&face.path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.len() > MAX_BYTES {
        return None;
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes).ok()?;
    if bytes.len() as u64 > MAX_BYTES {
        return None;
    }
    let data = FontData::from_blob(Arc::new(bytes), face.index);
    let mut defs = FontDefinitions::empty();
    defs.font_data.insert("sample".into(), Arc::new(data));
    defs.families
        .insert(egui::FontFamily::Proportional, vec!["sample".into()]);
    // Some installed faces are not sfnt faces accepted by epaint.
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let mut fonts = Fonts::new(TextOptions::default(), defs);
        let id = FontId::proportional(px as f32);
        if !label
            .chars()
            .filter(|c| !c.is_whitespace())
            .all(|c| fonts.has_glyph(&id, c))
        {
            return None;
        }
        let line =
            fonts
                .with_pixels_per_point(1.)
                .layout_no_wrap(label.to_owned(), id, Color32::WHITE);
        let row = line.rows.first()?;
        let bounds = row.visuals.mesh_bounds;
        let size = bounds.size().ceil();
        if !size.is_finite() || size.x > 1800. || size.y > 192. || size.x < 1. || size.y < 1. {
            return None;
        }
        let mut image =
            ColorImage::filled([size.x as usize, size.y as usize], Color32::TRANSPARENT);
        let atlas = fonts.texture_atlas().image();
        for glyph in &row.glyphs {
            let uv = glyph.uv_rect;
            let pos = (glyph.pos + uv.offset - bounds.min).round();
            for (dy, y) in (uv.min[1]..uv.max[1]).enumerate() {
                for (dx, x) in (uv.min[0]..uv.max[0]).enumerate() {
                    let dest = (pos.x as usize + dx, pos.y as usize + dy);
                    if dest.0 < image.width() && dest.1 < image.height() {
                        image[dest] = image[dest].blend(atlas[(x as usize, y as usize)]);
                    }
                }
            }
        }
        Some(image)
    }))
    .ok()
    .flatten()
}

type Sample = (usize, u32);
type Batch = Vec<(Sample, Option<TextureHandle>)>;

/// Keep a small cache across searches. Only the rows visible in the most
/// recent frame can start work. Fast scrolling cannot grow an unbounded queue.
#[derive(Default)]
pub struct Previews {
    ready: VecDeque<(Sample, Option<TextureHandle>)>,
    loading: Option<mpsc::Receiver<Batch>>,
    pending: Vec<Sample>,
}

impl std::fmt::Debug for Previews {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Previews")
            .field("ready", &self.ready.len())
            .finish_non_exhaustive()
    }
}

impl Previews {
    pub fn get(&mut self, index: usize, pixels: u32) -> Option<&TextureHandle> {
        let key = (index, pixels);
        if let Some(i) = self.ready.iter().position(|(k, _)| *k == key) {
            return self.ready[i].1.as_ref();
        }
        if !self.pending.contains(&key) {
            self.pending.push(key);
        }
        None
    }

    pub fn finish_frame(&mut self, ctx: &Context, families: &'static [Family]) {
        let mut pending = std::mem::take(&mut self.pending);
        if let Some(rx) = &self.loading {
            match rx.try_recv() {
                Ok(batch) => {
                    for item in batch {
                        pending.retain(|k| *k != item.0);
                        self.ready.push_front(item);
                    }
                    self.ready.truncate(48);
                    ctx.request_repaint();
                }
                Err(mpsc::TryRecvError::Empty) => return,
                Err(mpsc::TryRecvError::Disconnected) => {}
            }
            self.loading = None;
        }
        if pending.is_empty() {
            return;
        }
        let ctx = ctx.clone();
        let (tx, rx) = mpsc::channel();
        if std::thread::Builder::new()
            .name("font-samples".into())
            .spawn(move || {
                let batch = pending
                    .into_iter()
                    .map(|key @ (i, px)| {
                        let f = &families[i];
                        let image = f.face.as_ref().and_then(|face| preview(&f.name, face, px));
                        let texture = image.map(|image| {
                            ctx.load_texture("font-sample", image, egui::TextureOptions::LINEAR)
                        });
                        (key, texture)
                    })
                    .collect();
                let _ = tx.send(batch);
                ctx.request_repaint();
            })
            .is_ok()
        {
            self.loading = Some(rx);
        }
    }
}

#[cfg(test)]
pub(crate) fn fixture(names: &[&str]) -> Vec<Family> {
    collect(
        names.iter().map(|s| s.to_string()).collect(),
        std::iter::empty(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn font_catalog_excludes_private_families_and_groups_common_monospace_names() {
        let list = fixture(&[
            ".private",
            "#hidden",
            "  ",
            "Menlo",
            "Menlo",
            "JetBrainsMono Nerd Font Mono",
            "Inter",
            "FiraCode",
            "IBM Plex Mono",
            "Monotype Corsiva",
        ]);
        assert_eq!(list.len(), 6);
        assert_eq!(
            list.iter()
                .filter(|f| f.mono)
                .map(|f| f.name.as_str())
                .collect::<Vec<_>>(),
            [
                "FiraCode",
                "IBM Plex Mono",
                "JetBrainsMono Nerd Font Mono",
                "Menlo"
            ]
        );
    }

    #[test]
    fn font_preview_draws_distinct_installed_faces_without_changing_the_app_atlas() {
        let render = |file: &str| {
            let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("assets/fonts")
                .join(file);
            let mut f = std::fs::File::open(&path).unwrap();
            let face = read_faces(&mut f, &path).remove(0);
            let image = preview("Example", &face, 28).unwrap();
            assert!(image.pixels().iter().filter(|p| p.a() > 0).count() > 50);
            assert!(image.width() < 300 && image.height() < 60);
            image
        };
        let sans = render("Inter-Regular.ttf");
        let mono = render("JetBrainsMono-Regular.ttf");
        assert_ne!(sans.pixels(), mono.pixels());
    }
}
