//! User themes from `~/.claudette/themes/*.json`, in Claudette's own shape
//! (`id` / `name` / `colors` with bare token names) or as a Base16 scheme
//! (`base00`–`base0F`, flat or under `palette`).
//!
//! A user
//! theme layers its colours over the `default-dark` or `default-light`
//! baseline, plus the stylesheet's `[data-user-theme]` rules that re-derive
//! the refresh tokens from the user's palette (`css::Stylesheet::cascade_user`).

use std::collections::HashMap;
use std::path::Path;

use serde::Deserialize;

/// Files over this size are skipped (`MAX_THEME_FILE_BYTES`).
const MAX_THEME_FILE_BYTES: u64 = 1024 * 1024;

/// A parsed user theme, already converted to Claudette tokens.
#[derive(Debug, Clone, PartialEq)]
pub struct UserTheme {
    pub id: String,
    pub name: String,
    pub description: Option<String>,
    pub author: Option<String>,
    /// Bare token name (`app-bg`) → CSS value.
    pub colors: HashMap<String, String>,
}

impl UserTheme {
    /// `color-scheme: light` themes sit on the light baseline.
    pub fn is_light(&self) -> bool {
        self.colors.get("color-scheme").map(String::as_str) == Some("light")
    }
}

#[derive(Deserialize)]
struct Native {
    id: String,
    name: String,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    author: Option<String>,
    colors: HashMap<String, String>,
}

const BASE16: [&str; 16] = [
    "00", "01", "02", "03", "04", "05", "06", "07", "08", "09", "0A", "0B", "0C", "0D", "0E", "0F",
];

fn normalize_hex(value: &str) -> Option<String> {
    let v = value.trim().trim_start_matches('#');
    if !v.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    match v.len() {
        6 => Some(format!("#{}", v.to_ascii_lowercase())),
        3 => {
            let mut out = String::from("#");
            for c in v.chars() {
                out.push(c);
                out.push(c);
            }
            Some(out.to_ascii_lowercase())
        }
        _ => None,
    }
}

/// `readBase16Slot`: `base0A`, `base0a`, `palette.base0A`, `palette.base0a`.
fn slot<'a>(colors: &'a HashMap<String, String>, suffix: &str) -> Option<&'a str> {
    let upper = format!("base{suffix}");
    let lower = format!("base{}", suffix.to_ascii_lowercase());
    [
        upper.clone(),
        lower.clone(),
        format!("palette.{upper}"),
        format!("palette.{lower}"),
    ]
    .iter()
    .find_map(|k| colors.get(k).map(String::as_str))
}

/// Token names that mark a hand-authored Claudette theme (`THEMEABLE_VARS`,
/// the subset a Base16 file could never carry by accident).
fn is_claudette_token(key: &str) -> bool {
    const PREFIXES: [&str; 14] = [
        "accent-",
        "app-bg",
        "sidebar-",
        "text-",
        "chat-",
        "terminal-",
        "diff-",
        "syntax-",
        "status-",
        "badge-",
        "category-",
        "shadow-",
        "surface-",
        "hover-bg",
    ];
    key == "divider"
        || key == "selected-bg"
        || key == "on-accent"
        || key == "color-scheme"
        || PREFIXES.iter().any(|p| key.starts_with(p))
}

/// `detectBase16`: every slot present and valid, and no Claudette token.
pub fn detect_base16(colors: &HashMap<String, String>) -> bool {
    if colors.keys().any(|k| is_claudette_token(k)) {
        return false;
    }
    BASE16
        .iter()
        .all(|s| slot(colors, s).and_then(normalize_hex).is_some())
}

fn luminance(hex: &str) -> f32 {
    let v = hex.trim_start_matches('#');
    let ch = |i: usize| u8::from_str_radix(&v[i..i + 2], 16).unwrap_or(0) as f32;
    (0.299 * ch(0) + 0.587 * ch(2) + 0.114 * ch(4)) / 255.0
}

