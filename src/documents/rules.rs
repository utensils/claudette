//! Limits and edit rules (D12). Pure functions, no IO.

use crate::model::{DocumentEdit, DocumentLink, DocumentLinkKind};

use super::error::DocumentError;

pub const MAX_HTML_BYTES: usize = 5_000_000;
pub const MAX_TITLE_CHARS: usize = 200;
pub const MAX_DESCRIPTION_CHARS: usize = 2000;
pub const MAX_CHANGE_SUMMARY_CHARS: usize = 255;
pub const MAX_TAG_CHARS: usize = 40;
/// Edits accepted in one call.
pub const MAX_EDITS: usize = 200;
pub const MAX_AUTHOR_CHARS: usize = 80;
/// `for`: who the document is written for.
pub const MAX_AUDIENCE_CHARS: usize = 200;
pub const MAX_REVIEWERS: usize = 10;
pub const MAX_REVIEWER_CHARS: usize = 80;
pub const MAX_LINKS: usize = 10;
pub const MAX_LINK_TARGET_CHARS: usize = 2000;
pub const MAX_LINK_LABEL_CHARS: usize = 200;

pub fn check_html(html: &str) -> Result<(), DocumentError> {
    if html.trim().is_empty() {
        return Err(DocumentError::invalid("html", "must not be empty"));
    }
    if html.len() > MAX_HTML_BYTES {
        return Err(DocumentError::invalid(
            "html",
            format!(
                "is {} bytes; the limit is {MAX_HTML_BYTES} bytes",
                html.len()
            ),
        ));
    }
    Ok(())
}

/// Trimmed title, 1 to [`MAX_TITLE_CHARS`] characters.
pub fn title(title: &str) -> Result<String, DocumentError> {
    let t = title.trim();
    if t.is_empty() {
        return Err(DocumentError::invalid("title", "is required"));
    }
    check_chars("title", t, MAX_TITLE_CHARS)?;
    Ok(t.to_string())
}

pub fn description(d: &str) -> Result<String, DocumentError> {
    check_chars("description", d, MAX_DESCRIPTION_CHARS)?;
    Ok(d.to_string())
}

/// Blank reads as no summary.
pub fn change_summary(s: Option<&str>) -> Result<Option<String>, DocumentError> {
    match s.map(str::trim) {
        None | Some("") => Ok(None),
        Some(s) => {
            check_chars("change_summary", s, MAX_CHANGE_SUMMARY_CHARS)?;
            Ok(Some(s.to_string()))
        }
    }
}

fn check_chars(field: &'static str, s: &str, max: usize) -> Result<(), DocumentError> {
    let n = s.chars().count();
    if n > max {
        return Err(DocumentError::invalid(
            field,
            format!("is {n} characters; the limit is {max}"),
        ));
    }
    Ok(())
}

/// Trim, drop blanks, deduplicate case-insensitively keeping the first
/// spelling. A tag over [`MAX_TAG_CHARS`] is an error, not silently dropped.
pub fn tags(tags: &[String]) -> Result<Vec<String>, DocumentError> {
    let mut out: Vec<String> = Vec::new();
    for t in tags {
        let t = t.trim();
        if t.is_empty() {
            continue;
        }
        if t.chars().count() > MAX_TAG_CHARS {
            return Err(DocumentError::invalid(
                "tags",
                format!("\"{t}\" is longer than {MAX_TAG_CHARS} characters"),
            ));
        }
        if !out.iter().any(|o| o.to_lowercase() == t.to_lowercase()) {
            out.push(t.to_string());
        }
    }
    Ok(out)
}

/// At least one edit and at most [`MAX_EDITS`].
pub fn check_edit_count(edits: &[DocumentEdit]) -> Result<(), DocumentError> {
    if edits.is_empty() {
        return Err(DocumentError::invalid(
            "edits",
            "at least one edit is required",
        ));
    }
    if edits.len() > MAX_EDITS {
        return Err(DocumentError::invalid(
            "edits",
            format!(
                "{} edits in one call; the limit is {MAX_EDITS}. Split them, or replace the whole HTML",
                edits.len()
            ),
        ));
    }
    Ok(())
}

