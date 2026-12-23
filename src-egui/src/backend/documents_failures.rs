//! What a failed document action says.
use claudette::documents::store::DocumentStore;

use crate::i18n::{t, tf};

fn with_message(key: &'static str, error: &str) -> String {
    tf("documents", key, &[("message", &error)])
}

pub(super) fn update(error: &str) -> String {
    with_message("library.action_failed", error)
}

pub(super) fn tags(error: &str) -> String {
    with_message("review.tag_failed", error)
}

pub(super) fn restore(error: &str) -> String {
    let failed = with_message("review.restore_failed", error);
    format!("{failed} {}", t("documents", "review.restore_refreshed"))
}

/// The key's sentence, then what went wrong.
pub(super) fn detailed(key: &'static str, error: &str) -> String {
    format!("{} ({error})", t("documents", key))
}

/// A refused accept: a newer version is the one failure with its own answer.
pub(super) fn accept(store: &DocumentStore<'_>, id: &str, expected: u32) -> String {
    let newer = store.get(id).is_ok_and(|d| d.current_version > expected);
    let key = if newer {
        "lifecycle.accept_newer"
    } else {
        "lifecycle.accept_failed"
    };
    t("documents", key).to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failures_use_the_expected_sentences() {
        assert_eq!(
            update("disk full"),
            "Could not update the document: disk full"
        );
        assert_eq!(tags("no"), "Could not update the tags: no");
        assert!(restore("conflict").starts_with("Could not restore: conflict "));
        assert!(restore("x").ends_with("restore again if you still want to."));
        assert_eq!(
            detailed("pane.export_failed", "denied"),
            "Couldn't export the document. (denied)"
        );
    }
}
