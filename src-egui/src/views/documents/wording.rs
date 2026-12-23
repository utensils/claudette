//! Small labels of the reader and review that depend on state.
use claudette::model::{DocumentSource, DocumentStatus, DocumentVersion};

use super::model;
use crate::documents_state::DocsAction;
use crate::i18n::t;
use crate::state::AppState;
use crate::theme::ThemeTokens;
use crate::ui::primitives::Button;

/// "Mark accepted", or "Accepting…" and disabled while it is being sent.
pub(super) fn accept_label(accepting: bool) -> &'static str {
    let key = if accepting {
        "lifecycle.accepting"
    } else {
        "lifecycle.accept"
    };
    t("documents", key)
}

pub(super) fn accept_button(
    ui: &mut egui::Ui,
    s: &mut AppState,
    t: &ThemeTokens,
    id: &str,
    shown: u32,
) {
    let busy = s.documents.accepting.contains(id);
    if Button::new(accept_label(busy))
        .small()
        .enabled(!busy)
        .show(ui, t)
        .clicked()
    {
        super::pane::act(
            s,
            DocsAction::SetStatus {
                id: id.to_owned(),
                status: DocumentStatus::Accepted,
                expected_version: shown,
            },
        );
    }
}

/// The load failure the full review shows: a missing document says so.
pub(super) fn load_failure(library: bool, error: &str) -> (String, Option<&str>) {
    if !library {
        return (t("documents", "pane.load_error").to_owned(), Some(error));
    }
    if error.starts_with("No document with id ") {
        return (t("documents", "review.not_found").to_owned(), None);
    }
    let message = crate::i18n::tf("documents", "review.load_failed", &[("message", &error)]);
    (message, None)
}

pub(super) fn title_or_untitled(title: &str) -> &str {
    if title.trim().is_empty() {
        t("documents", "review.untitled")
    } else {
        title
    }
}

/// Who published a version, for the history rail.
pub(super) fn author_line(v: &DocumentVersion) -> String {
    if v.source == DocumentSource::Restore {
        return t("documents", "review.you").to_owned();
    }
    let harness = v.author.harness.as_deref();
    let who = if v.source == DocumentSource::Cli || harness == Some("CLI") {
        Some(t("documents", "review.cli").to_owned())
    } else {
        harness.map(model::harness_label)
    };
    [who, v.author.workspace_name.clone()]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ")
}

/// What an empty comparison says: `(text, offer the HTML diff)`.
pub(super) fn unchanged(
    html_kind: bool,
    html_changed: Option<bool>,
    from: u32,
    to: u32,
) -> (String, bool) {
    let key = match (html_kind, html_changed) {
        (true, _) | (false, Some(false)) => "review.identical",
        (false, Some(true)) => "review.no_text_change",
        (false, None) => "review.html_check_failed",
    };
    let text = crate::i18n::tf("documents", key, &[("from", &from), ("to", &to)]);
    (text, key == "review.no_text_change")
}

/// A diff line cut to what is drawn, saying how much was left out.
pub(super) fn clip_line(text: &str) -> std::borrow::Cow<'_, str> {
    const MAX: usize = 2000;
    let total = crate::doc_refs::utf16_len(text);
    if total <= MAX {
        return text.into();
    }
    let shown = crate::doc_refs::clip_text(text, MAX);
    let omitted = total - crate::doc_refs::utf16_len(&shown);
    let note = crate::i18n::tf("documents", "review.line_truncated", &[("count", &omitted)]);
    format!("{shown}{note}").into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn states_have_their_words() {
        assert_eq!(accept_label(true), "Accepting…");
        assert_eq!(title_or_untitled("  "), "Untitled document");
        let (text, _) = load_failure(true, "No document with id x.");
        assert_eq!(text, "This document no longer exists.");
        let (text, _) = load_failure(true, "disk");
        assert_eq!(text, "Could not load this document: disk");
        assert_eq!(
            unchanged(false, Some(false), 1, 2),
            ("v1 and v2 are identical.".into(), false)
        );
        assert!(unchanged(false, Some(true), 1, 2).1);
        assert!(
            unchanged(false, None, 1, 2)
                .0
                .starts_with("Could not check")
        );
        let long = "x".repeat(2003);
        assert!(clip_line(&long).ends_with("… 3 more characters"));
        assert_eq!(clip_line("short"), "short");
    }
}
