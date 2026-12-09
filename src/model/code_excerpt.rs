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
