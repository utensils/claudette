//! The decisions index (#1221): the `cd-decision` blocks of every
//! document's current version, as the Decisions view and `doc_search`
//! with `kind: "decisions"` list them.

use serde::{Deserialize, Serialize};

use super::document::{DocumentStatus, SearchScope};

/// A document, by id and title.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentRef {
    pub id: String,
    pub title: String,
}

/// Which decisions to list. Every filter is optional; results are newest
/// first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct DecisionFilter {
    /// Words that must each appear in `decided`, `because`, `rejected` or
    /// `revisit_if` (case-insensitive for ASCII letters).
    pub query: Option<String>,
    /// Only decisions in documents with this status.
    pub status: Option<DocumentStatus>,
    /// Only documents with a version written in this repository.
    pub repository_id: Option<String>,
    /// Where the document was written, as in a document search.
    pub scope: SearchScope,
    /// The document must carry every one of these tags.
    pub tags: Vec<String>,
    /// `None` and `Some(false)` exclude archived documents; `Some(true)`
    /// returns only archived ones.
    pub archived: Option<bool>,
    /// Default 50, at most 500.
    pub limit: Option<u32>,
    pub offset: Option<u32>,
}

/// One decision block of a document's current version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DocumentDecision {
    pub document: DocumentRef,
    /// The document's status (decisions have none of their own).
    pub status: DocumentStatus,
    /// The version the block is in: the document's current version.
    pub version: u32,
    /// 0-based position among the document's decision blocks.
    pub position: u32,
    pub decided: String,
    pub because: String,
    pub rejected: Vec<String>,
    pub revisit_if: Option<String>,
    /// The block's own `supersedes` (display only; the lifecycle reads the
    /// document's metadata).
    pub supersedes: Option<String>,
    /// The document's author override, else the harness that wrote
    /// version 1.
    pub written_by: Option<String>,
    /// When `version` was written (RFC 3339).
    pub written_at: String,
    /// The accepted document that replaced this one.
    pub superseded_by: Option<DocumentRef>,
}
