//! The persisted layout (`app_settings["view:state"]`, also written by
//! earlier releases), read so the app opens with the
//! same sidebar widths, open file tabs and file-tree expansion.
//!
//! Widths are logical px before UI zoom, which is exactly an egui point
//! under `ctx.set_zoom_factor(ui_font_size / 13)`, so they apply unscaled.

use std::collections::{HashMap, HashSet};

pub mod saved;

use serde_json::{Value, json};

pub fn layout(s: &crate::state::AppState) -> Option<Value> {
    let value = match s.settings.get("view:state") {
        Some(raw) => serde_json::from_str(raw).ok()?,
        None => json!({"version":1}),
    };
    (value.get("version")?.as_i64() == Some(1)).then_some(value)
}

pub fn valid_tab_path(path: &str) -> bool {
    !path.is_empty()
        && !path.contains('\0')
        && !path.starts_with(['/', '\\'])
        && path.as_bytes().get(1) != Some(&b':')
        && !path.split(['/', '\\']).any(|segment| segment == "..")
}

/// Saved agent notes reopen through the same read-only, canonical path
/// check as a fresh click. Keep ordinary file and diff paths relative.
pub fn valid_file_tab_path(path: &str) -> bool {
    valid_tab_path(path)
        || (!path.contains('\0')
            && !path.starts_with("//")
            && !path.starts_with(r"\\")
            && claudette::agent_files::looks_like_agent_file(std::path::Path::new(path)))
}

pub const SIDEBAR_DEFAULT: f32 = 260.0;
pub const RIGHT_SIDEBAR_DEFAULT: f32 = 250.0;
pub const WIDTH_MIN: f32 = 150.0;
pub const WIDTH_MAX: f32 = 600.0;
/// The chat editor's height, as dragged. Its default is the minimum.
pub const COMPOSER_MIN: f32 = 52.0;
pub const COMPOSER_MAX: f32 = 1200.0;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ViewState {
    pub sidebar_width: Option<f32>,
    pub right_sidebar_width: Option<f32>,
    pub composer_height: Option<f32>,
    pub sidebar_visible: Option<bool>,
    pub right_sidebar_visible: Option<bool>,
    pub file_tabs: HashMap<String, Vec<String>>,
    /// Directory paths without the trailing `/` the stored document has.
    pub expanded_dirs: HashMap<String, HashSet<String>>,
    pub selected_path: HashMap<String, String>,
    pub collapsed_repos: HashSet<String>,
}

fn clamp_width(v: Option<&Value>) -> Option<f32> {
    let n = v?.as_f64()? as f32;
    n.is_finite().then(|| n.round().clamp(WIDTH_MIN, WIDTH_MAX))
}

/// Parse `view:state`, falling back to the legacy per-key widths.
pub fn parse(
    raw: Option<&str>,
    legacy_left: Option<&str>,
    legacy_right: Option<&str>,
) -> ViewState {
    let legacy = |s: Option<&str>| {
        s.and_then(|s| s.trim().parse::<f32>().ok())
            .map(|n| n.round().clamp(WIDTH_MIN, WIDTH_MAX))
    };
    let mut out = ViewState {
        sidebar_width: legacy(legacy_left),
        right_sidebar_width: legacy(legacy_right),
        ..ViewState::default()
    };
    let Some(v) = raw.and_then(|r| serde_json::from_str::<Value>(r).ok()) else {
        return out;
    };
    if v.get("version").and_then(Value::as_i64) != Some(1) {
        return out;
    }
    if let Some(w) = clamp_width(v.get("sidebarWidth")) {
        out.sidebar_width = Some(w);
    }
    if let Some(w) = clamp_width(v.get("rightSidebarWidth")) {
        out.right_sidebar_width = Some(w);
    }
    let height = v.get("composerHeight").and_then(Value::as_f64);
    out.composer_height = height.map(|h| h.clamp(COMPOSER_MIN.into(), COMPOSER_MAX.into()) as f32);
    out.sidebar_visible = v.get("sidebarVisible").and_then(Value::as_bool);
    out.right_sidebar_visible = v.get("rightSidebarVisible").and_then(Value::as_bool);
    if let Some(m) = v.get("fileTabsByWorkspace").and_then(Value::as_object) {
        for (ws, tabs) in m {
            let mut seen = HashSet::new();
            let tabs: Vec<String> = tabs
                .as_array()
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .filter(|p| valid_file_tab_path(p) && seen.insert(*p))
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default();
            if !tabs.is_empty() {
                out.file_tabs.insert(ws.clone(), tabs);
            }
        }
    }
    if let Some(m) = v
        .get("allFilesExpandedDirsByWorkspace")
        .and_then(Value::as_object)
    {
        for (ws, dirs) in m {
            let set: HashSet<String> = dirs
                .as_object()
                .map(|o| {
                    o.iter()
                        .filter(|(_, open)| open.as_bool() == Some(true))
                        .map(|(d, _)| d.trim_end_matches('/').to_string())
                        .filter(|d| !d.is_empty())
                        .collect()
                })
                .unwrap_or_default();
            out.expanded_dirs.insert(ws.clone(), set);
        }
    }
    if let Some(m) = v
        .get("allFilesSelectedPathByWorkspace")
        .and_then(Value::as_object)
    {
        for (ws, p) in m {
            if let Some(p) = p.as_str() {
                out.selected_path.insert(ws.clone(), p.to_string());
            }
        }
    }
    if let Some(m) = v.get("repoCollapsed").and_then(Value::as_object) {
        out.collapsed_repos = m
            .iter()
            .filter(|(_, c)| c.as_bool() == Some(true))
            .map(|(id, _)| id.clone())
            .collect();
    }
    out
}

