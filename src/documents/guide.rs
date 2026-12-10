//! What `doc_guide` hands an agent: how to write a document, the theme
//! stylesheet to inline, and the CDNs it may load from.
//!
//! The guide and the theme are plain files under `guide/`, included at build
//! time. The theme's tokens are `--cd-` prefixed and mirror the app's default
//! light and dark palettes, minus the coral accent (reserved for app chrome).

use crate::model::{DocumentStatus, GuideBundle};

const GUIDE_TEMPLATE: &str = include_str!("guide/guide.md");
const THEME_CSS: &str = include_str!("guide/theme.css");

/// The rich blocks a document can use, as `cd-<name>` elements.
pub const BLOCKS: [&str; 11] = [
    "callout", "choice", "decision", "plan", "compare", "annotate", "code", "metrics", "chart",
    "table", "status",
];

/// The block kit script documents load (D3).
pub const KIT_URL: &str = "claudette-doc://kit/blocks.js";

/// Where the guide template takes the allowlist.
const ALLOWLIST_MARKER: &str = "{{ALLOWLIST}}";

/// The guide bundle for an allowlist (normally
/// [`super::settings::cdn_allowlist`]).
pub fn bundle(allowlist: &[String]) -> GuideBundle {
    let hosts = if allowlist.is_empty() {
        "  (none: no external hosts are allowed; inline everything)".to_string()
    } else {
        allowlist
            .iter()
            .map(|h| format!("  - `https://{h}`"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    GuideBundle {
        guide_markdown: GUIDE_TEMPLATE.replace(ALLOWLIST_MARKER, &hosts),
        theme_css: THEME_CSS.to_string(),
        cdn_allowlist: allowlist.to_vec(),
        blocks: BLOCKS.iter().map(|b| b.to_string()).collect(),
        kit: KIT_URL.to_string(),
        status: DocumentStatus::ALL.to_vec(),
    }
}

#[cfg(test)]
mod tests;