/// `convertBase16ToClaudette`, mapping for mapping.
pub fn convert_base16(colors: &HashMap<String, String>) -> Option<HashMap<String, String>> {
    let mut p: HashMap<&str, String> = HashMap::new();
    for s in BASE16 {
        p.insert(s, normalize_hex(slot(colors, s)?)?);
    }
    let b = |s: &str| p[s].clone();
    let variant = colors
        .get("variant")
        .map(|v| v.to_ascii_lowercase())
        .unwrap_or_default();
    let scheme = match variant.as_str() {
        "light" | "dark" => variant.clone(),
        _ if luminance(&b("00")) < 0.5 => "dark".into(),
        _ => "light".into(),
    };
    let rgb = |hex: &str| {
        let v = hex.trim_start_matches('#');
        let ch = |i: usize| u8::from_str_radix(&v[i..i + 2], 16).unwrap_or(0);
        format!("{}, {}, {}", ch(0), ch(2), ch(4))
    };
    let pairs: Vec<(&str, String)> = vec![
        ("color-scheme", scheme),
        ("app-bg", b("00")),
        ("sidebar-bg", b("01")),
        ("sidebar-border", b("02")),
        ("chat-input-bg", b("01")),
        ("chat-header-bg", b("01")),
        ("chat-user-bg", b("01")),
        ("terminal-bg", b("00")),
        ("terminal-tab-bg", b("01")),
        ("terminal-tab-active-bg", b("02")),
        ("text-primary", b("05")),
        ("text-muted", b("04")),
        ("text-dim", b("03")),
        ("text-faint", b("03")),
        ("text-separator", b("02")),
        ("on-accent", b("07")),
        ("divider", b("02")),
        ("selected-bg", b("02")),
        ("status-running", b("0B")),
        ("status-stopped", b("08")),
        ("badge-done", b("0B")),
        ("badge-plan", b("0D")),
        ("badge-ask", b("0A")),
        ("accent-neutral", b("04")),
        ("accent-primary", b("0E")),
        ("accent-primary-rgb", rgb(&b("0E"))),
        ("accent-dim", b("0F")),
        ("diff-added-text", b("0B")),
        ("diff-removed-text", b("08")),
        ("diff-hunk-header", b("0D")),
        ("diff-line-number", b("03")),
        ("syntax-variable", b("08")),
        ("syntax-number", b("09")),
        ("syntax-type", b("0A")),
        ("syntax-string", b("0B")),
        ("syntax-operator", b("0C")),
        ("syntax-function", b("0D")),
        ("syntax-keyword", b("0E")),
        ("syntax-comment", b("03")),
        ("accent-success", b("0B")),
        ("accent-warning", b("09")),
        ("accent-error", b("08")),
        ("accent-info", b("0D")),
        ("accent-secondary", b("0F")),
        ("accent-tertiary", b("0E")),
    ];
    Some(pairs.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

/// `parse_theme_file`: the native shape first, then a Base16 scheme whose
/// string fields (and `palette` children as `palette.baseXX`) become colours.
pub fn parse_theme_file(content: &str, file_stem: &str) -> Result<UserTheme, String> {
    let raw = match serde_json::from_str::<Native>(content) {
        Ok(n) => UserTheme {
            id: n.id,
            name: n.name,
            description: n.description,
            author: n.author,
            colors: n.colors,
        },
        Err(native) => {
            let value: serde_json::Value = serde_json::from_str(content)
                .map_err(|e| format!("invalid JSON: {e} (native parse: {native})"))?;
            let obj = value.as_object().ok_or_else(|| {
                format!("theme file must be a JSON object (native parse: {native})")
            })?;
            let mut colors: HashMap<String, String> = obj
                .iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                .collect();
            if let Some(palette) = obj.get("palette").and_then(|v| v.as_object()) {
                for (k, v) in palette {
                    if let Some(s) = v.as_str() {
                        colors.insert(format!("palette.{k}"), s.to_string());
                    }
                }
            }
            let missing: Vec<String> = BASE16
                .iter()
                .filter(|s| slot(&colors, s).and_then(normalize_hex).is_none())
                .map(|s| format!("base{s}"))
                .collect();
            if !missing.is_empty() {
                return Err(format!(
                    "not a Claudette theme (native parse: {native}); base16 fallback rejected: {}",
                    missing.join(", ")
                ));
            }
            let name = colors
                .get("scheme")
                .or_else(|| colors.get("name"))
                .cloned()
                .unwrap_or_else(|| file_stem.to_string());
            UserTheme {
                id: file_stem.to_string(),
                name,
                description: colors.get("description").cloned(),
                author: colors.get("author").cloned(),
                colors,
            }
        }
    };
    // `loadAllThemes`: Base16 payloads convert to Claudette tokens.
    if detect_base16(&raw.colors)
        && let Some(colors) = convert_base16(&raw.colors)
    {
        return Ok(UserTheme { colors, ..raw });
    }
    Ok(raw)
}

/// Every parseable `*.json` in `dir`, sorted by name; bad files are logged
/// and skipped, as in the desktop app.
pub fn load_dir(dir: &Path) -> Vec<UserTheme> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paths: Vec<_> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    paths.sort();
    let mut out = Vec::new();
    for path in paths {
        if std::fs::metadata(&path).is_ok_and(|m| m.len() > MAX_THEME_FILE_BYTES) {
            tracing::warn!(target: "claudette::egui", path = %path.display(), "skipping theme file: too large");
            continue;
        }
        let Ok(content) = std::fs::read_to_string(&path) else {
            continue;
        };
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("unnamed");
        match parse_theme_file(&content, stem) {
            Ok(t) => out.push(t),
            Err(reason) => {
                tracing::warn!(target: "claudette::egui", path = %path.display(), %reason, "skipping theme file")
            }
        }
    }
    out
}

/// `~/.claudette/themes/` (`claudette::path::claudette_home`).
pub fn load_dir_default() -> Vec<UserTheme> {
    load_dir(&claudette::path::claudette_home().join("themes"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE16_FLAT: &str = r##"{
        "scheme": "Ocean", "author": "x",
        "base00": "#2b303b", "base01": "#343d46", "base02": "#4f5b66", "base03": "#65737e",
        "base04": "#a7adba", "base05": "#c0c5ce", "base06": "#dfe1e8", "base07": "#eff1f5",
        "base08": "#bf616a", "base09": "#d08770", "base0A": "#ebcb8b", "base0B": "#a3be8c",
        "base0C": "#96b5b4", "base0D": "#8fa1b3", "base0E": "#b48ead", "base0F": "#ab7967"
    }"##;

    #[test]
    fn native_shape_keeps_its_tokens() {
        let t = parse_theme_file(
            r##"{"id":"mine","name":"Mine","colors":{"accent-primary":"#ff00aa","app-bg":"#111111"}}"##,
            "file",
        )
        .unwrap();
        assert_eq!(t.id, "mine");
        assert_eq!(t.name, "Mine");
        assert_eq!(t.colors["accent-primary"], "#ff00aa");
        assert!(!t.is_light());
    }

    #[test]
    fn base16_flat_converts_to_claudette_tokens() {
        let t = parse_theme_file(BASE16_FLAT, "ocean").unwrap();
        assert_eq!(t.id, "ocean");
        assert_eq!(t.name, "Ocean");
        assert_eq!(t.colors["app-bg"], "#2b303b");
        assert_eq!(t.colors["sidebar-bg"], "#343d46");
        assert_eq!(t.colors["accent-primary"], "#b48ead");
        assert_eq!(t.colors["accent-primary-rgb"], "180, 142, 173");
        assert_eq!(t.colors["syntax-keyword"], "#b48ead");
        assert_eq!(t.colors["color-scheme"], "dark");
        assert!(!t.colors.contains_key("base00"));
    }

    #[test]
    fn base16_palette_shape_short_hex_and_light_variant() {
        let t = parse_theme_file(
            r##"{"name":"Paper","variant":"light","palette":{
            "base00":"fff","base01":"#eeeeee","base02":"#dddddd","base03":"#cccccc",
            "base04":"#bbbbbb","base05":"#222222","base06":"#111111","base07":"#000000",
            "base08":"#aa0000","base09":"#aa5500","base0a":"#aaaa00","base0B":"#00aa00",
            "base0C":"#00aaaa","base0D":"#0000aa","base0E":"#aa00aa","base0F":"#550000"}}"##,
            "paper",
        )
        .unwrap();
        assert_eq!(t.colors["app-bg"], "#ffffff");
        assert_eq!(t.colors["syntax-type"], "#aaaa00");
        assert!(t.is_light());
    }

    #[test]
    fn hybrid_files_stay_claudette_and_bad_files_are_rejected() {
        let mut colors: HashMap<String, String> =
            serde_json::from_str::<serde_json::Value>(BASE16_FLAT)
                .unwrap()
                .as_object()
                .unwrap()
                .iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                .collect();
        colors.insert("accent-primary".into(), "#123456".into());
        assert!(!detect_base16(&colors));
        assert!(parse_theme_file("[1,2]", "x").is_err());
        assert!(parse_theme_file("{nope", "x").is_err());
        let err = parse_theme_file(r##"{"base00":"#000000"}"##, "x").unwrap_err();
        assert!(err.contains("base01"), "{err}");
    }

    #[test]
    fn load_dir_skips_non_json_and_bad_files() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("ocean.json"), BASE16_FLAT).unwrap();
        std::fs::write(dir.path().join("broken.json"), "{").unwrap();
        std::fs::write(dir.path().join("notes.txt"), "hi").unwrap();
        let themes = load_dir(dir.path());
        assert_eq!(themes.len(), 1);
        assert_eq!(themes[0].id, "ocean");
        assert!(load_dir(&dir.path().join("missing")).is_empty());
    }
}
