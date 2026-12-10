//! The per-version data file-backed blocks read in a document (rich blocks
//! D11): `cd-code`, `cd-compare`, `cd-annotate` and `cd-table` with a path
//! `source`. Resolved when a version is published and stored with it; the
//! doc scheme injects it into the served page. Filling and injecting it is
//! #1220; this module fixes the shape the block kit reads.
//!
//! The TypeScript side is `DocumentBlockResources` in
//! `src/ui/src/components/blocks/elements/documentResources.ts`. Both are
//! pinned to `src/tests/fixtures/documents/block-resources.json`.
//!
//! Injection contract: one
//! `<script type="application/json" data-claudette-block-resources>` element
//! holding this object as JSON (with `<`, `>` and `&` escaped as `<`,
//! `>`, `&` so it cannot close its script), placed with the bridge
//! before `</body>`. The kit reads the last such element once the document
//! has parsed. Without one, every file-backed block draws "not available in
//! this document".
//!
//! There is no HEAD data: in a document a code excerpt is what was pinned at
//! publish, and "changed at HEAD" is shown only in chat (D11).

use std::collections::BTreeMap;

use serde::Serialize;

use crate::model::code_excerpt::{ExcerptDiff, ExcerptLine};

/// The attribute that marks the injected element.
pub const RESOURCES_ATTR: &str = "data-claudette-block-resources";

/// Everything the file-backed blocks of one version read.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct BlockResources {
    /// Text files by workspace-relative path, as the block names them
    /// (`cd-table` `source`, text `cd-compare` sides).
    pub files: BTreeMap<String, ResourceFile>,
    /// Images by workspace-relative path, as `data:` URLs (`cd-compare`
    /// image sides, `cd-annotate`).
    pub images: BTreeMap<String, String>,
    /// Code excerpts, one per distinct `cd-code` request.
    pub excerpts: Vec<ResourceExcerpt>,
}

/// A text file as the kit's `readTextFile` returns it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ResourceFile {
    /// `None` for a binary file.
    pub content: Option<String>,
    pub is_binary: bool,
    pub truncated: bool,
}

/// One `cd-code` request, keyed by the fields as the block wrote them, and
/// the lines resolved for it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ResourceExcerpt {
    pub path: String,
    /// The block's `commit`, absent when the block did not pin one (the
    /// publish step pins it to HEAD and records that in `excerpt.commit`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    pub from: u32,
    pub to: u32,
    /// The block's `diff.from`, when it asked for a diff.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diff_from: Option<String>,
    pub excerpt: PinnedExcerpt,
}

/// The lines of a file at one commit, without any HEAD comparison.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PinnedExcerpt {
    /// Full 40-hex SHA the lines were read at.
    pub commit: String,
    pub lines: Vec<ExcerptLine>,
    pub total_lines: u32,
    pub exists_at_commit: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diff: Option<ExcerptDiff>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::code_excerpt::{ExcerptDiffKind, ExcerptDiffLine};

    const FIXTURE: &str = include_str!("../tests/fixtures/documents/block-resources.json");

    fn line(n: u32, text: &str) -> ExcerptLine {
        ExcerptLine {
            n,
            text: text.into(),
        }
    }

    /// The serialised shape is exactly the fixture the TypeScript reader is
    /// tested against.
    #[test]
    fn serialises_to_the_shared_fixture() {
        let sha = "abc1234def5678abc1234def5678abc1234def56".to_string();
        let resources = BlockResources {
            files: BTreeMap::from([(
                "data/latency.csv".into(),
                ResourceFile {
                    content: Some("day,p50\nMon,120\n".into()),
                    is_binary: false,
                    truncated: false,
                },
            )]),
            images: BTreeMap::from([(
                "shots/before.png".into(),
                "data:image/png;base64,iVBORw0KGgo=".into(),
            )]),
            excerpts: vec![
                ResourceExcerpt {
                    path: "src/lib.rs".into(),
                    commit: Some("abc1234".into()),
                    from: 3,
                    to: 4,
                    diff_from: None,
                    excerpt: PinnedExcerpt {
                        commit: sha.clone(),
                        lines: vec![line(3, "fn main() {"), line(4, "}")],
                        total_lines: 10,
                        exists_at_commit: true,
                        diff: None,
                    },
                },
                ResourceExcerpt {
                    path: "src/lib.rs".into(),
                    commit: None,
                    from: 1,
                    to: 2,
                    diff_from: Some("0123456".into()),
                    excerpt: PinnedExcerpt {
                        commit: sha,
                        lines: vec![line(1, "use x;"), line(2, "")],
                        total_lines: 10,
                        exists_at_commit: true,
                        diff: Some(ExcerptDiff {
                            from: "0123456789012345678901234567890123456789".into(),
                            lines: vec![
                                ExcerptDiffLine {
                                    kind: ExcerptDiffKind::Remove,
                                    old_n: Some(1),
                                    new_n: None,
                                    text: "use y;".into(),
                                },
                                ExcerptDiffLine {
                                    kind: ExcerptDiffKind::Add,
                                    old_n: None,
                                    new_n: Some(1),
                                    text: "use x;".into(),
                                },
                            ],
                        }),
                    },
                },
            ],
        };
        let expected: serde_json::Value = serde_json::from_str(FIXTURE).unwrap();
        assert_eq!(serde_json::to_value(&resources).unwrap(), expected);
    }
}
