//! Return shape of [`crate::code_excerpt::read_code_excerpt`]: lines of a
//! workspace file at a commit, and whether those lines differ at HEAD.

use serde::Serialize;

/// One numbered line of a file. `n` is 1-based.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ExcerptLine {
    pub n: u32,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ExcerptDiffKind {
    Add,
    Remove,
    Context,
}

/// One line of the diff between `diff.from` and the excerpt's commit.
/// `old_n` is the line number at `diff.from` (absent for an add), `new_n` the
/// line number at the commit (absent for a remove).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ExcerptDiffLine {
    pub kind: ExcerptDiffKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub old_n: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub new_n: Option<u32>,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ExcerptDiff {
    /// Full 40-hex SHA the diff starts from.
    pub from: String,
    pub lines: Vec<ExcerptDiffLine>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CodeExcerpt {
    /// Full 40-hex SHA the excerpt was read at.
    pub commit: String,
    /// Full 40-hex SHA of HEAD when the excerpt was read.
    pub head_commit: String,
    /// The requested range at `commit`, clamped to the file's end (empty when
    /// the range starts past the end or the file is missing at `commit`).
    pub lines: Vec<ExcerptLine>,
    /// Line count of the file at `commit` (0 when missing).
    pub total_lines: u32,
    pub changed_at_head: bool,
    /// The same lines at HEAD, numbered as at HEAD. Present only when
    /// `changed_at_head`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head_lines: Option<Vec<ExcerptLine>>,
    pub exists_at_commit: bool,
    pub exists_at_head: bool,
    /// Present only when a `diff_from` commit was requested.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diff: Option<ExcerptDiff>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// The frontend's `CodeExcerpt` type in `services/tauri/files.ts` mirrors
    /// this shape: optional fields are absent, not null, and kinds are
    /// lowercase.
    #[test]
    fn wire_shape_matches_the_typescript_type() {
        let line = |n: u32| ExcerptLine {
            n,
            text: format!("l{n}"),
        };
        let mut excerpt = CodeExcerpt {
            commit: "c".into(),
            head_commit: "h".into(),
            lines: vec![line(1)],
            total_lines: 1,
            changed_at_head: false,
            head_lines: None,
            exists_at_commit: true,
            exists_at_head: true,
            diff: None,
        };
        assert_eq!(
            serde_json::to_value(&excerpt).unwrap(),
            json!({
                "commit": "c",
                "head_commit": "h",
                "lines": [{ "n": 1, "text": "l1" }],
                "total_lines": 1,
                "changed_at_head": false,
                "exists_at_commit": true,
                "exists_at_head": true,
            })
        );

        excerpt.head_lines = Some(vec![line(2)]);
        excerpt.diff = Some(ExcerptDiff {
            from: "f".into(),
            lines: vec![
                ExcerptDiffLine {
                    kind: ExcerptDiffKind::Add,
                    old_n: None,
                    new_n: Some(1),
                    text: "a".into(),
                },
                ExcerptDiffLine {
                    kind: ExcerptDiffKind::Remove,
                    old_n: Some(1),
                    new_n: None,
                    text: "r".into(),
                },
                ExcerptDiffLine {
                    kind: ExcerptDiffKind::Context,
                    old_n: Some(2),
                    new_n: Some(2),
                    text: "c".into(),
                },
            ],
        });
        let value = serde_json::to_value(&excerpt).unwrap();
        assert_eq!(value["head_lines"], json!([{ "n": 2, "text": "l2" }]));
        assert_eq!(
            value["diff"],
            json!({
                "from": "f",
                "lines": [
                    { "kind": "add", "new_n": 1, "text": "a" },
                    { "kind": "remove", "old_n": 1, "text": "r" },
                    { "kind": "context", "old_n": 2, "new_n": 2, "text": "c" },
                ],
            })
        );
    }
}