/// Apply edits in order. Each `old_string` must occur exactly once, byte
/// for byte, in the document as it stands after the previous edit. An
/// empty `old_string` counts as 0 matches.
pub fn apply_edits(html: &str, edits: &[DocumentEdit]) -> Result<String, DocumentError> {
    check_edit_count(edits)?;
    let mut doc = html.to_string();
    for (index, edit) in edits.iter().enumerate() {
        let matches = count_matches(&doc, &edit.old_string);
        if matches != 1 {
            return Err(DocumentError::EditFailed { index, matches });
        }
        doc = doc.replacen(&edit.old_string, &edit.new_string, 1);
    }
    Ok(doc)
}

/// Non-overlapping occurrences, as a replace would see them.
fn count_matches(haystack: &str, needle: &str) -> usize {
    if needle.is_empty() {
        return 0;
    }
    haystack.matches(needle).count()
}

/// A short optional text field (`author`, `for`): trimmed, blank clears it.
pub fn optional_text(
    field: &'static str,
    s: &str,
    max: usize,
) -> Result<Option<String>, DocumentError> {
    let t = s.trim();
    if t.is_empty() {
        return Ok(None);
    }
    check_chars(field, t, max)?;
    Ok(Some(t.to_string()))
}

/// A document id is a UUID (D13). Returned in its canonical lowercase form.
pub fn document_id(field: &'static str, s: &str) -> Result<String, DocumentError> {
    uuid::Uuid::parse_str(s.trim())
        .map(|u| u.to_string())
        .map_err(|_| DocumentError::invalid(field, format!("\"{s}\" is not a document id")))
}

/// Trimmed, blanks dropped, deduplicated case-insensitively; at most
/// [`MAX_REVIEWERS`] of at most [`MAX_REVIEWER_CHARS`] characters.
pub fn reviewers(list: &[String]) -> Result<Vec<String>, DocumentError> {
    let mut out: Vec<String> = Vec::new();
    for r in list {
        let r = r.trim();
        if r.is_empty() {
            continue;
        }
        check_chars("reviewers", r, MAX_REVIEWER_CHARS)?;
        if !out.iter().any(|o| o.to_lowercase() == r.to_lowercase()) {
            out.push(r.to_string());
        }
    }
    if out.len() > MAX_REVIEWERS {
        return Err(DocumentError::invalid(
            "reviewers",
            format!("{} reviewers; the limit is {MAX_REVIEWERS}", out.len()),
        ));
    }
    Ok(out)
}

/// At most [`MAX_LINKS`]. A `url` target must be `https://`; a `document`
/// target must be a document id; a `workspace` target must be a relative
/// path inside the workspace (no URL, no absolute path, no `..`, as D4).
pub fn links(list: &[DocumentLink]) -> Result<Vec<DocumentLink>, DocumentError> {
    if list.len() > MAX_LINKS {
        return Err(DocumentError::invalid(
            "links",
            format!("{} links; the limit is {MAX_LINKS}", list.len()),
        ));
    }
    list.iter().map(link).collect()
}

fn link(l: &DocumentLink) -> Result<DocumentLink, DocumentError> {
    let target = l.target.trim();
    if target.is_empty() {
        return Err(DocumentError::invalid("links", "a link needs a target"));
    }
    check_chars("links", target, MAX_LINK_TARGET_CHARS)?;
    let target = match l.kind {
        DocumentLinkKind::Document => document_id("links", target)?,
        DocumentLinkKind::Url => {
            let rest = target.strip_prefix("https://").unwrap_or_default();
            if rest.is_empty() || rest.starts_with('/') || target.chars().any(char::is_whitespace) {
                return Err(DocumentError::invalid(
                    "links",
                    format!("\"{target}\": a url link must be an https:// address"),
                ));
            }
            target.to_string()
        }
        DocumentLinkKind::Workspace => {
            workspace_path(target)?;
            target.to_string()
        }
    };
    let label = match l.label.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(s) => {
            check_chars("links", s, MAX_LINK_LABEL_CHARS)?;
            Some(s.to_string())
        }
    };
    Ok(DocumentLink {
        kind: l.kind,
        target,
        label,
    })
}

