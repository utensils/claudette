//! What `doc_guide` hands an agent: how to write a document, the theme
//! stylesheet to inline, and the CDNs it may load from.
//!
//! Placeholder text only; #1090 writes the real guide and theme.

use crate::model::GuideBundle;

const GUIDE_PLACEHOLDER: &str = "\
# Writing a Claudette document

A document is one self-contained HTML file. Inline your CSS and scripts, \
or load them from the allowed CDNs listed below.
";

const THEME_PLACEHOLDER: &str = ":root { color-scheme: light dark; }\n";

/// The guide bundle for an allowlist (normally
/// [`super::settings::cdn_allowlist`]).
pub fn bundle(allowlist: &[String]) -> GuideBundle {
    let mut guide = GUIDE_PLACEHOLDER.to_string();
    guide.push_str("\nAllowed CDNs:\n");
    for host in allowlist {
        guide.push_str(&format!("- https://{host}\n"));
    }
    GuideBundle {
        guide_markdown: guide,
        theme_css: THEME_PLACEHOLDER.to_string(),
        cdn_allowlist: allowlist.to_vec(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundle_carries_the_allowlist() {
        let b = bundle(&["unpkg.com".into()]);
        assert_eq!(b.cdn_allowlist, vec!["unpkg.com"]);
        assert!(b.guide_markdown.contains("https://unpkg.com"));
        assert!(!b.theme_css.is_empty());
    }
}
