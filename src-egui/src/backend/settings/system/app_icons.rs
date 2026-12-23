//! The installed apps' own icons (`commands/apps/platform/*.rs`): the
//! bundle's `.icns` on macOS, the `.desktop` entry's `Icon=` elsewhere.
//! Loaded on a worker and kept in the egui context, so every place that draws
//! an app can ask by id.

use std::path::{Path, PathBuf};

use egui::{Context, Id, Painter, Rect, pos2};

use super::apps::{AppEntry, AppsConfig, DetectedApp};
use crate::ui::blocks::loader::Picture;

/// Twice the 22px tile.
const SIZE: usize = 64;

fn key(app: &str) -> Id {
    Id::unique(("app-icon", app))
}

/// Draw `app`'s icon into `rect`; `false` leaves the category tile to the caller.
pub fn paint(p: &Painter, rect: Rect, app: &str) -> bool {
    let Some(icon) = p.ctx().data(|d| d.get_temp::<Picture>(key(app))) else {
        return false;
    };
    let [w, h] = icon.size.map(|v| v.max(1) as f32);
    let fit = egui::vec2(w, h) * (rect.width() / w).min(rect.height() / h);
    p.image(
        icon.texture.id(),
        Rect::from_center_size(rect.center(), fit),
        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
        egui::Color32::WHITE,
    );
    true
}

/// Decode the icons not loaded yet. Blocking.
pub fn load(ctx: &Context, config: &AppsConfig, found: &[DetectedApp]) {
    for app in found {
        if ctx.data(|d| d.get_temp::<Picture>(key(&app.id)).is_some()) {
            continue;
        }
        let Some(entry) = config.apps.iter().find(|e| e.id == app.id) else {
            continue;
        };
        let Some((name, bytes)) = icon_bytes(entry, Path::new(&app.detected_path)) else {
            continue;
        };
        if let Ok(icon) = crate::ui::pictures::upload_limited(
            ctx,
            format!("app-icon:{}", app.id),
            &name,
            &bytes,
            SIZE,
        ) {
            ctx.data_mut(|d| d.insert_temp(key(&app.id), icon));
        }
    }
}

fn read_capped(path: &Path) -> Option<Vec<u8>> {
    let small = std::fs::metadata(path).ok()?.len() <= 8 * 1024 * 1024;
    small.then(|| std::fs::read(path).ok())?
}

#[cfg(target_os = "macos")]
fn icon_bytes(entry: &AppEntry, detected: &Path) -> Option<(String, Vec<u8>)> {
    let bundle = entry
        .mac_app_names
        .iter()
        .find_map(|n| super::apps::find_mac_app(n))
        .or_else(|| {
            detected
                .extension()
                .is_some_and(|x| x == "app")
                .then(|| detected.to_path_buf())
        })?;
    let out = claudette::process::std_command("/usr/libexec/PlistBuddy")
        .args(["-c", "Print :CFBundleIconFile"])
        .arg(bundle.join("Contents/Info.plist"))
        .output()
        .ok()
        .filter(|o| o.status.success())?;
    let mut file = PathBuf::from(String::from_utf8(out.stdout).ok()?.trim());
    if file.as_os_str().is_empty() {
        return None;
    }
    if file.extension().is_none() {
        file.set_extension("icns");
    }
    let data = read_capped(&bundle.join("Contents/Resources").join(file))?;
    Some(match icns_png(&data, SIZE) {
        Some(png) => ("icon.png".into(), png.to_vec()),
        // Older formats: let ImageIO have the whole file.
        None => ("icon.icns".into(), data),
    })
}

/// The smallest PNG entry at least `want` pixels wide, else the widest.
#[cfg(any(target_os = "macos", test))]
fn icns_png(data: &[u8], want: usize) -> Option<&[u8]> {
    let mut rest = data.strip_prefix(b"icns")?.get(4..)?;
    let mut best: Option<(usize, &[u8])> = None;
    while let Some(head) = rest.first_chunk::<8>() {
        let len = u32::from_be_bytes([head[4], head[5], head[6], head[7]]) as usize;
        let Some(body) = rest.get(8..len) else { break };
        if body.starts_with(b"\x89PNG")
            && let Some(w) = body.get(16..20).and_then(|b| b.try_into().ok())
        {
            let w = u32::from_be_bytes(w) as usize;
            let better =
                best.is_none_or(|(b, _)| if b >= want { w >= want && w < b } else { w > b });
            if better {
                best = Some((w, body));
            }
        }
        rest = &rest[len..];
    }
    best.map(|(_, body)| body)
}