/// A path relative to the workspace root: no scheme, no absolute path or
/// drive, no `..` component.
fn workspace_path(p: &str) -> Result<(), DocumentError> {
    let refuse = |why: &str| {
        Err(DocumentError::invalid(
            "links",
            format!("\"{p}\": a workspace link {why}"),
        ))
    };
    let scheme_end = p.find(':');
    let has_scheme = scheme_end.is_some_and(|i| {
        p[..i]
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    });
    if has_scheme {
        return refuse("is a path in the workspace, not a URL or drive");
    }
    if p.starts_with('/') || p.starts_with('\\') {
        return refuse("must be relative to the workspace root");
    }
    if p.split(['/', '\\']).any(|c| c == "..") {
        return refuse("must not leave the workspace (`..`)");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(old: &str, new: &str) -> DocumentEdit {
        DocumentEdit {
            old_string: old.into(),
            new_string: new.into(),
        }
    }

    #[test]
    fn edit_matching_zero_times_fails_with_index() {
        let err =
            apply_edits("<p>a</p>", &[edit("<p>a</p>", "<p>b</p>"), edit("zzz", "")]).unwrap_err();
        assert!(matches!(
            err,
            DocumentError::EditFailed {
                index: 1,
                matches: 0
            }
        ));
    }

    #[test]
    fn edit_matching_twice_fails_with_count() {
        let err = apply_edits("<p>a</p><p>a</p>", &[edit("<p>a</p>", "x")]).unwrap_err();
        assert!(matches!(
            err,
            DocumentError::EditFailed {
                index: 0,
                matches: 2
            }
        ));
    }

    #[test]
    fn second_edit_sees_the_first() {
        let out = apply_edits(
            "<h1>Draft</h1>",
            &[edit("Draft", "Final draft"), edit("Final draft", "Report")],
        )
        .unwrap();
        assert_eq!(out, "<h1>Report</h1>");
        // ...and an edit that only matches the original text fails.
        let err = apply_edits(
            "<h1>Draft</h1>",
            &[edit("Draft", "Final"), edit("Draft", "x")],
        )
        .unwrap_err();
        assert!(matches!(err, DocumentError::EditFailed { index: 1, .. }));
    }

    #[test]
    fn edit_count_is_capped() {
        let many = vec![edit("a", "a"); MAX_EDITS + 1];
        let err = apply_edits("a", &many).unwrap_err();
        assert!(matches!(err, DocumentError::Invalid { field: "edits", .. }));
        assert!(err.to_string().contains("200"));
        assert!(check_edit_count(&many[..MAX_EDITS]).is_ok());
        assert!(check_edit_count(&[]).is_err());
    }

    #[test]
    fn matching_is_byte_exact() {
        let err = apply_edits("<p>Hello</p>", &[edit("hello", "x")]).unwrap_err();
        assert!(matches!(err, DocumentError::EditFailed { matches: 0, .. }));
        let err = apply_edits("<p>a</p>", &[edit("", "x")]).unwrap_err();
        assert!(matches!(err, DocumentError::EditFailed { matches: 0, .. }));
    }

    #[test]
    fn limits() {
        assert!(check_html(&"a".repeat(MAX_HTML_BYTES)).is_ok());
        assert!(check_html(&"a".repeat(MAX_HTML_BYTES + 1)).is_err());
        // Bytes, not characters: 2-byte chars hit the limit at half the count.
        assert!(check_html(&"é".repeat(MAX_HTML_BYTES / 2 + 1)).is_err());
        assert!(check_html("  ").is_err());

        assert_eq!(title("  Report  ").unwrap(), "Report");
        assert!(title(&"é".repeat(MAX_TITLE_CHARS)).is_ok());
        assert!(title(&"é".repeat(MAX_TITLE_CHARS + 1)).is_err());
        assert!(title("   ").is_err());

        assert!(description(&"d".repeat(MAX_DESCRIPTION_CHARS)).is_ok());
        assert!(description(&"d".repeat(MAX_DESCRIPTION_CHARS + 1)).is_err());

        assert!(change_summary(Some(&"s".repeat(MAX_CHANGE_SUMMARY_CHARS))).is_ok());
        assert!(change_summary(Some(&"s".repeat(MAX_CHANGE_SUMMARY_CHARS + 1))).is_err());
        assert_eq!(change_summary(Some("  ")).unwrap(), None);
    }

    #[test]
    fn tags_are_trimmed_deduplicated_and_capped() {
        let got = tags(&[
            " CI ".into(),
            "ci".into(),
            "".into(),
            "Flaky".into(),
            "flaky ".into(),
        ])
        .unwrap();
        assert_eq!(got, vec!["CI", "Flaky"]);
        assert!(tags(&["t".repeat(MAX_TAG_CHARS)]).is_ok());
        assert!(tags(&["t".repeat(MAX_TAG_CHARS + 1)]).is_err());
    }

    fn l(kind: DocumentLinkKind, target: &str) -> DocumentLink {
        DocumentLink {
            kind,
            target: target.into(),
            label: None,
        }
    }

    #[test]
    fn url_links_must_be_https() {
        assert!(link(&l(DocumentLinkKind::Url, "https://example.com/a")).is_ok());
        for bad in [
            "http://example.com",
            "https://",
            "ftp://x",
            "example.com",
            "https:// x",
        ] {
            assert!(link(&l(DocumentLinkKind::Url, bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn document_links_must_be_document_ids() {
        let id = "6F9619FF-8B86-D011-B42D-00C04FC964FF";
        let got = link(&l(DocumentLinkKind::Document, id)).unwrap();
        assert_eq!(got.target, id.to_lowercase());
        assert!(link(&l(DocumentLinkKind::Document, "42")).is_err());
    }

    #[test]
    fn workspace_links_stay_inside_the_workspace() {
        assert!(link(&l(DocumentLinkKind::Workspace, "src/main.rs")).is_ok());
        for bad in [
            "/etc/passwd",
            "C:\\x",
            "file:///x",
            "https://x",
            "../x",
            "a/../../b",
            "\\\\host\\share",
        ] {
            assert!(link(&l(DocumentLinkKind::Workspace, bad)).is_err(), "{bad}");
        }
    }

    #[test]
    fn link_and_reviewer_counts_are_capped() {
        let ten = vec![l(DocumentLinkKind::Workspace, "a"); MAX_LINKS];
        assert!(links(&ten).is_ok());
        let eleven = vec![l(DocumentLinkKind::Workspace, "a"); MAX_LINKS + 1];
        assert!(matches!(
            links(&eleven).unwrap_err(),
            DocumentError::Invalid { field: "links", .. }
        ));
        let names: Vec<String> = (0..=MAX_REVIEWERS).map(|i| format!("r{i}")).collect();
        assert!(reviewers(&names[..MAX_REVIEWERS]).is_ok());
        assert!(reviewers(&names).is_err());
        assert_eq!(
            reviewers(&[" Ana ".into(), "ana".into(), "".into()]).unwrap(),
            vec!["Ana"]
        );
        assert!(reviewers(&["r".repeat(MAX_REVIEWER_CHARS + 1)]).is_err());
    }

    #[test]
    fn optional_text_blank_clears_and_long_is_refused() {
        assert_eq!(
            optional_text("author", "  ", MAX_AUTHOR_CHARS).unwrap(),
            None
        );
        assert_eq!(
            optional_text("author", " Sam ", MAX_AUTHOR_CHARS).unwrap(),
            Some("Sam".into())
        );
        assert!(
            optional_text(
                "author",
                &"a".repeat(MAX_AUTHOR_CHARS + 1),
                MAX_AUTHOR_CHARS
            )
            .is_err()
        );
    }
}
