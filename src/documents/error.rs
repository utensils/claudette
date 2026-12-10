//! Errors from the document store, with a JSON shape every caller returns
//! as is: `{ "error": <code>, "message": ..., ...details }`.

use std::fmt;

use serde::Serialize;

use crate::model::{DocumentConflict, DocumentsUnavailableReason};

#[derive(Debug)]
pub enum DocumentError {
    /// No document with this id.
    NotFound {
        id: String,
    },
    /// The document has no version with this number.
    VersionNotFound {
        id: String,
        number: u32,
    },
    /// An argument broke a limit or rule (D12).
    Invalid {
        field: &'static str,
        message: String,
    },
    /// `base_version` is not the current version. Nothing was saved.
    Conflict(Box<DocumentConflict>),
    /// Edit `index` (0-based) matched `matches` times instead of once.
    /// Nothing was saved.
    EditFailed {
        index: usize,
        matches: usize,
    },
    /// Documents are switched off in Settings (`reason: None`) or unavailable
    /// in this process (D18). Agent and CLI writes only.
    Disabled {
        reason: Option<DocumentsUnavailableReason>,
    },
    Db(rusqlite::Error),
    Io(std::io::Error),
    /// Stored HTML is missing or does not match its row.
    Corrupt(String),
    /// The HTML holds what looks like a secret (D9). Nothing was saved.
    /// Carries the kind and line only, never the matched text.
    SecretDetected(crate::secrets::SecretFinding),
    /// A workspace file a block reads at publish (#1220) holds what looks
    /// like a secret. Nothing was saved. Names the block and the path the
    /// block wrote (which already passed the secret check as part of the
    /// HTML), never the matched text.
    SecretInResource {
        finding: crate::secrets::SecretFinding,
        /// The block's tag, e.g. `cd-table`.
        tag: &'static str,
        /// 1-based line of the block in the HTML.
        block_line: u32,
        /// The workspace-relative path as the block wrote it.
        path: String,
    },
}

impl DocumentError {
    pub(crate) fn invalid(field: &'static str, message: impl Into<String>) -> Self {
        Self::Invalid {
            field,
            message: message.into(),
        }
    }

    /// Stable machine-readable code.
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotFound { .. } | Self::VersionNotFound { .. } => "not_found",
            Self::Invalid { .. } => "invalid",
            Self::Conflict(_) => "version_conflict",
            Self::EditFailed { .. } => "edit_failed",
            Self::Disabled { .. } => "documents_disabled",
            Self::SecretDetected(_) | Self::SecretInResource { .. } => "secret_detected",
            Self::Db(_) | Self::Io(_) | Self::Corrupt(_) => "internal",
        }
    }

    /// The serializable body, `{ error, message, ...details }`.
    pub fn body(&self) -> DocumentErrorBody {
        let mut body = DocumentErrorBody {
            error: self.code(),
            message: self.to_string(),
            field: None,
            reason: None,
            index: None,
            matches: None,
            conflict: None,
            hint: None,
            secret_kind: None,
            line: None,
            path: None,
        };
        match self {
            Self::Invalid { field, .. } => body.field = Some(field),
            Self::Disabled { reason } => body.reason = *reason,
            Self::SecretDetected(found) => {
                body.secret_kind = Some(found.kind.as_str());
                body.line = Some(found.line);
                body.hint = Some(
                    "Take the secret out of the HTML (refer to it by name instead), then retry."
                        .into(),
                );
            }
            Self::SecretInResource {
                finding,
                block_line,
                path,
                ..
            } => {
                body.secret_kind = Some(finding.kind.as_str());
                body.line = Some(*block_line);
                body.path = Some(path.clone());
                body.hint = Some(
                    "Point the block at a file without the secret, or remove the block, then \
                     retry."
                        .into(),
                );
            }
            Self::EditFailed { index, matches } => {
                body.index = Some(*index);
                body.matches = Some(*matches);
                body.hint = Some(
                    "Copy old_string exactly from the current HTML, including whitespace, and add \
                     surrounding text until it is unique. Edits apply in order."
                        .into(),
                );
            }
            Self::Conflict(c) => {
                body.hint = Some(format!(
                    "Read version {} again, check your change still applies, then retry with \
                     base_version {}.",
                    c.current_version, c.current_version
                ));
                body.conflict = Some(c.as_ref().clone());
            }
            _ => {}
        }
        body
    }
}

impl fmt::Display for DocumentError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotFound { id } => write!(f, "No document with id {id}."),
            Self::VersionNotFound { id, number } => {
                write!(f, "Document {id} has no version {number}.")
            }
            Self::Invalid { field, message } => write!(f, "{field}: {message}"),
            Self::Conflict(c) => write!(
                f,
                "The document moved on from version {} to {}; nothing was saved.",
                c.base_version, c.current_version
            ),
            Self::EditFailed { index, matches: 0 } => write!(
                f,
                "Edit {index}: old_string was not found (or was empty). Nothing was saved."
            ),
            Self::EditFailed { index, matches } => write!(
                f,
                "Edit {index}: old_string matched {matches} times; it must match exactly once. \
                 Nothing was saved."
            ),
            Self::Disabled { reason: None } => {
                write!(
                    f,
                    "Documents are turned off in Settings. Nothing was saved."
                )
            }
            Self::Disabled {
                reason: Some(DocumentsUnavailableReason::Platform),
            } => write!(
                f,
                "Documents are not available on this platform yet. Nothing was saved."
            ),
            Self::Disabled {
                reason: Some(DocumentsUnavailableReason::WebviewHardening),
            } => write!(
                f,
                "Documents are unavailable because the app could not secure its webview. \
                 Nothing was saved."
            ),
            Self::Db(e) => write!(f, "Database error: {e}"),
            Self::Io(e) => write!(f, "File error: {e}"),
            Self::Corrupt(msg) => write!(f, "Stored document is damaged: {msg}"),
            Self::SecretDetected(found) => write!(
                f,
                "Line {} holds what looks like {}. Documents never store secrets, so nothing \
                 was saved.",
                found.line,
                found.kind.describe()
            ),
            Self::SecretInResource {
                finding,
                tag,
                block_line,
                path,
            } => write!(
                f,
                "<{tag}> on line {block_line} reads {path}, and line {} of that file holds what \
                 looks like {}. Documents never store secrets, so nothing was saved.",
                finding.line,
                finding.kind.describe()
            ),
        }
    }
}

impl std::error::Error for DocumentError {}

impl From<rusqlite::Error> for DocumentError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Db(e)
    }
}

impl From<std::io::Error> for DocumentError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

impl Serialize for DocumentError {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        self.body().serialize(s)
    }
}

/// JSON body of a [`DocumentError`]. A conflict's fields are flattened in
/// (`base_version`, `current_version`, `changes_since`, `diff`,
/// `diff_summary`).
#[derive(Debug, Clone, Serialize)]
pub struct DocumentErrorBody {
    pub error: &'static str,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub field: Option<&'static str>,
    /// Set for `documents_disabled` when documents are unavailable rather
    /// than switched off.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<DocumentsUnavailableReason>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub index: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub matches: Option<usize>,
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    pub conflict: Option<DocumentConflict>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    /// For `secret_detected`: the kind of secret ([`crate::secrets::SecretKind::as_str`]).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub secret_kind: Option<&'static str>,
    /// For `secret_detected`: the 1-based line of the HTML it is on (for a
    /// secret in a file a block reads, the block's line).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    /// For `secret_detected` in a file a block reads: that file's
    /// workspace-relative path, as the block wrote it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}