/// Rewrite the widths inside an existing `view:state` document, keeping every
/// other key. `None` when there is no v1 document to update.
pub fn with_widths(raw: Option<&str>, left: f32, right: f32) -> Option<String> {
    with(raw, &[("sidebarWidth", left), ("rightSidebarWidth", right)])
}

/// Like [`with_widths`], for whole-pixel sizes by key.
pub fn with(raw: Option<&str>, sizes: &[(&str, f32)]) -> Option<String> {
    let mut v: Value = serde_json::from_str(raw?).ok()?;
    if v.get("version").and_then(Value::as_i64) != Some(1) {
        return None;
    }
    let obj = v.as_object_mut()?;
    for (key, size) in sizes {
        obj.insert((*key).into(), Value::from(size.round() as i64));
    }
    serde_json::to_string(&v).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_tabs_are_relative_unique_and_safe_to_restore() {
        let raw = r#"{"version":1,"fileTabsByWorkspace":{"w":["f.rs","f.rs","","../danger","/abs","src/g.rs","C:\\abs","..\\bad",null]}}"#;
        assert_eq!(
            parse(Some(raw), None, None).file_tabs["w"],
            ["f.rs", "src/g.rs"]
        );
    }

    const RAW: &str = r#"{"version":1,"sidebarVisible":true,"rightSidebarVisible":false,
        "sidebarWidth":293,"rightSidebarWidth":301,
        "fileTabsByWorkspace":{"w":["contrib/a","contrib/README.md"]},
        "allFilesExpandedDirsByWorkspace":{"w":{"contrib/":true,"apps/":false}},
        "allFilesSelectedPathByWorkspace":{"w":"contrib/README.md"},
        "repoCollapsed":{"r1":true,"r2":false}}"#;

    #[test]
    fn parses_saved_view_state() {
        let v = parse(Some(RAW), Some("200"), None);
        assert_eq!(v.sidebar_width, Some(293.0));
        assert_eq!(v.right_sidebar_width, Some(301.0));
        assert_eq!(v.right_sidebar_visible, Some(false));
        assert_eq!(v.file_tabs["w"], vec!["contrib/a", "contrib/README.md"]);
        assert!(v.expanded_dirs["w"].contains("contrib"));
        assert!(!v.expanded_dirs["w"].contains("apps"));
        assert_eq!(v.selected_path["w"], "contrib/README.md");
        assert!(v.collapsed_repos.contains("r1") && !v.collapsed_repos.contains("r2"));
    }

    #[test]
    fn legacy_widths_and_clamping() {
        let v = parse(None, Some("1000"), Some("12"));
        assert_eq!(v.sidebar_width, Some(WIDTH_MAX));
        assert_eq!(v.right_sidebar_width, Some(WIDTH_MIN));
        assert_eq!(
            parse(Some("{\"version\":2}"), None, None),
            ViewState::default()
        );
    }

    #[test]
    fn rewrites_only_widths() {
        let out = with_widths(Some(RAW), 300.4, 280.0).unwrap();
        let v = parse(Some(&out), None, None);
        assert_eq!(v.sidebar_width, Some(300.0));
        assert_eq!(v.right_sidebar_width, Some(280.0));
        assert_eq!(v.selected_path["w"], "contrib/README.md");
        assert!(with_widths(None, 1.0, 1.0).is_none());
    }
}