#[cfg(not(target_os = "macos"))]
fn icon_bytes(entry: &AppEntry, detected: &Path) -> Option<(String, Vec<u8>)> {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let mut data = vec![PathBuf::from("/usr/share"), "/usr/local/share".into()];
    data.push("/var/lib/flatpak/exports/share".into());
    if let Some(home) = &home {
        data.push(home.join(".local/share"));
        data.push(home.join(".local/share/flatpak/exports/share"));
    }
    let path = desktop_icon(entry, detected, &data)?;
    Some((path.to_string_lossy().into_owned(), read_capped(&path)?))
}

/// The bitmap named by the matching `.desktop` file under the XDG `data`
/// directories. SVG themes are skipped: only macOS can rasterise them.
#[cfg(any(not(target_os = "macos"), test))]
fn desktop_icon(entry: &AppEntry, detected: &Path, data: &[PathBuf]) -> Option<PathBuf> {
    let plain = |s: &str| -> String {
        s.chars()
            .filter(char::is_ascii_alphanumeric)
            .map(|c| c.to_ascii_lowercase())
            .collect()
    };
    let binary = detected.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let needles: Vec<String> = [entry.id.as_str(), entry.name.as_str(), binary]
        .into_iter()
        .chain(entry.bin_names.iter().map(String::as_str))
        .map(plain)
        .filter(|n| !n.is_empty())
        .collect();
    let name = data.iter().find_map(|dir| {
        std::fs::read_dir(dir.join("applications"))
            .ok()?
            .flatten()
            .map(|f| f.path())
            .filter(|p| p.extension().is_some_and(|x| x == "desktop"))
            .find_map(|p| {
                let text = std::fs::read_to_string(&p).ok()?;
                let value = |k: &str| text.lines().find_map(|l| l.strip_prefix(k));
                let keys = [
                    plain(p.file_stem()?.to_str()?),
                    plain(value("Name=").unwrap_or("")),
                    plain(value("Exec=").unwrap_or("")),
                ];
                let ours = needles.iter().any(|n| keys.iter().any(|k| k.contains(n)));
                let icon = value("Icon=")?.trim();
                (ours && !icon.is_empty()).then(|| icon.to_owned())
            })
    })?;
    if Path::new(&name).is_absolute() {
        return Some(name.into()).filter(|p: &PathBuf| p.is_file());
    }
    let sizes = ["64x64", "128x128", "256x256", "48x48", "32x32"];
    data.iter()
        .flat_map(|dir| {
            sizes
                .iter()
                .map(move |s| dir.join("icons/hicolor").join(s).join("apps"))
                .chain([dir.join("pixmaps")])
        })
        .map(|dir| dir.join(format!("{name}.png")))
        .find(|p| p.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(width: u32) -> Vec<u8> {
        let mut b = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        b.extend(width.to_be_bytes());
        b
    }

    #[test]
    fn icns_picks_the_nearest_size_that_is_big_enough() {
        let mut data = b"icns\0\0\0\0".to_vec();
        for w in [16, 512, 128, 32] {
            let body = png(w);
            data.extend(b"ic07");
            data.extend((body.len() as u32 + 8).to_be_bytes());
            data.extend(body);
        }
        assert_eq!(icns_png(&data, 64), Some(&png(128)[..]));
        assert_eq!(icns_png(&data, 1024), Some(&png(512)[..]));
        assert_eq!(icns_png(b"icns\0\0\0\0ic07\0\0\0\x02", 64), None);
        assert_eq!(icns_png(b"not one", 64), None);
    }

    #[test]
    fn desktop_entry_names_the_icon() {
        let root = tempfile::tempdir().unwrap();
        let apps = root.path().join("applications");
        let icons = root.path().join("icons/hicolor/64x64/apps");
        std::fs::create_dir_all(&apps).unwrap();
        std::fs::create_dir_all(&icons).unwrap();
        std::fs::write(
            apps.join("zed.desktop"),
            "Name=Zed\nExec=zed %U\nIcon=zed-logo\n",
        )
        .unwrap();
        std::fs::write(icons.join("zed-logo.png"), b"x").unwrap();
        let entry: AppEntry = serde_json::from_str(
            r#"{"id":"zed","name":"Zed","category":"editor","bin_names":["zed"]}"#,
        )
        .unwrap();
        let found = desktop_icon(&entry, Path::new("/usr/bin/zed"), &[root.path().into()]);
        assert_eq!(found, Some(icons.join("zed-logo.png")));
    }
}
